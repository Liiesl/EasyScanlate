//! SettingsView entity: Root-hosted dialog shell with tab
//! navigation and search (issue #109, plan section 8.5).
//!
//! Ownership: this entity belongs to the settings-ui feature.
//! The reusable Dialog primitive stays in GPUI Kit; the
//! window's single Root hosts the dialog layer. This module
//! never creates a second Root and never renders overlay
//! layers itself -- open() delegates to window.open_dialog
//! and close goes through the same window APIs, exactly like
//! the NewProjectDialog precedent (#106). Nested dialogs above
//! Settings (Manage Models, #117) open through the same Root
//! layer stack; this dialog's stored DialogId keeps its own
//! close targeted even while a nested dialog is on top.
//!
//! Focus contract (guide: focus.md, dialog.md):
//!
//! - open() is given the invoking control's FocusHandle (or
//!   the window's current focus is left as-is). It focuses
//!   that handle first so the Dialog layer remembers it as
//!   the pre-dialog focus target, then opens the dialog and
//!   moves focus to the search input exactly once per opening
//!   (a Cell guard in the builder, because open_dialog
//!   builders may run again on layer rebuilds).
//! - The Dialog layer traps focus while open and restores
//!   the remembered invoking focus on close; close() also
//!   re-focuses the stored invoking handle for programmatic
//!   use. Escape/overlay close routes through on_cancel,
//!   which emits Closed once and lets the layer close.
//! - Enter confirms nothing here: on_ok returns false, so
//!   pressing Enter in the search field never closes the
//!   dialog. Closing is Escape, the dialog close button,
//!   overlay click, or a programmatic close().
//!
//! State retention: the active tab, per-tab scroll handles
//! (navigation.rs), and the search InputState (search.rs) are
//! created once in new() and survive re-renders, tab switches,
//! and dialog close/reopen cycles -- the entity itself is
//! retained by its owner across openings. The settings value
//! itself is the shell-owned Entity<SettingsState> handle
//! (ADR-0001 D7, #102): stored here for the tab issues and
//! the #119 write helper, never reconstructed in this feature.
//!
//! Manage Models (#117, manage_models.rs) is retained on this
//! entity and opens as a nested dialog above Settings; see
//! that module. The OCR (#112), Inpaint (#113), and
//! Advanced (#116) tabs are likewise retained entities
//! owned here like the search input, as are
//! General/Appearance (#111) and the Styling section
//! (#114), which SettingsView hosts on the Appearance
//! page below the General entity (the legacy sidebar
//! has no Styling tab; see tabs/mod.rs), as is the
//! Translation tab (#115) with its retained Connect
//! dialog (connect.rs), and the Project tab (#261), whose
//! body binds to the active project model the shell
//! supplies through set_project. Out of scope here, by
//! issue boundary: the settings write helper (#119).
//! The body below delegates to the retained OCR/Inpaint/
//! Translation/Project entities and the #110 tab stubs
//! (tabs/) for the remaining tabs. While a search query is
//! active it renders the registry-filtered tab bodies
//! instead (#355, legacy `global_search_filtered` parity):
//! every module matching the query (a static descriptor, or
//! the module's own dynamic matcher -- Translation's provider
//! catalogue and docs links, #356) draws its real cards and
//! live controls, gated by the same filter so unrelated cards
//! stay out. The retained entities receive that filter
//! through `set_search_filter` before they render; no
//! element is pre-built for search and the query stays in the
//! input, so matches are edited in place rather than turned
//! into a navigation index.

use std::cell::Cell;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Hsla,
    InteractiveElement, IntoElement, ParentElement as _, Rems, Render, SharedString,
    StatefulInteractiveElement, Styled as _, Subscription, Window, black, div, px,
    transparent_black, white,
};

use easyscanlate_translation_session::TranslationSession;

use crate::features::project::model::ProjectModel;
use crate::platform::updater::UpdateFlow;
use crate::settings_state::SettingsState;
use crate::shell::services::UpdaterHandle;
use crate::shell::theme::design_rems;

use super::manage_models::ManageModelsDialog;
use super::navigation::{SettingsNavigation, SettingsTab};
use super::registry;
use super::search::SettingsSearch;
use super::tabs;
use super::tabs::general::GeneralTabEvent;
use super::tabs::inpaint::InpaintTab;
use super::tabs::project::ProjectTab;
use super::tabs::translation::TranslationTab;
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

/// Legacy settings-surface geometry (visual parity ST-03): the
/// iced overlay stacked the modal in a 1-8-1 split of the window,
/// so the surface occupied 80% of both axes centered
/// (`ui/src/settings.rs:3710-3745`). The share is taken from the
/// live viewport on every render, so a resize keeps the ratio;
/// the Dialog layer still caps the surface at its window margin
/// on small windows (dialog guide).
pub(crate) const SETTINGS_DIALOG_FRACTION: f32 = 0.8;

/// Legacy sidebar width (`ui/src/settings.rs` `TAB_WIDTH`, 170
/// at the 12pt design base). Iced passed it through `scale::s`,
/// so the column follows `ui_font_size`; the rem form resolves
/// the same way through the root's rem size.
pub(crate) const SETTINGS_SIDEBAR_WIDTH: Rems = design_rems(170.0);

/// Debug selector of the sidebar column (ST-03 geometry test).
pub(crate) const SETTINGS_SIDEBAR_SELECTOR: &str = "settings-sidebar";

/// Debug selector for the tab body shell.
pub(crate) const SETTINGS_BODY_SELECTOR: &str = "settings-tab-body";

/// Debug selector of the tab body's scrollbar overlay (visual
/// parity ST-05, #444): the bar fills the body viewport while the
/// tab content scrolls beneath it, like the Styling panel's.
pub(crate) const SETTINGS_BODY_SCROLLBAR_SELECTOR: &str = "settings-tab-body-scrollbar";

/// Legacy sidebar chrome (visual parity ST-06, #359): the iced
/// left rail was a black-50% panel with an 8px left radius, a
/// 12px inset and a 10px column rhythm
/// (`ui/src/settings.rs:3674-3693`).
const SIDEBAR_PANEL_ALPHA: f32 = 0.5;
const SIDEBAR_PADDING: Rems = design_rems(12.);
const SIDEBAR_GAP: Rems = design_rems(10.);
const SIDEBAR_RADIUS: Rems = design_rems(8.);
/// 4px spacing of the legacy tab-button column.
const TAB_LIST_GAP: Rems = design_rems(4.);

/// Legacy sidebar search block (`ui/src/settings.rs:3627-3650`):
/// a 4px inner gap, a 12px Search icon beside the 11px heading,
/// a 12px field inset 6x8, and a 10px caption. The hairline
/// under it is iced's 1px, 8% white `rule::horizontal(1)`.
const SEARCH_BLOCK_GAP: Rems = design_rems(4.);
const SEARCH_ICON_SIZE: Rems = design_rems(12.);
const SEARCH_FIELD_TEXT: Rems = design_rems(12.);
const SEARCH_FIELD_PADDING_X: Rems = design_rems(8.);
const SEARCH_FIELD_PADDING_Y: Rems = design_rems(6.);
const SEARCH_RULE_ALPHA: f32 = 0.08;

/// Legacy search empty state (`ui/src/settings.rs:1096-1132`):
/// the settings card surface with a 14px inset and 6px gap, a
/// 16px SearchX icon beside the 12px query echo, and an 11px
/// example hint.
const EMPTY_STATE_PADDING: Rems = design_rems(14.);
const EMPTY_STATE_GAP: Rems = design_rems(6.);
const EMPTY_STATE_ICON_SIZE: Rems = design_rems(16.);
const EMPTY_STATE_MESSAGE_SIZE: Rems = design_rems(12.);
/// Iced listed "font, OCR, inpaint, SFX"; the GPUI surface has no
/// SFX controls, so the examples name the port's real families.
const EMPTY_STATE_HINT: &str =
    "Try a different term \u{2014} e.g. font, OCR, inpaint, translation, project.";

/// The legacy no-match copy: the query is echoed back in curly
/// quotes (iced `format!("No settings match “{query}”.)`).
fn empty_state_message(query: &str) -> String {
    format!("No settings match \u{201c}{query}\u{201d}.")
}

/// Debug selector of the sidebar search block (ST-06 geometry test).
pub(crate) const SETTINGS_SEARCH_BLOCK_SELECTOR: &str = "settings-sidebar-search";
/// Debug selector of the sidebar's 12px Search icon (ST-06).
pub(crate) const SETTINGS_SEARCH_ICON_SELECTOR: &str = "settings-sidebar-search-icon";
/// Debug selector of the search field frame (ST-06).
pub(crate) const SETTINGS_SEARCH_FIELD_SELECTOR: &str = "settings-sidebar-search-field";
/// Debug selector of the 1px rule under the search block (ST-06).
pub(crate) const SETTINGS_SEARCH_RULE_SELECTOR: &str = "settings-sidebar-search-rule";
/// Debug selector of the search no-match card (ST-06).
pub(crate) const SETTINGS_EMPTY_STATE_SELECTOR: &str = "settings-empty-state";
/// Debug selector of the empty state's 16px SearchX icon (ST-06).
pub(crate) const SETTINGS_EMPTY_STATE_ICON_SELECTOR: &str = "settings-empty-state-icon";

/// Debug selector / element id of the sidebar "Manage models..."
/// button that opens the nested Manage Models dialog (#117).
pub(crate) const MANAGE_MODELS_BUTTON_SELECTOR: &str = "settings-manage-models";

/// Legacy tab-row metrics (visual parity ST-04,
/// `ui/src/settings.rs:129-190`). Iced authored them through
/// `scale::s`, so they are design rems and follow `ui_font_size`:
/// 32px row (18px content + 7px vertical padding), 8px horizontal
/// padding, 6px radius, 3x18 accent bar at 2px radius, 7px gap,
/// 14px icon and 13px label.
const TAB_ROW_HEIGHT: Rems = design_rems(32.);
const TAB_ROW_PADDING_X: Rems = design_rems(8.);
const TAB_ROW_RADIUS: Rems = design_rems(6.);
const TAB_ACCENT_WIDTH: Rems = design_rems(3.);
const TAB_ACCENT_HEIGHT: Rems = design_rems(18.);
const TAB_ACCENT_RADIUS: Rems = design_rems(2.);
const TAB_ICON_GAP: Rems = design_rems(7.);
const TAB_ICON_SIZE: Rems = design_rems(14.);
const TAB_LABEL_SIZE: Rems = design_rems(13.);

/// Legacy tab fills: 9% white on the selected row, 6% white on
/// hover (`Color::from_rgba8(255, 255, 255, 0.09/0.06)`).
const TAB_SELECTED_FILL: f32 = 0.09;
const TAB_HOVER_FILL: f32 = 0.06;

/// Colors of one tab row (legacy `tab_button`): the selected tab
/// gets the accent bar and icon, a white label and the 9% fill;
/// idle rows keep an invisible bar (so every icon lines up), a
/// muted icon and label, and no resting fill (hover is the 6%).
struct TabRowColors {
    bar: Hsla,
    icon: Hsla,
    label: Hsla,
    selected_fill: Option<Hsla>,
}

fn tab_row_colors(is_active: bool, accent: Hsla, muted: Hsla) -> TabRowColors {
    TabRowColors {
        bar: if is_active {
            accent
        } else {
            transparent_black()
        },
        icon: if is_active { accent } else { muted },
        label: if is_active { white() } else { muted },
        selected_fill: is_active.then(|| white().opacity(TAB_SELECTED_FILL)),
    }
}

