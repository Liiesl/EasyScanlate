//! ProjectEditor: the three-pane Dock editor skeleton
//! (issue #120, plan sections 3.1, 4.2 and 8.1; ADR-0001 D4).
//!
//! ProjectEditor is the retained Render entity that owns one
//! Entity<ProjectModel> handle and the editor's whole
//! gpui-component Dock (ADR-0001: Dock now, not Resizable
//! splits and no pane_grid). The Dock is itself an entity
//! (DockArea wearing DockSkin); the editor composes it, cites
//! the default three-pane arrangement from layout.rs, and
//! keeps the last serialized DockAreaState snapshot so the
//! layout can be persisted and restored.
//!
//! Panels: all four are real retained entities - Results
//! (P4-06), Styling (P4-08), Layers (P4-10) and Viewer
//! (Phase 5, #136). Every panel implements BasePanel
//! (stable persisted panel_name) plus the component Panel
//! (tab title), so a layout saved by any build restores
//! into the same entity types and names. Panel-local state stays on the
//! panels (plan section 4.2 anti-god-entity guardrail); the
//! editor keeps only cross-cutting handles: the model, the
//! dock area, the four panel entities and the serialized
//! state cache. Panels observe the shared ProjectModel
//! themselves and redraw from it.
//!
//! Persistence seam: every panel name is registered with
//! register_panel before any load, through factories that
//! rebuild the panel bound to this editor's model handle
//! (the global registry is overwritten per editor
//! construction; loading happens synchronously inside that
//! construction or inside restore_dock_state, which
//! re-registers first, so a restored panel can never bind to
//! another editor's model). Factories also record the
//! entities they build, so the editor's retained panel
//! handles are refreshed to the restored panels after a
//! load. dump_dock_state / restore_dock_state are the
//! serialize seam; dock_layout.rs writes the snapshot per
//! project (debounced after DockEvent::LayoutChanged, per the
//! Dock guide) under the settings config dir and restores it
//! when the model records an existing .mmtl path. The state's
//! schema version is checked on restore; a mismatch or an
//! unreadable file leaves the default arrangement.
//!
//! The Viewer panel body replaced in place by issue
//! #132 (static PageList over the basic PageCache) is
//! superseded by the Phase 5 viewer skeleton (#136):
//! ViewerPanel now hosts the custom ViewerElement over
//! the same cache, with PageList retained as the
//! model/cache sync seam behind it.
//!
//! Commands (P4-05, #124): commands.rs owns the editor Actions,
//! key bindings and the enabled-state policy; this entity owns
//! the cross-cutting coordination state they mutate (focus
//! handle, selection, view toggles/modes, manual mode) and
//! wires the handlers onto its key_context region in render.
//!
//! Integration landed after the skeleton: real panel content,
//! viewer scroll/hitboxes/overlays, engine runs (#250) and the
//! rail Settings-button shell wiring (#264). Nothing in this
//! module touches the legacy Iced tree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};
use gpui_kit::component::dock::{
    BasePanel, DockArea, DockAreaState, DockEvent, Panel, PanelEvent, panel_handle, register_panel,
};
use gpui_kit::component::input::InputEvent;
#[cfg(test)]
use gpui_kit::component::input::TextareaState;
use gpui_kit::*;

use easyscanlate_model::{EntryId, ImageId, InpaintId};
use easyscanlate_translation_session::{TranslationSession, TranslationSessionEvent};

use super::commands::{EditorViewMode, PROJECT_EDITOR_KEY_CONTEXT, ProjectCommandEvent};
use super::dock_layout::DockLayoutStore;
use super::dock_skin::AuroraDockSkin;
use super::edit_session::PanelEditSession;
use super::engine_wiring::EngineWiring;
use super::layout::{self, DefaultLayoutSizes};
use super::model::ProjectModel;
use super::page_cache::{InpaintLayerPixels, PageCache};
use super::page_list::PageList;
use super::panels::layers::{LayersPanel, LayersPanelEvent};
use super::panels::results::{ResultsPanel, ResultsPanelEvent};
// The Results, Layers and Styling panels own their
// stable persisted names and selectors (P4-06/P4-10/
// P4-08); re-exported here so the factory seam and
// this module's tests keep citing them unchanged.
pub(crate) use super::panels::layers::{LAYERS_PANEL_NAME, LAYERS_PANEL_SELECTOR};
pub(crate) use super::panels::results::{
    RESULTS_CARD_SELECTOR, RESULTS_PANEL_NAME, RESULTS_PANEL_SELECTOR,
};
use super::panels::styling::{
    ColorKind, GradientPickerField, GradientPickerSnapshot, StylingPanel, StylingPanelEvent,
};
use super::pipeline::{PipelineProducers, PipelineRun};
use super::runs::availability::{
    FeatureSet, Subsystem, availability, first_unavailable,
};
use super::runs::export::{ExportOverlayState, ExportRun, ExportRunEvent, build_export_plan};
use super::runs::inpaint::InpaintRun;
use super::runs::ocr::OcrRun;
use super::runs::segment::SegmentRun;
use super::runs::style::{StyleRun, StyleRunEvent};
use super::runs::translate::{EntryFailure, TranslateRun};
use crate::features::settings_ui::navigation::SettingsTab;
use crate::platform::errors::{ErrorDialogSpec, show_error_dialog_on_active_window};
use crate::services::engine_dispatch::EngineDispatch;
use crate::settings_state::SettingsSnapshot;
// The Styling panel owns its stable persisted name and
// selector (P4-08); re-exported here so the factory seam
// and this module's tests keep citing them unchanged.
pub(crate) use super::panels::styling::{STYLING_PANEL_NAME, STYLING_PANEL_SELECTOR};
use super::panels::actions::{ActionsBar, ActionsBarSnapshot};
use super::toolbar::{ManualToolMode, ToolRail, ToolRailSnapshot};
use super::viewer::compare::PaneKind;
use super::viewer::inline_editor;
use super::viewer::input::ViewerEvent;
use super::viewer::context_menu::{EntryMenuSnapshot, entry_menu, save_menu};
use super::viewer::handles::{GradientField, GradientHandleSource};
use super::viewer::focus::{
    CancelDrag, VIEWER_DRAG_KEY_CONTEXT, VIEWER_KEY_CONTEXT, context_target, is_focus_visible,
    restore_focus,
};
use super::viewer::patch::{
    PATCH_HIGHLIGHT_SELECTOR, SelectedPatch, clip_to_viewport, display_rect as patch_display_rect,
};
use super::viewer::quick_actions::{self, QuickActions};
use super::viewer::text::EntryTextData;
use super::viewer::toolbar::{
    ENTRY_TOOLBAR_HEIGHT_REM, ENTRY_TOOLBAR_WIDTH_REM, EntryToolbar, EntryToolbarButton,
    PATCH_TOOLBAR_HEIGHT_REM, PATCH_TOOLBAR_WIDTH_REM, PatchToolbar, PatchToolbarButton,
    placement as toolbar_placement,
};
use super::viewer::{
    CompareConfig, ManualBanner, ModePill, PageView, ViewerElement, ViewerState,
    manual_banner::MANUAL_BANNER_INSET,
};
use super::viewer::interaction::manual::ManualEvent;
use super::viewer::interaction::move_resize::MoveResizeEvent;
use super::viewer::interaction::transform::TransformEvent;
use super::viewer::marquee::{ManualSpan, normalize_spans};

/// DockArea id recorded in serialized layouts (the host's own
/// persistence key; never rename without a schema bump).
pub(crate) const DOCK_AREA_ID: &str = "project-editor-dock";

/// Serialized DockAreaState schema version written by this
/// editor. Bump when the panel set or the arrangement shape
/// changes incompatibly; restore refuses other versions and
/// installs the default arrangement instead.
pub(crate) const DOCK_SCHEMA_VERSION: usize = 1;

/// Quiet period between the last Dock layout change and the
/// per-project snapshot write. A drag or resize emits a burst
/// of LayoutChanged events; only the settled layout reaches
/// disk.
const DOCK_LAYOUT_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);

/// Horizontal chrome the editor lays out left of the Dock (ED-01): the
/// rail's 6px outer inset, its fixed 36px width and the 12px gutter
/// before the right column (Iced `GAP`). The default layout resolves its
/// ratios against the Dock space that remains.
const DOCK_LEFT_CHROME: f32 = super::panels::EDITOR_CARD_MARGIN
    + super::toolbar::TOOL_RAIL_WIDTH
    + super::panels::EDITOR_GAP;

/// Vertical chrome above the Dock (ED-01): the actions row's 6px top
/// inset, its 30px height and the 6px gap to the first card row.
const DOCK_TOP_CHROME: f32 = super::panels::EDITOR_CARD_MARGIN
    + super::panels::ACTIONS_ROW_HEIGHT
    + super::panels::EDITOR_CARD_MARGIN;

/// Stable persisted name of the Viewer panel.
pub(crate) const VIEWER_PANEL_NAME: &str = "ViewerPanel";

/// Debug selector for the whole editor surface.
pub(crate) const EDITOR_SELECTOR: &str = "project-editor";

/// Debug selector for the Viewer panel body.
pub(crate) const VIEWER_PANEL_SELECTOR: &str = "project-editor-viewer-panel";

/// Debug selector for the Viewer's no-images copy (ED-06).
pub(crate) const VIEWER_EMPTY_SELECTOR: &str = "project-editor-viewer-empty";

/// Subsystems the project editor's own run commands start, in
/// Subsystem::ALL order (#267). Export has no build switch and
/// DirectML is never forwarded by the GPUI binary, so neither
/// is listed; first_unavailable names the first missing one in
/// an otherwise empty status line.
const EDITOR_RUN_SUBSYSTEMS: [Subsystem; 5] = [
    Subsystem::Ocr,
    Subsystem::Inpaint,
    Subsystem::Styling,
    Subsystem::Translation,
    Subsystem::Segment,
];

// ResultsPanel is the real panel entity
// (super::panels::results, P4-06).
// LayersPanel is the real panel entity
// (super::panels::layers, P4-10); its body owns retained
// list/selection state and mirrors the editor-owned inpaint
// visibility.
/// Viewer panel entity (issue #132; Phase 5 skeleton
/// #136): hosts the custom ViewerElement over the same
/// PageCache the static PageList syncs, keeping the
/// entity type and panel_name. PageList stays as the
/// model/cache sync seam (its standalone render is its
/// tests' surface); this panel instead snapshots cache
/// entries into the element each frame, observes the
/// page list for decode progress, and forwards the
/// viewer's published visible range back through
/// PageList::report_visible_range from that observer
/// path (prepaint itself stays measurement-only). The
/// shared model handle its tests and factories bind
/// through is unchanged.
pub(crate) struct ViewerPanel {
    model: Entity<ProjectModel>,
    page_list: Entity<PageList>,
    viewer_state: Entity<ViewerState>,
    /// Compare presentation forwarded from the editor
    /// (#144): stored mode, layer toggles, manual flag.
    /// The panel only renders it (element config + mode
    /// pill); the editor owns the values.
    compare_config: CompareConfig,
    /// Bulk-run gate pushed down by the editor render
    /// (#407): the manual banner disables Start while a
    /// pipeline/OCR/translation run is busy, exactly like
    /// the actions bar. A render snapshot, never a second
    /// source.
    bulk_busy: bool,
    /// Picker-gated gradient handle source for the element
    /// (VW-12): the Styling panel's open picker field with
    /// its working angle and stops. Pushed by the editor on
    /// every picker/working change and each render; the
    /// panel only renders it, never owns it.
    gradient_source: Option<GradientHandleSource>,
    focus_handle: FocusHandle,
    _page_list_observation: Subscription,
    _viewer_state_observation: Subscription,
    /// Manual snapshot for the viewer element (#143):
    /// the editor-owned exclusive mode and completed
    /// selections, replaced only through
    /// set_manual_snapshot (one-way push from
    /// ProjectEditor, which stays the single owner of
    /// both - the panel field is a render snapshot like
    /// the PageView list, never a second source).
    manual_mode: ManualToolMode,
    manual_selections: Rc<Vec<ManualSpan>>,
    /// Selected-entry snapshot for the viewer element
    /// (#141): the editor-owned selection forwarded
    /// one-way (the manual snapshot pattern above);
    /// the panel only renders it, never owns it.
    selected_snapshot: Option<EntryId>,
    /// Selected-patch snapshot (LY-02): the editor resolves
    /// the Layers selection's stable InpaintId and forwards
    /// it one-way, like the entry snapshot above. The panel
    /// paints the bbox highlight and floating Delete/Repaint
    /// toolbar from it and hides the OCR overlay text.
    selected_patch: Option<SelectedPatch>,
    /// Open inline overlay edit session (#145): the
    /// shared PanelEditSession for this surface, created
    /// by start_inline_edit (never in render) and taken
    /// out on every close path, exactly like the Results
    /// panel session. The editor is the only draft
    /// buffer for the overlay; no second buffer exists.
    edit_session: Option<PanelEditSession>,
    /// Context/save menu dismiss tracking (#146,
    /// guide menu.md): replaced on every menu open,
    /// sets restore_focus_pending when the menu
    /// closes so the panel returns focus to the
    /// viewer handle on the next render.
    _menu_dismiss_subscription: Option<Subscription>,
    restore_focus_pending: bool,
}

impl ViewerPanel {
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let page_list = cx.new(|cx| PageList::new(model.clone(), cx));
        let viewer_state = cx.new(|_| ViewerState::new());
        let page_list_observation = cx.observe(&page_list, |this, _list, cx| {
            this.forward_visible_range(cx);
            cx.notify();
        });
        // Range forwarding (#258): the element publishes
        // its visible range during prepaint and schedules
        // one deferred notify when it changes (prepaint
        // itself never notifies), so this observer also
        // forwards the new range to the PageCache. Scroll
        // changes now re-plan the full-tier window instead
        // of waiting for an unrelated page-list event.
        let viewer_state_observation = cx.observe(&viewer_state, |this, _state, cx| {
            this.forward_visible_range(cx);
            cx.notify();
        });
        Self {
            model,
            page_list,
            viewer_state,
            compare_config: CompareConfig::default(),
            bulk_busy: false,
            gradient_source: None,
            // Tab stop (#146): the viewer panel is a
            // keyboard region of its own; its tracked
            // root carries the Viewer key context.
            focus_handle: cx.focus_handle().tab_stop(true),
            _menu_dismiss_subscription: None,
            restore_focus_pending: false,
            _page_list_observation: page_list_observation,
            _viewer_state_observation: viewer_state_observation,
            manual_mode: ManualToolMode::None,
            manual_selections: Rc::new(Vec::new()),
            selected_snapshot: None,
            selected_patch: None,
            edit_session: None,
        }
    }

    /// Forward the viewer element's last published
    /// visible range to the cache through the page
    /// list's seam. Runs on page-list changes (decode
    /// landings, model syncs) and on viewer-state changes
    /// (the changed-range deferred notify #258 schedules
    /// after the prepaint that published it), never from
    /// the element's prepaint itself; unchanged ranges
    /// are a no-op in PageList. The scroll frame publishes
    /// the new range, the effect flush delivers the notify,
    /// and the cache sees it on the following frame - the
    /// one-frame measurement lag plan 7.4 accepts.
    fn forward_visible_range(&mut self, cx: &mut Context<Self>) {
        let range = self.viewer_state.read(cx).visible_range();
        if let Some(range) = range {
            let page_list = self.page_list.clone();
            page_list.update(cx, |list, cx| list.report_visible_range(range, cx));
        }
    }

    /// Replace the manual snapshot the viewer element
    /// paints and routes by (mode + completed
    /// selections, both editor-owned). Called only from
    /// ProjectEditor::sync_manual_to_viewer, so the
    /// snapshot can never drift from the editor's lists.
    pub(crate) fn set_manual_snapshot(
        &mut self,
        mode: ManualToolMode,
        selections: Rc<Vec<ManualSpan>>,
        cx: &mut Context<Self>,
    ) {
        if self.manual_mode != mode || self.manual_selections != selections {
            self.manual_mode = mode;
            self.manual_selections = selections;
            cx.notify();
        }
    }

    /// Replace the selected-entry snapshot the viewer
    /// element paints handles from (#141). Called only
    /// through ProjectEditor::sync_selected_to_viewer, so
    /// the snapshot can never drift from the editor's
    /// selection (the set_manual_snapshot pattern).
    pub(crate) fn set_selected_snapshot(
        &mut self,
        selected: Option<EntryId>,
        cx: &mut Context<Self>,
    ) {
        if self.selected_snapshot != selected {
            self.selected_snapshot = selected;
            cx.notify();
        }
    }

    /// Replace the selected-patch snapshot (LY-02). Called only
    /// through ProjectEditor::sync_inpaint_selection, so the
    /// canvas feedback can never drift from the Layers
    /// selection; the panel paints the bbox highlight and the
    /// floating toolbar and hides the OCR overlay text while
    /// the snapshot is Some.
    pub(crate) fn set_selected_patch(
        &mut self,
        selected: Option<SelectedPatch>,
        cx: &mut Context<Self>,
    ) {
        if self.selected_patch != selected {
            self.selected_patch = selected;
            cx.notify();
        }
    }

    /// Escape while a viewer drag is in flight (#307): cancel the
    /// machine that owns the gesture (move/resize, transform, or manual
    /// marquee) through the one ViewerState funnel, so its release can
    /// no longer commit and the live preview clears. The binding is
    /// eligible only while the root declares the drag=active fact; the
    /// handler still declines (propagates) when nothing is in flight, and
    /// returns focus to the viewer handle after a real cancel.
    pub(crate) fn on_action_cancel_drag(
        &mut self,
        _: &CancelDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancelled = self.viewer_state.update(cx, |state, cx| {
            let cancelled = state.cancel_drags();
            if cancelled {
                cx.notify();
            }
            cancelled
        });
        if !cancelled {
            cx.propagate();
            return;
        }
        restore_focus(&self.focus_handle, window, cx);
    }

    /// The shared project model this panel renders from.
    #[cfg(test)]
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The static page list syncing the cache behind
    /// this viewer (Phase 5 paints pages from the same
    /// cache through the element).
    pub(crate) fn page_list(&self) -> &Entity<PageList> {
        &self.page_list
    }

    /// Retained viewer state: scroll offset and the last
    /// prepaint measurement (scroll input arrives with
    /// #137).
    pub(crate) fn viewer_state(&self) -> &Entity<ViewerState> {
        &self.viewer_state
    }

    /// Current compare presentation (#144), as last
    /// forwarded from the editor.
    #[cfg(test)]
    pub(crate) fn compare_config(&self) -> CompareConfig {
        self.compare_config
    }

    /// Accept the editor's compare presentation (#144):
    /// mode, layer toggles, manual flag. Notifies only
    /// on an actual change, so an unchanged sync (the
    /// pill round-trip after the editor applies the
    /// request) does not schedule a redundant frame.
    pub(crate) fn set_compare_config(
        &mut self,
        config: CompareConfig,
        cx: &mut Context<Self>,
    ) {
        if self.compare_config != config {
            self.compare_config = config;
            cx.notify();
        }
    }

    /// Replace the bulk-run gate the manual banner renders
    /// (#407). Called at the top of the editor render, before
    /// the dock paints this panel (the set_manual_snapshot
    /// snapshot pattern); notifies only on a change.
    pub(crate) fn set_bulk_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.bulk_busy != busy {
            self.bulk_busy = busy;
            cx.notify();
        }
    }

    /// Replace the picker-gated gradient handle source
    /// (VW-12, legacy `gradient_handle_spec`): the Styling
    /// panel's open picker field and working angle/stops.
    /// Called by the editor on picker/working changes and at
    /// the top of its render; notifies only on a change.
    pub(crate) fn set_gradient_handle_source(
        &mut self,
        source: Option<GradientHandleSource>,
        cx: &mut Context<Self>,
    ) {
        if self.gradient_source != source {
            self.gradient_source = source;
            cx.notify();
        }
    }

    /// A mode-pill click (#144): report the intent to
    /// the editor, which owns the mode. The panel never
    /// applies it locally, so menu, command, and pill
    /// switches all land in the one editor field.
    fn request_view_mode(&mut self, mode: EditorViewMode, cx: &mut Context<Self>) {
        cx.emit(ViewerPanelEvent::ViewModeRequested(mode));
    }

    /// A selected-patch toolbar click (LY-02): report the
    /// intent to the editor, which owns the model effect and
    /// the run wiring. The panel never applies it locally, the
    /// same contract as the mode pill and entry toolbar.
    fn request_patch_action(
        &mut self,
        button: PatchToolbarButton,
        id: InpaintId,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ViewerPanelEvent::PatchActionRequested { button, id });
    }

    /// A manual-banner Start click (#407): report the intent;
    /// the editor runs the pending spans through the same
    /// command path the Manual Start action uses.
    fn request_manual_start(&mut self, cx: &mut Context<Self>) {
        cx.emit(ViewerPanelEvent::ManualStartRequested);
    }

    /// A manual-banner Reset click (#407): report the intent;
    /// the editor clears its selections but stays in the mode
    /// (legacy ManualModeReset).
    fn request_manual_reset(&mut self, cx: &mut Context<Self>) {
        cx.emit(ViewerPanelEvent::ManualResetRequested);
    }

    /// A manual-banner Cancel click (#407): report the intent;
    /// the editor exits the manual mode (legacy ManualModeCancel).
    fn request_manual_cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(ViewerPanelEvent::ManualCancelRequested);
    }

    /// The entry currently being edited inline, if an
    /// overlay session is open.
    pub(crate) fn editing_entry(&self) -> Option<EntryId> {
        self.edit_session.as_ref().map(|session| session.entry())
    }

    /// The retained editor state of the open overlay
    /// session (render and tests read it; production
    /// callers drive it only through the session).
    #[cfg(test)]
    pub(crate) fn edit_state(&self) -> Option<Entity<TextareaState>> {
        self.edit_session
            .as_ref()
            .map(|session| session.state().clone())
    }

    /// Open the inline overlay edit session for an
    /// entry (#145): commit any session open for another
    /// entry, seed a fresh shared PanelEditSession from
    /// the model display text, subscribe its commit
    /// signals, and move focus into the overlay editor
    /// (the session contract in edit_session.rs). No-op
    /// in a manual mode (legacy exclusivity), for a
    /// missing entry, or when this entry is already
    /// being edited (the draft is preserved). Called
    /// from the ProjectEditor double-click subscription
    /// and the toolbar-rename seam, never from render.
    pub(crate) fn start_inline_edit(
        &mut self,
        entry: EntryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.manual_mode != ManualToolMode::None {
            return;
        }
        if self.editing_entry() == Some(entry) {
            return;
        }
        let seed = {
            let model = self.model.read(cx);
            let project = model.project();
            let Some(entry_data) = project.entry(entry) else {
                return;
            };
            project.display_text(entry_data).to_string()
        };
        if self.edit_session.is_some() {
            self.close_inline_edit_session(window, cx, true);
        }
        let mut session =
            PanelEditSession::open(entry, seed.as_str(), self.focus_handle.clone(), window, cx);
        let state = session.state().clone();
        let subscription = cx.subscribe_in(
            &state,
            window,
            |this, _state, event, window, cx| {
                // Enter inserts a newline (Iced edit.rs), so
                // only the secondary PressEnter (Ctrl+Enter)
                // commits; blur commits as before.
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    } | InputEvent::Blur
                ) {
                    this.commit_inline_edit(window, cx);
                }
            },
        );
        session.set_subscription(subscription);
        // Direct blur guard alongside InputEvent::Blur,
        // mirroring the Results panel session: both
        // deliver the same transition and the take() in
        // close dedupes the pair.
        let textarea_handle = state.read(cx).focus_handle(cx);
        let blur_subscription = cx.on_blur(&textarea_handle, window, |this, window, cx| {
            this.commit_inline_edit(window, cx);
        });
        session.set_subscription(blur_subscription);
        self.edit_session = Some(session);
        if let Some(session) = &self.edit_session {
            session.focus_editor(window, cx);
        }
        cx.notify();
    }

    /// Commit the open overlay session (Ctrl+Enter /
    /// secondary PressEnter / Escape / blur): restore
    /// focus to the viewer panel handle, write the draft
    /// through the ProjectModel once, close the session.
    /// No-op when no session is open (late signals after
    /// a close land here harmlessly).
    pub(crate) fn commit_inline_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_inline_edit_session(window, cx, true);
    }

    /// The one close path: take the session out first
    /// (so every later signal is a no-op), restore
    /// focus to the viewer panel, then commit or drop.
    fn close_inline_edit_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        commit: bool,
    ) {
        let Some(session) = self.edit_session.take() else {
            return;
        };
        session.restore_focus(window, cx);
        if commit {
            let model = self.model.clone();
            session.commit(&model, cx);
        }
        cx.notify();
    }

    /// Overlay wrapper keys: Escape commits, matching the
    /// Iced binding (ui/src/main_area/edit.rs:88-93).
    /// Enter belongs to the textarea and inserts a newline;
    /// Ctrl+Enter commits through the secondary
    /// InputEvent::PressEnter subscription. All other keys
    /// (caret movement, typing, IME composition handled by
    /// the kit TextareaState) belong to the textarea; the
    /// wrapper stops propagation for every key while
    /// editing (see render_overlay).
    pub(crate) fn on_inline_edit_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.commit_inline_edit(window, cx),
            _ => {}
        }
    }

    /// An entry-toolbar or context-menu intent
    /// (#146, VW-06 Revert): report it to the editor,
    /// which owns the model effect (the mode-pill
    /// pattern). The caller restores viewer focus
    /// after reporting.
    fn request_entry_action(
        &mut self,
        button: EntryToolbarButton,
        id: EntryId,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ViewerPanelEvent::EntryActionRequested { button, id });
    }
}

impl EventEmitter<PanelEvent> for ViewerPanel {}

/// Viewer panel intents for the editor (issue #144).
/// Separate from PanelEvent (dock chrome) like the
/// Results panel's own event type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewerPanelEvent {
    /// The mode pill requested a presentation mode.
    ViewModeRequested(EditorViewMode),
    /// The manual banner requested Start over the pending
    /// selections (#407).
    ManualStartRequested,
    /// The manual banner requested Reset (clear the selections,
    /// stay in the mode; #407).
    ManualResetRequested,
    /// The manual banner requested Cancel (exit the mode; #407).
    ManualCancelRequested,
    /// The floating entry toolbar requested an
    /// action on an entry (#146). The editor applies
    /// Delete and Revert here; Rename is handled
    /// panel-side (the #145 inline session), kept in
    /// the match so the intent vocabulary stays
    /// exhaustive.
    EntryActionRequested {
        button: EntryToolbarButton,
        id: EntryId,
    },
    /// The floating selected-patch toolbar requested an
    /// action on an inpaint patch (LY-02): Delete removes it
    /// through the Layers panel's stable-id path, Repaint
    /// reports the same intent as the row action.
    PatchActionRequested {
        button: PatchToolbarButton,
        id: InpaintId,
    },
}

impl EventEmitter<ViewerPanelEvent> for ViewerPanel {}

impl Focusable for ViewerPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ViewerPanel {
    fn panel_name(&self) -> &'static str {
        VIEWER_PANEL_NAME
    }
}

