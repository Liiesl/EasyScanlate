//! Explorer drop-zone for the New Project dialog (issue #107,
//! ADR-0001 D3/P0-05, plan section 11.2).
//!
//! External file drop is owner-confirmed available in the
//! pinned GPUI build, so this module implements it directly
//! with no fallback branch: GPUI translates a platform file
//! drag into an internal ExternalPaths drag -- drag-move events
//! while hovering (highlight), a drop on Submit, and a
//! window-local exit when the drag leaves. The dialog root
//! element registers the three listeners (dialog.rs) and this
//! module owns the hover state and routing:
//!
//! - Drag-move over the dialog roots sets the highlight when
//!   the pointer is inside the element bounds (legacy
//!   FileHovered parity); exit/end clears it.
//! - A drop carrying image files or folders replaces the
//!   candidate images (legacy: while the modal is open, image
//!   drops route into handle_dropped). Folder expansion runs
//!   on the background executor via intake::spawn_scan.
//! - A drop carrying only .mmtl project files emits
//!   NewProjectDialogEvent::ProjectDropped for the owner to
//!   open the project (legacy .mmtl drag-open parity). When a
//!   drop mixes images and projects, images win, matching the
//!   legacy modal-open routing.
//! - Anything else sets a Path field error.
//!
//! Drops outside this form belong to the app-level shell
//! routing (`crate::platform::file_drop`, #157), which shares
//! the project-path test below and opens dropped .mmtl files
//! through the document-tab funnel. This module keeps the
//! dialog-form routing unchanged (#107).
//!
//! Classification is pure apart from is_dir probes on the
//! dropped paths themselves, so routing is unit-testable
//! without a platform drag session.

use std::path::{Path, PathBuf};

use gpui_kit::{Context, DragMoveEvent, ExternalPaths};

use super::dialog::{NewProjectDialog, NewProjectDialogEvent};
use super::inputs::{NewProjectField, is_supported_image_path};
use super::intake::{collect_dropped_sources, spawn_scan};

/// Drop-zone highlight state, retained in the dialog's intake.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DropZoneState {
    pub(crate) hovered: bool,
}

/// Pure routing outcome for one Explorer drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DroppedClassification {
    /// Image files and/or folders: intake these as candidates.
    Images(Vec<PathBuf>),
    /// Only .mmtl project files: ask the owner to open one.
    ProjectFiles(Vec<PathBuf>),
    /// Nothing usable (empty, or only unsupported files).
    Unusable,
}

/// Whether a path names an EasyScanlate project file
/// (case-insensitive .mmtl extension, legacy parity). The
/// canonical implementation lives in `crate::platform::
/// file_drop` (#157) so the dialog and the app-level shell
/// routing share one project-path test.
pub(crate) fn is_project_path(path: &Path) -> bool {
    crate::platform::file_drop::is_project_path(path)
}

/// Classify dropped paths without touching their contents:
/// directories and supported image files are image sources,
/// .mmtl files are projects, everything else is ignored.
/// Image sources win over projects when both are present
/// (legacy modal-open routing); projects keep drop order.
pub(crate) fn classify_dropped_paths(paths: &[PathBuf]) -> DroppedClassification {
    let mut images: Vec<PathBuf> = Vec::new();
    let mut projects: Vec<PathBuf> = Vec::new();
    for path in paths {
        if path.is_dir() || is_supported_image_path(path) {
            images.push(path.clone());
        } else if is_project_path(path) {
            projects.push(path.clone());
        }
    }
    if !images.is_empty() {
        DroppedClassification::Images(images)
    } else if !projects.is_empty() {
        DroppedClassification::ProjectFiles(projects)
    } else {
        DroppedClassification::Unusable
    }
}

/// Set or clear the drop-zone highlight, notifying once on a
/// real change. Shared by the drag-move and exit handlers.
pub(crate) fn set_drop_hovered(
    dialog: &mut NewProjectDialog,
    hovered: bool,
    cx: &mut Context<NewProjectDialog>,
) {
    if dialog.intake().drop_zone.hovered != hovered {
        dialog.intake_mut().drop_zone.hovered = hovered;
        cx.notify();
    }
}

/// Drag-move handler: highlight exactly while an ExternalPaths
/// drag is over the dialog root. The event bounds are the
/// root element's bounds; containment decides hover.
pub(crate) fn on_drag_move(
    dialog: &mut NewProjectDialog,
    event: &DragMoveEvent<ExternalPaths>,
    cx: &mut Context<NewProjectDialog>,
) {
    let hovered = event.bounds.contains(&event.event.position);
    set_drop_hovered(dialog, hovered, cx);
}

/// File-drop-exit handler: the platform drag left the window
/// while hovering the dialog; clear the highlight.
pub(crate) fn on_file_drop_exit(
    dialog: &mut NewProjectDialog,
    cx: &mut Context<NewProjectDialog>,
) {
    set_drop_hovered(dialog, false, cx);
}

/// Drop handler for ExternalPaths payloads (the listener in
/// dialog.rs passes paths.paths()). Always clears the
/// highlight, then routes by classification.
pub(crate) fn on_drop(
    dialog: &mut NewProjectDialog,
    paths: &ExternalPaths,
    cx: &mut Context<NewProjectDialog>,
) {
    on_drop_paths(dialog, paths.paths(), cx);
}

