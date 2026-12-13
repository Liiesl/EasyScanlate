//! Project file IO for the GPUI editor (issue #121, plan
//! sections 4.2 and 11.1): open, save, and save-as for real
//! `.mmtl` files through the kept-verbatim
//! `easyscanlate-mmtl` crate, plus the legacy recents/series
//! bookkeeping (`src/app/mmtl.rs` parity) and dedup activation.
//!
//! Threading (guide task.md): picker dialogs run on the
//! foreground executor via `cx.spawn` (`rfd::AsyncFileDialog`,
//! plan section 11.1), the blocking zip load/save runs on
//! `background_spawn` with owned snapshots only, and results
//! are applied back through `WeakEntity<ProjectModel>` on the
//! foreground thread. Foreground tasks are detached: the
//! completion is delivered by updating the model entity
//! itself, so no owner retains the handle; a dropped model
//! (app shutdown) turns the final update into a no-op.
//!
//! The loader also owns the model's in-flight state
//! (`begin_load`/`finish_load`): `spawn_load` enters it before the
//! worker starts and both result branches leave it, which gates the
//! shell's blocking project-open splash (SH-01, #323).
//!
//! Dirty contract (acceptance): `dirty` clears only in
//! `apply_save_result` on the success branch, after
//! `save_mmtl` returned `Ok`. A failed or cancelled save
//! leaves the flag (and the previous `mmtl_path`) untouched;
//! a real failure also raises the platform error dialog
//! (`platform::errors`) while the status line stays the
//! persistent record. Cancellation stays status-only.
//!
//! Loaded assets: `load_mmtl` extracts page images (and
//! inpaint PNGs) into a temp dir and rewrites `ImageMeta.path`
//! to point there, so the returned `LoadedProject` retains
//! the temp dir guard (`LoadedAssets`) for the model's
//! lifetime; the model stores it via `replace_loaded_project`.
//!
//! Inpaint pixels are packaged at save time from two sources,
//! both resolved against the model's patch list on the
//! background executor: the retained PNGs decoded from those
//! assets (patches that came from the last load) and the
//! in-session PageCache layers snapshotted on the foreground
//! (patches committed by the runs). Each patch keeps its own
//! ImageId + bounds association; a patch with pixels in
//! neither source stays metadata-only (a transparent slot
//! keeps its siblings' ordinal association when the same page
//! has pixel patches), and a retained file no surviving patch
//! claims (a deleted patch) is dropped instead of being
//! resurrected.
//!
//! Disk layer and translation exchange live in the
//! submodules: `mmtl` owns load/save serialization
//! (atomic replace, issue #134) and `translation_io`
//! owns translation import/export (issue #134); both
//! are re-exported here for existing consumers.
//!
//! Dedup (single-editor skeleton; document tabs are #122): if
//! the model already holds `path`, opening it again does not
//! reload - it bumps recency (legacy `bump_opened`) and
//! reports `Already open: {title}`, mirroring
//! `dedup_activate`. A second load of the same path already
//! in flight is not tracked: both loads carry identical
//! content and the last completion wins.

use std::path::{Path, PathBuf};

use easyscanlate_model::Project;
use gpui_kit::{App, AppContext as _, Context, Entity};

use super::model::ProjectModel;
use super::page_cache::InpaintLayerPixels;
use super::project_settings::project_title;
use crate::platform::errors::{
    ErrorDialogSpec, ErrorRetry, show_error_dialog_with_retry_on_active_window,
};

pub(crate) mod mmtl;
pub(crate) mod translation_io;

#[allow(unused_imports)]
pub(crate) use mmtl::{
    InpaintSavePayload, LoadedAssets, LoadedProject, load_project_from_disk, normalize_mmtl_path,
    resolve_inpaint_payload, save_project_to_disk,
};

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Legacy `touch_opened` (`src/app/mmtl.rs`): bump `path` to
/// the front of recents and record it in the series index
/// under the project's own series (the `.mmtl` is the source
/// of truth).
pub(crate) fn record_opened(path: &Path, series: Option<String>) {
    let path = path_string(path);
    easyscanlate_settings::touch_recent(path.clone());
    easyscanlate_settings::series::touch_series(path, series);
}

/// Legacy `bump_opened`: re-bump recency without a loaded
/// project change, keeping whatever series the index already
/// has for `path`.
pub(crate) fn bump_opened(path: &Path) {
    let path = path_string(path);
    let series = easyscanlate_settings::series::resolve_series(&path);
    easyscanlate_settings::touch_recent(path.clone());
    easyscanlate_settings::series::touch_series(path, series);
}

