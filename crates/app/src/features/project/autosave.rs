//! Periodic autosave write/check/recover/discard for the GPUI
//! editor (issue #123, plan sections 3.3 and 6.3).
//!
//! Toolkit-free port of the legacy 'src/app/autosave.rs' delta
//! format (format unchanged, no new policy): centrally under
//! 'config_dir()/autosave/<stem>__<hash>/' (sibling to the
//! settings file, never next to the '.mmtl'):
//! - 'project.xml' - current in-memory 'Project' serialization
//! - 'inpaint/<file>.png' + 'inpaint_manifest.json' - current
//!   inpaint layers (the unsaved delta; sources NOT copied)
//! - 'meta.toml' - mmtl_path/saved_at_unix/source_mtime_unix/
//!   app_version/project_id, written last so torn writes are
//!   ignored by the reader
//!
//! Recovery: when a project finishes loading clean, the shell
//! checks (off-thread) for a fresher autosave and prompts.
//! Load merges the autosaved XML onto the just-loaded images
//! (paths remapped 1:1 by id) and decodes the manifest PNGs so
//! the shell can restore those inpaint layers into the
//! PageCache; Discard deletes the dir; manual save clears it.
//! Autosave never clears 'dirty' (crash recovery, not a save -
//! legacy parity).
//!
//! Threading: every function here is blocking filesystem work;
//! callers run them on the background executor with owned
//! snapshots. The '_in_root' variants root the store at an
//! explicit directory so tests never touch the real config dir.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use easyscanlate_model::{ImageId, Project};
use easyscanlate_mmtl::InpaintImageData;

/// Manifest entry mapping one autosaved PNG back to its patch.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct InpaintManifestEntry {
    file: String,
    image_id: u64,
    bounds: [f32; 4],
}

/// On-disk 'meta.toml' for one project's autosave dir (legacy
/// field layout, byte-compatible readers on both binaries).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct AutosaveMeta {
    pub(crate) mmtl_path: String,
    pub(crate) saved_at_unix: i64,
    pub(crate) source_mtime_unix: Option<i64>,
    pub(crate) app_version: String,
    /// Stable project identity; None for backups written
    /// before ids existed.
    #[serde(default)]
    pub(crate) project_id: Option<String>,
}

/// What the recovery check found (passed to the prompt dialog).
#[derive(Debug, Clone)]
pub(crate) struct AutosaveFound {
    pub(crate) dir: PathBuf,
    pub(crate) saved_at_display: String,
}

pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn source_mtime_unix(mmtl_path: &Path) -> Option<i64> {
    std::fs::metadata(mmtl_path)
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// Format unix seconds as 'YYYY-MM-DD HH:MM:SS UTC' without
/// extra deps (legacy 'format_saved_at' parity).
pub(crate) fn format_saved_at(unix: i64) -> String {
    if unix <= 0 {
        return "unknown time".to_string();
    }
    let secs = unix.max(0) as u64;
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days (days here is non-negative).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

/// Pure throttle (plan section 6.3: legacy 'handle_tick' logic
/// kept as a pure function): an enabled interval has elapsed
/// since the last attempt for a dirty, pathed, not-busy tab.
/// Loading/exporting/running are the caller's busy inputs
/// (legacy skipped them so a half-mutated project is never
/// snapshotted mid-frame).
pub(crate) fn should_autosave(
    enabled: bool,
    now_unix: i64,
    last_unix: i64,
    interval_secs: u64,
    dirty: bool,
    has_path: bool,
    busy: bool,
) -> bool {
    enabled
        && dirty
        && has_path
        && !busy
        && now_unix - last_unix >= interval_secs as i64
}

/// Write the lightweight delta for 'mmtl_path' under 'root'
/// (blocking; call on the background executor). 'meta.toml'
/// is written last so a torn write is ignored.
pub(crate) fn write_autosave_in_root(
    root: &Path,
    project: &Project,
    inpaint: &[InpaintImageData],
    mmtl_path: &Path,
    app_version: &str,
) -> Result<PathBuf, String> {
    let dir = easyscanlate_settings::autosave_dir_for_in_root(root, mmtl_path);
    std::fs::create_dir_all(dir.join("inpaint")).map_err(|e| e.to_string())?;
    let xml = easyscanlate_mmtl::to_xml_string(project).map_err(|e| e.to_string())?;
    // project.xml atomically.
    let tmp_xml = dir.join("project.xml.tmp");
    std::fs::write(&tmp_xml, xml.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp_xml, dir.join("project.xml")).map_err(|e| e.to_string())?;

    // Remove stale patches, then write current set + manifest.
    if let Ok(entries) = std::fs::read_dir(dir.join("inpaint")) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut manifest: Vec<InpaintManifestEntry> = Vec::with_capacity(inpaint.len());
    for (idx, patch) in inpaint.iter().enumerate() {
        let file = format!("{}_{idx}.png", patch.image_id.0);
        let rgba = image::RgbaImage::from_raw(patch.width, patch.height, patch.rgba.clone())
            .ok_or_else(|| "invalid rgba size".to_string())?;
        let mut buf = Vec::new();
        {
            use image::ImageEncoder;
            let enc = image::codecs::png::PngEncoder::new(&mut buf);
            enc.write_image(
                rgba.as_raw(),
                patch.width,
                patch.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| e.to_string())?;
        }
        let tmp = dir.join("inpaint").join(format!("{file}.tmp"));
        std::fs::write(&tmp, &buf).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dir.join("inpaint").join(&file)).map_err(|e| e.to_string())?;
        manifest.push(InpaintManifestEntry {
            file,
            image_id: patch.image_id.0,
            bounds: patch.bounds,
        });
    }
    let manifest_str = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    let tmp_man = dir.join("inpaint_manifest.json.tmp");
    std::fs::write(&tmp_man, manifest_str.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp_man, dir.join("inpaint_manifest.json")).map_err(|e| e.to_string())?;

    let meta = AutosaveMeta {
        mmtl_path: mmtl_path.to_string_lossy().to_string(),
        saved_at_unix: now_unix(),
        source_mtime_unix: source_mtime_unix(mmtl_path),
        app_version: app_version.to_string(),
        project_id: project.project_id().map(str::to_owned),
    };
    let meta_str = toml::to_string(&meta).map_err(|e| e.to_string())?;
    let tmp_meta = dir.join("meta.toml.tmp");
    std::fs::write(&tmp_meta, meta_str.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp_meta, dir.join("meta.toml")).map_err(|e| e.to_string())?;
    // The project may have moved since the last autosave:
    // drop any stale dir holding the same project id so
    // orphans don't accumulate.
    if let Some(pid) = project.project_id() {
        remove_stale_id_dirs(root, &dir, pid);
    }
    Ok(dir)
}

/// Write the delta at the settings autosave root
/// (production path; app version is this binary's package
/// version - informational in 'meta.toml' only).
pub(crate) fn write_autosave(
    project: &Project,
    inpaint: &[InpaintImageData],
    mmtl_path: &Path,
) -> Result<PathBuf, String> {
    write_autosave_in_root(
        &easyscanlate_settings::autosave_root(),
        project,
        inpaint,
        mmtl_path,
        env!("CARGO_PKG_VERSION"),
    )
}

/// Delete autosave dirs (other than 'keep_dir') under 'root'
/// whose 'meta.toml' carries the same project id - leftovers
/// from a move/rename. Best-effort.
fn remove_stale_id_dirs(root: &Path, keep_dir: &Path, project_id: &str) {
    if project_id.is_empty() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let dir = e.path();
        if dir == keep_dir {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(dir.join("meta.toml")) else {
            continue;
        };
        let Ok(meta): Result<AutosaveMeta, _> = toml::from_str(&text) else {
            continue;
        };
        if meta.project_id.as_deref() == Some(project_id) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Locate the autosave dir + meta for 'mmtl_path' under
/// 'root', if complete. Fast path is the hash dir for the
/// current path; fallback scans 'root' for a 'meta.toml'
/// with the same 'project_id' so a moved/renamed project
/// still finds its backup (newest wins on duplicate ids).
pub(crate) fn find_autosave_in_root(
    root: &Path,
    mmtl_path: &Path,
    project_id: Option<&str>,
) -> Option<(PathBuf, AutosaveMeta)> {
    let dir = easyscanlate_settings::autosave_dir_for_in_root(root, mmtl_path);
    if let Ok(meta_str) = std::fs::read_to_string(dir.join("meta.toml"))
        && let Ok(meta) = toml::from_str::<AutosaveMeta>(&meta_str)
        && dir.join("project.xml").exists()
    {
        // Fast path hits when the path (hence hash) is
        // unchanged, or for legacy backups without ids.
        if project_id.is_none_or(|pid| {
            meta.project_id.as_deref().is_none_or(|m| m == pid)
        }) {
            return Some((dir, meta));
        }
    }
    let wanted = project_id.filter(|s| !s.is_empty())?;
    find_autosave_by_id(root, &dir, wanted)
}

fn find_autosave_by_id(
    root: &Path,
    except_dir: &Path,
    project_id: &str,
) -> Option<(PathBuf, AutosaveMeta)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    let mut best: Option<(PathBuf, AutosaveMeta)> = None;
    for e in entries.flatten() {
        let dir = e.path();
        if dir == except_dir {
            continue;
        }
        let Ok(meta_str) = std::fs::read_to_string(dir.join("meta.toml")) else {
            continue;
        };
        let Ok(meta): Result<AutosaveMeta, _> = toml::from_str(&meta_str) else {
            continue;
        };
        if meta.project_id.as_deref() != Some(project_id) {
            continue;
        }
        if !dir.join("project.xml").exists() {
            continue;
        }
        let fresher = best
            .as_ref()
            .is_none_or(|(_, cur)| meta.saved_at_unix > cur.saved_at_unix);
        if fresher {
            best = Some((dir, meta));
        }
    }
    best
}

/// Locate the autosave for 'mmtl_path' at the settings root.
pub(crate) fn find_autosave(
    mmtl_path: &Path,
    project_id: Option<&str>,
) -> Option<(PathBuf, AutosaveMeta)> {
    find_autosave_in_root(
        &easyscanlate_settings::autosave_root(),
        mmtl_path,
        project_id,
    )
}

/// True when the autosave should prompt: it exists and is
/// newer than the last manual save (or the '.mmtl' is gone
/// but unsaved work survived).
pub(crate) fn is_fresher(meta: &AutosaveMeta, mmtl_path: &Path) -> bool {
    let Ok(md) = std::fs::metadata(mmtl_path) else {
        return true;
    };
    let Ok(modified) = md.modified() else {
        return true;
    };
    let mtime = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    meta.saved_at_unix > mtime
}

/// Recovery check payload: 'Some' carries the dir + display
/// time the prompt dialog shows. Blocking; background only.
pub(crate) fn find_fresher_autosave(
    mmtl_path: &Path,
    project_id: Option<&str>,
) -> Option<AutosaveFound> {
    find_autosave(mmtl_path, project_id)
        .filter(|(_, meta)| is_fresher(meta, mmtl_path))
        .map(|(dir, meta)| AutosaveFound {
            dir,
            saved_at_display: format_saved_at(meta.saved_at_unix),
        })
}

/// Delete the autosave dir for 'mmtl_path' under 'root'
/// (manual save / discard path), plus any orphan dir holding
/// the same project id (moved project).
pub(crate) fn clear_autosave_in_root(root: &Path, mmtl_path: &Path, project_id: Option<&str>) {
    let dir = easyscanlate_settings::autosave_dir_for_in_root(root, mmtl_path);
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        remove_stale_id_dirs(root, &dir, pid);
    }
}

/// Delete the autosave for 'mmtl_path' at the settings root.
pub(crate) fn clear_autosave(mmtl_path: &Path, project_id: Option<&str>) {
    clear_autosave_in_root(
        &easyscanlate_settings::autosave_root(),
        mmtl_path,
        project_id,
    );
}

/// Delete one autosave dir (the Discard path, where the
/// prompt already resolved the dir).
pub(crate) fn clear_autosave_dir(dir: &Path) {
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Load the autosaved 'project.xml' from 'dir' onto the
/// current images: 'current' pairs each live 'ImageId' with
/// the absolute path the just-loaded '.mmtl' extracted for
/// it, and ids must match 1:1 or the backup is stale (legacy
/// parity). Returns the rebuilt project (paths remapped, the
/// live project id/series preferred when the backup predates
/// them) and the decoded inpaint layers, ready to restore into
/// the editor's PageCache. Blocking; call on the background
/// executor.
///
/// The recovered patch metadata rides in 'project.xml'
/// ('inpaint_patches'); the manifest PNGs supply the pixels,
/// decoded here so a torn backup fails loudly instead of
/// recovering garbage.
pub(crate) fn load_autosave_project(
    dir: &Path,
    current: &[(ImageId, String)],
    fallback_project_id: Option<String>,
    fallback_series: Option<String>,
) -> Result<(Project, Vec<InpaintImageData>), String> {
    let xml = std::fs::read_to_string(dir.join("project.xml")).map_err(|e| e.to_string())?;
    let mut project: Project =
        easyscanlate_mmtl::from_xml_str(&xml).map_err(|e| e.to_string())?;
    // Remap autosaved image paths onto the just-loaded temp
    // absolute paths. Images are immutable: ids must match
    // 1:1 or the backup is stale.
    let id_to_path: HashMap<ImageId, String> = current.iter().cloned().collect();
    if project.image_count() != id_to_path.len() {
        return Err(format!(
            "image count mismatch (autosave {} vs open {})",
            project.image_count(),
            id_to_path.len()
        ));
    }
    let images: Vec<easyscanlate_model::ImageMeta> = project
        .images()
        .iter()
        .map(|m| {
            let path = id_to_path
                .get(&m.id)
                .cloned()
                .unwrap_or_else(|| m.path.clone());
            easyscanlate_model::ImageMeta {
                id: m.id,
                path,
                width: m.width,
                height: m.height,
            }
        })
        .collect();
    for m in &images {
        if !id_to_path.contains_key(&m.id) {
            return Err(format!("unknown image id {} in autosave", m.id.0));
        }
    }
    let ocr = std::mem::replace(
        &mut project.ocr,
        easyscanlate_model::OcrResult::from_raw(Vec::new(), 0),
    );
    let profiles = std::mem::take(&mut project.profiles);
    let styles = project.styles().clone();
    let view_quads = project.view_quads().clone();
    let extras = std::mem::take(&mut project.extras);
    let pid = project
        .project_id()
        .map(str::to_owned)
        .or(fallback_project_id);
    let series = project.series().map(str::to_owned).or(fallback_series);
    let next_image_id = images.iter().map(|m| m.id.0 + 1).max().unwrap_or(0);
    let project = Project::from_raw(
        pid,
        series,
        images,
        next_image_id,
        ocr,
        profiles,
        styles,
        view_quads,
        extras,
    );
    // Decode the inpaint delta into the layers the editor
    // restores into its PageCache.
    let manifest_str =
        std::fs::read_to_string(dir.join("inpaint_manifest.json")).map_err(|e| e.to_string())?;
    let manifest: Vec<InpaintManifestEntry> =
        serde_json::from_str(&manifest_str).map_err(|e| e.to_string())?;
    let mut layers = Vec::with_capacity(manifest.len());
    for entry in &manifest {
        let data =
            std::fs::read(dir.join("inpaint").join(&entry.file)).map_err(|e| e.to_string())?;
        let img = image::load_from_memory(&data)
            .map_err(|e| e.to_string())?
            .to_rgba8();
        let (width, height) = (img.width(), img.height());
        layers.push(InpaintImageData {
            image_id: ImageId(entry.image_id),
            bounds: entry.bounds,
            width,
            height,
            rgba: img.into_raw(),
        });
    }
    Ok((project, layers))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::Project;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{
        AutosaveMeta, clear_autosave_in_root, find_autosave_in_root, format_saved_at,
        is_fresher, load_autosave_project, should_autosave, write_autosave_in_root,
    };
    use crate::features::project::io::{InpaintSavePayload, resolve_inpaint_payload};
    use crate::features::project::page_cache::{PageCache, PageInpaintLayer};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-autosave-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp root");
        dir
    }

    fn sample_project() -> Project {
        let mut project = Project::new();
        project.add_image("page.png", 10.0, 20.0);
        project
    }

    #[test]
    fn format_saved_at_handles_epoch_and_known_times() {
        assert_eq!(format_saved_at(0), "unknown time");
        assert_eq!(format_saved_at(-5), "unknown time");
        // 2024-01-01T00:00:00Z.
        assert_eq!(format_saved_at(1_704_067_200), "2024-01-01 00:00:00 UTC");
        // One minute past the epoch.
        assert_eq!(format_saved_at(60), "1970-01-01 00:01:00 UTC");
    }

    #[test]
    fn throttle_requires_enabled_dirty_pathed_idle_and_elapsed() {
        assert!(should_autosave(true, 100, 0, 60, true, true, false));
        assert!(!should_autosave(false, 100, 0, 60, true, true, false));
        assert!(!should_autosave(true, 100, 0, 60, false, true, false));
        assert!(!should_autosave(true, 100, 0, 60, true, false, false));
        assert!(!should_autosave(true, 100, 0, 60, true, true, true));
        assert!(!should_autosave(true, 59, 0, 60, true, true, false));
        assert!(should_autosave(true, 60, 0, 60, true, true, false));
    }

    #[test]
    fn write_find_fresher_clear_round_trip() {
        let root = temp_root("roundtrip");
        let mmtl = root.join("chapter.mmtl");
        std::fs::write(&mmtl, b"fake").expect("mmtl fixture");
        let project = sample_project();
        let pid = project.project_id().map(str::to_owned);

        let dir = write_autosave_in_root(&root, &project, &[], &mmtl, "0.1.0")
            .expect("write autosave");
        assert!(dir.join("project.xml").exists());
        assert!(dir.join("meta.toml").exists());

        let (found_dir, meta) =
            find_autosave_in_root(&root, &mmtl, pid.as_deref()).expect("find autosave");
        assert_eq!(found_dir, dir);
        assert_eq!(meta.mmtl_path, mmtl.to_string_lossy());
        assert_eq!(meta.project_id, pid);
        // Strict-> comparison: the fixture file and the meta
        // share a wall-clock second, so bump the meta past it
        // instead of sleeping (dedicated missing/Newer cases
        // live in is_fresher_prompts_... below).
        let fresher_meta = AutosaveMeta {
            saved_at_unix: meta.saved_at_unix + 1,
            ..meta.clone()
        };
        assert!(is_fresher(&fresher_meta, &mmtl), "fresh autosave prompts");

        clear_autosave_in_root(&root, &mmtl, None);
        assert!(!dir.exists(), "clear removes the dir");
        assert!(find_autosave_in_root(&root, &mmtl, pid.as_deref()).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn load_autosave_remaps_paths_and_preserves_identity() {
        let root = temp_root("recover");
        let mmtl = root.join("chapter.mmtl");
        std::fs::write(&mmtl, b"fake").expect("mmtl fixture");
        let project = sample_project();
        let image_id = project.images()[0].id;
        let pid = project.project_id().map(str::to_owned);
        let inpaint = vec![easyscanlate_mmtl::InpaintImageData {
            image_id,
            bounds: [0.0, 0.0, 2.0, 2.0],
            width: 2,
            height: 2,
            rgba: vec![255u8; 16],
        }];
        let dir = write_autosave_in_root(&root, &project, &inpaint, &mmtl, "0.1.0")
            .expect("write autosave");

        let current = vec![(image_id, "C:/tmp/extracted/page.png".to_string())];
        let (recovered, layers) =
            load_autosave_project(&dir, &current, pid.clone(), None).expect("load autosave");
        assert_eq!(layers.len(), 1, "one inpaint layer decoded");
        assert_eq!(layers[0].image_id, image_id);
        assert_eq!(layers[0].bounds, [0.0, 0.0, 2.0, 2.0]);
        assert_eq!(layers[0].rgba, vec![255u8; 16], "recovered pixels match");
        assert_eq!(recovered.image_count(), 1);
        assert_eq!(
            recovered.images()[0].path, "C:/tmp/extracted/page.png",
            "autosaved path remapped onto the live extraction"
        );
        assert_eq!(recovered.project_id(), pid.as_deref());

        // Stale backup (image count mismatch) fails loudly.
        let stale = vec![
            (image_id, "a.png".to_string()),
            (easyscanlate_model::ImageId(99), "b.png".to_string()),
        ];
        assert!(
            load_autosave_project(&dir, &stale, None, None).is_err(),
            "count mismatch must not recover"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Acceptance (#254): an in-session patch (PageCache
    /// layer, no retained file) reaches the autosave payload
    /// and recovery returns the same pixels and bounds.
    #[gpui_kit::test]
    fn autosave_round_trips_in_session_layer_pixels(cx: &mut TestAppContext) {
        let root = temp_root("inpaintpixels");
        let mmtl = root.join("chapter.mmtl");
        std::fs::write(&mmtl, b"fake").expect("mmtl fixture");
        let mut project = sample_project();
        let image_id = project.images()[0].id;
        let bounds = [1.0, 2.0, 2.0, 1.0];
        let _ = project.add_inpaint_patch(image_id, bounds);
        let source = vec![200u8, 30, 90, 255, 10, 20, 30, 255];

        let cache = cx.new(|_| PageCache::new());
        cache.update(cx, |cache, cx| {
            cache.sync(&project.images().to_vec());
            let layer = PageInpaintLayer::from_rgba(bounds, None, 2, 1, source.clone());
            assert!(cache.append_inpaint_layer(image_id, layer, cx));
        });
        let pixels = cache.read_with(cx, |cache, _cx| cache.inpaint_pixels());
        let payload = InpaintSavePayload::from_cache(Vec::new(), pixels);
        let data = resolve_inpaint_payload(&project, &payload).expect("resolve payload");
        assert_eq!(data.len(), 1);

        let dir = write_autosave_in_root(&root, &project, &data, &mmtl, "0.1.0")
            .expect("write autosave");
        let current = vec![(image_id, project.images()[0].path.clone())];
        let (recovered, layers) = load_autosave_project(
            &dir,
            &current,
            project.project_id().map(str::to_owned),
            None,
        )
        .expect("recover");
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].image_id, image_id);
        assert_eq!(layers[0].bounds, bounds);
        assert_eq!(layers[0].width, 2);
        assert_eq!(layers[0].height, 1);
        assert_eq!(layers[0].rgba, source, "pixels match the in-session layer");
        assert_eq!(
            recovered.inpaint_patches()[0].bounds,
            bounds,
            "patch metadata survives recovery"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn is_fresher_prompts_when_mmtl_missing_and_not_when_newer_file() {
        let dir = temp_root("fresher");
        let missing = dir.join("gone.mmtl");
        let meta = AutosaveMeta {
            mmtl_path: missing.to_string_lossy().to_string(),
            saved_at_unix: 1,
            source_mtime_unix: None,
            app_version: "0.1.0".to_string(),
            project_id: None,
        };
        assert!(is_fresher(&meta, &missing), "missing .mmtl still prompts");
        // A file newer than the meta does not prompt.
        let present = dir.join("here.mmtl");
        std::fs::write(&present, b"x").expect("fixture");
        let future = AutosaveMeta {
            saved_at_unix: 0,
            ..meta.clone()
        };
        assert!(!is_fresher(&future, &present));
        let _ = std::fs::remove_dir_all(&dir);
    }
}