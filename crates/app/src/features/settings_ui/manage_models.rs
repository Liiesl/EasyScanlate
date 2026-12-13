//! Manage Models dialog entity: nested Root dialog over Settings
//! with search, a virtualized model list, and visibility toggles
//! (issue #117, plan section 8.5).
//!
//! Ownership: this entity belongs to the settings-ui feature and
//! is retained by SettingsView, which opens it as a nested dialog
//! above Settings through the window's single Root
//! (window.open_dialog, the SettingsView/NewProjectDialog
//! precedent). This module never creates a second Root and never
//! renders overlay layers itself; close() goes through the stored
//! DialogId, so it stays targeted while Settings remains open
//! below it and focus returns to the invoking control (the
//! "Manage models..." button in Settings).
//!
//! State: the search InputState, the virtual-list scroll handle,
//! and the item-size table are created once in new() and never
//! rebuilt by render. The prepared rows (provider headers plus
//! model rows, filtered by the retained query) live on this
//! entity and are rebuilt only when the query or the shared
//! translation session changes (search subscription, session
//! observation, and a render-time drift guard), so search
//! filtering never recreates the input or scroll state. Rows are
//! rendered through base::v_virtual_list with stable per-model /
//! per-provider switch ids derived from provider and model ids.
//!
//! Toggles: visibility switches (per model and per-provider
//! master), the free-only switch, and reset-to-defaults write
//! through the shared translation session entity
//! (Entity<TranslationSession>, #99; the pure session rules stay
//! there) and mirror the same change into the shell-owned
//! settings entity (Entity<SettingsState> write-through store,
//! ADR-0001 D7), so the pickers and the persisted settings agree.
//! A toggle that does not change the session writes nothing.
//!
//! Legacy parity (ui/src/manage_models.rs): search matches model
//! id or display name with `-`, `/`, `.`, `_` as spaces and
//! all-token containment; each provider header shows
//! visible/total for the filtered rows and its master switch is
//! on while any filtered model is visible, acting on the
//! filtered set; Reset restores the default hidden sets (older
//! paid family members hidden), not an empty set; empty states
//! keep the legacy wording. Deprecated/non-text models never
//! appear because all_model_groups is already filtered at the
//! provider layer.
//!
//! Out of scope here, by issue boundary: model downloads and the
//! onboarding model list (#118). This dialog only toggles
//! visibility of models the session already lists.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, ParentElement as _, Pixels, Render, SharedString, Size,
    Styled as _, Subscription, Window, div, px, size, white,
};

use easyscanlate_translation_session::TranslationSession;

use crate::settings_state::SettingsState;
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

use super::card::{
    CARD_FILL_ALPHA, CARD_LINE_ALPHA, PROVIDER_CARD_GAP, PROVIDER_CARD_PADDING,
    PROVIDER_CARD_RADIUS,
};

/// Requested width of the manage-models dialog. The Dialog layer
/// caps it to the viewport minus margins (dialog guide). Iced
/// drew the same overlay at 540px (ui/src/manage_models.rs:24)
/// and the virtual list scrolls inside, so the legacy card is
/// restored exactly (ST-10, #365).
pub(crate) const MANAGE_MODELS_DIALOG_WIDTH: Pixels = px(540.);

/// Requested height of the manage-models dialog (capped to the
/// viewport by the Dialog layer; the virtual list scrolls inside).
/// Iced's overlay was 500px tall (ui/src/manage_models.rs:25),
/// restored here (ST-10, #365).
pub(crate) const MANAGE_MODELS_DIALOG_HEIGHT: Pixels = px(500.);

/// Element id / debug selector of the virtualized model list.
pub(crate) const MANAGE_MODELS_LIST_SELECTOR: &str = "manage-models-list";

/// Placeholder of the retained search input (legacy wording).
pub(crate) const SEARCH_PLACEHOLDER: &str = "Search models\u{2026}";

/// Fixed height of one provider header item in the virtual list.
const HEADER_ROW_HEIGHT: Pixels = px(40.);

/// Fixed height of one model row item in the virtual list.
const MODEL_ROW_HEIGHT: Pixels = px(36.);

/// Height of the legacy `item_separator` rule (Iced's
/// `rule::horizontal(1)`): one unscaled pixel.
const ITEM_SEPARATOR_HEIGHT: Pixels = px(1.);

/// Semantic events emitted by the manage-models dialog.
/// Subscribers retain their Subscription for their own lifetime;
/// payloads are snapshots at emit time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManageModelsDialogEvent {
    /// The dialog closed (programmatic close, Escape, or overlay
    /// close). Emitted exactly once per opening.
    Closed,
}