impl Panel for ViewerPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Viewer"))
    }

    fn title(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div().child("Viewer")
    }

    /// Iced has no Viewer title bar: the page card is the whole
    /// centre column body (the rail and actions row are dock
    /// siblings, not panel children).
    fn title_bar(&self, _cx: &App) -> bool {
        false
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for ViewerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // External invalidation (#145): if the edited
        // entry left the model (deleted, project
        // replaced), drop the session uncommitted. No
        // focus restore runs from render (focus moves
        // never run in render); GPUI clears the vanished
        // textarea focus to the nearest ancestor.
        let invalidated = self.edit_session.as_ref().is_some_and(|session| {
            self.model.read(cx).project().entry(session.entry()).is_none()
        });
        if invalidated {
            self.edit_session = None;
        }
        let editing_entry = self.editing_entry();
        // Menu-dismiss focus restore (#146): a menu
        // closed since the last frame (its DismissEvent
        // subscription set this flag) returns focus to
        // the viewer handle exactly once. Consumed
        // here, the first phase with a window after
        // the dismissal - never unconditional.
        if self.restore_focus_pending {
            self.restore_focus_pending = false;
            restore_focus(&self.focus_handle, window, cx);
        }
        // Fresh per-render snapshot (plan 7.2): metadata
        // plus cloned Arc handles read from the cache
        // entity; no decode or cache mutation here. The
        // element owns its viewport (no nested scroll);
        // an empty project keeps the page list's
        // placeholder text.
        let snapshot: Rc<Vec<PageView>> = {
            let cache = self.page_list.read(cx).cache().read(cx);
            let mut pages: Vec<PageView> =
                cache.entries().iter().map(PageView::from_entry).collect();
            // Overlay text entries (#140): resolve each
            // page's visible entries from the pure model
            // (selected-profile display text, view quad,
            // per-entry style — the legacy tiles.rs
            // resolution) into owned snapshot data. The entry
            // being edited inline hides its
            // canvas text under the floating editor
            // (#145 legacy parity).
            let project = self.model.read(cx).project();
            for page in &mut pages {
                page.entries = project
                    .visible_for(page.image_id)
                    .map(|entry| EntryTextData {
                        id: entry.id,
                        text: project.display_text(entry).to_string(),
                        quad: project.view_quad(entry),
                        style: project.entry_style(entry.id),
                        hide_text: editing_entry == Some(entry.id),
                    })
                    .collect();
            }
            Rc::new(pages)
        };
        // Inline overlay rect (#145, plan 7.4):
        // computed in this render from the retained
        // scroll offset and the last measured bounds
        // (never stored), then made panel-local by the
        // measured viewport origin (the element fills
        // the panel root). None before the first
        // measurement or when the entry left the
        // snapshot: the overlay waits a frame instead
        // of painting stale geometry.
        let overlay = match (editing_entry, self.edit_session.as_ref()) {
            (Some(entry), Some(session)) => {
                let viewer = self.viewer_state.read(cx);
                let measured = viewer.viewport_bounds();
                let frame = inline_editor::editing_frame(
                    &snapshot,
                    measured,
                    viewer.scroll_offset_y(),
                    self.compare_config,
                    entry,
                );
                // The fitted editor style needs the same
                // resolved snapshot row the canvas paints
                // (display text, resolved style, view quad).
                let data = snapshot
                    .iter()
                    .flat_map(|page| page.entries.iter())
                    .find(|data| data.id == entry)
                    .cloned();
                frame.zip(measured).zip(data).map(|((frame, origin), data)| {
                    (
                        entry,
                        session.state().clone(),
                        data,
                        frame.scale,
                        Bounds {
                            origin: point(
                                frame.rect.origin.x - origin.origin.x,
                                frame.rect.origin.y - origin.origin.y,
                            ),
                            size: frame.rect.size,
                        },
                    )
                })
            }
            _ => None,
        };
        // Selected-patch chrome (LY-02): the bbox rect is
        // render-current measurement, like the inline editor
        // above (patch::display_rect), then panel-local via the
        // measured viewport origin and clipped to the visible
        // column. The element hides the OCR overlay text for
        // the same frame; the highlight and floating
        // Delete/Repaint toolbar paint over it.
        let patch_overlay = if self.compare_config.show_inpaint_layer {
            self.selected_patch.and_then(|patch| {
                let viewer = self.viewer_state.read(cx);
                let measured = viewer.viewport_bounds()?;
                let rect = patch_display_rect(
                    &snapshot,
                    Some(measured),
                    viewer.scroll_offset_y(),
                    self.compare_config,
                    patch.image_id,
                    patch.bounds,
                )?;
                let local = Bounds {
                    origin: point(
                        rect.origin.x - measured.origin.x,
                        rect.origin.y - measured.origin.y,
                    ),
                    size: rect.size,
                };
                clip_to_viewport(local, measured.size).map(|rect| (patch, rect, measured.size))
            })
        } else {
            None
        };
        let is_empty = snapshot.is_empty();
        // Empty-state copy (ED-06): the legacy main area keeps the
        // call to action, not a bare status line
        // (ui/src/main_area/view.rs:12-18).
        let body = if is_empty {
            div()
                .debug_selector(|| VIEWER_EMPTY_SELECTOR.to_string())
                .text_color(cx.theme().muted_foreground)
                .child("No images loaded. Click \"Open Images\" to pick some.")
                .into_any_element()
        } else {
            ViewerElement::new(
                snapshot,
                self.viewer_state.clone(),
                self.manual_mode,
                self.manual_selections.clone(),
            )
            .with_compare_config(self.compare_config)
            .with_selected_entry(self.selected_snapshot)
            .with_gradient_handle_source(self.gradient_source)
            .with_overlay_text_hidden(self.selected_patch.is_some())
            .into_any_element()
        };
        // Accessible name (#146): the panel surface
        // names itself and, when an entry is
        // selected, the entry text it carries (the
        // eight handles belong to that selection).
        let viewer_aria: SharedString = {
            let mut label = SharedString::from("Page viewer");
            if let Some(id) = self.selected_snapshot {
                let model = self.model.read(cx);
                let project = model.project();
                if let Some(entry) = project.entry(id) {
                    let text: String = project.display_text(entry).chars().take(60).collect();
                    if !text.is_empty() {
                        label = SharedString::from(format!("Page viewer: selected entry, {text}"));
                    }
                }
            }
            label
        };
        // Entry-menu snapshot (#146): hover resolved
        // by the element listeners (right-press too),
        // selection fallback inside EntryMenuSnapshot.
        let hover_region = self.viewer_state.read(cx).pointer().hover();
        let menu_target = context_target(hover_region, self.selected_snapshot);
        let menu_has_transform = menu_target
            .is_some_and(|id| self.model.read(cx).project().has_view_quad(id));
        let menu_snapshot = EntryMenuSnapshot::new(
            hover_region,
            self.selected_snapshot,
            menu_has_transform,
            self.compare_config.effective_mode(),
            self.compare_config.show_overlay_text,
            self.compare_config.show_inpaint_layer,
        );
        // Tracked keyboard region (#146): the panel
        // handle (a Tab stop) on the root, with the
        // Viewer key context on the same node; the
        // ProjectEditor handlers sit on the ancestor
        // root the dispatch path reaches from here.
        // Page card: the Iced main area is one rounded PANEL_BG card.
        // The overlay controls (mode pill, entry toolbar, save menu and
        // inline editor) anchor to this card, not to the whole panel.
        let mut card = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .rounded(px(super::panels::EDITOR_CARD_RADIUS))
            .bg(crate::shell::theme::panel_bg())
            .child(body);
        // Patch bbox highlight (LY-02, legacy
        // draw_inpaint_decorations border): a 2px accent outline
        // over the selected patch's visible AABB.
        if let Some((_, rect, _)) = patch_overlay {
            card = card.child(
                div()
                    .absolute()
                    .left(rect.origin.x)
                    .top(rect.origin.y)
                    .w(rect.size.width)
                    .h(rect.size.height)
                    .border_2()
                    .border_color(cx.theme().primary)
                    .debug_selector(|| PATCH_HIGHLIGHT_SELECTOR.to_string()),
            );
        }
        // Drag key fact (#307): while any drag machine owns
        // the gesture the root declares drag=active alongside
        // Viewer, which is what makes the Escape CancelDrag
        // binding eligible. An idle viewer keeps plain Viewer,
        // so Escape still closes menus/overlays and bubbles to
        // ancestors.
        let drag_active = self.viewer_state.read(cx).drag_active();
        let mut root = div()
            .id("viewer-panel")
            .aria_label(viewer_aria)
            .debug_selector(|| VIEWER_PANEL_SELECTOR.to_string())
            .track_focus(&self.focus_handle)
            .key_context(if drag_active {
                VIEWER_DRAG_KEY_CONTEXT
            } else {
                VIEWER_KEY_CONTEXT
            })
            .on_action(cx.listener(Self::on_action_cancel_drag))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .size_full();
        // Visible keyboard focus (#146): the ring
        // draws only for keyboard-reached focus
        // (focus::is_focus_visible), in the
        // foreground token (the Home-row precedent).
        if is_focus_visible(&self.focus_handle, window) {
            root = root.border_1().border_color(cx.theme().foreground);
        }
        // Mode banner / pill (#144, #407): the legacy
        // View|Compare switcher is replaced by the manual-mode
        // banner while a manual inpaint/OCR mode is active
        // (ui/src/main_area/mode.rs mode_switcher). Both sit
        // centre-top over the viewer and are present only when
        // pages exist (the legacy empty state shows neither);
        // every intent reports through this panel's
        // ViewerPanelEvent. The editor owns the mode, the
        // selections and the run gates.
        if !is_empty {
            let manual_active = self.manual_mode != ManualToolMode::None;
            let panel = cx.entity();
            let mut overlay_host = div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .flex()
                .justify_center();
            let overlay = if manual_active {
                // The legacy banner sits in an 8px padded
                // container; the View|Compare pill stays flush.
                overlay_host = overlay_host.pt(px(MANUAL_BANNER_INSET));
                let busy = self.bulk_busy;
                let start_panel = panel.clone();
                let reset_panel = panel.clone();
                let cancel_panel = panel.clone();
                ManualBanner::new(
                    self.manual_mode,
                    self.manual_selections.len(),
                    busy,
                    Rc::new(move |_event, _window, cx| {
                        start_panel.update(cx, |this, cx| this.request_manual_start(cx));
                    }),
                    Rc::new(move |_event, _window, cx| {
                        reset_panel.update(cx, |this, cx| this.request_manual_reset(cx));
                    }),
                    Rc::new(move |_event, _window, cx| {
                        cancel_panel.update(cx, |this, cx| this.request_manual_cancel(cx));
                    }),
                )
                .into_any_element()
            } else {
                ModePill::new(
                    self.compare_config,
                    Rc::new(move |mode, _window, cx| {
                        panel.update(cx, |this, cx| this.request_view_mode(mode, cx));
                    }),
                )
                .into_any_element()
            };
            card = card.child(overlay_host.child(overlay));
        }
        // Inline overlay editor (#145): absolutely
        // placed over the viewer at the render-computed
        // rect; keys route to the panel session owner.
        if let Some((entry, state, data, scale, rect)) = overlay {
            let panel = cx.entity();
            card = card.child(inline_editor::render_overlay(
                state,
                entry,
                &data,
                rect,
                scale,
                window,
                Rc::new(move |event, window, cx| {
                    panel.update(cx, |this, cx| {
                        this.on_inline_edit_key_down(event, window, cx);
                    });
                }),
                cx,
            ));
        }
        // Entry toolbar (#146): real buttons over
        // the selected entry, positioned from the
        // last prepaint's published bounds (panel-
        // relative; one-frame lag per plan 7.4).
        // The handler reports the intent to the
        // editor and restores viewer focus, so the
        // buttons never keep focus permanently.
        // A manual mode owns the canvas (legacy handle_enter
        // clears the entry selection): no Rename/Delete
        // toolbar over the marquee (VW-09). The element also
        // stops publishing the bounds, so this gate only
        // closes the one-frame lag.
        if !is_empty
            && self.manual_mode == ManualToolMode::None
            && let Some(entry_id) = self.selected_snapshot
            && let Some(entry_bounds) = self.viewer_state.read(cx).selected_entry_bounds()
            && let Some(viewport) = self.viewer_state.read(cx).viewport_bounds()
        {
            let rem = f32::from(window.rem_size());
            let bar_size = size(
                px(ENTRY_TOOLBAR_WIDTH_REM * rem),
                px(ENTRY_TOOLBAR_HEIGHT_REM * rem),
            );
            let origin = toolbar_placement(entry_bounds, viewport.size, bar_size);
            // Revert (VW-06): the legacy canvas chip appeared only
            // while a transform override existed; the bar mirrors
            // that gate through the project's view-quad check.
            let show_revert = self.model.read(cx).project().has_view_quad(entry_id);
            let panel = cx.entity();
            let focus_handle = self.focus_handle.clone();
            card = card.child(
                div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .child(
                        EntryToolbar::new(entry_id)
                            .show_revert(show_revert)
                            .on_action(move |button, window, cx| {
                                match button {
                                    // Rename opens the inline editor
                                    // (#145): the session takes focus
                                    // and its close path restores the
                                    // viewer handle, so no restore here.
                                    EntryToolbarButton::Rename => {
                                        panel.update(cx, |this, cx| {
                                            this.start_inline_edit(entry_id, window, cx);
                                        });
                                    }
                                    EntryToolbarButton::Delete
                                    | EntryToolbarButton::Revert => {
                                        panel.update(cx, |this, cx| {
                                            this.request_entry_action(button, entry_id, cx);
                                        });
                                        restore_focus(&focus_handle, window, cx);
                                    }
                                }
                            }),
                    ),
            );
        }
        // Selected-patch toolbar (LY-02, legacy
        // draw_inpaint_decorations): real Delete/Repaint buttons
        // below the bbox highlight, positioned from the same
        // render-current rect. Delete removes the patch through
        // the Layers panel's stable-id path (cache cleanup and
        // status via the editor's PatchDeleted handler); Repaint
        // reports the same intent as the row action. The handler
        // restores viewer focus before returning.
        if !is_empty
            && let Some((patch, rect, viewport_size)) = patch_overlay
        {
            let rem = f32::from(window.rem_size());
            let bar_size = size(
                px(PATCH_TOOLBAR_WIDTH_REM * rem),
                px(PATCH_TOOLBAR_HEIGHT_REM * rem),
            );
            let origin = toolbar_placement(rect, viewport_size, bar_size);
            let panel = cx.entity();
            let focus_handle = self.focus_handle.clone();
            let toolbar = PatchToolbar::new(patch.id).on_action(move |button, window, cx| {
                panel.update(cx, |this, cx| {
                    this.request_patch_action(button, patch.id, cx);
                });
                restore_focus(&focus_handle, window, cx);
            });
            card = card.child(
                div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .child(toolbar),
            );
        }
        // Quick actions (P8 visual VW-05, legacy overlay column):
        // Up/Save/Down 12px from the current pane's bottom-left,
        // the legacy 36px circles and 84x32 dark Save chip. Up and
        // Down jump to the content ends (not by a viewport page);
        // Save opens the save/image split menu at the chip's right,
        // through the viewer focus, with dismiss restoring focus via
        // the subscription (guide pattern). A manual mode hides the
        // column and Compare's original pane never carries it: the
        // inset follows the current pane (quick_actions).
        if !is_empty && quick_actions::visible_for(self.compare_config, PaneKind::Current) {
            let panel = cx.entity().downgrade();
            let viewer_focus = self.focus_handle.clone();
            let rem = window.rem_size();
            let pane_left = self
                .viewer_state
                .read(cx)
                .viewport_bounds()
                .map(|viewport| {
                    quick_actions::current_pane_left(
                        viewport,
                        self.compare_config.effective_mode(),
                    )
                })
                .unwrap_or_else(|| px(0.0));
            let left = px(
                f32::from(pane_left)
                    + f32::from(quick_actions::QUICK_ACTIONS_INSET.to_pixels(rem)),
            );
            let bottom = quick_actions::QUICK_ACTIONS_INSET.to_pixels(rem);
            let up_state = self.viewer_state.clone();
            let down_state = self.viewer_state.clone();
            card = card.child(
                div()
                    .absolute()
                    .left(left)
                    .bottom(bottom)
                    .child(QuickActions::new(
                        Rc::new(move |_event, _window, cx| {
                            up_state.update(cx, |state, cx| {
                                state.scroll_to_top(cx);
                            });
                        }),
                        Rc::new(move |_event, _window, cx| {
                            down_state.update(cx, |state, cx| {
                                state.scroll_to_bottom(cx);
                            });
                        }),
                        Rc::new(move |menu, _window, cx| {
                            let popup = cx.entity();
                            let _ = panel.update(cx, |this, cx| {
                                this._menu_dismiss_subscription = Some(cx.subscribe(
                                    &popup,
                                    |this, _popup, _: &DismissEvent, cx| {
                                        this.restore_focus_pending = true;
                                        cx.notify();
                                    },
                                ));
                            });
                            save_menu(menu, true, viewer_focus.clone())
                        }),
                    )),
            );
        }
        // The page card fills the Viewer panel body; the rail and actions
        // row are dock siblings now (ProjectEditor::render), so the card
        // uses the whole 55% slot.
        root = root.child(card);
        // Entry context menu (#146): right-click at
        // the pointer and Shift+F10 on the focused
        // panel open the same menu; dismissal (Escape,
        // activation, outside click) restores viewer
        // focus through the DismissEvent subscription.
        let panel = cx.entity().downgrade();
        let viewer_focus = self.focus_handle.clone();
        let rename_target = menu_snapshot.target;
        root.context_menu(move |menu, _window, cx| {
            let popup = cx.entity();
            let _ = panel.update(cx, |this, cx| {
                this._menu_dismiss_subscription = Some(cx.subscribe(
                    &popup,
                    |this, _popup, _: &DismissEvent, cx| {
                        this.restore_focus_pending = true;
                        cx.notify();
                    },
                ));
            });
            let rename_panel = panel.clone();
            // Rename opens the inline editor (#145)
            // directly on the panel; the session owns
            // focus and restores the viewer handle on
            // commit/cancel (its close path).
            let on_rename = Rc::new(move |window: &mut Window, cx: &mut App| {
                if let Some(id) = rename_target {
                    let _ = rename_panel.update(cx, |this, cx| {
                        this.start_inline_edit(id, window, cx);
                    });
                }
            });
            entry_menu(menu, menu_snapshot, viewer_focus.clone(), on_rename)
        })
    }
}

// StylingPanel is the real panel entity
// (super::panels::styling, P4-08); its body owns retained
// working-copy/control state.

/// Panel entities built by the registered factories during a
/// load, recorded so the editor can refresh its retained
/// handles to the restored panels. Cleared before every load.
#[derive(Default)]
struct CreatedPanels {
    results: Option<Entity<ResultsPanel>>,
    layers: Option<Entity<LayersPanel>>,
    viewer: Option<Entity<ViewerPanel>>,
    styling: Option<Entity<StylingPanel>>,
}

type CreatedPanelsRef = Rc<RefCell<CreatedPanels>>;

fn take_created(sink: &CreatedPanelsRef) -> CreatedPanels {
    std::mem::take(&mut *sink.borrow_mut())
}

fn make_results_panel(
    window: &mut Window,
    model: &Entity<ProjectModel>,
    session: &Option<Entity<TranslationSession>>,
    cx: &mut App,
) -> Entity<ResultsPanel> {
    match session {
        Some(session) => cx.new(|cx| {
            ResultsPanel::with_session(window, model.clone(), session.clone(), cx)
        }),
        None => cx.new(|cx| ResultsPanel::new(window, model.clone(), cx)),
    }
}

fn make_layers_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<LayersPanel> {
    cx.new(|cx| LayersPanel::new(model.clone(), cx))
}

fn make_viewer_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<ViewerPanel> {
    cx.new(|cx| ViewerPanel::new(model.clone(), cx))
}

fn make_styling_panel(
    window: &mut Window,
    model: &Entity<ProjectModel>,
    cx: &mut App,
) -> Entity<StylingPanel> {
    cx.new(|cx| StylingPanel::new(window, model.clone(), cx))
}

/// Register the four panel factories, each rebuilding its
/// panel bound to `model` and recording the entity in `sink`.
fn register_panel_factories(
    model: &Entity<ProjectModel>,
    session: &Option<Entity<TranslationSession>>,
    sink: &CreatedPanelsRef,
    cx: &mut App,
) {
    let results_model = model.clone();
    let results_session = session.clone();
    let results_sink = sink.clone();
    register_panel(cx, RESULTS_PANEL_NAME, move |_ctx, window, cx| {
        let panel = match &results_session {
            Some(session) => cx.new(|cx| {
                ResultsPanel::with_session(window, results_model.clone(), session.clone(), cx)
            }),
            None => cx.new(|cx| ResultsPanel::new(window, results_model.clone(), cx)),
        };
        results_sink.borrow_mut().results = Some(panel.clone());
        panel_handle(panel)
    });

    let layers_model = model.clone();
    let layers_sink = sink.clone();
    register_panel(cx, LAYERS_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| LayersPanel::new(layers_model.clone(), cx));
        layers_sink.borrow_mut().layers = Some(panel.clone());
        panel_handle(panel)
    });

    let viewer_model = model.clone();
    let viewer_sink = sink.clone();
    register_panel(cx, VIEWER_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| ViewerPanel::new(viewer_model.clone(), cx));
        viewer_sink.borrow_mut().viewer = Some(panel.clone());
        panel_handle(panel)
    });

    let styling_model = model.clone();
    let styling_sink = sink.clone();
    register_panel(cx, STYLING_PANEL_NAME, move |_ctx, window, cx| {
        let panel = cx.new(|cx| StylingPanel::new(window, styling_model.clone(), cx));
        styling_sink.borrow_mut().styling = Some(panel.clone());
        panel_handle(panel)
    });
}

/// Forward viewer marquee completions (#143, plan 7.4:
/// ViewerState events subscribed by ProjectEditor) into
/// the editor-owned selection list. Re-created whenever
/// a dock load rebuilds the viewer panel (restore path),
/// mirroring subscribe_results_selection.
fn subscribe_viewer_manual(
    viewer_panel: &Entity<ViewerPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    let viewer_state = viewer_panel.read(cx).viewer_state().clone();
    cx.subscribe(&viewer_state, |this, _state, event: &ManualEvent, cx| {
        if let ManualEvent::SelectionCompleted { spans, .. } = event {
            let spans = spans.clone();
            this.append_manual_spans(spans, cx);
        }
    })
}

/// Forward viewer selection and move/resize commits
/// (#141, plan 7.4): EntryClicked sets the editor's
/// stable selection (EntryId is project-unique, so the
/// image resolves from the model); EntryMoved /
/// EntryResized commit exactly once per finished drag
/// through ProjectModel::set_view_quad, which emits
/// the domain EntryMoved. Re-created whenever a dock
/// load rebuilds the viewer panel (restore path),
/// mirroring subscribe_viewer_manual.
fn subscribe_viewer_move_resize(
    viewer_panel: &Entity<ViewerPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    let viewer_state = viewer_panel.read(cx).viewer_state().clone();
    cx.subscribe(&viewer_state, |this, _state, event: &MoveResizeEvent, cx| {
        match event {
            MoveResizeEvent::EntryClicked { id, .. } => {
                let resolved = this
                    .model
                    .read(cx)
                    .project()
                    .entry(*id)
                    .map(|entry| (entry.image_id, *id));
                this.set_selected_entry(resolved, cx);
            }
            MoveResizeEvent::EntryMoved { id, quad, .. }
            | MoveResizeEvent::EntryResized { id, quad, .. } => {
                let (id, quad) = (*id, *quad);
                this.model()
                    .update(cx, |model, cx| model.set_view_quad(id, quad, cx));
            }
        }
    })
}

/// Forward viewer double-clicks (#145, plan 7.4: the
/// editor subscribes ViewerState events, like the
/// marquee forwarding above) into the overlay edit
/// session on the Viewer panel. Entry presses go through
/// the move/resize machine (#141), whose click outcome
/// the element forwards here with the platform click
/// count (P8 VW-08); single clicks stay
/// selection/drag territory, and a manual mode
/// blocks the open (legacy exclusivity, mirrored by
/// the panel guard). Windowed because opening creates
/// the TextareaState. Re-created whenever a dock load
/// rebuilds the viewer panel (restore path), mirroring
/// subscribe_viewer_manual.
fn subscribe_viewer_inline_edit(
    viewer_panel: &Entity<ViewerPanel>,
    window: &mut Window,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    let viewer_state = viewer_panel.read(cx).viewer_state().clone();
    cx.subscribe_in(
        &viewer_state,
        window,
        |this, _state, event: &ViewerEvent, window, cx| {
            let ViewerEvent::EntryClicked {
                id, click_count, ..
            } = event
            else {
                return;
            };
            if *click_count < 2 || this.manual_mode != ManualToolMode::None {
                return;
            }
            let panel = this.viewer_panel.clone();
            let id = *id;
            panel.update(cx, |panel, cx| panel.start_inline_edit(id, window, cx));
        },
    )
}

/// Forward finished viewer transform drags (#142, plan
/// 7.4): EntryTransformed commits the quad once through
/// ProjectModel::set_view_quad (the domain EntryMoved,
/// as rotate, skew, and distort alike in legacy);
/// GradientAngleChanged commits the whole Styling working
/// copy through the panel (VW-12, legacy
/// handle_gradient_angle), so the picker's live edits and
/// the new angle land in one model event; without that
/// binding the drag is ignored. Re-created whenever a dock
/// load rebuilds the viewer panel (restore path), mirroring
/// subscribe_viewer_move_resize.
fn subscribe_viewer_transform(
    viewer_panel: &Entity<ViewerPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    let viewer_state = viewer_panel.read(cx).viewer_state().clone();
    cx.subscribe(&viewer_state, |this, _state, event: &TransformEvent, cx| {
        match event {
            TransformEvent::EntryTransformed { id, quad, .. } => {
                let (id, quad) = (*id, *quad);
                this.model()
                    .update(cx, |model, cx| model.set_view_quad(id, quad, cx));
            }
            TransformEvent::GradientAngleChanged {
                id, field, angle, ..
            } => {
                let (id, field, angle) = (*id, *field, *angle);
                let kind = match field {
                    GradientField::Fill => ColorKind::Fill,
                    GradientField::Stroke => ColorKind::Stroke,
                    GradientField::Background => ColorKind::Background,
                };
                this.styling_panel.update(cx, |panel, cx| {
                    panel.apply_gradient_angle(id, kind, angle, cx);
                });
            }
        }
    })
}

/// Forward the Results panel's events (plan section 4.2:
/// the editor is the cross-cutting coordinator):
/// selection onto the editor's own stable selection for the
/// commands, whose funnel mirrors it to the viewer and
/// Styling panels (issue #259), and Translate / Retranslate payloads
/// (issue #126) to the translation runs (issue #133).
/// Lives on the editor because both panel entities are
/// rebuilt by Dock loads; restore re-subscribes to the
/// rebuilt Results panel.
fn subscribe_results_selection(
    results: &Entity<ResultsPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    cx.subscribe(results, |this, _panel, event: &ResultsPanelEvent, cx| {
        match event {
            ResultsPanelEvent::SelectionChanged(entry) => {
                let resolved = entry.and_then(|id| {
                    let model = this.model.read(cx);
                    model.project().entry(id).map(|e| (e.image_id, id))
                });
                // One funnel: set_selected_entry fans this out to
                // the viewer snapshot and the Styling binding too.
                this.set_selected_entry(resolved, cx);
            }
            ResultsPanelEvent::TranslateRequested(payload) => {
                let payload = payload.clone();
                super::translation::start_batch_from_payload(
                    &this.model,
                    &this.translation_session,
                    &this.translate_run,
                    &payload,
                    cx,
                );
            }
            ResultsPanelEvent::RetranslateRequested { entry, payload } => {
                let resolved = {
                    let model = this.model.read(cx);
                    super::translation::resolve_entry_image(model.project(), *entry)
                };
                match resolved {
                    Some((image_id, entry_id)) => {
                        let payload = payload.clone();
                        super::translation::start_retranslate_from_payload(
                            &this.model,
                            &this.translation_session,
                            &this.translate_run,
                            image_id,
                            entry_id,
                            &payload,
                            cx,
                        );
                    }
                    None => super::translation::fail_dispatch(
                        &this.model,
                        &this.translate_run,
                        "That result no longer exists.".to_string(),
                        cx,
                    ),
                }
            }
            ResultsPanelEvent::RetryFailedRequested => {
                this.retry_translation_failures(cx);
            }
            ResultsPanelEvent::TranslationSettingsRequested => {
                this.open_settings_on(Some(SettingsTab::Translation), cx);
            }
            ResultsPanelEvent::ManageModelsRequested => {
                cx.emit(super::commands::ProjectCommandEvent::ManageModelsRequested);
            }
            ResultsPanelEvent::EntryActivated(_) => {}
        }
    })
}

/// Forward the Styling panel's run intents (issues #263 and
/// #292) and its picker/working changes (VW-12): the panel
/// owns only the controls, the editor owns the engine wiring
/// and the run entities, so the action halves report here
/// and each start runs through the same submit-time snapshot
/// path as every other run. A picker change re-forwards the
/// gated gradient handle source to the viewer. Re-created on
/// dock restore like subscribe_results_selection.
fn subscribe_styling_event(
    styling: &Entity<StylingPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    cx.subscribe(styling, |this, _panel, event: &StylingPanelEvent, cx| {
        match event {
            StylingPanelEvent::InpaintBackgroundRequested => {
                this.start_styling_background_inpaint(cx);
            }
            StylingPanelEvent::AutoDetectRequested => {
                this.start_style_auto_detect(cx);
            }
            StylingPanelEvent::PickerChanged(snapshot) => {
                this.apply_gradient_snapshot(*snapshot, cx);
            }
        }
    })
}