/// Legacy `drop_missing`: forget `path` in both indexes (the
/// file moved or was deleted).
pub(crate) fn drop_missing(path: &Path) {
    let path = path_string(path);
    easyscanlate_settings::series::remove_series_path(&path);
    let owned = path.clone();
    let _ = easyscanlate_settings::modify(|s| {
        s.recent_projects.retain(|r| r.path != owned);
    });
}

/// Swap a loaded project into the model (clean, path recorded,
/// status `Loaded {title} ({n} image(s))` - legacy wording)
/// and record it in recents/series. Foreground only.
fn apply_loaded(model: &mut ProjectModel, loaded: LoadedProject, cx: &mut Context<ProjectModel>) {
    let title = project_title(Some(&loaded.path));
    let image_count = loaded.project.image_count();
    let series = loaded.project.series().map(str::to_owned);
    let path = loaded.path.clone();
    model.replace_loaded_project(
        loaded.project,
        loaded.path,
        loaded.assets,
        format!("Loaded {} ({image_count} image(s))", &*title).into(),
        cx,
    );
    record_opened(&path, series);
}

fn apply_open_result(
    model: &mut ProjectModel,
    result: Result<LoadedProject, String>,
    path: &Path,
    cx: &mut Context<ProjectModel>,
) {
    match result {
        Ok(loaded) => apply_loaded(model, loaded, cx),
        Err(error) => {
            // A failed load resolves: clear the in-flight flag (the
            // splash leaves) before the status + error dialog report
            // the failure; legacy `handle_loaded` cleared it too.
            model.finish_load(cx);
            model.set_status(format!("Couldn't open the project: {error}"), cx);
            // Blocking failure: the status line stays the
            // persistent record, and the error service adds the
            // interrupt with Copy details and a reload retry.
            let retry = ErrorRetry::new("Try again", {
                let weak = cx.weak_entity();
                let path = path.to_path_buf();
                move |_window, cx| {
                    if let Some(model) = weak.upgrade() {
                        open_path(model, path.clone(), cx);
                    }
                }
            });
            show_error_dialog_with_retry_on_active_window(
                cx,
                ErrorDialogSpec::new("Couldn't open the project", error)
                    .with_details(path.display().to_string()),
                retry,
            );
        }
    }
}

/// Apply a finished save. Only the success branch clears
/// dirty / records the new path / touches recents; failures
/// leave both untouched, report in the status line (legacy
/// `MmtlSaved` parity) and raise the error dialog with a
/// retry of the same destination.
fn apply_save_result(
    model: &mut ProjectModel,
    result: Result<PathBuf, String>,
    dest: &Path,
    cx: &mut Context<ProjectModel>,
) {
    match result {
        Ok(path) => {
            let series = model.project().series().map(str::to_owned);
            model.mark_saved(path.clone(), cx);
            model.set_status(format!("Saved to {}", path.display()), cx);
            record_opened(&path, series);
        }
        Err(error) => {
            model.set_status(format!("Save failed: {error}"), cx);
            // Blocking failure: dirty/path stay untouched, and
            // the error service interrupts with Copy details and
            // a retry that rewrites the same destination.
            let retry = ErrorRetry::new("Try again", {
                let weak = cx.weak_entity();
                let dest = dest.to_path_buf();
                move |_window, cx| {
                    if let Some(model) = weak.upgrade() {
                        save_as_to(model, dest.clone(), Vec::new(), cx);
                    }
                }
            });
            show_error_dialog_with_retry_on_active_window(
                cx,
                ErrorDialogSpec::new("Couldn't save the project", error)
                    .with_details(dest.display().to_string()),
                retry,
            );
        }
    }
}

