//! Image/folder/paste intake for the New Project dialog
//! (issue #107, plan section 8.4).
//!
//! Three intake routes fill the dialog's candidate image list
//! through the #106 seams (set_image_paths / set_field_error);
//! this module owns the state and the work, the dialog only
//! renders and forwards clicks:
//!
//! - Pickers: rfd::AsyncFileDialog awaited from a foreground
//!   cx.spawn task (plan section 11.1: rfd is kept, called from
//!   spawned tasks). Cancelling a picker is a silent no-op.
//! - Pasted/typed path: the path input text (the user pastes a
//!   path into it, legacy parity with handle_path_submit) or the
//!   clipboard itself (Paste path button: ExternalPaths entries
//!   first, then string text). The text is cleaned (trimmed,
//!   surrounding quotes stripped) and resolved on the background
//!   executor: a supported image file becomes one candidate, a
//!   folder is scanned non-recursively (legacy parity). Invalid
//!   paths become a Path field error and keep any previous
//!   candidate images (usable data is preserved during a failed
//!   refresh, per the coding guides).
//! - External drop is routed here by drop_zone.rs after its
//!   pure classification; folder expansion also runs on the
//!   background executor via collect_dropped_sources.
//!
//! Every successful route ends in dialog.set_image_paths, which
//! clears the path/images errors and (in dialog.rs) starts the
//! thumbnail decode generation in thumbnails.rs. Async results
//! carry the intake generation; stale completions are rejected
//! instead of overwriting newer state. Tasks are retained on
//! this struct so the dialog owns their lifetime (replacing a
//! handle cancels the previous task).
//!
//! Out of scope: creating the project (#108/create flow), any
//! PageCache/Home thumbnail cache -- thumbnails here are
//! dialog-local Arc<RenderImage>s only.

use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, ClipboardEntry, ClipboardItem, Context, Task, Window};

use crate::features::project::io::normalize_mmtl_path;

use super::create::safe_project_file_stem;
use super::dialog::NewProjectDialog;
use super::drop_zone::DropZoneState;
use super::inputs::{NewProjectField, SUPPORTED_IMAGE_EXTENSIONS, is_supported_image_path};
use super::thumbnails::ThumbnailStrip;

/// Retained intake state owned by the dialog entity: drop-zone
/// hover, thumbnail strip, the async generation guard, and the
/// in-flight task handles.
#[derive(Default)]
pub(crate) struct NewProjectIntake {
    pub(crate) drop_zone: DropZoneState,
    pub(crate) thumbnails: ThumbnailStrip,
    /// Bumped whenever a new intake action starts; completions
    /// carrying an older generation are stale and dropped.
    pub(crate) generation: u64,
    /// Picker task (rfd await), retained so replacing the
    /// handle cancels the previous picker.
    pub(crate) pick_task: Option<Task<()>>,
    /// Folder-scan / path-resolve task.
    pub(crate) scan_task: Option<Task<()>>,
    /// Thumbnail decode task (owned here, spawned from
    /// thumbnails.rs through set_image_paths).
    pub(crate) thumb_task: Option<Task<()>>,
    /// Native save-location picker task (NP-01), retained so a
    /// second Change click replaces (cancels) the first.
    pub(crate) destination_task: Option<Task<()>>,
}

impl NewProjectIntake {
    /// Start a new intake action and return its generation.
    pub(crate) fn begin(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Whether the given generation is still current.
    pub(crate) fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

/// Clean pasted/typed path text: trimmed, with surrounding
/// quote characters stripped (paths copied from Explorer often
/// arrive quoted), then trimmed again. Legacy parity:
/// handle_path_submit used trim_matches for quotes.
pub(crate) fn clean_path_text(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '\''])
        .trim()
        .to_string()
}

/// Sort page paths with the workspace natural ordering
/// (page 2 before page 10), legacy parity.
pub(crate) fn sort_image_paths(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        easyscanlate_model::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy())
    });
}