/// Forward the Layers panel's semantic events (issue #255):
/// visibility requests apply to the editor-owned state (the
/// single owner; set_show_inpaint_layer also mirrors back to
/// the panel and the viewer), a row selection clears the OCR
/// entry selection (legacy handle_inpaint_click parity),
/// forwards the patch to the viewer for its canvas feedback
/// (LY-02 bbox highlight/toolbar/OCR hide) and reports the
/// legacy status line, a
/// panel delete drops the patch's PageCache layer and its
/// retained save file so the viewer stops painting it and a
/// later save cannot resurrect it. The reverse direction -
/// selecting an entry clears the patch selection - lives in
/// sync_selected_to_panels (#295); this subscriber ignores
/// SelectionChanged(None), so the two paths cannot loop. A
/// selected-row Repaint (#293) starts the run-backed
/// replacement through the same editor-owned wiring.
/// Re-created whenever a dock restore rebuilds the panel, like
/// subscribe_results_selection.
fn subscribe_layers_events(
    layers: &Entity<LayersPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    cx.subscribe(layers, |this, _panel, event: &LayersPanelEvent, cx| {
        match event {
            LayersPanelEvent::SelectionChanged(selected) => {
                if selected.is_some() {
                    // Legacy: selecting an inpaint patch clears the
                    // OCR entry selection (the two selections are
                    // exclusive).
                    this.set_selected_entry(None, cx);
                }
                // Canvas feedback (LY-02): forward the patch to
                // the viewer (bbox highlight + floating toolbar,
                // OCR overlays hidden) and report the legacy
                // status line.
                this.sync_inpaint_selection(*selected, cx);
            }
            LayersPanelEvent::VisibilityChanged(shown) => {
                this.set_show_inpaint_layer(*shown, cx);
            }
            LayersPanelEvent::PatchDeleted {
                image_id,
                bounds,
                ..
            } => {
                this.on_inpaint_patch_deleted(*image_id, *bounds, cx);
            }
            LayersPanelEvent::RepaintRequested {
                image_id, ordinal, ..
            } => {
                this.start_layers_repaint(*image_id, *ordinal, cx);
            }
        }
    })
}

/// Forward the Viewer panel's mode-pill requests
/// (issue #144): the editor is the single owner of the
/// presentation mode (menus, commands, and the pill
/// all read/write it here), so the panel only reports
/// intent. A change applies through set_view_mode and
/// syncs the canonical config back into the panel.
/// Manual mode blocks the switch through the command
/// policy (the pill tabs are hidden then anyway).
/// Re-subscribed on dock restore like
/// subscribe_results_selection.
fn subscribe_viewer_mode(
    viewer: &Entity<ViewerPanel>,
    cx: &mut Context<ProjectEditor>,
) -> Subscription {
    cx.subscribe(viewer, |this, _panel, event: &ViewerPanelEvent, cx| {
        match event {
            ViewerPanelEvent::ViewModeRequested(mode) => {
                if this.set_view_mode(*mode) {
                    this.sync_viewer_compare(cx);
                    cx.notify();
                }
            }
            // Manual-banner intents (#407): the legacy
            // Start/Reset/Cancel actions. Start shares the
            // Manual Start command gate; Reset clears the
            // pending spans but stays in the mode; Cancel
            // exits it.
            ViewerPanelEvent::ManualStartRequested => {
                this.run_manual_start(cx);
            }
            ViewerPanelEvent::ManualResetRequested => {
                this.clear_manual_selections(cx);
            }
            ViewerPanelEvent::ManualCancelRequested => {
                this.exit_manual_mode(cx);
            }
            // Entry toolbar / context-menu intents
            // (#146): Delete applies through the model
            // exactly like the DeleteEntry action
            // handler (clearing a selection that
            // pointed at the deleted entry). Rename
            // opens panel-side (#145 session); this
            // arm only re-selects defensively.
            ViewerPanelEvent::EntryActionRequested { button, id } => {
                let (button, id) = (*button, *id);
                match button {
                    EntryToolbarButton::Delete => {
                        let deleted = this
                            .model()
                            .update(cx, |model, cx| model.delete_entry(id, cx));
                        if deleted
                            && this.selected_entry().map(|(_, eid)| eid) == Some(id)
                        {
                            this.set_selected_entry(None, cx);
                        }
                    }
                    // Revert (VW-06): the model drops the view-quad
                    // override and emits EntryMoved, the same path
                    // the RevertTransform command takes.
                    EntryToolbarButton::Revert => {
                        this.model()
                            .update(cx, |model, cx| model.revert_transform(id, cx));
                    }
                    EntryToolbarButton::Rename => {
                        let resolved = this
                            .model
                            .read(cx)
                            .project()
                            .entry(id)
                            .map(|entry| (entry.image_id, id));
                        this.set_selected_entry(resolved, cx);
                    }
                }
            }
            // Selected-patch toolbar intents (LY-02): the same
            // stable-id panel paths as the row actions, so the
            // canvas buttons can never diverge from the list.
            ViewerPanelEvent::PatchActionRequested { button, id } => {
                let (button, id) = (*button, *id);
                match button {
                    PatchToolbarButton::Delete => this.delete_inpaint_patch(id, cx),
                    PatchToolbarButton::Repaint => this.repaint_patch_from_canvas(id, cx),
                }
            }
        }
    })
}

/// Install the default three-pane arrangement (layout.rs)
/// into an existing DockArea with the given live panels.
fn install_default_layout(
    dock_area: &Entity<DockArea>,
    results: &Entity<ResultsPanel>,
    layers: &Entity<LayersPanel>,
    viewer: &Entity<ViewerPanel>,
    styling: &Entity<StylingPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let viewport = window.viewport_size();
    // Resolve slots against the space the Dock actually gets: the 4px
    // outer frame, the rail lane on the left and the actions row on top
    // are outside it now that both are editor-level siblings (ED-01).
    let available_width =
        (f32::from(viewport.width) - 8.0 - DOCK_LEFT_CHROME).max(0.0);
    let available_height =
        (f32::from(viewport.height) - 8.0 - DOCK_TOP_CHROME).max(0.0);
    let sizes = DefaultLayoutSizes::at(available_width, available_height);
    let layout = layout::default_layout(
        panel_handle(results.clone()),
        panel_handle(layers.clone()),
        panel_handle(viewer.clone()),
        panel_handle(styling.clone()),
        sizes,
        cx,
    );
    dock_area.update(cx, |area, cx| area.set_center(layout, window, cx));
}

/// The project editor entity: one ProjectModel handle, one
/// DockArea (entity-backed, per the guide's system rule),
/// the four panel entities, and the last serialized
/// DockAreaState snapshot.
pub(crate) struct ProjectEditor {
    model: Entity<ProjectModel>,
    /// Shell engine handoff (#250): the dispatch service, the
    /// settings entity snapshotted at submit time, and the
    /// real stage producers. Installed by the shell on every
    /// editor it builds; None on standalone test editors, whose
    /// start commands then report the run as unavailable.
    engine_wiring: Option<EngineWiring>,
    /// The shell-owned translation session handed to the
    /// results panel (None on the skeleton constructor);
    /// retained so dock-state restores rebuild the panel
    /// against the same session.
    translation_session: Option<Entity<TranslationSession>>,
    dock_area: Entity<DockArea>,
    /// ED-03: the editor dock skin, retained for its frame probe.
    #[cfg(test)]
    aurora_skin: Rc<AuroraDockSkin>,
    results_panel: Entity<ResultsPanel>,
    layers_panel: Entity<LayersPanel>,
    viewer_panel: Entity<ViewerPanel>,
    styling_panel: Entity<StylingPanel>,
    /// Tracked focus for the whole editor region: carries the
    /// ProjectEditor key context and the command handlers in
    /// render, and is the dispatch target panels/buttons use.
    focus_handle: FocusHandle,
    /// Selected entry (plan section 4.2 editor-owned selection,
    /// stable ids not indices). P4-06 owns row selection events
    /// and writes it through set_selected_entry; commands read it.
    selected_entry: Option<(ImageId, EntryId)>,
    /// Overlay text visibility (legacy show_overlay_text, default shown).
    show_overlay_text: bool,
    /// Applied-inpaint visibility (legacy show_inpaint, default shown).
    show_inpaint_layer: bool,
    /// Main-area presentation mode (legacy view_mode, default View).
    view_mode: EditorViewMode,
    /// Active manual-selection mode (legacy manual_mode):
    /// ManualToolMode from the rail (#130), shared with the
    /// commands in commands.rs (P4-05).
    manual_mode: ManualToolMode,
    /// View mode stashed on manual entry, restored on cancel
    /// (legacy manual_prev_view_mode).
    manual_prev_view_mode: Option<EditorViewMode>,
    /// Completed manual selections accumulated from
    /// viewer marquee drags (#143, legacy
    /// App.manual_selections): THE single source of truth
    /// for the pending manual spans. ViewerState holds
    /// only the drag in flight and the element paints an
    /// Rc snapshot of this list (plan 7.3 - no mirrored
    /// manual_selections_snapshot). Sorted/deduped on
    /// intake; cleared on mode switch/exit/reset.
    manual_selections: Vec<ManualSpan>,
    /// Last serialized layout: dumped at construction and on
    /// every DockEvent::LayoutChanged, then written to the
    /// per-project file after a short quiet period.
    dock_state: Option<DockAreaState>,
    /// Per-project persisted layout store (the settings
    /// config dir in production, an explicit test root in the
    /// layout tests).
    dock_layouts: DockLayoutStore,
    /// The project path this editor's Dock is bound to. None
    /// until the model records an existing .mmtl path; a path
    /// change queues the new project's restore.
    layout_path: Option<PathBuf>,
    /// The model's last observed .mmtl path, existing or not;
    /// lets sync_layout_binding skip repeat disk probes on
    /// unrelated model events (pipelines notify per entry).
    observed_layout_path: Option<PathBuf>,
    /// Path whose saved layout is owed a restore at
    /// render-top (the model observer carries no Window).
    pending_layout_restore: Option<PathBuf>,
    /// True while restore_dock_state runs, so the load's own
    /// LayoutChanged echo does not schedule another write.
    restoring_layout: bool,
    /// Retained debounce timer for the pending snapshot
    /// write; replacing it restarts the quiet period.
    _layout_save_task: Option<Task<()>>,
    _model_observation: Subscription,
    _dock_subscription: Subscription,
    /// Results-selection forwarding to the Styling panel:
    /// the editor is the cross-cutting coordinator (plan
    /// section 4.2) that commits the styling working copy
    /// on selection change. Re-created in
    /// restore_dock_state when a load rebuilds the panels.
    _results_selection: Subscription,
    /// Styling panel events (issue #263): the Inpaint
    /// Background action half reports a start intent here;
    /// re-created on dock restore like _results_selection.
    _styling_event: Subscription,
    /// Layers-panel forwarding (issue #255): visibility requests
    /// apply to the editor-owned state (which mirrors back to the
    /// panel and the viewer) and patch deletes drop the matching
    /// PageCache layer and retained save file. Re-created in
    /// restore_dock_state when a load rebuilds the panel.
    _layers_events: Subscription,
    /// Viewer marquee forwarding to manual_selections
    /// (#143); re-created on dock restore like
    /// _results_selection.
    _viewer_manual_subscription: Subscription,
    /// Viewer selection/move-resize forwarding (#141):
    /// EntryClicked sets selected_entry, finished
    /// drags commit through the model once at release.
    /// Re-created on dock restore like
    /// _viewer_manual_subscription.
    _viewer_move_resize_subscription: Subscription,
    /// Viewer transform forwarding (#142): finished
    /// rotate/skew/distort drags commit the quad once
    /// and finished gradient-angle drags commit the one
    /// angle field, each exactly once at release.
    /// Re-created on dock restore like
    /// _viewer_move_resize_subscription.
    _viewer_transform_subscription: Subscription,
    /// Mode-pill forwarding to the Viewer panel (#144):
    /// recreated in restore_dock_state when a load
    /// rebuilds the panel, like _results_selection.
    _viewer_mode_request: Subscription,
    /// Double-click forwarding to the Viewer overlay
    /// editor (#145); re-created on dock restore like
    /// _viewer_manual_subscription.
    _viewer_inline_edit: Subscription,
    /// The editor-owned translation run entity (issue
    /// #133): one batch/single run at a time, fed by the
    /// results payload events and the Translate actions.
    translate_run: Entity<TranslateRun>,
    _translate_run_observation: Subscription,
    /// The editor-owned style-classification run entity
    /// (issue #151): one bulk/single classify run at a
    /// time, dispatched through the shell EngineDispatch
    /// by the pipeline/editor wiring (#154).
    style_run: Entity<StyleRun>,
    _style_run_observation: Subscription,
    /// Style-run progress/refusal lines on the model status
    /// line (#292): a manual Auto Detect start has no pipeline
    /// stage to write them, so the editor subscribes once here.
    _style_run_events: Subscription,
    /// The editor-owned SFX-filter run entity (issue
    /// #150): one segment run at a time, submitted through
    /// EngineDispatch by the pipeline (#154).
    segment_run: Entity<SegmentRun>,
    _segment_run_observation: Subscription,
    /// The editor-owned inpaint run entity (issue #152):
    /// auto/manual/background phases over the shared model
    /// and page cache. Constructed here with the viewer
    /// panel's cache; the shell dispatch service attaches
    /// lazily on the first start (pipeline wiring, #154).
    inpaint_run: Entity<InpaintRun>,
    _inpaint_run_observation: Subscription,
    /// The editor-owned OCR run entity (issue #149): one
    /// pipeline/manual OCR run at a time, dispatched by
    /// the pipeline (#154) through EngineDispatch.
    ocr_run: Entity<OcrRun>,
    _ocr_run_observation: Subscription,
    /// The editor-owned raster export run entity (issue
    /// #153): the pipeline's final stage / manual export.
    export_run: Entity<ExportRun>,
    _export_run_observation: Subscription,
    /// Export progress/status lines on the model status line
    /// (#250): manual exports have no pipeline stage to write
    /// them, so the editor subscribes once here instead.
    _export_run_events: Subscription,
    /// Destination of a manually started export (#250), used for
    /// the status subscription's terminal wording and as the
    /// manual-run marker that raises the total-failure dialog
    /// (#310). None for a pipeline-chained export (its pipeline
    /// writes the same folder line and raises its own dialog)
    /// and for an empty manual plan, which keeps the legacy
    /// status-only "Nothing to export." line.
    export_status_folder: Option<PathBuf>,
    /// Failed page count for the current export status line
    /// (legacy "(N failed)" wording); reset per start.
    export_failed: usize,
    /// The editor-owned pipeline orchestration entity
    /// (issue #154): chains OCR -> segment -> style ->
    /// auto-inpaint -> export over the run entities above,
    /// fed by the editor's start_pipeline seam.
    pipeline_run: Entity<PipelineRun>,
    _pipeline_run_observation: Subscription,
    /// Translation-session subscription persisting fresh
    /// provider listings to the offline cache on refresh
    /// (None without a session).
    _translation_session_subscription: Option<Subscription>,
    /// Offline provider-listing cache load spawned at
    /// build (disk reads only, no network).
    _offline_cache_task: Option<Task<()>>,
    /// Latest cache-save task spawned by a refresh.
    _translation_save_task: Option<Task<()>>,
}

impl ProjectEditor {
    /// Open `model` into the default three-pane Dock layout,
    /// sized from the window viewport at construction.
    #[cfg(test)]
    pub(crate) fn new(
        window: &mut Window,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(window, model, None, None, cx)
    }

    /// Open 'model' with the shell-owned translation session
    /// handed through to the results panel (#126), so the
    /// panel's model picker reads and writes the one shared
    /// session entity instead of an ephemeral stand-in.
    pub(crate) fn new_with_session(
        window: &mut Window,
        model: Entity<ProjectModel>,
        session: Entity<TranslationSession>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(window, model, Some(session), None, cx)
    }

    /// Open `model` restored from a serialized DockAreaState.
    /// A state from another schema version is refused and the
    /// default arrangement is installed instead.
    #[cfg(test)]
    pub(crate) fn with_saved_dock_state(
        window: &mut Window,
        model: Entity<ProjectModel>,
        state: DockAreaState,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(window, model, None, Some(state), cx)
    }