/// Semantic events emitted by the settings shell. Subscribers
/// retain their Subscription for their own lifetime (guide:
/// entity/event docs); payloads are snapshots at emit time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsViewEvent {
    /// The dialog closed (programmatic close, Escape, or
    /// overlay close). Emitted exactly once per opening.
    Closed,
    /// The General tab's Setup Wizard card asked to replay
    /// onboarding (ST-13, legacy \`UiEvent::OnboardingReplay\`).
    /// Emitted before \`Closed\` so the owner can restart the
    /// retained wizard; the completion flag is already reset.
    OnboardingReplay,
}

/// Retained entity for the settings dialog shell. Created
/// once by its owner (the shell); the search input, active
/// tab, and per-tab scroll handles are created once in new()
/// and never recreated by render.
pub(crate) struct SettingsView {
    /// The retained Manage Models dialog entity (#117),
    /// constructed once here and opened nested above Settings.
    manage_models: Entity<ManageModelsDialog>,
    /// Tracked focus handle of the sidebar Manage Models
    /// button: the invoking control for the nested dialog,
    /// restored on its close.
    manage_models_focus: FocusHandle,
    /// Retained Inpaint tab entity (#113); created once
    /// in new() and rendered directly for the Inpaint
    /// tab (the #110 stub dispatch cannot construct it:
    /// it needs a window and the settings handle).
    inpaint_tab: Entity<InpaintTab>,
    navigation: SettingsNavigation,
    search: SettingsSearch,
    /// Retained OCR tab entity (#112): its field states
    /// are created once in its 'new' (like the search
    /// input) and it commits through the same settings
    /// handle stored above.
    ocr_tab: Entity<tabs::ocr::OcrTab>,
    /// Retained General/Appearance tab entity (#111), created
    /// once here with the settings handle; it owns its field
    /// component states and is told which section to show on
    /// tab switches.
    general_tab: Entity<super::tabs::general::GeneralTab>,
    /// Retained Advanced tab entity (#116): created once
    /// in new() with the settings handle and a copy of
    /// the shell-owned updater handle, and rendered for
    /// both the Advanced and Updates navigation tabs
    /// (its section follows the active tab).
    advanced_tab: Entity<tabs::advanced::AdvancedTab>,
    /// Retained Styling section entity (#114), created once
    /// here with the settings handle; hosted on the
    /// Appearance page below the General entity (styling
    /// has no navigation tab of its own; see tabs/mod.rs).
    styling_tab: Entity<super::tabs::styling::StylingTab>,
    /// Retained Translation tab entity (#115); created once
    /// in new() and rendered directly for the Translation
    /// tab (it owns the retained ConnectDialog and opens the
    /// shell-owned ManageModelsDialog from its Options row,
    /// both nested above this dialog).
    translation_tab: Entity<TranslationTab>,
    /// Retained Project settings tab entity (#261), rendered
    /// directly for the Project tab. It binds to the active
    /// project model the shell supplies through
    /// `set_project` before each opening.
    project_tab: Entity<ProjectTab>,
    invoking_focus: Option<FocusHandle>,
    dialog_id: Option<DialogId>,
    _search_subscription: Subscription,
    /// Forwards the General tab's Setup Wizard replay request
    /// (ST-13) as \`SettingsViewEvent::OnboardingReplay\` and
    /// closes this dialog, so the gate can host the wizard.
    _general_subscription: Subscription,
}

impl EventEmitter<SettingsViewEvent> for SettingsView {}

