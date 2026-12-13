//! ProjectEditor commands: the GPUI Actions owned by the project
//! feature (issue #124, plan section 5.2; guide: action.md,
//! keybinding.md).
//!
//! One logical command is modelled once as a typed Action. The
//! same value is dispatched by a key binding (registered in
//! bind_keys under the ProjectEditor key context, before any
//! menu is built), by a menu item (shell/menus.rs), and by
//! toolbar/panel buttons (P4-11); the button/menu callbacks
//! dispatch through the editor retained focus handle so they
//! reach exactly this handler. Legacy parity: only the chords
//! the Iced subscription actually had (Ctrl+S save, Ctrl+O open)
//! are bound here; the remaining commands had toolbar/menu entry
//! points only and stay unbound rather than inventing
//! accelerators (keybinding.md: an unbound Action shows no
//! shortcut hint).
//!
//! Handlers live close to the command owner: on ProjectEditor
//! itself, in this module's inherent impl. Editor-local commands
//! (view toggles/modes, manual-mode entry/exit, entry
//! delete/revert/reorder against the model) mutate editor or
//! model state here. Save binds directly to the P4-02 io seam
//! on the editor (save_project, which P4-02 left for this
//! issue's action), behind the same policy gate; Open picks a
//! path and emits OpenProjectRequested so the shell opens it as
//! a document tab (#253). The remaining commands, whose consumers are
//! later siblings (engine/translation runs, export), emit a
//! ProjectCommandEvent instead of growing a parallel design in
//! this module; the shell subscribes and routes each request to
//! its owning consumer (an Open request enters the pending-open
//! funnel). No panel bodies and no run engines land here.
//!
//! Enabled state is derived once, in ProjectCommandPolicy: the
//! same snapshot drives shortcut handling (a declined command
//! propagates instead of acting), the native menus, and the
//! future toolbar rail, so the entry points cannot disagree.
//! The run-state fields of the snapshot are false today because
//! no run entity exists yet; when runs land they gain exactly
//! one new input here, not a second policy. The snapshot also
//! carries the build's FeatureSet (#267): a build without a run
//! command's subsystem disables that command and reports the
//! legacy "not available in this build" sentence instead of
//! silently declining.

use std::path::PathBuf;

use easyscanlate_model::{EntryId, ImageId};
use gpui_kit::*;

use super::editor_view::ProjectEditor;
use super::runs::availability::{FeatureSet, Subsystem, availability};
use super::toolbar::ManualToolMode;
use super::viewer::focus::{
    CancelDrag, NUDGE_LARGE_STEP, NUDGE_STEP, NudgeSelection, VIEWER_DRAG_ACTIVE_PREDICATE,
    VIEWER_KEY_CONTEXT, nudged_quad,
};
use crate::features::settings_ui::navigation::SettingsTab;

/// Key context carried by the focused editor region. Bindings
/// registered for this context are eligible only while focus is
/// inside the editor element tree; handlers are attached to the
/// same region (editor_view.rs render), per action.md.
pub(crate) const PROJECT_EDITOR_KEY_CONTEXT: &str = "ProjectEditor";

/// Ctrl+S (legacy SaveProject subscription parity).
pub(crate) const KEY_SAVE_PROJECT: &str = "ctrl-s";
/// Ctrl+O (legacy open-project subscription parity).
pub(crate) const KEY_OPEN_PROJECT: &str = "ctrl-o";

actions!(
    project_editor,
    [
        SaveProject,
        OpenProject,
        StartOcr,
        StopOcr,
        Translate,
        RetranslateEntry,
        ToggleOverlayText,
        ToggleInpaintLayer,
        EnterManualInpaint,
        EnterManualOcr,
        ManualStart,
        ManualCancel,
        ReorderEntries,
        DeleteEntry,
        RevertTransform,
        ExportProject
    ]
);

/// Main-area presentation mode (legacy MainAreaMode): single
/// column with overlays, or original-vs-current compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorViewMode {
    #[default]
    View,
    Compare,
}

/// Set the main-area presentation mode. Data-carrying Action:
/// the caller supplies the target mode, the editor owns the
/// current one. Not JSON-constructible: no user keymap payload
/// names a mode, and the mode is typed UI state, not input.
#[derive(Action, Clone, PartialEq, Debug)]
#[action(namespace = project_editor, no_json)]
pub(crate) struct SetViewMode {
    pub(crate) mode: EditorViewMode,
}

/// A project command whose handling this editor cannot finish
/// itself, reported to subscribers (the shell) as an event.
/// Editor-local commands do not appear here: their handlers
/// already changed the state their consumers read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectCommandEvent {
    /// Translate visible entries (translation run consumes).
    TranslateRequested,
    /// Retranslate the selected entry (translation run
    /// consumes; carries the resolved selection).
    RetranslateEntryRequested { entry: (ImageId, EntryId) },
    /// Open the shell-owned Settings dialog. The editor cannot reach
    /// the Root dialog layer itself, so the rail and actions-bar
    /// Settings buttons emit this and the shell opens the dialog at
    /// its next render-top pass (#264). A named tab opens the dialog
    /// there instead of leaving the retained selection (RES-03: the
    /// not-connected translate bar jumps to Translation).
    OpenSettingsRequested { tab: Option<SettingsTab> },
    /// Open the shell-owned Manage Models dialog above Settings
    /// (RES-04, #449): the translate bar's model-dropdown
    /// footer reports the legacy `ManageModelsOpen` intent here
    /// because the editor cannot reach the Root dialog layer.
    ManageModelsRequested,
    /// Open the picked `.mmtl` path as its own document tab. The
    /// editor only picks the file; the shell owns tab placement
    /// (dedup plus the P4-02 loader), so OpenProject never replaces
    /// the requesting tab or its unsaved work (#253).
    OpenProjectRequested { path: PathBuf },
}