    fn build(
        window: &mut Window,
        model: Entity<ProjectModel>,
        session: Option<Entity<TranslationSession>>,
        saved: Option<DockAreaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Factories first: a load below rebuilds panels
        // through them, bound to this editor's model.
        let sink: CreatedPanelsRef = Rc::new(RefCell::new(CreatedPanels::default()));
        register_panel_factories(&model, &session, &sink, cx);

        // ED-03: the editor skin forwards the kit DockSkin but leaves
        // the split and tab-group frames unpainted, so the aurora shows
        // through the gutters between the cards.
        let (dock_area, _aurora_skin, dock_skin) =
            AuroraDockSkin::dock_area(DOCK_AREA_ID, Some(DOCK_SCHEMA_VERSION), window, cx);
        dock_skin.set_close_button_visible(true, cx);
        // Iced separates the cards with aurora-filled gutters, not a
        // hard 1px dock divider. The cards' own margins supply the gap.
        dock_skin.set_split_divider_line_visible(false, cx);

        let results_panel = make_results_panel(window, &model, &session, cx);
        let layers_panel = make_layers_panel(&model, cx);
        let viewer_panel = make_viewer_panel(&model, cx);
        let styling_panel = make_styling_panel(window, &model, cx);

        // Per-project layout persistence (#299): an editor
        // built for an already-pathed model restores that
        // project's snapshot; later opens bind through the
        // model observer. Only a real .mmtl (an existing file)
        // is restorable, so fresh/fake test models stay in
        // memory.
        let dock_layouts = DockLayoutStore::config();
        let observed_layout_path = model.read(cx).mmtl_path().map(Path::to_path_buf);
        let layout_path = observed_layout_path
            .as_deref()
            .filter(|path| path.exists())
            .map(Path::to_path_buf);
        let saved = saved.or_else(|| {
            layout_path
                .as_deref()
                .and_then(|path| dock_layouts.load(path))
        });

        let restored = match saved.filter(|s| s.version == Some(DOCK_SCHEMA_VERSION)) {
            Some(state) => {
                *sink.borrow_mut() = CreatedPanels::default();
                let mut loaded = false;
                dock_area.update(cx, |area, cx| {
                    loaded = area.load(state, window, cx).is_ok();
                });
                loaded
            }
            None => false,
        };
        if !restored {
            install_default_layout(
                &dock_area,
                &results_panel,
                &layers_panel,
                &viewer_panel,
                &styling_panel,
                window,
                cx,
            );
        }

        // Refresh retained handles to whatever the factories
        // built during a load; panels a saved layout closed
        // keep their previous (now undocked) entity.
        let created = take_created(&sink);
        let results_panel = created.results.unwrap_or(results_panel);
        let layers_panel = created.layers.unwrap_or(layers_panel);
        let viewer_panel = created.viewer.unwrap_or(viewer_panel);
        let styling_panel = created.styling.unwrap_or(styling_panel);

        let dock_state = Some(dock_area.read(cx).dump(cx));
        let model_observation = cx.observe(&model, |this, _model, cx| {
            this.sync_layout_binding(cx);
            cx.notify();
        });
        let dock_subscription =
            cx.subscribe(&dock_area, |this, _area, event: &DockEvent, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    let state = this.dump_dock_state(cx);
                    this.dock_state = Some(state);
                    this.schedule_dock_layout_save(cx);
                }
            });
        let results_selection = subscribe_results_selection(&results_panel, cx);
        let styling_event = subscribe_styling_event(&styling_panel, cx);
        let layers_events = subscribe_layers_events(&layers_panel, cx);
        let viewer_manual_subscription = subscribe_viewer_manual(&viewer_panel, cx);
        let viewer_move_resize_subscription = subscribe_viewer_move_resize(&viewer_panel, cx);
        let viewer_transform_subscription = subscribe_viewer_transform(&viewer_panel, cx);
        let viewer_mode_request = subscribe_viewer_mode(&viewer_panel, cx);
        let viewer_inline_edit = subscribe_viewer_inline_edit(&viewer_panel, window, cx);

        // Translation runs (issue #133): the editor-owned
        // run entity, observed so the command policy and
        // chrome refresh when a run starts/finishes. With a
        // session, also spawn the offline listing-cache load
        // (disk only) and subscribe to refresh completions
        // to persist fresh listings back to that cache.
        let translate_run = cx.new(|_| TranslateRun::new());
        let translate_run_observation =
            cx.observe(&translate_run, |_this, _run, cx| cx.notify());
        // Style runs (issue #151): created and observed like
        // the translation run so chrome refreshes when a
        // classification starts/finishes; dispatch starts
        // land with the pipeline wiring (#154).
        let style_run = cx.new(|_| StyleRun::new());
        let style_run_observation =
            cx.observe(&style_run, |_this, _run, cx| cx.notify());
        // Style status lines (#292): the run writes its
        // terminal line itself, so the editor reports the
        // start progress and start refusals here.
        let style_run_events =
            cx.subscribe(&style_run, |this, _run, event: &StyleRunEvent, cx| {
                let status = match event {
                    StyleRunEvent::Started { total, .. } => Some(if *total == 1 {
                        "Detecting text style...".to_string()
                    } else {
                        format!("Detecting text styles for {total} entries...")
                    }),
                    StyleRunEvent::Failed { message, .. } => Some(message.clone()),
                    StyleRunEvent::Cancelled { .. } => {
                        Some("Style detection cancelled.".to_string())
                    }
                    StyleRunEvent::Finished { .. } => None,
                };
                if let Some(status) = status {
                    this.model
                        .update(cx, |model, cx| model.set_status(status, cx));
                }
            });
        // SFX-filter runs (issue #150): created and observed
        // like the translation run; dispatch starts land with
        // the pipeline wiring (#154).
        let segment_run = cx.new(|_| SegmentRun::new());
        let segment_run_observation =
            cx.observe(&segment_run, |_this, _run, cx| cx.notify());
        // Inpaint runs (issue #152): same pattern - the run
        // entity over the shared model and the viewer panel's
        // page cache, observed for command policy/chrome. Its
        // dispatch owner derives from the model entity id, so
        // each document queues under its own stable owner.
        let page_cache = viewer_panel
            .read(cx)
            .page_list()
            .read(cx)
            .cache()
            .clone();
        let inpaint_owner =
            easyscanlate_engine_pool::OwnerId(model.entity_id().as_u64().max(1));
        let inpaint_run =
            cx.new(|_| InpaintRun::new(model.clone(), page_cache.clone(), inpaint_owner));
        let inpaint_run_observation =
            cx.observe(&inpaint_run, |_this, _run, cx| cx.notify());
        // OCR / export / pipeline runs (issues #149/#153/
        // #154): created and observed like the runs above.
        // The pipeline entity subscribes to every run once
        // here; its dispatch owner derives from the model
        // entity id, the same stable owner inpaint uses, so
        // all of this editor's stages queue under one owner.
        let ocr_run = cx.new(|_| OcrRun::new());
        let ocr_run_observation = cx.observe(&ocr_run, |_this, _run, cx| cx.notify());
        let export_run = cx.new(|_| ExportRun::new());
        let export_run_observation = cx.observe(&export_run, |_this, _run, cx| cx.notify());
        // Export status line (#250): the events carry enough for
        // the legacy progress wording, and a manual export's
        // terminal line uses the folder start_export recorded
        // before the run starts.
        let export_run_events =
            cx.subscribe(&export_run, |this, _run, event: &ExportRunEvent, cx| {
                let status = match event {
                    ExportRunEvent::Started { total, .. } => {
                        this.export_failed = 0;
                        Some(format!("Exporting 0 of {total} image(s)..."))
                    }
                    ExportRunEvent::PageFinished { done, total, .. } => {
                        Some(format!("Exporting {done} of {total} image(s)..."))
                    }
                    ExportRunEvent::PageFailed { done, total, .. } => {
                        this.export_failed += 1;
                        Some(format!(
                            "Exporting {done} of {total} image(s)... ({} failed)",
                            this.export_failed
                        ))
                    }
                    ExportRunEvent::Finished {
                        saved,
                        total,
                        failed,
                        ..
                    } => {
                        let folder = this.export_status_folder.take();
                        this.export_failed = 0;
                        Some(match folder {
                            Some(folder) if *failed > 0 => format!(
                                "Saved {saved} of {total} image(s) to {} ({failed} failed)",
                                folder.display()
                            ),
                            Some(folder) => format!(
                                "Saved {saved} image(s) to {}",
                                folder.display()
                            ),
                            None if *failed > 0 => format!(
                                "Saved {saved} of {total} image(s) ({failed} failed)"
                            ),
                            None => format!("Saved {saved} image(s)"),
                        })
                    }
                    ExportRunEvent::Failed { message, .. } => {
                        // Manual total failure interrupts with the
                        // legacy "Couldn't export images" dialog
                        // (#310) in addition to the status line.
                        // The folder marker is only recorded for a
                        // manual run that has pages, so pipeline
                        // exports (dialogued by PipelineRun) and an
                        // empty plan (legacy status-only "Nothing to
                        // export.") do not duplicate it.
                        let manual = this.export_status_folder.take().is_some();
                        this.export_failed = 0;
                        if manual {
                            show_error_dialog_on_active_window(
                                cx,
                                ErrorDialogSpec::new(
                                    "Couldn't export images",
                                    message.clone(),
                                ),
                            );
                        }
                        Some(message.clone())
                    }
                    ExportRunEvent::Cancelled { .. } => {
                        this.export_status_folder = None;
                        this.export_failed = 0;
                        Some("Export cancelled.".to_string())
                    }
                };
                if let Some(status) = status.filter(|line| !line.is_empty()) {
                    this.model
                        .update(cx, |model, cx| model.set_status(status, cx));
                }
            });
        let pipeline_run = cx.new(|cx| {
            PipelineRun::new(
                model.clone(),
                page_cache,
                ocr_run.clone(),
                segment_run.clone(),
                style_run.clone(),
                inpaint_run.clone(),
                export_run.clone(),
                inpaint_owner,
                cx,
            )
        });
        let pipeline_run_observation =
            cx.observe(&pipeline_run, |_this, _run, cx| cx.notify());
        let (translation_session_subscription, offline_cache_task) = match &session {
            Some(session_entity) => {
                let session_for_save = session_entity.clone();
                let subscription =
                    cx.subscribe(session_entity, move |this, _session, event: &TranslationSessionEvent, cx| {
                        if matches!(event, TranslationSessionEvent::ModelsRefreshed)
                            && let Some(provider) =
                                session_for_save.read(cx).selected_provider()
                        {
                            let providers =
                                HashMap::from([(provider.id.clone(), provider)]);
                            this._translation_save_task = Some(cx.spawn(async move |_this, cx| {
                                cx.background_spawn(async move {
                                    super::translation::save_provider_listings(&providers);
                                })
                                .await;
                            }));
                        }
                    });
                let task =
                    super::translation::spawn_offline_cache_load(session_entity.clone(), cx);
                (Some(subscription), Some(task))
            }
            None => (None, None),
        };

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut editor = Self {
            model,
            engine_wiring: None,
            translation_session: session,
            dock_area,
            #[cfg(test)]
            aurora_skin: _aurora_skin,
            results_panel,
            layers_panel,
            viewer_panel,
            styling_panel,
            focus_handle,
            selected_entry: None,
            show_overlay_text: true,
            show_inpaint_layer: true,
            view_mode: EditorViewMode::View,
            manual_mode: ManualToolMode::None,
            manual_prev_view_mode: None,
            manual_selections: Vec::new(),
            dock_state,
            dock_layouts,
            layout_path,
            observed_layout_path,
            pending_layout_restore: None,
            restoring_layout: false,
            _layout_save_task: None,
            _model_observation: model_observation,
            _dock_subscription: dock_subscription,
            _results_selection: results_selection,
            _styling_event: styling_event,
            _layers_events: layers_events,
            _viewer_manual_subscription: viewer_manual_subscription,
            _viewer_move_resize_subscription: viewer_move_resize_subscription,
            _viewer_transform_subscription: viewer_transform_subscription,
            _viewer_mode_request: viewer_mode_request,
            _viewer_inline_edit: viewer_inline_edit,
            translate_run,
            _translate_run_observation: translate_run_observation,
            style_run,
            _style_run_observation: style_run_observation,
            _style_run_events: style_run_events,
            segment_run,
            _segment_run_observation: segment_run_observation,
            inpaint_run,
            _inpaint_run_observation: inpaint_run_observation,
            ocr_run,
            _ocr_run_observation: ocr_run_observation,
            export_run,
            _export_run_observation: export_run_observation,
            _export_run_events: export_run_events,
            export_status_folder: None,
            export_failed: 0,
            pipeline_run,
            _pipeline_run_observation: pipeline_run_observation,
            _translation_session_subscription: translation_session_subscription,
            _offline_cache_task: offline_cache_task,
            _translation_save_task: None,
        };
        // Give the Layers panel the viewer-owned runtime pixels
        // (LY-01), then mirror the initial (legacy-shown)
        // visibility so both switches start from the editor's
        // value.
        editor.attach_layers_page_cache(cx);
        editor.sync_show_inpaint_to_layers(cx);
        editor
    }

    /// The shared project model this editor renders.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// Install the shell engine handoff (#250). The shell calls
    /// this on the boot editor and on every document-tab editor
    /// it builds; the setter stays additive so the existing
    /// constructors keep serving standalone editors (whose
    /// start commands report the runs as unavailable). Tests
    /// replace the producers through the same seam.
    pub(crate) fn set_engine_wiring(&mut self, wiring: Option<EngineWiring>) {
        self.engine_wiring = wiring;
    }

    /// Whether this editor received the shell engine handoff
    /// (the shell wiring test asserts the injection).
    #[cfg(test)]
    pub(crate) fn has_engine_wiring(&self) -> bool {
        self.engine_wiring.is_some()
    }

    /// The editor-owned translation run entity (issue #133).
    #[cfg(test)]
    pub(crate) fn translate_run(&self) -> &Entity<TranslateRun> {
        &self.translate_run
    }

    /// Whether an SFX-filter run is currently in flight
    /// (legacy segment_filtering; the pipeline in #154 and
    /// the command policy read it through here).
    pub(crate) fn segment_filtering(&self, cx: &App) -> bool {
        self.segment_run.read(cx).is_filtering()
    }

    /// Whether a translation run is currently in flight
    /// (feeds the command policy snapshot in commands.rs).
    pub(crate) fn translate_running(&self, cx: &App) -> bool {
        self.translate_run.read(cx).is_running()
    }

    /// The editor-owned style-classification run entity
    /// (issue #151). The #292 Styling tests read it; production
    /// reaches the run through the editor commands.
    #[cfg(test)]
    pub(crate) fn style_run(&self) -> &Entity<StyleRun> {
        &self.style_run
    }

    /// Whether a style-classification run is currently in
    /// flight (feeds the command policy snapshot).
    pub(crate) fn style_running(&self, cx: &App) -> bool {
        self.style_run.read(cx).is_running()
    }

    /// Start a manual single-entry auto style detection for the
    /// current selection (Styling panel Auto Detect, #292;
    /// legacy handle_auto_detect). The editor resolves the
    /// stable ids, then submits one JobKind::Styling job with
    /// the shell wiring's dispatch, submit-time settings
    /// snapshot, and style classifier. Without wiring or a
    /// styling classifier this build cannot dispatch: the run
    /// records the refusal (StyleRunEvent::Failed) and the
    /// editor subscription reports it on the status line. A
    /// selection that no longer exists refuses the same way.
    pub(crate) fn start_style_auto_detect(&mut self, cx: &mut Context<Self>) {
        let Some((image_id, entry_id)) = self.selected_entry else {
            return;
        };
        let run = self.style_run.clone();
        let unavailable = Subsystem::Styling.unavailable_message().to_string();
        let Some(wiring) = self.engine_wiring.clone() else {
            run.update(cx, |run, cx| run.record_start_failure(unavailable, cx));
            return;
        };
        let Some(classifier) = wiring.style_classifier() else {
            run.update(cx, |run, cx| run.record_start_failure(unavailable, cx));
            return;
        };
        let snapshot = wiring.snapshot(cx);
        let owner = easyscanlate_engine_pool::OwnerId(self.model.entity_id().as_u64().max(1));
        let model = self.model.clone();
        let started = run.update(cx, |run, cx| {
            run.start_single(
                image_id,
                entry_id,
                owner,
                wiring.dispatch(),
                snapshot,
                classifier,
                &model,
                cx,
            )
        });
        if started.is_none() {
            // Only a missing/stale entry reaches here idle: a
            // busy run ignores record_start_failure (the
            // running dispatch owns the state).
            run.update(cx, |run, cx| {
                run.record_start_failure(
                    "That text entry no longer exists.".to_string(),
                    cx,
                );
            });
        }
    }

    /// Whether an inpaint run is currently in flight.
    pub(crate) fn inpaint_running(&self, cx: &App) -> bool {
        self.inpaint_run.read(cx).is_running()
    }

    /// Whether an OCR run is currently in flight (feeds
    /// the command policy and the actions bar Stop state).
    pub(crate) fn ocr_running(&self, cx: &App) -> bool {
        self.ocr_run.read(cx).is_running()
    }

    /// The editor-owned raster export run entity (#153).
    /// The export-failure dialog test drives page results
    /// through it; production reaches it through start_export.
    #[cfg(test)]
    pub(crate) fn export_run(&self) -> &Entity<ExportRun> {
        &self.export_run
    }

    /// Whether an export run is currently in flight.
    pub(crate) fn export_running(&self, cx: &App) -> bool {
        self.export_run.read(cx).is_running()
    }

    /// In-flight manual export counters and destination for the
    /// shell progress overlay (SH-02, #324); None when idle or
    /// terminal. The overlay's Cancel routes back through
    /// [`cancel_export`](Self::cancel_export).
    pub(crate) fn export_overlay(&self, cx: &App) -> Option<ExportOverlayState> {
        self.export_run.read(cx).overlay_state()
    }

    /// Cancel the in-flight manual export (legacy `ExportCancel`,
    /// SH-02): the run clears into Cancelled, its page results turn
    /// stale, and the status-line subscriber reports the legacy
    /// "Export cancelled." line.
    pub(crate) fn cancel_export(&mut self, cx: &mut Context<Self>) {
        self.export_run.update(cx, |run, cx| run.cancel(cx));
    }

    /// Whether the pipeline chain is currently in flight.
    pub(crate) fn pipeline_running(&self, cx: &App) -> bool {
        self.pipeline_run.read(cx).is_running()
    }

    /// The legacy-weighted pipeline progress fraction
    /// (issue #154, progress.rs), or None when no pipeline
    /// stage is in flight.
    pub(crate) fn pipeline_progress(&self, cx: &App) -> Option<f32> {
        self.pipeline_run.read(cx).progress(cx)
    }

    /// Start the full pipeline (issue #154) over the shell
    /// dispatch service with a submit-time settings
    /// snapshot and the caller's stage producers (real
    /// engines via PipelineProducers::real, fakes in
    /// tests). `export_folder` Some chains the raster
    /// export last; None ends after auto-inpaint (legacy
    /// parity). Returns the pipeline id, or None when a
    /// run busy-guards the start (the pipeline entity
    /// mirrors the legacy refusal on the status line).
    /// Start OCR reaches this seam through
    /// start_pipeline_from_wiring; tests call it directly with
    /// fake producers.
    pub(crate) fn start_pipeline(
        &mut self,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        producers: PipelineProducers,
        export_folder: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let pipeline = self.pipeline_run.clone();
        pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(dispatch, snapshot, producers, export_folder, cx)
        })
    }

    /// Start the pipeline through the installed shell wiring
    /// (#250): the start commands (Start OCR today) call this
    /// instead of carrying their own dispatch/snapshot/producers.
    /// The snapshot is taken now, at submit time (ADR-0001 D7).
    fn start_pipeline_from_wiring(
        &mut self,
        export_folder: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Some(wiring) = self.engine_wiring.clone() else {
            self.model.update(cx, |model, cx| {
                model.set_status("OCR is not available in this build.", cx);
            });
            return None;
        };
        let snapshot = wiring.snapshot(cx);
        self.start_pipeline(
            wiring.dispatch(),
            &snapshot,
            wiring.producers().clone(),
            export_folder,
            cx,
        )
    }

    /// Cancel the whole pipeline chain (issue #154): every
    /// stage run is cancelled and progress clears.
    pub(crate) fn cancel_pipeline(&mut self, cx: &mut Context<Self>) {
        let pipeline = self.pipeline_run.clone();
        pipeline.update(cx, |pipeline, cx| pipeline.cancel_all(cx));
    }

    /// Start the single-entry background stitch requested by
    /// the Styling panel (issue #263). Without engine wiring the
    /// build reports the run as unavailable instead of
    /// pretending to start; the run entity itself refuses when
    /// no entry is selected or another inpaint run is busy.
    pub(crate) fn start_styling_background_inpaint(&mut self, cx: &mut Context<Self>) {
        let Some(wiring) = self.engine_wiring.clone() else {
            self.model.update(cx, |model, cx| {
                model.set_status("Inpaint is not available in this build.", cx);
            });
            return;
        };
        let snapshot = wiring.snapshot(cx);
        let _ = self.start_background_inpaint(wiring.dispatch(), &snapshot, cx);
    }

    /// Start the Layers panel's Repaint for one patch
    /// (issue #293). The panel reports only the stable address
    /// (page + per-page ordinal); the editor owns the wiring,
    /// takes the submit-time snapshot, and hands the job to the
    /// run, which replaces the patch only after the fresh unit
    /// commits (cancel/failure keeps the original). Without
    /// engine wiring the build reports the run as unavailable
    /// instead of pretending to start.
    pub(crate) fn start_layers_repaint(
        &mut self,
        image_id: ImageId,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) {
        // Legacy handler gate: any bulk run refuses the repaint
        // before dispatch (the panel also disables the control).
        if self.bulk_busy(cx) {
            self.model.update(cx, |model, cx| {
                model.set_status("Wait for current task to finish.", cx);
            });
            return;
        }
        let Some(wiring) = self.engine_wiring.clone() else {
            self.model.update(cx, |model, cx| {
                model.set_status("Inpaint is not available in this build.", cx);
            });
            return;
        };
        let snapshot = wiring.snapshot(cx);
        let _ = self.repaint_inpaint_patch(image_id, ordinal, wiring.dispatch(), &snapshot, cx);
    }

    /// Start a manual inpaint over the accumulated marquee
    /// selections: drains them through take_manual_selections
    /// (the #143 seam) into the run entity, which resolves
    /// paths and intersecting entry quads. The manual mode
    /// stays active, as after a legacy start. Reached from
    /// start_manual when Manual Start runs in Inpaint mode.
    pub(crate) fn start_manual_inpaint(
        &mut self,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let spans = self.take_manual_selections(cx);
        let run = self.inpaint_run.clone();
        run.update(cx, |run, cx| {
            run.start_manual_from_spans(&spans, dispatch, snapshot, cx)
        })
    }

    /// Start the single-entry background stitch for the
    /// current selection (styling panel Inpaint Background).
    pub(crate) fn start_background_inpaint(
        &mut self,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Some((image_id, entry_id)) = self.selected_entry else {
            return None;
        };
        let run = self.inpaint_run.clone();
        run.update(cx, |run, cx| {
            run.start_background_from_entry(image_id, entry_id, dispatch, snapshot, cx)
        })
    }

    /// Repaint the patch at per-page ordinal (replace-on-
    /// commit; a failed repaint keeps the original patch).
    pub(crate) fn repaint_inpaint_patch(
        &mut self,
        image_id: ImageId,
        ordinal: usize,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let run = self.inpaint_run.clone();
        run.update(cx, |run, cx| {
            run.repaint_patch(image_id, ordinal, dispatch, snapshot, cx)
        })
    }

    /// Per-entry failures of the last translation run,
    /// retained for display and retry. The actions bar /
    /// results UI renders these; the run entity owns them.
    /// Test-only until #297 wires the retry chain.
    #[cfg(test)]
    pub(crate) fn translation_failures(&self, cx: &App) -> Vec<EntryFailure> {
        self.translate_run.read(cx).failures().to_vec()
    }

    /// Start a batch translation from the results panel's
    /// current payload snapshot (the Translate action in
    /// commands.rs; the panel button reaches the same glue
    /// through its TranslateRequested event). Policy gating
    /// stays with the caller; this method reports refusals
    /// (not connected, no entries, busy) on the status line.
    pub(crate) fn start_translation(&mut self, cx: &mut Context<Self>) {
        match self.results_panel.read(cx).translate_payload(cx) {
            Some(payload) => super::translation::start_batch_from_payload(
                &self.model,
                &self.translation_session,
                &self.translate_run,
                &payload,
                cx,
            ),
            None => super::translation::fail_dispatch(
                &self.model,
                &self.translate_run,
                "Translation service is not connected.".to_string(),
                cx,
            ),
        }
    }

    /// Start a single-entry retranslate for the resolved
    /// (ImageId, EntryId) selection (the RetranslateEntry
    /// action; the panel row button carries its own entry).
    pub(crate) fn start_retranslate(
        &mut self,
        entry: (ImageId, EntryId),
        cx: &mut Context<Self>,
    ) {
        match self.results_panel.read(cx).translate_payload(cx) {
            Some(payload) => super::translation::start_retranslate_from_payload(
                &self.model,
                &self.translation_session,
                &self.translate_run,
                entry.0,
                entry.1,
                &payload,
                cx,
            ),
            None => super::translation::fail_dispatch(
                &self.model,
                &self.translate_run,
                "Translation service is not connected.".to_string(),
                cx,
            ),
        }
    }

    /// Retry exactly the last run's per-entry failures
    /// under its retained target snapshot, leaving every
    /// successful entry untouched. Called by the results
    /// panel's Retry failed action (RetryFailedRequested);
    /// the retained target and the session's provider
    /// snapshot make the retry independent of the panel's
    /// current picker state.
    pub(crate) fn retry_translation_failures(&mut self, cx: &mut Context<Self>) {
        super::translation::retry_failed_from_run(
            &self.model,
            &self.translation_session,
            &self.translate_run,
            cx,
        );
    }

    /// Open a project through the native picker, bound to the
    /// OpenProject action in commands.rs (P4-05). Picking does
    /// not load into this editor: the choice is reported to the
    /// shell as OpenProjectRequested, and the shell opens it as
    /// its own document tab (#253), so a second project never
    /// replaces this tab or its unsaved work. Cancelling reports
    /// in the status line (legacy parity).
    pub(crate) fn open_project(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |editor, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .add_filter("Manga Translation (.mmtl)", &["mmtl"])
                .pick_file()
                .await;
            let _ = editor.update(cx, |editor, cx| match picked {
                Some(file) => editor.request_open_project_path(file.path().to_path_buf(), cx),
                None => editor
                    .model
                    .update(cx, |model, cx| model.set_status("Open cancelled.", cx)),
            });
        })
        .detach();
    }

    /// Request the shell open `path` as a document tab: the
    /// picker continuation above, window-free so tests can drive
    /// it without a native dialog (Home's open_project_path
    /// precedent). Existence is checked here so a vanished path
    /// reports and drops instead of creating a dead tab; the
    /// same-path dedup stays in the shell (open_document_path).
    pub(crate) fn request_open_project_path(&self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.exists() {
            self.model.update(cx, |model, cx| {
                model.set_status(format!("Missing: {}", path.display()), cx);
            });
            super::io::drop_missing(&path);
            return;
        }
        cx.emit(ProjectCommandEvent::OpenProjectRequested { path });
    }

    /// Save the project to its recorded path, falling through
    /// to the save-as picker when never saved (P4-02, io::save).
    /// The Styling working copy commits first (issue #309): the
    /// snapshot reads the model, so an edit that never changed
    /// selection would otherwise be left out of the written
    /// `.mmtl`.
    pub(crate) fn save_project(&self, cx: &mut App) {
        self.commit_styling_edits(cx);
        let pixels = self.inpaint_cache_pixels(cx);
        super::io::save(self.model.clone(), pixels, cx);
    }

    /// Commit the Styling panel's working copy to its bound
    /// entry (issue #309). Save, save-all and autosave snapshot
    /// the model, so a pending style edit must reach it before
    /// the snapshot; close decisions commit for the same reason
    /// so dirty tracking sees the edit. One
    /// `EntryStyleUpdated` event when the copy differs, a no-op
    /// otherwise. Returns whether a commit landed.
    pub(crate) fn commit_styling_edits(&self, cx: &mut App) -> bool {
        self.styling_panel
            .update(cx, |panel, cx| panel.commit(cx))
    }

    /// Whether the Styling panel holds edits that have not
    /// reached the model yet (the dirty/close-guard input,
    /// issue #309): committing is what clears it.
    pub(crate) fn has_uncommitted_style_edits(&self, cx: &App) -> bool {
        self.styling_panel.read(cx).has_uncommitted_edits()
    }

    /// The viewer's PageCache entity, the owner of in-session
    /// inpaint layer pixels (save/autosave snapshots read it).
    pub(crate) fn page_cache(&self, cx: &App) -> Entity<PageCache> {
        self.viewer_panel
            .read(cx)
            .page_list()
            .read(cx)
            .cache()
            .clone()
    }

    /// Snapshot the cache's inpaint layers as RGBA for a save
    /// or autosave write (foreground: the disk write moves the
    /// copy off-thread).
    pub(crate) fn inpaint_cache_pixels(&self, cx: &App) -> Vec<InpaintLayerPixels> {
        self.page_cache(cx).read(cx).inpaint_pixels()
    }

    /// The editor region focus handle (key context and command
    /// dispatch target; see commands.rs).
    pub(crate) fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// The selected entry, if a panel has set one yet.
    pub(crate) fn selected_entry(&self) -> Option<(ImageId, EntryId)> {
        self.selected_entry
    }

    /// Set the selected entry (panel selection events write
    /// here). Notifies once when the selection actually changes
    /// and fans the new selection out to every consumer through
    /// sync_selected_to_panels: the viewer, Results, and Styling
    /// mirror it, and selecting an entry clears the Layers patch
    /// selection (issue #259, legacy exclusivity #295).
    pub(crate) fn set_selected_entry(
        &mut self,
        selected: Option<(ImageId, EntryId)>,
        cx: &mut Context<Self>,
    ) {
        if self.selected_entry != selected {
            self.selected_entry = selected;
            cx.notify();
            self.sync_selected_to_panels(cx);
        }
    }

    /// Push the editor-owned selection into every panel that
    /// mirrors it: the viewer render snapshot, the Results
    /// highlight, and the Styling binding (which commits the
    /// previous entry's working copy first). The panels only
    /// mirror here and never emit a selection event back, so
    /// a viewer click or a Results click lands as one coherent
    /// update (issue #259).
    ///
    /// Selecting an entry also clears the Layers patch selection
    /// (issue #295, legacy handle_entry_clicked): the entry and
    /// patch selections are exclusive, and both directions meet
    /// here and in subscribe_layers_events. The clear emits
    /// SelectionChanged(None), which the layers subscriber
    /// ignores, so the funnel cannot feed back.
    fn sync_selected_to_panels(&self, cx: &mut Context<Self>) {
        self.sync_selected_to_viewer(cx);
        let selected = self.selected_entry.map(|(_, id)| id);
        if selected.is_some() {
            let layers = self.layers_panel.clone();
            layers.update(cx, |panel, cx| panel.clear_selection(cx));
        }
        self.results_panel
            .update(cx, |panel, cx| panel.set_selected_entry(selected, cx));
        self.styling_panel
            .update(cx, |panel, cx| panel.on_selection_changed(selected, cx));
        // A selection change clears the picker (legacy), so
        // the viewer's gated gradient pair must clear too.
        self.sync_gradient_handle_source(cx);
    }

    /// Push the editor-owned selection into the viewer
    /// panel's render snapshot (#141, the
    /// sync_manual_to_viewer pattern): the element
    /// paints handles from the snapshot and never
    /// mirrors selection into ViewerState.
    fn sync_selected_to_viewer(&self, cx: &mut Context<Self>) {
        let selected = self.selected_entry.map(|(_, id)| id);
        self.viewer_panel
            .update(cx, |panel, cx| panel.set_selected_snapshot(selected, cx));
    }

    /// Forward the Styling panel's picker-gated gradient
    /// field (VW-12, legacy `gradient_handle_spec`): only
    /// that field's canvas pair paints, from the working
    /// copy the picker edits. Called after selection syncs
    /// and from the editor render; live picker changes come
    /// through the panel's PickerChanged snapshot.
    fn sync_gradient_handle_source(&self, cx: &mut Context<Self>) {
        let source = self.gradient_handle_source(cx);
        let viewer_panel = self.viewer_panel.clone();
        viewer_panel.update(cx, |panel, cx| {
            panel.set_gradient_handle_source(source, cx);
        });
    }

    /// Forward a snapshotted picker source to the viewer
    /// (VW-12). The event carries the working values, so
    /// this path never re-reads the Styling panel from
    /// inside its own update.
    fn apply_gradient_snapshot(
        &self,
        snapshot: Option<GradientPickerSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let source = snapshot.map(|snapshot| {
            let field = match snapshot.field {
                GradientPickerField::Fill => GradientField::Fill,
                GradientPickerField::Stroke => GradientField::Stroke,
                GradientPickerField::Background => GradientField::Background,
            };
            GradientHandleSource {
                id: snapshot.entry,
                field,
                angle: snapshot.angle,
                color_a: snapshot.color_a,
                color_b: snapshot.color_b,
            }
        });
        let viewer_panel = self.viewer_panel.clone();
        viewer_panel.update(cx, |panel, cx| {
            panel.set_gradient_handle_source(source, cx);
        });
    }

    /// The Styling panel's open picker field as a gradient
    /// handle source: Some only while that field's picker is
    /// open on its Gradient tab (the port carries that tab
    /// as the working copy's gradient flag) and an entry is
    /// bound.
    fn gradient_handle_source(&self, cx: &App) -> Option<GradientHandleSource> {
        let panel = self.styling_panel.read(cx);
        let kind = panel.open_picker()?;
        let field = match kind {
            ColorKind::Fill => GradientField::Fill,
            ColorKind::Stroke => GradientField::Stroke,
            ColorKind::Background => GradientField::Background,
            ColorKind::Shadow => return None,
        };
        let id = panel.bound_entry()?;
        GradientHandleSource::from_style(id, field, panel.working_style())
    }

    /// Forward the Layers panel's selected patch into the viewer
    /// and the status line (LY-02, legacy handle_inpaint_clicked):
    /// the viewer paints the bbox highlight and the floating
    /// Delete/Repaint toolbar and hides the OCR overlays while
    /// the snapshot is set; selecting reports the per-page
    /// ordinal, an explicit deselect reports overlays shown.
    /// Entry selections clear the patch first through
    /// sync_selected_to_panels; that clear arrives here with
    /// selected_entry already Some, so it stays silent and
    /// cannot overwrite the entry path's own state.
    fn sync_inpaint_selection(&mut self, selected: Option<InpaintId>, cx: &mut Context<Self>) {
        let resolved = selected.and_then(|id| {
            let model = self.model.read(cx);
            let project = model.project();
            let patch = project.inpaint_patches().iter().find(|patch| patch.id == id)?;
            let ordinal = project
                .inpaint_patches()
                .iter()
                .filter(|candidate| candidate.image_id == patch.image_id)
                .position(|candidate| candidate.id == id)?
                + 1;
            Some((
                SelectedPatch {
                    id,
                    image_id: patch.image_id,
                    bounds: patch.bounds,
                },
                ordinal,
            ))
        });
        self.viewer_panel.update(cx, |panel, cx| {
            panel.set_selected_patch(resolved.map(|(patch, _)| patch), cx);
        });
        match resolved {
            Some((_, ordinal)) => {
                // Legacy status names the zero-based per-image
                // patch index (src/app/inpaint.rs:768).
                let index = ordinal.saturating_sub(1);
                self.model.update(cx, |model, cx| {
                    model.set_status(format!("Inpaint {index} selected – overlays hidden."), cx);
                });
            }
            None if selected.is_none() && self.selected_entry.is_none() => {
                self.model.update(cx, |model, cx| {
                    model.set_status("Inpaint deselected – overlays shown.".to_string(), cx);
                });
            }
            None => {}
        }
    }

    /// Whether overlay text is shown over the pages.
    pub(crate) fn show_overlay_text(&self) -> bool {
        self.show_overlay_text
    }

    /// Flip overlay-text visibility. The command handler owns
    /// the policy check and the notify.
    pub(crate) fn toggle_overlay_text(&mut self) {
        self.show_overlay_text = !self.show_overlay_text;
    }

    /// Whether applied inpaint layers are shown over the pages.
    pub(crate) fn show_inpaint_layer(&self) -> bool {
        self.show_inpaint_layer
    }

    /// Apply a panel-side patch delete to the retained
    /// pixels (issue #255): drop the PageCache layer covering
    /// exactly these bounds (no-op when the patch had no
    /// cached pixels) and forget the matching retained save
    /// file (no-op for patches created in session, which have
    /// no file yet). The model patch itself was removed by
    /// the panel before this event, so the dirty flag is
    /// already set; this only cleans the derived pixels and
    /// reports the legacy status line.
    fn on_inpaint_patch_deleted(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
        cx: &mut Context<Self>,
    ) {
        let page_list = self.viewer_panel.read(cx).page_list().clone();
        let cache = page_list.read(cx).cache().clone();
        cache.update(cx, |cache, cx| {
            cache.remove_inpaint_layer_by_bounds(image_id, bounds, cx);
        });
        self.model.update(cx, |model, cx| {
            model.forget_retained_inpaint_file(image_id, bounds);
            model.set_status("Deleted inpaint patch.", cx);
        });
        cx.notify();
    }

    /// Delete the selected patch from the floating viewer toolbar
    /// (LY-02): the Layers panel owns the stable-id delete path
    /// (model removal, selection clear, PatchDeleted with the
    /// captured page/bounds), so the canvas button runs the same
    /// operation as the row's Delete.
    pub(crate) fn delete_inpaint_patch(&mut self, id: InpaintId, cx: &mut Context<Self>) {
        self.layers_panel
            .update(cx, |panel, cx| panel.delete_patch(id, cx));
    }

    /// Run the selected patch's Repaint from the floating viewer
    /// toolbar (LY-02): the panel's can_repaint gate and
    /// RepaintRequested event keep one intent path for row and
    /// canvas.
    pub(crate) fn repaint_patch_from_canvas(&mut self, id: InpaintId, cx: &mut Context<Self>) {
        self.layers_panel
            .update(cx, |panel, cx| panel.request_repaint(id, cx));
    }

    /// The current main-area presentation mode.
    pub(crate) fn view_mode(&self) -> EditorViewMode {
        self.view_mode
    }

    /// Set the presentation mode; returns whether it changed.
    pub(crate) fn set_view_mode(&mut self, mode: EditorViewMode) -> bool {
        if self.view_mode == mode {
            return false;
        }
        self.view_mode = mode;
        true
    }

    /// The active manual tool mode, if any.
    pub(crate) fn manual_mode(&self) -> ManualToolMode {
        self.manual_mode
    }

    /// Push the editor's compare-relevant state into
    /// the Viewer panel (issue #144): stored mode, both
    /// layer toggles, and the manual flag, so the
    /// element panes and the mode pill render exactly
    /// what the commands and rail toggles hold. Called
    /// from every mutator that changes one of those
    /// fields (here and the command handlers), so the
    /// panel can never paint a stale variant. The
    /// panel notifies only on an actual config change.
    pub(crate) fn sync_viewer_compare(&self, cx: &mut App) {
        let config = CompareConfig {
            mode: self.view_mode,
            show_overlay_text: self.show_overlay_text,
            show_inpaint_layer: self.show_inpaint_layer,
            manual_active: self.manual_mode != ManualToolMode::None,
        };
        let viewer_panel = self.viewer_panel.clone();
        viewer_panel.update(cx, |panel, cx| panel.set_compare_config(config, cx));
    }

    /// Set overlay-text visibility from the rail toggle's new
    /// checked state. Notifies only on an actual change.
    pub(crate) fn set_show_overlay_text(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.show_overlay_text != shown {
            self.show_overlay_text = shown;
            self.sync_viewer_compare(cx);
            cx.notify();
        }
    }

    /// Set inpaint-layer visibility. The editor is the single
    /// owner (issue #255): the rail Toggle, the Layers panel
    /// header switch, and the menu command all land here, and
    /// one write fans out to the viewer compare config and the
    /// Layers panel mirror, so both switches always agree.
    pub(crate) fn set_show_inpaint_layer(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.show_inpaint_layer != shown {
            self.show_inpaint_layer = shown;
            self.sync_viewer_compare(cx);
            self.sync_show_inpaint_to_layers(cx);
            cx.notify();
        }
    }

    /// Mirror the viewer's PageCache into the Layers panel: row
    /// thumbnails resolve the runtime patch crop from the cache
    /// the viewer owns (LY-01). The panel observes it, so late
    /// layer commits, removals and autosave restores repaint the
    /// rows without a model event. Re-attaching the same cache
    /// is a no-op in the panel.
    fn attach_layers_page_cache(&self, cx: &mut App) {
        let cache = self.page_cache(cx);
        self.layers_panel
            .update(cx, |panel, cx| panel.attach_page_cache(cache, cx));
    }

    /// Push the editor-owned inpaint visibility into the Layers
    /// panel (the set_manual_snapshot pattern): the panel renders
    /// a mirror, never a second source of truth, so the rail and
    /// panel switches read the same value. Unchanged syncs are a
    /// no-op in the panel (no redundant frame).
    fn sync_show_inpaint_to_layers(&self, cx: &mut App) {
        let layers = self.layers_panel.clone();
        let shown = self.show_inpaint_layer;
        layers.update(cx, |panel, cx| panel.sync_show_inpaint(shown, cx));
    }

    /// Set the exclusive manual mode from the rail group
    /// (clicked mode, a switch, or None on exit). One funnel
    /// for every entry path (rail ToggleGroup, commands):
    /// first entry stashes the view mode and forces View,
    /// switching modes or exiting clears the accumulated
    /// manual selections (legacy handle_enter/handle_cancel),
    /// exiting restores the stashed view mode, and the
    /// viewer panel snapshot follows via
    /// sync_manual_to_viewer. Notifies once on change.
    pub(crate) fn set_manual_mode(&mut self, mode: ManualToolMode, cx: &mut Context<Self>) {
        if self.manual_mode == mode {
            return;
        }
        let previous = self.manual_mode;
        self.manual_mode = mode;
        if previous == ManualToolMode::None {
            self.manual_prev_view_mode = Some(self.view_mode);
            self.view_mode = EditorViewMode::View;
        }
        if previous != ManualToolMode::None {
            self.manual_selections.clear();
        }
        if mode == ManualToolMode::None {
            if let Some(stashed) = self.manual_prev_view_mode.take() {
                self.view_mode = stashed;
            }
        } else {
            // Entering manual mode clears the entry selection in
            // the viewer, Results, and Styling together (#259).
            self.set_selected_entry(None, cx);
        }
        self.sync_viewer_compare(cx);
        self.sync_manual_to_viewer(cx);
        cx.notify();
    }

    /// Enter a manual mode from a command. Delegates to
    /// set_manual_mode, the one funnel the rail path also
    /// uses: first entry stashes the view mode and forces
    /// View, switching clears selections and the entry
    /// selection. Notifies once on change.
    pub(crate) fn enter_manual_mode(&mut self, mode: ManualToolMode, cx: &mut Context<Self>) {
        if self.manual_mode == mode {
            return;
        }
        self.set_manual_mode(mode, cx);
    }

    /// Exit manual mode (legacy cancel semantics): clears
    /// the accumulated selections and restores the stashed
    /// view mode, through the set_manual_mode funnel.
    /// Notifies once on change.
    pub(crate) fn exit_manual_mode(&mut self, cx: &mut Context<Self>) {
        if self.manual_mode == ManualToolMode::None {
            return;
        }
        self.set_manual_mode(ManualToolMode::None, cx);
    }

    /// Accumulated manual selections in intake order
    /// (sorted by page/y/x, deduped - see
    /// append_manual_spans). The P6 manual run consumers
    /// read or drain these through the editor; the viewer
    /// only ever paints a snapshot of this list.
    #[cfg(test)]
    pub(crate) fn manual_selections(&self) -> &[ManualSpan] {
        &self.manual_selections
    }

    /// Append one completed marquee drag's spans (the
    /// subscribe_viewer_manual handler): intake mirrors
    /// legacy handle_selection - ignored outside a manual
    /// mode, out-of-range pages and sub-minimum rects
    /// drop, the list re-sorts by (page, y, x) and dedups
    /// exact repeats. Pushes the refreshed snapshot to
    /// the viewer panel and notifies once.
    fn append_manual_spans(&mut self, spans: Vec<ManualSpan>, cx: &mut Context<Self>) {
        if self.manual_mode == ManualToolMode::None {
            return;
        }
        let image_count = self.model.read(cx).project().image_count();
        let mut accepted: Vec<ManualSpan> = spans
            .into_iter()
            .filter(|span| span.page_index < image_count && !span.rect.is_too_small())
            .collect();
        if accepted.is_empty() {
            return;
        }
        self.manual_selections.append(&mut accepted);
        normalize_spans(&mut self.manual_selections);
        self.sync_manual_to_viewer(cx);
        cx.notify();
    }

    /// Clear the accumulated selections, staying in the
    /// manual mode (legacy ManualModeReset semantics). Reached
    /// by the manual banner's Reset (#407). The viewer panel
    /// snapshot follows; notifies once.
    pub(crate) fn clear_manual_selections(&mut self, cx: &mut Context<Self>) {
        if self.manual_selections.is_empty() {
            return;
        }
        self.manual_selections.clear();
        self.sync_manual_to_viewer(cx);
        cx.notify();
    }

    /// Drain the accumulated selections for the P6 manual
    /// run consumer (legacy handle_start takes them out of
    /// the tab before dispatching). The mode stays active,
    /// as after a legacy start. Notifies once when
    /// anything was taken.
    pub(crate) fn take_manual_selections(&mut self, cx: &mut Context<Self>) -> Vec<ManualSpan> {
        let taken = std::mem::take(&mut self.manual_selections);
        if !taken.is_empty() {
            self.sync_manual_to_viewer(cx);
            cx.notify();
        }
        taken
    }

    /// Push the editor-owned manual mode + selections to
    /// the viewer panel's render snapshot (the only write
    /// path into it). Called on every mode/selection
    /// change, never per frame.
    fn sync_manual_to_viewer(&self, cx: &mut Context<Self>) {
        let selections = Rc::new(self.manual_selections.clone());
        let mode = self.manual_mode;
        self.viewer_panel
            .update(cx, |panel, cx| panel.set_manual_snapshot(mode, selections, cx));
    }

    /// Start OCR, bound by the StartOcr action handler and the
    /// actions bar button (#130/#124). Since #250 this is real
    /// work: the editor submits the full legacy OCR chain (OCR,
    /// then the auto stages the settings enable) through the
    /// shell EngineDispatch with a submit-time settings snapshot
    /// and the injected producers. The run entities update the
    /// busy/progress/staleness UI through their observations.
    pub(crate) fn start_ocr(&mut self, cx: &mut Context<Self>) {
        if !self
            .command_policy(cx)
            .is_enabled(super::commands::ProjectCommand::StartOcr)
        {
            return;
        }
        self.start_pipeline_from_wiring(None, cx);
    }

    /// Stop OCR, bound like start_ocr (#250): a running OCR
    /// chain is cancelled pipeline-wide (the pipeline started
    /// every stage under this editor's owner), otherwise the
    /// standalone OCR run is cancelled directly.
    pub(crate) fn stop_ocr(&mut self, cx: &mut Context<Self>) {
        if !self
            .command_policy(cx)
            .is_enabled(super::commands::ProjectCommand::StopOcr)
        {
            return;
        }
        if self.pipeline_running(cx) {
            self.cancel_pipeline(cx);
            return;
        }
        let run = self.ocr_run.clone();
        run.update(cx, |run, cx| run.cancel(cx));
    }

    /// Run the pending manual selections (#250). Inpaint mode
    /// drains the accumulated marquee spans into the editor-owned
    /// InpaintRun over the shell wiring; Manual OCR has no
    /// run-entity seam yet (the #149 OcrRun plans whole pages),
    /// so that mode reports the unavailable build instead of
    /// pretending to start one.
    pub(crate) fn start_manual(
        &mut self,
        mode: ManualToolMode,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        match mode {
            ManualToolMode::Inpaint => {
                let Some(wiring) = self.engine_wiring.clone() else {
                    self.model.update(cx, |model, cx| {
                        model.set_status("Inpaint is not available in this build.", cx);
                    });
                    return None;
                };
                let snapshot = wiring.snapshot(cx);
                self.start_manual_inpaint(wiring.dispatch(), &snapshot, cx)
            }
            ManualToolMode::Ocr => {
                self.model.update(cx, |model, cx| {
                    model.set_status("Manual OCR is not available in this build.", cx);
                });
                None
            }
            ManualToolMode::None => None,
        }
    }

    /// Export the project as rasters (#250): pick a destination
    /// folder with the native dialog (a foreground task, the io.rs
    /// picker pattern), then start the editor-owned ExportRun over
    /// the current model and page cache. Cancelling reports
    /// "Export cancelled." on the status line, like legacy.
    pub(crate) fn export_project(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new().pick_folder().await;
            let Some(folder) = picked else {
                let _ = this.update(cx, |editor, cx| {
                    editor.model.update(cx, |model, cx| {
                        model.set_status("Export cancelled.", cx);
                    });
                });
                return;
            };
            let folder = folder.path().to_path_buf();
            let _ = this.update(cx, |editor, cx| {
                editor.start_export(folder, cx);
            });
        })
        .detach();
    }

    /// Start an export to `folder` on the editor-owned run
    /// (#250). Plan building (decode fallbacks, output naming,
    /// folder creation) is the #153 foreground seam; the run
    /// streams the raster work off-thread. Returns the run id, or
    /// None when the plan failed or a run is already in flight.
    pub(crate) fn start_export(
        &mut self,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let cache = self
            .viewer_panel
            .read(cx)
            .page_list()
            .read(cx)
            .cache()
            .clone();
        let plan = {
            let model = self.model.read(cx);
            let cache = cache.read(cx);
            build_export_plan(model.project(), cache, &folder)
        };
        match plan {
            Ok(plan) => {
                // Recorded before run.start: the Started event
                // reads it when the queued effect dispatches. An
                // empty plan fails immediately with the legacy
                // status-only "Nothing to export." line and has no
                // terminal folder wording, so it leaves the marker
                // unset and the failure stays dialog-free (#310).
                self.export_status_folder = (plan.total() > 0).then_some(folder);
                self.export_failed = 0;
                self.export_run.update(cx, |run, cx| run.start(plan, cx))
            }
            Err(message) => {
                self.export_status_folder = None;
                self.export_failed = 0;
                self.model
                    .update(cx, |model, cx| model.set_status(message, cx));
                None
            }
        }
    }

    /// Request the shell-owned Settings dialog (P3-06, #109). The
    /// dialog lives on the window's Root layer, which this editor
    /// cannot reach; emitting the command lets the shell open it at
    /// render-top with the title-bar Settings button as the restoring
    /// control (#264 - the rail button used to be a silent no-op).
    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.open_settings_on(None, cx);
    }

    /// Request the shell-owned Settings dialog on a named tab, or on
    /// its retained tab when `tab` is None. RES-03: the not-connected
    /// translate bar's gear passes Translation, matching the legacy
    /// `SettingsOpenTab(SettingsTab::Translation)` jump.
    pub(crate) fn open_settings_on(
        &mut self,
        tab: Option<SettingsTab>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(super::commands::ProjectCommandEvent::OpenSettingsRequested { tab });
    }

    /// Rail/bar snapshots for this frame (plan section 4.2:
    /// the editor is the narrow owner that derives them).
    /// Image presence and the status line come from the
    /// model; run-derived fields (bulk busy, OCR running,
    /// pipeline progress) come from the editor-owned run
    /// entities and the pipeline (issue #154); OCR availability
    /// comes from the build's feature matrix (#267).
    fn chrome_snapshots(&self, cx: &App) -> (ToolRailSnapshot, ActionsBarSnapshot) {
        let features = FeatureSet::current();
        let ocr_availability = availability(features, Subsystem::Ocr);
        let (has_images, mut status) = {
            let model = self.model.read(cx);
            (
                model.project().image_count() > 0,
                model.status().clone(),
            )
        };
        // A feature-off build names the first missing editor
        // subsystem in the otherwise empty status line as soon
        // as a project with pages is open; the Start button is
        // separately disabled with the OCR sentence as its
        // tooltip.
        if has_images && status.is_empty() {
            if let Some(message) = first_unavailable(features, &EDITOR_RUN_SUBSYSTEMS) {
                status = message.into();
            }
        }
        let mut actions = ActionsBarSnapshot::new(has_images, status);
        actions.ocr_availability = ocr_availability;
        actions.bulk_busy = self.bulk_busy(cx);
        actions.ocr_running = self.ocr_running(cx);
        actions.progress = self.pipeline_progress(cx);
        (
            ToolRailSnapshot::new(
                has_images,
                self.show_overlay_text,
                self.show_inpaint_layer,
                self.manual_mode,
            ),
            actions,
        )
    }

    /// Legacy bulk-busy predicate (any run that mutates
    /// entries, patches, or translations): gates whole-project
    /// bulk actions such as the Styling panel's Inpaint
    /// Background control.
    fn bulk_busy(&self, cx: &App) -> bool {
        self.pipeline_running(cx)
            || self.ocr_running(cx)
            || self.translate_running(cx)
            || self.segment_filtering(cx)
            || self.style_running(cx)
            || self.inpaint_running(cx)
            || self.export_running(cx)
    }

    /// The DockArea entity (drag, dock, zoom and dump/load
    /// operations live there).
    #[cfg(test)]
    pub(crate) fn dock_area(&self) -> &Entity<DockArea> {
        &self.dock_area
    }

    /// `(bare, opaque)` dock chrome frames drawn so far (ED-03).
    #[cfg(test)]
    pub(crate) fn dock_gutter_frames(&self) -> (usize, usize) {
        self.aurora_skin.gutter_frames()
    }

    /// The live Results panel entity (refreshed on restore).
    #[cfg(test)]
    pub(crate) fn results_panel(&self) -> &Entity<ResultsPanel> {
        &self.results_panel
    }

    /// The live Layers panel entity (refreshed on restore).
    #[cfg(test)]
    pub(crate) fn layers_panel(&self) -> &Entity<LayersPanel> {
        &self.layers_panel
    }

    /// The live Viewer panel entity (refreshed on restore).
    pub(crate) fn viewer_panel(&self) -> &Entity<ViewerPanel> {
        &self.viewer_panel
    }

    /// The live Styling panel entity (refreshed on restore).
    #[cfg(test)]
    pub(crate) fn styling_panel(&self) -> &Entity<StylingPanel> {
        &self.styling_panel
    }

    /// The last serialized DockAreaState snapshot (construction,
    /// last LayoutChanged, or last restore - whichever is newest).
    pub(crate) fn dock_state(&self) -> Option<&DockAreaState> {
        self.dock_state.as_ref()
    }

    /// Serialize the current Dock layout. Slot sizes come back
    /// resolved to the pixels the split is actually drawn at.
    pub(crate) fn dump_dock_state(&self, cx: &App) -> DockAreaState {
        self.dock_area.read(cx).dump(cx)
    }

    /// Restore a serialized layout into this editor, rebuilding
    /// every panel through the factories (bound to this
    /// editor's model) and refreshing the retained panel
    /// handles. Returns false - installing the default
    /// arrangement with the current panels - when the state
    /// carries a foreign schema version or fails to load.
    pub(crate) fn restore_dock_state(
        &mut self,
        state: DockAreaState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if state.version != Some(DOCK_SCHEMA_VERSION) {
            self.install_default(window, cx);
            return false;
        }
        let sink: CreatedPanelsRef = Rc::new(RefCell::new(CreatedPanels::default()));
        register_panel_factories(&self.model, &self.translation_session, &sink, cx);
        let mut loaded = false;
        self.dock_area.update(cx, |area, cx| {
            loaded = area.load(state, window, cx).is_ok();
        });
        if !loaded {
            self.install_default(window, cx);
            return false;
        }
        let created = take_created(&sink);
        if let Some(panel) = created.results {
            self.results_panel = panel;
        }
        if let Some(panel) = created.layers {
            self.layers_panel = panel;
        }
        if let Some(panel) = created.viewer {
            self.viewer_panel = panel;
        }
        if let Some(panel) = created.styling {
            self.styling_panel = panel;
        }
        // A load rebuilt the panels: re-point the selection
        // forwarding at the rebuilt Results panel; the later
        // sync_selected_to_panels re-binds the rebuilt viewer/
        // Results/Styling panels to the editor-owned selection.
        self._results_selection = subscribe_results_selection(&self.results_panel, cx);
        self._styling_event = subscribe_styling_event(&self.styling_panel, cx);
        // The rebuilt Layers panel starts at its legacy default;
        // re-attach the (possibly rebuilt) viewer cache, then
        // re-subscribe and mirror the editor-owned visibility so a
        // restored layout cannot disagree with the rail switch.
        self.attach_layers_page_cache(cx);
        self._layers_events = subscribe_layers_events(&self.layers_panel, cx);
        self.sync_show_inpaint_to_layers(cx);
        // The rebuilt viewer panel gets a fresh marquee
        // subscription and the current manual snapshot.
        self._viewer_manual_subscription = subscribe_viewer_manual(&self.viewer_panel, cx);
        self.sync_manual_to_viewer(cx);
        self._viewer_move_resize_subscription =
            subscribe_viewer_move_resize(&self.viewer_panel, cx);
        self._viewer_transform_subscription =
            subscribe_viewer_transform(&self.viewer_panel, cx);
        self.sync_selected_to_panels(cx);
        self._viewer_mode_request = subscribe_viewer_mode(&self.viewer_panel, cx);
        self._viewer_inline_edit =
            subscribe_viewer_inline_edit(&self.viewer_panel, window, cx);
        self.sync_viewer_compare(cx);
        self.dock_state = Some(self.dock_area.read(cx).dump(cx));
        true
    }

    /// Re-install the default three-pane arrangement with the
    /// current panel entities (schema-mismatch fallback).
    fn install_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        install_default_layout(
            &self.dock_area,
            &self.results_panel,
            &self.layers_panel,
            &self.viewer_panel,
            &self.styling_panel,
            window,
            cx,
        );
        self.dock_state = Some(self.dock_area.read(cx).dump(cx));
    }

    /// Bind layout persistence to the model's current `.mmtl`
    /// path. Only a real project file is persisted (a fresh or
    /// fake path has no layout); a path this Dock is not bound
    /// to yet queues its restore for the next render, because
    /// the observer callback carries no Window.
    fn sync_layout_binding(&mut self, cx: &mut Context<Self>) {
        let observed = self.model.read(cx).mmtl_path().map(Path::to_path_buf);
        if observed == self.observed_layout_path {
            return;
        }
        self.observed_layout_path = observed;
        let path = self
            .observed_layout_path
            .as_deref()
            .filter(|path| path.exists())
            .map(Path::to_path_buf);
        if path == self.layout_path {
            return;
        }
        self.layout_path = path.clone();
        self.pending_layout_restore = path;
        // A queued write belongs to the previous project; the
        // new binding supersedes it.
        self._layout_save_task = None;
    }

    /// Restore the layout persisted for the path bound since
    /// the last frame, before the Dock paints. A state whose
    /// schema version does not match falls back to the default
    /// arrangement inside restore_dock_state; a missing or
    /// corrupt file keeps the current (default) arrangement.
    fn apply_pending_layout_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.pending_layout_restore.take() else {
            return;
        };
        let Some(state) = self.dock_layouts.load(&path) else {
            return;
        };
        self.restoring_layout = true;
        self.restore_dock_state(state, window, cx);
        self.restoring_layout = false;
        // The load rewrote the live tree and re-dumped it; that
        // echo must not be written back or re-scheduled.
        self._layout_save_task = None;
    }

    /// Debounce the snapshot write: every LayoutChanged restarts
    /// the quiet period, and only the settled state reaches
    /// disk. The write itself runs on the background executor
    /// so a slow filesystem never blocks the frame.
    fn schedule_dock_layout_save(&mut self, cx: &mut Context<Self>) {
        if self.restoring_layout {
            return;
        }
        let Some(path) = self.layout_path.clone() else {
            return;
        };
        let Some(state) = self.dock_state().cloned() else {
            return;
        };
        let store = self.dock_layouts.clone();
        self._layout_save_task = Some(cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(DOCK_LAYOUT_SAVE_DEBOUNCE)
                .await;
            // Best-effort: a failed write keeps the previous
            // snapshot and must not interrupt editing.
            let _ = cx
                .background_spawn(async move { store.save(&path, &state) })
                .await;
        }));
    }
}

