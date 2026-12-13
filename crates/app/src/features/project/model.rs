//! Data-only GPUI entity wrapping the pure domain [`Project`].
//!
//! `ProjectModel` is the project feature's single retained data
//! source (plan sections 3.4 and 4.2): the pure
//! `easyscanlate_model::Project` stays toolkit-free inside the
//! entity, while this wrapper owns the GPUI-facing state around
//! it - the unsaved-changes flag, the `.mmtl` path, and the status
//! line - and republishes every domain mutation as a GPUI event.
//!
//! Contract, mirroring `model/src/project.rs`:
//!
//! - Every mutating method calls the matching pure
//!   `*_with_event` method (or, for inpaint patches, the pure
//!   method that already returns a [`ModelEvent`]) and then, in
//!   the same `Context`, queues exactly one `cx.notify()` for
//!   `observe` subscribers and one `cx.emit(..)` per returned
//!   event, in the order the pure layer produced them, for
//!   `subscribe` subscribers. GPUI delivers both after the
//!   current update finishes, so subscribers always read
//!   committed state; event payloads are snapshots of their own
//!   operation.
//! - A pure operation that reports no event (`None`) is a silent
//!   no-op here too: no emit, no notify, no dirty change.
//! - Emitting any `ModelEvent` marks the model dirty. This is
//!   the legacy behaviour of `handle_model_event` in
//!   `src/app/state.rs`, which set `dirty = true` for every
//!   variant; keeping it in the wrapper means editors no longer
//!   re-derive the flag from events.
//! - Save/load-state changes are *not* `ModelEvent`s (no such
//!   variant exists): [`ProjectModel::mark_saved`],
//!   [`ProjectModel::replace_loaded_project`],
//!   [`ProjectModel::begin_load`]/[`ProjectModel::finish_load`],
//!   and [`ProjectModel::set_status`] only `notify()` observers.
//! - The inner [`Project`] is private. There is deliberately no
//!   `project_mut` escape hatch - bypassing the wrapper would
//!   skip dirty tracking, notification, and events. Pure
//!   mutators with no event variant at all (for example the
//!   deprecated by-index inpaint removal) are not wrapped; a
//!   freshly loaded project carries that state in through the
//!   constructors (or `replace_loaded_project`, the P4-02 load
//!   seam). `set_series` is the one exception: no `ModelEvent`
//!   variant describes a series change, so its wrapper marks
//!   dirty + notifies like the legacy `apply_series_change`
//!   handler did.
//!
//! The wrapper is data-only by design: no `Render`, no widget
//! code, no dependency beyond `gpui_kit` primitives and the pure
//! model crate. Views obtain the handle, `observe` it for
//! redraws, and `subscribe` to `ModelEvent` for semantic
//! reactions, retaining the returned `Subscription`s for their
//! own lifetime.

use std::path::{Path, PathBuf};

use easyscanlate_model::{
    EntryId, EntryStyle, ImageId, InpaintId, ModelEvent, NewEntry, ProfileId, Project, Quad,
};
use gpui_kit::{Context, EventEmitter, SharedString};

use super::io::LoadedAssets;

/// GPUI entity holding one chapter's pure [`Project`] plus its
/// save state. See the module docs for the event contract.
pub(crate) struct ProjectModel {
    project: Project,
    dirty: bool,
    mmtl_path: Option<PathBuf>,
    status: SharedString,
    /// A `.mmtl` load is in flight for this model (the project-open
    /// splash gate; set by the P4-02 loader and cleared when its
    /// result lands).
    loading: bool,
    /// Monotonic load counter: the splash status animation keys on
    /// it so every new open restarts the 6s cycle instead of
    /// resuming the previous load's stage.
    load_generation: u64,
    /// Retained extraction guard + inpaint files of the last
    /// loaded project (P4-02; see io::LoadedAssets). None
    /// for a fresh or test-ui fake model. Kept across saves:
    /// extracted page images stay addressable until the next
    /// load replaces them.
    loaded_assets: Option<LoadedAssets>,
}

impl EventEmitter<ModelEvent> for ProjectModel {}

impl ProjectModel {
    /// Wrap a project that has no `.mmtl` path yet, not dirty.
    pub(crate) fn new(project: Project) -> Self {
        Self {
            project,
            dirty: false,
            mmtl_path: None,
            status: SharedString::from(""),
            loading: false,
            load_generation: 0,
            loaded_assets: None,
        }
    }

    /// Wrap a project loaded from (or already saved to)
    /// `mmtl_path`, not dirty.
    #[cfg(test)]
    pub(crate) fn with_mmtl_path(project: Project, mmtl_path: PathBuf) -> Self {
        Self {
            mmtl_path: Some(mmtl_path),
            ..Self::new(project)
        }
    }

    /// The wrapped pure project, read-only. All mutation goes
    /// through this wrapper's methods.
    pub(crate) fn project(&self) -> &Project {
        &self.project
    }

    /// Whether the project has unsaved changes.
    pub(crate) fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The `.mmtl` path the project was loaded from or last
    /// saved to, if any.
    pub(crate) fn mmtl_path(&self) -> Option<&Path> {
        self.mmtl_path.as_deref()
    }

    /// The retained status line. Empty until a caller sets one.
    pub(crate) fn status(&self) -> &SharedString {
        &self.status
    }