/// Scan one folder (non-recursive, legacy parity) for supported
/// image files, sorted naturally. Blocking; callers run it on
/// the background executor.
pub(crate) fn scan_folder_images(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("Couldn't read folder {}: {e}", dir.display()))?;
    let mut out: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_file() && is_supported_image_path(&path) {
            out.push(path);
        }
    }
    if out.is_empty() {
        return Err("No images found in that folder.".to_string());
    }
    sort_image_paths(&mut out);
    Ok(out)
}

/// Resolve one pasted/typed path (image file or folder of
/// images) to candidate image paths. Blocking; callers run it
/// on the background executor. Error strings are the Path field
/// messages shown in the dialog.
pub(crate) fn resolve_path(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_dir() {
        scan_folder_images(path)
    } else if path.is_file() {
        if is_supported_image_path(path) {
            Ok(vec![path.to_path_buf()])
        } else {
            Err(format!(
                "Not an image file: {}",
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            ))
        }
    } else {
        Err(format!("Path doesn't exist: {}", path.display()))
    }
}

/// Expand dropped/picked sources (image files and folders) to
/// candidate images: folders are scanned, unsupported entries
/// (including .mmtl files, which drop_zone routes separately)
/// are skipped, duplicates after expansion are removed, and
/// the result is natural-sorted. Blocking; callers run it on
/// the background executor.
pub(crate) fn collect_dropped_sources(sources: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out: Vec<PathBuf> = Vec::new();
    for source in sources {
        if source.is_dir() {
            if let Ok(images) = scan_folder_images(source) {
                out.extend(images);
            }
        } else if source.is_file() && is_supported_image_path(source) {
            out.push(source.clone());
        }
    }
    if out.is_empty() {
        return Err("No supported images in the dropped files.".to_string());
    }
    sort_image_paths(&mut out);
    out.dedup();
    Ok(out)
}

/// What the clipboard offered to the Paste path button.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClipboardPaths {
    /// Files copied in a file manager (ExternalPaths entry).
    Paths(Vec<PathBuf>),
    /// Plain copied text, treated like a pasted path string.
    Text(String),
    /// Nothing usable on the clipboard.
    None,
}

/// Extract intake paths from a clipboard item: ExternalPaths
/// entries win; otherwise the concatenated string text is used
/// as a pasted path. Pure, so the routing is unit-testable
/// without a platform clipboard.
pub(crate) fn paths_from_clipboard(item: &ClipboardItem) -> ClipboardPaths {
    for entry in item.entries() {
        if let ClipboardEntry::ExternalPaths(paths) = entry {
            let paths: Vec<PathBuf> = paths.paths().to_vec();
            if !paths.is_empty() {
                return ClipboardPaths::Paths(paths);
            }
        }
    }
    match item.text() {
        Some(text) if !text.trim().is_empty() => ClipboardPaths::Text(text),
        _ => ClipboardPaths::None,
    }
}

/// Apply a finished intake scan: success replaces the candidate
/// images (starting thumbnail decodes via set_image_paths);
/// failure shows a Path field error and preserves the previous
/// candidates. Stale generations are dropped silently.
pub(crate) fn apply_intake_result(
    dialog: &mut NewProjectDialog,
    generation: u64,
    result: Result<Vec<PathBuf>, String>,
    cx: &mut Context<NewProjectDialog>,
) {
    if !dialog.intake().is_current(generation) {
        return;
    }
    match result {
        Ok(images) => {
            dialog.set_image_paths(images, cx);
        }
        Err(message) => {
            dialog.set_field_error(NewProjectField::Path, Some(message.into()), cx);
        }
    }
}