impl Focusable for ProjectEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle().clone()
    }
}

impl Render for ProjectEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A project's persisted layout is restored before the
        // Dock paints; the model observer only flags it because
        // it carries no Window.
        self.apply_pending_layout_restore(window, cx);
        // The Iced shell is a padded card grid (ui/src/shell/mod.rs:
        // 149-164): the tool rail is a fixed-width, full-height sibling
        // of the whole right side and the Start OCR row sits above the
        // viewer/styling grid. Both live here, around the Dock, so they
        // survive a closed/inactive Viewer tab; only the 4px outer frame
        // and the 6px card margins come from the editor root. The root
        // stays the ProjectEditor key-context region #124 binds Actions
        // on.
        let (rail_snapshot, bar_snapshot) = self.chrome_snapshots(cx);
        let rail = ToolRail::new(rail_snapshot)
            .on_toggle_overlay_text(cx.listener(|this, shown: &bool, _window, cx| {
                this.set_show_overlay_text(*shown, cx);
            }))
            .on_toggle_inpaint_layer(cx.listener(|this, shown: &bool, _window, cx| {
                this.set_show_inpaint_layer(*shown, cx);
            }))
            .on_manual_mode_change(cx.listener(|this, mode: &ManualToolMode, _window, cx| {
                this.set_manual_mode(*mode, cx);
            }))
            .on_open_settings(cx.listener(|this, _event, _window, cx| {
                this.open_settings(cx);
            }));
        let bar = ActionsBar::new(bar_snapshot)
            .on_start_ocr(cx.listener(|this, _event, _window, cx| {
                this.start_ocr(cx);
            }))
            .on_stop_ocr(cx.listener(|this, _event, _window, cx| {
                this.stop_ocr(cx);
            }))
            .on_open_settings(cx.listener(|this, _event, _window, cx| {
                this.open_settings(cx);
            }));
        // Translation failures (#297) and run state (#381): the
        // results panel cannot read the editor-owned run, so push
        // the retained per-entry failures, the bulk-busy gate and
        // the translating flag down before the dock paints it.
        // The panel renders the compact failed-count row and the
        // animated loading bar, and reports Retry failed back here.
        let translation_failures = self.translate_run.read(cx).failures().to_vec();
        let results_busy = self.bulk_busy(cx);
        let results_translating = self.translate_running(cx);
        let results_panel = self.results_panel.clone();
        results_panel.update(cx, |panel, cx| {
            panel.set_translation_failures(
                translation_failures,
                results_busy,
                results_translating,
                cx,
            );
        });
        // Styling inpaint control (#263): the panel cannot read
        // this entity during its own render, so push the default
        // backend, the bulk-busy gate, and the settings handle
        // down before the dock paints the panel.
        let styling_backend = self
            .engine_wiring
            .as_ref()
            .map(|wiring| wiring.settings().read(cx).settings().inpaint_backend)
            .unwrap_or_else(|| easyscanlate_settings::get(|s| s.inpaint_backend));
        let styling_busy = self.bulk_busy(cx);
        let styling_settings = self.engine_wiring.as_ref().map(|wiring| wiring.settings().clone());
        let styling_panel = self.styling_panel.clone();
        styling_panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(styling_backend, styling_busy, styling_settings);
        });
        // Layers Repaint (#293): mirror the same bulk-busy gate
        // so the selected row's action disables while any run is
        // in flight (the legacy enabled state).
        let layers_panel = self.layers_panel.clone();
        layers_panel.update(cx, |panel, _cx| {
            panel.set_bulk_busy(styling_busy);
        });
        // Manual banner (#407): the viewer panel cannot read the
        // editor-owned runs during its own render, so the same
        // bulk-busy gate is pushed down before the dock paints it.
        // The picker-gated gradient source (VW-12) rides the same
        // push so a restore or a stale event cannot leave the
        // canvas painting a pair for the wrong field.
        let gradient_source = self.gradient_handle_source(cx);
        let viewer_panel = self.viewer_panel.clone();
        viewer_panel.update(cx, |panel, cx| {
            panel.set_bulk_busy(styling_busy, cx);
            panel.set_gradient_handle_source(gradient_source, cx);
        });
        div()
            .debug_selector(|| EDITOR_SELECTOR.to_string())
            .track_focus(&self.focus_handle)
            .key_context(PROJECT_EDITOR_KEY_CONTEXT)
            .on_action(cx.listener(Self::on_action_save_project))
            .on_action(cx.listener(Self::on_action_open_project))
            .on_action(cx.listener(Self::on_action_start_ocr))
            .on_action(cx.listener(Self::on_action_stop_ocr))
            .on_action(cx.listener(Self::on_action_translate))
            .on_action(cx.listener(Self::on_action_retranslate_entry))
            .on_action(cx.listener(Self::on_action_toggle_overlay_text))
            .on_action(cx.listener(Self::on_action_toggle_inpaint_layer))
            .on_action(cx.listener(Self::on_action_set_view_mode))
            .on_action(cx.listener(Self::on_action_enter_manual_inpaint))
            .on_action(cx.listener(Self::on_action_enter_manual_ocr))
            .on_action(cx.listener(Self::on_action_manual_start))
            .on_action(cx.listener(Self::on_action_manual_cancel))
            .on_action(cx.listener(Self::on_action_reorder_entries))
            .on_action(cx.listener(Self::on_action_delete_entry))
            .on_action(cx.listener(Self::on_action_revert_transform))
            .on_action(cx.listener(Self::on_action_nudge_selection))
            .on_action(cx.listener(Self::on_action_export_project))
            .flex()
            .flex_1()
            .size_full()
            .p(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(super::panels::EDITOR_GAP))
                    .child(
                        // Iced OUTER_PADDING: the rail's inset matches the
                        // cards' 6px dock margins + the 4px root frame, so
                        // it starts at the actions row's top and runs to
                        // the card bottom (full height of the right side).
                        div()
                            .flex_none()
                            .h_full()
                            .pl(px(super::panels::EDITOR_CARD_MARGIN))
                            .pt(px(super::panels::EDITOR_CARD_MARGIN))
                            .pb(px(super::panels::EDITOR_CARD_MARGIN))
                            .child(rail),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .flex_none()
                                    .pt(px(super::panels::EDITOR_CARD_MARGIN))
                                    .pr(px(super::panels::EDITOR_CARD_MARGIN))
                                    .child(bar),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .mt(px(super::panels::EDITOR_CARD_MARGIN))
                                    .child(self.dock_area.clone().into_any_element()),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use easyscanlate_mmtl::InpaintImageData;
    use easyscanlate_model::{ModelEvent, Project};
    use gpui_kit::component::dock::{
        DockAreaState, DockPlacement, InsertTarget, PanelId, PanelState,
    };
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, RenderImage, TestAppContext,
        VisualTestContext, point, px, size,
    };

    use super::{
        DOCK_SCHEMA_VERSION, EDITOR_SELECTOR, LAYERS_PANEL_NAME, LAYERS_PANEL_SELECTOR,
        PATCH_HIGHLIGHT_SELECTOR, ProjectEditor, RESULTS_CARD_SELECTOR, RESULTS_PANEL_NAME,
        RESULTS_PANEL_SELECTOR, STYLING_PANEL_NAME, STYLING_PANEL_SELECTOR, VIEWER_EMPTY_SELECTOR,
        VIEWER_PANEL_NAME, VIEWER_PANEL_SELECTOR, ViewerPanelEvent,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::dock_layout::{DockLayoutStore, layout_file_in_root};
    use crate::features::project::dock_skin::EDITOR_GUTTER_SELECTOR;
    use crate::features::project::fake::populate_fake_project;
    use crate::features::project::io::{
        InpaintSavePayload, load_project_from_disk, save_project_to_disk,
    };
    use crate::features::project::model::ProjectModel;
    use crate::features::project::page_cache::PageInpaintLayer;
    use crate::features::project::panels::actions::{ACTIONS_BAR_SELECTOR, OCR_BUTTON_SELECTOR};
    use crate::features::project::panels::layers::{
        LAYERS_VISIBILITY_SELECTOR, layer_delete_selector, layer_repaint_selector,
        layer_row_selector,
    };
    use crate::features::project::panels::styling::STYLING_CARD_SELECTOR;
    use crate::features::project::runs::export::ExportPageResult;
    use crate::features::project::toolbar::{
        ManualToolMode, TOOL_RAIL_INPAINT_LAYER_SELECTOR, TOOL_RAIL_MANUAL_GROUP_SELECTOR,
        TOOL_RAIL_MANUAL_OCR_SELECTOR, TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR, TOOL_RAIL_SELECTOR,
        TOOL_RAIL_SETTINGS_SELECTOR, TOOL_RAIL_WIDTH,
    };
    use crate::features::project::viewer::PageView;
    use crate::features::project::viewer::manual_banner::{
        MANUAL_BANNER_CANCEL_SELECTOR, MANUAL_BANNER_RESET_SELECTOR, MANUAL_BANNER_SELECTOR,
        MANUAL_BANNER_START_SELECTOR, MANUAL_BANNER_WIDTH,
    };
    use crate::features::project::viewer::mode_pill::MODE_PILL_SELECTOR;
    use crate::features::project::viewer::toolbar::{
        PATCH_TOOLBAR_DELETE_SELECTOR, PATCH_TOOLBAR_REPAINT_SELECTOR, PATCH_TOOLBAR_SELECTOR,
    };

    /// Leaf panel names of a serialized DockAreaState in
    /// traversal order (stack/tab containers have no leaf name
    /// in the four-name filter).
    fn panel_names(state: &DockAreaState) -> Vec<String> {
        fn walk(panel: &PanelState, out: &mut Vec<String>) {
            if [
                RESULTS_PANEL_NAME,
                LAYERS_PANEL_NAME,
                VIEWER_PANEL_NAME,
                STYLING_PANEL_NAME,
            ]
            .contains(&panel.panel_name.as_str())
            {
                out.push(panel.panel_name.clone());
            }
            for child in &panel.children {
                walk(child, out);
            }
        }
        let mut names = Vec::new();
        walk(&state.center, &mut names);
        for dock in [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
        {
            walk(dock.panel(), &mut names);
        }
        names
    }

    fn default_names() -> Vec<String> {
        vec![
            RESULTS_PANEL_NAME.to_string(),
            LAYERS_PANEL_NAME.to_string(),
            VIEWER_PANEL_NAME.to_string(),
            STYLING_PANEL_NAME.to_string(),
        ]
    }

    fn fake_model(cx: &mut TestAppContext) -> Entity<ProjectModel> {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            populate_fake_project(model, cx);
        });
        model
    }

    /// Serial number so parallel tests never share scratch dirs.
    static LAYERS_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Unique scratch dir per #255 layers test, removed best-effort
    /// by the caller.
    fn layers_temp_dir(tag: &str) -> PathBuf {
        let n = LAYERS_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-editor-layers-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Serial number so the Dock-layout persistence test never
    /// shares a scratch dir with another test.
    static LAYOUT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Unique scratch dir for the Dock-layout persistence test,
    /// removed best-effort by the caller.
    fn layout_temp_dir(tag: &str) -> PathBuf {
        let n = LAYOUT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-editor-layout-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// The tab drag that moves Results into the Viewer group
    /// (the edit a real tab drop applies), so the persisted
    /// layout differs from the default order.
    fn redock_results_beside_viewer(editor: &Entity<ProjectEditor>, vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| {
            let (results_id, viewer_node) = editor.update(cx, |editor, cx| {
                let results_id = PanelId::from(editor.results_panel().entity_id());
                let viewer_id = PanelId::from(editor.viewer_panel().entity_id());
                let area = editor.dock_area().read(cx);
                let tree = area.layout(DockPlacement::Center).expect("center tree");
                (results_id, tree.find_panel_node(viewer_id).expect("viewer node"))
            });
            editor.update(cx, |editor, cx| {
                editor.dock_area().update(cx, |area, cx| {
                    area.move_panel(
                        results_id,
                        InsertTarget::Tabs {
                            node: viewer_node,
                            ix: None,
                            activate: true,
                        },
                        window,
                        cx,
                    );
                });
            });
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    /// Leak a runtime selector for debug_bounds, which needs a
    /// 'static key (the Layers panel tests' precedent: test-only,
    /// bounded by the rows each test creates).
    fn static_selector(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    /// Poll a completed task (open_window hands the view back
    /// through one; the error-service fixture's pattern).
    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => {
                panic!("the task has not finished; run the executor first")
            }
        }
    }

    fn assert_all_panels_drawn(cx: &mut VisualTestContext) {
        for selector in [
            EDITOR_SELECTOR,
            RESULTS_PANEL_SELECTOR,
            LAYERS_PANEL_SELECTOR,
            VIEWER_PANEL_SELECTOR,
            STYLING_PANEL_SELECTOR,
        ] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{selector} has positive size: {bounds:?}"
            );
        }
    }

    /// Acceptance: the fake project opens into the three-pane
    /// Dock layout - editor and all four panels
    /// draw, every panel is bound to the fake model, and the
    /// serialized layout lists the panels in default order.
    #[gpui_kit::test]
    fn fake_project_opens_into_three_pane_dock(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        assert_all_panels_drawn(cx);

        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.model().entity_id(), model.entity_id());
            let model_id = model.entity_id();
            assert_eq!(
                editor.results_panel().read(cx).model().entity_id(),
                model_id
            );
            assert_eq!(editor.layers_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(editor.viewer_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(
                editor.styling_panel().read(cx).model().entity_id(),
                model_id
            );
            let cached = editor.dock_state().expect("state cached at construction");
            assert_eq!(cached.version, Some(DOCK_SCHEMA_VERSION));
        });

        let state = editor.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        assert_eq!(panel_names(&state), default_names());
    }

    /// Acceptance: the default arrangement matches the legacy
    /// ratios at 1024x600. Width shares are measured between
    /// the drawn panels (left column vs right side, Viewer vs
    /// Styling) so divider/padding pixels cannot skew them;
    /// exact slot pixels are pinned by the pure layout tests.
    #[gpui_kit::test]
    fn default_arrangement_matches_ratios_at_1024x600(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (_editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        cx.simulate_resize(size(px(1024.), px(600.)));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // Results and Layers are measured by their cards: the panel
        // selector now names the slot gutter edge, and the share is
        // about the drawn cards (the 6px inset cancels on both sides).
        let results = cx
            .debug_bounds(RESULTS_CARD_SELECTOR)
            .expect("results drawn");
        let layers = cx.debug_bounds(LAYERS_PANEL_SELECTOR).expect("layers drawn");
        let viewer = cx.debug_bounds(VIEWER_PANEL_SELECTOR).expect("viewer drawn");
        let styling = cx.debug_bounds(STYLING_PANEL_SELECTOR).expect("styling drawn");

        let results_w = f32::from(results.size.width);
        let viewer_w = f32::from(viewer.size.width);
        let styling_w = f32::from(styling.size.width);
        let results_h = f32::from(results.size.height);
        let layers_h = f32::from(layers.size.height);

        // Column order: left column, then Viewer, then Styling.
        assert!(f32::from(results.origin.x) < f32::from(viewer.origin.x));
        assert!(f32::from(viewer.origin.x) < f32::from(styling.origin.x));
        assert!(
            (f32::from(layers.origin.x) - f32::from(results.origin.x)).abs() < 2.0,
            "layers sits in the results column"
        );
        assert!(f32::from(layers.origin.y) > f32::from(results.origin.y));

        let left_share = results_w / (results_w + viewer_w + styling_w);
        assert!(
            (left_share - 0.30).abs() < 0.02,
            "left column share is 0.30, got {left_share}"
        );
        let viewer_share = viewer_w / (viewer_w + styling_w);
        assert!(
            (viewer_share - 0.55).abs() < 0.02,
            "viewer share of right side is 0.55, got {viewer_share}"
        );
        let results_share = results_h / (results_h + layers_h);
        assert!(
            (results_share - 0.70).abs() < 0.04,
            "results share of left column is 0.70, got {results_share}"
        );
    }

    /// Acceptance (ED-01): the tool rail and Start OCR row are Dock
    /// siblings, not Viewer-panel children (Iced shell/mod.rs:149-164).
    /// The rail is the fixed 36px lane at the Iced OUTER_PADDING inset,
    /// full height of the right side: it starts level with the actions
    /// row and ends at the card bottom. The actions row spans the
    /// viewer+styling region, the Results and Styling cards start on the
    /// same card row as the Viewer card (no panel-local actions inset),
    /// and both chrome strips stay mounted while the Viewer tab is
    /// inactive.
    #[gpui_kit::test]
    fn editor_chrome_is_a_full_height_dock_sibling(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        cx.simulate_resize(size(px(1024.), px(600.)));
        redraw(cx);
        redraw(cx);

        let editor_bounds = cx.debug_bounds(EDITOR_SELECTOR).expect("editor drawn");
        let rail = cx.debug_bounds(TOOL_RAIL_SELECTOR).expect("rail drawn");
        let actions = cx
            .debug_bounds(ACTIONS_BAR_SELECTOR)
            .expect("actions bar drawn");
        let viewer = cx.debug_bounds(VIEWER_PANEL_SELECTOR).expect("viewer drawn");
        let results = cx
            .debug_bounds(RESULTS_PANEL_SELECTOR)
            .expect("results drawn");
        let results_card = cx
            .debug_bounds(RESULTS_CARD_SELECTOR)
            .expect("results card drawn");
        let styling = cx
            .debug_bounds(STYLING_PANEL_SELECTOR)
            .expect("styling drawn");
        let styling_card = cx
            .debug_bounds(STYLING_CARD_SELECTOR)
            .expect("styling card drawn");

        let top = |b: &gpui_kit::Bounds<gpui_kit::Pixels>| f32::from(b.origin.y);
        let bottom = |b: &gpui_kit::Bounds<gpui_kit::Pixels>| {
            f32::from(b.origin.y) + f32::from(b.size.height)
        };
        let left = |b: &gpui_kit::Bounds<gpui_kit::Pixels>| f32::from(b.origin.x);
        let right = |b: &gpui_kit::Bounds<gpui_kit::Pixels>| {
            f32::from(b.origin.x) + f32::from(b.size.width)
        };

        // The rail is the fixed 36px lane and the full height of the
        // right side: level with the actions row's top, ending at the
        // cards' bottom edge (Iced OUTER_PADDING 10 both ways).
        assert!(
            (f32::from(rail.size.width) - TOOL_RAIL_WIDTH).abs() < 0.5,
            "rail keeps the fixed Iced width, got {:?}",
            rail.size.width
        );
        assert!(
            (top(&rail) - top(&actions)).abs() < 1.0,
            "rail starts level with the actions row: rail {rail:?}, actions {actions:?}"
        );
        assert!(
            (bottom(&rail) - (bottom(&editor_bounds) - 10.0)).abs() < 1.0,
            "rail runs to the card bottom: rail {rail:?}, editor {editor_bounds:?}"
        );
        // The rail is no longer inside the Viewer panel's slot; the
        // page card uses the whole 55% column.
        assert!(
            right(&rail) <= left(&viewer) + 0.5,
            "rail sits left of the Viewer slot: rail {rail:?}, viewer {viewer:?}"
        );
        // The actions row spans viewer+styling (Iced: above the grid,
        // not above the centre card only).
        assert!(
            left(&actions) <= left(&viewer) + 0.5,
            "actions row starts at the Viewer slot: actions {actions:?}, viewer {viewer:?}"
        );
        assert!(
            (right(&styling) - right(&actions) - 6.0).abs() < 1.0,
            "actions row spans the Styling card (to its 6px dock margin): actions {actions:?}, styling {styling:?}"
        );
        assert!(
            bottom(&actions) <= top(&viewer) + 0.5,
            "actions row sits above the viewer grid: actions {actions:?}, viewer {viewer:?}"
        );
        // Results and Styling start on the shared card row: only the
        // 6px dock margin above each card, no panel-local actions inset
        // (ED-02). Iced's left column starts at the 10px outer padding
        // and its panel bodies are symmetric with the right side.
        assert!(
            (top(&results_card) - top(&results) - 6.0).abs() < 1.0,
            "results card sits at its dock margin: card {results_card:?}, panel {results:?}"
        );
        assert!(
            (top(&results_card) - (top(&viewer) + 6.0)).abs() < 1.0,
            "results card shares the viewer card row: card {results_card:?}, viewer {viewer:?}"
        );
        assert!(
            (top(&results_card) - top(&styling_card)).abs() < 1.0,
            "results and styling cards share the top row: results {results_card:?}, styling {styling_card:?}"
        );
        assert!(
            (left(&results_card) - left(&results) - 6.0).abs() < 1.0,
            "results card keeps the symmetric 6px side inset: card {results_card:?}, panel {results:?}"
        );
        assert!(
            (top(&styling_card) - top(&styling) - 6.0).abs() < 1.0,
            "styling card sits at its dock margin: card {styling_card:?}, panel {styling:?}"
        );
        assert!(
            (top(&styling_card) - (top(&viewer) + 6.0)).abs() < 1.0,
            "styling card shares the viewer card row: card {styling_card:?}, viewer {viewer:?}"
        );

        // Inactive Viewer tab: the chrome stays (the panel no longer
        // owns it). Moving Results into the Viewer group activates
        // Results and leaves Viewer undrawn.
        cx.update(|window, cx| {
            let (results_id, viewer_node) = editor.update(cx, |editor, cx| {
                let results_id = PanelId::from(editor.results_panel().entity_id());
                let viewer_id = PanelId::from(editor.viewer_panel().entity_id());
                let area = editor.dock_area().read(cx);
                let tree = area.layout(DockPlacement::Center).expect("center tree");
                let node = tree.find_panel_node(viewer_id).expect("viewer node");
                (results_id, node)
            });
            editor.update(cx, |editor, cx| {
                editor.dock_area().update(cx, |area, cx| {
                    area.move_panel(
                        results_id,
                        InsertTarget::Tabs {
                            node: viewer_node,
                            ix: None,
                            activate: true,
                        },
                        window,
                        cx,
                    );
                });
            });
        });
        cx.run_until_parked();
        redraw(cx);
        assert!(
            cx.debug_bounds(VIEWER_PANEL_SELECTOR).is_none(),
            "Viewer is an inactive tab"
        );
        let rail_after = cx
            .debug_bounds(TOOL_RAIL_SELECTOR)
            .expect("rail survives an inactive Viewer tab");
        let actions_after = cx
            .debug_bounds(ACTIONS_BAR_SELECTOR)
            .expect("actions row survives an inactive Viewer tab");
        assert_eq!(
            (f32::from(rail_after.origin.x), f32::from(rail_after.origin.y)),
            (f32::from(rail.origin.x), f32::from(rail.origin.y))
        );
        assert_eq!(
            f32::from(rail_after.size.height),
            f32::from(rail.size.height)
        );
        assert_eq!(
            f32::from(actions_after.size.width),
            f32::from(actions.size.width)
        );
    }

    /// Acceptance (ED-06, #379): the empty page card keeps the Iced
    /// call to action ("No images loaded. Click \"Open Images\" to
    /// pick some.", ui/src/main_area/view.rs:12-18) instead of the
    /// port's bare "No pages yet.", and the first image replaces the
    /// copy with the viewer element (Iced draws neither the pill nor
    /// the page chrome while empty).
    #[gpui_kit::test]
    fn viewer_empty_state_keeps_the_legacy_call_to_action(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (_editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        let card = vcx
            .debug_bounds(VIEWER_PANEL_SELECTOR)
            .expect("viewer drawn");
        let empty = vcx
            .debug_bounds(VIEWER_EMPTY_SELECTOR)
            .expect("no images: the legacy copy draws");
        assert!(
            f32::from(empty.top()) >= f32::from(card.top()) - 0.5
                && f32::from(empty.left()) >= f32::from(card.left()) - 0.5,
            "the copy sits inside the page card: {empty:?} vs {card:?}"
        );
        assert!(
            vcx.debug_bounds(MODE_PILL_SELECTOR).is_none(),
            "no pages: the legacy empty state shows no mode pill"
        );

        model.update(vcx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        vcx.run_until_parked();
        redraw(&mut vcx);

        assert!(
            vcx.debug_bounds(VIEWER_EMPTY_SELECTOR).is_none(),
            "the first page takes the empty copy out"
        );
        assert!(
            vcx.debug_bounds(MODE_PILL_SELECTOR).is_some(),
            "with pages the mode pill returns"
        );
    }

    /// Acceptance (ED-03): the dock's chrome frames paint no background,
    /// so the window aurora shows through the 12px gutters between the
    /// floating cards (Iced GAP/OUTER_PADDING over the backdrop,
    /// ui/src/layout.rs:25-31; ui/src/shell/mod.rs:174-178). The kit skin
    /// fills every split frame with `theme.tab_bar` and every tab-group
    /// frame with `theme.background` - both the opaque aurora base - so
    /// the editor skin clears both and the cards' 6px margins remain the
    /// only gutter chrome.
    #[gpui_kit::test]
    fn editor_dock_gutters_are_bare_over_the_aurora(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        cx.simulate_resize(size(px(1024.), px(600.)));
        redraw(cx);
        redraw(cx);

        // Both chrome layers the kit skin paints came out bare: the two
        // split frames (the outer row and the left Results/Layers stack)
        // and the four tab-group slot frames. No frame keeps the fill.
        let (bare, opaque) = editor.read_with(cx, |editor, _| editor.dock_gutter_frames());
        assert_eq!(opaque, 0, "no dock chrome frame keeps its opaque fill");
        assert!(
            bare >= 6,
            "both split frames and all four slot frames are bare, got {bare}"
        );

        // A bare tab-group frame spans a whole panel slot, so the panel's
        // 6px card margin is the only thing between the frame and the
        // card - the gutter the aurora shows through.
        let gutter = cx
            .debug_bounds(EDITOR_GUTTER_SELECTOR)
            .expect("the bare tab-group frame is drawn");
        let mut slots = Vec::new();
        for selector in [
            RESULTS_PANEL_SELECTOR,
            LAYERS_PANEL_SELECTOR,
            VIEWER_PANEL_SELECTOR,
            STYLING_PANEL_SELECTOR,
        ] {
            if let Some(bounds) = cx.debug_bounds(selector) {
                slots.push((selector, bounds));
            }
        }
        let spans_slot = slots.iter().any(|(_, slot)| {
            (f32::from(slot.origin.x) - f32::from(gutter.origin.x)).abs() < 0.5
                && (f32::from(slot.origin.y) - f32::from(gutter.origin.y)).abs() < 0.5
                && (f32::from(slot.size.width) - f32::from(gutter.size.width)).abs() < 0.5
                && (f32::from(slot.size.height) - f32::from(gutter.size.height)).abs() < 0.5
        });
        assert!(
            spans_slot,
            "the bare frame spans one dock slot: frame {gutter:?}, slots {slots:?}"
        );
    }

    /// Acceptance: Dock persistence. The serialized state
    /// round-trips through serde_json, a second editor opens
    /// restored from it (panels rebuilt by the factories,
    /// bound to the same model), and dumps back the same
    /// panel arrangement.
    #[gpui_kit::test]
    fn dock_persistence_roundtrips_through_serialized_state(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let state = editor.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        let json = serde_json::to_string_pretty(&state).expect("state serializes");
        let parsed: DockAreaState =
            serde_json::from_str(&json).expect("serialized state parses back");
        assert_eq!(parsed.version, Some(DOCK_SCHEMA_VERSION));
        assert_eq!(panel_names(&parsed), default_names());
        assert_eq!(panel_names(&parsed), panel_names(&state));

        let (restored, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::with_saved_dock_state(window, model.clone(), parsed, cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        assert_all_panels_drawn(cx);

        let state2 = restored.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        assert_eq!(panel_names(&state2), default_names());
        restored.read_with(cx, |editor, cx| {
            let model_id = model.entity_id();
            assert_eq!(editor.results_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(editor.viewer_panel().read(cx).model().entity_id(), model_id);
        });
    }

    /// Panels can be re-docked: moving Results into the
    /// Viewer tab group (the edit a tab drag applies) puts
    /// both panels in one group with Results active, the
    /// moved layout serializes in that shape, and restoring
    /// it rebuilds fresh panel entities bound to the same
    /// model. A foreign schema version is refused and falls
    /// back to the default arrangement.
    #[gpui_kit::test]
    fn panels_can_be_redocked_and_restored(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (editor, cx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let original_results = editor.read_with(cx, |e, _cx| e.results_panel().entity_id());

        // Move Results beside Viewer (same move_panel edit
        // the Dock applies on a tab drop).
        cx.update(|window, cx| {
            let (results_id, viewer_node) = editor.update(cx, |editor, cx| {
                let results_id = PanelId::from(editor.results_panel().entity_id());
                let viewer_id = PanelId::from(editor.viewer_panel().entity_id());
                let area = editor.dock_area().read(cx);
                let tree = area.layout(DockPlacement::Center).expect("center tree");
                let node = tree.find_panel_node(viewer_id).expect("viewer node");
                (results_id, node)
            });
            editor.update(cx, |editor, cx| {
                editor.dock_area().update(cx, |area, cx| {
                    area.move_panel(
                        results_id,
                        InsertTarget::Tabs {
                            node: viewer_node,
                            ix: None,
                            activate: true,
                        },
                        window,
                        cx,
                    );
                });
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // One group now holds both; Results (activated) draws,
        // Viewer (inactive tab) does not.
        editor.read_with(cx, |e, cx| {
            let area = e.dock_area().read(cx);
            let tree = area.layout(DockPlacement::Center).expect("center tree");
            let results_node = tree
                .find_panel_node(PanelId::from(e.results_panel().entity_id()))
                .expect("results node");
            let viewer_node = tree
                .find_panel_node(PanelId::from(e.viewer_panel().entity_id()))
                .expect("viewer node");
            assert_eq!(results_node, viewer_node, "results re-docked beside viewer");
        });
        assert!(cx.debug_bounds(RESULTS_PANEL_SELECTOR).is_some());
        assert!(cx.debug_bounds(VIEWER_PANEL_SELECTOR).is_none());

        let moved_state = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        assert_eq!(
            panel_names(&moved_state),
            vec![
                LAYERS_PANEL_NAME.to_string(),
                VIEWER_PANEL_NAME.to_string(),
                RESULTS_PANEL_NAME.to_string(),
                STYLING_PANEL_NAME.to_string(),
            ]
        );

        // Restore the moved layout: factories rebuild panels
        // (new entities, same model) in the moved arrangement.
        let restored = cx.update(|window, cx| {
            editor.update(cx, |e, cx| e.restore_dock_state(moved_state, window, cx))
        });
        assert!(restored);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let rebuilt_results = editor.read_with(cx, |e, cx| {
            assert_eq!(
                e.results_panel().read(cx).model().entity_id(),
                model.entity_id()
            );
            e.results_panel().entity_id()
        });
        assert_ne!(
            rebuilt_results, original_results,
            "restore rebuilds the panel through its factory"
        );
        editor.read_with(cx, |e, cx| {
            let area = e.dock_area().read(cx);
            let tree = area.layout(DockPlacement::Center).expect("center tree");
            let results_node = tree
                .find_panel_node(PanelId::from(e.results_panel().entity_id()))
                .expect("results node");
            let viewer_node = tree
                .find_panel_node(PanelId::from(e.viewer_panel().entity_id()))
                .expect("viewer node");
            assert_eq!(results_node, viewer_node, "restored layout keeps the group");
        });

        // Foreign schema version: refused, default arrangement back.
        let mut foreign = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        foreign.version = Some(DOCK_SCHEMA_VERSION + 99);
        let restored = cx.update(|window, cx| {
            editor.update(cx, |e, cx| e.restore_dock_state(foreign, window, cx))
        });
        assert!(!restored);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_all_panels_drawn(cx);
        let state = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        assert_eq!(panel_names(&state), default_names());
    }

    /// Acceptance (#299): a moved panel layout is debounced to
    /// a per-project file under the layout store, reopening the
    /// same project restores it, and a snapshot from another
    /// schema version falls back to the default arrangement.
    #[gpui_kit::test]
    fn dock_layout_persists_and_restores_per_project(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = layout_temp_dir("roundtrip");
        let store_root = dir.join("layouts");
        let project = dir.join("chapter.mmtl");
        std::fs::write(&project, b"fixture").expect("project fixture");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        editor.update(vcx, |editor, _cx| {
            editor.dock_layouts = DockLayoutStore::in_root(store_root.clone());
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        // Finishing an open (the model records the .mmtl path)
        // binds persistence without changing the default layout.
        model.update(vcx, |model, cx| model.mark_saved(project.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        redock_results_beside_viewer(&editor, vcx);

        // The move's LayoutChanged starts the debounce: no file
        // until the quiet period passes, then the settled
        // snapshot lands.
        let file = layout_file_in_root(&store_root, &project);
        assert!(
            !file.exists(),
            "the snapshot is debounced, not written on the event"
        );
        vcx.executor().advance_clock(Duration::from_millis(600));
        vcx.run_until_parked();

        let saved: DockAreaState =
            serde_json::from_slice(&std::fs::read(&file).expect("snapshot written"))
                .expect("snapshot parses");
        assert_eq!(saved.version, Some(DOCK_SCHEMA_VERSION));
        let moved_names = vec![
            LAYERS_PANEL_NAME.to_string(),
            VIEWER_PANEL_NAME.to_string(),
            RESULTS_PANEL_NAME.to_string(),
            STYLING_PANEL_NAME.to_string(),
        ];
        assert_eq!(
            panel_names(&saved),
            moved_names,
            "the moved arrangement is what reached disk"
        );

        // Reopen: a fresh editor bound to the same project path
        // restores the saved arrangement.
        let reopened_model = cx.new(|_| ProjectModel::new(Project::new()));
        let (reopened, rcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, reopened_model.clone(), cx));
        reopened.update(rcx, |editor, _cx| {
            editor.dock_layouts = DockLayoutStore::in_root(store_root.clone());
        });
        reopened_model.update(rcx, |model, cx| model.mark_saved(project.clone(), cx));
        rcx.update(|window, cx| window.render_frame(cx));
        rcx.run_until_parked();
        reopened.read_with(rcx, |editor, cx| {
            assert_eq!(
                panel_names(&editor.dump_dock_state(cx)),
                moved_names,
                "the reopened editor restored the saved layout"
            );
        });

        // A snapshot from another schema version is refused:
        // the next open installs the default arrangement.
        let mut foreign = reopened.read_with(rcx, |editor, cx| editor.dump_dock_state(cx));
        foreign.version = Some(DOCK_SCHEMA_VERSION + 99);
        DockLayoutStore::in_root(store_root.clone())
            .save(&project, &foreign)
            .expect("seed foreign layout");

        let stale_model = cx.new(|_| ProjectModel::new(Project::new()));
        let (stale, scx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, stale_model.clone(), cx));
        stale.update(scx, |editor, _cx| {
            editor.dock_layouts = DockLayoutStore::in_root(store_root.clone());
        });
        stale_model.update(scx, |model, cx| model.mark_saved(project.clone(), cx));
        scx.update(|window, cx| window.render_frame(cx));
        scx.run_until_parked();
        stale.read_with(scx, |editor, cx| {
            assert_eq!(
                panel_names(&editor.dump_dock_state(cx)),
                default_names(),
                "a foreign schema version falls back to the default arrangement"
            );
        });

        let _ = std::fs::remove_dir_all(dir);
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        // Press 4px below the top edge instead of at the centre: at the
        // 1024x600 test window the Layers list is short enough to clip
        // its last row, so the element's centre can fall outside the
        // list's content mask while the visible top still presses
        // (LY-04's 6px slot rhythm moved the row down by one gap).
        let target = bounds.origin + point(px(f32::from(bounds.size.width) / 2.0), px(4.0));
        cx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    }

    /// Click the manual-OCR entry of the now-vertical rail group.
    fn click_manual_ocr(cx: &mut VisualTestContext) {
        click_selector(cx, TOOL_RAIL_MANUAL_OCR_SELECTOR);
    }

    fn redraw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }

    /// Acceptance (RES-03, #448): the Results panel's
    /// not-connected gear reaches the shell-bound command as an
    /// open-settings request naming the Translation tab.
    #[gpui_kit::test]
    fn results_gear_requests_settings_on_the_translation_tab(cx: &mut TestAppContext) {
        use crate::features::project::commands::ProjectCommandEvent;
        use crate::features::project::panels::results::ResultsPanelEvent;
        use crate::features::settings_ui::navigation::SettingsTab;

        struct CommandRecorder {
            events: Vec<ProjectCommandEvent>,
            _subscription: gpui_kit::Subscription,
        }

        impl CommandRecorder {
            fn new(editor: &Entity<ProjectEditor>, cx: &mut gpui_kit::Context<Self>) -> Self {
                let subscription =
                    cx.subscribe(editor, |this, _editor, event: &ProjectCommandEvent, _cx| {
                        this.events.push(event.clone());
                    });
                Self {
                    events: Vec::new(),
                    _subscription: subscription,
                }
            }
        }

        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, mut vcx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        redraw(vcx);
        let recorder = vcx.new(|cx| CommandRecorder::new(&editor, cx));
        let results = editor.read_with(vcx, |editor, _cx| editor.results_panel().clone());
        results.update(vcx, |_panel, cx| {
            cx.emit(ResultsPanelEvent::TranslationSettingsRequested);
        });
        vcx.run_until_parked();

        assert_eq!(
            recorder.read_with(vcx, |recorder, _cx| recorder.events.clone()),
            vec![ProjectCommandEvent::OpenSettingsRequested {
                tab: Some(SettingsTab::Translation),
            }]
        );
    }

    /// Acceptance (#130): the actions bar and tool rail mount
    /// around the dock in the real editor, every control
    /// draws, real clicks flip the editor-owned overlay and
    /// manual-mode state (enter, then exit on re-click), and
    /// the Start OCR / Settings dispatch runs
    /// without inventing run or dialog state.
    #[gpui_kit::test]
    fn actions_bar_and_tool_rail_render_and_dispatch(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        redraw(cx);

        for selector in [
            TOOL_RAIL_SELECTOR,
            TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR,
            TOOL_RAIL_MANUAL_GROUP_SELECTOR,
            TOOL_RAIL_SETTINGS_SELECTOR,
            ACTIONS_BAR_SELECTOR,
            OCR_BUTTON_SELECTOR,
        ] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{selector} has positive size: {bounds:?}"
            );
        }
        assert_all_panels_drawn(cx);

        // Legacy defaults on the fake project (one image):
        // both layers shown, no manual mode.
        editor.read_with(cx, |e, _cx| {
            assert!(e.show_overlay_text());
            assert!(e.show_inpaint_layer());
            assert_eq!(e.manual_mode(), ManualToolMode::None);
        });

        // Overlay toggle click flips editor state off.
        click_selector(cx, TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR);
        redraw(cx);
        editor.read_with(cx, |e, _cx| {
            assert!(!e.show_overlay_text(), "overlay toggle flips editor state");
        });

        // Manual OCR: first click enters, re-clicking the
        // checked group item exits back to None.
        click_manual_ocr(cx);
        redraw(cx);
        editor.read_with(cx, |e, _cx| {
            assert_eq!(e.manual_mode(), ManualToolMode::Ocr);
        });
        click_manual_ocr(cx);
        redraw(cx);
        editor.read_with(cx, |e, _cx| {
            assert_eq!(e.manual_mode(), ManualToolMode::None);
        });

        // Placeholder dispatch seams run cleanly and invent
        // no state: Settings (shell-owned dialog) and Start
        // OCR (run entities land separately).
        click_selector(cx, TOOL_RAIL_SETTINGS_SELECTOR);
        click_selector(cx, OCR_BUTTON_SELECTOR);
        redraw(cx);
        editor.read_with(cx, |e, _cx| {
            assert_eq!(e.manual_mode(), ManualToolMode::None);
            assert!(!e.show_overlay_text());
        });
    }
    /// Acceptance (#146): with the viewer panel
    /// focused, arrow keys nudge the selected
    /// entry's quad in image px (Shift = large
    /// step), Shift+F10/Escape round-trips focus to
    /// the viewer, and Delete removes the selection.
    #[gpui_kit::test]
    fn viewer_keyboard_nudges_deletes_and_restores_focus(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(crate::features::project::commands::bind_keys);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let entry_id = fake.entry_ids[0];
        editor.update(vcx, |editor, cx| {
            editor.set_selected_entry(Some((fake.image_id, entry_id)), cx);
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        // Focus the viewer panel through its own
        // retained handle (the Tab-stop region).
        let viewer_handle = editor.read_with(vcx, |editor, cx| {
            let panel = editor.viewer_panel().read(cx);
            <super::ViewerPanel as gpui_kit::Focusable>::focus_handle(panel, cx).clone()
        });
        vcx.update(|window, cx| viewer_handle.focus(window, cx));
        vcx.run_until_parked();

        let quad_of = |vcx: &mut VisualTestContext| {
            model.read_with(vcx, |model, _cx| {
                let project = model.project();
                project
                    .entry(entry_id)
                    .map(|entry| project.view_quad(entry).points)
            })
        };
        let before = quad_of(vcx).expect("entry exists");

        // Arrow down: +1 image px on y.
        vcx.simulate_keystrokes("down");
        vcx.run_until_parked();
        let after_down = quad_of(vcx).expect("entry still exists");
        assert_eq!(
            after_down.map(|p| p[1]),
            before.map(|p| p[1] + 1.0),
            "down nudges every point +1y: {before:?} -> {after_down:?}"
        );

        // Shift+right: +10 image px on x.
        vcx.simulate_keystrokes("shift-right");
        vcx.run_until_parked();
        let after_shift = quad_of(vcx).expect("entry still exists");
        assert_eq!(
            after_shift.map(|p| p[0]),
            after_down.map(|p| p[0] + 10.0),
            "shift-right nudges every point +10x"
        );
        assert!(vcx.update(|window, cx| viewer_handle.is_focused(window)));

        // Context-menu round trip: Shift+F10 opens,
        // Escape dismisses, focus returns to viewer.
        vcx.simulate_keystrokes("shift-f10");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        assert!(
            vcx.update(|window, cx| viewer_handle.is_focused(window)),
            "viewer focus restored after menu dismiss"
        );

        // Delete key: entry removed, selection cleared.
        vcx.simulate_keystrokes("delete");
        vcx.run_until_parked();
        assert!(
            model.read_with(vcx, |model, cx| model.project().entry(entry_id).is_none()),
            "delete key removes the selected entry"
        );
        assert_eq!(editor.read_with(vcx, |e, _cx| e.selected_entry()), None);
    }

    /// Acceptance (#307): Escape reaches the focused viewer's
    /// CancelDrag action only while a drag machine owns the
    /// gesture, and drops that drag without a model commit.
    /// Covers one drag from each machine - entry move, rotate
    /// transform, manual marquee: the live preview clears, the
    /// machine goes idle, and the release that follows commits
    /// nothing.
    #[gpui_kit::test]
    fn escape_cancels_viewer_drags_without_model_mutation(cx: &mut TestAppContext) {
        use gpui_kit::Bounds;

        use crate::features::project::viewer::interaction::move_resize::MoveResizeSeed;
        use crate::features::project::viewer::interaction::transform::TransformSeed;

        cx.update(init_app);
        cx.update(crate::features::project::commands::bind_keys);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        redraw(&mut vcx);

        let entry_id = fake.entry_ids[0];
        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        let viewer_handle = editor.read_with(vcx, |editor, cx| {
            <super::ViewerPanel as gpui_kit::Focusable>::focus_handle(
                editor.viewer_panel().read(cx),
                cx,
            )
            .clone()
        });
        vcx.update(|window, cx| viewer_handle.focus(window, cx));
        redraw(&mut vcx);

        let quad_before = model.read_with(vcx, |model, _cx| {
            let project = model.project();
            project.view_quad(project.entry(entry_id).expect("fake entry exists"))
        });
        // A 1:1 tile frame makes window points image points, so the
        // machines convert without depending on the dock geometry.
        let tile = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(900.0), px(1200.0)),
        };
        let press = point(px(100.0), px(100.0));
        let moved = point(px(140.0), px(130.0));
        let seed = MoveResizeSeed {
            page_index: 0,
            id: entry_id,
            quad: quad_before,
            tile_bounds: tile,
            source_width: 900.0,
        };
        let model_quad = |vcx: &mut VisualTestContext| {
            model.read_with(vcx, |model, _cx| {
                let project = model.project();
                project.view_quad(project.entry(entry_id).expect("entry survives"))
            })
        };

        // Entry move: the preview lives in the machine, Escape
        // drops it, and the release has nothing left to commit.
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |state, cx| {
                assert!(state.move_resize_mut().begin_move(seed, press, 1));
                assert!(state.move_resize_mut().update(moved, Modifiers::default()));
                assert_ne!(
                    state.move_resize().active().map(|active| active.current_quad()),
                    Some(quad_before),
                    "move drag previews before Escape"
                );
                cx.notify();
            });
        });
        redraw(&mut vcx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(
            viewer_state.read_with(vcx, |state, _cx| state.move_resize().active().is_none()),
            "Escape cancels the move drag"
        );
        assert!(
            vcx.update(|window, cx| viewer_handle.is_focused(window)),
            "the viewer keeps focus after cancelling"
        );
        vcx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(model_quad(&mut vcx), quad_before, "no move commit after Escape");

        // Rotate: same contract through the transform machine.
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |state, cx| {
                let transform_seed = TransformSeed {
                    page_index: 0,
                    id: entry_id,
                    quad: quad_before,
                    tile_bounds: tile,
                    source_width: 900.0,
                    gradient_box: None,
                };
                assert!(state.transform_mut().begin_rotate(transform_seed, press));
                assert!(state.transform_mut().update(moved, Modifiers::default()));
                assert!(
                    state.transform().active().is_some(),
                    "rotate drag previews before Escape"
                );
                cx.notify();
            });
        });
        redraw(&mut vcx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(
            viewer_state.read_with(vcx, |state, _cx| state.transform().active().is_none()),
            "Escape cancels the transform drag"
        );
        vcx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(model_quad(&mut vcx), quad_before, "no transform commit after Escape");

        // Manual marquee: Escape drops the rubber band without
        // producing a selection; the mode itself stays active.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| editor.enter_manual_mode(ManualToolMode::Ocr, cx));
        });
        redraw(&mut vcx);
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |state, cx| {
                assert!(state.manual_mut().begin(0, press, Modifiers::default()));
                assert!(state.manual_mut().update(moved, Modifiers::default()));
                assert!(
                    state.manual().active().is_some(),
                    "manual marquee previews before Escape"
                );
                cx.notify();
            });
        });
        redraw(&mut vcx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(
            viewer_state.read_with(vcx, |state, _cx| state.manual().active().is_none()),
            "Escape cancels the manual drag"
        );
        vcx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert!(
            editor
                .read_with(vcx, |editor, _cx| editor.manual_selections().to_vec())
                .is_empty(),
            "no manual selection after Escape"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_mode()),
            ManualToolMode::Ocr,
            "cancel drops the drag, not the manual mode"
        );
        assert!(!viewer_state.read_with(vcx, |state, _cx| state.drag_active()));
    }

    /// Acceptance (#143): viewer marquee completions
    /// accumulate into the editor-owned selection list
    /// (the single source of truth), cancel/reset clear
    /// it, and the viewer panel snapshot follows each
    /// change. Completions outside a manual mode are
    /// ignored, as in legacy handle_selection.
    #[gpui_kit::test]
    fn manual_selection_events_accumulate_and_cancel_clears(cx: &mut TestAppContext) {
        use crate::features::project::viewer::interaction::manual::ManualEvent;
        use crate::features::project::viewer::marquee::{ManualSpan, PageRect};

        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let span = ManualSpan {
            page_index: 0,
            rect: PageRect {
                x: 10.0,
                y: 10.0,
                width: 50.0,
                height: 50.0,
            },
        };
        let out_of_range = ManualSpan {
            page_index: 99,
            rect: span.rect,
        };

        // Before entering a manual mode a completion is
        // ignored (legacy handle_selection guard).
        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(ManualEvent::SelectionCompleted {
                    mode: ManualToolMode::Ocr,
                    spans: vec![span],
                });
            });
        });
        vcx.run_until_parked();
        assert!(
            editor
                .read_with(vcx, |editor, _cx| editor.manual_selections().to_vec())
                .is_empty(),
            "no mode: completion ignored"
        );

        // Enter manual OCR, then complete a drag carrying
        // a duplicate span and an out-of-range page: the
        // valid span lands once, the panel snapshot follows.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| {
                editor.enter_manual_mode(ManualToolMode::Ocr, cx);
            });
        });
        vcx.run_until_parked();
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(ManualEvent::SelectionCompleted {
                    mode: ManualToolMode::Ocr,
                    spans: vec![span, span, out_of_range],
                });
            });
        });
        vcx.run_until_parked();
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_selections().to_vec()),
            vec![span],
            "one deduped in-range span accumulated"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, cx| {
                editor.viewer_panel().read(cx).manual_selections.len()
            }),
            1,
            "panel snapshot follows the editor list"
        );

        // Reset clears the list but stays in the mode.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| editor.clear_manual_selections(cx));
        });
        vcx.run_until_parked();
        assert!(
            editor
                .read_with(vcx, |editor, _cx| editor.manual_selections().to_vec())
                .is_empty(),
            "reset clears selections"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, cx| {
                editor.viewer_panel().read(cx).manual_selections.len()
            }),
            0,
            "panel snapshot cleared too"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_mode()),
            ManualToolMode::Ocr,
            "reset stays in manual mode"
        );

        // Cancel (exit) clears everything and leaves the mode.
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(ManualEvent::SelectionCompleted {
                    mode: ManualToolMode::Ocr,
                    spans: vec![span],
                });
            });
        });
        vcx.run_until_parked();
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_selections().to_vec()),
            vec![span]
        );
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| editor.exit_manual_mode(cx));
        });
        vcx.run_until_parked();
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_mode()),
            ManualToolMode::None,
            "cancel exits the mode"
        );
        assert!(
            editor
                .read_with(vcx, |editor, _cx| editor.manual_selections().to_vec())
                .is_empty(),
            "cancel clears selections"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, cx| {
                editor.viewer_panel().read(cx).manual_selections.len()
            }),
            0,
            "panel snapshot cleared on cancel"
        );
    }

    /// Acceptance (VW-01 / #407): entering a manual mode
    /// replaces the View|Compare pill with the legacy 420px
    /// banner; Reset clears the pending spans without leaving
    /// the mode, and Cancel exits the mode and restores the
    /// pill.
    #[gpui_kit::test]
    fn manual_banner_replaces_pill_and_wires_reset_cancel(cx: &mut TestAppContext) {
        use crate::features::project::viewer::interaction::manual::ManualEvent;
        use crate::features::project::viewer::marquee::{ManualSpan, PageRect};

        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1280.), px(800.)));
        redraw(&mut vcx);

        // Idle: the View|Compare pill, no banner.
        assert!(
            vcx.debug_bounds(MODE_PILL_SELECTOR).is_some(),
            "idle viewer shows the mode pill"
        );
        assert!(
            vcx.debug_bounds(MANUAL_BANNER_SELECTOR).is_none(),
            "idle viewer shows no manual banner"
        );

        // Enter manual OCR: the banner takes the pill's place.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| {
                editor.enter_manual_mode(ManualToolMode::Ocr, cx);
            });
        });
        redraw(&mut vcx);
        let banner = vcx
            .debug_bounds(MANUAL_BANNER_SELECTOR)
            .expect("manual mode draws the banner");
        let width = f32::from(banner.size.width);
        assert!(
            (width - MANUAL_BANNER_WIDTH).abs() <= 2.0,
            "manual banner is the legacy 420px card: {width}"
        );
        assert!(
            vcx.debug_bounds(MODE_PILL_SELECTOR).is_none(),
            "the banner replaces the View|Compare pill"
        );
        assert!(
            vcx.debug_bounds(MANUAL_BANNER_START_SELECTOR).is_some(),
            "Start lives in the banner"
        );

        // One completed marquee selection makes Reset live.
        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        let span = ManualSpan {
            page_index: 0,
            rect: PageRect {
                x: 10.0,
                y: 10.0,
                width: 60.0,
                height: 60.0,
            },
        };
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(ManualEvent::SelectionCompleted {
                    mode: ManualToolMode::Ocr,
                    spans: vec![span],
                });
            });
        });
        redraw(&mut vcx);
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_selections().len()),
            1,
            "one pending selection before Reset"
        );

        // Reset: clears the pending spans, stays in the mode.
        click_selector(&mut vcx, MANUAL_BANNER_RESET_SELECTOR);
        redraw(&mut vcx);
        assert!(
            editor.read_with(vcx, |editor, _cx| editor.manual_selections().is_empty()),
            "banner Reset clears the selections"
        );
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_mode()),
            ManualToolMode::Ocr,
            "banner Reset stays in the manual mode"
        );
        assert!(
            vcx.debug_bounds(MANUAL_BANNER_SELECTOR).is_some(),
            "the banner stays after Reset"
        );

        // Cancel: exits the mode and the pill returns.
        click_selector(&mut vcx, MANUAL_BANNER_CANCEL_SELECTOR);
        redraw(&mut vcx);
        assert_eq!(
            editor.read_with(vcx, |editor, _cx| editor.manual_mode()),
            ManualToolMode::None,
            "banner Cancel exits the manual mode"
        );
        assert!(
            vcx.debug_bounds(MANUAL_BANNER_SELECTOR).is_none(),
            "the banner is gone after Cancel"
        );
        assert!(
            vcx.debug_bounds(MODE_PILL_SELECTOR).is_some(),
            "the View|Compare pill returns after Cancel"
        );
    }

    /// Acceptance (#255): the editor owns inpaint visibility.
    /// The Layers header switch and the rail switch both
    /// read/write the same editor field, and the viewer's
    /// compare config follows, so neither control can drift.
    #[gpui_kit::test]
    fn layer_visibility_switches_share_the_editor_owner(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        editor.read_with(vcx, |editor, cx| {
            assert!(editor.show_inpaint_layer(), "legacy default: shown");
            assert!(
                editor.layers_panel().read(cx).show_inpaint(),
                "panel mirrors the editor default"
            );
            assert!(
                editor
                    .viewer_panel()
                    .read(cx)
                    .compare_config()
                    .show_inpaint_layer,
                "viewer paints the editor value"
            );
        });

        // The panel header switch asks; the editor applies and
        // mirrors back into the panel and the viewer.
        click_selector(&mut vcx, LAYERS_VISIBILITY_SELECTOR);
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert!(!editor.show_inpaint_layer(), "panel switch updates the owner");
            assert!(
                !editor.layers_panel().read(cx).show_inpaint(),
                "panel mirror follows the owner"
            );
            assert!(
                !editor
                    .viewer_panel()
                    .read(cx)
                    .compare_config()
                    .show_inpaint_layer,
                "viewer follows the owner"
            );
        });

        // The rail switch lands in the same field, and both
        // switches agree again after the round trip.
        click_selector(&mut vcx, TOOL_RAIL_INPAINT_LAYER_SELECTOR);
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert!(editor.show_inpaint_layer(), "rail switch updates the owner");
            assert!(
                editor.layers_panel().read(cx).show_inpaint(),
                "panel mirror follows the rail switch"
            );
            assert!(
                editor
                    .viewer_panel()
                    .read(cx)
                    .compare_config()
                    .show_inpaint_layer,
                "viewer follows the rail switch"
            );
        });
    }

    /// Acceptance (#255): deleting a patch through the panel
    /// drops the model patch, the cached PageInpaintLayer, and
    /// the viewer's page snapshot together.
    #[gpui_kit::test]
    fn layer_panel_delete_drops_model_cache_and_viewer(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let bounds = [10.0, 20.0, 30.0, 40.0];
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image_id, bounds, cx)
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        // Seed the cache exactly as the inpaint run commit does:
        // a layer whose bounds match the model patch.
        let cache = editor.read_with(vcx, |editor, cx| {
            editor
                .viewer_panel()
                .read(cx)
                .page_list()
                .read(cx)
                .cache()
                .clone()
        });
        let layer = PageInpaintLayer::new(
            bounds,
            None,
            Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255])),
            )])),
            2,
            2,
        );
        vcx.update(|_window, cx| {
            cache.update(cx, |cache, cx| {
                cache.append_inpaint_layer(image_id, layer, cx);
            });
        });
        redraw(&mut vcx);
        cache.read_with(vcx, |cache, _cx| {
            assert_eq!(
                cache
                    .get(image_id)
                    .expect("page cached")
                    .inpaint_layers()
                    .len(),
                1,
                "layer seeded"
            );
        });

        // Select the row, then delete through its button.
        let row_selector = static_selector(layer_row_selector(patch));
        let delete_selector = static_selector(layer_delete_selector(patch));
        click_selector(&mut vcx, row_selector);
        redraw(&mut vcx);
        click_selector(&mut vcx, delete_selector);
        redraw(&mut vcx);

        assert!(
            model.read_with(vcx, |model, _cx| model
                .project()
                .inpaint_patches()
                .is_empty()),
            "model dropped the patch"
        );
        cache.read_with(vcx, |cache, _cx| {
            assert!(
                cache
                    .get(image_id)
                    .expect("page cached")
                    .inpaint_layers()
                    .is_empty(),
                "cache dropped the layer"
            );
        });
        let snapshot = cache.read_with(vcx, |cache, _cx| {
            PageView::from_entry(cache.get(image_id).expect("page cached"))
        });
        assert!(
            snapshot.inpaint_layers.is_empty(),
            "the viewer page snapshot no longer paints the patch"
        );
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(
                editor.layers_panel().read(cx).row_count(),
                0,
                "panel list dropped the row"
            );
        });
        assert!(
            vcx.debug_bounds(VIEWER_PANEL_SELECTOR).is_some(),
            "viewer still renders after the delete"
        );
    }

    /// Acceptance (#295): the entry and patch selections are
    /// exclusive in both directions. A patch press clears the
    /// entry selection; selecting an entry through the viewer
    /// clears the Layers patch selection and its painted
    /// affordances, so the two mirrors cannot disagree.
    #[gpui_kit::test]
    fn entry_selection_clears_the_layers_patch_selection(cx: &mut TestAppContext) {
        use crate::features::project::viewer::interaction::move_resize::MoveResizeEvent;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(fake.image_id, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        let row = static_selector(layer_row_selector(patch));
        let delete = static_selector(layer_delete_selector(patch));

        // A patch press selects the row and clears the entry side.
        click_selector(&mut vcx, row);
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.layers_panel().read(cx).selected_patch(), Some(patch));
            assert_eq!(editor.selected_entry(), None);
            assert_eq!(editor.results_panel().read(cx).selected_entry(), None);
        });
        assert!(
            vcx.debug_bounds(delete).is_some(),
            "selected row paints the Delete action"
        );

        // Selecting an entry through the viewer goes through the
        // one funnel: the patch selection clears and the row's
        // painted affordance follows.
        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        let entry = fake.entry_ids[1];
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(MoveResizeEvent::EntryClicked {
                    page_index: 0,
                    id: entry,
                });
            });
        });
        vcx.run_until_parked();
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), Some((fake.image_id, entry)));
            assert_eq!(
                editor.layers_panel().read(cx).selected_patch(),
                None,
                "entry selection clears the patch selection"
            );
        });
        assert!(
            vcx.debug_bounds(delete).is_none(),
            "deselected row paints no Delete action"
        );
        assert!(
            vcx.debug_bounds(row).is_some(),
            "the row stays listed after the clear"
        );
    }

    /// Acceptance (LY-02): selecting a Layers row gives the
    /// canvas its legacy feedback loop - the patch bbox
    /// highlight, the floating Delete/Repaint toolbar, OCR
    /// overlays hidden, and the status line - and the canvas
    /// Delete button runs the panel's stable-id delete.
    #[gpui_kit::test]
    fn patch_selection_paints_canvas_feedback_and_status(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(fake.image_id, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        click_selector(&mut vcx, static_selector(layer_row_selector(patch)));
        redraw(&mut vcx);

        editor.read_with(vcx, |editor, cx| {
            assert_eq!(
                editor.layers_panel().read(cx).selected_patch(),
                Some(patch),
                "the row press selects the patch"
            );
            assert_eq!(
                editor.model().read(cx).status().as_str(),
                "Inpaint 0 selected – overlays hidden.",
                "the selection reports the legacy status line"
            );
        });
        assert!(
            vcx.debug_bounds(PATCH_HIGHLIGHT_SELECTOR).is_some(),
            "the selected patch paints its bbox highlight"
        );
        assert!(
            vcx.debug_bounds(PATCH_TOOLBAR_SELECTOR).is_some(),
            "the selected patch paints the floating toolbar"
        );
        assert!(
            vcx.debug_bounds(PATCH_TOOLBAR_REPAINT_SELECTOR).is_some(),
            "the toolbar carries both legacy actions"
        );

        // The canvas Delete button runs the panel's stable-id
        // delete: the patch leaves the model, the chrome clears,
        // and the editor reports the legacy status.
        click_selector(&mut vcx, PATCH_TOOLBAR_DELETE_SELECTOR);
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert!(
                editor.model().read(cx).project().inpaint_patches().is_empty(),
                "the canvas Delete removed the patch"
            );
            assert_eq!(
                editor.model().read(cx).status().as_str(),
                "Deleted inpaint patch."
            );
        });
        assert!(
            vcx.debug_bounds(PATCH_HIGHLIGHT_SELECTOR).is_none(),
            "the highlight clears with the selection"
        );
        assert!(
            vcx.debug_bounds(PATCH_TOOLBAR_SELECTOR).is_none(),
            "the toolbar clears with the selection"
        );
    }

    /// Acceptance (#255): a deleted patch stays deleted across
    /// save/reload. The loaded project retains its inpaint PNG
    /// for save packaging; deleting the patch through the panel
    /// must forget that file too, or the reload would pair the
    /// orphan pixels with a patch again.
    #[gpui_kit::test]
    fn deleting_a_loaded_patch_does_not_resurrect_it_on_save(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = layers_temp_dir("save-delete");
        let page_path = dir.join("page.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([240, 240, 240, 255]),
        ))
        .save(&page_path)
        .expect("write page png");

        let mut project = Project::new();
        let image_id = project.add_image(page_path.to_string_lossy().into_owned(), 8.0, 8.0);
        let bounds = [1.0, 2.0, 3.0, 4.0];
        let event = project.add_inpaint_patch(image_id, bounds);
        let ModelEvent::InpaintAdded { id: patch_id, .. } = event else {
            panic!("expected InpaintAdded, got {event:?}");
        };
        let source = dir.join("source.mmtl");
        easyscanlate_mmtl::save_mmtl(
            &project,
            &[InpaintImageData {
                image_id,
                bounds,
                width: 3,
                height: 4,
                rgba: vec![200; 3 * 4 * 4],
            }],
            &source,
        )
        .expect("seed mmtl");

        let loaded = load_project_from_disk(&source).expect("load seed");
        assert_eq!(
            loaded.assets.inpaint_files().len(),
            1,
            "seed load retained one inpaint file"
        );
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            model.replace_loaded_project(
                loaded.project,
                loaded.path,
                loaded.assets,
                "Loaded seed".into(),
                cx,
            );
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.layers_panel().read(cx).row_count(), 1);
        });
        assert_eq!(
            model.read_with(vcx, |model, _cx| model.loaded_inpaint_files().len()),
            1,
            "loaded patch keeps its retained pixels until deleted"
        );

        let row_selector = static_selector(layer_row_selector(patch_id));
        let delete_selector = static_selector(layer_delete_selector(patch_id));
        click_selector(&mut vcx, row_selector);
        redraw(&mut vcx);
        click_selector(&mut vcx, delete_selector);
        redraw(&mut vcx);

        assert!(
            model.read_with(vcx, |model, _cx| model
                .project()
                .inpaint_patches()
                .is_empty()),
            "model dropped the patch"
        );
        assert!(
            model.read_with(vcx, |model, _cx| model.loaded_inpaint_files().is_empty()),
            "delete forgot the retained inpaint file"
        );

        let saved_path = dir.join("saved.mmtl");
        let (snapshot, files) = model.read_with(vcx, |model, _cx| {
            (
                model.project().clone(),
                model.loaded_inpaint_files().to_vec(),
            )
        });
        let payload = InpaintSavePayload::from_cache(files, Vec::new());
        let written =
            save_project_to_disk(&snapshot, &payload, &saved_path).expect("save after delete");
        let reopened = load_project_from_disk(&written).expect("reopen saved project");
        assert!(
            reopened.project.inpaint_patches().is_empty(),
            "deleted patch does not resurrect on reload"
        );
        assert!(
            reopened.assets.inpaint_files().is_empty(),
            "orphan inpaint pixels are not written"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#258): a viewer scroll publishes its
    /// new visible range, the panel forwards it to the
    /// PageCache, and the cache's settle window and full-
    /// tier plan follow the new range. Before the fix the
    /// cache kept the initial window until an unrelated
    /// page-list/decode event happened to forward again.
    #[gpui_kit::test]
    fn viewer_scroll_forwards_visible_range_and_replans_fulls(cx: &mut TestAppContext) {
        use std::path::PathBuf;
        use std::time::Duration;

        cx.update(init_app);
        // Real 8x12 pages: each one is taller than the
        // maximized test viewport, so exactly one page is
        // visible at any offset (the smallest honest
        // window for this assertion).
        let paths: Vec<PathBuf> = (0..6)
            .map(|index| {
                let path = std::env::temp_dir().join(format!(
                    "easyscanlate-viewer-range-test-{}-{index}.png",
                    std::process::id()
                ));
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    8,
                    12,
                    image::Rgba([200, 30, 90, 255]),
                ))
                .save(&path)
                .expect("fixture page saves");
                path
            })
            .collect();
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let ids: Vec<easyscanlate_model::ImageId> = model.update(cx, |model, cx| {
            paths
                .iter()
                .map(|path| {
                    model.add_image(path.to_string_lossy().into_owned(), 8.0, 12.0, cx)
                })
                .collect()
        });

        let (panel, vcx) =
            cx.add_window_view(|_window, cx| super::ViewerPanel::new(model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        // Parked alone does not fire timers in GPUI tests:
        // advance past the settle debounce (guide test.md)
        // so the initial window's full tier is planned.
        vcx.executor().advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();

        let cache = panel.read_with(vcx, |panel, cx| {
            panel.page_list().read(cx).cache().clone()
        });
        cache.read_with(vcx, |cache, _cx| {
            assert_eq!(
                cache.settled_page_ids().and_then(|settled| settled.first()),
                ids.first(),
                "the initial viewer window settles the first page"
            );
            assert!(
                cache.entries()[0].full().is_some(),
                "the initial window's page gets its full tier"
            );
            assert!(
                cache.entries()[5].full().is_none(),
                "the last page is outside the initial full window"
            );
        });

        // Scroll to the bottom through the retained state
        // (the #137 seam). The next prepaint publishes the
        // new range and the panel forwards it from its
        // observer path.
        let viewer_state = panel.read_with(vcx, |panel, _cx| panel.viewer_state().clone());
        let bottom = viewer_state.read_with(vcx, |state, _cx| {
            state.content_height()
                - state
                    .viewport_bounds()
                    .expect("the first frame measured the viewport")
                    .size
                    .height
        });
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |state, cx| state.set_scroll_offset_y(bottom, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();

        cache.read_with(vcx, |cache, _cx| {
            assert_eq!(
                cache.settled_page_ids().and_then(|settled| settled.last()),
                ids.last(),
                "the scrolled-to window settles in the cache"
            );
            assert!(
                cache.entries()[5].full().is_some(),
                "a full tier is requested for the new window"
            );
        });
    }

    /// Acceptance (#263): the Styling panel's Inpaint Background
    /// press reaches the editor-owned handler; a standalone
    /// editor (no shell wiring) reports the run as unavailable
    /// instead of silently doing nothing.
    #[gpui_kit::test]
    fn styling_inpaint_request_reports_unavailable_without_wiring(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        editor.update(vcx, |editor, cx| {
            editor.set_selected_entry(Some((fake.image_id, fake.entry_ids[0])), cx);
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let styling = editor.read_with(vcx, |editor, _cx| editor.styling_panel().clone());
        assert!(styling.update(vcx, |panel, cx| {
            panel.request_inpaint_background(cx)
        }));
        vcx.run_until_parked();
        model.read_with(vcx, |model, _cx| {
            assert_eq!(
                model.status().to_string(),
                "Inpaint is not available in this build."
            );
        });
    }

    /// Acceptance (#292): clicking the Styling panel's Auto
    /// Detect button starts one StyleRun for the selected
    /// entry through the shell wiring's dispatch, snapshot and
    /// classifier, and the start progress reaches the status
    /// line. The run is cancelled before the gated producer
    /// streams: the click pumps the executor, so a late bridge
    /// send would wake a parked foreground task from the
    /// producer thread and trip the gpui test scheduler.
    #[gpui_kit::test]
    fn styling_auto_detect_starts_single_run_for_selected_entry(cx: &mut TestAppContext) {
        use std::sync::Mutex;
        use std::sync::atomic::AtomicBool;

        use easyscanlate_model::EntryStyle;

        use crate::features::project::engine_wiring::EngineWiring;
        use crate::features::project::panels::styling::STYLING_AUTO_DETECT_SELECTOR;
        use crate::features::project::pipeline::PipelineProducers;
        use crate::features::project::runs::style::{StyleClassifier, StyleJob, StyleRunStatus};
        use crate::services::engine_dispatch::EngineDispatch;
        use crate::settings_state::SettingsState;
        use crate::shell::services::EngineHandle;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        // Build the settings entity before the window: the
        // VisualTestContext borrows the test app for its lifetime.
        let settings = cx.new(|_| SettingsState::new(easyscanlate_settings::Settings::default()));
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        redraw(&mut vcx);
        editor.update(vcx, |editor, cx| {
            editor.set_selected_entry(Some((fake.image_id, fake.entry_ids[0])), cx);
        });
        redraw(&mut vcx);

        // Gated fake classifier: records the dispatched entry,
        // then parks until the test releases it so the run is
        // observably in flight before the outcome streams.
        let gate = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let classifier: StyleClassifier = {
            let gate = gate.clone();
            let calls = calls.clone();
            Arc::new(move |job: &StyleJob| {
                calls
                    .lock()
                    .expect("style calls poisoned")
                    .push(job.entry_id);
                while !gate.load(Ordering::SeqCst) {
                    std::thread::park_timeout(std::time::Duration::from_millis(1));
                }
                Ok(EntryStyle {
                    bold: true,
                    font_size: 33.0,
                    ..EntryStyle::default()
                })
            })
        };
        let engines = EngineHandle::new();
        let wiring = EngineWiring::with_producers(
            EngineDispatch::new(engines.clone()),
            settings,
            PipelineProducers::new(None, Some(classifier)),
        );
        editor.update(vcx, |editor, _cx| editor.set_engine_wiring(Some(wiring)));

        click_selector(&mut vcx, STYLING_AUTO_DETECT_SELECTOR);
        editor.read_with(vcx, |editor, cx| {
            assert!(
                editor.style_running(cx),
                "Auto Detect starts the editor-owned style run"
            );
        });
        model.read_with(vcx, |model, _cx| {
            assert_eq!(
                model.status().to_string(),
                "Detecting text style...",
                "the run's Started event reaches the status line"
            );
        });

        // The producer received exactly the selected entry.
        for _ in 0..10_000 {
            if !calls.lock().expect("style calls poisoned").is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            calls.lock().expect("style calls poisoned").as_slice(),
            &[fake.entry_ids[0]],
            "the single run snapshotted the selected entry"
        );

        // Cancel while the producer is still parked so the bridge
        // consumer and its waker drop first; the producer's late
        // send is then rejected instead of waking across threads.
        let run = editor.read_with(vcx, |editor, _cx| editor.style_run().clone());
        run.update(vcx, |run, cx| run.cancel(cx));
        editor.read_with(vcx, |editor, cx| {
            assert!(!editor.style_running(cx));
            assert_eq!(
                editor.style_run.read(cx).status().clone(),
                StyleRunStatus::Cancelled { run_id: 1 }
            );
        });
        model.read_with(vcx, |model, _cx| {
            assert_eq!(model.status().to_string(), "Style detection cancelled.");
        });

        gate.store(true, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(250));
        vcx.run_until_parked();
        assert_eq!(
            model.read_with(vcx, |model, _cx| model
                .project()
                .entry_style(fake.entry_ids[0])),
            EntryStyle::default(),
            "the cancelled run never commits the late result"
        );
    }

    /// Acceptance (#292): without wiring or a styling classifier
    /// the editor records the refusal on the StyleRun (status
    /// line, no dispatch) instead of pretending to start.
    #[gpui_kit::test]
    fn styling_auto_detect_refuses_without_classifier_without_dispatch(
        cx: &mut TestAppContext,
    ) {
        use crate::features::project::engine_wiring::EngineWiring;
        use crate::features::project::panels::styling::STYLING_AUTO_DETECT_SELECTOR;
        use crate::features::project::pipeline::PipelineProducers;
        use crate::features::project::runs::style::StyleRunStatus;
        use crate::services::engine_dispatch::EngineDispatch;
        use crate::settings_state::SettingsState;
        use crate::shell::services::EngineHandle;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        // Build the settings entity before the window: the
        // VisualTestContext borrows the test app for its lifetime.
        let settings = cx.new(|_| SettingsState::new(easyscanlate_settings::Settings::default()));
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        redraw(&mut vcx);
        editor.update(vcx, |editor, cx| {
            editor.set_selected_entry(Some((fake.image_id, fake.entry_ids[0])), cx);
        });
        redraw(&mut vcx);

        let message = "Style detection is not available in this build.";
        let failed = StyleRunStatus::Failed { run_id: 0, message: message.to_string() };

        // No shell wiring at all: the editor reports the build
        // refusal through the run instead of dispatching.
        click_selector(&mut vcx, STYLING_AUTO_DETECT_SELECTOR);
        editor.read_with(vcx, |editor, cx| {
            let run = editor.style_run.read(cx);
            assert!(!run.is_running());
            assert_eq!(run.status().clone(), failed.clone());
        });
        model.read_with(vcx, |model, _cx| {
            assert_eq!(model.status().to_string(), message);
        });

        // Wiring without a styling classifier: same refusal and
        // still nothing submitted to the dispatch queue.
        let engines = EngineHandle::new();
        let wiring = EngineWiring::with_producers(
            EngineDispatch::new(engines.clone()),
            settings,
            PipelineProducers::new(None, None),
        );
        editor.update(vcx, |editor, _cx| editor.set_engine_wiring(Some(wiring)));
        redraw(&mut vcx);
        click_selector(&mut vcx, STYLING_AUTO_DETECT_SELECTOR);
        editor.read_with(vcx, |editor, cx| {
            let run = editor.style_run.read(cx);
            assert!(!run.is_running());
            assert_eq!(run.status().clone(), failed);
        });
        assert_eq!(
            engines
                .pool()
                .lock()
                .expect("engine pool poisoned")
                .queue
                .used_weight(),
            0,
            "an unavailable classifier never submits a styling job"
        );
        model.read_with(vcx, |model, _cx| {
            assert_eq!(model.status().to_string(), message);
        });
    }

    /// Acceptance (#293): the selected Layers row's Repaint
    /// reaches the editor-owned handler through the panel event;
    /// a standalone editor (no shell wiring) reports the run as
    /// unavailable instead of silently doing nothing.
    #[gpui_kit::test]
    fn layer_repaint_request_reports_unavailable_without_wiring(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image_id, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        let row_selector = static_selector(layer_row_selector(patch));
        let repaint_selector = static_selector(layer_repaint_selector(patch));
        assert!(
            vcx.debug_bounds(repaint_selector).is_none(),
            "Repaint waits for the row selection"
        );
        click_selector(&mut vcx, row_selector);
        redraw(&mut vcx);
        click_selector(&mut vcx, repaint_selector);
        redraw(&mut vcx);

        model.read_with(vcx, |model, _cx| {
            assert_eq!(
                model.status().to_string(),
                "Inpaint is not available in this build."
            );
        });
        editor.read_with(vcx, |editor, cx| {
            assert!(
                !editor.layers_panel().read(cx).bulk_busy(),
                "the idle editor does not gate the row"
            );
        });
    }

    /// Acceptance (#259): clicking an entry in the viewer is
    /// one coherent selection update - the Results highlight,
    /// the Styling binding, and the viewer snapshot all carry
    /// the same id - and a styling edit commits to exactly
    /// that entry.
    #[gpui_kit::test]
    fn viewer_click_selects_results_and_styling_together(cx: &mut TestAppContext) {
        use crate::features::project::viewer::interaction::move_resize::MoveResizeEvent;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let selected = fake.entry_ids[2];
        let untouched = fake.entry_ids[0];
        let selected_style =
            model.read_with(vcx, |model, _cx| model.project().entry_style(selected));
        let untouched_style =
            model.read_with(vcx, |model, _cx| model.project().entry_style(untouched));

        // The viewer element emits this event on a press
        // released before the drag threshold (selection).
        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(MoveResizeEvent::EntryClicked {
                    page_index: 0,
                    id: selected,
                });
            });
        });
        vcx.run_until_parked();

        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), Some((fake.image_id, selected)));
            assert_eq!(
                editor.viewer_panel().read(cx).selected_snapshot,
                Some(selected),
                "viewer snapshot mirrors the selected id"
            );
            assert_eq!(
                editor.results_panel().read(cx).selected_entry(),
                Some(selected),
                "Results highlight follows the viewer click"
            );
            assert_eq!(
                editor.styling_panel().read(cx).bound_entry(),
                Some(selected),
                "Styling binds the viewer-selected entry"
            );
            assert_eq!(
                editor.styling_panel().read(cx).working_style(),
                &selected_style,
                "Styling loads the selected entry's style"
            );
        });

        // Editing through the Styling panel commits to the
        // viewer-selected entry and leaves the others alone.
        let styling = editor.read_with(vcx, |editor, _cx| editor.styling_panel().clone());
        styling.update(vcx, |panel, cx| {
            panel.toggle_bold(cx);
            assert!(panel.commit(cx), "edited working copy commits");
        });
        vcx.run_until_parked();
        model.read_with(vcx, |model, _cx| {
            let project = model.project();
            assert!(
                project.entry_style(selected).bold,
                "style edit lands on the viewer-selected entry"
            );
            assert_eq!(
                project.entry_style(untouched),
                untouched_style,
                "no other entry is touched"
            );
        });
    }

    /// Acceptance (#309): a Styling edit that never changed the
    /// selection is committed by save before the model snapshot,
    /// so the written `.mmtl` carries it. Before the save the
    /// model stays clean and the editor reports the pending edit
    /// (the dirty/close-guard input).
    #[gpui_kit::test]
    fn styling_edit_without_selection_change_commits_before_save(cx: &mut TestAppContext) {
        use easyscanlate_model::{EntrySource, NewEntry, Quad};

        cx.update(init_app);
        let dir = layers_temp_dir("style-save");
        let page_path = dir.join("page.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([240, 240, 240, 255]),
        ))
        .save(&page_path)
        .expect("write page png");

        let mut project = Project::new();
        let image_id = project.add_image(page_path.to_string_lossy().into_owned(), 8.0, 8.0);
        let event = project
            .append_ocr_for_image_with_event(
                image_id,
                vec![NewEntry {
                    source: EntrySource::AutoOcr,
                    text: "style me".to_string(),
                    score: 0.9,
                    quad: Quad {
                        points: [[1.0, 1.0], [5.0, 1.0], [5.0, 5.0], [1.0, 5.0]],
                    },
                }],
            )
            .expect("entry appended");
        let ModelEvent::EntriesAdded { ids, .. } = event else {
            panic!("expected EntriesAdded, got {event:?}");
        };
        let entry_id = ids[0];
        let seed = dir.join("seed.mmtl");
        easyscanlate_mmtl::save_mmtl(&project, &[], &seed).expect("seed mmtl");

        let loaded = load_project_from_disk(&seed).expect("load seed");
        let dest = loaded.path.clone();
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            model.replace_loaded_project(
                loaded.project,
                loaded.path,
                loaded.assets,
                "Loaded seed".into(),
                cx,
            );
        });
        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.), px(600.)));
        redraw(&mut vcx);

        // Bind the entry through the editor (the real selection
        // funnel): the panel loads its committed style.
        editor.update(vcx, |editor, cx| {
            editor.set_selected_entry(Some((image_id, entry_id)), cx);
        });
        redraw(&mut vcx);
        let before = model.read_with(vcx, |model, _cx| model.project().entry_style(entry_id));

        // Edit the style without changing selection.
        let styling = editor.read_with(vcx, |editor, _cx| editor.styling_panel().clone());
        styling.update(vcx, |panel, cx| panel.set_font_size(48.0, cx));
        redraw(&mut vcx);

        // The edit lives in the working copy only: the model
        // still holds the old style and stays clean, while the
        // editor reports the pending edit.
        assert_eq!(
            model.read_with(vcx, |model, _cx| model.project().entry_style(entry_id)),
            before,
            "the model is untouched until commit"
        );
        assert!(!model.read_with(vcx, |model, _cx| model.is_dirty()));
        assert!(
            editor.read_with(vcx, |editor, cx| editor.has_uncommitted_style_edits(cx)),
            "the editor reports the pending style edit"
        );

        // Save commits the working copy, then writes the model.
        editor.update(vcx, |editor, cx| editor.save_project(cx));
        vcx.run_until_parked();
        assert!(
            !model.read_with(vcx, |model, _cx| model.is_dirty()),
            "save clears dirty"
        );
        assert_eq!(
            model.read_with(vcx, |model, _cx| model.project().entry_style(entry_id)).font_size,
            48.0,
            "save committed the working copy first"
        );
        assert!(
            !editor.read_with(vcx, |editor, cx| editor.has_uncommitted_style_edits(cx)),
            "nothing is left pending after save"
        );

        let reopened = load_project_from_disk(&dest).expect("reopen saved project");
        assert_eq!(
            reopened.project.entry_style(entry_id).font_size,
            48.0,
            "the edit persisted without a selection change"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#296): a viewer click reveals the clicked
    /// entry's Results row. With more rows than the pane can
    /// show, the row starts outside the virtual list's drawn
    /// range and the Results list scrolls it into view, while
    /// the editor selection and the Results highlight agree on
    /// the same id.
    #[gpui_kit::test]
    fn viewer_click_reveals_off_screen_results_row(cx: &mut TestAppContext) {
        use crate::features::project::panels::results::entry_row_selector;
        use crate::features::project::viewer::interaction::move_resize::MoveResizeEvent;
        use easyscanlate_model::{EntrySource, NewEntry, Quad};

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        // Overflow the Results pane so the last row is outside
        // the drawn range before the click.
        let extra: Vec<NewEntry> = (0..200)
            .map(|i| NewEntry {
                source: EntrySource::AutoOcr,
                text: format!("overflow entry {i}"),
                score: 0.9,
                quad: Quad {
                    points: [[10.0, 10.0], [110.0, 10.0], [110.0, 30.0], [10.0, 30.0]],
                },
            })
            .collect();
        let target = model
            .update(cx, |model, cx| model.append_ocr_for_image(fake.image_id, extra, cx))
            .expect("non-empty overflow batch")
            .last()
            .copied()
            .expect("overflow batch has rows");

        let (editor, mut vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.simulate_resize(size(px(1024.0), px(600.0)));
        redraw(&mut vcx);
        redraw(&mut vcx);

        let row_selector: &'static str = Box::leak(entry_row_selector(target).into_boxed_str());
        assert!(
            vcx.debug_bounds(row_selector).is_none(),
            "the target row starts outside the drawn range"
        );

        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        vcx.update(|_window, cx| {
            viewer_state.update(cx, |_state, cx| {
                cx.emit(MoveResizeEvent::EntryClicked {
                    page_index: 0,
                    id: target,
                });
            });
        });
        vcx.run_until_parked();
        redraw(&mut vcx);

        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), Some((fake.image_id, target)));
            assert_eq!(
                editor.results_panel().read(cx).selected_entry(),
                Some(target),
                "Results highlights the viewer-selected entry"
            );
        });
        let row = vcx
            .debug_bounds(row_selector)
            .expect("the revealed row is drawn");
        let results = vcx
            .debug_bounds(RESULTS_PANEL_SELECTOR)
            .expect("results panel drawn");
        assert!(
            row.origin.y >= results.origin.y
                && row.bottom_right().y <= results.bottom_right().y,
            "the revealed row sits inside the Results pane: row {row:?}, panel {results:?}"
        );
    }

    /// Acceptance (#259): entering a manual mode and deleting
    /// the selected entry clear the viewer snapshot, the
    /// Results highlight, and the Styling binding together,
    /// even though the Results list advances its own
    /// selection on the delete model event.
    #[gpui_kit::test]
    fn manual_mode_and_delete_clear_selection_mirrors(cx: &mut TestAppContext) {
        use crate::features::project::viewer::interaction::move_resize::MoveResizeEvent;
        use crate::features::project::viewer::toolbar::EntryToolbarButton;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let viewer_state = editor.read_with(vcx, |editor, cx| {
            editor.viewer_panel().read(cx).viewer_state().clone()
        });
        let click = |vcx: &mut VisualTestContext, id| {
            vcx.update(|_window, cx| {
                viewer_state.update(cx, |_state, cx| {
                    cx.emit(MoveResizeEvent::EntryClicked { page_index: 0, id });
                });
            });
            vcx.run_until_parked();
        };

        let first = fake.entry_ids[1];
        click(vcx, first);
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), Some((fake.image_id, first)));
            assert_eq!(editor.results_panel().read(cx).selected_entry(), Some(first));
            assert_eq!(editor.styling_panel().read(cx).bound_entry(), Some(first));
        });

        // Entering a manual mode clears all three.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| editor.enter_manual_mode(ManualToolMode::Ocr, cx));
        });
        vcx.run_until_parked();
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), None);
            assert_eq!(
                editor.viewer_panel().read(cx).selected_snapshot,
                None,
                "viewer snapshot cleared"
            );
            assert_eq!(
                editor.results_panel().read(cx).selected_entry(),
                None,
                "Results highlight cleared"
            );
            assert_eq!(
                editor.styling_panel().read(cx).bound_entry(),
                None,
                "Styling unbound"
            );
        });

        // Back out, select another entry, and delete it through
        // the viewer toolbar action: the model delete plus the
        // editor's clear leave all three mirrors empty.
        vcx.update(|_window, cx| {
            editor.update(cx, |editor, cx| editor.exit_manual_mode(cx));
        });
        let second = fake.entry_ids[3];
        click(vcx, second);
        let viewer_panel = editor.read_with(vcx, |editor, _cx| editor.viewer_panel().clone());
        viewer_panel.update(vcx, |_panel, cx| {
            cx.emit(ViewerPanelEvent::EntryActionRequested {
                button: EntryToolbarButton::Delete,
                id: second,
            });
        });
        vcx.run_until_parked();
        assert!(
            model.read_with(vcx, |model, _cx| model.project().entry(second).is_none()),
            "viewer Delete removes the entry"
        );
        editor.read_with(vcx, |editor, cx| {
            assert_eq!(editor.selected_entry(), None);
            assert_eq!(editor.viewer_panel().read(cx).selected_snapshot, None);
            assert_eq!(editor.results_panel().read(cx).selected_entry(), None);
            assert_eq!(editor.styling_panel().read(cx).bound_entry(), None);
        });
    }

    /// Acceptance (VW-06): the entry toolbar's Revert action
    /// restores the OCR shape at the current position, the
    /// effect the legacy on-canvas chip had (the right-click
    /// menu keeps the same intent for keyboard users).
    #[gpui_kit::test]
    fn entry_toolbar_revert_restores_the_ocr_quad(cx: &mut TestAppContext) {
        use easyscanlate_model::Quad;

        use crate::features::project::viewer::toolbar::EntryToolbarButton;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        let (editor, vcx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let id = fake.entry_ids[1];
        let ocr = model.read_with(vcx, |model, _cx| {
            model.project().entry(id).expect("fake entry exists").quad
        });
        let [x0, y0, x1, y1] = ocr.bounds();
        // A transform override that keeps the TL corner: revert
        // rebuilds the OCR shape there, so the result equals the
        // original quad exactly.
        let resized = Quad::from_xyxy(x0, y0, x1 + 30.0, y1 + 20.0);
        model.update(vcx, |model, cx| model.set_view_quad(id, resized, cx));
        assert!(model.read_with(vcx, |model, _cx| model.project().has_view_quad(id)));

        // The viewer panel reports the bar's Revert intent to
        // the editor, which owns the model effect.
        let viewer_panel = editor.read_with(vcx, |editor, _cx| editor.viewer_panel().clone());
        viewer_panel.update(vcx, |_panel, cx| {
            cx.emit(ViewerPanelEvent::EntryActionRequested {
                button: EntryToolbarButton::Revert,
                id,
            });
        });
        vcx.run_until_parked();

        let reverted = model.read_with(vcx, |model, _cx| {
            model
                .project()
                .entry(id)
                .expect("Revert keeps the entry")
                .quad
        });
        assert_eq!(reverted, ocr, "Revert restores the OCR shape in place");
    }

    /// Acceptance (#310): a manual export whose every page fails
    /// interrupts with the legacy "Couldn't export images" dialog
    /// (Copy details + OK) in addition to the status line. Copy
    /// details carries the joined page errors, OK dismisses the
    /// dialog, and the status line keeps the same detail.
    #[gpui_kit::test]
    fn manual_export_total_failure_opens_error_dialog(cx: &mut TestAppContext) {
        use gpui_kit::WindowOptions;

        use crate::platform::errors::test_support::{click, render_dialog};
        use crate::platform::errors::{
            ERROR_COPY_SELECTOR, ERROR_MESSAGE_SELECTOR, ERROR_OK_SELECTOR,
        };

        cx.update(init_app);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-editor-export-dialog-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            // Missing sources fail per page at export time, so
            // every planned page lands in the joined detail.
            for name in ["missing-a.png", "missing-b.png"] {
                model.add_image(dir.join(name).display().to_string(), 10.0, 10.0, cx);
            }
        });

        let editor_model = model.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| ProjectEditor::new(window, editor_model.clone(), cx))
            })
        });
        cx.run_until_parked();
        let (handle, editor) = ready(opening).expect("editor window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        vcx.update(|window, _cx| window.activate_window());
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let out = dir.join("out");
        editor.update(cx, |editor, cx| {
            let run_id = editor
                .start_export(out.clone(), cx)
                .expect("manual export starts");
            let image_ids = editor
                .model()
                .read(cx)
                .project()
                .images()
                .iter()
                .map(|meta| meta.id)
                .collect::<Vec<_>>();
            assert_eq!(image_ids.len(), 2, "the plan covers both pages");
            for (idx, image_id) in image_ids.into_iter().enumerate() {
                // Record the page outcomes on this thread: the
                // real producer keeps running unpolled, and its
                // results are stale once the run finalizes.
                let accepted = editor.export_run().update(cx, |run, cx| {
                    run.record_page_result(
                        ExportPageResult {
                            run_id,
                            idx,
                            image_id,
                            result: Err(format!("page-{idx} failed")),
                        },
                        cx,
                    )
                });
                assert!(accepted, "page {idx} result is accepted");
            }
            // Drop the producer's consumer before the executor
            // runs; the run already finalized as Failed.
            editor.export_run().update(cx, |run, cx| run.cancel(cx));
        });

        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "total export failure draws the dialog body"
        );
        assert!(
            vcx.debug_bounds(ERROR_COPY_SELECTOR).is_some(),
            "total export failure draws Copy details"
        );
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_some(),
            "total export failure draws OK"
        );

        let detail = "page-0 failed; page-1 failed";
        model.read_with(&vcx, |model, _cx| {
            assert_eq!(
                model.status().as_str(),
                detail,
                "the status line keeps the joined detail"
            );
        });

        click(&mut vcx, ERROR_COPY_SELECTOR);
        render_dialog(&mut vcx);
        let copied = vcx
            .update(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
            .expect("Copy details wrote the clipboard");
        assert!(
            copied.contains("Couldn't export images"),
            "copy text carries the legacy title: {copied}"
        );
        assert!(
            copied.contains(detail),
            "copy text carries the joined page errors: {copied}"
        );

        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the export dialog"
        );
        model.read_with(&vcx, |model, _cx| {
            assert_eq!(
                model.status().as_str(),
                detail,
                "OK leaves the status line intact"
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
