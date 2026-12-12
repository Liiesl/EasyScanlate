//! Create-project core for the New Project dialog (issue #251).
//!
//! The dialog validates the form and emits a
//! [`NewProjectCreateRequest`]; this module turns that request into a
//! saved `.mmtl` project. It owns the blocking part so the shell can
//! run it on the background executor: resolve the source images,
//! probe their dimensions, build the pure [`Project`] (series
//! assigned), choose a destination, and write the archive through the
//! one project disk seam (`features::project::io::save_project_to_disk`).
//!
//! Destination: the dialog's "Save to" field (NP-01, legacy
//! project_location) supplies the chosen `.mmtl` path in the request.
//! This module normalizes the extension and appends a ` (n)` suffix
//! when that file already exists, so an explicit pick never
//! overwrites an existing project. The shell opens the saved file
//! through the normal document-tab loader, which records it in
//! recents/series.
//!
//! Language: the request carries the validated canonical original
//! language (Korean/Japanese/Chinese). The pure `Project` has no
//! language field (legacy parity: the Iced app carried
//! `original_lang` only as dialog state, and `mmtl` exposes legacy
//! `original_language` metadata read-only on import), so the created
//! file cannot persist it here; the value is still consumed by the
//! completion status and remains available to later project metadata
//! work.

use std::path::{Path, PathBuf};

use easyscanlate_model::Project;

use crate::features::project::io::{
    InpaintSavePayload, normalize_mmtl_path, save_project_to_disk,
};

use super::dialog::NewProjectCreateRequest;
use super::intake::{clean_path_text, resolve_path, sort_image_paths};

/// Fallback file stem when the typed name sanitizes away.
const FALLBACK_FILE_STEM: &str = "project";

/// One saved project produced by [`create_project`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CreatedProject {
    /// The normalized `.mmtl` path actually written.
    pub(crate) path: PathBuf,
    /// How many readable source images the project contains.
    pub(crate) image_count: usize,
    /// Canonical original language carried through from the request.
    pub(crate) language: String,
}

/// Whether a character cannot appear in a Windows file name (the
/// strict common set; the app runs on Windows and Linux).
fn is_invalid_file_char(character: char) -> bool {
    matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        || character.is_control()
}