/// Spawn blocking FS work on the background executor from a
/// foreground task and apply its result under the generation
/// guard. Shared by the typed-path, clipboard, and drop routes.
pub(crate) fn spawn_scan(
    dialog: &mut NewProjectDialog,
    cx: &mut Context<NewProjectDialog>,
    work: impl FnOnce() -> Result<Vec<PathBuf>, String> + Send + 'static,
) {
    let generation = dialog.intake_mut().begin();
    let task = cx.spawn(async move |this, cx| {
        let result = cx.background_spawn(async move { work() }).await;
        let _ = this.update(cx, |dialog, cx| {
            apply_intake_result(dialog, generation, result, cx);
        });
    });
    dialog.intake_mut().scan_task = Some(task);
}

/// Normalize a picked save location to a `.mmtl` path (legacy
/// handle_create appended the extension; a native save filter does
/// not enforce it on every platform).
pub(crate) fn normalize_destination(path: PathBuf) -> PathBuf {
    normalize_mmtl_path(&path)
}

/// Default file name shown by the save-location picker: the typed
/// project name sanitized to a file stem plus `.mmtl`, or
/// `project.mmtl` when the name is blank (legacy
/// handle_location_browse).
pub(crate) fn destination_file_name(project_name: &str) -> String {
    format!("{}.mmtl", safe_project_file_stem(project_name))
}

/// Directory the save-location picker starts in: the first source
/// image's folder, else the typed path's folder (legacy
/// handle_location_browse used the first source file's parent).
pub(crate) fn destination_start_directory(
    images: &[PathBuf],
    typed_path: &str,
) -> Option<PathBuf> {
    if let Some(parent) = images
        .first()
        .and_then(|image| image.parent())
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        return Some(parent.to_path_buf());
    }
    let typed = clean_path_text(typed_path);
    if typed.is_empty() {
        return None;
    }
    let path = PathBuf::from(typed);
    if path.is_dir() {
        return Some(path);
    }
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Pick the `.mmtl` save location with rfd from a spawned
/// foreground task (NP-01). Cancelling keeps the previous
/// destination. The picked path lands in the dialog through
/// set_destination, which also fills an untouched name.
pub(crate) fn pick_destination(
    dialog: &mut NewProjectDialog,
    window: &mut Window,
    cx: &mut Context<NewProjectDialog>,
) {
    let name = dialog.inputs().name_value(cx).to_string();
    let typed_path = dialog.inputs().path_value(cx).to_string();
    let file_name = destination_file_name(&name);
    let start_dir = destination_start_directory(dialog.image_paths(), &typed_path);
    let task = cx.spawn_in(window, async move |this, cx| {
        let mut picker = rfd::AsyncFileDialog::new()
            .add_filter("Manga Translation (.mmtl)", &["mmtl"])
            .set_file_name(file_name.as_str());
        if let Some(dir) = start_dir.filter(|dir| dir.is_dir()) {
            picker = picker.set_directory(dir);
        }
        let picked = picker.save_file().await;
        let Some(file) = picked else {
            return;
        };
        let destination = file.path().to_path_buf();
        let _ = this.update_in(cx, |dialog, window, cx| {
            dialog.set_destination(destination, window, cx);
        });
    });
    dialog.intake_mut().destination_task = Some(task);
}

/// Pick image files with rfd from a spawned foreground task.
/// The native dialog itself is non-blocking (AsyncFileDialog);
/// no decode work happens on the foreground thread. Cancelling
/// the picker is a no-op.
pub(crate) fn pick_images(dialog: &mut NewProjectDialog, cx: &mut Context<NewProjectDialog>) {
    let generation = dialog.intake_mut().begin();
    let task = cx.spawn(async move |this, cx| {
        let picked = rfd::AsyncFileDialog::new()
            .add_filter("Images", &SUPPORTED_IMAGE_EXTENSIONS)
            .pick_files()
            .await;
        let Some(files) = picked else {
            return;
        };
        let result = cx
            .background_spawn(async move {
                let mut paths: Vec<PathBuf> =
                    files.iter().map(|file| file.path().to_path_buf()).collect();
                sort_image_paths(&mut paths);
                paths.dedup();
                if paths.is_empty() {
                    Err("No images were selected.".to_string())
                } else {
                    Ok(paths)
                }
            })
            .await;
        let _ = this.update(cx, |dialog, cx| {
            apply_intake_result(dialog, generation, result, cx);
        });
    });
    dialog.intake_mut().pick_task = Some(task);
}

