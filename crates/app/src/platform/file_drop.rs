//! App-level Explorer file-drop routing (issue #157, ADR-0001
//! D3/P0-05, plan sections 11.2/13 Phase 7).
//!
//! External file drop is owner-confirmed available in the pinned
//! GPUI build, so this module implements it directly with no
//! fallback branch: GPUI translates a platform file drag into an
//! internal ExternalPaths drag -- drag-move events while hovering
//! (highlight), a drop on submit, and a window-local exit when
//! the drag leaves. Two surfaces consume it:
//!
//! - The New Project dialog (`features::home::new_project::
//!   drop_zone`, #107): drops on the dialog form route images and
//!   folders into intake, and a .mmtl-only drop emits
//!   `ProjectDropped` for the dialog's owner. There, image
//!   sources win over projects (legacy modal-open routing).
//! - The app shell (`shell::AppShell`, this issue): drops
//!   anywhere on the main window extract every dropped .mmtl in
//!   drop order and open them through the document-tab funnel
//!   (dedup-activate, `io::open_path` load) -- the same path as
//!   `HomeEvent::OpenProject` and the CLI initial .mmtl handoff.
//!   Images and folders dropped outside the dialog are ignored
//!   at this level (legacy subscription parity: with no modal
//!   open they had no intake surface, and unsupported files
//!   never produced UI).
//!
//! This module owns only the pure classification both surfaces
//! share (the project-path test and project extraction), so
//! routing is unit-testable without a platform drag session. It
//! depends on no feature module: the supported-image test stays
//! with the dialog intake that owns it
//! (`drop_zone::classify_dropped_paths`).

use std::path::{Path, PathBuf};

/// Whether a path names an EasyScanlate project file
/// (case-insensitive .mmtl extension, legacy parity).
pub(crate) fn is_project_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mmtl"))
}

/// The .mmtl project files in one dropped path list, in drop
/// order. Directories are never projects (a folder is an image
/// source for the dialog intake), and non-project paths are
/// skipped silently: at app level they belong to the dialog
/// intake or to nothing (legacy parity).
pub(crate) fn project_paths_in(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| !path.is_dir() && is_project_path(path))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn project_extension_is_case_insensitive() {
        assert!(is_project_path(Path::new("book.mmtl")));
        assert!(is_project_path(Path::new("book.MMTL")));
        assert!(!is_project_path(Path::new("book.png")));
        assert!(!is_project_path(Path::new("mmtl")));
    }

    #[test]
    fn extracts_projects_in_drop_order_ignoring_images_and_junk() {
        let paths = vec![
            PathBuf::from("a/1.png"),
            PathBuf::from("a/book.mmtl"),
            PathBuf::from("a/notes.txt"),
            PathBuf::from("b/other.MMTL"),
            PathBuf::from("a/folder"),
        ];
        assert_eq!(
            project_paths_in(&paths),
            vec![PathBuf::from("a/book.mmtl"), PathBuf::from("b/other.MMTL")]
        );
    }

    #[test]
    fn empty_and_image_only_drops_extract_nothing() {
        assert!(project_paths_in(&[]).is_empty());
        assert!(project_paths_in(&[PathBuf::from("a/1.png")]).is_empty());
    }

    #[test]
    fn directory_named_like_a_project_is_not_extracted() {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-file-drop-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("fake.mmtl")).unwrap();
        assert!(project_paths_in(&[dir.join("fake.mmtl")]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
