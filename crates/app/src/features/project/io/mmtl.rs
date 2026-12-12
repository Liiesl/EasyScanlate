//! `.mmtl` disk layer for the GPUI editor (issue #134,
//! plan section 11.1): load/save/save-as serialization
//! through the kept-verbatim `easyscanlate-mmtl` crate,
//! moved out of `io.rs` (P4-02, issue #121) so the io
//! module's orchestration (pickers, dedup, status) and the
//! translation exchange (`translation_io.rs`) share one
//! disk seam.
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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use easyscanlate_mmtl::InpaintImageData;
use easyscanlate_model::{ImageId, Project};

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
    /// at save time.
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
/// executor), packaging inpaint pixels decoded from the
/// retained `inpaint_files`. Returns the normalized
/// destination actually written.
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
    inpaint_files: &[(ImageId, [f32; 4], PathBuf)],
    dest: &Path,
) -> Result<PathBuf, String> {
    let dest = normalize_mmtl_path(dest);
    let mut project = project.clone();
    project.ensure_project_id();
    let inpaint = decode_inpaint_files(inpaint_files)?;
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
        load_project_from_disk, normalize_mmtl_path, replace_atomically, save_project_to_disk,
        temp_sibling,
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

        let saved = save_project_to_disk(&project, &[], &dest).expect("save");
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
        save_project_to_disk(&project, &[], &dest).expect("good save");
        let good_bytes = std::fs::read(&dest).expect("read good archive");

        // Same shape, but the page image is gone: the mmtl
        // crate fails mid-zip, after creating its output.
        let mut broken = Project::new();
        broken.add_image(
            dir.join("missing-page.png").to_string_lossy().into_owned(),
            2.0,
            2.0,
        );
        let err = save_project_to_disk(&broken, &[], &dest)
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