impl EventEmitter<ProjectCommandEvent> for ProjectEditor {}

/// Every editor command, as a policy key. The Action list above
/// is the dispatch surface; this enum is the single vocabulary
/// the enabled-state derivation and the menus share, so a
/// command cannot be dispatchable but have no policy entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProjectCommand {
    SaveProject,
    OpenProject,
    StartOcr,
    StopOcr,
    Translate,
    RetranslateEntry,
    ToggleOverlayText,
    ToggleInpaintLayer,
    SetViewMode,
    EnterManualInpaint,
    EnterManualOcr,
    ManualStart,
    ManualCancel,
    ReorderEntries,
    DeleteEntry,
    RevertTransform,
    /// Arrow nudge of the selected entry (#146): the
    /// viewer-local command whose Action lives in
    /// viewer/focus.rs; the policy vocabulary gains
    /// the matching entry so enabled state derives
    /// from the same snapshot as every other command.
    NudgeSelection,
    ExportProject,
}

/// Plain-data snapshot of everything the command policy reads.
/// Built from the editor (and its model) in
/// ProjectEditor::command_policy; supplied directly in tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectCommandSnapshot {
    pub has_images: bool,
    pub has_visible_entries: bool,
    pub has_selection: bool,
    pub selection_has_transform: bool,
    pub manual_mode: ManualToolMode,
    /// Run-state inputs, derived from the editor-owned run
    /// entities (translation #133, OCR/export via the
    /// pipeline entities #149/#153/#154).
    pub ocr_running: bool,
    pub translate_running: bool,
    pub export_running: bool,
    /// The build switches run commands are gated on (#267):
    /// FeatureSet::current() in production, an explicit matrix
    /// in tests.
    pub features: FeatureSet,
    pub show_overlay_text: bool,
    pub show_inpaint_layer: bool,
    pub view_mode: EditorViewMode,
}

impl Default for ProjectCommandSnapshot {
    fn default() -> Self {
        Self {
            has_images: false,
            has_visible_entries: false,
            has_selection: false,
            selection_has_transform: false,
            manual_mode: ManualToolMode::None,
            ocr_running: false,
            translate_running: false,
            export_running: false,
            features: FeatureSet::current(),
            show_overlay_text: true,
            show_inpaint_layer: true,
            view_mode: EditorViewMode::View,
        }
    }
}

/// The one enabled-state derivation for every project command,
/// used identically by shortcut handling, native menus, and
/// (from P4-11) the toolbar rail. Rules mirror the legacy
/// guards: manual mode blocks view-mode switches and new runs,
/// entry commands need a live selection, revert needs a
/// transform override to revert, and run commands need their
/// subsystem in this build (#267).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectCommandPolicy {
    snapshot: ProjectCommandSnapshot,
}

impl ProjectCommandPolicy {
    pub(crate) fn from_snapshot(snapshot: ProjectCommandSnapshot) -> Self {
        Self { snapshot }
    }

    pub(crate) fn show_overlay_text(&self) -> bool {
        self.snapshot.show_overlay_text
    }

    pub(crate) fn show_inpaint_layer(&self) -> bool {
        self.snapshot.show_inpaint_layer
    }

    pub(crate) fn view_mode(&self) -> EditorViewMode {
        self.snapshot.view_mode
    }

    pub(crate) fn manual_mode(&self) -> ManualToolMode {
        self.snapshot.manual_mode
    }

    /// Whether command may run in the snapshotted state.
    pub(crate) fn is_enabled(&self, command: ProjectCommand) -> bool {
        if !self.command_is_available(command) {
            return false;
        }
        let s = &self.snapshot;
        match command {
            ProjectCommand::SaveProject => s.has_images,
            ProjectCommand::OpenProject => true,
            ProjectCommand::StartOcr => {
                s.has_images && !s.ocr_running && s.manual_mode == ManualToolMode::None
            }
            ProjectCommand::StopOcr => s.ocr_running,
            ProjectCommand::Translate => {
                s.has_visible_entries
                    && !s.translate_running
                    && s.manual_mode == ManualToolMode::None
            }
            ProjectCommand::RetranslateEntry => s.has_selection && !s.translate_running,
            ProjectCommand::ToggleOverlayText => s.has_images,
            ProjectCommand::ToggleInpaintLayer => s.has_images,
            ProjectCommand::SetViewMode => s.has_images && s.manual_mode == ManualToolMode::None,
            ProjectCommand::EnterManualInpaint => {
                s.has_images
                    && s.manual_mode != ManualToolMode::Inpaint
                    && !s.ocr_running
                    && !s.translate_running
            }
            ProjectCommand::EnterManualOcr => {
                s.has_images
                    && s.manual_mode != ManualToolMode::Ocr
                    && !s.ocr_running
                    && !s.translate_running
            }
            ProjectCommand::ManualStart => s.manual_mode != ManualToolMode::None,
            ProjectCommand::ManualCancel => s.manual_mode != ManualToolMode::None,
            ProjectCommand::ReorderEntries => s.has_visible_entries,
            ProjectCommand::DeleteEntry => s.has_selection,
            ProjectCommand::RevertTransform => s.has_selection && s.selection_has_transform,
            ProjectCommand::NudgeSelection => s.has_selection,
            ProjectCommand::ExportProject => s.has_images && !s.export_running,
        }
    }