/// Pick a folder with rfd from a spawned foreground task; the
/// folder scan itself runs on the background executor.
/// Cancelling the picker is a no-op.
pub(crate) fn pick_folder(dialog: &mut NewProjectDialog, cx: &mut Context<NewProjectDialog>) {
    let generation = dialog.intake_mut().begin();
    let task = cx.spawn(async move |this, cx| {
        let picked = rfd::AsyncFileDialog::new().pick_folder().await;
        let Some(folder) = picked else {
            return;
        };
        let dir = folder.path().to_path_buf();
        let result = cx
            .background_spawn(async move { scan_folder_images(&dir) })
            .await;
        let _ = this.update(cx, |dialog, cx| {
            apply_intake_result(dialog, generation, result, cx);
        });
    });
    dialog.intake_mut().pick_task = Some(task);
}

/// Validate the typed/pasted path currently in the path input
/// (Load button / Enter in the path field). Empty text is an
/// immediate field error; resolution runs on the background
/// executor via spawn_scan.
pub(crate) fn load_typed_path(
    dialog: &mut NewProjectDialog,
    cx: &mut Context<NewProjectDialog>,
) {
    let raw = clean_path_text(&dialog.inputs().path_value(cx));
    if raw.is_empty() {
        dialog.set_field_error(
            NewProjectField::Path,
            Some("Paste or type an image or folder path.".into()),
            cx,
        );
        return;
    }
    let path = PathBuf::from(raw);
    spawn_scan(dialog, cx, move || resolve_path(&path));
}