/// Route one dropped path list. Split from on_drop so tests can
/// drive routing without constructing GPUI drag events.
pub(crate) fn on_drop_paths(
    dialog: &mut NewProjectDialog,
    paths: &[PathBuf],
    cx: &mut Context<NewProjectDialog>,
) {
    set_drop_hovered(dialog, false, cx);
    match classify_dropped_paths(paths) {
        DroppedClassification::Images(sources) => {
            spawn_scan(dialog, cx, move || collect_dropped_sources(&sources));
        }
        DroppedClassification::ProjectFiles(mut projects) => {
            // Drag-open asks the owner to open the first dropped
            // project; opening projects is not this dialog's job.
            let project = projects.remove(0);
            cx.emit(NewProjectDialogEvent::ProjectDropped(project));
        }
        DroppedClassification::Unusable => {
            dialog.set_field_error(
                NewProjectField::Path,
                Some(
                    "Drop image files, a folder of images, or an EasyScanlate project (.mmtl)."
                        .into(),
                ),
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, Render, Subscription, TestAppContext,
        VisualTestContext, Window, div,
    };

    use super::super::dialog::{NewProjectDialog, NewProjectDialogEvent};
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-dropzone-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn project_extension_is_case_insensitive() {
        assert!(is_project_path(Path::new("book.mmtl")));
        assert!(is_project_path(Path::new("book.MMTL")));
        assert!(!is_project_path(Path::new("book.png")));
        assert!(!is_project_path(Path::new("mmtl")));
    }

    #[test]
    fn classify_images_folders_projects_and_junk() {
        assert_eq!(
            classify_dropped_paths(&[PathBuf::from("a/1.png"), PathBuf::from("a/2.txt")]),
            DroppedClassification::Images(vec![PathBuf::from("a/1.png")])
        );
        assert_eq!(
            classify_dropped_paths(&[PathBuf::from("a/book.mmtl")]),
            DroppedClassification::ProjectFiles(vec![PathBuf::from("a/book.mmtl")])
        );
        // Images win over projects in a mixed drop.
        assert_eq!(
            classify_dropped_paths(&[
                PathBuf::from("a/book.mmtl"),
                PathBuf::from("a/1.png"),
            ]),
            DroppedClassification::Images(vec![PathBuf::from("a/1.png")])
        );
        assert_eq!(
            classify_dropped_paths(&[PathBuf::from("a/notes.txt")]),
            DroppedClassification::Unusable
        );
        assert_eq!(classify_dropped_paths(&[]), DroppedClassification::Unusable);
    }

    #[test]
    fn classify_folder_with_real_directory() {
        let dir = temp_dir("classify");
        assert_eq!(
            classify_dropped_paths(&[dir.clone()]),
            DroppedClassification::Images(vec![dir.clone()])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Recorder {
        events: Vec<NewProjectDialogEvent>,
        _subscription: Subscription,
    }

    impl Recorder {
        fn new(dialog: &Entity<NewProjectDialog>, cx: &mut Context<Self>) -> Self {
            let subscribed = cx.subscribe(dialog, |this, _dialog, event, _cx| {
                this.events.push(event.clone());
            });
            Self {
                events: Vec::new(),
                _subscription: subscribed,
            }
        }
    }

    impl Render for Recorder {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn setup<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<NewProjectDialog>, Entity<Recorder>, &'a mut VisualTestContext) {
        cx.update(crate::bootstrap::init_app);
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            NewProjectDialog::new(window, cx, Vec::new(), Vec::new())
        });
        let recorder = {
            let dialog = dialog.clone();
            cx.new(move |cx| Recorder::new(&dialog, cx))
        };
        (dialog, recorder, cx)
    }

    #[gpui_kit::test]
    fn drop_hover_toggles_and_exit_clears(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        let hovered = |cx: &mut VisualTestContext| {
            dialog.read_with(cx, |dialog, _cx| dialog.intake().drop_zone.hovered)
        };
        assert!(!hovered(cx));
        dialog.update(cx, |dialog, cx| set_drop_hovered(dialog, true, cx));
        assert!(hovered(cx), "drag-move inside bounds must highlight");
        dialog.update(cx, |dialog, cx| on_file_drop_exit(dialog, cx));
        assert!(!hovered(cx), "file-drop exit must clear the highlight");
        dialog.update(cx, |dialog, cx| set_drop_hovered(dialog, true, cx));
        assert!(hovered(cx));
    }

    #[gpui_kit::test]
    fn unusable_drop_shows_path_field_error(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        dialog.update(cx, |dialog, cx| {
            on_drop_paths(dialog, &[PathBuf::from("a/notes.txt")], cx);
        });
        cx.run_until_parked();
        let error = dialog.read_with(cx, |dialog, _cx| {
            dialog
                .errors()
                .path
                .as_ref()
                .map(|message| message.to_string())
        });
        let error = error.expect("unusable drop must set a path field error");
        assert!(error.contains("Drop image files"), "got: {error}");
    }

    #[gpui_kit::test]
    fn dropped_image_file_intakes_candidate(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        let dir = temp_dir("dropimage");
        let page = dir.join("001.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([40, 200, 40, 255]),
        ))
        .save(&page)
        .unwrap();

        dialog.update(cx, |dialog, cx| {
            on_drop_paths(dialog, std::slice::from_ref(&page), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let images = dialog.read_with(cx, |dialog, _cx| dialog.image_paths().to_vec());
        assert_eq!(images, vec![page]);
        let ready = dialog.read_with(cx, |dialog, _cx| {
            dialog
                .intake()
                .thumbnails
                .entries()
                .iter()
                .map(|entry| entry.image.is_some())
                .collect::<Vec<_>>()
        });
        assert_eq!(ready, vec![true], "dropped image thumbnail must decode");
        let _ = std::fs::remove_dir_all(&dir);
    }
}