    /// Whether this build includes the subsystem `command`
    /// starts. Only commands whose own stage is required are
    /// gated: the pipeline skips optional stages (segment,
    /// style, auto-inpaint) this build leaves out, and export
    /// has no engine switch.
    fn command_is_available(&self, command: ProjectCommand) -> bool {
        match subsystem_for_command(command, self.snapshot.manual_mode) {
            Some(subsystem) => availability(self.snapshot.features, subsystem).is_available(),
            None => true,
        }
    }

    /// The legacy "not available in this build" sentence when
    /// `command` is refused solely because this build disabled
    /// its subsystem, None otherwise. Handlers write it to the
    /// status line so a key or menu dispatch explains the build
    /// limitation instead of declining silently (#267).
    pub(crate) fn unavailable_message(&self, command: ProjectCommand) -> Option<&'static str> {
        let subsystem = subsystem_for_command(command, self.snapshot.manual_mode)?;
        let message = availability(self.snapshot.features, subsystem).message()?;
        debug_assert!(
            message.contains(subsystem.name()),
            "the unavailable sentence names its subsystem: {message}"
        );
        Some(message)
    }
}

/// The build subsystem a project command starts, if any.
/// ManualStart follows the active manual mode; the run/entry
/// commands name their one required stage. Translation has no
/// cargo switch in the GPUI binary but the matrix still answers
/// deliberately if one ever lands.
fn subsystem_for_command(
    command: ProjectCommand,
    manual_mode: ManualToolMode,
) -> Option<Subsystem> {
    match command {
        ProjectCommand::StartOcr => Some(Subsystem::Ocr),
        ProjectCommand::Translate | ProjectCommand::RetranslateEntry => {
            Some(Subsystem::Translation)
        }
        ProjectCommand::ManualStart => match manual_mode {
            ManualToolMode::Ocr => Some(Subsystem::Ocr),
            ManualToolMode::Inpaint => Some(Subsystem::Inpaint),
            ManualToolMode::None => None,
        },
        _ => None,
    }
}

impl Default for ProjectCommandPolicy {
    /// Baseline before any editor exists (bootstrap-time menu
    /// install): an empty project - only OpenProject enabled.
    fn default() -> Self {
        Self::from_snapshot(ProjectCommandSnapshot::default())
    }
}

