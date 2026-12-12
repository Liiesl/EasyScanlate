//! Create-project core for the New Project dialog (issue #251).
//!
//! The dialog validates the form and emits a
//! [`NewProjectCreateRequest`]; this module turns that request into a
//! saved `.mmtl` project. It owns the blocking part so the shell can
//! run it on the background executor: resolve the source images,
//! probe their dimensions, build the pure [`Project`] (series
//! assigned), resolve the picked destination, and write the archive
//! through the one project disk seam
//! (`features::project::io::save_project_to_disk`).
//!
//! Destination (NP-01): the request carries the .mmtl path the user
//! picked through the dialog's "Save to" field (legacy Iced
//! `project_location`). The extension is appended when the save
//! dialog omitted it, and a ` (n)` suffix is used when that file
//! already exists, so a create never overwrites another project. The
//! shell opens the saved file through the normal document-tab loader,
//! which records it in recents/series.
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

use crate::features::project::io::{InpaintSavePayload, save_project_to_disk};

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

/// The picked save path with a `.mmtl` extension (legacy
/// handle_create appended one when the save dialog omitted it;
/// the extension check is case-insensitive).
fn with_project_extension(path: &Path) -> PathBuf {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mmtl"))
    {
        return path.to_path_buf();
    }
    let mut os = path.as_os_str().to_owned();
    os.push(".mmtl");
    PathBuf::from(os)
}

/// The chosen destination, then `<stem> (1).mmtl`, ... beside it until
/// an unused name is found. Never overwrites an existing project file.
fn unique_destination(path: &Path) -> PathBuf {
    let destination = with_project_extension(path);
    if !destination.exists() {
        return destination;
    }
    let parent = destination.parent().unwrap_or_else(|| Path::new(""));
    let stem = destination
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(FALLBACK_FILE_STEM);
    let mut suffix = 1u32;
    loop {
        let candidate = parent.join(format!("{stem} ({suffix}).mmtl"));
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
    if let Some(directory) = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("create {}: {error}", directory.display()))?;
    }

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

    /// Acceptance core: a folder of images becomes a saved .mmtl at
    /// the picked "Save to" location (NP-01) with every page, its
    /// probed dimensions, and the request's series. Language is
    /// carried in the result (the pure Project has no language slot
    /// - see the module docs).
    #[test]
    fn create_project_saves_folder_images_to_the_chosen_destination() {
        let src = temp_dir("folder-src");
        let out = temp_dir("folder-out");
        write_png(&src.join("2.png"), 4, 3);
        write_png(&src.join("10.png"), 6, 5);
        let destination = out.join("Chapter 1");

        let created = create_project(&request(
            "Chapter 1",
            &src.to_string_lossy(),
            &destination,
        ))
        .expect("project created");
        assert_eq!(created.image_count, 2);
        assert_eq!(created.language, "Japanese");
        assert_eq!(created.path, out.join("Chapter 1.mmtl"));
        assert!(created.path.exists(), "the .mmtl was written");
        assert!(
            !src.join("Chapter 1.mmtl").exists(),
            "the project must be written to the picker's location, not beside the source"
        );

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

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }

    /// The picked path is used verbatim when it already ends in
    /// .mmtl (case-insensitive), and its folder is created.
    #[test]
    fn create_project_accepts_an_explicit_mmtl_destination() {
        let src = temp_dir("explicit-src");
        let out = temp_dir("explicit-out").join("nested");
        write_png(&src.join("001.png"), 2, 2);

        let created = create_project(&request(
            "Chapter",
            &src.to_string_lossy(),
            &out.join("Picked.MMTL"),
        ))
        .expect("project created");
        assert_eq!(created.path, out.join("Picked.MMTL"));
        assert!(created.path.exists());

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(out.parent().expect("temp parent"));
    }

    /// A second create at the same destination never overwrites the
    /// first project: the path takes the ` (1)` suffix.
    #[test]
    fn create_project_never_overwrites_an_existing_file() {
        let src = temp_dir("unique-src");
        let out = temp_dir("unique-out");
        write_png(&src.join("001.png"), 2, 2);
        let destination = out.join("Chapter.mmtl");

        let first = create_project(&request(
            "Chapter",
            &src.to_string_lossy(),
            &destination,
        ))
        .expect("first project");
        let second = create_project(&request(
            "Chapter",
            &src.to_string_lossy(),
            &destination,
        ))
        .expect("second project");
        assert_ne!(first.path, second.path);
        assert_eq!(second.path, out.join("Chapter (1).mmtl"));
        assert!(first.path.exists() && second.path.exists());

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }

    /// Intake-supplied candidate images win over the typed path and
    /// are sorted/deduplicated before probing.
    #[test]
    fn create_project_uses_intake_images_and_dedups() {
        let src = temp_dir("candidates");
        let out = temp_dir("candidates-out");
        let a = src.join("a.png");
        let b = src.join("b.png");
        write_png(&a, 3, 3);
        write_png(&b, 5, 5);

        let mut create = request("Candidates", "", &out.join("Candidates.mmtl"));
        create.images = vec![b.clone(), a.clone(), a.clone()];
        let created = create_project(&create).expect("project created");
        assert_eq!(created.image_count, 2);
        assert_eq!(created.path, out.join("Candidates.mmtl"));

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&out);
    }
}
