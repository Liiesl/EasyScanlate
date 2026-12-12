//! `.mmtl` disk layer for the GPUI editor (issue #134,
//! plan section 11.1): load/save/save-as serialization
//! through the kept-verbatim `easyscanlate-mmtl` crate,
//! moved out of `io.rs` (P4-02, issue #121) so the io
//! module's orchestration (pickers, dedup, status) and the
//! translation exchange (`translation_io.rs`) share one
//! disk seam.
//!
//! Inpaint pixels are packaged per patch (stable ImageId +
//! bounds, issue #254) from the PNG files retained by the last
//! load and the in-session PageCache layers: see
//! `InpaintSavePayload` and `resolve_inpaint_payload`.
//!
//! Save integration for translated entries: the whole
//! pure `Project` snapshot is serialized by the mmtl
//! crate - profile translation deltas and per-entry
//! styles included - so translations stored by the runs
//! (`translation.rs`, issue #133) and by translation
//! import (`translation_io.rs`) round-trip through save
//! and reopen unchanged. The save writes to a temporary
//! sibling file first and only replaces the destination
//! once the archive is complete, so a failed save (missing
//! page image, unwritable folder, undecodable inpaint)
//! leaves the previous `.mmtl` byte-for-byte intact
//! (issue #134 acceptance: errors do not corrupt the
//! project file).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use easyscanlate_mmtl::InpaintImageData;
use easyscanlate_model::{ImageId, Project};

use crate::features::project::page_cache::InpaintLayerPixels;

/// Retained sidecar files of a loaded project: the extracted
/// inpaint PNGs plus the opaque temp-dir guard that keeps the
/// extracted page images on disk for as long as the model
/// holds them. The guard is boxed `dyn` so this module never
/// names the `tempfile` type (the app crate has no direct
/// `tempfile` dependency; `mmtl` owns extraction).
pub(crate) struct LoadedAssets {
    inpaint_files: Vec<(ImageId, [f32; 4], PathBuf)>,
    _temp_guard: Box<dyn Send>,
}

impl LoadedAssets {
    /// Extracted inpaint PNG files as
    /// `(image_id, bounds, png_path)`, decoded back to pixels
    /// when a save packages them.
    pub(crate) fn inpaint_files(&self) -> &[(ImageId, [f32; 4], PathBuf)] {
        &self.inpaint_files
    }

    /// Forget the retained PNG belonging to one patch (issue
    /// #255). Save packages every retained file, so a patch
    /// deleted from the model must drop its pixels here too or
    /// the next save would write an orphan inpaint entry that
    /// reload pairs back with a patch. Returns whether a file
    /// was removed.
    pub(crate) fn forget_inpaint_file(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
    ) -> bool {
        let before = self.inpaint_files.len();
        self.inpaint_files
            .retain(|(id, b, _path)| !(*id == image_id && *b == bounds));
        before != self.inpaint_files.len()
    }
}

/// Inpaint pixels gathered for one save or autosave write: the
/// PNG files retained from the last `.mmtl` load plus the
/// PageCache layers created in-session, already copied out as
/// RGBA on the foreground. The blocking write resolves both
/// against the project's patch list, so every patch keeps its
/// own pixels and stable ImageId association.
#[derive(Debug, Clone, Default)]
pub(crate) struct InpaintSavePayload {
    /// PNG files retained from the last load (decoded on the
    /// background executor).
    pub(crate) retained_files: Vec<(ImageId, [f32; 4], PathBuf)>,
    /// In-session layers as RGBA, keyed by ImageId + bounds.
    pub(crate) cache_layers: Vec<InpaintImageData>,
}

impl InpaintSavePayload {
    /// Assemble from the model's retained files and a
    /// foreground `PageCache::inpaint_pixels` snapshot.
    pub(crate) fn from_cache(
        retained_files: Vec<(ImageId, [f32; 4], PathBuf)>,
        cache_pixels: Vec<InpaintLayerPixels>,
    ) -> Self {
        Self {
            retained_files,
            cache_layers: cache_pixels
                .into_iter()
                .map(|pixels| InpaintImageData {
                    image_id: pixels.image_id(),
                    bounds: pixels.bounds(),
                    width: pixels.width(),
                    height: pixels.height(),
                    rgba: pixels.rgba().to_vec(),
                })
                .collect(),
        }
    }
}

/// One `.mmtl` loaded off-thread, ready to swap into a
/// `ProjectModel` (see `ProjectModel::replace_loaded_project`).
pub(crate) struct LoadedProject {
    pub(crate) project: Project,
    pub(crate) path: PathBuf,
    pub(crate) assets: LoadedAssets,
}