impl SettingsView {
    /// Create the settings shell entity exactly once. The
    /// settings handle is the shell-owned one from
    /// ShellServices (ADR-0001 D7), as is the shared
    /// translation-session handle (#99) the retained Manage
    /// Models dialog (#117) is built with; the search
    /// subscription is taken once here so query changes
    /// re-render the shell (the #110 filtered body reads the
    /// retained query).
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
        translation_session: Entity<TranslationSession>,
        updater: UpdaterHandle,
    ) -> Self {
        let search = SettingsSearch::new(window, cx);
        let inpaint_tab = cx.new(|cx| InpaintTab::new(window, cx, settings.clone()));
        let ocr_tab = cx.new(|cx| tabs::ocr::OcrTab::new(window, cx, settings.clone()));
        let advanced_tab =
            cx.new(|cx| tabs::advanced::AdvancedTab::new(window, cx, settings.clone(), updater));
        let search_subscription = cx.subscribe_in(
            search.input(),
            window,
            |_this, _state, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let manage_models = cx.new(|cx| {
            ManageModelsDialog::new(window, cx, translation_session.clone(), settings.clone())
        });
        let translation_tab = cx.new(|cx| {
            TranslationTab::new(
                window,
                cx,
                settings.clone(),
                translation_session.clone(),
                manage_models.clone(),
            )
        });
        let manage_models_focus = cx.focus_handle().tab_stop(true);
        let general_tab =
            cx.new(|cx| super::tabs::general::GeneralTab::new(window, cx, settings.clone()));
        // Setup Wizard replay (ST-13): the tab has already reset
        // the stored completion flag; close this dialog with
        // focus restoration (the window is available here) and
        // tell the shell to restart the retained wizard.
        let general_subscription = cx.subscribe_in(
            &general_tab,
            window,
            |this, _tab, event: &GeneralTabEvent, window, cx| {
                if matches!(event, GeneralTabEvent::OnboardingReplay) {
                    cx.emit(SettingsViewEvent::OnboardingReplay);
                    this.close(window, cx);
                }
            },
        );
        let styling_tab =
            cx.new(|cx| super::tabs::styling::StylingTab::new(window, cx, settings.clone()));
        let project_tab = cx.new(|cx| ProjectTab::new(window, cx));
        Self {
            manage_models,
            manage_models_focus,
            inpaint_tab,
            navigation: SettingsNavigation::new(),
            search,
            ocr_tab,
            general_tab,
            advanced_tab,
            styling_tab,
            translation_tab,
            project_tab,
            invoking_focus: None,
            dialog_id: None,
            _search_subscription: search_subscription,
            _general_subscription: general_subscription,
        }
    }

    /// The retained Manage Models dialog entity (#117).
    #[cfg(test)]
    pub(crate) fn manage_models(&self) -> &Entity<ManageModelsDialog> {
        &self.manage_models
    }

    /// Open Manage Models as a nested dialog above Settings,
    /// with the sidebar button's tracked handle as the
    /// invoking focus (restored when the nested dialog closes,
    /// while this dialog stays open below it).
    pub(crate) fn open_manage_models(&self, window: &mut Window, cx: &mut App) -> DialogId {
        ManageModelsDialog::open(
            &self.manage_models,
            Some(self.manage_models_focus.clone()),
            window,
            cx,
        )
    }

    /// Retained search input and query accessors.
    pub(crate) fn search(&self) -> &SettingsSearch {
        &self.search
    }

    /// The retained Advanced tab entity (#116), rendered
    /// for the Advanced and Updates navigation tabs.
    pub(crate) fn advanced_tab(&self) -> &Entity<tabs::advanced::AdvancedTab> {
        &self.advanced_tab
    }

    /// The retained General/Appearance tab entity (ST-13 replay
    /// test hooks).
    #[cfg(test)]
    pub(crate) fn general_tab(&self) -> &Entity<tabs::general::GeneralTab> {
        &self.general_tab
    }

    /// The retained Translation tab entity (#115), rendered
    /// for the Translation navigation tab in place of a tab
    /// stub; it owns the retained Connect dialog.
    #[cfg(test)]
    pub(crate) fn translation_tab(&self) -> &Entity<TranslationTab> {
        &self.translation_tab
    }

    /// Bind the Project tab to the active project model (`None`
    /// when no project is open, e.g. Settings from Home). The
    /// shell calls this before opening the dialog; the tab
    /// keeps the handle across openings and swaps it on the
    /// next call.
    pub(crate) fn set_project(
        &mut self,
        model: Option<Entity<ProjectModel>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_tab = self.project_tab.clone();
        project_tab.update(cx, |tab, cx| tab.set_project(model, window, cx));
        cx.notify();
    }

    /// The active settings tab.
    pub(crate) fn active_tab(&self) -> SettingsTab {
        self.navigation.active()
    }

    /// Whether this shell's dialog is currently open on the
    /// Root layer.
    pub(crate) fn is_open(&self) -> bool {
        self.dialog_id.is_some()
    }

    /// Switch the active tab. Returns whether the tab changed;
    /// observers are notified exactly once per real switch.
    /// The search text and every tab's scroll handle are
    /// retained untouched by a switch.
    pub(crate) fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) -> bool {
        if self.navigation.select(tab) {
            // The General module serves General + Appearance
            // (#111); keep its retained section in step.
            let general_tab = self.general_tab.clone();
            general_tab.update(cx, |general, cx| general.show(tab, cx));
            if matches!(tab, SettingsTab::Advanced | SettingsTab::Updates) {
                // #116: the retained Advanced entity renders
                // the section for the newly active tab.
                let advanced_tab = self.advanced_tab.clone();
                advanced_tab.update(cx, |advanced, cx| {
                    advanced.set_section(tab, cx);
                });
            }
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Wire the shell-owned update flow (#158) into the
    /// retained Advanced tab: the shell calls this once,
    /// right after constructing this view and the flow, like
    /// select_tab forwards section changes to the same tab.
    pub(crate) fn set_update_flow(&mut self, flow: Entity<UpdateFlow>, cx: &mut Context<Self>) {
        let advanced_tab = self.advanced_tab.clone();
        advanced_tab.update(cx, |advanced, cx| advanced.set_update_flow(flow, cx));
    }

    /// Open the settings dialog on the window's Root layer.
    ///
    /// invoking_focus is the control that invoked the dialog;
    /// when given, it is focused before opening so the Dialog
    /// layer remembers it for focus restoration, and it is
    /// also stored for close(). The builder captures the
    /// entity handle (created before opening, per the
    /// open_dialog contract) and renders this entity as the
    /// dialog content; its first invocation moves focus to
    /// the search input and later rebuilds leave focus alone.
    ///
    /// Re-opening while already open is a no-op returning the
    /// stored DialogId (focus returns to the search input);
    /// this dialog's id stays valid below any nested dialog
    /// (#117), and closing it by id leaves the nested dialog's
    /// focus untouched.
    pub(crate) fn open(
        dialog: &Entity<Self>,
        invoking_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        if let Some(id) = dialog.read(cx).dialog_id {
            let search_input = dialog.read(cx).search().input().clone();
            search_input.read(cx).focus_handle(cx).focus(window, cx);
            return id;
        }
        dialog.update(cx, |this, cx| {
            this.invoking_focus = invoking_focus.clone();
            cx.notify();
        });
        if let Some(handle) = &invoking_focus {
            handle.focus(window, cx);
        }
        let search_input = dialog.read(cx).search().input().clone();
        let dialog_for_content = dialog.clone();
        let dialog_for_cancel = dialog.clone();
        let initial_focus = Cell::new(true);
        let id = window.open_dialog(cx, move |dlg, window, cx| {
            if initial_focus.replace(false) {
                search_input.read(cx).focus_handle(cx).focus(window, cx);
            }
            let for_cancel = dialog_for_cancel.clone();
            // ST-03: resize with the viewport instead of asking for
            // a fixed 860x600 card (kit caps it at the window margin).
            let viewport = window.viewport_size();
            dlg.title("Settings")
                .w(viewport.width * SETTINGS_DIALOG_FRACTION)
                .h(viewport.height * SETTINGS_DIALOG_FRACTION)
                .centered()
                // Visual parity ST-05 (#444): host the shell as the
                // dialog's flex content instead of its scrolling
                // body. The body wrapper lays its content out at
                // auto height (kit Scrollable), so the shell column
                // used to grow with the tab content and the tab
                // body could never own the scroll. The content slot
                // is a flex_1 column under the fixed-height
                // surface, so the shell fills the surface and the
                // tab body becomes the bounded scroll viewport
                // (with its own scrollbar).
                .content({
                    let dialog_for_content = dialog_for_content.clone();
                    move |content, _window, _cx| {
                        content.overflow_hidden().child(dialog_for_content.clone())
                    }
                })
                .on_ok(|_event, _window, _cx| false)
                .on_cancel(move |_event, _window, cx| {
                    for_cancel.update(cx, |this, cx| this.request_close(cx));
                    true
                })
        });
        dialog.update(cx, |this, _cx| {
            this.dialog_id = Some(id);
        });
        id
    }

    /// Close the dialog programmatically: emits Closed once,
    /// closes this dialog by its stored DialogId (even below
    /// a nested dialog), and restores focus to the stored
    /// invoking control when one was given. The shell calls
    /// this from its project-open funnel (#308), so a project
    /// opened while Settings is up closes the dialog instead
    /// of leaving it stacked over the new editor. Safe to call
    /// when no dialog layer is open (a no-op, and it never
    /// calls window.close_dialog speculatively, which would
    /// panic on a window without the Root layer).
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.dialog_id.take() else {
            return;
        };
        cx.emit(SettingsViewEvent::Closed);
        window.close_dialog_by_id(id, cx);
        if let Some(handle) = self.invoking_focus.clone() {
            handle.focus(window, cx);
        }
    }

    /// Emit Closed and forget the stored id without closing
    /// through the window. The on_cancel dialog callback uses
    /// this and returns true so the Dialog layer performs the
    /// close (and its deferred focus restore to the invoking
    /// control it remembered at open).
    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.dialog_id.take().is_some() {
            cx.emit(SettingsViewEvent::Closed);
        }
    }

    /// One tab-list row in the legacy visual language (visual
    /// parity ST-04, `ui/src/settings.rs:129-190`): a 3x18 accent
    /// bar (reserved transparent width when idle), a 14px Lucide
    /// icon, a 13px label, and the 32px row rhythm. The selected
    /// row swaps the icon to the accent color, the label to white
    /// and paints a 9% white fill; idle rows hover at 6% white.
    /// The outer wrapper keeps the stable per-tab debug selector
    /// so tests click tabs by identity.
    fn render_tab_button(
        tab: SettingsTab,
        is_active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = tab_row_colors(is_active, cx.theme().primary, cx.theme().muted_foreground);
        let mut bar = div()
            .w(TAB_ACCENT_WIDTH)
            .h(TAB_ACCENT_HEIGHT)
            .flex_shrink_0()
            .rounded(TAB_ACCENT_RADIUS)
            .bg(colors.bar);
        if is_active {
            // Only the selected row tags its bar, so the test can
            // follow the marker from tab to tab.
            let accent_selector = tab.accent_selector();
            bar = bar.debug_selector(move || accent_selector.to_string());
        }
        let icon_selector = tab.icon_selector();
        let content = div()
            .w_full()
            .flex()
            .items_center()
            .gap(TAB_ICON_GAP)
            .child(bar)
            .child(
                div()
                    .flex_shrink_0()
                    .debug_selector(move || icon_selector.to_string())
                    .child(
                        Icon::new(tab.icon())
                            .size(TAB_ICON_SIZE)
                            .text_color(colors.icon),
                    ),
            )
            .child(
                div()
                    .text_size(TAB_LABEL_SIZE)
                    .text_color(colors.label)
                    .child(tab.label()),
            );
        let mut button = Button::new(tab.element_id())
            .ghost()
            .selected(is_active)
            // Custom content drops the implicit label, so keep the
            // screen-reader name explicit (#246).
            .accessibility_label(tab.label())
            .w_full()
            .h(TAB_ROW_HEIGHT)
            .px(TAB_ROW_PADDING_X)
            .child(content)
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.select_tab(tab, cx);
            }));
        // The kit's inherent `rounded` takes Pixels, so refine the
        // style through the Styled trait to keep the design rem.
        button = gpui_kit::Styled::rounded(button, TAB_ROW_RADIUS);
        // The kit Button owns its own hover style, so a second
        // Styled::hover would panic; the idle 6% hover comes from the
        // custom variant instead (transparent at rest).
        button = match colors.selected_fill {
            Some(fill) => button.bg(fill),
            None => {
                button.custom(ButtonCustomVariant::new(cx).hover(white().opacity(TAB_HOVER_FILL)))
            }
        };
        let selector = tab.element_id();
        div()
            .flex()
            .w_full()
            .debug_selector(move || selector.to_string())
            .child(button)
    }

    /// Apply one global-search filter (#355) to every retained
    /// tab entity before they render. Notify-free by design:
    /// this runs inside render, where notifying would schedule
    /// a feedback loop; the entities are rendered immediately
    /// after in the same frame.
    fn sync_search_filter(&self, query: Option<String>, cx: &mut Context<Self>) {
        self.general_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query.clone()));
        self.ocr_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query.clone()));
        self.inpaint_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query.clone()));
        self.styling_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query.clone()));
        self.translation_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query.clone()));
        self.advanced_tab
            .update(cx, |tab, _cx| tab.set_search_filter(query));
    }

    /// The tab body inside its retained per-tab scroll
    /// container (#110 registry/stubs):
    ///
    /// - Search active (non-blank retained query; legacy
    ///   `global_search_filtered` parity, #355): every
    ///   registered module with a matching descriptor renders
    ///   its retained entity, filtered to the matching cards.
    ///   The real controls and their help text are therefore
    ///   visible and live without a tab switch or clearing the
    ///   query; a no-match state replaces them when the filter
    ///   finds nothing. No elements were pre-built to search.
    /// - Inpaint: the retained InpaintTab entity (#113).
    /// - OCR tab: the retained 'OcrTab' entity (#112),
    ///   whose field states live on the entity.
    /// - Advanced / Updates tabs: the retained
    ///   'AdvancedTab' entity (#116), section synced by
    ///   'select_tab'.
    /// - Translation tab: the retained 'TranslationTab'
    ///   entity (#115), which owns the Connect dialog.
    /// - Otherwise: the active tab's registered stub
    ///   (tabs/), which carries its own heading -- or, for
    ///   a navigation tab with no #110 module (Project),
    ///   the shell placeholder heading + copy below.
    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active_tab();
        let scroll_handle = self.navigation.scroll_handle_for(active);
        let muted = cx.theme().muted_foreground;
        // .id() first: overflow_y_scroll/track_scroll live on
        // StatefulInteractiveElement, implemented for the
        // Stateful<E> wrapper (gpui-pre div.rs) -- plain Div
        // has no such methods (home_view list precedent).
        let mut body = div()
            .id(SETTINGS_BODY_SELECTOR)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .debug_selector(|| SETTINGS_BODY_SELECTOR.to_string());
        let query = self.search.trimmed_query(cx);
        // One retained entity per module renders immediately
        // below, so the filter is installed (never notified)
        // before this frame's child renders (#355).
        self.sync_search_filter((!query.is_empty()).then(|| query.clone()), cx);
        if !query.is_empty() {
            let matches = registry::search_tabs(&query);
            if matches.is_empty() {
                // Visual parity ST-06 (#359): the iced no-match
                // state was a settings card with a 16px SearchX
                // icon, the query echoed in curly quotes at 12px,
                // and an 11px example hint -- not one muted line.
                body = body.child(
                    super::card::card_surface()
                        .p(EMPTY_STATE_PADDING)
                        .gap(EMPTY_STATE_GAP)
                        .debug_selector(|| SETTINGS_EMPTY_STATE_SELECTOR.to_string())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(EMPTY_STATE_GAP)
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .debug_selector(|| {
                                            SETTINGS_EMPTY_STATE_ICON_SELECTOR.to_string()
                                        })
                                        .child(
                                            Icon::new(IconName::SearchX)
                                                .size(EMPTY_STATE_ICON_SIZE)
                                                .text_color(muted),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(EMPTY_STATE_MESSAGE_SIZE)
                                        .text_color(muted)
                                        .child(SharedString::from(empty_state_message(&query))),
                                ),
                        )
                        .child(
                            div()
                                .text_size(TEXT_LABEL)
                                .text_color(muted)
                                .child(EMPTY_STATE_HINT),
                        ),
                );
            } else {
                for registered in tabs::REGISTERED_TABS {
                    if !registered.matches_query(&query) {
                        continue;
                    }
                    body = match registered.id {
                        "general" => body.child(self.general_tab.clone()),
                        "ocr" => body.child(self.ocr_tab.clone()),
                        "inpaint" => body.child(self.inpaint_tab.clone()),
                        "styling" => body.child(self.styling_tab.clone()),
                        "translation" => body.child(self.translation_tab.clone()),
                        "project" => body.child(self.project_tab.clone()),
                        "advanced" => body.child(self.advanced_tab.clone()),
                        _ => body,
                    };
                }
            }
        } else if matches!(active, SettingsTab::General | SettingsTab::Appearance) {
            // #111: retained entity (owns field component
            // state), not a RenderOnce stub. On Appearance,
            // the retained Styling section (#114) renders
            // below it (styling has no navigation tab).
            body = body.child(self.general_tab.clone());
            if active == SettingsTab::Appearance {
                body = body.child(self.styling_tab.clone());
            }
        } else if active == SettingsTab::Inpaint {
            // #113: the Inpaint tab is a retained entity
            // (Select/Input states created once), not a
            // value-like stub; render it directly.
            body = body.child(self.inpaint_tab.clone());
        } else if active == SettingsTab::Ocr {
            // #112: likewise a retained entity.
            body = body.child(self.ocr_tab.clone());
        } else if matches!(active, SettingsTab::Advanced | SettingsTab::Updates) {
            // #116: the retained Advanced entity (section
            // synced by select_tab) serves both tabs.
            body = body.child(self.advanced_tab.clone());
        } else if active == SettingsTab::Translation {
            // #115: likewise a retained entity (it owns the
            // retained Connect dialog).
            body = body.child(self.translation_tab.clone());
        } else if active == SettingsTab::Project {
            // #261: the real Project settings body (series +
            // target profile) bound to the active model.
            body = body.child(self.project_tab.clone());
        } else if let Some(stub) = tabs::render_tab_stub(active) {
            body = body.child(stub);
        } else {
            body = body.child(div().text_xl().child(active.label())).child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(SharedString::from(format!(
                        "The {} settings arrive in a later issue.",
                        active.label()
                    ))),
            );
        }
        // Visual parity ST-05 (#444): iced wrapped every tab body in
        // a styled scrollable, so a long tab kept a visible
        // affordance. Keep the retained per-tab handle on the scroll
        // area and overlay the kit's vertical scrollbar in the
        // non-scrolling container (Results/Layers/Styling
        // precedent), so the bar stays pinned to the viewport.
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(body)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .debug_selector(|| SETTINGS_BODY_SCROLLBAR_SELECTOR.to_string())
                    .child(Scrollbar::vertical(&scroll_handle)),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let active = self.active_tab();
        let mut tab_buttons = Vec::with_capacity(SettingsTab::ALL.len());
        for tab in SettingsTab::ALL {
            tab_buttons.push(Self::render_tab_button(tab, tab == active, cx));
        }
        div()
            .flex()
            .size_full()
            .min_h_0()
            .child(
                // Visual parity ST-06 (#359): the iced left rail was a
                // black-50% panel with an 8px left radius, a 12px
                // inset and a 10px rhythm; the port had flattened it
                // to a bare column behind a right border. The panel
                // still stretches with the dialog, so it keeps the
                // legacy full-height rail.
                div()
                    .flex()
                    .flex_col()
                    .gap(SIDEBAR_GAP)
                    .p(SIDEBAR_PADDING)
                    .w(SETTINGS_SIDEBAR_WIDTH)
                    .rounded_l(SIDEBAR_RADIUS)
                    .bg(black().opacity(SIDEBAR_PANEL_ALPHA))
                    .debug_selector(|| SETTINGS_SIDEBAR_SELECTOR.to_string())
                    .child(
                        // Legacy search block: icon + heading, the
                        // 6x8 / 12px field, then the caption.
                        div()
                            .flex()
                            .flex_col()
                            .gap(SEARCH_BLOCK_GAP)
                            .debug_selector(|| SETTINGS_SEARCH_BLOCK_SELECTOR.to_string())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SEARCH_BLOCK_GAP)
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .debug_selector(|| {
                                                SETTINGS_SEARCH_ICON_SELECTOR.to_string()
                                            })
                                            .child(
                                                Icon::new(IconName::Search)
                                                    .size(SEARCH_ICON_SIZE)
                                                    .text_color(muted),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(TEXT_LABEL)
                                            .text_color(muted)
                                            .child("Search"),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .debug_selector(|| SETTINGS_SEARCH_FIELD_SELECTOR.to_string())
                                    .child(
                                        Input::new(self.search.input())
                                            .text_size(SEARCH_FIELD_TEXT)
                                            .px(SEARCH_FIELD_PADDING_X)
                                            .py(SEARCH_FIELD_PADDING_Y),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(TEXT_SMALL)
                                    .text_color(muted)
                                    .child("Search all settings"),
                            ),
                    )
                    .child(
                        // iced rule::horizontal(1): 1 logical px of 8% white.
                        div()
                            .w_full()
                            .h(px(1.))
                            .flex_shrink_0()
                            .bg(white().opacity(SEARCH_RULE_ALPHA))
                            .debug_selector(|| SETTINGS_SEARCH_RULE_SELECTOR.to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(TAB_LIST_GAP)
                            .w_full()
                            .children(tab_buttons),
                    )
                    .child(
                        div()
                            .flex()
                            .debug_selector(|| MANAGE_MODELS_BUTTON_SELECTOR.to_string())
                            .child(
                                Button::new(MANAGE_MODELS_BUTTON_SELECTOR)
                                    .label("Manage models\u{2026}")
                                    .track_focus(&self.manage_models_focus)
                                    .w_full()
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.open_manage_models(window, cx);
                                    })),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("Click outside to close"),
                    ),
            )
            .child(self.render_body(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::button::Button;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, Entity, FocusHandle, Modifiers, MouseButton, ParentElement as _,
        Render, ScrollDelta, ScrollEvent, Subscription, TestAppContext, VisualTestContext,
        WindowOptions, black, div, point, px, size,
    };

    use crate::settings_state::SettingsState;
    use crate::shell::services::UpdaterHandle;

    use super::super::navigation::SettingsTab;
    use super::*;

    fn default_settings(cx: &mut gpui_kit::App) -> Entity<SettingsState> {
        cx.new(|_| SettingsState::new(easyscanlate_settings::Settings::default()))
    }

    fn default_translation_session(
        cx: &mut gpui_kit::App,
    ) -> Entity<easyscanlate_translation_session::TranslationSession> {
        let settings = easyscanlate_settings::Settings::default();
        cx.new(|_| easyscanlate_translation_session::TranslationSession::from_settings(&settings))
    }

    /// Mounted-shell test: the shell starts on General, the
    /// retained search input keeps its entity, text, and focus
    /// across repeated renders and tab switches, and tab
    /// selection notifies only on a real change.
    #[gpui_kit::test]
    fn search_text_and_focus_survive_renders_and_tab_switches(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        let search_input = view.read_with(cx, |view, _cx| view.search().input().clone());
        let search_id = search_input.entity_id();
        assert_eq!(
            view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::General
        );
        assert!(!view.read_with(cx, |view, _cx| view.is_open()));

        cx.update(|window, cx| {
            search_input.read(cx).focus_handle(cx).focus(window, cx);
            search_input.update(cx, |state, cx| {
                state.set_value("ocr engine", window, cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            assert!(
                search_input.read(cx).focus_handle(cx).is_focused(window),
                "search input must retain focus across renders"
            );
        });

        // Switch tabs: search entity, text, and query mode are
        // retained untouched; re-selecting the active tab is a
        // no-op.
        let changed = view.update(cx, |view, cx| view.select_tab(SettingsTab::Ocr, cx));
        assert!(changed);
        cx.update(|window, cx| window.render_frame(cx));
        let changed = view.update(cx, |view, cx| view.select_tab(SettingsTab::Ocr, cx));
        assert!(!changed, "same-tab select must not report a change");

        let after = view.read_with(cx, |view, cx| {
            (
                view.active_tab(),
                view.search().input().entity_id(),
                view.search().query(cx).to_string(),
                view.search().is_active(cx),
            )
        });
        assert_eq!(after.0, SettingsTab::Ocr);
        assert_eq!(after.1, search_id, "search entity must not be recreated");
        assert_eq!(after.2, "ocr engine");
        assert!(after.3, "non-blank query must be in search mode");

        // Back to General: everything still retained.
        assert!(view.update(cx, |view, cx| view.select_tab(SettingsTab::General, cx)));
        let query = view.read_with(cx, |view, cx| view.search().query(cx).to_string());
        assert_eq!(query, "ocr engine");
    }

    /// Visual parity ST-01 (#355): a non-blank query renders the
    /// real filtered settings in place -- live controls with
    /// their card headers and help -- instead of a flat
    /// navigation index. The query and the active tab stay put,
    /// the matching card's control is interactive, and cards
    /// without a matching descriptor are filtered out.
    #[gpui_kit::test]
    fn search_renders_live_filtered_settings_in_place(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let original = easyscanlate_settings::get(|s| s.clone());
        let initial_autosave = easyscanlate_settings::Settings::default().autosave_enabled;
        let settings = cx.new(|_| SettingsState::new(easyscanlate_settings::Settings::default()));
        let settings_for_view = settings.clone();
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings_for_view,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));

        // Start on OCR: search must render the matching controls
        // in place rather than navigate the shell to their tab.
        assert!(view.update(vcx, |view, cx| view.select_tab(SettingsTab::Ocr, cx)));
        vcx.update(|window, cx| window.render_frame(cx));

        let search_input = view.read_with(vcx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("back up open", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            view.read_with(vcx, |view, _cx| view.active_tab()),
            SettingsTab::Ocr,
            "searching must not switch the active tab"
        );
        assert_eq!(
            view.read_with(vcx, |view, cx| view.search().query(cx).to_string()),
            "back up open",
            "the query must stay in the input while results are edited"
        );

        // Only the autosave descriptor matches; its card renders
        // the real checkbox (the control itself, not a row), and
        // the automation card is filtered out.
        let matches = registry::search_fields("back up open");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "autosave_enabled");
        let bounds = vcx
            .debug_bounds("general-autosave-enabled")
            .expect("the matching card's real checkbox draws in place");
        assert!(
            vcx.debug_bounds("general-auto-style-detect").is_none(),
            "cards without a matching descriptor are filtered out"
        );
        assert!(
            vcx.debug_bounds("settings-search-result-autosave_enabled")
                .is_none(),
            "the old flat navigation row must not render"
        );

        // The rendered control is live: clicking the checkbox
        // beside the wrapper's start edge persists through the
        // real settings write path.
        let click_point =
            gpui_kit::Point::new(bounds.origin.x + gpui_kit::px(12.), bounds.center().y);
        vcx.simulate_mouse_down(click_point, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(click_point, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_ne!(
            settings.read_with(vcx, |state, _cx| state.settings().autosave_enabled),
            initial_autosave,
            "the filtered-in checkbox must drive the real setting"
        );

        // Restore the process-wide store this write touched.
        settings.update(vcx, |state, cx| {
            let _ = state.update(|s| *s = original, cx);
        });
    }

    /// ST-01 (#355) card filtering across modules: a search for
    /// "shadow" renders the Styling shadow card's live switch and
    /// leaves the unrelated typography card out; no other module
    /// contributes a match.
    #[gpui_kit::test]
    fn search_filters_cards_across_modules(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let search_input = view.read_with(vcx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("shadow", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let matches = registry::search_fields("shadow");
        assert!(!matches.is_empty());
        assert!(
            matches
                .iter()
                .all(|field| field.id.starts_with("style_shadow")),
            "only the Styling shadow fields match the query"
        );
        assert!(
            vcx.debug_bounds("styling-shadow-enabled").is_some(),
            "the shadow card's live switch must draw"
        );
        assert!(
            vcx.debug_bounds("styling-auto-size").is_none(),
            "the non-matching typography card is filtered out"
        );
        assert!(
            vcx.debug_bounds("general-autosave-enabled").is_none(),
            "a module with no matching descriptor does not draw"
        );
    }

    /// ST-02 (#356) search coverage: the legacy Project terms
    /// draw the real Project body, and provider names,
    /// recommended descriptions/docs, and the Manage Models
    /// Options card are all searchable through the live
    /// Translation body.
    #[gpui_kit::test]
    fn search_covers_project_and_translation_catalog_terms(cx: &mut TestAppContext) {
        use super::super::tabs::project::PROJECT_TAB_EMPTY_SELECTOR;
        use super::super::tabs::translation::TRANSLATION_OPTIONS_SELECTOR;

        cx.update(crate::bootstrap::init_app);
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let search_input = view.read_with(vcx, |view, _cx| view.search().input().clone());
        let set_query = |query: &str, vcx: &mut VisualTestContext| {
            let query = query.to_string();
            vcx.update(|window, cx| {
                search_input.update(cx, |state, cx| {
                    state.set_value(query, window, cx);
                });
            });
            vcx.update(|window, cx| window.render_frame(cx));
        };

        // Project: the legacy series-card terms draw the real
        // Project body instead of the no-match state.
        set_query("series", vcx);
        assert!(
            vcx.debug_bounds(PROJECT_TAB_EMPTY_SELECTOR).is_some(),
            "the project series card must draw for its legacy term"
        );
        assert!(
            vcx.debug_bounds(TRANSLATION_OPTIONS_SELECTOR).is_none(),
            "unrelated translation cards stay out"
        );

        // Translation provider names: only the matching row is
        // drawn (legacy provider_matches on id + name).
        set_query("deepseek", vcx);
        assert!(
            vcx.debug_bounds("translation-provider:deepseek").is_some(),
            "a provider name must find its row"
        );
        assert!(
            vcx.debug_bounds("translation-provider:openai").is_none(),
            "non-matching provider rows stay filtered out"
        );
        assert!(
            vcx.debug_bounds(PROJECT_TAB_EMPTY_SELECTOR).is_none(),
            "project cards stay out of an unrelated query"
        );

        // Recommended descriptions and Docs links find their
        // rows through the live catalogue.
        set_query("docs", vcx);
        assert!(
            vcx.debug_bounds("translation-recommended:kilo").is_some(),
            "the recommended Docs link must make its row searchable"
        );
        assert!(
            vcx.debug_bounds("translation-provider:deepseek").is_none(),
            "provider rows without a docs match stay out"
        );

        // The legacy Options card terms (including the Manage
        // Models action) draw the Options section.
        set_query("manage models", vcx);
        assert!(
            vcx.debug_bounds(TRANSLATION_OPTIONS_SELECTOR).is_some(),
            "Manage Models must find the translation Options card"
        );
    }

    /// Advanced/Updates wiring (#116): selecting either
    /// navigation tab renders the retained AdvancedTab
    /// entity, with its section following the active tab.
    #[gpui_kit::test]
    fn advanced_and_updates_tabs_render_the_retained_entity(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let changed = view.update(vcx, |view, cx| view.select_tab(SettingsTab::Updates, cx));
        assert!(changed);
        vcx.update(|window, cx| window.render_frame(cx));
        let section = view.read_with(vcx, |view, cx| view.advanced_tab().read(cx).section());
        assert_eq!(section, SettingsTab::Updates);
        assert!(
            vcx.debug_bounds(super::super::tabs::advanced::UPDATES_CARD_SELECTOR)
                .is_some(),
            "updates section must draw on the Updates tab"
        );

        let changed = view.update(vcx, |view, cx| view.select_tab(SettingsTab::Advanced, cx));
        assert!(changed);
        vcx.update(|window, cx| window.render_frame(cx));
        let section = view.read_with(vcx, |view, cx| view.advanced_tab().read(cx).section());
        assert_eq!(section, SettingsTab::Advanced);
        assert!(
            vcx.debug_bounds(super::super::tabs::advanced::ADVANCED_SECTION_SELECTOR)
                .is_some(),
            "paths section must draw on the Advanced tab"
        );
    }

    /// Visual parity ST-09 (#363): Iced's Advanced page held only
    /// the Translation transfer card, so it must paint first under
    /// the page heading -- above the GPUI-only Paths, File
    /// association and Diagnostics cards -- and keep its export
    /// row inside the initial tab-body viewport at the dialog's
    /// default geometry.
    #[gpui_kit::test]
    fn advanced_transfer_card_keeps_the_initial_viewport(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        // The transfer card only draws its full legacy body with a
        // bound project; without one it collapses to its empty
        // state and the ordering assertion would be trivial.
        let model = cx.new(|_| {
            crate::features::project::model::ProjectModel::new(easyscanlate_model::Project::new())
        });
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        // A regular desktop window, so the inline-mounted
        // settings surface has the body viewport a real dialog
        // gets at the same size.
        vcx.simulate_resize(size(px(1280.), px(800.)));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_project(Some(model.clone()), window, cx);
            });
        });
        // The shell also binds the Advanced tab directly (the
        // transfer card sits on the current project).
        let advanced_tab = view.read_with(vcx, |view, _cx| view.advanced_tab().clone());
        vcx.update(|window, cx| {
            advanced_tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(model.clone()), cx);
            });
        });
        assert!(view.update(vcx, |view, cx| view.select_tab(SettingsTab::Advanced, cx)));
        vcx.update(|window, cx| window.render_frame(cx));

        let body = vcx
            .debug_bounds(SETTINGS_BODY_SELECTOR)
            .expect("the tab body is painted");
        let transfer = vcx
            .debug_bounds(super::super::tabs::advanced::TRANSFER_CARD_SELECTOR)
            .expect("the legacy transfer card is painted");
        let paths = vcx
            .debug_bounds(super::super::tabs::advanced::ADVANCED_SECTION_SELECTOR)
            .expect("the paths card is painted");

        // Legacy order: the transfer card is the Advanced page's
        // first card, above the GPUI-only additions.
        assert!(
            transfer.origin.y < paths.origin.y,
            "the legacy transfer card must paint above the paths card: {:?} vs {:?}",
            transfer.origin,
            paths.origin
        );

        // The card's export row -- the only legacy control -- is
        // visible without scrolling the initial viewport.
        let export = vcx
            .debug_bounds(super::super::tabs::advanced::EXPORT_PROFILE_SELECTOR)
            .expect("the export profile row is painted");
        let body_bottom = f32::from(body.origin.y) + f32::from(body.size.height);
        assert!(
            f32::from(transfer.origin.y) >= f32::from(body.origin.y),
            "the transfer card starts above the body viewport: {:?} vs {:?}",
            transfer.origin,
            body.origin
        );
        assert!(
            f32::from(export.origin.y) + f32::from(export.size.height) <= body_bottom + 0.5,
            "the legacy export row leaves the initial viewport: row {:?}+{:?}, body bottom {body_bottom}",
            export.origin,
            export.size.height
        );
    }

    /// #303: the four independent booleans render as checkboxes
    /// in the mounted settings view (General, then Updates) --
    /// the legacy Iced `checkbox` control, not `Switch`.
    #[gpui_kit::test]
    fn independent_booleans_render_as_checkboxes(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));

        for selector in [
            "general-auto-style-detect",
            "general-auto-sfx-filter",
            "general-autosave-enabled",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector} must draw");
        }

        assert!(view.update(vcx, |view, cx| view.select_tab(SettingsTab::Updates, cx)));
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(super::super::tabs::advanced::AUTO_CHECK_SELECTOR)
                .is_some(),
            "the Updates auto-check checkbox must draw"
        );
    }

    /// Project tab wiring (#261): with no project supplied the
    /// retained ProjectTab draws its empty state; once the shell
    /// binds the active model the real series and target-profile
    /// controls replace it.
    #[gpui_kit::test]
    fn project_tab_renders_empty_state_then_the_model_controls(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        // Build the model before add_window_view: the returned
        // VisualTestContext keeps its mutable borrow of the test
        // context for its own lifetime.
        let model = cx.new(|_| {
            crate::features::project::model::ProjectModel::new(easyscanlate_model::Project::new())
        });
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(view.update(vcx, |view, cx| view.select_tab(SettingsTab::Project, cx)));
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(super::super::tabs::project::PROJECT_TAB_EMPTY_SELECTOR)
                .is_some(),
            "no active project draws the empty state"
        );

        vcx.update(|window, cx| {
            // Keep the test's strong handle: the tab stores a weak
            // model reference so app-lifetime owners do not pin a
            // closed document tab's model.
            view.update(cx, |view, cx| {
                view.set_project(Some(model.clone()), window, cx)
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(super::super::tabs::project::PROJECT_TAB_SERIES_SELECTOR)
                .is_some(),
            "a bound model draws the series control"
        );
        assert!(
            vcx.debug_bounds(super::super::tabs::project::PROJECT_TAB_PROFILE_SELECTOR)
                .is_some(),
            "a bound model draws the target-profile control"
        );
        assert!(
            vcx.debug_bounds(super::super::tabs::project::PROJECT_TAB_EMPTY_SELECTOR)
                .is_none(),
            "the empty state is gone once a project is bound"
        );
    }

    /// Minimal host for the real Root dialog test: a tracked
    /// invoking button plus the settings entity, opened
    /// through SettingsView::open exactly as the shell does.
    struct HostView {
        settings_view: Entity<SettingsView>,
        invoking: FocusHandle,
        events: Vec<SettingsViewEvent>,
        _subscription: Subscription,
    }

    impl HostView {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            let settings_view = cx.new(|cx| {
                SettingsView::new(
                    window,
                    cx,
                    settings.clone(),
                    translation_session.clone(),
                    UpdaterHandle::new(),
                )
            });
            let subscribed = cx.subscribe(&settings_view, |this, _view, event, _cx| {
                this.events.push(*event);
            });
            Self {
                settings_view,
                invoking: cx.focus_handle(),
                events: Vec::new(),
                _subscription: subscribed,
            }
        }
    }

    impl Render for HostView {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let invoking = self.invoking.clone();
            div().flex().child(
                div()
                    .debug_selector(|| "host-open-settings".to_string())
                    .child(
                        Button::new("open-settings")
                            .label("Settings")
                            .track_focus(&invoking)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                let view = this.settings_view.clone();
                                let invoking = this.invoking.clone();
                                SettingsView::open(&view, Some(invoking), window, cx);
                            })),
                    ),
            )
        }
    }

    /// The output of a task the test has already run to
    /// completion (same helper shape as the NewProject tests).
    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("the task has not finished; run the executor first"),
        }
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// Root-hosted lifecycle (acceptance): opening from the
    /// invoking control focuses the search input once, tab
    /// clicks switch the retained active tab without losing
    /// search text, and programmatic close emits Closed once
    /// and returns focus to the invoking control.
    #[gpui_kit::test]
    fn root_dialog_opens_focuses_search_switches_tabs_and_restores_focus(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let (settings_view, invoking) = host.read_with(cx, |host, _cx| {
            (host.settings_view.clone(), host.invoking.clone())
        });
        let search_input = settings_view.read_with(cx, |view, _cx| view.search().input().clone());

        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!settings_view.read_with(cx, |view, _cx| view.is_open()));

        // Open through the invoking button click.
        click_selector(&mut vcx, "host-open-settings");
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
        vcx.update(|window, cx| {
            assert!(
                search_input.read(cx).focus_handle(cx).is_focused(window),
                "opening must focus the search input once"
            );
        });

        // Clicking the OCR tab switches the retained active tab
        // and the body shell for it.
        click_selector(&mut vcx, SettingsTab::Ocr.element_id());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            settings_view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::Ocr
        );
        assert!(vcx.debug_bounds(SETTINGS_BODY_SELECTOR).is_some());

        // Typed search text survives the switch and renders.
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("font size", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let query = settings_view.read_with(cx, |view, cx| view.search().trimmed_query(cx));
        assert_eq!(query, "font size");
        assert_eq!(
            settings_view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::Ocr,
            "search edits must not reset the active tab"
        );

        // Programmatic close: Closed once, focus restored to
        // the invoking control, dialog no longer open.
        vcx.update(|window, cx| {
            settings_view.update(cx, |view, cx| view.close(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!settings_view.read_with(cx, |view, _cx| view.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                invoking.is_focused(window),
                "close must restore focus to the invoking control"
            );
        });
        let host_events = host.read_with(cx, |host, _cx| host.events.clone());
        assert_eq!(host_events, vec![SettingsViewEvent::Closed]);

        // A second close is a no-op: no second Closed event.
        vcx.update(|window, cx| {
            settings_view.update(cx, |view, cx| view.close(window, cx));
        });
        cx.run_until_parked();
        let host_events = host.read_with(cx, |host, _cx| host.events.clone());
        assert_eq!(host_events, vec![SettingsViewEvent::Closed]);
    }

    /// Visual parity ST-03 (#357) / SH-06 (#327): the surface
    /// takes the legacy 80% of the window in both axes (iced's
    /// 1-8-1 split) instead of a fixed 860x600, and the sidebar
    /// keeps the legacy 170 design width scaled by the UI font
    /// size instead of a fixed 208px. The reported 1024x600
    /// window is pinned after a live resize, so the dialog cannot
    /// regress to the old fixed surface outside the opening size.
    ///
    /// SH-08 (#329) rides the same opening: the kit Root paints
    /// the one modal backdrop from the theme's `overlay` role,
    /// recorded as the accepted deviation (P8 audit section 4).
    /// Pin the role, the single layer and the full-window
    /// coverage, title/tab strip included, so the depth cannot
    /// drift silently.
    #[gpui_kit::test]
    fn root_dialog_takes_legacy_modal_fraction_and_sidebar_scale(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::bootstrap::init_app(cx);
            // Read the resting geometry: the default entrance slides
            // the surface down from the window top.
            cx.set_reduce_motion(true);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        // The default SlideDown entrance scales the centered top
        // offset by its progress; draw, park, and draw again so the
        // presence animation settles before the geometry is read
        // (same sequence as the New Project geometry test).
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = vcx.update(|window, _cx| window.viewport_size());
        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the settings surface is painted");
        // Layout rounds the painted surface to whole pixels.
        let expected_width = f32::from(viewport.width) * SETTINGS_DIALOG_FRACTION;
        let expected_height = f32::from(viewport.height) * SETTINGS_DIALOG_FRACTION;
        assert!(
            (f32::from(surface.size.width) - expected_width).abs() <= 1.0,
            "the surface takes 80% of the window width: {:?} vs {expected_width}",
            surface.size.width
        );
        assert!(
            (f32::from(surface.size.height) - expected_height).abs() <= 1.0,
            "the surface takes 80% of the window height: {:?} vs {expected_height}",
            surface.size.height
        );
        let expected_x = (viewport.width - surface.size.width) * 0.5;
        let expected_y = (viewport.height - surface.size.height) * 0.5;
        assert!(
            (f32::from(surface.origin.x) - f32::from(expected_x)).abs() <= 0.5,
            "the surface is horizontally centered: {:?} vs {expected_x:?}",
            surface.origin.x
        );
        assert!(
            (f32::from(surface.origin.y) - f32::from(expected_y)).abs() <= 0.5,
            "the surface is vertically centered: {:?} in {:?} for {:?} vs {expected_y:?}",
            surface.origin.y,
            viewport.height,
            surface.size.height
        );

        // SH-08 (#329): the kit Root paints exactly one modal
        // backdrop from the theme's `overlay` role (the accepted
        // deviation recorded in the P8 audit), and it spans the
        // whole window, title/tab strip included. Iced instead
        // dimmed per overlay at 40/45/55/70% and kept a live title
        // bar under a visual-only strip; the kit Root owns the
        // layer and exposes no per-dialog depth.
        let (scrim_fill, scrim_alpha, scrim_is_dark): (gpui_kit::Background, f32, bool) = vcx
            .update(|_window, cx| {
                let theme = gpui_kit::component::Theme::global(cx);
                (theme.overlay.into(), theme.overlay.a, theme.is_dark())
            });
        let recorded_alpha = if scrim_is_dark { 0.20 } else { 0.05 };
        assert!(
            (scrim_alpha - recorded_alpha).abs() <= 0.005,
            "the recorded scrim depth is the kit overlay role: {scrim_alpha} vs {recorded_alpha}"
        );
        let scrims = vcx.update(|window, _cx| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.background == scrim_fill)
                .map(|quad| quad.bounds)
                .collect::<Vec<_>>()
        });
        assert_eq!(
            scrims.len(),
            1,
            "only the Root's modal backdrop paints the overlay role: {scrims:?}"
        );
        let expected_scrim = gpui_kit::Bounds {
            origin: point(px(0.), px(0.)),
            size: viewport,
        }
        .scale(vcx.update(|window, _cx| window.scale_factor()));
        assert_eq!(
            scrims[0], expected_scrim,
            "the scrim covers the whole window, title/tab strip included"
        );

        // The sidebar is 170px at the 12pt design base and doubles
        // with the UI font size, exactly like iced scale::s(170).
        // The Root copies the theme's base font into the window rem
        // size before each frame, so zoom goes through the theme.
        let measure_sidebar = |vcx: &mut VisualTestContext, font_size: f32| {
            vcx.update(|window, cx| {
                gpui_kit::component::Theme::update(cx, |theme| {
                    theme.font_size = px(font_size);
                });
                window.render_frame(cx);
            });
            vcx.run_until_parked();
            f32::from(
                vcx.debug_bounds(SETTINGS_SIDEBAR_SELECTOR)
                    .expect("the settings sidebar is painted")
                    .size
                    .width,
            )
        };
        let default_sidebar = measure_sidebar(&mut vcx, 12.0);
        assert!(
            (default_sidebar - 170.0).abs() <= 0.5,
            "the sidebar keeps the legacy 170px at 12pt: {default_sidebar}"
        );
        let zoomed_sidebar = measure_sidebar(&mut vcx, 24.0);
        assert!(
            (zoomed_sidebar - 340.0).abs() <= 1.0,
            "the sidebar doubles with the UI font size: {zoomed_sidebar}"
        );
        vcx.update(|window, cx| {
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.font_size = px(12.);
            });
            window.render_frame(cx);
        });

        // SH-06 (#327): the reported 1024x600 window follows the same
        // 80% policy after a live resize instead of snapping back to
        // a fixed 860x600 card; the surface stays centered and the
        // 12pt sidebar keeps the legacy 170px.
        vcx.simulate_resize(size(px(1024.), px(600.)));
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        let small_viewport = vcx.update(|window, _cx| window.viewport_size());
        assert_eq!(small_viewport, size(px(1024.), px(600.)));
        let small_surface = vcx
            .debug_bounds("dialog-0")
            .expect("the settings surface is painted after the resize");
        let expected_small_width = f32::from(small_viewport.width) * SETTINGS_DIALOG_FRACTION;
        let expected_small_height = f32::from(small_viewport.height) * SETTINGS_DIALOG_FRACTION;
        assert!(
            (f32::from(small_surface.size.width) - expected_small_width).abs() <= 1.0,
            "the resized surface takes 80% of a 1024px window: {:?} vs {expected_small_width}",
            small_surface.size.width
        );
        assert!(
            (f32::from(small_surface.size.height) - expected_small_height).abs() <= 1.0,
            "the resized surface takes 80% of a 600px window: {:?} vs {expected_small_height}",
            small_surface.size.height
        );
        let expected_small_x = (small_viewport.width - small_surface.size.width) * 0.5;
        let expected_small_y = (small_viewport.height - small_surface.size.height) * 0.5;
        assert!(
            (f32::from(small_surface.origin.x) - f32::from(expected_small_x)).abs() <= 0.5,
            "the resized surface stays horizontally centered: {:?} vs {expected_small_x:?}",
            small_surface.origin.x
        );
        assert!(
            (f32::from(small_surface.origin.y) - f32::from(expected_small_y)).abs() <= 0.5,
            "the resized surface stays vertically centered: {:?} vs {expected_small_y:?}",
            small_surface.origin.y
        );
        let small_sidebar = f32::from(
            vcx.debug_bounds(SETTINGS_SIDEBAR_SELECTOR)
                .expect("the settings sidebar is painted after the resize")
                .size
                .width,
        );
        assert!(
            (small_sidebar - 170.0).abs() <= 0.5,
            "the sidebar keeps the legacy 170px at 12pt after a resize: {small_sidebar}"
        );
    }

    /// Visual parity ST-04 (#358): every settings tab row keeps the
    /// legacy visual language -- a 32px row, an 8px inset, a 3x18
    /// accent bar on the selected tab, a 14px leading Lucide icon
    /// 18px from the row edge (8px padding + 3px bar + 7px gap),
    /// and a 13px label -- and the accent marker follows the
    /// active tab.
    #[gpui_kit::test]
    fn root_dialog_tab_rows_keep_legacy_accent_bar_icon_and_height(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, _host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        // Let the SlideDown entrance settle (the ST-03 sequence).
        for _ in 0..3 {
            cx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        }

        // Every row is 32px high and carries a 14px icon wrapper,
        // left-aligned after the 8px padding, 3px bar and 7px gap.
        for tab in SettingsTab::ALL {
            let row = vcx
                .debug_bounds(tab.element_id())
                .unwrap_or_else(|| panic!("row missing: {tab:?}"));
            assert!(
                (f32::from(row.size.height) - 32.0).abs() <= 0.5,
                "{tab:?} row height is {}",
                row.size.height
            );
            let icon = vcx
                .debug_bounds(tab.icon_selector())
                .unwrap_or_else(|| panic!("icon missing: {tab:?}"));
            assert!(
                (f32::from(icon.size.width) - 14.0).abs() <= 0.5
                    && (f32::from(icon.size.height) - 14.0).abs() <= 0.5,
                "{tab:?} icon is not 14px: {:?}",
                icon.size
            );
            assert!(
                (f32::from(icon.origin.x - row.origin.x) - 18.0).abs() <= 0.5,
                "{tab:?} icon starts {}px into the row",
                f32::from(icon.origin.x - row.origin.x)
            );
        }

        // General starts selected: its 3x18 accent bar sits 8px in
        // and vertically centered; no other tab tags a bar.
        let general_row = vcx
            .debug_bounds(SettingsTab::General.element_id())
            .expect("General row is drawn");
        let general_bar = vcx
            .debug_bounds(SettingsTab::General.accent_selector())
            .expect("the selected tab draws its accent bar");
        assert!(
            (f32::from(general_bar.size.width) - 3.0).abs() <= 0.5
                && (f32::from(general_bar.size.height) - 18.0).abs() <= 0.5,
            "the accent bar is not 3x18: {:?}",
            general_bar.size
        );
        assert!(
            (f32::from(general_bar.origin.x - general_row.origin.x) - 8.0).abs() <= 0.5,
            "the accent bar is not inset by the 8px row padding"
        );
        assert!(
            (f32::from(general_bar.origin.y - general_row.origin.y) - 7.0).abs() <= 0.5,
            "the accent bar is not vertically centered in the row"
        );
        for tab in SettingsTab::ALL
            .iter()
            .filter(|tab| **tab != SettingsTab::General)
        {
            assert!(
                vcx.debug_bounds(tab.accent_selector()).is_none(),
                "{tab:?} must not draw the selected accent bar"
            );
        }

        // Selecting Inpaint moves the marker with the active tab.
        click_selector(&mut vcx, SettingsTab::Inpaint.element_id());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(SettingsTab::General.accent_selector())
                .is_none(),
            "the previous tab loses the accent bar"
        );
        let inpaint_row = vcx
            .debug_bounds(SettingsTab::Inpaint.element_id())
            .expect("Inpaint row is drawn");
        let inpaint_bar = vcx
            .debug_bounds(SettingsTab::Inpaint.accent_selector())
            .expect("the selected accent bar moves to Inpaint");
        assert!(
            (f32::from(inpaint_bar.origin.x - inpaint_row.origin.x) - 8.0).abs() <= 0.5,
            "the moved accent bar keeps the 8px inset"
        );
    }

    /// Visual parity ST-06 (#359): the settings sidebar keeps the
    /// iced left rail -- a black-50% panel with an 8px left radius,
    /// a 12px inset and a 10px rhythm -- the 12px Search icon with
    /// the 6x8 / 12px field, a 1px 8% rule under the search block,
    /// and the SearchX no-match card with the query echo.
    #[gpui_kit::test]
    fn root_dialog_sidebar_keeps_legacy_panel_search_and_empty_state(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::bootstrap::init_app(cx);
            // Pin the design base and the resting geometry (the
            // ST-03 sequence), so the global font-size race cannot
            // shift the measured rem.
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.font_size = px(12.);
            });
            cx.set_reduce_motion(true);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let settings_view = host.read_with(cx, |host, _cx| host.settings_view.clone());

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        // Settle the SlideDown entrance (the ST-03 sequence).
        for _ in 0..3 {
            cx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        }

        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        assert!(
            (rem - 12.0).abs() <= 0.5,
            "the stored rem base is 12pt: {rem}"
        );
        let padding = rem; // 12 design px
        let gap = rem * 10.0 / 12.0; // 10 design px

        let sidebar = vcx
            .debug_bounds(SETTINGS_SIDEBAR_SELECTOR)
            .expect("the sidebar is painted");
        let body = vcx
            .debug_bounds(SETTINGS_BODY_SELECTOR)
            .expect("the tab body is painted");

        // The panel stretches with the dialog instead of hugging
        // the tab list: it is as tall as the tab body beside it.
        assert!(
            (f32::from(sidebar.size.height) - f32::from(body.size.height)).abs() <= 0.5,
            "the sidebar panel is not full height: {:?} vs {:?}",
            sidebar.size,
            body.size
        );

        // The panel paints iced's black-50% fill with only the left
        // corners rounded 8px; the right side stays square.
        let scale = vcx.update(|window, _cx| window.scale_factor());
        let fill: gpui_kit::Background = black().opacity(SIDEBAR_PANEL_ALPHA).into();
        let panel = vcx.update(|window, _cx| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == sidebar.scale(scale) && quad.background == fill)
                .max_by_key(|quad| quad.order)
        });
        let panel = panel.expect("the sidebar paints its black-50% panel");
        let left_radius = px(8.).scale(scale);
        assert_eq!(
            panel.corner_radii.top_left, left_radius,
            "the panel keeps the legacy 8px top-left radius"
        );
        assert_eq!(
            panel.corner_radii.bottom_left, left_radius,
            "the panel keeps the legacy 8px bottom-left radius"
        );
        assert_eq!(
            panel.corner_radii.top_right,
            px(0.).scale(scale),
            "the panel's right corners stay square"
        );
        assert_eq!(
            panel.corner_radii.bottom_right,
            px(0.).scale(scale),
            "the panel's right corners stay square"
        );

        // 12px inset: the search block starts at the panel padding
        // and the 12x12 Search icon at the block's start edge.
        let search = vcx
            .debug_bounds(SETTINGS_SEARCH_BLOCK_SELECTOR)
            .expect("the sidebar search block is painted");
        assert!(
            (f32::from(search.origin.x - sidebar.origin.x) - padding).abs() <= 0.5,
            "the search block is not inset by the 12px panel padding"
        );
        assert!(
            (f32::from(search.origin.y - sidebar.origin.y) - padding).abs() <= 0.5,
            "the search block does not start at the panel's top padding"
        );
        let icon = vcx
            .debug_bounds(SETTINGS_SEARCH_ICON_SELECTOR)
            .expect("the search icon is painted");
        assert!(
            (f32::from(icon.size.width) - 12.0).abs() <= 0.5
                && (f32::from(icon.size.height) - 12.0).abs() <= 0.5,
            "the search icon is not the legacy 12px: {:?}",
            icon.size
        );
        assert!(
            (f32::from(icon.origin.x - search.origin.x)).abs() <= 0.5,
            "the search icon does not lead the search row"
        );

        // The field spans the inner width; the 6x8 field inset and
        // 12px text are the shared Input metrics pinned below.
        let field = vcx
            .debug_bounds(SETTINGS_SEARCH_FIELD_SELECTOR)
            .expect("the search field is painted");
        let inner_width = f32::from(sidebar.size.width) - 2.0 * padding;
        assert!(
            (f32::from(field.size.width) - inner_width).abs() <= 0.5,
            "the search field is not inset by the panel padding: {:?} vs {inner_width}",
            field.size.width
        );
        assert_eq!(
            (
                SEARCH_FIELD_TEXT.0 * 12.0,
                SEARCH_FIELD_PADDING_X.0 * 12.0,
                SEARCH_FIELD_PADDING_Y.0 * 12.0,
            ),
            (12.0, 8.0, 6.0),
            "the search field keeps iced's 12px text and 6x8 padding"
        );

        // 1px rule under the search block, full inner width, one
        // 10px gap above and below it (the sidebar rhythm).
        let rule = vcx
            .debug_bounds(SETTINGS_SEARCH_RULE_SELECTOR)
            .expect("the search rule is painted");
        assert!(
            (f32::from(rule.size.width) - inner_width).abs() <= 0.5,
            "the rule does not span the sidebar inner width: {:?} vs {inner_width}",
            rule.size.width
        );
        assert!(
            (f32::from(rule.size.height) - 1.0).abs() <= 0.5,
            "the rule is not the legacy 1px hairline: {:?}",
            rule.size.height
        );
        assert!(
            (f32::from(rule.origin.x - sidebar.origin.x) - padding).abs() <= 0.5,
            "the rule does not start at the panel padding"
        );
        assert!(
            (f32::from(rule.origin.y - search.origin.y - search.size.height) - gap).abs() <= 0.5,
            "the rule is not one 10px rhythm step under the search block"
        );
        let first_tab = vcx
            .debug_bounds(SettingsTab::General.element_id())
            .expect("the first tab row is painted");
        assert!(
            (f32::from(first_tab.origin.y - rule.origin.y - rule.size.height) - gap).abs() <= 0.5,
            "the tab list is not one 10px rhythm step under the rule"
        );

        // ST-06 empty state: a nonsense query draws the settings card
        // with the 16px SearchX icon and the echoed query, then the
        // 11px example hint, instead of a single muted line.
        let search_input = settings_view.read_with(cx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("zzzz", window, cx);
            });
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        let empty = vcx
            .debug_bounds(SETTINGS_EMPTY_STATE_SELECTOR)
            .expect("the no-match card is painted");
        let empty_icon = vcx
            .debug_bounds(SETTINGS_EMPTY_STATE_ICON_SELECTOR)
            .expect("the no-match card paints the SearchX icon");
        assert!(
            (f32::from(empty_icon.size.width) - 16.0).abs() <= 0.5
                && (f32::from(empty_icon.size.height) - 16.0).abs() <= 0.5,
            "the SearchX icon is not the legacy 16px: {:?}",
            empty_icon.size
        );
        assert!(
            empty.size.height > empty_icon.size.height,
            "the no-match card is only its icon row: {:?}",
            empty.size
        );
        let empty_inset = 1.0 + rem * 14.0 / 12.0;
        assert!(
            (f32::from(empty_icon.origin.x - empty.origin.x) - empty_inset).abs() <= 0.5,
            "the SearchX icon does not keep the card's border + 14px inset"
        );
    }

    /// ST-06 (#359): the legacy no-match copy echoes the query in
    /// curly quotes and lists the searchable setting families.
    #[test]
    fn empty_state_echoes_the_query_and_lists_examples() {
        assert_eq!(
            super::empty_state_message("aurora"),
            "No settings match \u{201c}aurora\u{201d}."
        );
        assert!(
            super::EMPTY_STATE_HINT.starts_with("Try a different term"),
            "the hint keeps the legacy lead-in: {}",
            super::EMPTY_STATE_HINT
        );
        for example in ["font", "OCR", "inpaint"] {
            assert!(
                super::EMPTY_STATE_HINT.contains(example),
                "the hint drops the {example} example"
            );
        }
    }

    /// Visual parity ST-07: every tab draws its fields inside the
    /// legacy card primitive -- a surface with the accent 14px
    /// header icon, the 10px inset, a 13px title and a 11px muted
    /// subtitle -- instead of bare gap columns.
    #[gpui_kit::test]
    fn every_tab_draws_the_legacy_settings_card_primitive(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));

        // Directly mounted SettingsView uses GPUI's default rem, not
        // the app's 12pt Root; convert the card design rems.
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        let expected_icon = rem * 14.0 / 12.0;
        let expected_inset = 1.0 + rem * 10.0 / 12.0;

        let cases: &[(SettingsTab, &str)] = &[
            (SettingsTab::General, "general-automation-card"),
            (SettingsTab::Project, "project-series-card"),
            (SettingsTab::Appearance, "general-font-card"),
            (SettingsTab::Ocr, "ocr-engine-card"),
            (SettingsTab::Inpaint, "inpaint-auto-card"),
            (SettingsTab::Translation, "translation-connected-card"),
            (SettingsTab::Advanced, "advanced-paths-section"),
            (SettingsTab::Updates, "advanced-updates-card"),
        ];
        for (tab, card_id) in cases {
            view.update(vcx, |view, cx| {
                view.select_tab(*tab, cx);
            });
            vcx.update(|window, cx| window.render_frame(cx));

            let card = vcx
                .debug_bounds(card_id)
                .unwrap_or_else(|| panic!("{tab:?} card is missing: {card_id}"));
            // debug_bounds takes a 'static selector; these are
            // per-case test ids, so leak the formatted names.
            let icon_id: &'static str = Box::leak(format!("{card_id}-icon").into_boxed_str());
            let icon = vcx
                .debug_bounds(icon_id)
                .unwrap_or_else(|| panic!("{tab:?} card icon is missing: {icon_id}"));
            let title_id: &'static str = Box::leak(format!("{card_id}-title").into_boxed_str());
            assert!(
                vcx.debug_bounds(title_id).is_some(),
                "{tab:?} card title is missing"
            );
            assert!(
                (f32::from(icon.size.width) - expected_icon).abs() <= 0.6
                    && (f32::from(icon.size.height) - expected_icon).abs() <= 0.6,
                "{tab:?} card icon is not the 14px design size: {:?} vs {expected_icon}",
                icon.size
            );
            let inset_x = f32::from(icon.origin.x) - f32::from(card.origin.x);
            assert!(
                (inset_x - expected_inset).abs() <= 1.0,
                "{tab:?} card icon does not keep the border + 10px padding inset: {inset_x} vs {expected_inset}"
            );
            assert!(
                card.size.height > icon.size.height,
                "{tab:?} card is only the header height: {:?}",
                card.size
            );
        }
    }

    /// Visual parity ST-08: the field-bearing tabs keep Iced's form
    /// spine -- a fixed 160px label column, an 8px gap and the control
    /// on the same vertical center line -- with a 12px label over an
    /// 11px helper. The port had stacked labels above full-width
    /// controls (or floated a 176px control to the right edge), so
    /// the spine was lost and the cards grew taller.
    #[gpui_kit::test]
    fn form_rows_keep_the_legacy_label_spine(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        // The series and transfer rows only draw with a bound model.
        let model = cx.new(|_| {
            crate::features::project::model::ProjectModel::new(easyscanlate_model::Project::new())
        });
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let settings = default_settings(cx);
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings,
                translation_session,
                UpdaterHandle::new(),
            )
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_project(Some(model.clone()), window, cx);
            });
        });
        // The shell also binds the Advanced tab directly (the
        // transfer card sits on the current project).
        let advanced_tab = view.read_with(vcx, |view, _cx| view.advanced_tab().clone());
        vcx.update(|window, cx| {
            advanced_tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(model.clone()), cx);
            });
        });
        // Directly mounted SettingsView uses GPUI's default rem, not
        // the app's 12pt Root; convert the design rems.
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));

        let cases: &[(SettingsTab, &str, &str)] = &[
            (SettingsTab::Ocr, "ocr_workers", "ocr_workers-helper"),
            (
                SettingsTab::Project,
                "project-series",
                "project-series-helper",
            ),
            (
                SettingsTab::Advanced,
                "advanced-export-profile",
                super::super::tabs::advanced::TRANSFER_DESCRIPTION_SELECTOR,
            ),
        ];
        for (tab, field_id, helper_id) in cases {
            view.update(vcx, |view, cx| {
                assert!(view.select_tab(*tab, cx), "{tab:?} is selectable");
            });
            vcx.update(|window, cx| window.render_frame(cx));

            // The shared form row tags its surface, label column and
            // control slot as field-row, field-label and field-control.
            let row_id: &'static str = Box::leak(format!("{field_id}-row").into_boxed_str());
            let label_id: &'static str = Box::leak(format!("{field_id}-label").into_boxed_str());
            let control_id: &'static str =
                Box::leak(format!("{field_id}-control").into_boxed_str());
            let row = vcx
                .debug_bounds(row_id)
                .unwrap_or_else(|| panic!("{tab:?} form row is missing: {row_id}"));
            let label = vcx
                .debug_bounds(label_id)
                .unwrap_or_else(|| panic!("{tab:?} label column is missing"));
            let control = vcx
                .debug_bounds(control_id)
                .unwrap_or_else(|| panic!("{tab:?} control slot is missing"));
            assert!(
                vcx.debug_bounds(*helper_id).is_some(),
                "{tab:?} helper is missing"
            );

            // Fixed legacy 160px label column on the row's leading edge.
            let expected_column = rem * 160.0 / 12.0;
            assert!(
                (f32::from(label.size.width) - expected_column).abs() <= 0.6,
                "{tab:?} label column is not the 160px design width: {:?} vs {expected_column}",
                label.size
            );
            assert!(
                (f32::from(label.origin.x) - f32::from(row.origin.x)).abs() <= 0.5,
                "{tab:?} label does not start on the row's leading edge"
            );

            // The control follows after the legacy 8px gap.
            let expected_gap = rem * 8.0 / 12.0;
            let gap = f32::from(control.origin.x)
                - (f32::from(label.origin.x) + f32::from(label.size.width));
            assert!(
                (gap - expected_gap).abs() <= 0.6,
                "{tab:?} label/control gap is not 8px: {gap} vs {expected_gap}"
            );

            // One vertical spine through the label and control.
            let label_center = f32::from(label.origin.y) + f32::from(label.size.height) / 2.0;
            let control_center = f32::from(control.origin.y) + f32::from(control.size.height) / 2.0;
            assert!(
                (label_center - control_center).abs() <= 1.0,
                "{tab:?} label and control do not share a center line: \
                 {label_center} vs {control_center}"
            );
        }
    }

    /// ST-04: the selected row swaps its bar and icon to the accent
    /// color, its label to white and its resting fill to 9% white;
    /// idle rows are muted with no resting fill (hover is 6%).
    #[test]
    fn tab_row_colors_follow_the_legacy_selection_language() {
        let accent = crate::shell::theme::hsla([92, 190, 255, 255]);
        let muted = crate::shell::theme::hsla([153, 153, 153, 255]);
        let selected = super::tab_row_colors(true, accent, muted);
        assert_eq!(selected.bar.h, accent.h);
        assert_eq!(selected.bar.a, accent.a);
        assert_eq!(selected.icon.h, accent.h);
        assert_eq!(selected.label.l, 1.0);
        assert_eq!(selected.label.a, 1.0);
        let fill = selected
            .selected_fill
            .expect("the selected row carries the 9% fill");
        assert_eq!(fill.l, 1.0);
        assert!((fill.a - 0.09).abs() < f32::EPSILON);
        let idle = super::tab_row_colors(false, accent, muted);
        assert_eq!(idle.bar.a, 0.0);
        assert_eq!(idle.icon.h, muted.h);
        assert_eq!(idle.label.h, muted.h);
        assert_eq!(idle.label.a, muted.a);
        assert!(idle.selected_fill.is_none());
    }

    /// Visual parity ST-05 (#444): every iced tab body sat in a
    /// styled scrollable, so a long tab kept a visible scroll
    /// affordance. The GPUI body keeps the retained per-tab
    /// ScrollHandle but overlays the kit's vertical scrollbar on
    /// the viewport, pinned while the content scrolls beneath it.
    #[gpui_kit::test]
    fn settings_body_overlays_a_vertical_scrollbar(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let settings_view = host.read_with(cx, |host, _cx| host.settings_view.clone());

        // A short window keeps the (zoomed) Advanced page taller than
        // the 80% settings surface, so the wheel really scrolls it.
        vcx.simulate_resize(size(px(900.), px(500.)));
        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        // Settle the SlideDown entrance (the ST-03 sequence).
        for _ in 0..3 {
            cx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        }

        // The Advanced tab is the long tab (ST-09): switch to it
        // directly (its sidebar row is the pinned-entity seam) and
        // zoom the UI once so the body really overflows.
        settings_view.update(cx, |view, cx| {
            view.select_tab(SettingsTab::Advanced, cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.font_size = px(24.);
            });
        });
        for _ in 0..2 {
            cx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        }
        assert_eq!(
            settings_view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::Advanced
        );

        let body = vcx
            .debug_bounds(SETTINGS_BODY_SELECTOR)
            .expect("the tab body is painted");
        let bar = vcx
            .debug_bounds(SETTINGS_BODY_SCROLLBAR_SELECTOR)
            .expect("the tab body paints a scrollbar overlay");
        // The bar overlays the body's viewport, not the scrolled
        // content and not the surrounding dialog.
        assert!(
            (f32::from(bar.origin.x) - f32::from(body.origin.x)).abs() <= 0.5
                && (f32::from(bar.origin.y) - f32::from(body.origin.y)).abs() <= 0.5,
            "the scrollbar is not pinned to the body origin: {:?} vs {:?}",
            bar.origin,
            body.origin
        );
        assert!(
            (f32::from(bar.size.width) - f32::from(body.size.width)).abs() <= 0.5
                && (f32::from(bar.size.height) - f32::from(body.size.height)).abs() <= 0.5,
            "the scrollbar does not cover the body viewport: {:?} vs {:?}",
            bar.size,
            body.size
        );

        // The retained handle owns the scroll: the zoomed Advanced
        // page is taller than the body, a wheel over the body moves
        // the offset, and the bar stays put.
        let scroll_handle = settings_view.read_with(cx, |view, _cx| {
            view.navigation.scroll_handle_for(view.active_tab())
        });
        assert!(
            scroll_handle.max_offset().y > px(0.),
            "the Advanced tab must overflow the body viewport: body {:?}, bar {:?}, \
             handle bounds {:?}, max offset {:?}",
            body,
            bar,
            scroll_handle.bounds(),
            scroll_handle.max_offset()
        );
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))),
            ..Default::default()
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = settings_view.read_with(cx, |view, _cx| {
            view.navigation
                .scroll_handle_for(SettingsTab::Advanced)
                .offset()
                .y
        });
        assert!(
            offset < px(0.),
            "the wheel must scroll the retained body handle, got {offset:?}"
        );
        let bar_after = vcx
            .debug_bounds(SETTINGS_BODY_SCROLLBAR_SELECTOR)
            .expect("the scrollbar overlay stays painted while scrolling");
        assert!(
            (f32::from(bar_after.origin.y) - f32::from(bar.origin.y)).abs() <= 0.5,
            "the scrollbar must stay pinned to the viewport: {:?} -> {:?}",
            bar.origin.y,
            bar_after.origin.y
        );
    }

    /// Nested lifecycle (#117): Manage Models opens above
    /// Settings from its sidebar button, focuses its search,
    /// and programmatic close restores focus to that button
    /// while Settings stays open below it (and still closes
    /// normally afterwards, restoring focus to the invoking
    /// Settings button with exactly one Closed event).
    #[gpui_kit::test]
    fn root_dialog_manage_models_nested_open_close_restores_focus(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let (settings_view, invoking) = host.read_with(cx, |host, _cx| {
            (host.settings_view.clone(), host.invoking.clone())
        });
        let manage_dialog = settings_view.read_with(cx, |view, _cx| view.manage_models().clone());
        let manage_search =
            manage_dialog.read_with(cx, |dialog, _cx| dialog.search_input().clone());
        let manage_focus =
            settings_view.read_with(cx, |view, _cx| view.manage_models_focus.clone());

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
        assert!(!manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()));

        // Open the nested dialog from the sidebar button.
        click_selector(&mut vcx, MANAGE_MODELS_BUTTON_SELECTOR);
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()),
            "Manage Models must open nested above Settings"
        );
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "Settings stays open below the nested dialog"
        );
        vcx.update(|window, cx| {
            assert!(
                manage_search.read(cx).focus_handle(cx).is_focused(window),
                "nested dialog must focus its search input"
            );
        });

        // ST-10 (#365): the nested card keeps Iced's 540x500
        // overlay (ui/src/manage_models.rs:24-25) instead of
        // growing to 560x540; the virtual list absorbs the
        // shorter body by scrolling inside.
        let surface = vcx
            .debug_bounds("dialog-1")
            .expect("the nested Manage Models surface is painted");
        assert!(
            (surface.size.width - gpui_kit::px(540.)).abs() <= gpui_kit::px(1.),
            "Manage Models keeps the legacy 540px width: {:?}",
            surface.size
        );
        assert!(
            (surface.size.height - gpui_kit::px(500.)).abs() <= gpui_kit::px(1.),
            "Manage Models keeps the legacy 500px height: {:?}",
            surface.size
        );

        // Programmatic nested close: Settings remains open,
        // focus returns to the Manage Models button, and no
        // Settings Closed event fires.
        vcx.update(|window, cx| {
            manage_dialog.update(cx, |dialog, cx| dialog.close(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()));
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "closing the nested dialog must not close Settings"
        );
        vcx.update(|window, _cx| {
            assert!(
                manage_focus.is_focused(window),
                "nested close must restore focus to the Manage Models button"
            );
        });
        let host_events = host.read_with(cx, |host, _cx| host.events.clone());
        assert!(host_events.is_empty(), "Settings must not emit Closed yet");

        // Settings still closes normally afterwards, emitting
        // Closed exactly once.
        vcx.update(|window, cx| {
            settings_view.update(cx, |view, cx| view.close(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!settings_view.read_with(cx, |view, _cx| view.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                invoking.is_focused(window),
                "closing Settings must restore focus to its invoking button"
            );
        });
        let host_events = host.read_with(cx, |host, _cx| host.events.clone());
        assert_eq!(host_events, vec![SettingsViewEvent::Closed]);
    }

    /// ST-13: the General tab's Setup Wizard replay resets the
    /// stored completion flag and forwards as
    /// `OnboardingReplay`, so the shell can restart the wizard
    /// and the gate can host it again.
    #[gpui_kit::test]
    fn setup_wizard_replay_forwards_from_general_tab(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        cx.update(crate::bootstrap::init_app);
        let original = easyscanlate_settings::get(|s| s.clone());
        let settings = cx.new(|_| {
            SettingsState::new(easyscanlate_settings::Settings {
                onboarding_completed: true,
                onboarding_version: easyscanlate_settings::CURRENT_ONBOARDING_VERSION,
                ..easyscanlate_settings::Settings::default()
            })
        });
        let settings_for_view = settings.clone();
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let translation_session = default_translation_session(cx);
            SettingsView::new(
                window,
                cx,
                settings_for_view,
                translation_session,
                UpdaterHandle::new(),
            )
        });

        let replays = Rc::new(Cell::new(0usize));
        let counter = replays.clone();
        let _subscription = vcx.update(|_window, cx| {
            cx.subscribe(&view, move |_, event: &SettingsViewEvent, _| {
                if matches!(event, SettingsViewEvent::OnboardingReplay) {
                    counter.set(counter.get() + 1);
                }
            })
        });

        // Legacy `matches_any` terms find the card in global search
        // (the module matches through its extra_search hook).
        let search_input = view.read_with(vcx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("wizard", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(tabs::general::SETUP_WIZARD_CARD_SELECTOR)
                .is_some(),
            "searching a legacy term draws the Setup Wizard card"
        );
        assert!(
            vcx.debug_bounds("general-autosave-enabled").is_none(),
            "unrelated General cards stay filtered out"
        );
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| {
                state.set_value("", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let general = view.read_with(vcx, |view, _cx| view.general_tab().clone());
        vcx.update(|window, cx| {
            assert!(general.update(cx, |tab, cx| tab.replay_onboarding(cx)));
            window.render_frame(cx);
        });

        assert_eq!(replays.get(), 1, "the shell is told to replay once");
        assert!(
            !settings.read_with(vcx, |state, _cx| state.settings().onboarding_completed),
            "the replay resets the stored completion flag"
        );
        assert_eq!(
            settings.read_with(vcx, |state, _cx| state.settings().onboarding_version),
            0
        );

        // The write persisted through the process store; restore it.
        settings.update(vcx, |state, cx| {
            let _ = state.update(|s| *s = original, cx);
        });
    }
}
