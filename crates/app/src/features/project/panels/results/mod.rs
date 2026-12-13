//! ResultsPanel: the retained entity behind the Results Dock
//! panel (issue #125, plan section 8.1; ADR-0001 D4).
//!
//! This replaces the #120 placeholder body in place: same
//! entity role and same stable persisted panel name
//! (RESULTS_PANEL_NAME, "ResultsPanel"), so layouts saved by
//! the skeleton restore into this real panel. Panel-local
//! state stays here (plan section 4.2 anti-god-entity
//! guardrail): the ProjectModel handle, the virtual-list
//! scroll handle, the row snapshot, the selection, and the
//! item-size cache. The editor keeps only its cross-cutting
//! handles and learns about this panel through its events.
//!
//! Observation (coding-guides: retained panel entity):
//! - observe(ProjectModel) redraws the panel on every model
//!   notification, including the notify-only changes
//!   (status, save state) that carry no ModelEvent.
//! - subscribe(ProjectModel, ModelEvent) rebuilds the row
//!   snapshot from committed model state on every model
//!   event, in delivery order, so EntriesAdded /
//!   EntryTextUpdated / EntryDeleted / EntriesReordered /
//!   profile changes all land in the same coherent snapshot.
//! Subscriptions are retained on the panel for its lifetime;
//! dropping the panel unsubscribes.
//!
//! Virtualization (gpui-guide/base/virtual-list.md): a
//! v_virtual_list with variable row heights and its own
//! VirtualListScrollHandle, held on the entity. The size
//! table is rebuilt only when the snapshot version or the
//! window rem size changes (the coding-guides invalidation
//! key for cached layout), never per frame. Only the visible
//! range is rendered; row elements are RenderOnce values
//! keyed by ("entry-row", EntryId) - no index-based ids and
//! no per-row entities. There is no custom scroll-measurement
//! operation: scrolling to an entry goes through the scroll
//! handle's scroll_to_item, whose offsets come from the size
//! table. Revealing a row (scroll_to_entry) centers it only
//! when it is not fully on screen, the legacy scroll_to_row
//! policy, so a row the user can already see never jumps.
//!
//! Selection is an Option<EntryId>, never an index, so it is
//! stable across reorder: the snapshot rebuild keeps the
//! selected id wherever it moved. When the selected entry is
//! deleted, the selection advances to the visible entry that
//! takes its snapshot position (the last entry when the tail
//! was selected, None when the list empties). Row presses
//! select on left mouse-down, double-click activates, and a
//! single press on the Edit-mode current box opens the panel
//! editor (legacy `PanelEntryEdit`, RES-07 #384); keyboard
//! arrows/Home/End/Page keys move the selection and keep it
//! scrolled into view, Enter activates.
//! SelectionChanged / EntryActivated events report both to
//! the editor (consumers arrive with #126 and later). The
//! editor can also mirror a selection it owns (a viewer
//! click) into the highlight through set_selected_entry,
//! which never emits, so the two owners cannot loop; a
//! changed mirror also reveals the row (issue #296), like
//! the legacy handle_entry_clicked scroll.
//!
//! The controls slice (#126) mounts on this panel: the
//! header mode switch (Edit/Translate in modes.rs), the
//! profile picker in Edit mode and base/target pickers in
//! Translate mode (controls.rs), the "+ New Profile" action
//! beside the Edit-mode picker (#268), and the translate bar
//! (translate_bar.rs) pinned under the list in Translate
//! mode. The create action names, creates, and selects the
//! profile through the model and reports the legacy status
//! line. Panel-local state for that slice - mode,
//! translate_lang, base/target selection, the retained
//! picker states, and the shared session handle - lives
//! here; the editor reads it back through the handle when
//! dispatching Translate/Retranslate (#124 actions, #133
//! runs). Picker writes go straight through: profile picks
//! select on the ProjectModel, model picks select on the
//! shared TranslationSession, each in the same subscription
//! that reports the pick. Every pick and mode switch reports
//! the legacy status line through ProjectModel::set_status,
//! and a base/target collision is refused with Iced's
//! "Base and target must differ." instead of rewriting the
//! target (RES-06, #383).
//!
//! Translation failures (#297) land here too: the editor
//! pushes the run's retained per-entry failures and its
//! bulk-busy gate down before painting the panel, which
//! renders a compact failed-count row with a Retry failed
//! action. The action reports through RetryFailedRequested;
//! the editor owns the retry dispatch under the failed run's
//! retained target snapshot. The panel never reads the run
//! entity (it stays editor-owned).
//!
//! Translation runs (#381) also drive the panel's busy UI: the
//! same editor push carries a `translating` flag that appends
//! the 4px animated loading bar under the list (legacy
//! `LoadingBar`), while the bulk-busy gate disables the
//! Translate button and every row Retranslate action, matching
//! Iced's `!is_bulk_busy()` guards.
//!
//! Out of scope here: translation execution (#133) and
//! the per-row action buttons (#130). Inline editing
//! lands in edit.rs (#131): one retained PanelEditSession
//! owned by this panel, opened on a single press of the
//! Edit-mode text box (the legacy current-box press,
//! RES-07 #384), Enter inserts a newline, Escape or
//! Ctrl+Enter commit, blur commits, and focus restores to
//! this panel's handle. The
//! row shows mode-specific content: the selected profile's
//! name and display text in Edit mode, and the legacy dual
//! base/target columns in Translate mode (RES-01, #380).

use std::cell::Cell;
use std::rc::Rc;

use easyscanlate_model::{EntryId, ModelEvent, ProfileId};
use easyscanlate_translation_session::{ModelGroup, TranslationSession};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::{ComboboxEvent, ComboboxState};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{IndexPath, Sizable as _, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::*;

use crate::features::project::edit_session::PanelEditSession;
use crate::features::project::model::ProjectModel;
use crate::features::project::runs::translate::EntryFailure;
use crate::shell::theme::TEXT_LABEL;

mod controls;
mod edit;
mod loading_bar;
mod modes;
mod row;
mod translate_bar;

use super::{EDITOR_CARD_MARGIN, EDITOR_CARD_RADIUS, PANEL_LABEL_SIZE};
use crate::shell::theme::design_rems;
use controls::{
    LangSelectState, ModelComboboxState, ModelValue, ProfileOption, ProfileSelectState,
    TargetOption, TargetSelectState,
};
use loading_bar::TranslateLoadingBar;
use modes::{
    ModeSwitch, default_target, normalized_target_for_translate, placeholder_name, resolve_base,
    resolve_target,
};
pub(crate) use modes::{ResultsPanelMode, TargetProfileSelection};
use row::{
    EntryDeleteHandler, EntryEditHandler, EntryMouseDownHandler, EntryRetranslateHandler, LIST_GAP,
    row_height,
};
pub(crate) use row::{
    EntryRow, EntryRowColumn, EntryRowData, entry_base_column_selector, entry_content_selector,
    entry_row_selector, entry_target_column_selector, entry_text_box_selector,
};
pub(crate) use translate_bar::TranslatePayload;
use translate_bar::{TranslateBar, build_payload};

/// Stable persisted name of the Results panel. Once chosen,
/// never change it: saved Dock layouts key on it (owned by
/// the panel now; editor_view re-exports it for its seam).
pub(crate) const RESULTS_PANEL_NAME: &str = "ResultsPanel";
/// Debug selector for the Results panel slot (the dock gutter edge,
/// like the Styling panel).
pub(crate) const RESULTS_PANEL_SELECTOR: &str = "project-editor-results-panel";
/// Debug selector for the TRANSLATION header label (zoom gate).
pub(crate) const RESULTS_TRANSLATION_SELECTOR: &str = "project-editor-results-translation";
/// Debug selector for the Results card inside the dock slot.
pub(crate) const RESULTS_CARD_SELECTOR: &str = "project-editor-results-card";
/// Stable id of the virtualized entry list element.
const RESULTS_LIST_ID: &str = "results-entries";
/// Debug selector for the no-images copy (ED-06).
const RESULTS_EMPTY_SELECTOR: &str = "project-editor-results-empty";
/// Empty-list copy when the project has no images
/// (ui/src/panel/results.rs:723-733). A page without visible
/// entries leaves the list blank, as in Iced.
const EMPTY_NO_IMAGES: &str = "No images loaded. Open images to begin.";
/// Debug selector for the Edit-mode profile picker wrapper.
pub(crate) const PROFILE_PICKER_SELECTOR: &str = "results-profile-picker";
/// Debug selector wrapping the Edit-mode "+ New Profile" action.
pub(crate) const NEW_PROFILE_SELECTOR: &str = "results-new-profile";
/// Debug selector for the translate-mode base picker wrapper.
pub(crate) const BASE_PICKER_SELECTOR: &str = "results-base-picker";
/// Debug selector for the translate-mode target picker wrapper.
pub(crate) const TARGET_PICKER_SELECTOR: &str = "results-target-picker";
/// Debug selector for the compact translation-failure row.
pub(crate) const FAILURES_ROW_SELECTOR: &str = "results-translation-failures";
/// Debug selector wrapping the Retry failed action.
pub(crate) const RETRY_FAILED_BUTTON_SELECTOR: &str = "results-retry-failed";

/// Semantic events the panel reports to its owner (the
/// editor). Selection is reported by stable EntryId, never
/// by index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResultsPanelEvent {
    /// The selected entry changed (None when the selection
    /// cleared because its entry left the visible list).
    SelectionChanged(Option<EntryId>),
    /// The selected entry was activated (double-click or
    /// keyboard confirm).
    EntryActivated(EntryId),
    /// The translate bar's Translate button was pressed.
    /// The payload snapshots the session selection and this
    /// panel's language/base/target at click time; the
    /// editor forwards it to the translate run (#133).
    TranslateRequested(TranslatePayload),
    /// A single-entry retranslate was requested for a
    /// visible entry (the seam the per-row actions in #130
    /// and the editor's RetranslateEntry action in #124
    /// dispatch through), with the same payload snapshot.
    RetranslateRequested {
        /// The visible entry to retranslate.
        entry: EntryId,
        /// The dispatch snapshot for the run.
        payload: TranslatePayload,
    },
    /// The failed-count row's Retry failed action was pressed
    /// (#297). The editor retries exactly the last run's
    /// retained failures under its retained target snapshot;
    /// the panel owns no dispatch state for it.
    RetryFailedRequested,
    /// The not-connected translate bar's gear was pressed
    /// (RES-03, #448). The panel owns no settings dialog
    /// handle; the editor routes the intent to the shell-owned
    /// Settings dialog on the Translation tab, matching the
    /// legacy `SettingsOpenTab` jump.
    TranslationSettingsRequested,
    /// The model dropdown's "Manage models..." footer was
    /// pressed (RES-04, #449), the legacy `ManageModelsOpen`
    /// intent. The panel owns no dialog handle; the editor
    /// forwards it to the shell-owned Manage Models dialog.
    ManageModelsRequested,
}

/// The Results panel entity: retained list state over the
/// shared ProjectModel.
pub(crate) struct ResultsPanel {
    model: Entity<ProjectModel>,
    /// The shared shell-owned translation session (#99,
    /// #102): the model picker reads its groups/selection
    /// and writes picks back through it. Panels built
    /// without one (skeleton tests) hold an ephemeral empty
    /// session, which renders as not connected.
    session: Entity<TranslationSession>,
    /// Current panel mode (Edit/Translate). Switching never
    /// recreates the fields below, so per-mode state is
    /// preserved across round trips.
    mode: ResultsPanelMode,
    /// Retained target language for translate dispatches
    /// (legacy translate_lang), seeded with the first
    /// language of the picker list.
    translate_lang: SharedString,
    /// Stored base profile choice; None means "follow the
    /// selected profile" (resolved by resolve_base).
    base: Option<ProfileId>,
    /// Stored target selection; an AutoPlaceholder names
    /// the not-yet-created "{Lang}(auto)" profile.
    target: TargetProfileSelection,
    /// Retained Edit-mode profile picker state.
    profile_select: Entity<ProfileSelectState>,
    /// Retained translate-mode base picker state.
    base_select: Entity<ProfileSelectState>,
    /// Retained translate-mode target picker state.
    target_select: Entity<TargetSelectState>,
    /// Retained target-language picker state.
    lang_select: Entity<LangSelectState>,
    /// Retained merged model combobox state.
    model_combobox: Entity<ModelComboboxState>,
    /// Last measured translate-bar content width (RES-05): the
    /// Iced bar stacks below its 360 design-px breakpoint and
    /// shares one row above it. The bar writes the width from
    /// prepaint; render reads it and the bar asks for one more
    /// frame when the measured width crosses the breakpoint
    /// (the viewer toolbar's one-frame-lag measurement pattern).
    translate_bar_width: Rc<Cell<Option<Pixels>>>,
    /// Picker items last pushed to the profile/base selects;
    /// the sync guard compares against the model so ordinary
    /// frames write nothing.
    synced_profiles: Vec<ProfileOption>,
    /// Target options last pushed to the target select.
    synced_target_options: Vec<TargetOption>,
    /// Model groups last pushed to the combobox.
    synced_model_groups: Vec<ModelGroup>,
    /// Model selection last pushed to the combobox.
    synced_model_selection: Option<ModelValue>,
    /// Set by the session observer (selection changes carry
    /// no session event) and by refused or base-changing
    /// picks (no model event re-derives the target options);
    /// the next frame's sync guard consumes it.
    controls_dirty: bool,
    focus_handle: FocusHandle,
    scroll_handle: VirtualListScrollHandle,
    /// Visible-entry snapshot in model order, rebuilt on
    /// model events. The virtual list indexes into this.
    rows: Vec<EntryRowData>,
    /// Selected entry by stable id (never an index).
    selected: Option<EntryId>,
    /// Per-entry failures of the last translation run,
    /// pushed by the editor before it paints this panel (the
    /// run is editor-owned; the panel never reads it). Drives
    /// the compact failed-count row and its retry action.
    failures: Vec<EntryFailure>,
    /// Whole-project bulk-busy gate for the retry action,
    /// pushed alongside the failures: true while any OCR,
    /// pipeline, translate, segment, style, inpaint, or
    /// export run owns the project (legacy bulk-action gate).
    bulk_busy: bool,
    /// Whether a translation run is currently in flight,
    /// pushed by the editor beside the bulk gate. Renders
    /// the animated 4px loading bar under the list (legacy
    /// `state.translating()`); the bar is independent of the
    /// button gate, which uses the wider bulk-busy flag.
    translating: bool,
    /// Open panel edit session, if any (#131): the single
    /// draft buffer for this panel, created on open and
    /// taken out on close (see edit.rs). Never created in
    /// render; the draft reaches the model only on commit.
    edit_session: Option<PanelEditSession>,
    /// Bumped on every snapshot rebuild; the size-cache key
    /// half that is not the rem size or the list width.
    snapshot_version: u64,
    /// Width of the list viewport from the last prepaint
    /// (None before the first frame): rows are measured at
    /// this width, and a width change invalidates the table.
    measured_width: Option<Pixels>,
    /// Cached VirtualList size table keyed by (snapshot
    /// version, rem size, list width): rebuilt only when a
    /// model event changes the snapshot, the application zoom
    /// changes, or the Dock resizes the panel, never per frame.
    /// The row heights themselves are measured from the text
    /// system (row::row_height, issue #377).
    cached_sizes: Option<(u64, Pixels, Pixels, Rc<Vec<Size<Pixels>>>)>,
    _subscriptions: Vec<Subscription>,
}