/// Load and extract `.mmtl` at `path` (blocking; call on the
/// background executor). The returned project keeps its
/// extracted temp dir alive inside `assets`.
pub(crate) fn load_project_from_disk(path: &Path) -> Result<LoadedProject, String> {
    let result = easyscanlate_mmtl::load_mmtl(path)?;
    Ok(LoadedProject {
        project: result.project,
        path: path.to_path_buf(),
        assets: LoadedAssets {
            inpaint_files: result.inpaint_files,
            _temp_guard: Box::new(result.temp_dir),
        },
    })
}

/// Append `.mmtl` when the extension is missing, mirroring
/// `save_mmtl`'s own rule so the path recorded on the model
/// always names the file actually written.
pub(crate) fn normalize_mmtl_path(path: &Path) -> PathBuf {
    let has_mmtl_ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        == Some("mmtl".to_string());
    if has_mmtl_ext {
        path.to_path_buf()
    } else {
        let mut owned = path.as_os_str().to_owned();
        owned.push(".mmtl");
        PathBuf::from(owned)
    }
}

/// Decode retained inpaint PNG files into the pixel payloads
/// `save_mmtl` packages. Read/decode failures fail the save
/// (dirty stays set) instead of silently dropping pixels.
fn decode_inpaint_files(
    files: &[(ImageId, [f32; 4], PathBuf)],
) -> Result<Vec<InpaintImageData>, String> {
    let mut out = Vec::with_capacity(files.len());
    for (image_id, bounds, png_path) in files {
        let img = image::open(png_path)
            .map_err(|e| format!("read inpaint {png_path:?}: {e}"))?
            .to_rgba8();
        let (width, height) = (img.width(), img.height());
        out.push(InpaintImageData {
            image_id: *image_id,
            bounds: *bounds,
            width,
            height,
            rgba: img.into_raw(),
        });
    }
    Ok(out)
}

/// Take the first candidate whose bounds match (per-image
/// order is the association fallback for duplicate bounds).
fn take_matching(
    candidates: Option<&mut Vec<InpaintImageData>>,
    bounds: [f32; 4],
) -> Option<InpaintImageData> {
    let candidates = candidates?;
    let pos = candidates
        .iter()
        .position(|candidate| candidate.bounds == bounds)?;
    Some(candidates.remove(pos))
}

/// Transparent pixels that keep a metadata-only patch's
/// per-image slot aligned in the archive: the loader maps PNGs
/// back to patches by per-image ordinal, so a gap would shift
/// every later patch's pixels onto the wrong patch. Dimensions
/// follow the patch bounds.
fn transparent_placeholder(patch: &easyscanlate_model::InpaintPatch) -> InpaintImageData {
    let width = patch.bounds[2].round().max(1.0) as u32;
    let height = patch.bounds[3].round().max(1.0) as u32;
    InpaintImageData {
        image_id: patch.image_id,
        bounds: patch.bounds,
        width,
        height,
        rgba: vec![0; width as usize * height as usize * 4],
    }
}