/// Decide an open request against the current model state,
/// applying the missing-file and dedup side effects. Returns
/// `true` when the caller should load `path` off-thread.
fn handle_open_decision(
    model: &mut ProjectModel,
    path: &Path,
    cx: &mut Context<ProjectModel>,
) -> bool {
    if !path.exists() {
        model.set_status(format!("Missing: {}", path.display()), cx);
        drop_missing(path);
        // Legacy recent-open parity: a missing project interrupts
        // with the path, and Try again probes the same path once
        // the file is back.
        let retry = ErrorRetry::new("Try again", {
            let weak = cx.weak_entity();
            let path = path.to_path_buf();
            move |_window, cx| {
                if let Some(model) = weak.upgrade() {
                    open_path(model, path.clone(), cx);
                }
            }
        });
        show_error_dialog_with_retry_on_active_window(
            cx,
            ErrorDialogSpec::new("The project file is missing", path.display().to_string()),
            retry,
        );
        return false;
    }
    if model.mmtl_path() == Some(path) {
        let title = project_title(Some(path));
        model.set_status(format!("Already open: {}", &*title), cx);
        bump_opened(path);
        return false;
    }
    true
}

/// Spawn the off-thread load for an already-decided open and
/// apply its result through the (weak) model handle.
fn spawn_load(model: Entity<ProjectModel>, path: PathBuf, cx: &mut App) {
    // Enter the loading state before the worker starts: the shell's
    // project-open splash gates on it, and the legacy placeholder
    // status is "Loading <path>..." until the load resolves
    // (`src/app/tab.rs` loading_placeholder parity).
    model.update(cx, |model, cx| {
        model.begin_load(format!("Loading {}...", path.display()), cx);
    });
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let load_path = path.clone();
        let result = cx
            .background_spawn(async move { load_project_from_disk(&load_path) })
            .await;
        let _ = weak.update(cx, |model, cx| apply_open_result(model, result, &path, cx));
    })
    .detach();
}

/// Spawn the off-thread save of an owned snapshot and apply
/// its result through the (weak) model handle.
fn spawn_save(
    model: Entity<ProjectModel>,
    project: Project,
    payload: InpaintSavePayload,
    dest: PathBuf,
    cx: &mut App,
) {
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let dest_for_save = dest.clone();
        let result = cx
            .background_spawn(
                async move { save_project_to_disk(&project, &payload, &dest_for_save) },
            )
            .await;
        let _ = weak.update(cx, |model, cx| apply_save_result(model, result, &dest, cx));
    })
    .detach();
}

/// Foreground save snapshot: the model's retained inpaint
/// files plus the viewer PageCache layers the caller copied
/// out (empty for models saved without a cache, e.g. tests).
pub(crate) fn inpaint_save_payload(
    model: &ProjectModel,
    cache_pixels: Vec<InpaintLayerPixels>,
) -> InpaintSavePayload {
    InpaintSavePayload::from_cache(model.loaded_inpaint_files().to_vec(), cache_pixels)
}

/// Foreground save-as snapshot: fork the project id when
/// `dest` differs from the current path (legacy
/// `handle_save_picked` parity - the copy diverges), ensure
/// an id otherwise, then clone the project and build the
/// inpaint payload for the background write. Returns the
/// snapshot, the payload, and the normalized dest.
fn begin_save_as(
    model: &mut ProjectModel,
    dest: &Path,
    cache_pixels: Vec<InpaintLayerPixels>,
    cx: &mut Context<ProjectModel>,
) -> (Project, InpaintSavePayload, PathBuf) {
    let dest = normalize_mmtl_path(dest);
    let is_new_path = model.mmtl_path().is_some_and(|old| old != dest.as_path());
    if is_new_path {
        let _ = model.fork_project_id(cx);
    } else {
        let _ = model.ensure_project_id(cx);
    }
    (
        model.project().clone(),
        inpaint_save_payload(model, cache_pixels),
        dest,
    )
}

/// Open `path` into `model`: missing files and re-opens of the
/// already-open project are handled synchronously (status +
/// index bookkeeping, legacy parity); real loads run
/// off-thread and swap in clean on completion.
pub(crate) fn open_path(model: Entity<ProjectModel>, path: PathBuf, cx: &mut App) {
    let should_load = model.update(cx, |model, cx| handle_open_decision(model, &path, cx));
    if should_load {
        spawn_load(model, path, cx);
    }
}

/// Save `model` to its recorded path, or fall through to the
/// save-as picker when it has never been saved (legacy
/// `handle_save` parity). `cache_pixels` is the foreground
/// PageCache snapshot (`ProjectEditor::inpaint_cache_pixels`);
/// an empty snapshot saves retained pixels only.
pub(crate) fn save(
    model: Entity<ProjectModel>,
    cache_pixels: Vec<InpaintLayerPixels>,
    cx: &mut App,
) {
    let path = model.read(cx).mmtl_path().map(Path::to_path_buf);
    match path {
        Some(path) => {
            let (project, payload) = model.update(cx, |model, cx| {
                let _ = model.ensure_project_id(cx);
                (
                    model.project().clone(),
                    inpaint_save_payload(model, cache_pixels),
                )
            });
            spawn_save(model, project, payload, path, cx);
        }
        None => pick_and_save_as(model, cache_pixels, cx),
    }
}