    /// Set the status line. Notifies observers only when the
    /// text actually changes.
    pub(crate) fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        let status = status.into();
        if status.as_str() != self.status.as_str() {
            self.status = status;
            cx.notify();
        }
    }

    /// Whether a `.mmtl` load is in flight for this model.
    pub(crate) fn is_loading(&self) -> bool {
        self.loading
    }

    /// Generation of the current (or last completed) load; the
    /// project-open splash keys its status animation on it.
    pub(crate) fn load_generation(&self) -> u64 {
        self.load_generation
    }

    /// Mark an off-thread load in flight and set its status line
    /// ("Loading <path>...", legacy placeholder wording). Load
    /// state is construction-equivalent: no dirty change and no
    /// `ModelEvent`, only an observer notification.
    pub(crate) fn begin_load(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.loading = true;
        self.load_generation = self.load_generation.wrapping_add(1);
        self.status = status.into();
        cx.notify();
    }

    /// Clear the in-flight flag once the loader resolved (success
    /// or failure). Observe-only, like `begin_load`.
    pub(crate) fn finish_load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.loading = false;
            cx.notify();
        }
    }

    /// Record a successful save to `mmtl_path`: stores the path
    /// and clears the dirty flag. Observe-only - no `ModelEvent`
    /// variant describes a save.
    pub(crate) fn mark_saved(&mut self, mmtl_path: PathBuf, cx: &mut Context<Self>) {
        self.mmtl_path = Some(mmtl_path);
        self.dirty = false;
        cx.notify();
    }

    /// Swap in a freshly loaded project (the P4-02 open seam):
    /// replaces the inner project, retained loaded assets, and
    /// path, clears dirty, and sets the status line - one
    /// observer notification, no ModelEvent (a load is
    /// construction-equivalent, like with_mmtl_path, so
    /// subscribers redraw from the committed state instead of
    /// replaying per-entry events for content that was never
    /// edited in-session).
    pub(crate) fn replace_loaded_project(
        &mut self,
        project: Project,
        mmtl_path: PathBuf,
        assets: LoadedAssets,
        status: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.project = project;
        self.mmtl_path = Some(mmtl_path);
        self.loaded_assets = Some(assets);
        self.dirty = false;
        self.loading = false;
        self.status = status;
        cx.notify();
    }

    /// Swap in a recovered autosave project (P4-04, #123):
    /// replaces the inner project and marks dirty (recovered
    /// work stays unsaved until the next manual save - legacy
    /// parity), preserving the recorded path and retained
    /// loaded assets (extracted page images stay addressable).
    /// One notify, no ModelEvent (a recovery swap is
    /// load-equivalent, like replace_loaded_project).
    pub(crate) fn apply_autosave_recovery(
        &mut self,
        project: Project,
        status: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.project = project;
        self.dirty = true;
        self.loading = false;
        self.status = status;
        cx.notify();
    }

    /// Extracted inpaint PNG files retained from the last load
    /// (empty for a fresh/fake model); a save resolves these
    /// with the PageCache's in-session layers, both off-thread.
    pub(crate) fn loaded_inpaint_files(&self) -> &[(ImageId, [f32; 4], PathBuf)] {
        match &self.loaded_assets {
            Some(assets) => assets.inpaint_files(),
            None => &[],
        }
    }

    /// Forget the retained inpaint PNG of a patch that left the
    /// model (issue #255). Save packages `loaded_inpaint_files`,
    /// so dropping the model patch alone would let a later save
    /// write its pixels back as an orphan and resurrect the
    /// patch on reload. Returns whether a file was removed.
    ///
    /// Called from the same delete flow whose `InpaintRemoved`
    /// already marked the model dirty and notified observers;
    /// this is save-state housekeeping, so it queues neither.
    pub(crate) fn forget_retained_inpaint_file(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
    ) -> bool {
        match &mut self.loaded_assets {
            Some(assets) => assets.forget_inpaint_file(image_id, bounds),
            None => false,
        }
    }

    /// Set the project series (None = standalone), normalized
    /// with the settings store's one series normalization. No
    /// ModelEvent variant exists for series, so this is a
    /// dirty + notify save-state-style change (legacy
    /// apply_series_change set dirty the same way); returns
    /// whether the series actually changed.
    pub(crate) fn set_series(&mut self, series: Option<String>, cx: &mut Context<Self>) -> bool {
        let series = easyscanlate_settings::series::normalize_series(series);
        if series.as_deref() == self.project.series() {
            return false;
        }
        self.project.set_series(series);
        self.dirty = true;
        cx.notify();
        true
    }

    /// Stamp a project id when the pure project has none
    /// (legacy files predating ids), returning the id. Identity
    /// only - no event, no dirty change; the surrounding save
    /// owns the dirty transition.
    pub(crate) fn ensure_project_id(&mut self, cx: &mut Context<Self>) -> String {
        match self.project.project_id() {
            Some(id) => id.to_string(),
            None => {
                let id = self.project.ensure_project_id();
                cx.notify();
                id
            }
        }
    }

    /// Fork a fresh project id (save-as to a different path:
    /// the copy diverges, legacy handle_save_picked parity),
    /// returning the new id.
    pub(crate) fn fork_project_id(&mut self, cx: &mut Context<Self>) -> String {
        let id = self.project.fork_project_id();
        cx.notify();
        id
    }

    /// Queue one observer notification and one typed event for
    /// a single-event operation, marking the model dirty.
    fn emit_one(&mut self, cx: &mut Context<Self>, event: ModelEvent) {
        self.dirty = true;
        cx.notify();
        cx.emit(event);
    }

    /// Queue one observer notification and then each event, in
    /// order, for a multi-event operation (for example
    /// `store_translation`, which can create and select a
    /// profile before updating text). One coherent operation
    /// notifies observers once, however many events it emits.
    fn emit_many(&mut self, cx: &mut Context<Self>, events: Vec<ModelEvent>) {
        if events.is_empty() {
            return;
        }
        self.dirty = true;
        cx.notify();
        for event in events {
            cx.emit(event);
        }
    }

    /// Emit an optional event, returning whether one fired.
    /// `None` from the pure layer means the operation changed
    /// nothing, so nothing is queued here either.
    fn emit_opt(&mut self, cx: &mut Context<Self>, event: Option<ModelEvent>) -> bool {
        match event {
            Some(event) => {
                self.emit_one(cx, event);
                true
            }
            None => false,
        }
    }

    /// Add an image. Emits `ImageAdded` once.
    pub(crate) fn add_image(
        &mut self,
        path: impl Into<String>,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> ImageId {
        let (image_id, event) = self.project.add_image_with_event(path, width, height);
        self.emit_one(cx, event);
        image_id
    }

    /// Append OCR entries for an image, returning their ids.
    /// Emits `EntriesAdded` once with those ids. An empty batch
    /// emits nothing and returns `None`.
    pub(crate) fn append_ocr_for_image(
        &mut self,
        image_id: ImageId,
        entries: Vec<NewEntry>,
        cx: &mut Context<Self>,
    ) -> Option<Vec<EntryId>> {
        let event = self
            .project
            .append_ocr_for_image_with_event(image_id, entries)?;
        let ModelEvent::EntriesAdded { ids, .. } = &event else {
            return None;
        };
        let ids = ids.clone();
        self.emit_one(cx, event);
        Some(ids)
    }

    /// Set an entry's text in the selected profile. Emits
    /// `EntryTextUpdated` once.
    pub(crate) fn set_translation(
        &mut self,
        entry_id: EntryId,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let event = self.project.set_translation_with_event(entry_id, text);
        self.emit_one(cx, event);
    }

    /// Store `text` for an entry in the named profile, creating
    /// and selecting it first when needed. Emits, in order, any
    /// of `ProfileCreated` and `ProfileSelected`, then
    /// `EntryTextUpdated`, with one observer notification for
    /// the whole operation.
    pub(crate) fn store_translation(
        &mut self,
        profile_name: &str,
        entry_id: EntryId,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> ProfileId {
        let (profile_id, events) =
            self.project
                .store_translation_with_event(profile_name, entry_id, text);
        self.emit_many(cx, events);
        profile_id
    }

    /// Store translations for many entries in the named
    /// profile as one coherent operation (the batch
    /// translate apply, issue #133): profile create/select
    /// events fire once, then one EntryTextUpdated per
    /// entry, with a single observer notification for the
    /// whole batch. An empty batch emits nothing and
    /// returns the selected profile id.
    pub(crate) fn store_translations(
        &mut self,
        profile_name: &str,
        entries: &[(EntryId, Option<String>)],
        cx: &mut Context<Self>,
    ) -> ProfileId {
        let mut profile_id = None;
        let mut events = Vec::new();
        for (entry_id, text) in entries {
            let (id, entry_events) =
                self.project
                    .store_translation_with_event(profile_name, *entry_id, text.clone());
            profile_id = Some(id);
            events.extend(entry_events);
        }
        match profile_id {
            Some(id) => {
                self.emit_many(cx, events);
                id
            }
            None => self.project.profiles.selected_id(),
        }
    }

    /// Set an entry's style. Emits `EntryStyleUpdated` once.
    pub(crate) fn set_entry_style(
        &mut self,
        entry_id: EntryId,
        style: EntryStyle,
        cx: &mut Context<Self>,
    ) {
        let event = self.project.set_entry_style_with_event(entry_id, style);
        self.emit_one(cx, event);
    }

    /// Set an entry's view quad (move/resize/distort). Emits
    /// `EntryMoved` once carrying the new quad.
    pub(crate) fn set_view_quad(&mut self, entry_id: EntryId, quad: Quad, cx: &mut Context<Self>) {
        let event = self.project.set_view_quad_with_event(entry_id, quad);
        self.emit_one(cx, event);
    }

    /// Revert an entry's transform to its OCR quad, keeping its
    /// position. Emits `EntryMoved` when an override existed;
    /// returns whether it fired.
    pub(crate) fn revert_transform(&mut self, entry_id: EntryId, cx: &mut Context<Self>) -> bool {
        let event = self.project.revert_transform_with_event(entry_id);
        self.emit_opt(cx, event)
    }

    /// Soft-delete an entry. Emits `EntryDeleted` when an entry
    /// with that id exists; unknown ids are silent no-ops.
    pub(crate) fn delete_entry(&mut self, entry_id: EntryId, cx: &mut Context<Self>) -> bool {
        let event = self.project.delete_entry_with_event(entry_id);
        self.emit_opt(cx, event)
    }

    /// Restore a soft-deleted entry. Emits `EntryRestored` when
    /// an entry was actually restored.
    #[cfg(test)]
    pub(crate) fn restore_entry(&mut self, entry_id: EntryId, cx: &mut Context<Self>) -> bool {
        let event = self.project.restore_entry_with_event(entry_id);
        self.emit_opt(cx, event)
    }

    /// Reorder one image's entries by position. Emits
    /// `EntriesReordered` once.
    pub(crate) fn reorder_entries_for_image(&mut self, image_id: ImageId, cx: &mut Context<Self>) {
        let event = self.project.reorder_entries_for_image_with_event(image_id);
        self.emit_one(cx, event);
    }

    /// Create a profile without selecting it. Emits
    /// `ProfileCreated` once and returns the new id.
    pub(crate) fn create_profile(
        &mut self,
        name: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> ProfileId {
        let (profile_id, event) = self.project.create_profile_with_event(name);
        self.emit_one(cx, event);
        profile_id
    }

    /// Select a profile. Emits `ProfileSelected` when the id
    /// exists (including when already selected, matching the
    /// pure layer); unknown ids are silent no-ops.
    pub(crate) fn select_profile(&mut self, id: ProfileId, cx: &mut Context<Self>) -> bool {
        let event = self.project.select_profile_with_event(id);
        self.emit_opt(cx, event)
    }

    /// Remove a non-selected profile. Emits `ProfileRemoved`
    /// when a profile was actually removed.
    #[cfg(test)]
    pub(crate) fn remove_profile(&mut self, id: ProfileId, cx: &mut Context<Self>) -> bool {
        let event = self.project.remove_profile_with_event(id);
        self.emit_opt(cx, event)
    }

    /// Rename a profile. Emits `ProfileRenamed` when a profile
    /// was actually renamed.
    #[cfg(test)]
    pub(crate) fn rename_profile(
        &mut self,
        id: ProfileId,
        new_name: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let event = self.project.rename_profile_with_event(id, new_name);
        self.emit_opt(cx, event)
    }

    /// Fork a fresh profile off the original when it is
    /// selected, selecting the fork. Emits `ProfileCreated`
    /// then `ProfileSelected` with one notification, and
    /// returns the fork's name. When the original is not
    /// selected this is a silent no-op.
    pub(crate) fn fork_for_edit(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let (name, events) = self.project.fork_for_edit_with_event()?;
        self.emit_many(cx, events);
        Some(name)
    }

    /// Add an inpaint patch from bounds alone (legacy path, no
    /// quad). Emits `InpaintAdded` once and returns its id.
    #[cfg(test)]
    pub(crate) fn add_inpaint_patch(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
        cx: &mut Context<Self>,
    ) -> InpaintId {
        let event = self.project.add_inpaint_patch(image_id, bounds);
        self.emit_one(cx, event.clone());
        inpaint_added_id(&event)
    }

    /// Add an inpaint patch with its quad, deriving the bounds.
    /// Emits `InpaintAdded` once and returns its id.
    #[cfg(test)]
    pub(crate) fn add_inpaint_patch_with_quad(
        &mut self,
        image_id: ImageId,
        quad: Quad,
        cx: &mut Context<Self>,
    ) -> InpaintId {
        let event = self.project.add_inpaint_patch_with_quad(image_id, quad);
        self.emit_one(cx, event.clone());
        inpaint_added_id(&event)
    }

    /// Add an inpaint patch where bounds and quad are both
    /// known. Emits `InpaintAdded` once and returns its id.
    pub(crate) fn add_inpaint_patch_with_bounds_and_quad(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
        quad: Option<Quad>,
        cx: &mut Context<Self>,
    ) -> InpaintId {
        let event = self
            .project
            .add_inpaint_patch_with_bounds_and_quad(image_id, bounds, quad);
        self.emit_one(cx, event.clone());
        inpaint_added_id(&event)
    }

    /// Remove an inpaint patch by stable id. Emits
    /// `InpaintRemoved` when a patch was actually removed.
    pub(crate) fn remove_inpaint_patch(&mut self, id: InpaintId, cx: &mut Context<Self>) -> bool {
        let event = self.project.remove_inpaint_patch(id);
        self.emit_opt(cx, event)
    }

    /// Set an entry's note. Emits `NoteUpdated` once.
    #[cfg(test)]
    pub(crate) fn set_note(&mut self, entry_id: EntryId, note: String, cx: &mut Context<Self>) {
        let event = self.project.set_note_with_event(entry_id, note);
        self.emit_one(cx, event);
    }
}

/// The id carried by an `InpaintAdded` event. The pure inpaint
/// constructors always return that variant; anything else is a
/// bug in the pure layer, not a recoverable state.
fn inpaint_added_id(event: &ModelEvent) -> InpaintId {
    match event {
        ModelEvent::InpaintAdded { id, .. } => *id,
        other => unreachable!("inpaint constructors always return InpaintAdded, got {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyscanlate_model::{EntrySource, NewEntry};
    use gpui_kit::{AppContext as _, Entity, Subscription, TestAppContext};

    use super::*;

    /// Test observer standing in for a future editor view: it
    /// retains its subscriptions on itself (dropping it
    /// unsubscribes), records every typed event payload, and
    /// snapshots the dirty flag each time `observe` fires.
    struct Recorder {
        events: Vec<ModelEvent>,
        observed: usize,
        dirty_when_observed: Vec<bool>,
        _subscriptions: Vec<Subscription>,
    }

    impl Recorder {
        fn new(model: &Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
            let subscribed = cx.subscribe(model, |this, _model, event: &ModelEvent, _cx| {
                this.events.push(event.clone());
            });
            let observed = cx.observe(model, |this, model, cx| {
                this.observed += 1;
                this.dirty_when_observed.push(model.read(cx).is_dirty());
            });
            Self {
                events: Vec::new(),
                observed: 0,
                dirty_when_observed: Vec::new(),
                _subscriptions: vec![subscribed, observed],
            }
        }
    }

    fn sample_quad() -> Quad {
        Quad {
            points: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        }
    }

    fn shifted_quad(dx: f32) -> Quad {
        Quad {
            points: [[dx, 5.0], [dx + 10.0, 5.0], [dx + 10.0, 15.0], [dx, 15.0]],
        }
    }

    fn new_entry(text: &str, quad: Quad) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad,
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<ProjectModel>, Entity<Recorder>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let recorder = {
            let model = model.clone();
            cx.new(move |cx| Recorder::new(&model, cx))
        };
        (model, recorder)
    }

    /// A model with one image and one entry, plus a recorder
    /// subscribed before the entry was appended. Call
    /// `clear_recorder` for a clean slate per operation.
    fn setup_with_entry(
        cx: &mut TestAppContext,
    ) -> (Entity<ProjectModel>, Entity<Recorder>, ImageId, EntryId) {
        let (model, recorder) = setup(cx);
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 100.0, 200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![new_entry("raw", sample_quad())], cx)
            })
            .expect("one appended entry");
        cx.run_until_parked();
        (model, recorder, image_id, ids[0])
    }

    fn clear_recorder(cx: &mut TestAppContext, recorder: &Entity<Recorder>) {
        recorder.update(cx, |recorder, _cx| {
            recorder.events.clear();
            recorder.observed = 0;
            recorder.dirty_when_observed.clear();
        });
    }

    fn events(cx: &mut TestAppContext, recorder: &Entity<Recorder>) -> Vec<ModelEvent> {
        recorder.update(cx, |recorder, _cx| recorder.events.clone())
    }

    fn observed(cx: &mut TestAppContext, recorder: &Entity<Recorder>) -> usize {
        recorder.update(cx, |recorder, _cx| recorder.observed)
    }

    fn dirty_when_observed(cx: &mut TestAppContext, recorder: &Entity<Recorder>) -> Vec<bool> {
        recorder.update(cx, |recorder, _cx| recorder.dirty_when_observed.clone())
    }

    fn is_dirty(cx: &mut TestAppContext, model: &Entity<ProjectModel>) -> bool {
        model.update(cx, |model, _cx| model.is_dirty())
    }

    #[test]
    fn constructors_start_clean_with_expected_path_and_status() {
        let fresh = ProjectModel::new(Project::new());
        assert!(!fresh.is_dirty());
        assert_eq!(fresh.mmtl_path(), None);
        assert_eq!(fresh.status().as_str(), "");
        assert_eq!(fresh.project().image_count(), 0);

        let loaded = ProjectModel::with_mmtl_path(Project::new(), PathBuf::from("a.mmtl"));
        assert_eq!(loaded.mmtl_path(), Some(Path::new("a.mmtl")));
        assert!(!loaded.is_dirty());
    }

    /// Load state (SH-01, #323): the project-open splash gates on
    /// `is_loading`; entering/leaving a load is construction-
    /// equivalent (notifies only) and every open bumps the
    /// generation the splash animation keys on.
    #[gpui_kit::test]
    fn load_state_tracks_in_flight_loads_without_dirtying(cx: &mut TestAppContext) {
        let (model, recorder) = setup(cx);
        assert!(!model.update(cx, |model, _cx| model.is_loading()));
        assert_eq!(model.update(cx, |model, _cx| model.load_generation()), 0);

        let generation = model.update(cx, |model, cx| {
            model.begin_load("Loading chapter.mmtl...", cx);
            model.load_generation()
        });
        cx.run_until_parked();
        assert!(model.update(cx, |model, _cx| model.is_loading()));
        assert_eq!(generation, 1);
        assert_eq!(
            model.update(cx, |model, _cx| model.status().as_str().to_owned()),
            "Loading chapter.mmtl..."
        );
        assert!(!is_dirty(cx, &model), "a load never dirties the model");
        assert!(events(cx, &recorder).is_empty());
        assert_eq!(observed(cx, &recorder), 1);

        model.update(cx, |model, cx| model.finish_load(cx));
        cx.run_until_parked();
        assert!(!model.update(cx, |model, _cx| model.is_loading()));
        assert_eq!(observed(cx, &recorder), 2);

        // Finishing an idle model is a no-op.
        model.update(cx, |model, cx| model.finish_load(cx));
        cx.run_until_parked();
        assert_eq!(observed(cx, &recorder), 2);

        // Every open bumps the generation so the splash restarts
        // its status cycle.
        let generation = model.update(cx, |model, cx| {
            model.begin_load("Loading other.mmtl...", cx);
            model.load_generation()
        });
        assert_eq!(generation, 2);
    }

    #[gpui_kit::test]
    fn add_image_emits_once_notifies_once_and_marks_dirty(cx: &mut TestAppContext) {
        let (model, recorder) = setup(cx);
        assert!(!is_dirty(cx, &model));
        assert!(events(cx, &recorder).is_empty());
        assert_eq!(observed(cx, &recorder), 0);

        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        cx.run_until_parked();

        assert_eq!(
            events(cx, &recorder),
            vec![ModelEvent::ImageAdded { image_id }]
        );
        assert_eq!(observed(cx, &recorder), 1);
        // The observer already sees the committed dirty flag.
        assert_eq!(dirty_when_observed(cx, &recorder), vec![true]);
        assert!(is_dirty(cx, &model));
        assert_eq!(
            model.update(cx, |model, _cx| model.project().image_count()),
            1
        );
    }

    #[gpui_kit::test]
    fn append_entries_emits_entries_added_once(cx: &mut TestAppContext) {
        let (model, recorder, image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        // Empty batches are silent no-ops: no event, no notify.
        let none = model.update(cx, |model, cx| {
            model.append_ocr_for_image(image_id, Vec::new(), cx)
        });
        cx.run_until_parked();
        assert_eq!(none, None);
        assert!(events(cx, &recorder).is_empty());
        assert_eq!(observed(cx, &recorder), 0);

        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    image_id,
                    vec![
                        new_entry("one", sample_quad()),
                        new_entry("two", sample_quad()),
                    ],
                    cx,
                )
            })
            .expect("appended ids");
        cx.run_until_parked();

        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], entry_id);
        assert_eq!(
            events(cx, &recorder),
            vec![ModelEvent::EntriesAdded {
                image_id,
                ids: ids.clone(),
            }]
        );
        assert_eq!(observed(cx, &recorder), 1);
        assert_eq!(
            model.update(cx, |model, _cx| model.project().visible_count_for(image_id)),
            3
        );
    }

    #[gpui_kit::test]
    fn text_and_style_updates_emit_once_each(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        let profile_id = model.update(cx, |model, _cx| model.project().profiles.selected_id());
        model.update(cx, |model, cx| {
            model.set_translation(entry_id, Some("Hello".to_string()), cx)
        });
        cx.run_until_parked();

        assert_eq!(
            events(cx, &recorder),
            vec![ModelEvent::EntryTextUpdated {
                id: entry_id,
                profile: profile_id,
            }]
        );
        assert_eq!(observed(cx, &recorder), 1);
        assert_eq!(
            model.update(cx, |model, _cx| model
                .project()
                .display_text_for(entry_id)
                .map(str::to_owned)),
            Some("Hello".to_string())
        );

        let style = EntryStyle {
            font_size: 30.0,
            ..EntryStyle::default()
        };
        model.update(cx, |model, cx| {
            model.set_entry_style(entry_id, style.clone(), cx)
        });
        cx.run_until_parked();

        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::EntryTextUpdated {
                    id: entry_id,
                    profile: profile_id,
                },
                ModelEvent::EntryStyleUpdated { id: entry_id },
            ]
        );
        assert_eq!(observed(cx, &recorder), 2);
        assert_eq!(
            model.update(cx, |model, _cx| model.project().entry_style(entry_id)),
            style
        );
    }

    #[gpui_kit::test]
    fn move_revert_and_reorder_emit_entry_moved_and_reordered(cx: &mut TestAppContext) {
        let (model, recorder, image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        // No view-quad override yet: revert is a silent no-op.
        let not_reverted = model.update(cx, |model, cx| model.revert_transform(entry_id, cx));
        cx.run_until_parked();
        assert!(!not_reverted);
        assert!(events(cx, &recorder).is_empty());
        assert_eq!(observed(cx, &recorder), 0);

        let moved = shifted_quad(40.0);
        model.update(cx, |model, cx| model.set_view_quad(entry_id, moved, cx));
        cx.run_until_parked();

        let reverted = model.update(cx, |model, cx| model.revert_transform(entry_id, cx));
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.reorder_entries_for_image(image_id, cx)
        });
        cx.run_until_parked();

        assert!(reverted);
        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::EntryMoved {
                    id: entry_id,
                    quad: moved,
                },
                // Revert keeps the moved position (tl corner at
                // 40,5) with the original OCR shape.
                ModelEvent::EntryMoved {
                    id: entry_id,
                    quad: sample_quad().translate(40.0, 5.0),
                },
                ModelEvent::EntriesReordered { image_id },
            ]
        );
        assert_eq!(observed(cx, &recorder), 3);
    }

    #[gpui_kit::test]
    fn delete_and_restore_emit_and_unknown_ids_are_silent(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        let deleted_unknown = model.update(cx, |model, cx| model.delete_entry(EntryId(999), cx));
        cx.run_until_parked();
        assert!(!deleted_unknown);
        assert!(events(cx, &recorder).is_empty());
        assert_eq!(observed(cx, &recorder), 0);

        let deleted = model.update(cx, |model, cx| model.delete_entry(entry_id, cx));
        cx.run_until_parked();
        assert!(deleted);
        assert!(model.update(cx, |model, _cx| model.project().entry(entry_id).is_none()));

        let restored = model.update(cx, |model, cx| model.restore_entry(entry_id, cx));
        cx.run_until_parked();
        assert!(restored);
        assert!(model.update(cx, |model, _cx| model.project().entry(entry_id).is_some()));

        // Already visible: restore is a no-op in the pure layer.
        let restored_again = model.update(cx, |model, cx| model.restore_entry(entry_id, cx));
        cx.run_until_parked();
        assert!(!restored_again);

        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::EntryDeleted { id: entry_id },
                ModelEvent::EntryRestored { id: entry_id },
            ]
        );
        assert_eq!(observed(cx, &recorder), 2);
    }

    #[gpui_kit::test]
    fn profile_lifecycle_emits_each_variant_in_order(cx: &mut TestAppContext) {
        let (model, recorder) = setup(cx);
        let original_id = model.update(cx, |model, _cx| model.project().profiles.selected_id());

        let jp_id = model.update(cx, |model, cx| model.create_profile("JP", cx));
        cx.run_until_parked();
        let selected = model.update(cx, |model, cx| model.select_profile(jp_id, cx));
        cx.run_until_parked();
        let selected_unknown =
            model.update(cx, |model, cx| model.select_profile(ProfileId(999), cx));
        cx.run_until_parked();
        let renamed = model.update(cx, |model, cx| model.rename_profile(jp_id, "EN", cx));
        cx.run_until_parked();
        let back = model.update(cx, |model, cx| model.select_profile(original_id, cx));
        cx.run_until_parked();
        let removed = model.update(cx, |model, cx| model.remove_profile(jp_id, cx));
        cx.run_until_parked();
        let removed_again = model.update(cx, |model, cx| model.remove_profile(jp_id, cx));
        cx.run_until_parked();

        assert!(selected && renamed && back && removed);
        assert!(!selected_unknown && !removed_again);
        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::ProfileCreated {
                    id: jp_id,
                    name: "JP".to_string(),
                },
                ModelEvent::ProfileSelected { id: jp_id },
                ModelEvent::ProfileRenamed {
                    id: jp_id,
                    name: "EN".to_string(),
                },
                ModelEvent::ProfileSelected { id: original_id },
                ModelEvent::ProfileRemoved { id: jp_id },
            ]
        );
        // One notification per successful operation, none for
        // the two no-ops.
        assert_eq!(observed(cx, &recorder), 5);
    }

    #[gpui_kit::test]
    fn store_translation_emits_coherent_sequence_with_one_notify(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        let profile_id = model.update(cx, |model, cx| {
            model.store_translation("english(auto)", entry_id, Some("Hello".to_string()), cx)
        });
        cx.run_until_parked();

        // Created, then selected, then the text lands - in
        // pure-layer order - but observers see one notification
        // for the whole coherent operation.
        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::ProfileCreated {
                    id: profile_id,
                    name: "english(auto)".to_string(),
                },
                ModelEvent::ProfileSelected { id: profile_id },
                ModelEvent::EntryTextUpdated {
                    id: entry_id,
                    profile: profile_id,
                },
            ]
        );
        assert_eq!(observed(cx, &recorder), 1);

        // Same profile again: already created and selected, so
        // only the text update remains.
        let again = model.update(cx, |model, cx| {
            model.store_translation("english(auto)", entry_id, Some("Hi".to_string()), cx)
        });
        cx.run_until_parked();
        assert_eq!(again, profile_id);
        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::ProfileCreated {
                    id: profile_id,
                    name: "english(auto)".to_string(),
                },
                ModelEvent::ProfileSelected { id: profile_id },
                ModelEvent::EntryTextUpdated {
                    id: entry_id,
                    profile: profile_id,
                },
                ModelEvent::EntryTextUpdated {
                    id: entry_id,
                    profile: profile_id,
                },
            ]
        );
        assert_eq!(observed(cx, &recorder), 2);
    }

    #[gpui_kit::test]
    fn fork_for_edit_emits_created_then_selected_once(cx: &mut TestAppContext) {
        let (model, recorder) = setup(cx);

        let forked = model.update(cx, |model, cx| model.fork_for_edit(cx));
        cx.run_until_parked();
        let name = forked.expect("fork from the original profile");
        let fork_id = model.update(cx, |model, _cx| model.project().profiles.selected_id());

        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::ProfileCreated {
                    id: fork_id,
                    name: name.clone(),
                },
                ModelEvent::ProfileSelected { id: fork_id },
            ]
        );
        assert_eq!(observed(cx, &recorder), 1);

        // The fork is selected now, so forking again is a no-op.
        let again = model.update(cx, |model, cx| model.fork_for_edit(cx));
        cx.run_until_parked();
        assert_eq!(again, None);
        assert_eq!(events(cx, &recorder).len(), 2);
        assert_eq!(observed(cx, &recorder), 1);
    }

    #[gpui_kit::test]
    fn inpaint_and_note_operations_emit_their_variants(cx: &mut TestAppContext) {
        let (model, recorder, image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        let bounds_only = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image_id, [1.0, 2.0, 3.0, 4.0], cx)
        });
        cx.run_until_parked();
        let with_quad = model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_quad(image_id, sample_quad(), cx)
        });
        cx.run_until_parked();
        let with_bounds = model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(image_id, [5.0, 5.0, 2.0, 2.0], None, cx)
        });
        cx.run_until_parked();
        let removed = model.update(cx, |model, cx| model.remove_inpaint_patch(bounds_only, cx));
        cx.run_until_parked();
        let removed_again =
            model.update(cx, |model, cx| model.remove_inpaint_patch(bounds_only, cx));
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.set_note(entry_id, "check".to_string(), cx)
        });
        cx.run_until_parked();

        assert!(removed && !removed_again);
        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::InpaintAdded {
                    id: bounds_only,
                    image_id,
                    bounds: [1.0, 2.0, 3.0, 4.0],
                    quad: None,
                },
                ModelEvent::InpaintAdded {
                    id: with_quad,
                    image_id,
                    bounds: [0.0, 0.0, 10.0, 10.0],
                    quad: Some(sample_quad()),
                },
                ModelEvent::InpaintAdded {
                    id: with_bounds,
                    image_id,
                    bounds: [5.0, 5.0, 2.0, 2.0],
                    quad: None,
                },
                ModelEvent::InpaintRemoved { id: bounds_only },
                ModelEvent::NoteUpdated { entry: entry_id },
            ]
        );
        assert_eq!(observed(cx, &recorder), 5);
    }

    #[gpui_kit::test]
    fn save_state_changes_notify_observers_without_a_model_event(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);
        assert!(is_dirty(cx, &model));

        model.update(cx, |model, cx| {
            model.mark_saved(PathBuf::from("chapter.mmtl"), cx)
        });
        cx.run_until_parked();
        assert!(!is_dirty(cx, &model));
        assert_eq!(
            model.update(cx, |model, _cx| model.mmtl_path().map(Path::to_path_buf)),
            Some(PathBuf::from("chapter.mmtl"))
        );
        assert_eq!(observed(cx, &recorder), 1);
        assert_eq!(dirty_when_observed(cx, &recorder), vec![false]);
        assert!(events(cx, &recorder).is_empty());

        model.update(cx, |model, cx| model.set_status("Saved", cx));
        cx.run_until_parked();
        assert_eq!(
            model.update(cx, |model, _cx| model.status().as_str().to_owned()),
            "Saved"
        );
        assert_eq!(observed(cx, &recorder), 2);
        assert!(events(cx, &recorder).is_empty());

        // Re-setting the same status is not a change.
        model.update(cx, |model, cx| model.set_status("Saved", cx));
        cx.run_until_parked();
        assert_eq!(observed(cx, &recorder), 2);

        // The next domain mutation dirties again and emits.
        model.update(cx, |model, cx| {
            model.set_note(entry_id, "after save".to_string(), cx)
        });
        cx.run_until_parked();
        assert!(is_dirty(cx, &model));
        assert_eq!(
            events(cx, &recorder),
            vec![ModelEvent::NoteUpdated { entry: entry_id }]
        );
        assert_eq!(observed(cx, &recorder), 3);
    }

    #[gpui_kit::test]
    fn batched_mutations_keep_event_order_and_payload_snapshots(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        clear_recorder(cx, &recorder);

        let first = shifted_quad(20.0);
        let second = shifted_quad(60.0);
        // Both mutations commit inside one update cycle, before
        // any effect is delivered: delivery must still arrive
        // in emission order, and the first payload must keep
        // describing the first operation - not the model's now
        // current quad. (Observer count is deliberately not
        // asserted here: GPUI may coalesce the two
        // notifications of one cycle.)
        cx.update(|cx| {
            model.update(cx, |model, cx| model.set_view_quad(entry_id, first, cx));
            model.update(cx, |model, cx| model.set_view_quad(entry_id, second, cx));
        });
        cx.run_until_parked();

        assert_eq!(
            events(cx, &recorder),
            vec![
                ModelEvent::EntryMoved {
                    id: entry_id,
                    quad: first,
                },
                ModelEvent::EntryMoved {
                    id: entry_id,
                    quad: second,
                },
            ]
        );
        let current = model.update(cx, |model, _cx| {
            let entry = model
                .project()
                .entry(entry_id)
                .expect("entry exists")
                .clone();
            model.project().view_quad(&entry)
        });
        assert_eq!(current, second);
    }

    #[gpui_kit::test]
    fn dropping_the_recorder_unsubscribes_it(cx: &mut TestAppContext) {
        let (model, recorder, _image_id, entry_id) = setup_with_entry(cx);
        let weak = recorder.downgrade();
        // Setup appended one image and one entry after the
        // recorder subscribed.
        assert_eq!(events(cx, &recorder).len(), 2);

        drop(recorder);
        assert!(weak.upgrade().is_none());

        // The subscription lived inside the recorder; with it
        // gone, further mutations neither panic nor deliver.
        model.update(cx, |model, cx| {
            model.set_translation(entry_id, Some("after drop".to_string()), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            model.update(cx, |model, _cx| model
                .project()
                .display_text_for(entry_id)
                .map(str::to_owned)),
            Some("after drop".to_string())
        );
    }
}