/// One prepared row of the virtualized list. Built by
/// refresh_rows from the session's all_model_groups plus the
/// retained query; the virtual-list render closure only reads
/// these rows by index (no filtering or sorting in the closure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManageModelsItem {
    /// Provider header: display name, visible/total counts over
    /// the filtered rows, and the master visibility switch.
    Header {
        provider_id: String,
        provider_name: SharedString,
        visible_count: usize,
        total_count: usize,
    },
    /// One toggleable model of a provider.
    Model {
        provider_id: String,
        model_id: String,
        model_name: SharedString,
        visible: bool,
    },
}

/// Retained entity for the Manage Models dialog. Created once by
/// SettingsView with the shared session/settings handles; the
/// search input, scroll handle, and size table are created once
/// in new() and survive re-renders and close/reopen cycles.
pub(crate) struct ManageModelsDialog {
    /// The one shared translation-session entity (#99): source of
    /// the model groups and the target of toggle writes.
    session: Entity<TranslationSession>,
    /// The one shell-owned settings entity (ADR-0001 D7): toggle
    /// writes mirror here so they persist through the store.
    settings: Entity<SettingsState>,
    /// Retained search input; created once, never rebuilt.
    search_input: Entity<InputState>,
    /// Prepared rows filtered by the retained query.
    items: Vec<ManageModelsItem>,
    /// Virtual-list size table, one entry per prepared row;
    /// rebuilt with the rows, never in render.
    item_sizes: Rc<Vec<Size<Pixels>>>,
    /// Retained virtual-list scroll handle.
    scroll_handle: VirtualListScrollHandle,
    /// Whether the session lists any provider at all (drives the
    /// empty-state wording).
    has_any_provider: bool,
    /// The trimmed query the prepared rows were built for; the
    /// render-time drift guard compares against it.
    last_query: String,
    /// Window rem size the card's design rems were resolved with;
    /// the render-time drift guard rebuilds the size table when
    /// the window zoom changes.
    rem_size: Pixels,
    invoking_focus: Option<FocusHandle>,
    dialog_id: Option<DialogId>,
    _search_subscription: Subscription,
    _session_subscription: Subscription,
}

impl EventEmitter<ManageModelsDialogEvent> for ManageModelsDialog {}

/// Legacy search normalization (ui/src/manage_models.rs):
/// separators become spaces and text is lowercased.
fn normalize_for_search(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '-' | '/' | '.' | '_') {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.to_lowercase()
}

/// Legacy model matching: every whitespace-separated query token
/// must appear in the normalized haystack. An empty query matches
/// everything.
fn text_matches(query: &str, haystack: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let q_norm = normalize_for_search(query);
    let h_norm = normalize_for_search(haystack);
    q_norm.split_whitespace().all(|tok| h_norm.contains(tok))
}