/// Save `model` to `dest` without a picker (the picker's
/// continuation and tests call this directly).
pub(crate) fn save_as_to(
    model: Entity<ProjectModel>,
    dest: PathBuf,
    cache_pixels: Vec<InpaintLayerPixels>,
    cx: &mut App,
) {
    let (project, payload, dest) = model.update(cx, |model, cx| {
        begin_save_as(model, &dest, cache_pixels, cx)
    });
    spawn_save(model, project, payload, dest, cx);
}

/// Pick a `.mmtl` destination with the native dialog
/// (foreground task), snapshot through `begin_save_as`, and
/// save off-thread. Cancelling reports `Save cancelled.` in
/// the status line (legacy parity).
pub(crate) fn pick_and_save_as(
    model: Entity<ProjectModel>,
    cache_pixels: Vec<InpaintLayerPixels>,
    cx: &mut App,
) {
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let picked = rfd::AsyncFileDialog::new()
            .add_filter("Manga Translation (.mmtl)", &["mmtl"])
            .set_file_name("project.mmtl")
            .save_file()
            .await;
        let Some(file) = picked else {
            let _ = weak.update(cx, |model, cx| model.set_status("Save cancelled.", cx));
            return;
        };
        let dest = file.path().to_path_buf();
        let snapshot = weak.update(cx, |model, cx| {
            begin_save_as(model, &dest, cache_pixels, cx)
        });
        let Ok((project, payload, dest)) = snapshot else {
            return;
        };
        let dest_for_save = dest.clone();
        let result = cx
            .background_spawn(
                async move { save_project_to_disk(&project, &payload, &dest_for_save) },
            )
            .await;
        let _ = weak.update(cx, |model, cx| apply_save_result(model, result, &dest, cx));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::{EntrySource, ModelEvent, NewEntry, Project, Quad};
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{
        load_project_from_disk, normalize_mmtl_path, open_path, save, save_as_to,
        save_project_to_disk,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::page_cache::{PageCache, PageInpaintLayer};
    use crate::platform::errors::test_support::{click, open_host, render_dialog};
    use crate::platform::errors::{
        ERROR_COPY_SELECTOR, ERROR_MESSAGE_SELECTOR, ERROR_OK_SELECTOR, ERROR_RETRY_SELECTOR,
    };

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Unique scratch dir per test (parallel tests share the
    /// process), removed best-effort by the caller at the end.
    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("easyscanlate-io-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_tiny_png(path: &Path) {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .save(path)
            .expect("write tiny png");
    }

    fn sample_project(
        png: &Path,
    ) -> (
        Project,
        easyscanlate_model::EntryId,
        easyscanlate_model::ProfileId,
    ) {
        let mut project = Project::new();
        project.set_series(Some("Solo Leveling".to_string()));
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
        let _translated = project.set_translation_with_event(entry_id, Some("Hello".to_string()));
        (project, entry_id, profile_id)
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

    /// Acceptance (pure layer): a real `.mmtl` round-trips -
    /// entry translation, series, and selected target profile
    /// all survive save -> load, and extracted page images
    /// exist while the loaded guard lives.
    #[test]
    fn save_then_load_round_trips_real_mmtl() {
        let dir = temp_dir("roundtrip");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let (project, entry_id, profile_id) = sample_project(&png);
        let dest = dir.join("chapter.mmtl");

        let saved = save_project_to_disk(&project, &super::InpaintSavePayload::default(), &dest)
            .expect("save");
        assert_eq!(saved, dest);
        assert!(dest.exists(), "file written");

        let loaded = load_project_from_disk(&dest).expect("load");
        assert_eq!(loaded.path, dest);
        assert_eq!(loaded.project.series(), Some("Solo Leveling"));
        assert_eq!(loaded.project.profiles.selected_id(), profile_id);
        assert_eq!(loaded.project.image_count(), 1);
        assert_eq!(
            loaded.project.display_text_for(entry_id),
            Some("Hello"),
            "translation in the selected profile round-trips"
        );
        assert!(
            Path::new(&loaded.project.images()[0].path).exists(),
            "extracted page image lives while the guard is retained"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#254): an in-session inpaint patch
    /// (PageCache layer, no retained file) survives save and
    /// reopen with matching pixels and bounds.
    #[gpui_kit::test]
    fn save_round_trips_in_session_inpaint_pixels(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("inpaintsave");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let dest = dir.join("chapter.mmtl");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (image_id, bounds) = model.update(cx, |model, cx| {
            let image_id = model.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0, cx);
            let bounds = [0.0, 0.0, 2.0, 1.0];
            let _ = model.add_inpaint_patch_with_bounds_and_quad(image_id, bounds, None, cx);
            (image_id, bounds)
        });
        let source = vec![200u8, 30, 90, 255, 10, 20, 30, 255];
        let cache = cx.new(|_| PageCache::new());
        let metas = model.read_with(cx, |model, _cx| model.project().images().to_vec());
        cache.update(cx, |cache, cx| {
            cache.sync(&metas);
            let layer = PageInpaintLayer::from_rgba(bounds, None, 2, 1, source.clone());
            assert!(cache.append_inpaint_layer(image_id, layer, cx));
        });
        let pixels = cache.read_with(cx, |cache, _cx| cache.inpaint_pixels());
        assert_eq!(pixels.len(), 1, "one in-session layer snapshot");

        cx.update(|cx| save_as_to(model.clone(), dest.clone(), pixels, cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(!model.is_dirty(), "save success clears dirty");
            assert_eq!(model.mmtl_path(), Some(dest.as_path()));
        });

        let loaded = load_project_from_disk(&dest).expect("reopen");
        let patches = loaded.project.inpaint_patches();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].image_id, image_id);
        assert_eq!(patches[0].bounds, bounds);
        let files = loaded.assets.inpaint_files();
        assert_eq!(files.len(), 1, "the patch pixels are in the archive");
        assert_eq!(files[0].0, image_id);
        assert_eq!(files[0].1, bounds);
        let decoded = image::open(&files[0].2)
            .expect("decode patch png")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.into_raw(), source, "pixels match the cache layer");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (entity layer): dirty clears only after a
    /// successful save - a failed save keeps dirty and the old
    /// path and reports in the status; the next successful
    /// save clears it; a later edit re-dirties and `save`
    /// (recorded path) clears it again.
    #[gpui_kit::test]
    fn dirty_clears_only_after_successful_save(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("dirty");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let good = dir.join("good.mmtl");
        let bad = dir.join("missing").join("bad.mmtl");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (entry_id, profile_id) = model.update(cx, |model, cx| {
            let image_id = model.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0, cx);
            let ids = model
                .append_ocr_for_image(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "raw".to_string(),
                        score: 0.9,
                        quad: Quad {
                            points: [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
                        },
                    }],
                    cx,
                )
                .expect("entry appended");
            let profile_id = model.create_profile("EN", cx);
            let _ = model.select_profile(profile_id, cx);
            (ids[0], profile_id)
        });
        assert!(model.update(cx, |model, _cx| model.is_dirty()));

        // Failed save (parent dir does not exist): still dirty,
        // no path recorded, failure in the status line.
        cx.update(|cx| save_as_to(model.clone(), bad, Vec::new(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(model.is_dirty(), "failed save must not clear dirty");
            assert_eq!(model.mmtl_path(), None);
            assert!(
                model.status().as_str().starts_with("Save failed:"),
                "status reports the failure: {}",
                model.status()
            );
        });

        // Successful save-as: dirty clears, path recorded.
        cx.update(|cx| save_as_to(model.clone(), good.clone(), Vec::new(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(!model.is_dirty(), "successful save clears dirty");
            assert_eq!(model.mmtl_path(), Some(good.as_path()));
            assert!(model.status().as_str().starts_with("Saved to "));
        });

        // Edit re-dirties; plain save to the recorded path and
        // its success clears dirty again.
        model.update(cx, |model, cx| {
            model.set_translation(entry_id, Some("Edited".to_string()), cx);
        });
        assert!(model.update(cx, |model, _cx| model.is_dirty()));
        cx.update(|cx| save(model.clone(), Vec::new(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(!model.is_dirty());
            assert_eq!(model.mmtl_path(), Some(good.as_path()));
            assert_eq!(model.project().profiles.selected_id(), profile_id);
        });
        let reloaded = load_project_from_disk(&good).expect("reload after save");
        assert_eq!(
            reloaded.project.display_text_for(entry_id),
            Some("Edited"),
            "the cleared save is the file on disk"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: save-as to a new path forks the project id
    /// (legacy parity); save-as back to the current path keeps
    /// it; the id on disk matches the model's after each save.
    #[gpui_kit::test]
    fn save_as_forks_project_id(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("fork");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let first = dir.join("first.mmtl");
        let second = dir.join("second.mmtl");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            model.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0, cx);
        });
        let original_id = model.update(cx, |model, _cx| {
            model
                .project()
                .project_id()
                .expect("fresh project has an id")
                .to_string()
        });

        cx.update(|cx| save_as_to(model.clone(), first.clone(), Vec::new(), cx));
        cx.run_until_parked();
        let after_first = model.update(cx, |model, _cx| {
            model.project().project_id().expect("id kept").to_string()
        });
        assert_eq!(after_first, original_id, "first save keeps the id");

        cx.update(|cx| save_as_to(model.clone(), second.clone(), Vec::new(), cx));
        cx.run_until_parked();
        let forked_id = model.update(cx, |model, _cx| {
            assert_eq!(model.mmtl_path(), Some(second.as_path()));
            model.project().project_id().expect("id forked").to_string()
        });
        assert_ne!(forked_id, original_id, "save-as elsewhere forks");
        let on_disk = load_project_from_disk(&second)
            .expect("load second")
            .project;
        assert_eq!(on_disk.project_id(), Some(forked_id.as_str()));

        cx.update(|cx| save_as_to(model.clone(), second.clone(), Vec::new(), cx));
        cx.run_until_parked();
        let after_same = model.update(cx, |model, _cx| {
            model.project().project_id().expect("id kept").to_string()
        });
        assert_eq!(after_same, forked_id, "save-as to same path keeps the id");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: `open_path` loads a real `.mmtl` off-thread
    /// into the existing model (clean, path + recents
    /// recorded); re-opening the same path dedups - the loaded
    /// project is not replaced and dirty is preserved.
    #[gpui_kit::test]
    fn open_loads_then_dedup_activates(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("open");
        let png = dir.join("page.png");
        write_tiny_png(&png);
        let (project, entry_id, _profile_id) = sample_project(&png);
        let dest = dir.join("solo.mmtl");
        save_project_to_disk(&project, &super::InpaintSavePayload::default(), &dest)
            .expect("fixture save");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        cx.update(|cx| open_path(model.clone(), dest.clone(), cx));
        // The load is in flight until the worker resolves: the shell
        // splash gates on this flag (SH-01, #323).
        assert!(model.update(cx, |model, _cx| model.is_loading()));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(!model.is_loading(), "a resolved load clears the flag");
            assert!(!model.is_dirty(), "freshly loaded project is clean");
            assert_eq!(model.mmtl_path(), Some(dest.as_path()));
            assert_eq!(model.project().image_count(), 1);
            assert_eq!(model.project().series(), Some("Solo Leveling"));
            assert_eq!(
                model.status().as_str(),
                "Loaded solo (1 image(s))",
                "legacy loaded-status wording"
            );
        });
        // Recents recorded (store membership, not position:
        // parallel tests share the store).
        let dest_string = dest.to_string_lossy().into_owned();
        let recents = easyscanlate_settings::get(|s| s.recent_projects.clone());
        assert!(
            recents.iter().any(|r| r.path == dest_string),
            "open records the path in recents"
        );

        // Dirty the loaded project, then re-open the same path:
        // dedup must not reload (edit survives) nor clean.
        model.update(cx, |model, cx| {
            model.set_translation(entry_id, Some("Unsaved edit".to_string()), cx);
        });
        assert!(model.update(cx, |model, _cx| model.is_dirty()));
        cx.update(|cx| open_path(model.clone(), dest.clone(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(model.is_dirty(), "dedup-open preserves dirty");
            assert_eq!(
                model.status().as_str(),
                "Already open: solo",
                "legacy dedup status wording"
            );
            assert_eq!(
                model.project().display_text_for(entry_id),
                Some("Unsaved edit"),
                "dedup-open does not reload over the edit"
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Open failures surface in the status line and leave the
    /// model untouched: missing file (synchronous legacy
    /// `Missing:` + index drop) and invalid archive (async
    /// load error).
    #[gpui_kit::test]
    fn open_missing_and_invalid_report_in_status(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("openfail");
        let missing = dir.join("gone.mmtl");
        let invalid = dir.join("bad.mmtl");
        std::fs::write(&invalid, b"x").expect("write invalid fixture");

        let model = cx.new(|_| ProjectModel::new(Project::new()));

        cx.update(|cx| open_path(model.clone(), missing.clone(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert_eq!(
                model.status().as_str(),
                format!("Missing: {}", missing.display())
            );
            assert_eq!(model.mmtl_path(), None);
            assert!(!model.is_dirty());
        });

        cx.update(|cx| open_path(model.clone(), invalid, cx));
        assert!(model.update(cx, |model, _cx| model.is_loading()));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(
                !model.is_loading(),
                "a failed load also clears the in-flight flag"
            );
            assert!(
                model
                    .status()
                    .as_str()
                    .starts_with("Couldn't open the project:"),
                "load failure reported in status: {}",
                model.status()
            );
            assert_eq!(model.mmtl_path(), None);
            assert!(!model.is_dirty(), "failed load changes no state");
            assert_eq!(model.project().image_count(), 0);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#260): a failing save opens the in-window
    /// error dialog; Copy details writes the full title/path
    /// text, Retry dismisses and reruns the save (succeeding
    /// once the destination is writable), and OK dismisses a
    /// later failure without retrying.
    #[gpui_kit::test]
    fn failing_save_opens_dialog_and_copy_retry_ok_behave(cx: &mut TestAppContext) {
        let dir = temp_dir("savedialog");
        let dest = dir.join("missing").join("chapter.mmtl");
        let mut vcx = open_host(cx);
        let model = cx.new(|_| ProjectModel::new(Project::new()));

        vcx.update(|_, cx| save_as_to(model.clone(), dest.clone(), Vec::new(), cx));
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "save failure draws the dialog body"
        );
        assert!(
            vcx.debug_bounds(ERROR_COPY_SELECTOR).is_some(),
            "save failure draws Copy details"
        );
        assert!(
            vcx.debug_bounds(ERROR_RETRY_SELECTOR).is_some(),
            "save failure draws Retry"
        );

        click(&mut vcx, ERROR_COPY_SELECTOR);
        render_dialog(&mut vcx);
        let copied = vcx
            .update(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
            .expect("Copy details wrote the clipboard");
        assert!(
            copied.contains("Couldn't save the project"),
            "copy text carries the title: {copied}"
        );
        assert!(
            copied.contains(&dest.display().to_string()),
            "copy text carries the destination: {copied}"
        );
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_some(),
            "dialog stays open after Copy"
        );

        // Make the retried destination writable, then Retry.
        std::fs::create_dir_all(dest.parent().expect("dest parent")).expect("parent dir");
        click(&mut vcx, ERROR_RETRY_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "Retry dismisses before running"
        );
        assert!(dest.exists(), "Retry saved to the same destination");
        assert!(
            vcx.update(|_, cx| model.read(cx).status().starts_with("Saved to ")),
            "retried save reports the legacy success status"
        );

        // A second failure is dismissed with OK only.
        let bad = dir.join("gone").join("second.mmtl");
        vcx.update(|_, cx| save_as_to(model.clone(), bad.clone(), Vec::new(), cx));
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_some(),
            "second failure draws the dialog"
        );
        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the dialog"
        );
        assert!(!bad.exists(), "OK does not retry the save");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#260): both open failure shapes interrupt:
    /// the synchronous missing-file decision (deferred out of
    /// the window update) and the async invalid-archive load.
    #[gpui_kit::test]
    fn failing_open_opens_dialog_and_ok_dismisses(cx: &mut TestAppContext) {
        let dir = temp_dir("opendialog");
        let missing = dir.join("gone.mmtl");
        let invalid = dir.join("bad.mmtl");
        std::fs::write(&invalid, b"x").expect("write invalid fixture");
        let mut vcx = open_host(cx);
        let model = cx.new(|_| ProjectModel::new(Project::new()));

        vcx.update(|_, cx| open_path(model.clone(), missing.clone(), cx));
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "missing file draws the dialog"
        );
        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the missing-file dialog"
        );

        vcx.update(|_, cx| open_path(model.clone(), invalid, cx));
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "load failure draws the dialog"
        );
        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the load-failure dialog"
        );
        assert!(vcx.update(|_, cx| {
            model
                .read(cx)
                .status()
                .starts_with("Couldn't open the project:")
        }));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