/// Resolve the save payload against `project`'s patch list, in
/// patch order: each patch takes its in-session PageCache layer
/// (same ImageId + bounds) first, then its retained PNG from the
/// last load. Retained files no patch claims (a deleted patch)
/// are not written, so a delete is never resurrected by the next
/// save. A patch with neither source keeps its metadata only;
/// when a sibling patch on the same image does have pixels, it
/// gets a transparent placeholder instead so the loader's
/// per-image patch/PNG ordinal association stays intact.
pub(crate) fn resolve_inpaint_payload(
    project: &Project,
    payload: &InpaintSavePayload,
) -> Result<Vec<InpaintImageData>, String> {
    let patches = project.inpaint_patches();
    if patches.is_empty() {
        return Ok(Vec::new());
    }
    let retained = decode_inpaint_files(&payload.retained_files)?;
    let mut retained_by_image: HashMap<ImageId, Vec<InpaintImageData>> = HashMap::new();
    for data in retained {
        retained_by_image.entry(data.image_id).or_default().push(data);
    }
    let mut layers_by_image: HashMap<ImageId, Vec<InpaintImageData>> = HashMap::new();
    for data in &payload.cache_layers {
        layers_by_image
            .entry(data.image_id)
            .or_default()
            .push(data.clone());
    }
    let mut resolved: Vec<Option<InpaintImageData>> = Vec::with_capacity(patches.len());
    let mut images_with_pixels: HashSet<ImageId> = HashSet::new();
    for patch in patches {
        let image_id = patch.image_id;
        let data = take_matching(layers_by_image.get_mut(&image_id), patch.bounds)
            .or_else(|| take_matching(retained_by_image.get_mut(&image_id), patch.bounds));
        if data.is_some() {
            images_with_pixels.insert(image_id);
        }
        resolved.push(data);
    }
    let mut out = Vec::new();
    for (patch, data) in patches.iter().zip(resolved) {
        match data {
            Some(data) => out.push(data),
            None if images_with_pixels.contains(&patch.image_id) => {
                out.push(transparent_placeholder(patch));
            }
            None => {}
        }
    }
    Ok(out)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A unique scratch sibling of `dest` in the same directory
/// (so the final rename stays on one filesystem), named
/// `.easyscanlate-save-<pid>-<n>.mmtl`: the `.mmtl` suffix
/// keeps `save_mmtl` from appending a second extension.
fn temp_sibling(dest: &Path, spare: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        ".easyscanlate-{spare}-{}-{n}.mmtl",
        std::process::id()
    );
    match dest.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Replace `dest` with the finished archive at `tmp`,
/// keeping the previous file restorable until the new one
/// is in place: `dest` is first renamed aside, `tmp` takes
/// its place, and a failed second rename puts the original
/// back. The backup is removed on success.
fn replace_atomically(tmp: &Path, dest: &Path) -> Result<(), String> {
    if !dest.exists() {
        return std::fs::rename(tmp, dest)
            .map_err(|e| format!("write {}: {e}", dest.display()));
    }
    let backup = temp_sibling(dest, "backup");
    std::fs::rename(dest, &backup)
        .map_err(|e| format!("write {}: {e}", dest.display()))?;
    match std::fs::rename(tmp, dest) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::rename(&backup, dest);
            Err(format!("write {}: {e}", dest.display()))
        }
    }
}