/// Register the editor key bindings. Call during application
/// setup, before any set_menus (menus bake the keymap
/// shortcuts into their items at build time; keybinding.md).
/// Production calls this once from AppShell::new, next to the
/// pre-existing tab-bar bindings.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            KEY_SAVE_PROJECT,
            SaveProject,
            Some(PROJECT_EDITOR_KEY_CONTEXT),
        ),
        KeyBinding::new(
            KEY_OPEN_PROJECT,
            OpenProject,
            Some(PROJECT_EDITOR_KEY_CONTEXT),
        ),
        // Viewer keyboard (#146): bound under the
        // Viewer context the tracked panel root
        // carries, so they fire only while the
        // viewer holds focus (the editor-root
        // ProjectEditor context stays on the path
        // above it for chords like Ctrl+S). Arrows
        // nudge in image px (Shift = large step);
        // Delete deletes the selection. Revert and
        // the mode switches stay unbound (no legacy
        // chord) and remain reachable from the
        // focused viewer through its context menu.
        KeyBinding::new(
            "up",
            NudgeSelection {
                dx: 0.0,
                dy: -NUDGE_STEP,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "down",
            NudgeSelection {
                dx: 0.0,
                dy: NUDGE_STEP,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "left",
            NudgeSelection {
                dx: -NUDGE_STEP,
                dy: 0.0,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "right",
            NudgeSelection {
                dx: NUDGE_STEP,
                dy: 0.0,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "shift-up",
            NudgeSelection {
                dx: 0.0,
                dy: -NUDGE_LARGE_STEP,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "shift-down",
            NudgeSelection {
                dx: 0.0,
                dy: NUDGE_LARGE_STEP,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "shift-left",
            NudgeSelection {
                dx: -NUDGE_LARGE_STEP,
                dy: 0.0,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "shift-right",
            NudgeSelection {
                dx: NUDGE_LARGE_STEP,
                dy: 0.0,
            },
            Some(VIEWER_KEY_CONTEXT),
        ),
        KeyBinding::new("delete", DeleteEntry, Some(VIEWER_KEY_CONTEXT)),
        // Escape cancels an in-flight viewer drag (#307). The
        // predicate needs the panel root's drag=active fact,
        // which it declares only while a drag machine owns the
        // gesture, so Escape keeps its menu/overlay/ancestor
        // meaning when the viewer is idle.
        KeyBinding::new("escape", CancelDrag, Some(VIEWER_DRAG_ACTIVE_PREDICATE)),
    ]);
}

impl ProjectEditor {
    /// The current command policy, derived once from this
    /// editor and its model. Every entry point (shortcut
    /// handler below, menus, future toolbar) reads enabled
    /// state through this snapshot.
    pub(crate) fn command_policy(&self, cx: &App) -> ProjectCommandPolicy {
        let snapshot = {
            let model = self.model().read(cx);
            let project = model.project();
            let selected = self.selected_entry();
            ProjectCommandSnapshot {
                has_images: project.image_count() > 0,
                has_visible_entries: project.visible_entries().next().is_some(),
                has_selection: selected
                    .is_some_and(|(_, entry_id)| project.entry(entry_id).is_some()),
                selection_has_transform: selected
                    .is_some_and(|(_, entry_id)| project.has_view_quad(entry_id)),
                manual_mode: self.manual_mode(),
                // Run states from the editor-owned run
                // entities (translation #133; OCR/export
                // #149/#153/#154 - the Stop/export rules
                // read live run state now).
                ocr_running: self.ocr_running(cx),
                translate_running: self.translate_running(cx),
                export_running: self.export_running(cx),
                features: FeatureSet::current(),
                show_overlay_text: self.show_overlay_text(),
                show_inpaint_layer: self.show_inpaint_layer(),
                view_mode: self.view_mode(),
            }
        };
        ProjectCommandPolicy::from_snapshot(snapshot)
    }

    /// Policy gate shared by the handlers below: a disabled
    /// command declines the Action (propagates, per action.md)
    /// so an ancestor/global handler may still claim it, and
    /// nothing in this editor acts.
    fn is_enabled(&self, command: ProjectCommand, cx: &App) -> bool {
        self.command_policy(cx).is_enabled(command)
    }

    /// Report a build limitation on the status line (#267):
    /// when the command is refused solely because this build
    /// disabled its subsystem, write the legacy "not available
    /// in this build" sentence and return true. Returns false
    /// when the command is not gated by a build switch, so the
    /// caller keeps its normal policy path.
    fn report_unavailable(&mut self, command: ProjectCommand, cx: &mut Context<Self>) -> bool {
        let Some(message) = self.command_policy(cx).unavailable_message(command) else {
            return false;
        };
        self.model()
            .update(cx, |model, cx| model.set_status(message, cx));
        true
    }

    pub(crate) fn on_action_save_project(
        &mut self,
        _: &SaveProject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::SaveProject, cx) {
            cx.propagate();
            return;
        }
        // P4-02 io seam: saves to the recorded path, falling
        // through to the save-as picker when never saved.
        self.save_project(cx);
    }

    pub(crate) fn on_action_open_project(
        &mut self,
        _: &OpenProject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::OpenProject, cx) {
            cx.propagate();
            return;
        }
        // P4-02 io seam: pick a .mmtl and load it off-thread.
        self.open_project(cx);
    }

    pub(crate) fn on_action_start_ocr(
        &mut self,
        _: &StartOcr,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Legacy parity (#267): a build without the OCR
        // subsystem explains itself on the status line
        // before declining the dispatch.
        if self.report_unavailable(ProjectCommand::StartOcr, cx) {
            cx.propagate();
            return;
        }
        // Delegates to start_ocr, the seam the actions bar
        // button also calls: one policy gate, one emit.
        self.start_ocr(cx);
    }

    pub(crate) fn on_action_stop_ocr(
        &mut self,
        _: &StopOcr,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Delegates to stop_ocr, the seam the actions bar also
        // calls: one policy gate, one emit.
        self.stop_ocr(cx);
    }

    pub(crate) fn on_action_translate(
        &mut self,
        _: &Translate,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.report_unavailable(ProjectCommand::Translate, cx) {
            cx.propagate();
            return;
        }
        if !self.is_enabled(ProjectCommand::Translate, cx) {
            cx.propagate();
            return;
        }
        cx.emit(ProjectCommandEvent::TranslateRequested);
        // The translation run consumes the same dispatch
        // here (issue #133): the panel payload snapshot
        // starts the editor-owned TranslateRun.
        self.start_translation(cx);
    }

    pub(crate) fn on_action_retranslate_entry(
        &mut self,
        _: &RetranslateEntry,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.report_unavailable(ProjectCommand::RetranslateEntry, cx) {
            cx.propagate();
            return;
        }
        if !self.is_enabled(ProjectCommand::RetranslateEntry, cx) {
            cx.propagate();
            return;
        }
        // is_enabled implies a live selection (policy checks it
        // against the model); carry the resolved target so the
        // run consumer never re-derives it.
        if let Some(entry) = self.selected_entry() {
            cx.emit(ProjectCommandEvent::RetranslateEntryRequested { entry });
            // Start the single-entry run for the resolved
            // (ImageId, EntryId) pair (issue #133).
            self.start_retranslate(entry, cx);
        }
    }

    pub(crate) fn on_action_toggle_overlay_text(
        &mut self,
        _: &ToggleOverlayText,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::ToggleOverlayText, cx) {
            cx.propagate();
            return;
        }
        self.toggle_overlay_text();
        self.sync_viewer_compare(cx);
        cx.notify();
    }

    pub(crate) fn on_action_toggle_inpaint_layer(
        &mut self,
        _: &ToggleInpaintLayer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::ToggleInpaintLayer, cx) {
            cx.propagate();
            return;
        }
        let shown = !self.show_inpaint_layer();
        self.set_show_inpaint_layer(shown, cx);
    }

    pub(crate) fn on_action_set_view_mode(
        &mut self,
        action: &SetViewMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::SetViewMode, cx) {
            cx.propagate();
            return;
        }
        if self.set_view_mode(action.mode) {
            self.sync_viewer_compare(cx);
            cx.notify();
        }
    }

    pub(crate) fn on_action_enter_manual_inpaint(
        &mut self,
        _: &EnterManualInpaint,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::EnterManualInpaint, cx) {
            cx.propagate();
            return;
        }
        self.enter_manual_mode(ManualToolMode::Inpaint, cx);
    }

    pub(crate) fn on_action_enter_manual_ocr(
        &mut self,
        _: &EnterManualOcr,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::EnterManualOcr, cx) {
            cx.propagate();
            return;
        }
        self.enter_manual_mode(ManualToolMode::Ocr, cx);
    }

    pub(crate) fn on_action_manual_start(
        &mut self,
        _: &ManualStart,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.run_manual_start(cx) {
            cx.propagate();
        }
    }

    /// Run Manual Start after its command gates: the
    /// ManualStart Action and the manual banner's Start button
    /// (#407) share this path, so the menu and the banner
    /// cannot disagree about availability or the build switch.
    /// Returns whether the start ran (the Action declines when
    /// it did not).
    pub(crate) fn run_manual_start(&mut self, cx: &mut Context<Self>) -> bool {
        if self.report_unavailable(ProjectCommand::ManualStart, cx) {
            return false;
        }
        if !self.is_enabled(ProjectCommand::ManualStart, cx) {
            return false;
        }
        // Legacy parity: starting runs the pending selections
        // but the mode stays active (the editor-owned run takes
        // the spans; only ManualCancel exits the mode). Since
        // #250 this is real work, not a recorded request.
        let mode = self.manual_mode();
        self.start_manual(mode, cx);
        true
    }

    pub(crate) fn on_action_manual_cancel(
        &mut self,
        _: &ManualCancel,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::ManualCancel, cx) {
            cx.propagate();
            return;
        }
        self.exit_manual_mode(cx);
    }

    pub(crate) fn on_action_reorder_entries(
        &mut self,
        _: &ReorderEntries,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::ReorderEntries, cx) {
            cx.propagate();
            return;
        }
        // Legacy parity: reorder runs per image over the whole
        // project. Image ids are collected first so the model
        // read ends before the per-image updates borrow it.
        let image_ids: Vec<ImageId> = {
            let model = self.model().read(cx);
            model
                .project()
                .images()
                .iter()
                .map(|image| image.id)
                .collect()
        };
        for image_id in image_ids {
            self.model().update(cx, |model, cx| {
                model.reorder_entries_for_image(image_id, cx)
            });
        }
    }

    pub(crate) fn on_action_delete_entry(
        &mut self,
        _: &DeleteEntry,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // While the inline editor (#145) owns the
        // viewer, Delete belongs to the text being
        // edited, not to the entry: decline so the
        // textarea keeps the keystroke.
        if self.viewer_panel().read(cx).editing_entry().is_some() {
            cx.propagate();
            return;
        }
        if !self.is_enabled(ProjectCommand::DeleteEntry, cx) {
            cx.propagate();
            return;
        }
        let Some((_, entry_id)) = self.selected_entry() else {
            return;
        };
        let deleted = self
            .model()
            .update(cx, |model, cx| model.delete_entry(entry_id, cx));
        if deleted {
            // The selection pointed at a now-deleted entry;
            // clear it here instead of leaving panels to
            // re-derive a dangling selection.
            self.set_selected_entry(None, cx);
        }
    }

    pub(crate) fn on_action_revert_transform(
        &mut self,
        _: &RevertTransform,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::RevertTransform, cx) {
            cx.propagate();
            return;
        }
        let Some((_, entry_id)) = self.selected_entry() else {
            return;
        };
        // The model emits EntryMoved and notifies observers
        // when an override existed (the policy check above
        // already required one); no editor notify needed.
        self.model()
            .update(cx, |model, cx| model.revert_transform(entry_id, cx));
    }

    /// Arrow nudge (#146): shift the selected
    /// entry's committed view quad by the Action's
    /// image-px delta (focus.rs nudged_quad) through
    /// ProjectModel::set_view_quad - one model commit
    /// per keystroke, the keyboard analogue of the
    /// #141 drag-end commit. Declines (propagates)
    /// with no live selection, per the shared policy.
    pub(crate) fn on_action_nudge_selection(
        &mut self,
        action: &NudgeSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Same inline-editor guard as Delete: while
        // #145 owns the viewer, arrows move the caret.
        if self.viewer_panel().read(cx).editing_entry().is_some() {
            cx.propagate();
            return;
        }
        if !self.is_enabled(ProjectCommand::NudgeSelection, cx) {
            cx.propagate();
            return;
        }
        let Some((_, entry_id)) = self.selected_entry() else {
            return;
        };
        let quad = {
            let model = self.model().read(cx);
            let Some(entry) = model.project().entry(entry_id) else {
                return;
            };
            model.project().view_quad(entry)
        };
        let moved = nudged_quad(quad, action.dx, action.dy);
        if moved != quad {
            self.model()
                .update(cx, |model, cx| model.set_view_quad(entry_id, moved, cx));
        }
    }

    pub(crate) fn on_action_export_project(
        &mut self,
        _: &ExportProject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_enabled(ProjectCommand::ExportProject, cx) {
            cx.propagate();
            return;
        }
        // Real work since #250: pick a folder (foreground task)
        // and start the editor-owned export run.
        self.export_project(cx);
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::Project;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::{
        DeleteEntry, EditorViewMode, EnterManualInpaint, ManualCancel, ProjectCommand,
        ProjectCommandPolicy, ProjectCommandSnapshot, SetViewMode, ToggleOverlayText, bind_keys,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::editor_view::ProjectEditor;
    use crate::features::project::fake::{FakeProject, populate_fake_project};
    use crate::features::project::model::ProjectModel;
    use crate::features::project::runs::availability::{
        Availability, FeatureSet, Subsystem, availability,
    };
    use crate::features::project::toolbar::ManualToolMode;

    /// Switch one subsystem off in an explicit feature set.
    fn disable_feature(features: &mut FeatureSet, subsystem: Subsystem) {
        match subsystem {
            Subsystem::Ocr => features.ocr = false,
            Subsystem::Segment => features.segment = false,
            Subsystem::Styling => features.styling = false,
            Subsystem::Inpaint => features.inpaint = false,
            Subsystem::Translation => features.translation = false,
            Subsystem::Directml => features.directml = false,
            Subsystem::Updates => features.updates = false,
            Subsystem::Models => features.models = false,
            Subsystem::FileAssoc => features.file_assoc = false,
        }
    }

    fn all_on_snapshot() -> ProjectCommandSnapshot {
        ProjectCommandSnapshot {
            features: FeatureSet::ALL_ON,
            ..ProjectCommandSnapshot::default()
        }
    }

    fn fake_model(cx: &mut TestAppContext) -> (Entity<ProjectModel>, FakeProject) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        (model, fake)
    }

    fn open_editor<'a>(
        cx: &'a mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<ProjectEditor>, &'a mut VisualTestContext) {
        cx.add_window_view(|window, cx| ProjectEditor::new(window, model, cx))
    }

    fn focus_editor(cx: &mut VisualTestContext, editor: &Entity<ProjectEditor>) {
        let handle = editor.read_with(cx, |editor, _cx| editor.focus_handle().clone());
        cx.update(|window, cx| handle.focus(window, cx));
    }

    fn dispatch<A: gpui_kit::Action>(
        cx: &mut VisualTestContext,
        editor: &Entity<ProjectEditor>,
        action: &A,
    ) {
        let handle = editor.read_with(cx, |editor, _cx| editor.focus_handle().clone());
        cx.update(|window, cx| handle.dispatch_action(action, window, cx));
        cx.run_until_parked();
    }

    #[test]
    fn policy_derives_enabled_state_from_the_snapshot() {
        let empty = ProjectCommandPolicy::default();
        assert!(!empty.is_enabled(ProjectCommand::SaveProject));
        assert!(empty.is_enabled(ProjectCommand::OpenProject));
        assert!(!empty.is_enabled(ProjectCommand::StartOcr));
        assert!(!empty.is_enabled(ProjectCommand::StopOcr));
        assert!(!empty.is_enabled(ProjectCommand::Translate));
        assert!(!empty.is_enabled(ProjectCommand::DeleteEntry));
        assert!(!empty.is_enabled(ProjectCommand::RevertTransform));
        assert!(!empty.is_enabled(ProjectCommand::ManualStart));
        assert!(!empty.is_enabled(ProjectCommand::ExportProject));

        let loaded = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            has_images: true,
            has_visible_entries: true,
            ..all_on_snapshot()
        });
        assert!(loaded.is_enabled(ProjectCommand::SaveProject));
        assert!(loaded.is_enabled(ProjectCommand::StartOcr));
        assert!(loaded.is_enabled(ProjectCommand::Translate));
        assert!(loaded.is_enabled(ProjectCommand::ReorderEntries));
        assert!(loaded.is_enabled(ProjectCommand::ExportProject));
        assert!(loaded.is_enabled(ProjectCommand::ToggleOverlayText));
        assert!(!loaded.is_enabled(ProjectCommand::DeleteEntry));
        assert!(!loaded.is_enabled(ProjectCommand::RetranslateEntry));

        let selected_snapshot = ProjectCommandSnapshot {
            has_selection: true,
            ..ProjectCommandSnapshot {
                has_images: true,
                has_visible_entries: true,
                ..all_on_snapshot()
            }
        };
        let selected = ProjectCommandPolicy::from_snapshot(selected_snapshot);
        assert!(selected.is_enabled(ProjectCommand::DeleteEntry));
        assert!(selected.is_enabled(ProjectCommand::RetranslateEntry));
        assert!(!selected.is_enabled(ProjectCommand::RevertTransform));

        let transformed = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            selection_has_transform: true,
            ..selected_snapshot
        });
        assert!(transformed.is_enabled(ProjectCommand::RevertTransform));

        let manual = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            manual_mode: ManualToolMode::Inpaint,
            ..ProjectCommandSnapshot {
                has_images: true,
                has_visible_entries: true,
                ..all_on_snapshot()
            }
        });
        assert!(!manual.is_enabled(ProjectCommand::StartOcr));
        assert!(!manual.is_enabled(ProjectCommand::Translate));
        assert!(!manual.is_enabled(ProjectCommand::SetViewMode));
        assert!(!manual.is_enabled(ProjectCommand::EnterManualInpaint));
        assert!(manual.is_enabled(ProjectCommand::EnterManualOcr));
        assert!(manual.is_enabled(ProjectCommand::ManualStart));
        assert!(manual.is_enabled(ProjectCommand::ManualCancel));

        let running = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            ocr_running: true,
            translate_running: true,
            export_running: true,
            has_selection: true,
            ..ProjectCommandSnapshot {
                has_images: true,
                has_visible_entries: true,
                ..all_on_snapshot()
            }
        });
        assert!(!running.is_enabled(ProjectCommand::StartOcr));
        assert!(running.is_enabled(ProjectCommand::StopOcr));
        assert!(!running.is_enabled(ProjectCommand::Translate));
        assert!(!running.is_enabled(ProjectCommand::RetranslateEntry));
        assert!(!running.is_enabled(ProjectCommand::ExportProject));
    }

    /// #267 acceptance: every run-command gate follows an
    /// explicit feature set. With every switch on the command
    /// runs and reports no build limitation; flipping exactly
    /// its subsystem off disables it and yields the pinned
    /// "not available in this build" sentence for the status
    /// line and the disabled button tooltip.
    #[test]
    fn run_commands_follow_explicit_feature_sets() {
        let base = ProjectCommandSnapshot {
            has_images: true,
            has_visible_entries: true,
            has_selection: true,
            ..all_on_snapshot()
        };
        let gates: [(ProjectCommand, Subsystem, ManualToolMode); 5] = [
            (
                ProjectCommand::StartOcr,
                Subsystem::Ocr,
                ManualToolMode::None,
            ),
            (
                ProjectCommand::Translate,
                Subsystem::Translation,
                ManualToolMode::None,
            ),
            (
                ProjectCommand::RetranslateEntry,
                Subsystem::Translation,
                ManualToolMode::None,
            ),
            (
                ProjectCommand::ManualStart,
                Subsystem::Ocr,
                ManualToolMode::Ocr,
            ),
            (
                ProjectCommand::ManualStart,
                Subsystem::Inpaint,
                ManualToolMode::Inpaint,
            ),
        ];
        for (command, subsystem, manual_mode) in gates {
            let snapshot = ProjectCommandSnapshot {
                manual_mode,
                ..base
            };
            let policy = ProjectCommandPolicy::from_snapshot(snapshot);
            assert!(
                policy.is_enabled(command),
                "{command:?} must run with every switch on"
            );
            assert_eq!(policy.unavailable_message(command), None);

            let mut lean = snapshot;
            disable_feature(&mut lean.features, subsystem);
            let policy = ProjectCommandPolicy::from_snapshot(lean);
            assert!(
                !policy.is_enabled(command),
                "{command:?} must be disabled when {} is off",
                subsystem.name()
            );
            assert_eq!(
                policy.unavailable_message(command),
                Some(subsystem.unavailable_message()),
                "{command:?} reports the pinned sentence for {}",
                subsystem.name()
            );
        }
    }

    /// #267 acceptance: each subsystem gets an explicit feature
    /// set in CI, and only commands whose own stage is required
    /// are gated - optional pipeline stages and editor/export
    /// commands stay available in a lean build.
    #[test]
    fn every_subsystem_has_an_explicit_feature_set_and_only_required_stages_gate() {
        let base = ProjectCommandSnapshot {
            has_images: true,
            has_visible_entries: true,
            has_selection: true,
            ..all_on_snapshot()
        };
        for subsystem in Subsystem::ALL {
            let mut features = base.features;
            disable_feature(&mut features, subsystem);
            assert_eq!(
                availability(features, subsystem),
                Availability::Unavailable(subsystem.unavailable_message()),
                "explicit set without {} reports its sentence",
                subsystem.name()
            );
        }

        let lean = ProjectCommandSnapshot {
            features: FeatureSet::default(),
            ..base
        };
        let policy = ProjectCommandPolicy::from_snapshot(lean);
        for command in [
            ProjectCommand::StartOcr,
            ProjectCommand::Translate,
            ProjectCommand::RetranslateEntry,
        ] {
            assert!(
                !policy.is_enabled(command),
                "{command:?} needs a subsystem a lean build lacks"
            );
            assert!(policy.unavailable_message(command).is_some());
        }
        for command in [
            ProjectCommand::SaveProject,
            ProjectCommand::OpenProject,
            ProjectCommand::SetViewMode,
            ProjectCommand::ToggleOverlayText,
            ProjectCommand::ToggleInpaintLayer,
            ProjectCommand::ReorderEntries,
            ProjectCommand::DeleteEntry,
            ProjectCommand::ExportProject,
        ] {
            assert!(
                policy.is_enabled(command),
                "{command:?} must stay available in a lean build"
            );
            assert_eq!(policy.unavailable_message(command), None);
        }

        let manual = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            manual_mode: ManualToolMode::Ocr,
            ..lean
        });
        assert!(!manual.is_enabled(ProjectCommand::ManualStart));
        assert_eq!(
            manual.unavailable_message(ProjectCommand::ManualStart),
            Some(Subsystem::Ocr.unavailable_message())
        );
    }

    /// Acceptance: shortcuts work from the focused editor, through
    /// the real focus path - Ctrl+S simulated as a keystroke with
    /// the editor region focused reaches the SaveProject handler,
    /// which binds to the P4-02 io seam and saves to the recorded
    /// path (file written, dirty cleared by the save completion).
    #[gpui_kit::test]
    fn ctrl_s_from_focused_editor_saves_to_the_recorded_path(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(bind_keys);
        let dir =
            std::env::temp_dir().join(format!("easyscanlate-p405-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // The .mmtl writer embeds page bytes, so the image must
        // be a real file (io tests precedent).
        let png = dir.join("page.png");
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .save(&png)
            .expect("write tiny png");
        let dest = dir.join("chapter.mmtl");
        let model = cx.new(|_| ProjectModel::with_mmtl_path(Project::new(), dest.clone()));
        model.update(cx, |model, cx| {
            model.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0, cx);
        });
        let (editor, cx) = open_editor(cx, model.clone());
        cx.update(|window, cx| window.render_frame(cx));

        focus_editor(cx, &editor);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();

        assert!(
            dest.exists()
                && std::fs::metadata(&dest)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false),
            "Ctrl+S wrote the project to its recorded path"
        );
        assert_eq!(
            model.read_with(cx, |model, _cx| model.is_dirty()),
            false,
            "the completed save cleared the dirty flag"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same shortcut on an empty project is declined by the
    /// shared policy: the handler propagates and no save runs
    /// (menus show Save disabled for the same snapshot).
    #[gpui_kit::test]
    fn ctrl_s_on_empty_project_is_declined(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(bind_keys);
        let dest = std::env::temp_dir().join(format!(
            "easyscanlate-p405-declined-{}.mmtl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&dest);
        let model = cx.new(|_| ProjectModel::with_mmtl_path(Project::new(), dest.clone()));
        let (editor, cx) = open_editor(cx, model);
        cx.update(|window, cx| window.render_frame(cx));

        focus_editor(cx, &editor);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();

        assert!(!dest.exists(), "disabled Save must not write a file");
    }
    /// Unbound commands dispatch identically through the editor
    /// focus handle (the toolbar/menu route): overlay toggle
    /// flips editor state, manual entry stashes and forces the
    /// View mode, and cancel restores it - the legacy
    /// enter/cancel semantics, editor state only.
    #[gpui_kit::test]
    fn toggles_and_manual_modes_dispatch_through_the_editor_focus(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(bind_keys);
        let (model, _fake) = fake_model(cx);
        let (editor, cx) = open_editor(cx, model);
        cx.update(|window, cx| window.render_frame(cx));

        assert!(editor.read_with(cx, |e, _cx| e.show_overlay_text()));
        dispatch(cx, &editor, &ToggleOverlayText);
        assert!(!editor.read_with(cx, |e, _cx| e.show_overlay_text()));

        dispatch(
            cx,
            &editor,
            &SetViewMode {
                mode: EditorViewMode::Compare,
            },
        );
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.view_mode()),
            EditorViewMode::Compare
        );

        dispatch(cx, &editor, &EnterManualInpaint);
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.manual_mode()),
            ManualToolMode::Inpaint
        );
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.view_mode()),
            EditorViewMode::View,
            "entering manual mode forces single-column view"
        );

        dispatch(
            cx,
            &editor,
            &SetViewMode {
                mode: EditorViewMode::Compare,
            },
        );
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.view_mode()),
            EditorViewMode::View
        );

        dispatch(cx, &editor, &ManualCancel);
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.manual_mode()),
            ManualToolMode::None
        );
        assert_eq!(
            editor.read_with(cx, |e, _cx| e.view_mode()),
            EditorViewMode::Compare,
            "cancelling manual mode restores the stashed view mode"
        );
    }

    /// DeleteEntry is a real editor-local handler: dispatched
    /// against the selected entry it soft-deletes through the
    /// model and clears the editor selection.
    #[gpui_kit::test]
    fn delete_entry_dispatch_deletes_the_selected_entry(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(bind_keys);
        let (model, fake) = fake_model(cx);
        let (editor, cx) = open_editor(cx, model.clone());
        cx.update(|window, cx| window.render_frame(cx));

        let entry_id = fake.entry_ids[0];
        let image_id = fake.image_id;
        editor.update(cx, |editor, cx| {
            editor.set_selected_entry(Some((image_id, entry_id)), cx);
        });
        cx.run_until_parked();

        dispatch(cx, &editor, &DeleteEntry);
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            model.read_with(cx, |model, _cx| model.project().entry(entry_id).is_none()),
            true,
            "the selected entry is deleted through the model"
        );
        assert_eq!(editor.read_with(cx, |e, _cx| e.selected_entry()), None);
    }
}