/// Sanitize the typed project name into a file stem: invalid file
/// characters become underscores, surrounding whitespace and dots are
/// trimmed, and an empty result falls back to `project` (legacy
/// create naming; never the underscore scheme translation exports
/// use).
pub(crate) fn safe_project_file_stem(name: &str) -> String {
    let sanitized: String = name
        .trim()
        .chars()
        .map(|character| {
            if is_invalid_file_char(character) {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = sanitized.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        FALLBACK_FILE_STEM.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Source images for the request: intake-supplied candidates win;
/// otherwise the typed/pasted path is resolved exactly like the
/// dialog's Load path route (image file or non-recursive folder
/// scan), then all paths are natural-sorted and deduplicated.
fn source_images(request: &NewProjectCreateRequest) -> Result<Vec<PathBuf>, String> {
    let mut images = if request.images.is_empty() {
        let raw = clean_path_text(&request.path);
        if raw.is_empty() {
            return Err("No source images selected.".to_string());
        }
        resolve_path(Path::new(&raw))?
    } else {
        request.images.clone()
    };
    sort_image_paths(&mut images);
    images.dedup();
    Ok(images)
}

/// The chosen `.mmtl` path (extension normalized), then
/// `<stem> (1).mmtl`, ... in the same folder until an unused name is
/// found. Never overwrites an existing project file (legacy
/// handle_create unique_dest parity).
fn unique_destination(destination: &Path) -> PathBuf {
    let destination = normalize_mmtl_path(destination);
    if !destination.exists() {
        return destination;
    }
    let parent = destination.parent().unwrap_or_else(|| Path::new(""));
    let stem = destination
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("project");
    let extension = destination
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("mmtl");
    let mut suffix = 1u32;
    loop {
        let candidate = parent.join(format!("{stem} ({suffix}).{extension}"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

/// Probe image dimensions without decoding pixels. Unreadable files
/// are skipped (legacy `handle_create` parity); the caller fails only
/// when nothing readable remains.
fn readable_dimensions(images: &[PathBuf]) -> Vec<(PathBuf, f32, f32)> {
    images
        .iter()
        .filter_map(|path| {
            image::ImageReader::open(path)
                .ok()?
                .into_dimensions()
                .ok()
                .map(|(width, height)| (path.clone(), width as f32, height as f32))
        })
        .collect()
}

/// Build and save the project for a validated create request. Blocking
/// (dimension probes and the zip write): call on the background
/// executor. Returns the written path plus the page count and the
/// request's original language for the completion status.
pub(crate) fn create_project(
    request: &NewProjectCreateRequest,
) -> Result<CreatedProject, String> {
    let images = source_images(request)?;
    let pages = readable_dimensions(&images);
    if pages.is_empty() {
        return Err("No readable images found.".to_string());
    }
    let destination = unique_destination(&request.destination);
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| "Couldn't determine where to save the project.".to_string())?;
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("create {}: {error}", directory.display()))?;

    let mut project = Project::new();
    project.set_series(request.series.clone());
    for (path, width, height) in &pages {
        project.add_image(path.to_string_lossy().into_owned(), *width, *height);
    }
    let path = save_project_to_disk(
        &project,
        &InpaintSavePayload::default(),
        &destination,
    )?;
    Ok(CreatedProject {
        path,
        image_count: pages.len(),
        language: request.language.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use gpui_kit::SharedString;

    use super::{create_project, safe_project_file_stem};
    use crate::features::project::io::load_project_from_disk;
    use crate::features::home::new_project::dialog::NewProjectCreateRequest;

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-create-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_png(path: &Path, width: u32, height: u32) {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([10, 20, 30, 255]),
        ))
        .save(path)
        .expect("write png");
    }

    fn request(name: &str, path: &str, destination: &Path) -> NewProjectCreateRequest {
        NewProjectCreateRequest {
            name: name.to_string(),
            path: path.to_string(),
            destination: destination.to_path_buf(),
            series: Some("Solo".to_string()),
            language: SharedString::from("Japanese"),
            images: Vec::new(),
        }
    }

    #[test]
    fn safe_stem_replaces_invalid_characters_and_falls_back() {
        assert_eq!(safe_project_file_stem("Chapter 1"), "Chapter 1");
        assert_eq!(safe_project_file_stem("a/b:c*d?"), "a_b_c_d_");
        assert_eq!(safe_project_file_stem("  ...  "), "project");
        assert_eq!(safe_project_file_stem(""), "project");
    }

    /// Acceptance core: a folder of images becomes a saved .mmtl with
    /// every page, its probed dimensions, and the request's series.
    /// Language is carried in the result (the pure Project has no
    /// language slot - see the module docs).
    #[test]
    fn create_project_saves_folder_images_with_dimensions_and_series() {
        let dir = temp_dir("folder");
        write_png(&dir.join("2.png"), 4, 3);
        write_png(&dir.join("10.png"), 6, 5);

        let created = create_project(&request(
            "Chapter 1",
            &dir.to_string_lossy(),
            &dir.join("Chapter 1.mmtl"),
        ))
        .expect("project created");
        assert_eq!(created.image_count, 2);
        assert_eq!(created.language, "Japanese");
        assert_eq!(created.path, dir.join("Chapter 1.mmtl"));
        assert!(created.path.exists(), "the .mmtl was written");

        let loaded = load_project_from_disk(&created.path).expect("created project loads");
        assert_eq!(loaded.project.series(), Some("Solo"));
        assert_eq!(loaded.project.image_count(), 2);
        let dimensions: Vec<(f32, f32)> = loaded
            .project
            .images()
            .iter()
            .map(|image| (image.width, image.height))
            .collect();
        assert_eq!(dimensions, vec![(4.0, 3.0), (6.0, 5.0)]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A second create in the same folder never overwrites the first
    /// project: the destination takes the ` (1)` suffix.
    #[test]
    fn create_project_never_overwrites_an_existing_file() {
        let dir = temp_dir("unique");
        write_png(&dir.join("001.png"), 2, 2);

        let destination = dir.join("Chapter.mmtl");
        let first = create_project(&request("Chapter", &dir.to_string_lossy(), &destination))
            .expect("first project");
        let second = create_project(&request("Chapter", &dir.to_string_lossy(), &destination))
            .expect("second project");
        assert_ne!(first.path, second.path);
        assert_eq!(second.path, dir.join("Chapter (1).mmtl"));
        assert!(first.path.exists() && second.path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Intake-supplied candidate images win over the typed path and
    /// are sorted/deduplicated before probing.
    #[test]
    fn create_project_uses_intake_images_and_dedups() {
        let dir = temp_dir("candidates");
        let a = dir.join("a.png");
        let b = dir.join("b.png");
        write_png(&a, 3, 3);
        write_png(&b, 5, 5);

        let mut create = request("Candidates", "", &dir.join("Candidates.mmtl"));
        create.images = vec![b.clone(), a.clone(), a.clone()];
        let created = create_project(&create).expect("project created");
        assert_eq!(created.image_count, 2);
        assert_eq!(created.path, dir.join("Candidates.mmtl"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NP-01: the "Save to" path chosen in the dialog is honored even
    /// when it is outside the source folder, and a missing .mmtl
    /// extension is appended.
    #[test]
    fn create_project_writes_to_the_chosen_destination() {
        let source = temp_dir("chosen-source");
        let target = temp_dir("chosen-target");
        write_png(&source.join("001.png"), 3, 2);
        let chosen = target.join("Exports").join("Solo");
        std::fs::create_dir_all(chosen.parent().expect("target parent")).expect("exports dir");

        let created = create_project(&request("Solo", &source.to_string_lossy(), &chosen))
            .expect("project created");
        assert_eq!(created.path, target.join("Exports").join("Solo.mmtl"));
        assert!(created.path.exists(), "the chosen .mmtl was written");

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&target);
    }
}