/// The session's current selection as a combobox value,
/// when both ids are set and still offered by the groups.
fn current_model_selection(
    provider_id: &str,
    model_id: &str,
    groups: &[ModelGroup],
) -> Option<ModelValue> {
    if provider_id.is_empty() || model_id.is_empty() {
        return None;
    }
    let value = ModelValue::new(provider_id, model_id);
    controls::model_value_present(groups, &value).then_some(value)
}

/// Legacy status line after the "+ New Profile" action
/// (`src/app/profile.rs` `handle_create`): the new profile is
/// selected, then reported as `Profile: {name} (created)`.
pub(crate) fn profile_created_status(name: &str) -> String {
    format!("Profile: {name} (created)")
}

/// The refusal Iced writes when a pick would make the base and
/// target the same profile (`handle_base_select` /
/// `handle_target_select` in `src/app/translation.rs`): the
/// pick is dropped and the previous selection kept.
pub(crate) const BASE_TARGET_CONFLICT_STATUS: &str = "Base and target must differ.";

/// Legacy status line after a successful base pick
/// (`handle_base_select`): `Base: {name}`.
pub(crate) fn base_selected_status(name: &str) -> String {
    format!("Base: {name}")
}

/// Legacy status line after a successful target pick
/// (`handle_target_select`): `Target: {resolved label}`.
pub(crate) fn target_selected_status(label: &str) -> String {
    format!("Target: {label}")
}

/// Legacy status line after the Edit-mode profile picker
/// selects (`src/app/profile.rs` `handle_select`):
/// `Profile: {name}`.
pub(crate) fn profile_selected_status(name: &str) -> String {
    format!("Profile: {name}")
}

impl ResultsPanel {
    /// Build the panel on an ephemeral empty translation
    /// session (no providers connected). Production panels
    /// use with_session with the shell-owned session handle;
    /// this remains the skeleton/test seam from #125.
    pub(crate) fn new(
        window: &mut Window,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let session = cx.new(|_| TranslationSession::default());
        Self::with_session(window, model, session, cx)
    }