impl ManageModelsDialog {
    /// Create the dialog entity exactly once. The session and
    /// settings handles are the shell-owned shared entities; the
    /// search subscription and session observation are taken once
    /// here so query/catalog changes rebuild the prepared rows
    /// without touching retained state.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        session: Entity<TranslationSession>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PLACEHOLDER));
        let search_subscription = cx.subscribe_in(
            &search_input,
            window,
            |this, _state, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_rows(cx);
                    cx.notify();
                }
            },
        );
        let session_subscription = cx.observe(&session, |this, _session, cx| {
            this.refresh_rows(cx);
            cx.notify();
        });
        let mut this = Self {
            session,
            settings,
            search_input,
            items: Vec::new(),
            item_sizes: Rc::new(Vec::new()),
            scroll_handle: VirtualListScrollHandle::new(),
            has_any_provider: false,
            last_query: String::new(),
            rem_size: window.rem_size(),
            invoking_focus: None,
            dialog_id: None,
            _search_subscription: search_subscription,
            _session_subscription: session_subscription,
        };
        this.refresh_rows(cx);
        this
    }

    /// The shared translation-session entity this dialog reads
    /// and writes.
    #[cfg(test)]
    pub(crate) fn session(&self) -> &Entity<TranslationSession> {
        &self.session
    }

    /// The shell-owned settings entity toggle writes mirror to.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// The retained search input handle.
    #[cfg(test)]
    pub(crate) fn search_input(&self) -> &Entity<InputState> {
        &self.search_input
    }

    /// The prepared (search-filtered) virtual-list rows.
    #[cfg(test)]
    pub(crate) fn items(&self) -> &[ManageModelsItem] {
        &self.items
    }

    /// Whether this dialog is currently open on the Root layer.
    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.dialog_id.is_some()
    }

    /// The retained query, trimmed, as an owned String.
    fn trimmed_query(&self, cx: &App) -> String {
        self.search_input.read(cx).value().trim().to_string()
    }

    /// Rebuild the prepared rows and size table from the current
    /// session catalog and retained query. Reads only; never
    /// notifies (callers notify), so it is safe from the session
    /// observer, the search subscription, and the render-time
    /// drift guard.
    fn refresh_rows(&mut self, cx: &mut App) {
        let query = self.trimmed_query(cx);
        self.last_query = query.clone();
        let groups = self.session.read(cx).all_model_groups();
        self.has_any_provider = !groups.is_empty();
        let rem = self.rem_size;
        let card_padding = PROVIDER_CARD_PADDING.to_pixels(rem);
        let card_gap = PROVIDER_CARD_GAP.to_pixels(rem);
        let mut items = Vec::new();
        let mut sizes = Vec::new();
        for (provider_id, provider_name, models) in groups {
            let filtered: Vec<&(String, String)> = models
                .iter()
                .filter(|(id, name)| {
                    text_matches(&query, id) || text_matches(&query, name)
                })
                .collect();
            if filtered.is_empty() {
                continue;
            }
            let visible_count = filtered
                .iter()
                .filter(|(id, _)| !self.session.read(cx).is_model_hidden(&provider_id, id))
                .count();
            // Iced wrapped each provider's header and model rows in
            // its own card: 8px card padding, a 1px separator above
            // every model row, and 10px between provider cards
            // (`ui/src/manage_models.rs:199-253`). The virtual-list
            // rows carry those heights, resolved from the design
            // rems at the window's current zoom.
            let first_card = items.is_empty();
            items.push(ManageModelsItem::Header {
                provider_id: provider_id.clone(),
                provider_name: SharedString::from(provider_name),
                visible_count,
                total_count: filtered.len(),
            });
            let mut header_height = HEADER_ROW_HEIGHT + card_padding;
            if !first_card {
                header_height += card_gap;
            }
            sizes.push(size(px(320.), header_height));
            let total = filtered.len();
            for (index, (model_id, model_name)) in filtered.into_iter().enumerate() {
                let visible =
                    !self.session.read(cx).is_model_hidden(&provider_id, model_id);
                items.push(ManageModelsItem::Model {
                    provider_id: provider_id.clone(),
                    model_id: model_id.clone(),
                    model_name: SharedString::from(model_name.clone()),
                    visible,
                });
                let mut model_height = ITEM_SEPARATOR_HEIGHT + MODEL_ROW_HEIGHT;
                if index + 1 == total {
                    model_height += card_padding;
                }
                sizes.push(size(px(320.), model_height));
            }
        }
        self.items = items;
        self.item_sizes = Rc::new(sizes);
    }

    /// Persist one settings mutation through the shell-owned
    /// settings entity (write-through store). Persist failures
    /// are ignored like the legacy store writes; the in-memory
    /// session mutation that preceded the call stays the picker
    /// truth for this run.
    fn persist_settings(
        &self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) {
        self.settings.update(cx, |state, cx| {
            let _ = state.update(mutate, cx);
        });
    }

    /// Show or hide one model in the pickers. Writes the session
    /// first (it owns the visibility rules) and mirrors a real
    /// change into the settings store. Returns whether visibility
    /// changed; a no-op writes nothing.
    pub(crate) fn set_model_visible(
        &mut self,
        provider: &str,
        model: &str,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self.session.update(cx, |session, cx| {
            session.set_model_visible(provider.to_string(), model.to_string(), visible, cx)
        });
        if !changed {
            return false;
        }
        let provider = provider.to_string();
        let model = model.to_string();
        self.persist_settings(cx, move |s| {
            if visible {
                if let Some(set) = s.hidden_models.get_mut(&provider) {
                    set.remove(&model);
                    if set.is_empty() {
                        s.hidden_models.remove(&provider);
                    }
                }
            } else {
                s.hidden_models.entry(provider).or_default().insert(model);
            }
        });
        self.refresh_rows(cx);
        cx.notify();
        true
    }

    /// Set the free-only model filter on the session and mirror
    /// it into the settings store. Returns whether it changed.
    pub(crate) fn set_free_only(&mut self, free_only: bool, cx: &mut Context<Self>) -> bool {
        let changed = self
            .session
            .update(cx, |session, cx| session.set_free_only(free_only, cx));
        if !changed {
            return false;
        }
        self.persist_settings(cx, move |s| {
            s.free_models_only = free_only;
        });
        cx.notify();
        true
    }

    /// Show or hide every currently filtered model of one
    /// provider (the header master switch, legacy parity). Acts
    /// on the prepared rows, so an active search scopes the
    /// toggle to the visible subset. Returns how many models it
    /// addressed.
    pub(crate) fn set_provider_visible(
        &mut self,
        provider: &str,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        let model_ids: Vec<String> = self
            .items
            .iter()
            .filter_map(|item| match item {
                ManageModelsItem::Model {
                    provider_id,
                    model_id,
                    ..
                } if provider_id.as_str() == provider => Some(model_id.clone()),
                _ => None,
            })
            .collect();
        let count = model_ids.len();
        if count == 0 {
            return 0;
        }
        let provider_for_session = provider.to_string();
        let ids_for_session = model_ids.clone();
        self.session.update(cx, |session, cx| {
            for model_id in &ids_for_session {
                session.set_model_visible(
                    provider_for_session.clone(),
                    model_id.clone(),
                    visible,
                    cx,
                );
            }
        });
        let provider = provider.to_string();
        self.persist_settings(cx, move |s| {
            if visible {
                if let Some(set) = s.hidden_models.get_mut(&provider) {
                    for model_id in &model_ids {
                        set.remove(model_id);
                    }
                    if set.is_empty() {
                        s.hidden_models.remove(&provider);
                    }
                }
            } else {
                let entry = s.hidden_models.entry(provider).or_default();
                for model_id in model_ids {
                    entry.insert(model_id);
                }
            }
        });
        self.refresh_rows(cx);
        cx.notify();
        count
    }

    /// Reset every listed provider's hidden set to its default
    /// (older paid family members hidden, free and `*-latest`
    /// visible) on the session, then mirror the resulting hidden
    /// sets into the settings store. No-op when no provider is
    /// connected.
    pub(crate) fn reset_all_to_defaults(&mut self, cx: &mut Context<Self>) {
        let provider_ids: Vec<String> = self
            .session
            .read(cx)
            .all_model_groups()
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        if provider_ids.is_empty() {
            return;
        }
        let ids_for_session = provider_ids.clone();
        self.session.update(cx, move |session, cx| {
            for provider_id in ids_for_session {
                session.reset_hidden_to_default(provider_id, cx);
            }
        });
        let hidden_models = {
            let session = self.session.read(cx);
            let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (provider_id, _name, models) in session.all_model_groups() {
                let hidden: BTreeSet<String> = models
                    .iter()
                    .map(|(model_id, _)| model_id.clone())
                    .filter(|model_id| session.is_model_hidden(&provider_id, model_id))
                    .collect();
                if !hidden.is_empty() {
                    map.insert(provider_id, hidden);
                }
            }
            map
        };
        self.persist_settings(cx, move |s| {
            s.hidden_models = hidden_models;
        });
        self.refresh_rows(cx);
        cx.notify();
    }

    /// Open the dialog as a nested dialog over Settings on the
    /// window's Root layer.
    ///
    /// invoking_focus is the control that invoked the dialog
    /// (Settings' "Manage models..." button); when given, it is
    /// focused before opening so the Dialog layer remembers it
    /// for focus restoration, and it is also stored for close().
    /// The builder captures the entity handle (created before
    /// opening, per the open_dialog contract) and renders this
    /// entity as the dialog content; its first invocation moves
    /// focus to the search input and later rebuilds leave focus
    /// alone. Re-opening while already open returns the stored
    /// DialogId and refocuses search.
    pub(crate) fn open(
        dialog: &Entity<Self>,
        invoking_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        if let Some(id) = dialog.read(cx).dialog_id {
            let search_input = dialog.read(cx).search_input.clone();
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
        let search_input = dialog.read(cx).search_input.clone();
        let dialog_for_builder = dialog.clone();
        let dialog_for_cancel = dialog.clone();
        let initial_focus = Cell::new(true);
        let id = window.open_dialog(cx, move |dlg, window, cx| {
            if initial_focus.replace(false) {
                search_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }
            let for_cancel = dialog_for_cancel.clone();
            dlg.title("Manage Models")
                .w(MANAGE_MODELS_DIALOG_WIDTH)
                .h(MANAGE_MODELS_DIALOG_HEIGHT)
                .centered()
                .child(dialog_for_builder.clone())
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
    /// closes this dialog by its stored DialogId (Settings below
    /// stays open), and restores focus to the stored invoking
    /// control when one was given. Safe to call when not open
    /// (a no-op; never calls window.close_dialog speculatively).
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.dialog_id.take() else {
            return;
        };
        cx.emit(ManageModelsDialogEvent::Closed);
        window.close_dialog_by_id(id, cx);
        if let Some(handle) = self.invoking_focus.clone() {
            handle.focus(window, cx);
        }
    }

    /// Emit Closed and forget the stored id without closing
    /// through the window. The on_cancel dialog callback uses
    /// this and returns true so the Dialog layer performs the
    /// close (and its deferred focus restore).
    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.dialog_id.take().is_some() {
            cx.emit(ManageModelsDialogEvent::Closed);
        }
    }

    /// Render one prepared row by index. The virtual-list
    /// closure calls this for the visible range only; all data
    /// comes from the prepared rows, and switch ids derive from
    /// the stable provider/model ids.
    fn render_item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix).cloned() else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        match item {
            ManageModelsItem::Header {
                provider_id,
                provider_name,
                visible_count,
                total_count,
            } => {
                let master_on = visible_count > 0;
                let provider_for_change = provider_id.clone();
                let header_selector = format!("manage-models-provider:{provider_id}");
                // Visual parity ST-21 (#373): Iced opened each
                // provider with its own card -- 8px padding, a 6%
                // white fill and a 6px radius -- and put the legacy
                // 10px gap between provider cards
                // (`ui/src/manage_models.rs:199-253`). The header gap
                // and top rounding belong to the virtual-list item,
                // so the rows below continue the same card fill.
                let mut header_item = div().w_full().flex().flex_col();
                if ix > 0 {
                    header_item = header_item.child(div().flex_shrink_0().h(PROVIDER_CARD_GAP));
                }
                header_item
                    .child(
                        div()
                            .w_full()
                            .pt(PROVIDER_CARD_PADDING)
                            .rounded_t(PROVIDER_CARD_RADIUS)
                            .bg(white().opacity(CARD_FILL_ALPHA))
                            .child(
                                div()
                                    .debug_selector(move || header_selector.clone())
                                    .h(HEADER_ROW_HEIGHT)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px(PROVIDER_CARD_PADDING)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(TEXT_LABEL)
                                            .child(provider_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(TEXT_SMALL)
                                            .text_color(muted)
                                            .child(SharedString::from(format!(
                                                "{visible_count}/{total_count}"
                                            ))),
                                    )
                                    .child(
                                        Switch::new(format!(
                                            "manage-models-master:{provider_id}"
                                        ))
                                        .checked(master_on)
                                        .accessibility_label(format!(
                                            "Toggle all models for {provider_id}"
                                        ))
                                        .on_change(cx.listener(
                                            move |this, checked, _window, cx| {
                                                this.set_provider_visible(
                                                    &provider_for_change,
                                                    *checked,
                                                    cx,
                                                );
                                            },
                                        )),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            ManageModelsItem::Model {
                provider_id,
                model_id,
                model_name,
                visible,
            } => {
                let provider_for_change = provider_id.clone();
                let model_for_change = model_id.clone();
                let separator_selector =
                    format!("manage-models-separator:{provider_id}:{model_id}");
                let model_selector = format!("manage-models-model:{provider_id}:{model_id}");
                // The model rows continue the provider card; each
                // starts with the legacy 1px item_separator rule inset
                // by the 8px card padding, and the last one closes
                // the card's 8px bottom padding and rounded foot.
                let last_of_provider = self
                    .items
                    .get(ix + 1)
                    .is_none_or(|next| matches!(next, ManageModelsItem::Header { .. }));
                let mut model_item = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .bg(white().opacity(CARD_FILL_ALPHA));
                if last_of_provider {
                    model_item = model_item
                        .rounded_b(PROVIDER_CARD_RADIUS)
                        .pb(PROVIDER_CARD_PADDING);
                }
                model_item
                    .child(
                        div()
                            .debug_selector(move || separator_selector.clone())
                            .h(ITEM_SEPARATOR_HEIGHT)
                            .flex_shrink_0()
                            .mx(PROVIDER_CARD_PADDING)
                            .bg(white().opacity(CARD_LINE_ALPHA)),
                    )
                    .child(
                        div()
                            .debug_selector(move || model_selector.clone())
                            .h(MODEL_ROW_HEIGHT)
                            .flex()
                            .items_center()
                            .gap_2()
                            .px(PROVIDER_CARD_PADDING)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(TEXT_LABEL)
                                    .child(model_name.clone()),
                            )
                            .child(
                                Switch::new(format!(
                                    "manage-models-toggle:{provider_id}:{model_id}"
                                ))
                                .checked(visible)
                                .accessibility_label(model_name.clone())
                                .on_change(cx.listener(
                                    move |this, checked, _window, cx| {
                                        this.set_model_visible(
                                            &provider_for_change,
                                            &model_for_change,
                                            *checked,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for ManageModelsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Drift guards (reads only, no notify): the virtual-list
        // item heights are resolved from the design rems, so a
        // window zoom change rebuilds the size table before the
        // list measures it, and a query that changed without the
        // search subscription rebuilding the rows first rebuilds
        // them here. The common path is the subscription/observer
        // refresh in new().
        let rem_size = window.rem_size();
        if rem_size != self.rem_size {
            self.rem_size = rem_size;
            self.refresh_rows(cx);
        }
        let query = self.trimmed_query(cx);
        if query != self.last_query {
            self.refresh_rows(cx);
        }
        let muted = cx.theme().muted_foreground;
        let free_only = self.session.read(cx).is_free_only();

        let list = if self.items.is_empty() {
            let message = if !self.has_any_provider {
                SharedString::from(
                    "No connected providers yet \u{2014} connect a translation service first.",
                )
            } else {
                SharedString::from(format!(
                    "No models match \u{201c}{query}\u{201d}. Try a different search term."
                ))
            };
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .debug_selector(|| MANAGE_MODELS_LIST_SELECTOR.to_string())
                .child(div().text_size(TEXT_LABEL).text_color(muted).child(message))
        } else {
            let virtual_list = v_virtual_list(
                cx.entity(),
                MANAGE_MODELS_LIST_SELECTOR,
                self.item_sizes.clone(),
                |this, range, _window, cx| {
                    range
                        .map(|ix| this.render_item(ix, cx))
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&self.scroll_handle)
            .size_full();
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .debug_selector(|| MANAGE_MODELS_LIST_SELECTOR.to_string())
                .child(virtual_list)
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child("Turn individual models on or off for each provider. Hidden models won't show up in the model picker."),
                    )
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("Deprecated models are hidden automatically, so you won't see them here."),
                    ),
            )
            .child(Input::new(&self.search_input))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_size(TEXT_LABEL).child("Only show free models"))
                            .child(
                                div()
                                    .text_size(TEXT_SMALL)
                                    .text_color(muted)
                                    .child("Hide paid models from the model picker."),
                            ),
                    )
                    .child(
                        Switch::new("manage-models-free-only")
                            .checked(free_only)
                            .accessibility_label("Only show free models")
                            .on_change(
                                cx.listener(|this, checked, _window, cx| {
                                    this.set_free_only(*checked, cx);
                                }),
                            ),
                    ),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("manage-models-reset")
                            .ghost()
                            .label("Reset to defaults")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.reset_all_to_defaults(cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("manage-models-close")
                            .label("Close")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.close(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};

    use easyscanlate_settings::Connection;

    use crate::settings_state::SettingsState;

    use super::*;

    /// Settings with one connected catalog provider (deepseek:
    /// catalog models deepseek-chat / deepseek-reasoner), the
    /// same fixture shape as the translation-session tests.
    fn test_settings() -> easyscanlate_settings::Settings {
        let mut settings = easyscanlate_settings::Settings::default();
        settings.connections = BTreeMap::from([(
            "deepseek".to_string(),
            Connection {
                api_key: "sk-d".to_string(),
                base_url: None,
                model: None,
            },
        )]);
        settings
    }

    /// Settings with two connected catalog providers. The catalog
    /// order is openai then deepseek, so the prepared rows open the
    /// OpenAI card and continue with the DeepSeek card.
    fn two_provider_settings() -> easyscanlate_settings::Settings {
        let mut settings = test_settings();
        settings.connections.insert(
            "openai".to_string(),
            Connection {
                api_key: "sk-o".to_string(),
                base_url: None,
                model: None,
            },
        );
        settings
    }

    /// Mount the dialog standalone (no Root layer needed for the
    /// data/seam tests) with fresh session/settings entities
    /// built from the same explicit settings value.
    fn mount_dialog(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ManageModelsDialog>,
        Entity<TranslationSession>,
        Entity<SettingsState>,
        &mut VisualTestContext,
    ) {
        mount_dialog_with(cx, test_settings())
    }

    /// Mount the dialog standalone from an explicit settings value.
    fn mount_dialog_with(
        cx: &mut TestAppContext,
        settings: easyscanlate_settings::Settings,
    ) -> (
        Entity<ManageModelsDialog>,
        Entity<TranslationSession>,
        Entity<SettingsState>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let session_settings = settings.clone();
        let (dialog, vcx) = cx.add_window_view(move |window, cx| {
            let session =
                cx.new(|_| TranslationSession::from_settings(&session_settings));
            let settings = cx.new(|_| SettingsState::new(settings));
            ManageModelsDialog::new(window, cx, session, settings)
        });
        let (session, settings) = dialog.read_with(vcx, |dialog, _cx| {
            (dialog.session().clone(), dialog.settings().clone())
        });
        (dialog, session, settings, vcx)
    }

    fn type_search(
        cx: &mut VisualTestContext,
        dialog: &Entity<ManageModelsDialog>,
        value: &str,
    ) {
        let input = dialog.read_with(cx, |dialog, _cx| dialog.search_input().clone());
        cx.update(|window, cx| {
            input.update(cx, |state, cx| {
                state.set_value(value, window, cx);
            });
            window.render_frame(cx);
        });
    }

    fn model_ids(items: &[ManageModelsItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                ManageModelsItem::Model { model_id, .. } => Some(model_id.clone()),
                ManageModelsItem::Header { .. } => None,
            })
            .collect()
    }

    /// Acceptance: search filters the prepared rows (legacy
    /// normalization/token rules) without rebuilding the retained
    /// search input or losing its text.
    #[gpui_kit::test]
    fn search_filters_rows_without_rebuilding_state(cx: &mut TestAppContext) {
        let (dialog, _session, _settings, cx) = mount_dialog(cx);
        let search_input = dialog.read_with(cx, |dialog, _cx| dialog.search_input().clone());
        let search_id = search_input.entity_id();

        // Unfiltered: one header (2/2) plus both catalog models.
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert_eq!(items.len(), 3, "header plus two catalog models");
        assert!(matches!(
            &items[0],
            ManageModelsItem::Header {
                visible_count: 2,
                total_count: 2,
                ..
            }
        ));
        assert_eq!(
            model_ids(&items),
            ["deepseek-chat".to_string(), "deepseek-reasoner".to_string()]
        );

        // Plain substring, case/separator-insensitive tokens.
        type_search(cx, &dialog, "reasoner");
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert_eq!(model_ids(&items), ["deepseek-reasoner".to_string()]);
        assert!(matches!(
            &items[0],
            ManageModelsItem::Header {
                visible_count: 1,
                total_count: 1,
                ..
            }
        ));

        type_search(cx, &dialog, "DEEPSEEK/CHAT");
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert_eq!(model_ids(&items), ["deepseek-chat".to_string()]);

        // Every token must match one haystack (legacy rule):
        // "chat reasoner" matches no single model.
        type_search(cx, &dialog, "chat reasoner");
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert!(items.is_empty(), "token-AND search leaves no rows");

        // Clearing restores the full list on the same retained
        // input entity, with its text intact across renders.
        type_search(cx, &dialog, "");
        cx.update(|window, cx| window.render_frame(cx));
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert_eq!(items.len(), 3);
        let after = dialog.read_with(cx, |dialog, cx| {
            (
                dialog.search_input().entity_id(),
                dialog.search_input().read(cx).value().to_string(),
            )
        });
        assert_eq!(after.0, search_id, "search entity must not be rebuilt");
        assert_eq!(after.1, "");
    }

    /// Acceptance: visibility and free-only toggles persist
    /// through both the session entity and the settings store,
    /// and no-op toggles write nothing.
    #[gpui_kit::test]
    fn toggles_persist_through_session_and_settings(cx: &mut TestAppContext) {
        let (dialog, session, settings, cx) = mount_dialog(cx);

        // Per-model visibility: hide deepseek-chat.
        let changed = dialog.update(cx, |dialog, cx| {
            dialog.set_model_visible("deepseek", "deepseek-chat", false, cx)
        });
        assert!(changed);
        assert!(session.read_with(cx, |s, _cx| s.is_model_hidden("deepseek", "deepseek-chat")));
        let (hidden, revision) = settings.read_with(cx, |s, _cx| {
            (s.settings().hidden_models.clone(), s.revision())
        });
        assert!(hidden["deepseek"].contains("deepseek-chat"));
        assert_eq!(revision, 1, "one persisted settings write");

        // Repeating the same toggle is a no-op: no session change,
        // no second settings revision.
        let changed = dialog.update(cx, |dialog, cx| {
            dialog.set_model_visible("deepseek", "deepseek-chat", false, cx)
        });
        assert!(!changed);
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);

        // The prepared row and the picker group reflect the hide.
        let items = dialog.read_with(cx, |dialog, _cx| dialog.items().to_vec());
        assert!(items.iter().any(|item| matches!(
            item,
            ManageModelsItem::Model {
                model_id,
                visible: false,
                ..
            } if model_id == "deepseek-chat"
        )));
        let picker_models = session.read_with(cx, |s, _cx| {
            s.model_groups()
                .iter()
                .flat_map(|(_, _, models)| models.iter().map(|(id, _)| id.clone()))
                .collect::<Vec<_>>()
        });
        assert_eq!(picker_models, ["deepseek-reasoner".to_string()]);

        // Free-only: flips the session flag and the persisted
        // settings field exactly once.
        let changed = dialog.update(cx, |dialog, cx| dialog.set_free_only(true, cx));
        assert!(changed);
        assert!(session.read_with(cx, |s, _cx| s.is_free_only()));
        let (free_only, revision) = settings.read_with(cx, |s, _cx| {
            (s.settings().free_models_only, s.revision())
        });
        assert!(free_only);
        assert_eq!(revision, 2);
        let changed = dialog.update(cx, |dialog, cx| dialog.set_free_only(true, cx));
        assert!(!changed);
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 2);

        // Master toggle: showing the provider again clears the
        // hidden entry from both stores in one settings write.
        let addressed = dialog.update(cx, |dialog, cx| {
            dialog.set_provider_visible("deepseek", true, cx)
        });
        assert_eq!(addressed, 2, "both catalog models are addressed");
        assert!(!session.read_with(cx, |s, _cx| s.is_model_hidden("deepseek", "deepseek-chat")));
        let (hidden, revision) = settings.read_with(cx, |s, _cx| {
            (s.settings().hidden_models.clone(), s.revision())
        });
        assert!(
            !hidden.get("deepseek").is_some_and(|set| set.contains("deepseek-chat")),
            "settings hidden set mirrors the master show"
        );
        assert_eq!(revision, 3);
    }

    /// Reset-to-defaults restores the session defaults and the
    /// settings mirror ends up identical to the session state.
    #[gpui_kit::test]
    fn reset_to_defaults_mirrors_session_into_settings(cx: &mut TestAppContext) {
        let (dialog, session, settings, cx) = mount_dialog(cx);
        dialog.update(cx, |dialog, cx| {
            dialog.set_model_visible("deepseek", "deepseek-chat", false, cx)
        });

        dialog.update(cx, |dialog, cx| dialog.reset_all_to_defaults(cx));

        let settings_hidden =
            settings.read_with(cx, |s, _cx| s.settings().hidden_models.clone());
        cx.update(|_window, app| {
            let session = session.read(app);
            let expected: BTreeMap<String, BTreeSet<String>> = session
                .all_model_groups()
                .into_iter()
                .filter_map(|(provider_id, _name, models)| {
                    let hidden: BTreeSet<String> = models
                        .iter()
                        .map(|(model_id, _)| model_id.clone())
                        .filter(|model_id| session.is_model_hidden(&provider_id, model_id))
                        .collect();
                    (!hidden.is_empty()).then_some((provider_id, hidden))
                })
                .collect();
            assert_eq!(
                settings_hidden, expected,
                "settings mirror must match the reset session state"
            );
        });
    }

    /// Visual parity ST-21 (#373): Iced gave every provider its own
    /// card -- a 6% white, 6px-radius surface inset by 8px, a 1px 8%
    /// `item_separator` above every row, and a 10px gap between
    /// cards -- instead of one flat column of 40/36px rows.
    #[gpui_kit::test]
    fn provider_cards_keep_the_legacy_grouping(cx: &mut TestAppContext) {
        let (_dialog, _session, _settings, vcx) =
            mount_dialog_with(cx, two_provider_settings());
        // Resolve the card's design rems at Iced's 12px base font.
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        // The first frame measures the list width; the second lays
        // the visible rows out at the measured width.
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| window.render_frame(cx));

        let list = vcx
            .debug_bounds(MANAGE_MODELS_LIST_SELECTOR)
            .expect("the model list draws");
        let openai_header = vcx
            .debug_bounds("manage-models-provider:openai")
            .expect("the OpenAI card header draws");
        let openai_last = vcx
            .debug_bounds("manage-models-model:openai:gpt-5-nano")
            .expect("the last OpenAI model row draws");
        let deepseek_header = vcx
            .debug_bounds("manage-models-provider:deepseek")
            .expect("the DeepSeek card header draws");
        let first_separator = vcx
            .debug_bounds("manage-models-separator:openai:gpt-4o-mini")
            .expect("the first OpenAI separator draws");
        let first_model = vcx
            .debug_bounds("manage-models-model:openai:gpt-4o-mini")
            .expect("the first OpenAI model row draws");

        // The first card starts with Iced's 8px top padding.
        let top_inset = f32::from(openai_header.top()) - f32::from(list.top());
        assert!(
            (top_inset - 8.0).abs() <= 1.0,
            "the first provider keeps the 8px card padding: {top_inset}"
        );

        // Each row opens with the legacy item_separator: a 1px 8%
        // white rule inset by the card's 8px padding.
        assert!(
            (f32::from(first_separator.size.height) - 1.0).abs() <= 0.5,
            "the row separator is Iced's 1px rule: {:?}",
            first_separator.size
        );
        let separator_inset = f32::from(first_separator.left()) - f32::from(list.left());
        assert!(
            (separator_inset - 8.0).abs() <= 1.0,
            "the separator is inset by the card padding: {separator_inset}"
        );
        let expected_width = f32::from(list.size.width) - 2.0 * 8.0;
        assert!(
            (f32::from(first_separator.size.width) - expected_width).abs() <= 1.5,
            "the separator spans the card's inner width: {:?} vs {expected_width}",
            first_separator.size
        );
        // The rule sits exactly between the header and its first row.
        assert!(
            first_separator.top() >= openai_header.bottom() - px(0.5),
            "the first separator follows the header"
        );
        assert!(
            (f32::from(first_model.top()) - f32::from(first_separator.bottom())).abs()
                <= 0.5,
            "the first model row follows its separator"
        );

        // The cards are separate surfaces: the legacy 10px gap plus
        // each card's 8px bottom/top padding sit between them.
        let between_cards =
            f32::from(deepseek_header.top()) - f32::from(openai_last.bottom());
        assert!(
            (between_cards - 26.0).abs() <= 1.5,
            "provider cards keep the 8px padding and 10px gap: {between_cards}"
        );
    }
}
