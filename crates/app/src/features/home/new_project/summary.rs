//! Source summary metadata for the New Project dialog (NP-04).
//!
//! Iced dresses the candidate thumbnail strip in a source summary
//! card (ui/src/new_project.rs:302-388): the first source folder's
//! name with the page count, a `N pages · size · full path` line,
//! the strip itself, and a Change control that picks a new folder.
//! The folder/size values come from refresh_source_meta
//! (src/app/new_project.rs:243-259), which sums the source files'
//! metadata and keeps the first file's parent.
//!
//! These helpers are pure apart from the metadata probe, so the
//! formatting and fallbacks are unit-testable without a window.

use std::path::{Path, PathBuf};

/// Legacy fallback folder label when the first page has no parent
/// (ui/src/new_project.rs:311).
pub(crate) const FALLBACK_FOLDER_NAME: &str = "images";

/// Parent folder of the first candidate page: the summary card's
/// source directory. None when there are no pages or the first page
/// has no non-empty parent.
pub(crate) fn source_dir(paths: &[PathBuf]) -> Option<PathBuf> {
    paths
        .first()
        .and_then(|path| path.parent())
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Sum of the candidate pages' file sizes. Metadata failures count
/// as zero and the sum saturates (legacy refresh_source_meta).
pub(crate) fn total_bytes(paths: &[PathBuf]) -> u64 {
    paths.iter().fold(0u64, |total, path| {
        let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
        total.saturating_add(size)
    })
}

/// Folder label shown in the summary title. Iced falls back to
/// `images` for a missing or empty folder name.
pub(crate) fn folder_name(source_dir: Option<&Path>) -> &str {
    source_dir
        .and_then(|dir| dir.file_name())
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(FALLBACK_FOLDER_NAME)
}

/// Iced `format_bytes` (ui/src/new_project.rs:43-58): one decimal
/// for KB/MB/GB, raw bytes below 1 KB.
pub(crate) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Summary card title line: `folder · count`.
pub(crate) fn summary_title(folder: &str, count: usize) -> String {
    format!("{folder} · {count}")
}

/// Summary card subtitle line: `count pages · size · full path`.
pub(crate) fn summary_subtitle(count: usize, bytes: u64, source_dir: Option<&Path>) -> String {
    let dir = source_dir
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{count} pages · {} · {dir}", format_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_dir_is_the_first_pages_parent() {
        assert_eq!(
            source_dir(&[
                PathBuf::from("C:/books/vol1/001.png"),
                PathBuf::from("C:/books/vol2/001.png"),
            ]),
            Some(PathBuf::from("C:/books/vol1"))
        );
        assert_eq!(source_dir(&[PathBuf::from("001.png")]), None);
        assert_eq!(source_dir(&[]), None);
    }

    #[test]
    fn folder_name_falls_back_to_images() {
        assert_eq!(folder_name(Some(Path::new("C:/books/vol1"))), "vol1");
        assert_eq!(folder_name(Some(Path::new("pages"))), "pages");
        assert_eq!(folder_name(None), FALLBACK_FOLDER_NAME);
        assert_eq!(folder_name(Some(Path::new("C:/"))), FALLBACK_FOLDER_NAME);
    }

    #[test]
    fn total_bytes_sums_metadata_and_ignores_failures() {
        let dir =
            std::env::temp_dir().join(format!("easyscanlate-summary-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("001.png");
        let second = dir.join("002.png");
        std::fs::write(&first, [0u8; 3]).unwrap();
        std::fs::write(&second, [0u8; 5]).unwrap();
        let missing = dir.join("missing.png");

        assert_eq!(total_bytes(&[first, second, missing]), 8);
        assert_eq!(total_bytes(&[]), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summary_lines_match_the_legacy_format() {
        assert_eq!(format_bytes(12), "12 B");
        assert_eq!(format_bytes(340 * 1024), "340.0 KB");
        assert_eq!(format_bytes(1024 * 1024 + 1024 * 1024 / 5), "1.2 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");

        assert_eq!(summary_title("vol1", 12), "vol1 · 12");
        assert_eq!(
            summary_subtitle(12, 340 * 1024, Some(Path::new("C:/books/vol1"))),
            "12 pages · 340.0 KB · C:/books/vol1"
        );
        assert_eq!(summary_subtitle(1, 0, None), "1 pages · 0 B · ");
    }
}