    /// Build the panel bound to the shared project model and
    /// the shell-owned translation session. Retained picker
    /// states are created once here from the model's initial
    /// profiles and the session's initial catalog/selection;
    /// afterwards the sync guard keeps them aligned by value
    /// (see sync_controls).
    pub(crate) fn with_session(
        window: &mut Window,
        model: Entity<ProjectModel>,
        session: Entity<TranslationSession>,
        cx: &mut Context<Self>,
    ) -> Self {
        let translate_lang = SharedString::from(controls::LANGUAGES[0]);
        let target = default_target(translate_lang.as_str());
        let rows = Self::build_rows(&model, ResultsPanelMode::Edit, None, &target, cx);
        let (profile_items, selected_id, base_id, target_items, target_resolved) = {
            let state = model.read(cx);
            let project = state.project();
            let items = controls::profile_options(&project.profiles);
            let selected = project.profiles.selected_id();
            let base = resolve_base(None, &project.profiles);
            let placeholder = placeholder_name(translate_lang.as_str());
            let targets = controls::target_options(&project.profiles, Some(base), &placeholder);
            let resolved = resolve_target(
                &default_target(translate_lang.as_str()),
                &project.profiles,
                base,
            );
            (items, selected, base, targets, resolved)
        };
        let profile_ix = profile_items
            .iter()
            .position(|option| option.id == selected_id)
            .map(IndexPath::new);
        let base_ix = profile_items
            .iter()
            .position(|option| option.id == base_id)
            .map(IndexPath::new);
        let target_ix = target_items
            .iter()
            .position(|option| option.selection == target_resolved)
            .map(IndexPath::new);
        let profile_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(profile_items.clone()),
                profile_ix,
                window,
                cx,
            )
        });
        let base_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(profile_items.clone()),
                base_ix,
                window,
                cx,
            )
        });
        let target_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(target_items.clone()),
                target_ix,
                window,
                cx,
            )
        });
        let lang_items: Vec<SharedString> = controls::LANGUAGES
            .iter()
            .map(|lang| SharedString::from(*lang))
            .collect();
        let lang_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(lang_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let model_groups: Vec<ModelGroup> = session.read(cx).model_groups().to_vec();
        let model_selection = {
            let state = session.read(cx);
            current_model_selection(state.selected_id(), state.selected_model(), &model_groups)
        };
        let model_indices: Vec<IndexPath> = model_selection
            .as_ref()
            .and_then(|value| controls::model_selected_index(&model_groups, value))
            .into_iter()
            .collect();
        let model_combobox = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(controls::model_option_groups(&model_groups)),
                model_indices,
                window,
                cx,
            )
            .searchable(true)
        });

        let mut subscriptions: Vec<Subscription> = Vec::new();
        subscriptions.push(cx.observe(&model, |_this, _model, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(
            &model,
            window,
            |this, _model, _event: &ModelEvent, window, cx| {
                this.rebuild(cx);
                this.sync_controls(window, cx);
                cx.notify();
            },
        ));
        subscriptions.push(cx.observe(&session, |this, _session, cx| {
            this.controls_dirty = true;
            cx.notify();
        }));
        subscriptions.push(cx.subscribe_in(
            &session,
            window,
            |this, _session, _event, window, cx| {
                this.sync_controls(window, cx);
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &profile_select,
            window,
            move |this, _state, event, _window, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.apply_profile_pick(*id, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &base_select,
            window,
            move |this, _state, event, _window, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.apply_base_pick(*id, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &target_select,
            window,
            move |this, _state, event, _window, cx| {
                if let SelectEvent::Confirm(Some(selection)) = event {
                    this.apply_target_pick(selection.clone(), cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &lang_select,
            window,
            move |this, _state, event, _window, cx| {
                if let SelectEvent::Confirm(Some(lang)) = event {
                    this.apply_lang_pick(lang.clone(), cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &model_combobox,
            window,
            move |this, _state, event, _window, cx| {
                if let ComboboxEvent::Change(values) = event
                    && let Some(value) = values.first()
                {
                    this.apply_model_pick(value.clone(), cx);
                }
            },
        ));

        Self {
            model,
            session,
            mode: ResultsPanelMode::Edit,
            translate_lang,
            base: None,
            target,
            profile_select,
            base_select,
            target_select,
            lang_select,
            model_combobox,
            translate_bar_width: Rc::new(Cell::new(None)),
            synced_profiles: profile_items,
            synced_target_options: target_items,
            synced_model_groups: model_groups,
            synced_model_selection: model_selection,
            controls_dirty: false,
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle: VirtualListScrollHandle::new(),
            rows,
            selected: None,
            failures: Vec::new(),
            bulk_busy: false,
            translating: false,
            edit_session: None,
            snapshot_version: 0,
            measured_width: None,
            cached_sizes: None,
            _subscriptions: subscriptions,
        }
    }

    /// The shared project model this panel renders from.
    #[cfg(test)]
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// Current panel mode (Edit/Translate).
    #[cfg(test)]
    pub(crate) fn mode(&self) -> ResultsPanelMode {
        self.mode
    }

    /// Retained target language for translate dispatches.
    #[cfg(test)]
    pub(crate) fn translate_lang(&self) -> &SharedString {
        &self.translate_lang
    }

    /// The retained Edit-mode profile picker state.
    #[cfg(test)]
    pub(crate) fn profile_select(&self) -> &Entity<ProfileSelectState> {
        &self.profile_select
    }

    /// The retained translate-mode base picker state.
    #[cfg(test)]
    pub(crate) fn base_select(&self) -> &Entity<ProfileSelectState> {
        &self.base_select
    }

    /// The retained translate-mode target picker state.
    #[cfg(test)]
    pub(crate) fn target_select(&self) -> &Entity<TargetSelectState> {
        &self.target_select
    }

    /// The retained merged model combobox state.
    #[cfg(test)]
    pub(crate) fn model_combobox(&self) -> &Entity<ModelComboboxState> {
        &self.model_combobox
    }

    /// Effective base profile for translate mode: the stored
    /// choice while it exists, else the selected profile.
    /// Legacy renders no base picker without images, so
    /// this reads None for an empty project.
    pub(crate) fn base_profile(&self, cx: &App) -> Option<ProfileId> {
        let state = self.model.read(cx);
        let project = state.project();
        if project.image_count() == 0 {
            return None;
        }
        Some(resolve_base(self.base, &project.profiles))
    }

    /// Effective target selection (a matured placeholder
    /// reads as its real profile).
    pub(crate) fn target_profile(&self, cx: &App) -> TargetProfileSelection {
        let state = self.model.read(cx);
        let project = state.project();
        let base = resolve_base(self.base, &project.profiles);
        resolve_target(&self.target, &project.profiles, base)
    }

    /// The retained visible-entry snapshot, in model order.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> &[EntryRowData] {
        &self.rows
    }

    /// Number of visible entries in the snapshot.
    #[cfg(test)]
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The selected entry, by stable id. None until the user
    /// (or a caller on the user's behalf) selects one, or
    /// when the selected entry left the visible list and no
    /// successor remained.
    pub(crate) fn selected_entry(&self) -> Option<EntryId> {
        self.selected
            .filter(|id| self.rows.iter().any(|row| row.id == *id))
    }

    /// Mirror a selection owned elsewhere (the editor fans
    /// viewer clicks and selection clears out here, issue
    /// #259) without emitting SelectionChanged. The editor
    /// already owns that update and a second event would
    /// loop back into it; ids outside the visible snapshot
    /// are ignored, like select_entry, and None always
    /// clears the highlight. A changed mirror reveals the
    /// row too (issue #296): the viewer selected an entry,
    /// so its Results row must be reachable without the user
    /// hunting for it, exactly like legacy scroll_to_row.
    pub(crate) fn set_selected_entry(&mut self, selected: Option<EntryId>, cx: &mut Context<Self>) {
        let selected = selected.filter(|id| self.row_ix(*id).is_some());
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
            if let Some(id) = selected {
                self.scroll_to_entry(id);
            }
        }
    }

    /// Snapshot position of an entry, if visible. Positions
    /// are display coordinates only; identity is the EntryId.
    fn row_ix(&self, id: EntryId) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    /// Snapshot rows from committed model state: every
    /// visible entry in model order. Edit mode carries the
    /// selected profile's name and display text
    /// (Project::display_text: profile translation, OCR
    /// fallback); Translate mode carries the resolved base and
    /// target columns, mirroring the legacy two-box row
    /// (ui/src/panel/results.rs:295-312). Base text falls back
    /// to the OCR text; an untranslated target stays empty so
    /// the missing translation is visible (RES-01, #380).
    fn build_rows(
        model: &Entity<ProjectModel>,
        mode: ResultsPanelMode,
        stored_base: Option<ProfileId>,
        stored_target: &TargetProfileSelection,
        cx: &App,
    ) -> Vec<EntryRowData> {
        let model = model.read(cx);
        let project = model.project();
        let profiles = &project.profiles;
        match mode {
            ResultsPanelMode::Edit => {
                let profile_name = SharedString::from(profiles.selected().name.clone());
                project
                    .visible_entries()
                    .map(|entry| {
                        EntryRowData::edit(
                            entry.id,
                            profile_name.clone(),
                            project.display_text(entry),
                        )
                    })
                    .collect()
            }
            ResultsPanelMode::Translate => {
                let base = resolve_base(stored_base, profiles);
                let target = resolve_target(stored_target, profiles, base);
                let base_name = SharedString::from(
                    profiles
                        .iter()
                        .find(|profile| profile.id == base)
                        .map(|profile| profile.name.clone())
                        .unwrap_or_else(|| "—".to_string()),
                );
                // Legacy target resolution: an existing profile
                // shows its name and translation; an unmatured
                // placeholder shows its virtual name with empty
                // text, and a stale id reads as "—".
                let (target_name, target_id) = match &target {
                    TargetProfileSelection::Existing(id) => (
                        SharedString::from(
                            profiles
                                .iter()
                                .find(|profile| profile.id == *id)
                                .map(|profile| profile.name.clone())
                                .unwrap_or_else(|| "—".to_string()),
                        ),
                        profiles
                            .iter()
                            .any(|profile| profile.id == *id)
                            .then_some(*id),
                    ),
                    TargetProfileSelection::AutoPlaceholder(name) => {
                        match profiles.find_by_name(name) {
                            Some(id) => (
                                SharedString::from(
                                    profiles
                                        .iter()
                                        .find(|profile| profile.id == id)
                                        .map(|profile| profile.name.clone())
                                        .unwrap_or_else(|| name.clone()),
                                ),
                                Some(id),
                            ),
                            None => (SharedString::from(name.clone()), None),
                        }
                    }
                };
                project
                    .visible_entries()
                    .map(|entry| {
                        let base_text = project
                            .resolved_text_for(base, entry.id)
                            .unwrap_or(entry.text.as_str());
                        let target_text = target_id
                            .and_then(|id| {
                                profiles
                                    .iter()
                                    .find(|profile| profile.id == id)
                                    .and_then(|profile| profile.translation_of(entry.id))
                            })
                            .unwrap_or("");
                        EntryRowData::translate(
                            entry.id,
                            EntryRowColumn::new(base_name.clone(), base_text),
                            EntryRowColumn::new(target_name.clone(), target_text),
                        )
                    })
                    .collect()
            }
        }
    }
    /// Rebuild the snapshot from the model and reconcile the
    /// selection: a surviving selected id keeps the selection
    /// wherever it moved (stable across reorder); a deleted
    /// selection advances to the entry now at its old
    /// position, else the last entry, else None.
    fn rebuild(&mut self, cx: &mut App) {
        let old_rows = std::mem::take(&mut self.rows);
        let new_rows = Self::build_rows(&self.model, self.mode, self.base, &self.target, cx);
        if let Some(selected) = self.selected {
            if !new_rows.iter().any(|row| row.id == selected) {
                let old_ix = old_rows.iter().position(|row| row.id == selected);
                self.selected = old_ix
                    .and_then(|ix| new_rows.get(ix).or_else(|| new_rows.last()))
                    .map(|row| row.id);
            }
        }
        self.rows = new_rows;
        self.snapshot_version = self.snapshot_version.wrapping_add(1);
        self.cached_sizes = None;
        // External invalidation (#131): an edit session
        // whose entry left the snapshot (deleted, project
        // replaced) is dropped uncommitted; focus-lost
        // restore lands on this panel's root handle.
        let orphaned = self
            .edit_session
            .as_ref()
            .is_some_and(|session| !self.rows.iter().any(|row| row.id == session.entry()));
        if orphaned {
            self.edit_session = None;
        }
    }

    /// The VirtualList size table for the current snapshot,
    /// cached behind Rc and keyed by (snapshot version, rem
    /// size, list width) so ordinary frames clone the handle
    /// only. Each row height is measured from the text system
    /// at the row's real width (row::row_height, issue #377);
    /// a changed rem size (application zoom) or Dock width
    /// re-measures. While an edit session is open its row is
    /// patched with the draft's own content height every frame,
    /// so the editing row grows with what is typed.
    fn item_sizes(&mut self, window: &mut Window, cx: &App) -> Rc<Vec<Size<Pixels>>> {
        let rem = window.rem_size();
        let list_width = self
            .measured_width
            .filter(|width| *width > px(0.0))
            .unwrap_or_else(|| px(f32::from(rem) * 20.0));
        let stale = !matches!(
            &self.cached_sizes,
            Some((version, cached_rem, cached_width, _))
                if *version == self.snapshot_version
                    && *cached_rem == rem
                    && *cached_width == list_width
        );
        if stale {
            let mut sizes = Vec::with_capacity(self.rows.len());
            for row in &self.rows {
                sizes.push(size(list_width, row_height(window, row, list_width)));
            }
            self.cached_sizes = Some((self.snapshot_version, rem, list_width, Rc::new(sizes)));
        }
        let cached = {
            let (_, _, _, sizes) = self.cached_sizes.as_ref().expect("size table built above");
            sizes.clone()
        };
        let Some(session) = &self.edit_session else {
            return cached;
        };
        let Some(ix) = self.rows.iter().position(|row| row.id == session.entry()) else {
            return cached;
        };
        let draft = session.state().read(cx).value();
        let height = edit::edit_row_height(window, draft.as_str(), list_width);
        let mut patched = (*cached).clone();
        patched[ix] = size(list_width, height);
        Rc::new(patched)
    }

    /// Select an entry by stable id, emitting
    /// SelectionChanged when the selection actually changes.
    /// Ids outside the visible snapshot are ignored: the
    /// selection can never point at an entry that is not
    /// rendered.
    pub(crate) fn select_entry(&mut self, id: EntryId, cx: &mut Context<Self>) {
        if self.row_ix(id).is_none() {
            return;
        }
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.emit(ResultsPanelEvent::SelectionChanged(Some(id)));
            cx.notify();
        }
    }

    /// Activate an entry: select it, then emit
    /// EntryActivated. Double-click and keyboard confirm
    /// both funnel here.
    pub(crate) fn activate_entry(&mut self, id: EntryId, cx: &mut Context<Self>) {
        if self.row_ix(id).is_none() {
            return;
        }
        self.select_entry(id, cx);
        cx.emit(ResultsPanelEvent::EntryActivated(id));
        cx.notify();
    }

    /// Reveal an entry through the scroll handle (offsets
    /// come from the size table; no custom measurement). A
    /// fully visible row never moves; an off-screen row
    /// centers in the viewport. This is the legacy
    /// scroll_to_row policy (measure, no jump when visible,
    /// otherwise center), so the viewer can reveal a row
    /// without disorienting a list the user is reading.
    /// Unknown ids are silent no-ops.
    pub(crate) fn scroll_to_entry(&self, id: EntryId) {
        let Some(ix) = self.row_ix(id) else {
            return;
        };
        if self.row_is_fully_visible(ix) {
            return;
        }
        self.scroll_handle
            .scroll_to_item(ix, ScrollStrategy::Center);
    }

    /// Content-space geometry of row `ix` in the same size table
    /// the virtual list scrolls against: its origin (the list's
    /// 8px gap between preceding rows included, issue #377), its
    /// card height, and the gap that follows it (zero on the
    /// last row, exactly like the VirtualList size layout).
    fn row_metrics(&self, ix: usize) -> Option<(Pixels, Pixels, Pixels)> {
        let (_, rem, _, sizes) = self.cached_sizes.as_ref()?;
        let row = sizes.get(ix)?;
        let gap = row::row_gap(*rem);
        let mut origin = px(0.0);
        for size in &sizes[..ix] {
            origin += size.height + gap;
        }
        let trailing = if ix + 1 == sizes.len() { px(0.0) } else { gap };
        Some((origin, row.height, trailing))
    }

    /// Whether the snapshot row at `ix` is fully inside the
    /// list viewport. The size table is the same one the
    /// virtual list scrolls against, so row origin + current
    /// scroll offset + viewport height is the geometry the
    /// legacy measurement read from the row and panel bounds.
    /// Offsets are negative as the list scrolls down.
    fn row_is_fully_visible(&self, ix: usize) -> bool {
        let Some((top, height, _)) = self.row_metrics(ix) else {
            return false;
        };
        let viewport_height = self.scroll_handle.bounds().size.height;
        if viewport_height <= px(0.0) {
            return false;
        }
        let offset = self.scroll_handle.offset().y;
        top + offset >= px(0.0) && top + height + offset <= viewport_height
    }

    /// Switch the panel mode. Entering Translate seeds the
    /// base from the selected profile (legacy
    /// handle_panel_mode) and normalizes the stored target;
    /// language, base, and target are retained fields and
    /// survive the switch unchanged in either direction.
    pub(crate) fn set_mode(&mut self, mode: ResultsPanelMode, cx: &mut Context<Self>) {
        // Legacy handle_panel_mode reports the mode before it
        // checks for a real switch, so re-clicking the active
        // tab still writes the status line (RES-06, #383).
        self.model
            .update(cx, |model, cx| model.set_status(mode.status_line(), cx));
        if self.mode == mode {
            return;
        }
        // Editing is forbidden in Translate mode
        // (legacy parity): commit any open draft first
        // (#131), focus follows the mode switch itself.
        if mode == ResultsPanelMode::Translate && self.edit_session.is_some() {
            self.commit_edit_session_deferred(cx);
        }
        if mode == ResultsPanelMode::Translate {
            let (has_images, selected_id, stored_base) = {
                let state = self.model.read(cx);
                let project = state.project();
                (
                    project.image_count() > 0,
                    project.profiles.selected_id(),
                    self.base,
                )
            };
            let base = resolve_base(stored_base, &self.model.read(cx).project().profiles);
            if has_images && stored_base.is_none() {
                self.base = Some(selected_id);
            }
            let profiles_snapshot = self.model.read(cx).project().profiles.clone();
            self.target = normalized_target_for_translate(
                &self.target.clone(),
                &profiles_snapshot,
                base,
                self.translate_lang.as_str(),
            );
        }
        self.mode = mode;
        // Rows are mode-specific: Edit shows the selected
        // profile, Translate the base/target columns.
        self.rebuild(cx);
        cx.notify();
    }

    /// Set the retained target language. A still-virtual
    /// target placeholder follows the language (legacy
    /// handle_translate_lang); an existing-profile target is
    /// left alone.
    pub(crate) fn set_translate_lang(
        &mut self,
        lang: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let lang: SharedString = lang.into();
        if lang == self.translate_lang {
            return;
        }
        self.translate_lang = lang;
        if matches!(self.target, TargetProfileSelection::AutoPlaceholder(_)) {
            self.target = default_target(self.translate_lang.as_str());
        }
        self.rebuild(cx);
        cx.notify();
    }

    /// Base picker commitment (legacy `handle_base_select` in
    /// `src/app/translation.rs`): store the choice and report
    /// `Base: {name}`. A pick that would equal the current
    /// target is refused with `Base and target must differ.`
    /// and both selections are kept — a base pick never
    /// rewrites the target (RES-06, #383). Unknown ids and a
    /// project without images are silent no-ops, like Iced.
    pub(crate) fn apply_base_pick(&mut self, id: ProfileId, cx: &mut Context<Self>) {
        // Picker interaction commits any open edit draft
        // first (#131 blur-by-interaction; see edit.rs).
        self.commit_edit_session_deferred(cx);
        let picked = {
            let state = self.model.read(cx);
            let project = state.project();
            if project.image_count() == 0 {
                return;
            }
            let Some(picked) = project
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .map(|profile| profile.name.clone())
            else {
                return;
            };
            picked
        };
        let conflict = match &self.target {
            TargetProfileSelection::Existing(target) => *target == id,
            TargetProfileSelection::AutoPlaceholder(placeholder) => {
                placeholder.as_str() == picked.as_str()
            }
        };
        if conflict {
            self.refuse_base_target_pick(cx);
            return;
        }
        let changed = self.base != Some(id);
        self.base = Some(id);
        self.model.update(cx, |model, cx| {
            model.set_status(base_selected_status(&picked), cx)
        });
        if changed {
            // The target options drop the new base and offer
            // the previous one again; the drift guard
            // re-derives them on the next frame.
            self.controls_dirty = true;
            self.rebuild(cx);
        }
        cx.notify();
    }

    /// Target picker commitment (legacy `handle_target_select`
    /// in `src/app/translation.rs`): resolve a virtual
    /// placeholder that now names a real profile, refuse a
    /// target that equals the base with the legacy status
    /// line, and report every accepted pick as
    /// `Target: {label}` (RES-06, #383). Unknown ids and a
    /// project without images are silent no-ops, like Iced.
    pub(crate) fn apply_target_pick(
        &mut self,
        selection: TargetProfileSelection,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit_session_deferred(cx);
        let Some(base) = self.base_profile(cx) else {
            return;
        };
        let base_name = {
            let state = self.model.read(cx);
            state
                .project()
                .profiles
                .iter()
                .find(|profile| profile.id == base)
                .map(|profile| profile.name.clone())
        };
        match &selection {
            TargetProfileSelection::Existing(id) => {
                if *id == base {
                    self.refuse_base_target_pick(cx);
                    return;
                }
                let exists = self
                    .model
                    .read(cx)
                    .project()
                    .profiles
                    .iter()
                    .any(|profile| profile.id == *id);
                if !exists {
                    return;
                }
            }
            TargetProfileSelection::AutoPlaceholder(placeholder) => {
                if base_name.as_deref() == Some(placeholder.as_str()) {
                    self.refuse_base_target_pick(cx);
                    return;
                }
            }
        }
        let resolved = match &selection {
            TargetProfileSelection::AutoPlaceholder(placeholder) => {
                let state = self.model.read(cx);
                match state.project().profiles.find_by_name(placeholder) {
                    Some(id) if id != base => TargetProfileSelection::Existing(id),
                    _ => selection.clone(),
                }
            }
            _ => selection.clone(),
        };
        let label = match &resolved {
            TargetProfileSelection::Existing(id) => self
                .model
                .read(cx)
                .project()
                .profiles
                .iter()
                .find(|profile| profile.id == *id)
                .map(|profile| profile.name.clone())
                .unwrap_or_default(),
            TargetProfileSelection::AutoPlaceholder(name) => name.clone(),
        };
        let changed = self.target != resolved;
        self.target = resolved;
        self.model.update(cx, |model, cx| {
            model.set_status(target_selected_status(&label), cx)
        });
        if changed {
            self.rebuild(cx);
        }
        cx.notify();
    }

    /// Refuse a pick that would make base and target the same
    /// profile, as Iced does: report the legacy line, keep both
    /// selections, and re-align the retained pickers on the
    /// next frame (a Select confirm has already moved the
    /// rejected value into its own state).
    fn refuse_base_target_pick(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.set_status(BASE_TARGET_CONFLICT_STATUS, cx)
        });
        self.controls_dirty = true;
        cx.notify();
    }

    /// Language picker commitment.
    pub(crate) fn apply_lang_pick(&mut self, lang: SharedString, cx: &mut Context<Self>) {
        self.commit_edit_session_deferred(cx);
        self.set_translate_lang(lang, cx);
    }

    /// The Edit-mode "+ New Profile" action (legacy
    /// `UiEvent::ProfileCreate` -> `profile::handle_create`):
    /// commit any open edit draft first (it belongs to the
    /// pre-create selected profile), create a fresh
    /// empty profile under the model's next available name,
    /// select it on the shared model, and report the legacy
    /// status wording. Returns the new profile id; the model
    /// events rebuild the row snapshot and the sync guard
    /// re-aligns the picker by value.
    pub(crate) fn create_profile(&mut self, cx: &mut Context<Self>) -> ProfileId {
        self.commit_edit_session_deferred(cx);
        let name = self.model.read(cx).project().profiles.next_available_name();
        let id = self.model.update(cx, |model, cx| {
            let id = model.create_profile(name.as_str(), cx);
            model.select_profile(id, cx);
            model.set_status(profile_created_status(&name), cx);
            id
        });
        cx.notify();
        id
    }

    /// Profile picker commitment: commit any open edit
    /// draft first (it belongs to the pre-pick selected
    /// profile), then select on the shared model and report
    /// the legacy `Profile: {name}` status (RES-06, #383).
    /// The model event rebuilds the row snapshot and the sync
    /// guard re-aligns this picker by value; unknown ids and a
    /// project without images are silent no-ops, like Iced.
    pub(crate) fn apply_profile_pick(&mut self, id: ProfileId, cx: &mut Context<Self>) {
        self.commit_edit_session_deferred(cx);
        let picked = {
            let state = self.model.read(cx);
            let project = state.project();
            if project.image_count() == 0 {
                return;
            }
            let Some(picked) = project
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .map(|profile| profile.name.clone())
            else {
                return;
            };
            picked
        };
        self.model.update(cx, |model, cx| {
            model.select_profile(id, cx);
            model.set_status(profile_selected_status(&picked), cx);
        });
    }

    /// Model combobox commitment: select provider+model on
    /// the shared session in one step (its merged-picker
    /// behavior; no notification when unchanged).
    pub(crate) fn apply_model_pick(&mut self, value: ModelValue, cx: &mut Context<Self>) {
        self.commit_edit_session_deferred(cx);
        self.session.update(cx, |session, cx| {
            session.select_model(value.provider_id.clone(), value.model_id.clone(), cx);
        });
    }

    /// The dispatch payload for the current session
    /// selection and retained language/base/target, or None
    /// while no provider/model is selected. The editor reads
    /// this through the handle when its Translate actions
    /// fire (#124/#133).
    pub(crate) fn translate_payload(&self, cx: &App) -> Option<TranslatePayload> {
        let (provider_id, model_id) = {
            let session = self.session.read(cx);
            (
                session.selected_id().to_string(),
                session.selected_model().to_string(),
            )
        };
        build_payload(
            &provider_id,
            &model_id,
            self.translate_lang.clone(),
            self.base_profile(cx),
            self.target_profile(cx),
        )
    }

    /// Whether the Translate action and per-row
    /// Retranslate controls are available: entries exist, a
    /// dispatch payload can be built, and no bulk run owns
    /// the project (legacy `has_entries && !is_bulk_busy()`
    /// for the bar, `!is_bulk_busy()` for the row action).
    fn can_translate(&self, cx: &App) -> bool {
        !self.bulk_busy && !self.rows.is_empty() && self.translate_payload(cx).is_some()
    }

    /// Dispatch a batch translate through the panel event
    /// seam. Silent no-op while no payload can be built or a
    /// bulk run owns the project (the button is disabled in
    /// the same state, so this only guards stale calls).
    pub(crate) fn request_translate(&mut self, cx: &mut Context<Self>) {
        if self.bulk_busy {
            return;
        }
        if let Some(payload) = self.translate_payload(cx) {
            cx.emit(ResultsPanelEvent::TranslateRequested(payload));
        }
    }

    /// Report the not-connected translate bar's gear press
    /// (RES-03): the editor asks the shell to open Settings on
    /// the Translation tab instead of leaving the sentence as a
    /// dead end.
    pub(crate) fn request_translation_settings(&mut self, cx: &mut Context<Self>) {
        cx.emit(ResultsPanelEvent::TranslationSettingsRequested);
    }

    /// Report the model dropdown's "Manage models..." footer
    /// press (RES-04): the editor asks the shell to open the
    /// retained Manage Models dialog, matching the legacy
    /// dropdown footer's `ManageModelsOpen` intent.
    pub(crate) fn request_manage_models(&mut self, cx: &mut Context<Self>) {
        cx.emit(ResultsPanelEvent::ManageModelsRequested);
    }

    /// Dispatch a single-entry retranslate for a visible
    /// entry. Unknown entries and a missing payload are
    /// silent no-ops, matching the row/selection guards.
    pub(crate) fn request_retranslate(&mut self, entry: EntryId, cx: &mut Context<Self>) {
        if self.bulk_busy || self.row_ix(entry).is_none() {
            return;
        }
        if let Some(payload) = self.translate_payload(cx) {
            cx.emit(ResultsPanelEvent::RetranslateRequested { entry, payload });
        }
    }

    /// Replace the failure snapshot, bulk-busy gate and
    /// translating flag pushed by the editor before painting
    /// this panel. `bulk_busy` disables Translate and
    /// Retranslate; `translating` draws the animated loading
    /// bar (RES-02). Notifies only on an actual change; the
    /// editor calls this every frame, so an unchanged run must
    /// stay write-free.
    pub(crate) fn set_translation_failures(
        &mut self,
        failures: Vec<EntryFailure>,
        bulk_busy: bool,
        translating: bool,
        cx: &mut Context<Self>,
    ) {
        if self.failures != failures
            || self.bulk_busy != bulk_busy
            || self.translating != translating
        {
            self.failures = failures;
            self.bulk_busy = bulk_busy;
            self.translating = translating;
            cx.notify();
        }
    }

    /// Retained per-entry failures of the last translation run.
    pub(crate) fn translation_failures(&self) -> &[EntryFailure] {
        &self.failures
    }

    /// The Retry failed action is available while the run has
    /// retained failures and no bulk run owns the project.
    pub(crate) fn retry_failed_enabled(&self) -> bool {
        !self.failures.is_empty() && !self.bulk_busy
    }

    /// Dispatch the Retry failed intent through the panel event
    /// seam. The editor re-checks the run's busy state and
    /// retained target at dispatch, so a stale click is safe.
    pub(crate) fn request_retry_failed(&mut self, cx: &mut Context<Self>) {
        if self.retry_failed_enabled() {
            cx.emit(ResultsPanelEvent::RetryFailedRequested);
        }
    }

    /// Compact failed-count row: how many lines the last run
    /// could not store, plus the bulk-busy-gated Retry failed
    /// action. Rendered whenever failures are retained, in
    /// either mode, above the list.
    fn render_failure_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let failed = self.translation_failures().len();
        let retry_enabled = self.retry_failed_enabled();
        let panel = cx.entity();
        let retry = Button::new("results-retry-failed")
            .small()
            .label("Retry failed")
            .disabled(!retry_enabled)
            .on_click(move |_event, _window, cx| {
                panel.update(cx, |this, cx| this.request_retry_failed(cx));
            });
        div()
            .debug_selector(|| FAILURES_ROW_SELECTOR.to_string())
            .flex()
            .items_center()
            .gap_2()
            .rounded(cx.theme().radius)
            .bg(crate::shell::theme::panel_field_bg())
            .px_2()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().warning)
                    .child(format!("{failed} line(s) failed to translate.")),
            )
            .child(
                div()
                    .debug_selector(|| RETRY_FAILED_BUTTON_SELECTOR.to_string())
                    .child(retry),
            )
    }

    /// Delete one visible entry through the model (the per-row
    /// trash button, legacy `EntryToolbar(Delete)`), clearing the
    /// selection when it pointed at that entry. Unknown ids are
    /// silent no-ops; the model event rebuilds the row snapshot.
    pub(crate) fn delete_entry(&mut self, entry: EntryId, cx: &mut Context<Self>) -> bool {
        if self.row_ix(entry).is_none() {
            return false;
        }
        let removed = self
            .model
            .update(cx, |model, cx| model.delete_entry(entry, cx));
        if removed {
            if self.selected == Some(entry) {
                self.selected = None;
                cx.emit(ResultsPanelEvent::SelectionChanged(None));
            }
            cx.notify();
        }
        removed
    }

    /// Align the retained picker states with the model and
    /// session by value. Runs from the model/session
    /// subscriptions (window in hand) and from the render
    /// drift guard when controls_dirty is set (event-less
    /// session selections and refused or base-changing
    /// picks). Snapshot
    /// comparisons keep ordinary notifications write-free:
    /// items are replaced only when the underlying lists
    /// change, and selections only when the committed value
    /// actually differs, so the guard cannot feedback into
    /// the pick subscriptions (programmatic sets emit no
    /// Confirm/Change, and the kit preserves selections by
    /// value across set_items).
    fn sync_controls(&mut self, window: &mut Window, cx: &mut App) {
        let (options, selected_id, base_id, target_items, target_resolved) = {
            let state = self.model.read(cx);
            let project = state.project();
            let options = controls::profile_options(&project.profiles);
            let selected = project.profiles.selected_id();
            let base = resolve_base(self.base, &project.profiles);
            let placeholder = placeholder_name(self.translate_lang.as_str());
            let targets = controls::target_options(&project.profiles, Some(base), &placeholder);
            let resolved = resolve_target(&self.target, &project.profiles, base);
            (options, selected, base, targets, resolved)
        };
        if options != self.synced_profiles {
            self.synced_profiles = options.clone();
            let base_options = options.clone();
            self.profile_select.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(options), window, cx);
            });
            self.base_select.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(base_options), window, cx);
            });
        }
        if self.profile_select.read(cx).selected_value() != Some(&selected_id) {
            self.profile_select.update(cx, |state, cx| {
                state.set_selected_value(&selected_id, window, cx);
            });
        }
        if self.base_select.read(cx).selected_value() != Some(&base_id) {
            self.base_select.update(cx, |state, cx| {
                state.set_selected_value(&base_id, window, cx);
            });
        }
        if target_items != self.synced_target_options {
            let items = target_items.clone();
            self.target_select.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(items), window, cx);
            });
            self.synced_target_options = target_items;
        }
        if self.target_select.read(cx).selected_value() != Some(&target_resolved) {
            self.target_select.update(cx, |state, cx| {
                state.set_selected_value(&target_resolved, window, cx);
            });
        }
        if self.lang_select.read(cx).selected_value() != Some(&self.translate_lang) {
            let lang = self.translate_lang.clone();
            self.lang_select.update(cx, |state, cx| {
                state.set_selected_value(&lang, window, cx);
            });
        }
        let (groups, selection) = {
            let state = self.session.read(cx);
            let groups = state.model_groups().to_vec();
            let selection =
                current_model_selection(state.selected_id(), state.selected_model(), &groups);
            (groups, selection)
        };
        if groups != self.synced_model_groups || selection != self.synced_model_selection {
            let items = controls::model_option_groups(&groups);
            let values: Vec<ModelValue> = selection.clone().into_iter().collect();
            self.model_combobox.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(items), window, cx);
                state.set_selected_values(&values, window, cx);
            });
            self.synced_model_groups = groups;
            self.synced_model_selection = selection;
        }
    }

    /// Row press reported by EntryRow: left press selects and
    /// double-click activates (#125). Pressing a different row
    /// commits any open draft first. A single press on the
    /// Edit-mode text box never reaches here: its own handler
    /// opens the editor (RES-07, #384), and row chrome no
    /// longer opens it on a double-click - Iced's results row
    /// only selects, while the editor opens from the current
    /// box.
    fn handle_row_mouse_down(
        &mut self,
        id: EntryId,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_entry() != Some(id) && self.edit_session.is_some() {
            self.commit_edit_session_deferred(cx);
        }
        if event.click_count >= 2 {
            self.activate_entry(id, cx);
        } else {
            self.select_entry(id, cx);
        }
    }

    /// Select the snapshot entry at `ix` (clamped) and scroll
    /// it to the top of the viewport.
    fn select_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let id = row.id;
        self.select_entry(id, cx);
        self.scroll_handle.scroll_to_item(ix, ScrollStrategy::Top);
    }

    /// Move the selection by `delta` rows (clamped at both
    /// ends; with no selection, forward starts at the first
    /// row and backward at the last).
    fn move_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected_entry().and_then(|id| self.row_ix(id));
        let next = match current {
            Some(ix) => (ix as i32 + delta).clamp(0, self.rows.len() as i32 - 1) as usize,
            None if delta < 0 => self.rows.len() - 1,
            None => 0,
        };
        self.select_ix(next, cx);
    }

    /// Keyboard contract for the focused panel: arrows and
    /// Home/End/Page keys move the selection (scrolling with
    /// it), Enter activates the selected entry. The panel is
    /// a Tab stop; rows themselves are not focus targets.
    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // While an edit session is open the textarea owns
        // the keyboard (caret keys, Enter newline, Ctrl+Enter
        // or Escape commit - see edit.rs); panel navigation
        // stands down so arrows never move selection
        // mid-edit. The exception is focus resting on this
        // panel root itself (clicked panel chrome):
        // Enter/Escape at panel level still commit the open
        // draft instead of landing on a dead keyboard.
        if self.edit_session.is_some() {
            match event.keystroke.key.as_str() {
                "escape" | "enter" | "return" => {
                    self.commit_edit_session_deferred(cx);
                }
                _ => {}
            }
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(1, cx),
            "up" => self.move_selection(-1, cx),
            "page-down" => self.move_selection(10, cx),
            "page-up" => self.move_selection(-10, cx),
            "home" => self.select_ix(0, cx),
            "end" => self.select_ix(self.rows.len().saturating_sub(1), cx),
            "enter" | "return" => {
                if let Some(id) = self.selected_entry() {
                    self.activate_entry(id, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<ResultsPanelEvent> for ResultsPanel {}

impl EventEmitter<PanelEvent> for ResultsPanel {}

impl Focusable for ResultsPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ResultsPanel {
    fn panel_name(&self) -> &'static str {
        RESULTS_PANEL_NAME
    }
}

impl Panel for ResultsPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Results"))
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Results")
    }

    /// The Iced shell is a card, not a dock tab: the panel draws its
    /// own TRANSLATION header inside the card, so the dock must not add
    /// a second title bar (nor its ellipsis menu) above it.
    fn title_bar(&self, _cx: &App) -> bool {
        false
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for ResultsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Drift guard for the event-less session selection
        // path (see sync_controls): the subscriptions do the
        // ordinary work, this only consumes the dirty flag.
        if self.controls_dirty {
            self.sync_controls(window, cx);
            self.controls_dirty = false;
        }
        let muted = cx.theme().muted_foreground;
        let has_images = self.model.read(cx).project().image_count() > 0;
        let connected = !self.session.read(cx).connected_ids().is_empty();
        let can_translate = self.can_translate(cx);
        let panel_entity = cx.entity();
        let mut root = div()
            .id(RESULTS_PANEL_SELECTOR)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event, _window, cx| {
                this.on_key_down(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event, _window, cx| {
                    // Click-away commit (#131): presses that
                    // reach the panel root (chrome, padding,
                    // controls that do not stop propagation)
                    // commit any open draft. Row presses stop
                    // propagation in their handler; presses
                    // inside the editor are stopped by the
                    // editor wrapper (see edit.rs).
                    if this.edit_session.is_some() {
                        this.commit_edit_session_deferred(cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .gap_2()
            .p(px(10.0));
        // Header: TRANSLATION label plus the segmented mode
        // switch, always visible in both modes (legacy
        // profile_header). The switch reports through the
        // panel entity; set_mode retains every per-mode
        // field, so toggling loses nothing.
        let mode_panel = panel_entity.clone();
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| RESULTS_TRANSLATION_SELECTOR.to_string())
                        .text_size(PANEL_LABEL_SIZE)
                        .text_color(muted)
                        .child("TRANSLATION"),
                )
                .child(div().flex_1())
                .child(ModeSwitch::new(
                    self.mode,
                    Rc::new(move |mode, _window, cx| {
                        mode_panel.update(cx, |this, cx| this.set_mode(mode, cx));
                    }),
                )),
        );
        if self.mode == ResultsPanelMode::Edit {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(PANEL_LABEL_SIZE)
                            .text_color(muted)
                            .child("Profile"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| PROFILE_PICKER_SELECTOR.to_string())
                            .child(
                                Select::new(&self.profile_select)
                                    .placeholder("Profile...")
                                    .accessibility_label("Profile")
                                    .small()
                                    .w_full(),
                            ),
                    )
                    .child(
                        // Legacy "+ New Profile" footer of the
                        // profile dropdown (#268): the Select
                        // family has no footer slot, so the
                        // action sits beside the picker with the
                        // legacy wording and behavior.
                        div()
                            .debug_selector(|| NEW_PROFILE_SELECTOR.to_string())
                            .child(
                                Button::new("results-new-profile")
                                    .ghost()
                                    .small()
                                    .label("+ New Profile")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.create_profile(cx);
                                    })),
                            ),
                    ),
            );
        } else if has_images {
            // Translate mode without images renders no
            // pickers (legacy translate_profile_pickers).
            root = root.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(design_rems(10.0))
                                    .text_color(muted)
                                    .child("Base"),
                            )
                            .child(
                                div()
                                    .debug_selector(|| BASE_PICKER_SELECTOR.to_string())
                                    .child(
                                        Select::new(&self.base_select)
                                            .placeholder("Base...")
                                            .accessibility_label("Base profile")
                                            .small()
                                            .w_full(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(design_rems(10.0))
                                    .text_color(muted)
                                    .child("Target"),
                            )
                            .child(
                                div()
                                    .debug_selector(|| TARGET_PICKER_SELECTOR.to_string())
                                    .child(
                                        Select::new(&self.target_select)
                                            .placeholder("Target...")
                                            .accessibility_label("Target profile")
                                            .small()
                                            .w_full(),
                                    ),
                            ),
                    ),
            );
        }
        if !self.failures.is_empty() {
            root = root.child(self.render_failure_row(cx));
        }
        if self.rows.is_empty() {
            // Empty-state copy (ED-06): Iced shows it only before
            // any image loads; with images but no visible entries
            // the list stays blank instead of a catch-all line.
            if !has_images {
                root = root.child(
                    div().flex_1().min_h_0().child(
                        div()
                            .debug_selector(|| RESULTS_EMPTY_SELECTOR.to_string())
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(EMPTY_NO_IMAGES),
                    ),
                );
            }
        } else {
            let sizes = self.item_sizes(window, cx);
            // The render closure reads the same size table the
            // list scrolls against, so every row is exactly as
            // tall as its measured content.
            let row_sizes = sizes.clone();
            let panel = panel_entity.clone();
            let list_panel = panel.clone();
            let list = v_virtual_list(
                panel,
                RESULTS_LIST_ID,
                sizes,
                move |this, range, _window, cx| {
                    range
                        .map(|ix| {
                            let data = this.rows[ix].clone();
                            let selected = this.selected == Some(data.id);
                            let height = row_sizes[ix].height;
                            let entity = list_panel.clone();
                            let edit_panel = list_panel.clone();
                            let text_edit_panel = list_panel.clone();
                            let retranslate_panel = list_panel.clone();
                            let delete_panel = list_panel.clone();
                            let id = data.id;
                            // Legacy current-box press (RES-07, #384):
                            // one left press on the Edit-mode text box
                            // opens the panel editor. The row handler
                            // below still owns presses elsewhere on the
                            // row; the edit handler stops propagation so
                            // the same press never selects or reaches the
                            // panel-root click-away commit.
                            let text_edit: EntryEditHandler =
                                Rc::new(move |_event: &MouseDownEvent, window, cx| {
                                    text_edit_panel.update(cx, |this, cx| {
                                        this.start_panel_edit(id, window, cx);
                                    });
                                    cx.stop_propagation();
                                });
                            let retranslate_enabled = can_translate;
                            let retranslate: EntryRetranslateHandler =
                                Rc::new(move |_event: &ClickEvent, _window, cx| {
                                    retranslate_panel.update(cx, |this, cx| {
                                        this.request_retranslate(id, cx);
                                    });
                                });
                            let delete: EntryDeleteHandler =
                                Rc::new(move |_event: &ClickEvent, _window, cx| {
                                    delete_panel.update(cx, |this, cx| {
                                        this.delete_entry(id, cx);
                                    });
                                });
                            let handler: EntryMouseDownHandler =
                                Rc::new(move |event: &MouseDownEvent, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.handle_row_mouse_down(id, event, window, cx);
                                    });
                                    // The row handler owns row presses
                                    // (including any deferred draft commit
                                    // and double-click open); keep the
                                    // bubbling press off the panel root
                                    // mouse-down commit below.
                                    cx.stop_propagation();
                                });
                            // The editing row swaps its read-only
                            // presentation for the retained
                            // TextareaState (#131); other rows are
                            // unchanged EntryRow values.
                            let editing_state = match &this.edit_session {
                                Some(session) if session.entry() == id => {
                                    Some(session.state().clone())
                                }
                                _ => None,
                            };
                            match editing_state {
                                Some(state) => edit::render_edit_row(
                                    edit_panel,
                                    state,
                                    data.edit_profile_name()
                                        .expect("panel editing only exists in Edit mode")
                                        .clone(),
                                    height,
                                    id,
                                    cx,
                                ),
                                None => EntryRow::new(
                                    data,
                                    selected,
                                    height,
                                    handler,
                                    text_edit,
                                    retranslate,
                                    delete,
                                    retranslate_enabled,
                                )
                                .into_any_element(),
                            }
                        })
                        .collect()
                },
            )
            .track_scroll(&self.scroll_handle)
            // Iced spaces the results list by 8px; the VirtualList
            // adds the gap to each item's slot and its scroll math
            // (issue #377).
            .gap(design_rems(LIST_GAP))
            .size_full();
            // The container owns the viewport edge for the
            // scrollbar (base guide: relative parent, scrollbar as
            // an overlay child); the list itself draws no chrome.
            // It also publishes the list width the size table
            // measures rows at: the first frame measures at a
            // nominal width, this measurement re-sizes the rows on
            // the next frame (Dock resizes included).
            let width_panel = panel_entity.clone();
            root = root.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .on_children_prepainted(move |children, _window, cx| {
                        let Some(list_bounds) = children.first() else {
                            return;
                        };
                        let width = list_bounds.size.width;
                        if width <= px(0.0) {
                            return;
                        }
                        width_panel.update(cx, |this, cx| {
                            if this.measured_width != Some(width) {
                                this.measured_width = Some(width);
                                this.cached_sizes = None;
                                cx.notify();
                            }
                        });
                    })
                    .child(list)
                    .child(Scrollbar::vertical(&self.scroll_handle)),
            );
        }
        if self.translating {
            root = root.child(TranslateLoadingBar::new(cx.theme().primary));
        }
        if self.mode == ResultsPanelMode::Translate {
            let bar_panel = panel_entity.clone();
            let settings_panel = panel_entity.clone();
            let manage_panel = panel_entity.clone();
            root = root.child(TranslateBar::new(
                connected,
                self.model_combobox.clone(),
                self.lang_select.clone(),
                self.translate_bar_width.clone(),
                can_translate,
                Rc::new(move |_window, cx| {
                    bar_panel.update(cx, |this, cx| this.request_translate(cx));
                }),
                Rc::new(move |_window, cx| {
                    settings_panel.update(cx, |this, cx| this.request_translation_settings(cx));
                }),
                Rc::new(move |_window, cx| {
                    manage_panel.update(cx, |this, cx| this.request_manage_models(cx));
                }),
            ));
        }
        // Iced card chrome: rounded PANEL_BG inside the dock slot's
        // gutter. The focus/key handlers stay on the inner root so
        // row presses and the panel session keep working unchanged;
        // the outer wrapper is the panel slot (gutter edge), the card
        // wrapper is the rounded surface, exactly like Styling.
        let card = div()
            .debug_selector(|| RESULTS_CARD_SELECTOR.to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .rounded(px(EDITOR_CARD_RADIUS))
            .bg(crate::shell::theme::panel_bg())
            .child(root);
        div()
            .debug_selector(|| RESULTS_PANEL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .p(px(EDITOR_CARD_MARGIN))
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, ImageId, NewEntry, ProfileId, Project, Quad};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px,
        size,
    };

    use super::controls::ModelValue;
    use super::edit::panel_edit_selector;
    use super::loading_bar::TRANSLATE_LOADING_BAR_SELECTOR;
    use super::modes::{MODE_SWITCH_GROUP_SELECTOR, MODE_SWITCH_SELECTOR, MODE_SWITCH_WIDTH};
    use super::translate_bar::{
        TRANSLATE_BUTTON_SELECTOR, TRANSLATE_MANAGE_MODELS_SELECTOR,
        TRANSLATE_MODEL_COMBOBOX_SELECTOR, TRANSLATE_SETTINGS_BUTTON_SELECTOR, TranslatePayload,
    };
    use super::{
        FAILURES_ROW_SELECTOR, NEW_PROFILE_SELECTOR, RESULTS_EMPTY_SELECTOR,
        RESULTS_PANEL_SELECTOR, RESULTS_TRANSLATION_SELECTOR, RETRY_FAILED_BUTTON_SELECTOR,
        ResultsPanel, ResultsPanelEvent, ResultsPanelMode, TargetProfileSelection,
        entry_base_column_selector, entry_content_selector, entry_row_selector,
        entry_target_column_selector, profile_created_status,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::runs::translate::EntryFailure;

    /// Test observer for the panel's semantic events.
    struct Recorder {
        events: Vec<ResultsPanelEvent>,
        _subscriptions: Vec<gpui_kit::Subscription>,
    }

    impl Recorder {
        fn new(panel: &Entity<ResultsPanel>, cx: &mut gpui_kit::Context<Self>) -> Self {
            let subscribed = cx.subscribe(panel, |this, _panel, event: &ResultsPanelEvent, _cx| {
                this.events.push(event.clone());
            });
            Self {
                events: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    fn quad_at(y: f32) -> Quad {
        Quad {
            points: [[0.0, y], [10.0, y], [10.0, y + 10.0], [0.0, y + 10.0]],
        }
    }

    fn new_entry(text: &str, y: f32) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: quad_at(y),
        }
    }

    /// A model with one image holding `specs` (text, quad-y)
    /// appended in the given order.
    fn model_with_entries(
        cx: &mut TestAppContext,
        specs: &[(&str, f32)],
    ) -> (
        Entity<ProjectModel>,
        ImageId,
        Vec<easyscanlate_model::EntryId>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let entries: Vec<NewEntry> = specs.iter().map(|(text, y)| new_entry(text, *y)).collect();
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, entries, cx)
            })
            .expect("non-empty entry batch");
        (model, image_id, ids)
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<ResultsPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|window, cx| ResultsPanel::new(window, model, cx));
        (panel, vcx.clone())
    }

    /// A shell-style session with one connected provider
    /// (catalog fallback models usable immediately).
    fn session_on(
        cx: &mut TestAppContext,
    ) -> Entity<easyscanlate_translation_session::TranslationSession> {
        cx.update(|cx| {
            let mut settings = easyscanlate_settings::Settings::default();
            settings.connections.insert(
                "deepseek".to_string(),
                easyscanlate_settings::Connection {
                    api_key: "test-key".to_string(),
                    base_url: None,
                    model: None,
                },
            );
            cx.new(|_| {
                easyscanlate_translation_session::TranslationSession::from_settings(&settings)
            })
        })
    }

    fn panel_with_session_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
        session: Entity<easyscanlate_translation_session::TranslationSession>,
    ) -> (Entity<ResultsPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) =
            cx.add_window_view(|window, cx| ResultsPanel::with_session(window, model, session, cx));
        (panel, vcx.clone())
    }

    fn recorder_on(cx: &mut TestAppContext, panel: &Entity<ResultsPanel>) -> Entity<Recorder> {
        let panel = panel.clone();
        cx.new(move |cx| Recorder::new(&panel, cx))
    }

    /// (provider id, a model other than the selected one)
    /// from the session catalog, for pick assertions.
    fn other_model(
        cx: &mut TestAppContext,
        session: &Entity<easyscanlate_translation_session::TranslationSession>,
    ) -> (String, String) {
        session.update(cx, |session, _cx| {
            let provider = session.selected_id().to_string();
            let current = session.selected_model().to_string();
            let other = session
                .models()
                .iter()
                .find(|model| **model != current)
                .cloned()
                .expect("catalog provider offers more than one model");
            (provider, other)
        })
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    /// The retained status line the actions bar paints.
    fn model_status(model: &Entity<ProjectModel>, cx: &mut TestAppContext) -> String {
        model.update(cx, |model, _cx| model.status().to_string())
    }

    fn row_texts(cx: &mut TestAppContext, panel: &Entity<ResultsPanel>) -> Vec<String> {
        panel.update(cx, |panel, _cx| {
            panel
                .rows()
                .iter()
                .map(|row| {
                    row.edit_text()
                        .expect("Edit mode snapshot rows carry edit text")
                        .to_string()
                })
                .collect()
        })
    }

    /// `debug_bounds` requires a `'static` selector; row
    /// selectors are runtime strings, so tests leak one per
    /// row assertion (test-only, bounded by the row count
    /// each test creates).
    fn row_selector_static(id: easyscanlate_model::EntryId) -> &'static str {
        Box::leak(entry_row_selector(id).into_boxed_str())
    }

    fn column_selector_static(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    fn row_drawn(vcx: &mut VisualTestContext, id: easyscanlate_model::EntryId) -> bool {
        vcx.debug_bounds(row_selector_static(id)).is_some()
    }

    fn click_row(vcx: &mut VisualTestContext, id: easyscanlate_model::EntryId) {
        let bounds = vcx
            .debug_bounds(row_selector_static(id))
            .expect("row is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// Acceptance: rows render from ProjectModel and update
    /// on model events (EntryTextUpdated rebuilds the
    /// snapshot's display text in place).
    #[gpui_kit::test]
    fn rows_render_from_model_and_update_on_model_events(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_entries(
            cx,
            &[("alpha", 0.0), ("beta", 20.0), ("gamma\nsecond line", 40.0)],
        );
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        // The list width is measured during the first prepaint;
        // the second frame sizes rows at it.
        draw(&mut vcx);

        assert!(vcx.debug_bounds(RESULTS_PANEL_SELECTOR).is_some());
        assert!(row_drawn(&mut vcx, ids[0]));
        assert_eq!(
            row_texts(cx, &panel),
            vec!["alpha", "beta", "gamma\nsecond line"]
        );
        // Variable heights: the explicitly two-line entry is
        // taller than the one-line entries.
        let first = vcx
            .debug_bounds(row_selector_static(ids[0]))
            .expect("first row drawn");
        let third = vcx
            .debug_bounds(row_selector_static(ids[2]))
            .expect("third row drawn");
        assert!(
            third.size.height > first.size.height,
            "the two-line row is taller: {} vs {}",
            third.size.height,
            first.size.height
        );

        model.update(cx, |model, cx| {
            model.set_translation(ids[0], Some("updated alpha".to_string()), cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            row_texts(cx, &panel),
            vec!["updated alpha", "beta", "gamma\nsecond line"]
        );
        assert!(row_drawn(&mut vcx, ids[0]));
    }

    /// Acceptance (ED-06, #379): the Results list keeps Iced's
    /// empty-state split. Before any image loads it shows the
    /// no-images copy; a page without visible entries leaves the
    /// list blank instead of the port's single "No entries yet."
    /// catch-all line (ui/src/panel/results.rs:723-733).
    #[gpui_kit::test]
    fn empty_state_copy_only_covers_the_no_images_case(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (_panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        let panel = vcx
            .debug_bounds(RESULTS_PANEL_SELECTOR)
            .expect("results panel drawn");
        let empty = vcx
            .debug_bounds(RESULTS_EMPTY_SELECTOR)
            .expect("no images: the legacy copy draws");
        assert!(
            empty.top() > panel.top() && empty.left() >= panel.left(),
            "the copy sits inside the panel, below the header"
        );

        model.update(&mut vcx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        vcx.run_until_parked();
        draw(&mut vcx);

        assert!(
            vcx.debug_bounds(RESULTS_EMPTY_SELECTOR).is_none(),
            "a page without entries leaves the list blank, as in Iced"
        );
    }

    /// Issue #377 (ED-04): rows are sized by their measured
    /// content instead of a character-count estimate, and the
    /// list spaces them by Iced's 8px. A wrapped row is taller
    /// than a short one, adjacent rows leave exactly the gap,
    /// and each row's declared height equals its laid-out
    /// content plus the row's own padding - the overflow that
    /// used to clip long text into the next row.
    #[gpui_kit::test]
    fn rows_are_sized_to_content_and_spaced_by_the_list_gap(cx: &mut TestAppContext) {
        let long = "가나다라마바사아자차카타파하".repeat(30);
        let (model, _image, ids) = model_with_entries(cx, &[("short", 0.0), (long.as_str(), 20.0)]);
        let (_panel, mut vcx) = panel_on(cx, model);
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        // The first frame measures the list width in prepaint;
        // the second sizes rows at the measured width.
        draw(&mut vcx);
        draw(&mut vcx);

        let first = vcx
            .debug_bounds(row_selector_static(ids[0]))
            .expect("short row drawn");
        let second = vcx
            .debug_bounds(row_selector_static(ids[1]))
            .expect("wrapped row drawn");
        assert!(
            f32::from(second.size.height) > f32::from(first.size.height) + 1.0,
            "the wrapping row is taller: {} vs {}",
            second.size.height,
            first.size.height
        );
        // design_rems(8) at the 12px base font is 8px.
        let between = f32::from(second.top() - first.bottom());
        assert!(
            (between - 8.0).abs() <= 0.5,
            "rows are spaced by the 8px list gap: {between}"
        );
        for (id, row) in [(ids[0], first), (ids[1], second)] {
            let content = vcx
                .debug_bounds(column_selector_static(entry_content_selector(id)))
                .expect("row content drawn");
            // Row padding is design_rems(14) on each side at the
            // 12px base font.
            let inner = f32::from(row.size.height) - 28.0;
            assert!(
                (f32::from(content.size.height) - inner).abs() <= 1.0,
                "row {id:?} is exactly as tall as its content: content {} vs inner {inner}",
                content.size.height
            );
        }
    }

    /// Issue #377 (ED-04): the in-place editor row grows with
    /// the draft instead of scrolling inside a fixed slot.
    #[gpui_kit::test]
    fn editing_row_grows_with_the_draft(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model);
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        draw(&mut vcx);
        draw(&mut vcx);

        vcx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.start_panel_edit(ids[0], window, cx));
        });
        draw(&mut vcx);
        draw(&mut vcx);
        // The editing row replaces the read-only row element and
        // carries the panel-edit selector instead.
        let editor_selector = column_selector_static(panel_edit_selector(ids[0]));
        let opened = vcx
            .debug_bounds(editor_selector)
            .expect("editor row drawn")
            .size
            .height;

        let editor = panel
            .update(cx, |panel, _cx| panel.edit_state())
            .expect("edit session open");
        vcx.update(|window, cx| {
            editor.update(cx, |state, cx| {
                state.set_value("alpha\none\ntwo\nthree\nfour".to_string(), window, cx);
            });
        });
        // `set_value` is deliberately silent (no InputEvent::Change),
        // so request the re-render the panel's Change subscription
        // triggers while the user types; the size table then
        // re-measures the editing row from the draft.
        panel.update(cx, |_panel, cx| cx.notify());
        cx.run_until_parked();
        draw(&mut vcx);
        draw(&mut vcx);
        let grown = vcx
            .debug_bounds(editor_selector)
            .expect("grown editor row drawn")
            .size
            .height;
        assert!(
            f32::from(grown) > f32::from(opened) + 30.0,
            "the editing row grows with its draft: {opened} -> {grown}"
        );
    }

    /// TH-01 zoom gate: the panel's overline label is a design rem, so
    /// at a 24px base font its laid-out line box is twice the 12px one
    /// instead of staying at a literal 11px while the row chrome grows.
    #[gpui_kit::test]
    fn header_label_tracks_rem_zoom(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (_panel, mut vcx) = panel_on(cx, model);
        let height_at = |vcx: &mut VisualTestContext, rem: f32| {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            draw(vcx);
            vcx.debug_bounds(RESULTS_TRANSLATION_SELECTOR)
                .expect("TRANSLATION label is drawn")
                .size
                .height
        };
        let base = f32::from(height_at(&mut vcx, 12.0));
        let zoomed = f32::from(height_at(&mut vcx, 24.0));
        assert!(base > 0.0, "label has a line box: {base}");
        let ratio = zoomed / base;
        assert!(
            (ratio - 2.0).abs() < 0.05,
            "24px base font should double the label box: {zoomed} vs {base}"
        );
    }

    /// TH-04: the Edit|Translate switch keeps Iced's fixed 180px
    /// pill and renders it as a bordered segmented well (not a bare
    /// TabBar row).
    #[gpui_kit::test]
    fn mode_switch_keeps_legacy_pill_width_and_group_surface(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (_panel, mut vcx) = panel_on(cx, model);
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        draw(&mut vcx);

        let switch = vcx
            .debug_bounds(MODE_SWITCH_SELECTOR)
            .expect("mode switch is drawn");
        let group = vcx
            .debug_bounds(MODE_SWITCH_GROUP_SELECTOR)
            .expect("mode switch group well is drawn");
        let legacy_width = MODE_SWITCH_WIDTH.0 * 12.0;
        assert!(
            (f32::from(switch.size.width) - legacy_width).abs() < 1.0,
            "Edit|Translate is the legacy scale::s(180) pill: {switch:?}"
        );
        assert!(
            (f32::from(group.size.width) - legacy_width).abs() < 1.0,
            "the group well fills the fixed pill width: {group:?}"
        );
        assert!(
            f32::from(group.size.height) > f32::from(group.size.width) * 0.1,
            "the well has the segmented row's height: {group:?}"
        );
    }

    /// Acceptance: selection is stable across reorder (it is
    /// an EntryId, not an index), and deleting the selected
    /// entry advances to the successor at its old position.
    #[gpui_kit::test]
    fn selection_is_stable_across_reorder_and_delete(cx: &mut TestAppContext) {
        // Append out of vertical order on purpose: reorder by
        // position must change every row's index.
        let (model, image_id, ids) = model_with_entries(
            cx,
            &[("first appended", 60.0), ("second", 10.0), ("third", 30.0)],
        );
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.select_entry(ids[0], cx));
        cx.run_until_parked();
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[0]));

        model.update(cx, |model, cx| {
            model.reorder_entries_for_image(image_id, cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            row_texts(cx, &panel),
            vec!["second", "third", "first appended"],
            "reorder applied to the snapshot"
        );
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[0]), "selection followed the EntryId");

        model.update(cx, |model, cx| {
            model.delete_entry(ids[0], cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(row_texts(cx, &panel), vec!["second", "third"]);
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(
            selected,
            Some(ids[2]),
            "deleted tail selection takes the new last entry"
        );
    }

    /// Row press selects and emits SelectionChanged once;
    /// activation emits EntryActivated for the same entry.
    #[gpui_kit::test]
    fn click_selects_and_activation_emits(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = {
            let panel = panel.clone();
            cx.new(move |cx| Recorder::new(&panel, cx))
        };
        draw(&mut vcx);

        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);

        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[1]));
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![ResultsPanelEvent::SelectionChanged(Some(ids[1]))]
        );

        panel.update(cx, |panel, cx| panel.activate_entry(ids[1], cx));
        cx.run_until_parked();
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![
                ResultsPanelEvent::SelectionChanged(Some(ids[1])),
                ResultsPanelEvent::EntryActivated(ids[1]),
            ],
            "activation does not re-emit an unchanged selection"
        );
    }

    /// Acceptance: 1,000 entries stay virtualized - only the
    /// visible range draws - and scroll_to_entry reaches a
    /// never-rendered row through the size table.
    #[gpui_kit::test]
    fn thousand_rows_virtualize_and_scroll(cx: &mut TestAppContext) {
        let specs: Vec<(String, f32)> = (0..1000)
            .map(|i| (format!("entry {i}"), i as f32 * 20.0))
            .collect();
        let spec_refs: Vec<(&str, f32)> =
            specs.iter().map(|(text, y)| (text.as_str(), *y)).collect();
        let (model, _image, ids) = model_with_entries(cx, &spec_refs);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        let count = panel.update(cx, |panel, _cx| panel.row_count());
        assert_eq!(count, 1000);
        assert!(row_drawn(&mut vcx, ids[0]), "first row drawn");
        assert!(
            !row_drawn(&mut vcx, ids[999]),
            "last row not drawn before scrolling (virtualized)"
        );

        panel.update(cx, |panel, _cx| panel.scroll_to_entry(ids[999]));
        for _ in 0..4 {
            draw(&mut vcx);
        }
        assert!(
            row_drawn(&mut vcx, ids[999]),
            "last row drawn after scroll_to_entry"
        );
    }

    /// Acceptance (#296): a mirrored viewer selection
    /// reveals its Results row through scroll_to_entry - an
    /// off-screen row centers, an already visible row never
    /// moves - matching the legacy scroll_to_row policy.
    #[gpui_kit::test]
    fn mirrored_selection_reveals_off_screen_rows_only(cx: &mut TestAppContext) {
        let specs: Vec<(String, f32)> = (0..200)
            .map(|i| (format!("entry {i}"), i as f32 * 20.0))
            .collect();
        let spec_refs: Vec<(&str, f32)> =
            specs.iter().map(|(text, y)| (text.as_str(), *y)).collect();
        let (model, _image, ids) = model_with_entries(cx, &spec_refs);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        let target: usize = 100;
        assert!(
            !row_drawn(&mut vcx, ids[target]),
            "target row starts outside the drawn range"
        );
        let before = panel.update(cx, |panel, _cx| panel.scroll_handle.offset().y);

        // The editor mirrors a viewer click through
        // set_selected_entry, so this is the viewer path.
        panel.update(cx, |panel, cx| {
            panel.set_selected_entry(Some(ids[target]), cx);
        });
        for _ in 0..4 {
            draw(&mut vcx);
        }
        assert!(row_drawn(&mut vcx, ids[target]), "revealed row drawn");
        let (offset, viewport, origin, slot_height) = panel.update(cx, |panel, _cx| {
            let (origin, height, gap) = panel
                .row_metrics(target)
                .expect("render built the size table");
            (
                f32::from(panel.scroll_handle.offset().y),
                f32::from(panel.scroll_handle.bounds().size.height),
                f32::from(origin),
                // The VirtualList centers the whole slot (the row
                // plus the gap that follows it), like its own size
                // layout does.
                f32::from(height + gap),
            )
        });
        assert!(
            offset < f32::from(before),
            "the list scrolled to the revealed row: {before:?} -> {offset}"
        );
        let row_center = origin + slot_height / 2.0 + offset;
        assert!(
            (row_center - viewport / 2.0).abs() <= 1.0,
            "an off-screen row centers in the viewport: row center {row_center}, viewport center {}",
            viewport / 2.0
        );

        // A row already on screen never moves the list.
        panel.update(cx, |panel, cx| {
            panel.set_selected_entry(Some(ids[target - 1]), cx);
        });
        for _ in 0..2 {
            draw(&mut vcx);
        }
        let after = panel.update(cx, |panel, _cx| f32::from(panel.scroll_handle.offset().y));
        assert_eq!(after, offset, "an already-visible row does not jump");
    }

    /// Acceptance (#126): the mode switch preserves the
    /// retained language/base/target across an
    /// Edit -> Translate -> Edit round trip.
    #[gpui_kit::test]
    fn mode_switch_preserves_language_base_and_target(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let korean = model.update(cx, |model, cx| model.create_profile("Korean", cx));
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model.clone(), session);
        draw(&mut vcx);

        panel.update(cx, |panel, cx| {
            panel.set_translate_lang("Korean", cx);
            panel.apply_base_pick(ProfileId(0), cx);
            panel.apply_target_pick(TargetProfileSelection::Existing(korean), cx);
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        let (mode, lang, base, target) = panel.update(cx, |panel, cx| {
            (
                panel.mode(),
                panel.translate_lang().clone(),
                panel.base_profile(cx),
                panel.target_profile(cx),
            )
        });
        assert_eq!(mode, ResultsPanelMode::Translate);
        assert_eq!(lang.as_str(), "Korean");
        assert_eq!(base, Some(ProfileId(0)));
        assert_eq!(target, TargetProfileSelection::Existing(korean));

        panel.update(cx, |panel, cx| panel.set_mode(ResultsPanelMode::Edit, cx));
        draw(&mut vcx);
        let (mode, lang, base, target) = panel.update(cx, |panel, cx| {
            (
                panel.mode(),
                panel.translate_lang().clone(),
                panel.base_profile(cx),
                panel.target_profile(cx),
            )
        });
        assert_eq!(mode, ResultsPanelMode::Edit);
        assert_eq!(lang.as_str(), "Korean", "language survives the round trip");
        assert_eq!(base, Some(ProfileId(0)), "base survives the round trip");
        assert_eq!(
            target,
            TargetProfileSelection::Existing(korean),
            "target survives the round trip"
        );
    }

    /// Acceptance (RES-01, #380): Translate mode shows the
    /// base and target profiles as two labelled columns per
    /// row, matching the legacy two-box row
    /// (ui/src/panel/results.rs:295-312); the Base picker
    /// re-renders the list, base text falls back to OCR, and
    /// an untranslated target stays empty.
    #[gpui_kit::test]
    fn translate_rows_show_base_and_target_columns(cx: &mut TestAppContext) {
        let (model, _image, ids) =
            model_with_entries(cx, &[("OCR alpha", 0.0), ("OCR beta", 20.0)]);
        let base = model.update(cx, |model, cx| model.create_profile("Base", cx));
        let target = model.update(cx, |model, cx| model.create_profile("Target", cx));
        let third = model.update(cx, |model, cx| model.create_profile("Third", cx));
        model.update(cx, |model, cx| {
            model.select_profile(base, cx);
            model.set_translation(ids[0], Some("base alpha".to_string()), cx);
            model.select_profile(target, cx);
            model.set_translation(ids[0], Some("target alpha".to_string()), cx);
            model.select_profile(third, cx);
            model.set_translation(ids[0], Some("third alpha".to_string()), cx);
        });
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model.clone(), session);
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
            panel.apply_base_pick(base, cx);
            panel.apply_target_pick(TargetProfileSelection::Existing(target), cx);
        });
        draw(&mut vcx);

        let rows = panel.update(cx, |panel, _cx| {
            panel
                .rows()
                .iter()
                .map(|row| {
                    let (base, target) = row
                        .translate_columns()
                        .expect("Translate rows carry columns");
                    (
                        base.name.to_string(),
                        base.text.to_string(),
                        target.name.to_string(),
                        target.text.to_string(),
                    )
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            rows[0],
            (
                "Base".to_string(),
                "base alpha".to_string(),
                "Target".to_string(),
                "target alpha".to_string(),
            ),
            "each row carries the base and target label plus its own text"
        );
        assert_eq!(
            rows[1].1, "OCR beta",
            "the base box falls back to the OCR text"
        );
        assert_eq!(
            rows[1].3, "",
            "an untranslated target stays empty instead of echoing the source"
        );
        assert!(row_drawn(&mut vcx, ids[0]));

        // Both columns are drawn, base left of target, sharing
        // the row width.
        let base_bounds = vcx
            .debug_bounds(column_selector_static(entry_base_column_selector(ids[0])))
            .expect("base column is drawn");
        let target_bounds = vcx
            .debug_bounds(column_selector_static(entry_target_column_selector(ids[0])))
            .expect("target column is drawn");
        assert!(
            base_bounds.center().x < target_bounds.center().x,
            "base column sits left of the target column"
        );
        assert!(
            (f32::from(base_bounds.size.width) - f32::from(target_bounds.size.width)).abs() < 1.0,
            "both columns share the row width equally"
        );

        // Picking a different base re-renders the list: the
        // Default profile has no translation, so its box shows
        // the OCR fallback.
        panel.update(cx, |panel, cx| panel.apply_base_pick(ProfileId(0), cx));
        draw(&mut vcx);
        let (name, text) = panel.update(cx, |panel, _cx| {
            let (base, _) = panel.rows()[0]
                .translate_columns()
                .expect("Translate rows carry columns");
            (base.name.to_string(), base.text.to_string())
        });
        assert_eq!(name, "Default", "the base picker renames the column");
        assert_eq!(text, "OCR alpha", "the base box follows the picked profile");

        // The target picker re-renders the list too.
        panel.update(cx, |panel, cx| {
            panel.apply_target_pick(TargetProfileSelection::Existing(third), cx)
        });
        draw(&mut vcx);
        let (name, text) = panel.update(cx, |panel, _cx| {
            let (_, target) = panel.rows()[0]
                .translate_columns()
                .expect("Translate rows carry columns");
            (target.name.to_string(), target.text.to_string())
        });
        assert_eq!(name, "Third", "the target picker renames the column");
        assert_eq!(
            text, "third alpha",
            "the target box follows the picked profile"
        );

        // Edit mode returns to the single profile column.
        panel.update(cx, |panel, cx| panel.set_mode(ResultsPanelMode::Edit, cx));
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(column_selector_static(entry_base_column_selector(ids[0])))
                .is_none(),
            "Edit rows have no base/target columns"
        );
        assert_eq!(row_texts(cx, &panel)[0], "third alpha");
    }

    /// Acceptance (RES-06, #383): a pick that would make the
    /// base and target the same profile is refused with Iced's
    /// status line and keeps both selections instead of
    /// rewriting the target, and every accepted pick and mode
    /// switch writes the legacy status line. The retained
    /// pickers snap back to the committed values after a
    /// refused pick (a Select confirm already moved the
    /// rejected value into its own state).
    #[gpui_kit::test]
    fn pickers_refuse_base_target_conflict_and_report_status(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let base = model.update(cx, |model, cx| model.create_profile("Base", cx));
        let target = model.update(cx, |model, cx| model.create_profile("Target", cx));
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model.clone(), session);
        draw(&mut vcx);

        // Every mode switch reports the legacy wording, even a
        // re-click of the already-active tab (handle_panel_mode
        // writes the line before its no-op guard).
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx)
        });
        assert_eq!(
            model_status(&model, cx),
            "Translate mode: base → target.",
            "Translate mode reports the legacy status"
        );
        model.update(cx, |model, cx| model.set_status("scratch", cx));
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx)
        });
        assert_eq!(
            model_status(&model, cx),
            "Translate mode: base → target.",
            "a re-click of the active mode still reports it"
        );

        // Accepted picks report the chosen profile (legacy
        // "Base: {name}" / "Target: {label}").
        panel.update(cx, |panel, cx| panel.apply_base_pick(base, cx));
        assert_eq!(model_status(&model, cx), "Base: Base");
        panel.update(cx, |panel, cx| {
            panel.apply_target_pick(TargetProfileSelection::Existing(target), cx)
        });
        assert_eq!(model_status(&model, cx), "Target: Target");

        // The Select commits its own value before it reports
        // the confirm (a picker click shows the rejected
        // profile while the panel refuses it).
        let base_select = panel.update(cx, |panel, _cx| panel.base_select().clone());
        vcx.update(|window, cx| {
            base_select.update(cx, |state, cx| {
                state.set_selected_value(&target, window, cx);
            });
        });

        // Picking the current target as base is refused, not
        // silently accepted with the target rewritten.
        panel.update(cx, |panel, cx| panel.apply_base_pick(target, cx));
        assert_eq!(model_status(&model, cx), "Base and target must differ.");
        let (base_now, target_now) = panel.update(cx, |panel, cx| {
            (panel.base_profile(cx), panel.target_profile(cx))
        });
        assert_eq!(base_now, Some(base), "the refused base pick keeps the base");
        assert_eq!(
            target_now,
            TargetProfileSelection::Existing(target),
            "the refused base pick never rewrites the target"
        );

        // The next frame re-aligns the base picker to the
        // committed base.
        draw(&mut vcx);
        let shown = base_select.update(cx, |state, _cx| state.selected_value().copied());
        assert_eq!(shown, Some(base), "the base picker snaps back");

        // The same refusal applies to a target equal to the
        // base (stale confirms still route through this seam).
        panel.update(cx, |panel, cx| {
            panel.apply_target_pick(TargetProfileSelection::Existing(base), cx)
        });
        assert_eq!(model_status(&model, cx), "Base and target must differ.");
        let target_now = panel.update(cx, |panel, cx| panel.target_profile(cx));
        assert_eq!(
            target_now,
            TargetProfileSelection::Existing(target),
            "the refused target pick keeps the target"
        );

        // Unknown ids are silent no-ops with no status write.
        panel.update(cx, |panel, cx| {
            panel.apply_base_pick(ProfileId(999), cx);
            panel.apply_target_pick(TargetProfileSelection::Existing(ProfileId(999)), cx);
        });
        assert_eq!(
            model_status(&model, cx),
            "Base and target must differ.",
            "unknown ids leave the status untouched"
        );
        let (base_now, target_now) = panel.update(cx, |panel, cx| {
            (panel.base_profile(cx), panel.target_profile(cx))
        });
        assert_eq!(base_now, Some(base));
        assert_eq!(target_now, TargetProfileSelection::Existing(target));

        // The Edit-mode profile pick reports "Profile: {name}"
        // and selects on the model.
        panel.update(cx, |panel, cx| panel.apply_profile_pick(base, cx));
        assert_eq!(model_status(&model, cx), "Profile: Base");
        let selected = model.update(cx, |model, _cx| model.project().profiles.selected_id());
        assert_eq!(selected, base, "the profile pick writes through");

        // Edit mode reports its legacy line on every switch.
        panel.update(cx, |panel, cx| panel.set_mode(ResultsPanelMode::Edit, cx));
        assert_eq!(model_status(&model, cx), "Edit mode: single profile.");
        model.update(cx, |model, cx| model.set_status("scratch", cx));
        panel.update(cx, |panel, cx| panel.set_mode(ResultsPanelMode::Edit, cx));
        assert_eq!(
            model_status(&model, cx),
            "Edit mode: single profile.",
            "a re-click of the active mode still reports it"
        );
    }

    /// Acceptance (#126): a language pick re-points a still
    /// virtual target placeholder at the new language.
    #[gpui_kit::test]
    fn language_pick_updates_the_virtual_placeholder(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut _vcx) = panel_with_session_on(cx, model, session);
        panel.update(cx, |panel, cx| panel.apply_lang_pick("Japanese".into(), cx));
        let target = panel.update(cx, |panel, cx| panel.target_profile(cx));
        assert_eq!(
            target,
            TargetProfileSelection::AutoPlaceholder("Japanese(auto)".to_string())
        );
    }

    /// Acceptance (#126): pickers reflect the selected
    /// profile and the session model selection. A profile
    /// pick writes through to the model and the picker
    /// follows by value; an external session selection
    /// lands in the combobox on the next frame.
    #[gpui_kit::test]
    fn pickers_reflect_profile_and_session_selection(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let korean = model.update(cx, |model, cx| model.create_profile("Korean", cx));
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model.clone(), session.clone());
        draw(&mut vcx);
        let profile_select = panel.update(cx, |panel, _cx| panel.profile_select().clone());
        let model_combobox = panel.update(cx, |panel, _cx| panel.model_combobox().clone());

        panel.update(cx, |panel, cx| panel.apply_profile_pick(korean, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        let selected = model.update(cx, |model, _cx| model.project().profiles.selected_id());
        assert_eq!(selected, korean, "the pick wrote through to the model");
        let shown = profile_select.update(cx, |state, _cx| state.selected_value().copied());
        assert_eq!(shown, Some(korean), "the profile picker reflects the model");

        let (provider, other) = other_model(cx, &session);
        session.update(cx, |session, cx| {
            session.select_model(provider.clone(), other.clone(), cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);
        draw(&mut vcx);
        let shown_model = model_combobox.update(cx, |state, _cx| state.selected_value());
        assert_eq!(
            shown_model,
            Some(ModelValue::new(provider, other)),
            "the model combobox reflects the session selection"
        );
    }

    /// Acceptance (#268): the Edit-mode "+ New Profile"
    /// action creates and selects a fresh profile through
    /// the model with the legacy status wording, the profile
    /// picker shows it, and it can be picked as the
    /// translation target (and lands in the dispatch
    /// payload) once the base is a different profile.
    #[gpui_kit::test]
    fn new_profile_action_creates_selects_and_targets(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model.clone(), session);
        draw(&mut vcx);

        let bounds = vcx
            .debug_bounds(NEW_PROFILE_SELECTOR)
            .expect("new profile action drawn in Edit mode");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);

        let (count, created, selected_name, status) = model.update(cx, |model, _cx| {
            let project = model.project();
            (
                project.profiles.len(),
                project.profiles.selected_id(),
                project.profiles.selected().name.clone(),
                model.status().to_string(),
            )
        });
        assert_eq!(count, 2, "the action adds one profile");
        assert_eq!(selected_name, "Profile 1", "the new profile is selected");
        assert_eq!(
            status, "Profile: Profile 1 (created)",
            "legacy create status wording"
        );
        assert_eq!(status, profile_created_status("Profile 1"));

        let profile_select = panel.update(cx, |panel, _cx| panel.profile_select().clone());
        let shown = profile_select.update(cx, |state, _cx| state.selected_value().copied());
        assert_eq!(
            shown,
            Some(created),
            "the profile picker shows the new profile"
        );

        // Translate target: keep a different base and target the
        // created profile; the picker resolves it and the
        // dispatch payload carries it.
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
            panel.apply_base_pick(ProfileId(0), cx);
            panel.apply_target_pick(TargetProfileSelection::Existing(created), cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);
        let (base, target) = panel.update(cx, |panel, cx| {
            (panel.base_profile(cx), panel.target_profile(cx))
        });
        assert_eq!(base, Some(ProfileId(0)));
        assert_eq!(
            target,
            TargetProfileSelection::Existing(created),
            "the created profile is the translation target"
        );
        let payload = panel
            .update(cx, |panel, cx| panel.translate_payload(cx))
            .expect("connected session offers a dispatch payload");
        assert_eq!(payload.base, Some(ProfileId(0)));
        assert_eq!(payload.target, TargetProfileSelection::Existing(created));
    }

    /// Acceptance (#126): a model pick writes provider+model
    /// through to the shared session.
    #[gpui_kit::test]
    fn model_pick_writes_through_to_the_session(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, _vcx) = panel_with_session_on(cx, model, session.clone());
        let (provider, other) = other_model(cx, &session);
        panel.update(cx, |panel, cx| {
            panel.apply_model_pick(ModelValue::new(provider.clone(), other.clone()), cx);
        });
        let shown = session.update(cx, |session, _cx| {
            (
                session.selected_id().to_string(),
                session.selected_model().to_string(),
            )
        });
        assert_eq!(shown, (provider, other));
    }

    /// Acceptance (#126): the translate bar's Translate
    /// button dispatches TranslateRequested with the right
    /// target snapshot (session wire ids, retained language,
    /// resolved base/target).
    #[gpui_kit::test]
    fn translate_button_dispatches_the_right_payload(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model, session.clone());
        panel.update(cx, |panel, cx| {
            panel.set_translate_lang("Korean", cx);
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        let recorder = recorder_on(cx, &panel);

        let bounds = vcx
            .debug_bounds(TRANSLATE_BUTTON_SELECTOR)
            .expect("translate button drawn in translate mode");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();

        let selected_model =
            session.update(cx, |session, _cx| session.selected_model().to_string());
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![ResultsPanelEvent::TranslateRequested(TranslatePayload {
                provider_id: "deepseek".to_string(),
                model_id: selected_model,
                lang: "Korean".into(),
                base: Some(ProfileId(0)),
                target: TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string()),
            })]
        );
    }

    /// Acceptance (RES-03, #448): the not-connected bar ends
    /// with the legacy gear, and pressing it reports the
    /// open-settings intent instead of leaving the sentence as
    /// a dead end. The editor routes the intent to the shell.
    #[gpui_kit::test]
    fn not_connected_gear_requests_translation_settings(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = cx.new(|_| easyscanlate_translation_session::TranslationSession::default());
        assert!(
            session.read_with(cx, |session, _cx| session.connected_ids().is_empty()),
            "the default session holds no connection"
        );
        let (panel, mut vcx) = panel_with_session_on(cx, model, session);
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(TRANSLATE_BUTTON_SELECTOR).is_none(),
            "a not-connected bar offers no Translate button"
        );
        let bounds = vcx
            .debug_bounds(TRANSLATE_SETTINGS_BUTTON_SELECTOR)
            .expect("the not-connected bar draws the settings gear");
        let recorder = recorder_on(cx, &panel);
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();

        assert_eq!(
            recorder.update(cx, |recorder, _cx| recorder.events.clone()),
            vec![ResultsPanelEvent::TranslationSettingsRequested]
        );
    }

    /// Acceptance (RES-04, #449): the model dropdown keeps the
    /// Iced "Manage models..." footer. Opening the dropdown
    /// draws it; pressing it reports the manage-models intent,
    /// which the editor routes to the shell's retained dialog.
    #[gpui_kit::test]
    fn model_dropdown_footer_requests_manage_models(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model, session);
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        let recorder = recorder_on(cx, &panel);

        let trigger = vcx
            .debug_bounds(TRANSLATE_MODEL_COMBOBOX_SELECTOR)
            .expect("the connected bar draws the model combobox");
        vcx.simulate_mouse_down(trigger.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(trigger.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);

        let footer = vcx
            .debug_bounds(TRANSLATE_MANAGE_MODELS_SELECTOR)
            .expect("the open dropdown draws the Manage models footer");
        vcx.simulate_mouse_down(footer.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(footer.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();

        assert_eq!(
            recorder.update(cx, |recorder, _cx| recorder.events.clone()),
            vec![ResultsPanelEvent::ManageModelsRequested]
        );
    }

    /// Acceptance (RES-05, #382): the translate bar follows the
    /// Iced responsive rule. Below the 360 design-px breakpoint
    /// the model dropdown takes its own full-width row above
    /// `To:` + language + translate; at or above it all four
    /// share one row. The translate action is the compact Send
    /// icon button, not a primary text button.
    #[gpui_kit::test]
    fn translate_bar_matches_the_iced_responsive_layout(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model, session);
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        // The 12pt base makes the bar's design px the layout px
        // Iced compares its 360 breakpoint against.
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));

        // Narrow dock column: the dropdown owns the first row.
        vcx.simulate_resize(size(px(380.0), px(600.0)));
        draw(&mut vcx);
        draw(&mut vcx);
        let combo = vcx
            .debug_bounds(TRANSLATE_MODEL_COMBOBOX_SELECTOR)
            .expect("narrow bar draws the model dropdown");
        let button = vcx
            .debug_bounds(TRANSLATE_BUTTON_SELECTOR)
            .expect("narrow bar draws Translate");
        assert!(
            combo.origin.y + combo.size.height <= button.origin.y,
            "the dropdown stacks above the controls below 360 design px"
        );
        let width = f32::from(button.size.width);
        let height = f32::from(button.size.height);
        assert!(
            (width - height).abs() <= 1.0 && width <= 30.0,
            "Translate is the compact Send icon button: {width}x{height}"
        );

        // Wide bar: dropdown, To:, language and Translate in one row.
        vcx.simulate_resize(size(px(760.0), px(600.0)));
        draw(&mut vcx);
        draw(&mut vcx);
        let combo = vcx
            .debug_bounds(TRANSLATE_MODEL_COMBOBOX_SELECTOR)
            .expect("wide bar draws the model dropdown");
        let button = vcx
            .debug_bounds(TRANSLATE_BUTTON_SELECTOR)
            .expect("wide bar draws Translate");
        let combo_center = combo.origin.y + combo.size.height / 2.0;
        let button_center = button.origin.y + button.size.height / 2.0;
        assert!(
            f32::from(combo_center - button_center).abs() <= 2.0,
            "above 360 design px the bar keeps one row"
        );
        assert!(
            combo.origin.x + combo.size.width <= button.origin.x,
            "the Translate action follows the dropdown and language on the row"
        );
    }

    /// Acceptance (#381): a translation run appends the 4px
    /// animated loading bar and disables Translate and
    /// Retranslate; the bar and the gate clear with the run.
    #[gpui_kit::test]
    fn translating_shows_the_loading_bar_and_gates_translate(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model, session);
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        let recorder = recorder_on(cx, &panel);
        assert!(
            vcx.debug_bounds(TRANSLATE_LOADING_BAR_SELECTOR).is_none(),
            "idle panels draw no loading bar"
        );
        assert!(panel.update(cx, |panel, cx| panel.can_translate(cx)));

        panel.update(cx, |panel, cx| {
            panel.set_translation_failures(Vec::new(), true, true, cx);
        });
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(TRANSLATE_LOADING_BAR_SELECTOR).is_some(),
            "a translating run draws the bar"
        );
        assert!(
            !panel.update(cx, |panel, cx| panel.can_translate(cx)),
            "the bulk gate disables Translate and Retranslate"
        );
        let bounds = vcx
            .debug_bounds(TRANSLATE_BUTTON_SELECTOR)
            .expect("translate button drawn in translate mode");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(
            recorder
                .update(cx, |recorder, _cx| recorder.events.clone())
                .is_empty(),
            "a busy click dispatches nothing"
        );

        panel.update(cx, |panel, cx| {
            panel.set_translation_failures(Vec::new(), false, false, cx);
        });
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(TRANSLATE_LOADING_BAR_SELECTOR).is_none(),
            "the bar clears with the run"
        );
        assert!(panel.update(cx, |panel, cx| panel.can_translate(cx)));
        let bounds = vcx
            .debug_bounds(TRANSLATE_BUTTON_SELECTOR)
            .expect("translate button drawn after the run");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(
            matches!(
                recorder
                    .update(cx, |recorder, _cx| recorder.events.clone())
                    .as_slice(),
                [ResultsPanelEvent::TranslateRequested(_)]
            ),
            "the idle button dispatches"
        );
    }

    /// Acceptance (#126): retranslate dispatches for a
    /// visible entry with the same payload snapshot, and is
    /// a no-op for an entry outside the visible list.
    #[gpui_kit::test]
    fn retranslate_dispatches_only_for_visible_entries(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, _vcx) = panel_with_session_on(cx, model, session.clone());
        let recorder = recorder_on(cx, &panel);

        panel.update(cx, |panel, cx| panel.request_retranslate(ids[0], cx));
        panel.update(cx, |panel, cx| {
            panel.request_retranslate(easyscanlate_model::EntryId(9999), cx)
        });
        cx.run_until_parked();

        let selected_model =
            session.update(cx, |session, _cx| session.selected_model().to_string());
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![ResultsPanelEvent::RetranslateRequested {
                entry: ids[0],
                payload: TranslatePayload {
                    provider_id: "deepseek".to_string(),
                    model_id: selected_model,
                    lang: "English".into(),
                    base: Some(ProfileId(0)),
                    target: TargetProfileSelection::AutoPlaceholder("English(auto)".to_string()),
                },
            }]
        );
    }

    /// Acceptance (#297): retained failures render a compact
    /// count row; the Retry failed action is disabled while a
    /// bulk run owns the project and emits RetryFailedRequested
    /// when idle.
    #[gpui_kit::test]
    fn retry_failed_row_gates_on_bulk_busy_and_emits(cx: &mut TestAppContext) {
        let (model, image_id, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let session = session_on(cx);
        let (panel, mut vcx) = panel_with_session_on(cx, model, session);
        let recorder = recorder_on(cx, &panel);
        let failure = EntryFailure {
            image_id,
            entry_id: ids[0],
            reason: "empty translation".to_string(),
        };

        panel.update(cx, |panel, cx| {
            panel.set_translation_failures(vec![failure.clone()], true, false, cx);
        });
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(FAILURES_ROW_SELECTOR).is_some(),
            "failures draw the compact row"
        );
        assert!(
            !panel.update(cx, |panel, _cx| panel.retry_failed_enabled()),
            "a bulk run disables retry"
        );
        let bounds = vcx
            .debug_bounds(RETRY_FAILED_BUTTON_SELECTOR)
            .expect("retry button drawn with failures");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(
            recorder
                .update(cx, |recorder, _cx| recorder.events.clone())
                .is_empty(),
            "busy retry dispatches nothing"
        );

        panel.update(cx, |panel, cx| {
            panel.set_translation_failures(vec![failure], false, false, cx);
        });
        draw(&mut vcx);
        assert!(panel.update(cx, |panel, _cx| panel.retry_failed_enabled()));
        let bounds = vcx
            .debug_bounds(RETRY_FAILED_BUTTON_SELECTOR)
            .expect("retry button drawn after busy clears");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            recorder.update(cx, |recorder, _cx| recorder.events.clone()),
            vec![ResultsPanelEvent::RetryFailedRequested]
        );

        panel.update(cx, |panel, cx| {
            panel.set_translation_failures(Vec::new(), false, false, cx);
        });
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(FAILURES_ROW_SELECTOR).is_none(),
            "the row disappears when no failures remain"
        );
    }
}