/// Save `project` to `dest` (blocking; call on the background
/// executor), packaging the inpaint pixels resolved from the
/// payload's retained files and in-session cache layers.
/// Returns the normalized destination actually written.
///
/// The archive is built in a temporary sibling file and
/// atomically replaced over `dest` only when complete, so
/// any failure (missing page image in the mmtl crate's zip
/// write, undecodable inpaint, unwritable folder) leaves a
/// pre-existing `dest` untouched. The snapshot clone
/// carries the on-disk identity even for legacy files with
/// no id yet; the model stamps its own copy in
/// `save`/`begin_save_as` before snapshotting.
pub(crate) fn save_project_to_disk(
    project: &Project,
    payload: &InpaintSavePayload,
    dest: &Path,
) -> Result<PathBuf, String> {
    let dest = normalize_mmtl_path(dest);
    let mut project = project.clone();
    project.ensure_project_id();
    let inpaint = resolve_inpaint_payload(&project, payload)?;
    let tmp = temp_sibling(&dest, "save");
    let written = easyscanlate_mmtl::save_mmtl(&project, &inpaint, &tmp).and_then(|()| {
        replace_atomically(&tmp, &dest)?;
        Ok(dest.clone())
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::{
        EntryId, EntrySource, EntryStyle, ModelEvent, NewEntry, ProfileId, Project, Quad,
        TextAlign,
    };

    use super::{
        InpaintSavePayload, load_project_from_disk, normalize_mmtl_path, replace_atomically,
        resolve_inpaint_payload, save_project_to_disk, temp_sibling,
    };

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Unique scratch dir per test (parallel tests share the
    /// process), removed best-effort by the caller at the end.
    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-mmtl-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_tiny_png(path: &Path) {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .save(path)
            .expect("write tiny png");
    }

    /// One image + one OCR entry with a non-default style
    /// and a translation delta in its own profile.
    fn styled_project(png: &Path) -> (Project, EntryId, ProfileId) {
        let mut project = Project::new();
        let image_id = project.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0);
        let quad = Quad {
            points: [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
        };
        let event = project
            .append_ocr_for_image_with_event(
                image_id,
                vec![NewEntry {
                    source: EntrySource::AutoOcr,
                    text: "raw ocr".to_string(),
                    score: 0.9,
                    quad,
                }],
            )
            .expect("entry appended");
        let ModelEvent::EntriesAdded { ids, .. } = event else {
            panic!("expected EntriesAdded, got {event:?}");
        };
        let entry_id = ids[0];
        let (profile_id, _created) = project.create_profile_with_event("EN");
        let _selected = project.select_profile_with_event(profile_id);
        let _translated =
            project.set_translation_with_event(entry_id, Some("Hello".to_string()));
        let mut style = EntryStyle::default();
        style.font_size = 21.5;
        style.line_height = 1.35;
        style.bold = true;
        style.italic = true;
        style.text_color = [10, 20, 30, 40];
        style.text_align = TextAlign::Center;
        let _styled = project.set_entry_style_with_event(entry_id, style);
        (project, entry_id, profile_id)
    }

    /// Acceptance: a saved `.mmtl` reopens with the
    /// translated text and the entry style (issue #134).
    #[test]
    fn save_then_load_round_trips_translation_and_style() {
        let dir = temp_dir("styleroundtrip");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let (project, entry_id, profile_id) = styled_project(&png);
        let dest = dir.join("chapter.mmtl");

        let saved = save_project_to_disk(&project, &InpaintSavePayload::default(), &dest)
            .expect("save");
        assert_eq!(saved, dest);
        assert!(dest.exists(), "file written");

        let loaded = load_project_from_disk(&dest).expect("load");
        assert_eq!(
            loaded.project.display_text_for(entry_id),
            Some("Hello"),
            "translation in the selected profile round-trips"
        );
        assert_eq!(
            loaded.project.profiles.selected_id(),
            profile_id,
            "selected profile round-trips"
        );
        let style = loaded
            .project
            .styles()
            .get(&entry_id)
            .expect("entry style round-trips");
        assert_eq!(style.font_size, 21.5);
        assert_eq!(style.line_height, 1.35);
        assert!(style.bold);
        assert!(style.italic);
        assert_eq!(style.text_color, [10, 20, 30, 40]);
        assert_eq!(style.text_align, TextAlign::Center);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#254): the save payload keeps each patch's
    /// own pixels with a stable ImageId + bounds association -
    /// a retained PNG for a loaded patch, PageCache layers for
    /// in-session patches, in model patch order - and a
    /// retained file no surviving patch claims (a deleted
    /// patch) is not written back.
    #[test]
    fn save_payload_keeps_patch_association_and_drops_orphans() {
        use easyscanlate_mmtl::InpaintImageData;

        let dir = temp_dir("payloadassociation");
        let page_a = dir.join("page-a.png");
        let page_b = dir.join("page-b.png");
        write_tiny_png(&page_a);
        write_tiny_png(&page_b);
        let mut project = Project::new();
        let image_a = project.add_image(page_a.to_string_lossy().into_owned(), 2.0, 2.0);
        let image_b = project.add_image(page_b.to_string_lossy().into_owned(), 2.0, 2.0);
        let bounds_loaded = [0.0, 0.0, 1.0, 1.0];
        let bounds_cached_a = [1.0, 0.0, 1.0, 1.0];
        let bounds_placeholder = [0.0, 1.0, 1.0, 1.0];
        let bounds_cached_b = [0.0, 0.0, 2.0, 1.0];
        let _ = project.add_inpaint_patch(image_a, bounds_loaded);
        let _ = project.add_inpaint_patch(image_a, bounds_cached_a);
        let _ = project.add_inpaint_patch(image_b, bounds_placeholder);
        let _ = project.add_inpaint_patch(image_b, bounds_cached_b);

        let retained_png = dir.join("retained.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .save(&retained_png)
            .expect("retained fixture");
        let orphan_png = dir.join("orphan.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 200, 200, 255]))
            .save(&orphan_png)
            .expect("orphan fixture");
        let payload = InpaintSavePayload {
            retained_files: vec![
                (image_a, bounds_loaded, retained_png),
                (image_a, [9.0, 9.0, 1.0, 1.0], orphan_png),
            ],
            cache_layers: vec![
                InpaintImageData {
                    image_id: image_a,
                    bounds: bounds_cached_a,
                    width: 1,
                    height: 1,
                    rgba: vec![40, 50, 60, 255],
                },
                InpaintImageData {
                    image_id: image_b,
                    bounds: bounds_cached_b,
                    width: 2,
                    height: 1,
                    rgba: vec![70, 80, 90, 255, 100, 110, 120, 255],
                },
            ],
        };

        let resolved = resolve_inpaint_payload(&project, &payload).expect("resolve");
        assert_eq!(resolved.len(), 4, "one payload entry per surviving patch");
        assert_eq!(
            resolved
                .iter()
                .map(|data| data.bounds)
                .collect::<Vec<_>>(),
            vec![
                bounds_loaded,
                bounds_cached_a,
                bounds_placeholder,
                bounds_cached_b
            ],
            "payload order follows the model patch list"
        );

        let dest = dir.join("chapter.mmtl");
        save_project_to_disk(&project, &payload, &dest).expect("save");
        let loaded = load_project_from_disk(&dest).expect("load");
        let files = loaded.assets.inpaint_files();
        assert_eq!(files.len(), 4, "the orphan file is not resurrected");
        let decoded = |expected_image: easyscanlate_model::ImageId, bounds: [f32; 4]| {
            let (image_id, _, path) = files
                .iter()
                .find(|(_, candidate, _)| *candidate == bounds)
                .expect("file for bounds");
            assert_eq!(*image_id, expected_image);
            image::open(path)
                .expect("decode inpaint png")
                .to_rgba8()
                .into_raw()
        };
        assert_eq!(decoded(image_a, bounds_loaded), vec![10, 20, 30, 255]);
        assert_eq!(decoded(image_a, bounds_cached_a), vec![40, 50, 60, 255]);
        assert_eq!(
            decoded(image_b, bounds_placeholder),
            vec![0, 0, 0, 0],
            "the metadata-only patch keeps a transparent slot"
        );
        assert_eq!(
            decoded(image_b, bounds_cached_b),
            vec![70, 80, 90, 255, 100, 110, 120, 255]
        );
        assert_eq!(
            loaded
                .project
                .inpaint_patches()
                .iter()
                .map(|patch| patch.bounds)
                .collect::<Vec<_>>(),
            vec![
                bounds_loaded,
                bounds_cached_a,
                bounds_placeholder,
                bounds_cached_b
            ],
            "reopened patch metadata keeps its bounds"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: a failed save does not corrupt the
    /// project file (issue #134). The archive is built in a
    /// temp sibling, so the missing-image failure leaves the
    /// previous `.mmtl` byte-for-byte intact and loadable,
    /// with no scratch files left behind.
    #[test]
    fn failed_save_leaves_existing_file_intact() {
        let dir = temp_dir("nocorrupt");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let (project, entry_id, _profile_id) = styled_project(&png);
        let dest = dir.join("chapter.mmtl");
        save_project_to_disk(&project, &InpaintSavePayload::default(), &dest)
            .expect("good save");
        let good_bytes = std::fs::read(&dest).expect("read good archive");

        // Same shape, but the page image is gone: the mmtl
        // crate fails mid-zip, after creating its output.
        let mut broken = Project::new();
        broken.add_image(
            dir.join("missing-page.png").to_string_lossy().into_owned(),
            2.0,
            2.0,
        );
        let err = save_project_to_disk(&broken, &InpaintSavePayload::default(), &dest)
            .expect_err("missing page image must fail the save");
        assert!(!err.is_empty(), "failure is reported: {err}");

        assert_eq!(
            std::fs::read(&dest).expect("dest still readable"),
            good_bytes,
            "failed save must not truncate or rewrite the existing file"
        );
        let loaded = load_project_from_disk(&dest).expect("old archive still loads");
        assert_eq!(loaded.project.display_text_for(entry_id), Some("Hello"));

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .expect("list scratch dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".easyscanlate-"))
            .collect();
        assert!(leftovers.is_empty(), "no temp siblings left: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The replace step: over an existing file the backup
    /// dance keeps the original restorable, and a missing
    /// destination is a plain rename.
    #[test]
    fn replace_atomically_swaps_and_preserves() {
        let dir = temp_dir("replace");
        let dest = dir.join("chapter.mmtl");
        std::fs::write(&dest, b"old").expect("write dest");

        let tmp = temp_sibling(&dest, "save");
        std::fs::write(&tmp, b"new").expect("write tmp");
        replace_atomically(&tmp, &dest).expect("replace over existing");
        assert_eq!(std::fs::read(&dest).expect("read dest"), b"new");
        assert!(!tmp.exists(), "tmp consumed by the rename");

        let fresh = dir.join("fresh.mmtl");
        let tmp = temp_sibling(&fresh, "save");
        std::fs::write(&tmp, b"fresh").expect("write tmp");
        replace_atomically(&tmp, &fresh).expect("replace onto missing dest");
        assert_eq!(std::fs::read(&fresh).expect("read fresh"), b"fresh");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pure layer: the `.mmtl` extension rule matches
    /// `save_mmtl` (append when missing, case-insensitive keep).
    #[test]
    fn normalize_appends_mmtl_only_when_missing() {
        assert_eq!(
            normalize_mmtl_path(Path::new("chapter")),
            PathBuf::from("chapter.mmtl")
        );
        assert_eq!(
            normalize_mmtl_path(Path::new("chapter.mmtl")),
            PathBuf::from("chapter.mmtl")
        );
        assert_eq!(
            normalize_mmtl_path(Path::new("chapter.MMTL")),
            PathBuf::from("chapter.MMTL")
        );
    }
}