/// Paste path button: read the platform clipboard. Copied files
/// are collected like a drop; copied text is written into the
/// path input (so the user sees what will be loaded) and then
/// resolved like a typed path.
pub(crate) fn load_clipboard_path(
    dialog: &mut NewProjectDialog,
    window: &mut Window,
    cx: &mut Context<NewProjectDialog>,
) {
    let Some(item) = cx.read_from_clipboard() else {
        dialog.set_field_error(
            NewProjectField::Path,
            Some(
                "No path on the clipboard. Copy an image, folder, or path text first."
                    .into(),
            ),
            cx,
        );
        return;
    };
    match paths_from_clipboard(&item) {
        ClipboardPaths::Paths(paths) => {
            spawn_scan(dialog, cx, move || collect_dropped_sources(&paths));
        }
        ClipboardPaths::Text(text) => {
            let cleaned = clean_path_text(&text);
            if cleaned.is_empty() {
                dialog.set_field_error(
                    NewProjectField::Path,
                    Some("Paste or type an image or folder path.".into()),
                    cx,
                );
                return;
            }
            let path_input = dialog.inputs().path().clone();
            path_input.update(cx, |state, cx| {
                state.set_value(cleaned.clone(), window, cx);
            });
            let path = PathBuf::from(cleaned);
            spawn_scan(dialog, cx, move || resolve_path(&path));
        }
        ClipboardPaths::None => {
            dialog.set_field_error(
                NewProjectField::Path,
                Some(
                    "No path on the clipboard. Copy an image, folder, or path text first."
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
        AppContext as _, Context, Entity, ExternalPaths, IntoElement, Render, Subscription,
        TestAppContext, VisualTestContext, Window, div,
    };

    use super::super::dialog::{NewProjectDialog, NewProjectDialogEvent};
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-intake-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_png(path: &Path) {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([200, 40, 40, 255]),
        ))
        .save(path)
        .unwrap();
    }

    #[test]
    fn clean_path_text_strips_quotes_and_whitespace() {
        assert_eq!(clean_path_text("  C:\\pages\\a.png  "), "C:\\pages\\a.png");
        assert_eq!(clean_path_text("\"C:\\pages\\a.png\""), "C:\\pages\\a.png");
        assert_eq!(clean_path_text("' pages '"), "pages");
        assert_eq!(clean_path_text("   "), "");
        assert_eq!(clean_path_text("\"\""), "");
    }

    #[test]
    fn destination_defaults_name_and_start_directory() {
        assert_eq!(destination_file_name("Chapter 1"), "Chapter 1.mmtl");
        assert_eq!(destination_file_name("  "), "project.mmtl");
        assert_eq!(destination_file_name("a/b"), "a_b.mmtl");

        let images = vec![PathBuf::from("C:/books/vol1/001.png")];
        assert_eq!(
            destination_start_directory(&images, ""),
            Some(PathBuf::from("C:/books/vol1"))
        );
        assert_eq!(
            destination_start_directory(&[], "C:/books/vol2/002.png"),
            Some(PathBuf::from("C:/books/vol2"))
        );
        assert_eq!(destination_start_directory(&[], "  "), None);

        assert_eq!(
            normalize_destination(PathBuf::from("C:/books/out")),
            PathBuf::from("C:/books/out.mmtl")
        );
        assert_eq!(
            normalize_destination(PathBuf::from("C:/books/out.MMTL")),
            PathBuf::from("C:/books/out.MMTL")
        );
    }

    #[test]
    fn resolve_missing_path_is_a_field_error() {
        let missing = std::env::temp_dir().join("easyscanlate-intake-definitely-missing.png");
        let _ = std::fs::remove_file(&missing);
        let err = resolve_path(&missing).unwrap_err();
        assert!(err.contains("doesn't exist"), "got: {err}");
        assert!(err.contains("easyscanlate-intake-definitely-missing.png"));
    }

    #[test]
    fn resolve_unsupported_file_is_a_field_error() {
        let dir = temp_dir("unsupported");
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"x").unwrap();
        let err = resolve_path(&file).unwrap_err();
        assert!(err.contains("Not an image file"), "got: {err}");
        assert!(err.contains("notes.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_supported_file_and_folder_scan() {
        let dir = temp_dir("scan");
        write_png(&dir.join("10.png"));
        write_png(&dir.join("2.png"));
        write_png(&dir.join("1.JPG"));
        std::fs::write(dir.join("readme.txt"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        write_png(&dir.join("sub").join("nested.png"));

        let single = resolve_path(&dir.join("2.png")).unwrap();
        assert_eq!(single, vec![dir.join("2.png")]);

        // Folder: supported files only (no recursion, no txt),
        // natural order (1, 2, 10).
        let scanned = resolve_path(&dir).unwrap();
        let names: Vec<String> = scanned
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["1.JPG", "2.png", "10.png"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_without_images_is_an_error() {
        let dir = temp_dir("empty");
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let err = resolve_path(&dir).unwrap_err();
        assert_eq!(err, "No images found in that folder.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_dropped_expands_skips_and_dedups() {
        let dir = temp_dir("dropcollect");
        write_png(&dir.join("b.png"));
        write_png(&dir.join("a.png"));
        let file = dir.join("b.png");
        let mmtl = dir.join("proj.mmtl");
        std::fs::write(&mmtl, b"x").unwrap();
        let txt = dir.join("x.txt");
        std::fs::write(&txt, b"x").unwrap();

        let collected = collect_dropped_sources(&[dir.clone(), file.clone(), mmtl, txt]).unwrap();
        assert_eq!(collected, vec![dir.join("a.png"), dir.join("b.png")]);

        let err = collect_dropped_sources(&[dir.join("proj.mmtl")]).unwrap_err();
        assert!(err.contains("No supported images"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_paths_prefer_external_paths_over_text() {
        let from_files = ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                [PathBuf::from("C:/pages/1.png")].into_iter().collect(),
            ))],
        };
        assert_eq!(
            paths_from_clipboard(&from_files),
            ClipboardPaths::Paths(vec![PathBuf::from("C:/pages/1.png")])
        );

        let from_text = ClipboardItem::new_string("C:/pages/1.png".to_string());
        assert_eq!(
            paths_from_clipboard(&from_text),
            ClipboardPaths::Text("C:/pages/1.png".to_string())
        );

        let blank = ClipboardItem::new_string("   ".to_string());
        assert_eq!(paths_from_clipboard(&blank), ClipboardPaths::None);
    }

    // ---- GPUI entity tests (dialog + intake wiring) ----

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

    fn image_paths(cx: &mut VisualTestContext, dialog: &Entity<NewProjectDialog>) -> Vec<PathBuf> {
        dialog.read_with(cx, |dialog, _cx| dialog.image_paths().to_vec())
    }

    fn path_error(cx: &mut VisualTestContext, dialog: &Entity<NewProjectDialog>) -> Option<String> {
        dialog.read_with(cx, |dialog, _cx| {
            dialog
                .errors()
                .path
                .as_ref()
                .map(|message| message.to_string())
        })
    }

    #[gpui_kit::test]
    fn typed_folder_path_intakes_images_and_decodes_thumbnails(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        let dir = temp_dir("typed");
        write_png(&dir.join("2.png"));
        write_png(&dir.join("10.png"));

        let path_input = dialog.read_with(cx, |dialog, _cx| dialog.inputs().path().clone());
        let text = dir.to_string_lossy().into_owned();
        cx.update(|window, cx| {
            path_input.update(cx, |state, cx| state.set_value(text, window, cx));
        });
        dialog.update(cx, |dialog, cx| load_typed_path(dialog, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            image_paths(cx, &dialog),
            vec![dir.join("2.png"), dir.join("10.png")],
            "folder scan must natural-sort"
        );
        let ready = dialog.read_with(cx, |dialog, _cx| {
            dialog
                .intake()
                .thumbnails
                .entries()
                .iter()
                .map(|entry| entry.image.is_some())
                .collect::<Vec<_>>()
        });
        assert_eq!(ready, vec![true, true], "thumbnails must decode off-thread");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui_kit::test]
    fn invalid_typed_path_shows_field_error_and_keeps_images(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("pages/1.png")], cx);
        });
        let path_input = dialog.read_with(cx, |dialog, _cx| dialog.inputs().path().clone());
        cx.update(|window, cx| {
            path_input.update(cx, |state, cx| {
                state.set_value("C:/definitely/missing/intake.png", window, cx)
            });
        });
        dialog.update(cx, |dialog, cx| load_typed_path(dialog, cx));
        cx.run_until_parked();

        let error = path_error(cx, &dialog).expect("invalid path must set a field error");
        assert!(error.contains("doesn't exist"), "got: {error}");
        assert_eq!(
            image_paths(cx, &dialog),
            vec![PathBuf::from("pages/1.png")],
            "a failed load must preserve previous candidates"
        );
    }

    #[gpui_kit::test]
    fn dropped_mmtl_emits_project_event(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        let project = PathBuf::from("C:/books/solo.mmtl");
        dialog.update(cx, |dialog, cx| {
            super::super::drop_zone::on_drop_paths(dialog, std::slice::from_ref(&project), cx);
        });
        cx.run_until_parked();
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![NewProjectDialogEvent::ProjectDropped(project.clone())],
            "a pure .mmtl drop must ask the owner to open that project"
        );
        assert!(image_paths(cx, &dialog).is_empty());
    }

    #[gpui_kit::test]
    fn clipboard_without_path_is_a_field_error(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        cx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| load_clipboard_path(dialog, window, cx));
        });
        cx.run_until_parked();
        let error = path_error(cx, &dialog).expect("empty clipboard must set a field error");
        assert!(error.contains("clipboard"), "got: {error}");
    }
}