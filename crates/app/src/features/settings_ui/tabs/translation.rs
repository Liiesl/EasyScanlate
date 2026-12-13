//! Translation settings tab (issue #115, plan sections 8.5/8.6).
//!
//! Serves the Translation navigation tab. This replaces the
//! #110 stub with the real surface from the legacy Iced
//! translation card (ui/src/settings.rs
//! 'translation_tab_filtered'), in legacy section order:
//!
//! - Intro: "Translation Service" copy -- connecting a
//!   provider machine-translates text; disconnecting removes
//!   its API key. Below it, the live connection status read
//!   from the shared session: selected provider + model, and
//!   the model-refresh state (loading / failed) from the
//!   session-owned refresh task.
//! - Connected: one row per stored connection (catalog order,
//!   then the custom slots) with its masked status and
//!   Reconnect/Disconnect buttons.
//! - Recommended: the RECOMMENDED providers not yet connected,
//!   each with the legacy accent "Recommended" chip, its docs
//!   link and Connect button (connected providers are deduped
//!   into the Connected section).
//! - Available: every supported provider not yet connected,
//!   plus the two custom endpoints, with Connect buttons.
//! - Options: the free-models-only filter switch, the legacy
//!   Manage Models row (helper + button opening the retained
//!   dialog, ST-19) and the saved-locally note.
//!
//! Connect/Reconnect open the retained ConnectDialog
//! (super::super::connect, nested Root dialog) seeded from
//! the persisted connection; Disconnect removes the
//! connection from the shared TranslationSession (#99) and
//! from the shell-owned SettingsState mirror, clearing
//! 'last_provider' when the disconnected provider was the
//! selected one (legacy parity; the session reselects its
//! fallback in-memory). Provider/model state is never copied
//! into this tab: every render reads the session and settings
//! entities through the handles stored at construction, and
//! observations of either entity re-render the tab.
//!
//! Status text never shows a full API key: cloud/custom rows
//! show the legacy mask_key form (first6\u{2026}last4 for long
//! keys, a fixed bullet mask otherwise) and local rows show
//! the base URL, exactly like the legacy rows. Nothing here
//! logs a key.
//!
//! Descriptors: static search metadata only (#302), covering
//! the settings-backed fields -- 'last_provider' (the selected
//! provider the session boots from) and 'free_models_only'.
//! The selected model lives only in the session entity (it is
//! picker state, not a persisted setting), so it has no
//! descriptor; the tab's status line above shows it live.
//! Since #356 the module also exposes 'extra_search_matches':
//! the live provider catalogue (ids and names), recommended
//! descriptions and Docs links, and the legend section terms
//! are searchable without inventing a descriptor per provider,
//! and a render filters rows/sections with the same text so a
//! hit shows only what matched.
//!
//! Ownership: 'TranslationTab' is a retained entity owned by
//! SettingsView (constructed once there, like the OCR and
//! Inpaint tabs), holding clones of the shell-owned settings
//! and shared translation-session handles plus the retained
//! ConnectDialog and one tracked focus handle per row button
//! (created once here, looked up by stable selector key at
//! render, restored when the nested dialog closes).

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
// Explicit imports, not the gpui_kit::* glob: the glob also
// brings the gpui_kit::test attribute macro into this
// module's namespace, which the tests' `use super::*` would
// re-export -- plain #[test] fns there would then expand
// through the gpui test macro recursively (OCR tab
// precedent: explicit imports, glob-free tests).
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, ParentElement as _, Render, RenderOnce, SharedString,
    Styled as _, Subscription, Window, div, px,
};

use easyscanlate_settings::{Connection, Settings};
use easyscanlate_translation_session::{
    RECOMMENDED, RefreshStatus, SUPPORTED_PROVIDERS, TranslationSession, catalog_provider,
    is_local, provider_name,
};

use crate::settings_state::SettingsState;

use super::super::card::{card, card_with_trailing, plain_separator};
use super::super::connect::{CUSTOM_PROVIDER_IDS, ConnectDialog, ConnectDialogEvent};
use super::super::manage_models::ManageModelsDialog;
use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches, matches_query,
};
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL, design_rems};

/// Tab heading (legacy stub title, kept).
pub(crate) const TAB_TITLE: &str = "Translation";
/// Intro card heading while a search is active (legacy
/// Translation Service card wording).
const INTRO_TITLE: &str = "Translation Service";
/// Intro copy (legacy Translation Service card wording).
const TAB_INTRO: &str =
    "Connect a translation service to machine-translate your text. Disconnecting removes its API key.";
/// Connected section heading (legacy wording).
const CONNECTED_TITLE: &str = "Connected";
/// Recommended section heading (legacy wording).
const RECOMMENDED_TITLE: &str = "Recommended";
/// Recommended section subtitle (legacy wording).
const RECOMMENDED_SUBTITLE: &str = "Not sure where to start? Try one of these.";
/// Available section heading (legacy wording).
const AVAILABLE_TITLE: &str = "Available";
/// Options section heading (legacy wording).
const OPTIONS_TITLE: &str = "Options";
/// Options section subtitle (legacy wording).
const OPTIONS_SUBTITLE: &str = "Model list and saved connections";
/// Free-only switch label (legacy wording).
const FREE_ONLY_LABEL: &str = "Only show free models";
/// Free-only switch helper (legacy wording).
const FREE_ONLY_HELPER: &str = "Hide paid models from the model picker.";
/// Options footer (legacy wording).
const OPTIONS_FOOTER: &str = "Your connections are saved locally, in the app's own settings file.";
/// Empty Connected section (legacy wording).
const CONNECTED_EMPTY: &str = "Nothing connected yet \u{2014} pick a provider below.";
/// Empty Recommended section (legacy wording).
const RECOMMENDED_EMPTY: &str = "You've connected every recommended provider.";
/// Empty Available section (legacy wording).
const AVAILABLE_EMPTY: &str = "You've connected every available provider.";
/// Unconnected row status (legacy wording).
const NOT_CONNECTED: &str = "Not connected";
/// Recommended chip label (legacy accent badge).
const RECOMMENDED_CHIP: &str = "Recommended";
/// Options-card Manage Models helper (legacy wording).
const MANAGE_MODELS_HELPER: &str =
    "Hide models you never use from the model picker. Deprecated models are always hidden.";
/// Options-card Manage Models button label (legacy wording).
const MANAGE_MODELS_LABEL: &str = "Manage models\u{2026}";

/// Stable selector / focus key for an Available row's Connect
/// button for provider 'id'.
pub(crate) fn available_connect_selector(id: &str) -> String {
    format!("translation-available-connect:{id}")
}

/// Stable selector / focus key for a Recommended row's Connect
/// button for provider 'id'.
pub(crate) fn recommended_connect_selector(id: &str) -> String {
    format!("translation-recommended-connect:{id}")
}

/// Stable selector for a Recommended row's Docs button.
pub(crate) fn recommended_docs_selector(id: &str) -> String {
    format!("translation-recommended-docs:{id}")
}

/// Stable selector of one Connected/Available provider row.
pub(crate) fn provider_row_selector(id: &str) -> String {
    format!("translation-provider:{id}")
}

/// Stable selector of one Recommended provider row.
pub(crate) fn recommended_row_selector(id: &str) -> String {
    format!("translation-recommended:{id}")
}

/// Stable selector of the Options section (free-only switch +
/// Manage Models row), the legacy Options card search target.
pub(crate) const TRANSLATION_OPTIONS_SELECTOR: &str = "translation-options";

/// Stable selector / focus key of the Options card's Manage
/// Models action (legacy \`UiEvent::ManageModelsOpen\`).
pub(crate) const TRANSLATION_MANAGE_MODELS_SELECTOR: &str = "translation-manage-models";

/// Stable selector of the Manage Models row helper copy (the
/// legacy options row text), for the ST-19 visual test.
pub(crate) const TRANSLATION_MANAGE_MODELS_HELPER_SELECTOR: &str =
    "translation-manage-models-helper";

/// Stable selector of one Recommended row's accent chip.
pub(crate) fn recommended_chip_selector(id: &str) -> String {
    format!("translation-recommended-chip:{id}")
}

/// Stable selector / focus key for a Connected row's
/// Disconnect button for provider 'id'.
pub(crate) fn connected_disconnect_selector(id: &str) -> String {
    format!("translation-connected-disconnect:{id}")
}

/// Stable selector / focus key for a Connected row's
/// Reconnect button for provider 'id'.
pub(crate) fn connected_reconnect_selector(id: &str) -> String {
    format!("translation-connected-reconnect:{id}")
}

/// Field descriptors owned by this tab (see module docs):
/// the settings-backed provider selection and free-only
/// filter, in legacy card order.
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "last_provider",
        label: "Translation provider",
        tab: SettingsTab::Translation,
        keywords: &["provider", "gateway", "service", "connect", "translation"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "free_models_only",
        label: FREE_ONLY_LABEL,
        tab: SettingsTab::Translation,
        // Legacy Options-card search terms (ui/src/settings.rs
        // 'translation_cards'): the card also carries the
        // Manage Models action, so 'manage' and 'dropdown'
        // must find it even though the button itself lives on
        // the settings sidebar (#117).
        keywords: &[
            "free",
            "paid",
            "filter",
            "models",
            "manage",
            "dropdown",
            "only show free",
        ],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
];

/// Module-level search matcher (#356) for the content a static
/// descriptor cannot name: the live provider catalog (ids and
/// display names), the recommended providers' descriptions and
/// docs links, and the legacy section terms. Mirrors the Iced
/// 'translation_cards' filters, which matched provider rows by
/// id + name, recommended rows by description/docs, and the
/// Connected/Recommended/Available and intro headings. Static
/// descriptors still match first; this only widens coverage.
pub(crate) fn extra_search_matches(query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    // Provider rows: the catalog gateways then the custom
    // slots (legacy provider_matches/custom_matches).
    if SUPPORTED_PROVIDERS
        .iter()
        .any(|provider| matches_query(query, &provider_haystack(&provider.id, &provider.name)))
    {
        return true;
    }
    if CUSTOM_PROVIDER_IDS
        .iter()
        .any(|id| matches_query(query, &provider_haystack(id, &provider_name(id))))
    {
        return true;
    }
    // Recommended rows: provider name, polished description,
    // and the docs link (the row's Docs button).
    if RECOMMENDED.iter().any(|info| {
        matches_query(
            query,
            &recommended_haystack(info.id, info.description, info.docs_url),
        )
    }) {
        return true;
    }
    // Section and intro headings (legacy matches_any lists).
    [
        "translation",
        "service",
        "connect",
        "gateway",
        "provider",
        "connected",
        "recommended",
        "available",
    ]
    .iter()
    .any(|term| matches_query(query, term))
}

/// Search haystack of one provider row: id + display name.
fn provider_haystack(id: &str, name: &str) -> String {
    format!("{id} {name}")
}

/// Whether 'haystack' survives the active search filter (no
/// filter means visible, the normal tab body).
fn search_text_visible(filter: Option<&str>, haystack: &str) -> bool {
    filter.is_none_or(|query| matches_query(query, haystack))
}

/// Whether any of the legacy heading 'terms' matches the
/// active filter; drives the intro card and the section
/// headings (Connected/Recommended/Available) the same way the
/// Iced 'matches_any' lists did.
fn search_terms_visible(filter: Option<&str>, terms: &[&str]) -> bool {
    filter.is_none_or(|query| {
        terms.iter().any(|term| matches_query(query, term))
    })
}

/// Empty-section copy: the legacy search wording when a filter
/// is active, otherwise the normal empty message.
fn search_empty_copy(
    filter: Option<&str>,
    search_prefix: &str,
    empty: &'static str,
) -> SharedString {
    match filter {
        Some(query) => {
            SharedString::from(format!("{search_prefix} \u{201c}{query}\u{201d}."))
        }
        None => SharedString::from(empty),
    }
}

/// Search haystack of one recommended row: id, display name,
/// description, and docs URL. Shared with the module matcher so
/// searching "docs" or a phrase from a description keeps the
/// row it describes.
pub(crate) fn recommended_haystack(
    id: &str,
    description: &str,
    docs_url: &str,
) -> String {
    let name = catalog_provider(id)
        .map(|provider| provider.name.as_str())
        .unwrap_or(id);
    format!("{id} {name} {description} {docs_url}")
}

/// The last-four style mask for status lines (legacy
/// mask_key parity, char-safe): long keys show their first
/// six and last four characters around an ellipsis, shorter
/// keys show a fixed bullet mask. Never returns the full key.
pub(crate) fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() > 8 {
        let head: String = chars[..6].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}\u{2026}{tail}")
    } else {
        "\u{2022}\u{2022}\u{2022}\u{2022}".to_string()
    }
}

/// Legacy status wording for one provider row: "Not
/// connected", "Connected \u{00B7} {masked key}" for cloud/custom,
/// or "Connected \u{00B7} Local [\u{00B7} {base URL}]" for local
/// providers (falling back to the catalog endpoint).
pub(crate) fn connection_status(id: &str, connection: Option<&Connection>) -> String {
    let Some(connection) = connection else {
        return NOT_CONNECTED.to_string();
    };
    if is_local(id) {
        let base = connection
            .base_url
            .as_deref()
            .filter(|base| !base.is_empty())
            .or_else(|| catalog_provider(id).map(|provider| provider.api.as_str()));
        return match base {
            Some(base) if !base.is_empty() => {
                format!("Connected \u{00B7} Local \u{00B7} {base}")
            }
            _ => "Connected \u{00B7} Local".to_string(),
        };
    }
    format!("Connected \u{00B7} {}", mask_key(&connection.api_key))
}

/// Every provider id with a row button: the catalog gateways
/// in SUPPORTED_PROVIDERS order, then the custom slots.
fn all_provider_ids() -> Vec<String> {
    let mut ids: Vec<String> = SUPPORTED_PROVIDERS
        .iter()
        .map(|provider| provider.id.clone())
        .collect();
    ids.extend(CUSTOM_PROVIDER_IDS.iter().map(|id| id.to_string()));
    ids
}

/// One prepared provider row (name/status snapshot for the
/// current render; rebuilt from the entities per render in
/// 'snapshot', never retained across frames).
struct ProviderRow {
    id: String,
    name: String,
    status: String,
    connected: bool,
    is_custom: bool,
}

/// One prepared Recommended row.
struct RecommendedRow {
    id: String,
    name: String,
    description: &'static str,
    docs_url: &'static str,
}

/// Owned snapshot of everything the render reads, taken once
/// per render from the session/settings entities so row
/// building never holds entity borrows across listeners.
struct TabSnapshot {
    connected: Vec<ProviderRow>,
    recommended: Vec<RecommendedRow>,
    available: Vec<ProviderRow>,
    selected_provider: Option<String>,
    selected_model: String,
    refreshing: bool,
    refresh_error: Option<String>,
    free_only: bool,
}

/// Retained Translation tab entity: the shared session and
/// settings handles, the retained ConnectDialog, and the
/// per-button focus handles, all created once in 'new'.
pub(crate) struct TranslationTab {
    settings: Entity<SettingsState>,
    /// Global-search filter (#355); `None` renders the full
    /// tab body, `Some(query)` only the matching sections.
    search_filter: Option<String>,
    session: Entity<TranslationSession>,
    connect_dialog: Entity<ConnectDialog>,
    /// The shell-owned Manage Models dialog (ST-19): the
    /// Options card's Manage Models row opens the same
    /// retained dialog as the sidebar button.
    manage_models: Entity<ManageModelsDialog>,
    /// Tracked focus handle of the Options card's Manage
    /// Models button (the nested dialog's invoking control).
    manage_models_focus: FocusHandle,
    /// Tracked focus handle per row button, keyed by the
    /// stable selector strings above; the ConnectDialog
    /// restores focus to the invoking button on close.
    focus_handles: BTreeMap<String, FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl TranslationTab {
    /// Create the tab once from the shell-owned settings and
    /// shared translation-session handles. Observations of
    /// either entity re-render the tab; the dialog is built
    /// once here like the Manage Models dialog is on
    /// SettingsView.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
        session: Entity<TranslationSession>,
        manage_models: Entity<ManageModelsDialog>,
    ) -> Self {
        let mut focus_handles = BTreeMap::new();
        for id in all_provider_ids() {
            for key in [
                available_connect_selector(&id),
                recommended_connect_selector(&id),
                connected_disconnect_selector(&id),
                connected_reconnect_selector(&id),
            ] {
                focus_handles.insert(key, cx.focus_handle().tab_stop(true));
            }
        }
        let connect_dialog = cx.new(|cx| {
            ConnectDialog::new(window, cx, session.clone(), settings.clone())
        });
        let subscriptions = vec![
            cx.observe(&session, |_this, _session, cx| {
                cx.notify();
            }),
            cx.observe(&settings, |_this, _state, cx| {
                cx.notify();
            }),
            // A successful connect moves the provider from
            // Recommended/Available into Connected, so the
            // dialog's invoker button no longer exists when
            // it restores focus. On Connected (emitted after
            // the dialog closes), focus the provider's new
            // Connected-row Reconnect button instead; the
            // cancel path keeps the dialog's own restore to
            // the still-rendered invoker.
            cx.subscribe_in(
                &connect_dialog,
                window,
                |this, _dialog, event, window, cx| {
                    if let ConnectDialogEvent::Connected(provider_id) = event {
                        let key = connected_reconnect_selector(provider_id);
                        if let Some(handle) = this.focus_handles.get(&key).cloned() {
                            handle.focus(window, cx);
                        }
                    }
                },
            ),
        ];
        Self {
            settings,
            search_filter: None,
            session,
            connect_dialog,
            manage_models,
            manage_models_focus: cx.focus_handle().tab_stop(true),
            focus_handles,
            _subscriptions: subscriptions,
        }
    }

    /// Apply the global-search filter (#355) before a render.
    /// Notify-free by design: the owning SettingsView renders
    /// this entity in the same frame.
    pub(crate) fn set_search_filter(&mut self, query: Option<String>) {
        self.search_filter = query;
    }

    /// Whether at least one of `ids` survives the active
    /// search filter; without one every section stays visible.
    fn search_matches(&self, ids: &[&str]) -> bool {
        match &self.search_filter {
            Some(query) => any_field_matches(ids, query),
            None => true,
        }
    }

    /// The shell-owned settings entity this tab mirrors into.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// The shared translation-session entity this tab reads.
    #[cfg(test)]
    pub(crate) fn session(&self) -> &Entity<TranslationSession> {
        &self.session
    }

    /// The retained Connect dialog entity (#115).
    #[cfg(test)]
    pub(crate) fn connect_dialog(&self) -> &Entity<ConnectDialog> {
        &self.connect_dialog
    }

    /// The shell-owned Manage Models dialog the Options row opens.
    #[cfg(test)]
    pub(crate) fn manage_models(&self) -> &Entity<ManageModelsDialog> {
        &self.manage_models
    }

    /// The Options Manage Models button's tracked focus handle.
    #[cfg(test)]
    pub(crate) fn manage_models_button_focus(&self) -> FocusHandle {
        self.manage_models_focus.clone()
    }

    /// The tracked focus handle for a row-button selector key.
    #[cfg(test)]
    pub(crate) fn focus_handle_for(&self, key: &str) -> Option<FocusHandle> {
        self.focus_handles.get(key).cloned()
    }

    /// Open the Connect dialog for 'provider_id' with the
    /// invoking button's tracked handle as the focus-restore
    /// target (the click handlers and the test seam).
    pub(crate) fn open_connect(
        &self,
        focus_key: &str,
        provider_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        ConnectDialog::open_for(
            &self.connect_dialog,
            self.focus_handles.get(focus_key).cloned(),
            provider_id,
            window,
            cx,
        );
    }

    /// Open the shell-owned Manage Models dialog above Settings
    /// from the Options card's Manage Models row (ST-19; the
    /// sidebar button opens the same retained dialog). The row
    /// button is the invoking focus, restored on close.
    pub(crate) fn open_manage_models(&self, window: &mut Window, cx: &mut App) {
        ManageModelsDialog::open(
            &self.manage_models,
            Some(self.manage_models_focus.clone()),
            window,
            cx,
        );
    }

    /// Persist one settings mutation through the shell-owned
    /// settings entity (write-through store; failures ignored
    /// like the legacy store writes -- see the dialog's
    /// persist_settings note).
    fn persist_settings(
        &self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut Settings),
    ) {
        self.settings.update(cx, |state, cx| {
            let _ = state.update(mutate, cx);
        });
    }

    /// Disconnect one provider: remove it from the session
    /// (which reselects its fallback) and from the persisted
    /// connections, clearing 'last_provider' when it pointed
    /// at this provider (legacy parity). Returns whether a
    /// connection was removed; a no-op disconnect writes
    /// nothing.
    pub(crate) fn disconnect_provider(
        &mut self,
        provider_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let removed = self
            .session
            .update(cx, |session, cx| session.disconnect(provider_id, cx));
        if removed.is_err() {
            return false;
        }
        let provider_id = provider_id.to_string();
        self.persist_settings(cx, move |s| {
            s.connections.remove(&provider_id);
            if s.last_provider.as_deref() == Some(provider_id.as_str()) {
                s.last_provider = None;
            }
        });
        cx.notify();
        true
    }

    /// Set the free-only model filter on the session and
    /// mirror it into the settings store (the Options-card
    /// switch; same write path as Manage Models). Returns
    /// whether it changed.
    pub(crate) fn set_free_only(&mut self, free_only: bool, cx: &mut Context<Self>) -> bool {
        let changed = self
            .session
            .update(cx, |session, cx| session.set_free_only(free_only, cx));
        if changed {
            self.persist_settings(cx, move |s| {
                s.free_models_only = free_only;
            });
            cx.notify();
        }
        changed
    }

    /// Take the render snapshot from the live entities:
    /// rows partitioned connected/available in legacy order
    /// (catalog providers, then custom slots), recommended
    /// rows deduped against connections, and the selection /
    /// refresh status lines.
    fn snapshot(&self, cx: &App) -> TabSnapshot {
        let connections = self.settings.read(cx).settings().connections.clone();
        let session = self.session.read(cx);
        let build_row = |id: &str, name: String, is_custom: bool| ProviderRow {
            id: id.to_string(),
            name,
            status: connection_status(id, connections.get(id)),
            connected: session.has_connection(id),
            is_custom,
        };
        let mut connected = Vec::new();
        let mut available = Vec::new();
        for provider in SUPPORTED_PROVIDERS.iter() {
            let row = build_row(&provider.id, provider.name.clone(), false);
            if row.connected {
                connected.push(row);
            } else {
                available.push(row);
            }
        }
        for id in CUSTOM_PROVIDER_IDS {
            let row = build_row(id, provider_name(id), true);
            if row.connected {
                connected.push(row);
            } else {
                available.push(row);
            }
        }
        let mut recommended = Vec::new();
        for info in RECOMMENDED.iter() {
            if session.has_connection(info.id) {
                continue;
            }
            if let Some(provider) = catalog_provider(info.id) {
                recommended.push(RecommendedRow {
                    id: provider.id.clone(),
                    name: provider.name.clone(),
                    description: info.description,
                    docs_url: info.docs_url,
                });
            }
        }
        TabSnapshot {
            connected,
            recommended,
            available,
            selected_provider: session
                .is_connected()
                .then(|| provider_name(session.selected_id())),
            selected_model: session.selected_model().to_string(),
            refreshing: session.is_refreshing(),
            refresh_error: match session.refresh_status() {
                RefreshStatus::Failed(message) => Some(message.clone()),
                _ => None,
            },
            free_only: session.is_free_only(),
        }
    }

    /// One provider row: status dot, name + masked status,
    /// and the section's action buttons. 'selector' is the
    /// stable key of the primary button for this section.
    fn render_provider_row(
        &self,
        row: &ProviderRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut actions = div().flex().items_center().gap_2();
        if row.connected {
            let selector = connected_reconnect_selector(&row.id);
            let button_id = selector.clone();
            let focus_key = selector.clone();
            let provider_id = row.id.clone();
            let mut reconnect = Button::new(button_id)
                .label("Reconnect\u{2026}")
                .on_click(cx.listener(move |this, _event, window, cx| {
                    this.open_connect(&focus_key, &provider_id, window, cx);
                }));
            if let Some(handle) = self.focus_handles.get(&selector) {
                reconnect = reconnect.track_focus(handle);
            }
            actions = actions.child(
                div()
                    .debug_selector(move || selector.clone())
                    .child(reconnect),
            );
            let selector = connected_disconnect_selector(&row.id);
            let button_id = selector.clone();
            let provider_id = row.id.clone();
            let mut disconnect = Button::new(button_id)
                .label("Disconnect")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.disconnect_provider(&provider_id, cx);
                }));
            if let Some(handle) = self.focus_handles.get(&selector) {
                disconnect = disconnect.track_focus(handle);
            }
            actions = actions.child(
                div()
                    .debug_selector(move || selector.clone())
                    .child(disconnect),
            );
        } else {
            let selector = available_connect_selector(&row.id);
            let button_id = selector.clone();
            let focus_key = selector.clone();
            let provider_id = row.id.clone();
            let label = if row.is_custom {
                "Connect\u{2026}"
            } else {
                "Connect"
            };
            let mut connect = Button::new(button_id)
                .label(label)
                .on_click(cx.listener(move |this, _event, window, cx| {
                    this.open_connect(&focus_key, &provider_id, window, cx);
                }));
            if let Some(handle) = self.focus_handles.get(&selector) {
                connect = connect.track_focus(handle);
            }
            actions = actions.child(
                div()
                    .debug_selector(move || selector.clone())
                    .child(connect),
            );
        }
        let row_selector = provider_row_selector(&row.id);
        div()
            .debug_selector(move || row_selector.clone())
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .w(px(6.))
                    .h(px(6.))
                    .rounded_full()
                    .bg(if row.connected {
                        cx.theme().primary
                    } else {
                        muted
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(TEXT_LABEL).child(row.name.clone()))
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child(row.status.clone()),
                    ),
            )
            .child(actions)
    }

    fn render_recommended_row(
        &self,
        row: &RecommendedRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let docs_url = row.docs_url;
        let docs_selector = recommended_docs_selector(&row.id);
        let docs_button_id = docs_selector.clone();
        let docs_button = Button::new(docs_button_id)
            .ghost()
            .label("Docs")
            .on_click(cx.listener(move |_this, _event, _window, _cx| {
                let _ = open::that(docs_url);
            }));
        let selector = recommended_connect_selector(&row.id);
        let button_id = selector.clone();
        let focus_key = selector.clone();
        let provider_id = row.id.clone();
        let mut connect = Button::new(button_id)
            .label("Connect")
            .on_click(cx.listener(move |this, _event, window, cx| {
                this.open_connect(&focus_key, &provider_id, window, cx);
            }));
        if let Some(handle) = self.focus_handles.get(&selector) {
            connect = connect.track_focus(handle);
        }
        let row_selector = recommended_row_selector(&row.id);
        let chip_selector = recommended_chip_selector(&row.id);
        div()
            .debug_selector(move || row_selector.clone())
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(design_rems(6.0))
                            .child(div().text_size(TEXT_LABEL).child(row.name.clone()))
                            // Legacy accent "Recommended" chip
                            // (ui/src/settings.rs:329-343): 9px
                            // accent label on a 15% accent fill,
                            // 4px radius, 2x6 padding.
                            .child(
                                div()
                                    .debug_selector(move || chip_selector.clone())
                                    .px(design_rems(6.0))
                                    .py(design_rems(2.0))
                                    .rounded(design_rems(4.0))
                                    .bg(cx.theme().primary.opacity(0.15))
                                    .text_size(design_rems(9.0))
                                    .text_color(cx.theme().primary)
                                    .child(RECOMMENDED_CHIP),
                            ),
                    )
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child(row.description),
                    )
                    .child(div().text_size(TEXT_SMALL).text_color(muted).child("Not connected yet")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(move || docs_selector.clone())
                            .child(docs_button),
                    )
                    .child(
                        div()
                            .debug_selector(move || selector.clone())
                            .child(connect),
                    ),
            )
    }
}

impl Render for TranslationTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.snapshot(cx);
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;

        let filter = self.search_filter.as_deref();
        let searching = filter.is_some();
        // Row-level filtering mirrors the Iced predicates
        // (provider id + name, recommended description + docs);
        // section visibility also honors the legacy heading
        // terms ("connected", "recommended", "available").
        let connected_rows: Vec<&ProviderRow> = snapshot
            .connected
            .iter()
            .filter(|row| search_text_visible(filter, &provider_haystack(&row.id, &row.name)))
            .collect();
        let available_rows: Vec<&ProviderRow> = snapshot
            .available
            .iter()
            .filter(|row| search_text_visible(filter, &provider_haystack(&row.id, &row.name)))
            .collect();
        let recommended_rows: Vec<&RecommendedRow> = snapshot
            .recommended
            .iter()
            .filter(|row| {
                search_text_visible(
                    filter,
                    &recommended_haystack(&row.id, row.description, row.docs_url),
                )
            })
            .collect();
        let show_intro = search_terms_visible(
            filter,
            &["translation", "service", "connect", "gateway", "provider"],
        );
        let show_connected = !searching
            || !connected_rows.is_empty()
            || search_terms_visible(filter, &["connected"]);
        let show_recommended = !RECOMMENDED.is_empty()
            && (!searching
                || !recommended_rows.is_empty()
                || search_terms_visible(filter, &["recommended"]));
        let show_available = !searching
            || !available_rows.is_empty()
            || search_terms_visible(filter, &["available"]);
        let provider_visible = self.search_matches(&["last_provider"]);
        let show_status = !searching
            || provider_visible
            || !connected_rows.is_empty()
            || !available_rows.is_empty();
        let options_visible = self.search_matches(&["free_models_only"]);

        let mut body = div().flex().flex_col().gap_4();
        if !searching {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().child(TAB_TITLE))
                    .child(div().text_size(TEXT_LABEL).text_color(muted).child(TAB_INTRO)),
            );
        } else if show_intro {
            // Legacy intro card: it is searchable by its own
            // terms even while the tab heading stays hidden.
            body = body.child(card(
                "translation-intro-card",
                IconName::Languages,
                INTRO_TITLE,
                TAB_INTRO,
                cx,
            ));
        }

        if show_status {
            if let Some(selected) = &snapshot.selected_provider {
                let model = if snapshot.selected_model.is_empty() {
                    "\u{2014}"
                } else {
                    snapshot.selected_model.as_str()
                };
                body = body.child(
                    div()
                        .text_size(TEXT_LABEL)
                        .child(SharedString::from(format!(
                            "Selected provider: {selected} \u{00B7} Model: {model}"
                        ))),
                );
            }
            if snapshot.refreshing {
                body = body.child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child("Refreshing models\u{2026}"),
                );
            }
            if let Some(error) = &snapshot.refresh_error {
                body = body.child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(danger)
                        .child(SharedString::from(format!(
                            "Model refresh failed: {error}"
                        ))),
                );
            }
        }

        // Connected section.
        if show_connected {
            let connected_count = if connected_rows.is_empty() {
                "\u{2014}".to_string()
            } else {
                format!("{} connected", connected_rows.len())
            };
            let mut connected_section = card_with_trailing(
                "translation-connected-card",
                IconName::PlugZap,
                CONNECTED_TITLE,
                "",
                Some(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(connected_count)
                        .into_any_element(),
                ),
                cx,
            );
            if connected_rows.is_empty() {
                connected_section = connected_section.child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(search_empty_copy(
                            filter,
                            "No connected providers match",
                            CONNECTED_EMPTY,
                        )),
                );
            } else {
                for (ix, row) in connected_rows.iter().enumerate() {
                    if ix > 0 {
                        connected_section = connected_section.child(plain_separator());
                    }
                    connected_section =
                        connected_section.child(self.render_provider_row(row, cx));
                }
            }
            body = body.child(connected_section);
        }

        // Recommended section.
        if show_recommended {
            let mut recommended_section = card_with_trailing(
                "translation-recommended-card",
                IconName::Star,
                RECOMMENDED_TITLE,
                RECOMMENDED_SUBTITLE,
                Some(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(format!("{} recommended", recommended_rows.len()))
                        .into_any_element(),
                ),
                cx,
            );
            if recommended_rows.is_empty() {
                recommended_section = recommended_section.child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(search_empty_copy(
                            filter,
                            "No recommendations match",
                            RECOMMENDED_EMPTY,
                        )),
                );
            } else {
                for (ix, row) in recommended_rows.iter().enumerate() {
                    if ix > 0 {
                        recommended_section = recommended_section.child(plain_separator());
                    }
                    recommended_section =
                        recommended_section.child(self.render_recommended_row(row, cx));
                }
            }
            body = body.child(recommended_section);
        }

        // Available section.
        if show_available {
            let mut available_section = card_with_trailing(
                "translation-available-card",
                IconName::Globe,
                AVAILABLE_TITLE,
                "",
                Some(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(format!("{} available", available_rows.len()))
                        .into_any_element(),
                ),
                cx,
            );
            if available_rows.is_empty() {
                available_section = available_section.child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(search_empty_copy(
                            filter,
                            "No available providers match",
                            AVAILABLE_EMPTY,
                        )),
                );
            } else {
                for (ix, row) in available_rows.iter().enumerate() {
                    if ix > 0 {
                        available_section = available_section.child(plain_separator());
                    }
                    available_section =
                        available_section.child(self.render_provider_row(row, cx));
                }
            }
            body = body.child(available_section);
        }

        // Options section (the legacy Options card: free-only
        // switch and the Manage Models action, searchable by
        // free/paid/filter/models/manage/dropdown).
        if options_visible {
            body = body.child(
                card(
                    TRANSLATION_OPTIONS_SELECTOR,
                    IconName::Settings,
                    OPTIONS_TITLE,
                    OPTIONS_SUBTITLE,
                    cx,
                )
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
                                .child(div().text_size(TEXT_LABEL).child(FREE_ONLY_LABEL))
                                .child(
                                    div()
                                        .text_size(TEXT_SMALL)
                                        .text_color(muted)
                                        .child(FREE_ONLY_HELPER),
                                ),
                        )
                        .child(
                            Switch::new("translation-free-only")
                                .checked(snapshot.free_only)
                                .accessibility_label(FREE_ONLY_LABEL)
                                .on_change(cx.listener(|this, checked, _window, cx| {
                                    this.set_free_only(*checked, cx);
                                })),
                        ),
                )
                .child(plain_separator())
                // Legacy Manage Models row (ui/src/settings.rs:2822-2845):
                // helper copy + button opening the same retained
                // dialog as the sidebar action.
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(design_rems(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .debug_selector(|| {
                                    TRANSLATION_MANAGE_MODELS_HELPER_SELECTOR.to_string()
                                })
                                .text_size(TEXT_SMALL)
                                .text_color(muted)
                                .child(MANAGE_MODELS_HELPER),
                        )
                        .child(
                            div()
                                .debug_selector(|| {
                                    TRANSLATION_MANAGE_MODELS_SELECTOR.to_string()
                                })
                                .child(
                                    Button::new(TRANSLATION_MANAGE_MODELS_SELECTOR)
                                        .label(MANAGE_MODELS_LABEL)
                                        .track_focus(&self.manage_models_focus)
                                        .on_click(cx.listener(
                                            |this, _event, window, cx| {
                                                this.open_manage_models(window, cx);
                                            },
                                        )),
                                ),
                        ),
                )
                .child(plain_separator())
                .child(div().text_size(TEXT_SMALL).text_color(muted).child(OPTIONS_FOOTER)),
            );
        }

        body
    }
}

/// Value-like stub retained for the tabs::render_stub_by_id
/// dispatch seam (see module docs). SettingsView renders the
/// TranslationTab entity directly; this stub constructs no
/// retained state and reads no settings.
#[derive(IntoElement)]
pub(crate) struct TranslationTabStub;

impl TranslationTabStub {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for TranslationTabStub {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xl().child(TAB_TITLE))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().muted_foreground)
                    .child("Translation settings are edited on the Translation tab."),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui_kit::component::button::Button;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, FocusHandle, Focusable as _, InteractiveElement, Modifiers, MouseButton,
        ParentElement as _, Styled as _, Subscription, TestAppContext, VisualTestContext,
        WindowOptions,
    };

    use easyscanlate_settings::Connection;

    use super::super::super::connect::{
        CONNECT_CANCEL_SELECTOR, CONNECT_SUBMIT_SELECTOR, ConnectDialog,
    };
    use super::super::super::navigation::SettingsTab;
    use super::super::super::view::{SettingsView, SettingsViewEvent};
    use super::*;

    fn connected_settings() -> Settings {
        let mut settings = Settings::default();
        settings.connections = BTreeMap::from([(
            "deepseek".to_string(),
            Connection {
                api_key: "sk-old-1234".to_string(),
                base_url: None,
                model: None,
            },
        )]);
        settings.last_provider = Some("deepseek".to_string());
        settings
    }

    #[test]
    fn descriptors_pin_translation_settings_fields() {
        let ids: Vec<&str> = DESCRIPTORS.iter().map(|field| field.id).collect();
        assert_eq!(ids, ["last_provider", "free_models_only"]);
        let labels: Vec<&str> = DESCRIPTORS.iter().map(|field| field.label).collect();
        assert_eq!(labels, ["Translation provider", "Only show free models"]);
        for field in DESCRIPTORS {
            assert_eq!(field.tab, SettingsTab::Translation);
        }
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::Select);
        assert_eq!(DESCRIPTORS[0].validation, FieldValidation::NonEmpty);
        assert_eq!(DESCRIPTORS[1].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[1].validation, FieldValidation::None);
        // #302: descriptors carry metadata only; the tab
        // reads and commits through the settings entity.
        // #356: the Options card keeps every legacy search
        // term, including the Manage Models action it hosts.
        for term in ["free", "paid", "filter", "models", "manage", "dropdown"] {
            assert!(
                DESCRIPTORS[1].matches_query(term),
                "{term} must find the translation options card"
            );
        }
    }

    #[test]
    fn extra_search_covers_providers_recommendations_and_sections() {
        // #356: provider ids and display names from the live
        // catalogue match.
        assert!(extra_search_matches("deepseek"));
        assert!(extra_search_matches("DeepSeek"));
        assert!(extra_search_matches("OpenAI"));
        assert!(extra_search_matches("openai-compatible"));
        // Recommended descriptions and Docs links match.
        assert!(extra_search_matches("kilo"));
        assert!(extra_search_matches("easiest"));
        assert!(extra_search_matches("docs"));
        // Legacy section headings match.
        for term in ["connected", "recommended", "available"] {
            assert!(extra_search_matches(term), "{term} heading must match");
        }
        assert!(extra_search_matches("   "));
        assert!(!extra_search_matches("no-such-provider-term"));
    }

    #[test]
    fn search_helpers_filter_rows_and_sections_like_iced() {
        // Provider rows match on id + display name only.
        assert!(search_text_visible(
            Some("deepseek"),
            &provider_haystack("deepseek", "DeepSeek")
        ));
        assert!(!search_text_visible(
            Some("deepseek"),
            &provider_haystack("openai", "OpenAI")
        ));
        // Recommended rows also match their description or
        // docs link (the Docs button's searchable text).
        let kilo = RECOMMENDED
            .iter()
            .find(|info| info.id == "kilo")
            .expect("kilo is recommended");
        let haystack = recommended_haystack(kilo.id, kilo.description, kilo.docs_url);
        assert!(search_text_visible(Some("easiest"), &haystack));
        assert!(search_text_visible(Some("docs"), &haystack));
        assert!(!search_text_visible(Some("azure"), &haystack));
        // Section headings follow the legacy matches_any terms.
        assert!(search_terms_visible(Some("recommended"), &["recommended"]));
        assert!(!search_terms_visible(Some("deepseek"), &["connected"]));
        assert!(search_terms_visible(None, &["connected"]));
        // Empty copy switches to the filtered wording.
        assert_eq!(
            search_empty_copy(
                Some("deepseek"),
                "No connected providers match",
                CONNECTED_EMPTY,
            ),
            "No connected providers match \u{201c}deepseek\u{201d}."
        );
        assert_eq!(
            search_empty_copy(None, "No connected providers match", CONNECTED_EMPTY),
            CONNECTED_EMPTY
        );
    }

    #[test]
    fn mask_and_status_never_show_a_full_key() {
        assert_eq!(mask_key("sk-live-9876"), "sk-liv\u{2026}9876");
        assert_eq!(mask_key("short"), "\u{2022}\u{2022}\u{2022}\u{2022}");
        assert_eq!(mask_key("12345678"), "\u{2022}\u{2022}\u{2022}\u{2022}");

        let cloud = Connection {
            api_key: "sk-live-9876".to_string(),
            base_url: None,
            model: None,
        };
        let status = connection_status("deepseek", Some(&cloud));
        assert_eq!(status, "Connected \u{00B7} sk-liv\u{2026}9876");
        assert!(!status.contains("sk-live-9876"), "full key must not render");
        assert_eq!(connection_status("deepseek", None), "Not connected");

        let local = Connection {
            api_key: "ollama".to_string(),
            base_url: Some("http://localhost:11434".to_string()),
            model: None,
        };
        assert_eq!(
            connection_status("ollama", Some(&local)),
            "Connected \u{00B7} Local \u{00B7} http://localhost:11434"
        );
    }

    /// ST-19: the Translation cards keep their legacy section
    /// icons, every Recommended row carries the 9px accent
    /// "Recommended" chip, and the Options card keeps the
    /// Manage Models helper row and action.
    #[gpui_kit::test]
    fn cards_keep_section_icons_recommended_chip_and_manage_models_row(
        cx: &mut TestAppContext,
    ) {
        let (_tab, _session, _settings, vcx) = mount_tab(cx, Settings::default());
        vcx.update(|window, cx| window.render_frame(cx));

        for selector in [
            "translation-connected-card-icon",
            "translation-recommended-card-icon",
            "translation-available-card-icon",
            "translation-options-icon",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "the {selector} section icon must draw"
            );
        }

        let chip = vcx
            .debug_bounds(selector_static(recommended_chip_selector("kilo")))
            .expect("the Recommended row accent chip draws");
        assert!(
            f32::from(chip.size.width) > 0.0 && f32::from(chip.size.height) > 0.0,
            "the chip is a drawn pill, not bare text: {:?}",
            chip.size
        );

        assert!(
            vcx.debug_bounds(TRANSLATION_MANAGE_MODELS_HELPER_SELECTOR)
                .is_some(),
            "the Manage Models helper copy draws in the Options card"
        );
        assert!(
            vcx.debug_bounds(TRANSLATION_MANAGE_MODELS_SELECTOR).is_some(),
            "the Manage Models action draws in the Options card"
        );
    }

    /// Mount the tab standalone with fresh session/settings
    /// entities built from the same explicit settings value.
    fn mount_tab(
        cx: &mut TestAppContext,
        settings: Settings,
    ) -> (
        Entity<TranslationTab>,
        Entity<TranslationSession>,
        Entity<SettingsState>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let for_session = settings.clone();
        let for_settings = settings.clone();
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|_| TranslationSession::from_settings(&for_session));
            let settings = cx.new(|_| SettingsState::new(for_settings.clone()));
            let manage_models = cx.new(|cx| {
                ManageModelsDialog::new(window, cx, session.clone(), settings.clone())
            });
            TranslationTab::new(window, cx, settings, session, manage_models)
        });
        let (session, settings) = tab.read_with(vcx, |tab, _cx| {
            (tab.session().clone(), tab.settings().clone())
        });
        (tab, session, settings, vcx)
    }

    /// Acceptance: disconnect removes the connection from both
    /// stores and clears the persisted last provider; a second
    /// disconnect is a no-op; re-connecting through the dialog
    /// restores both stores with the new key.
    #[gpui_kit::test]
    fn disconnect_then_reconnect_through_dialog(cx: &mut TestAppContext) {
        let (tab, session, settings, vcx) = mount_tab(cx, connected_settings());

        let removed = tab.update(vcx, |tab, cx| tab.disconnect_provider("deepseek", cx));
        assert!(removed);
        assert!(!session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        let (connections, last_provider, revision) = settings.read_with(vcx, |s, _cx| {
            (
                s.settings().connections.clone(),
                s.settings().last_provider.clone(),
                s.revision(),
            )
        });
        assert!(!connections.contains_key("deepseek"));
        assert_eq!(last_provider, None);
        assert_eq!(revision, 1);

        let removed = tab.update(vcx, |tab, cx| tab.disconnect_provider("deepseek", cx));
        assert!(!removed, "second disconnect is a no-op");
        assert_eq!(settings.read_with(vcx, |s, _cx| s.revision()), 1);

        // Re-connect through the retained dialog.
        let dialog = tab.read_with(vcx, |tab, _cx| tab.connect_dialog().clone());
        let api_key = dialog.read_with(vcx, |d, _cx| d.api_key_input().clone());
        vcx.update(|window, cx| {
            dialog.update(cx, |d, cx| d.prepare(window, cx, "deepseek"));
            api_key.update(cx, |state, cx| {
                state.set_value("sk-new-5555", window, cx)
            });
        });
        let submitted =
            vcx.update(|window, cx| dialog.update(cx, |d, cx| d.submit(window, cx)));
        assert!(submitted);
        assert!(session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        let (stored_key, last_provider) = settings.read_with(vcx, |s, _cx| {
            (
                s.settings()
                    .connections
                    .get("deepseek")
                    .map(|c| c.api_key.clone()),
                s.settings().last_provider.clone(),
            )
        });
        assert_eq!(stored_key.as_deref(), Some("sk-new-5555"));
        assert_eq!(last_provider.as_deref(), Some("deepseek"));
    }

    /// The free-only switch writes session + settings once.
    #[gpui_kit::test]
    fn free_only_switch_writes_both_stores_once(cx: &mut TestAppContext) {
        let (tab, session, settings, vcx) = mount_tab(cx, connected_settings());
        let changed = tab.update(vcx, |tab, cx| tab.set_free_only(true, cx));
        assert!(changed);
        assert!(session.read_with(vcx, |s, _cx| s.is_free_only()));
        assert!(settings.read_with(vcx, |s, _cx| s.settings().free_models_only));
        assert_eq!(settings.read_with(vcx, |s, _cx| s.revision()), 1);
        let changed = tab.update(vcx, |tab, cx| tab.set_free_only(true, cx));
        assert!(!changed);
        assert_eq!(settings.read_with(vcx, |s, _cx| s.revision()), 1);
    }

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

    /// debug_bounds requires a 'static selector (LayersPanel
    /// precedent); provider selectors are runtime strings.
    fn selector_static(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// Minimal host for the real Root dialog test: a tracked
    /// invoking button plus the settings entity, opened
    /// through SettingsView::open exactly as the shell does.
    struct HostView {
        settings_view: Entity<SettingsView>,
        invoking: FocusHandle,
        _events: Vec<SettingsViewEvent>,
        _subscription: Subscription,
    }

    impl HostView {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let settings = cx.new(|_| SettingsState::new(Settings::default()));
            let session_settings = Settings::default();
            let translation_session =
                cx.new(|_| TranslationSession::from_settings(&session_settings));
            let settings_view = cx.new(|cx| {
                SettingsView::new(
                    window,
                    cx,
                    settings,
                    translation_session,
                    crate::shell::services::UpdaterHandle::new(),
                )
            });
            let subscribed =
                cx.subscribe(&settings_view, |this, _view, event, _cx| {
                    this._events.push(*event);
                });
            Self {
                settings_view,
                invoking: cx.focus_handle(),
                _events: Vec::new(),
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

    /// Root-hosted nested lifecycle (acceptance): Connect on a
    /// Recommended row opens the Connect dialog nested above
    /// Settings, focuses the masked key field, and a submit
    /// stores the connection in both the session and settings
    /// while Settings stays open and focus returns to the
    /// invoking row button. Disconnect and re-connect through
    /// the same rows then work end to end. (No
    /// run_until_parked after submit: the session refresh task
    /// is left pending and dropped with the test context.)
    #[gpui_kit::test]
    fn root_dialog_connect_disconnect_reconnect_restores_focus(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let (settings_view, _invoking) = host.read_with(cx, |host, _cx| {
            (host.settings_view.clone(), host.invoking.clone())
        });
        let tab = settings_view.read_with(cx, |view, _cx| view.translation_tab().clone());
        let dialog: Entity<ConnectDialog> =
            tab.read_with(cx, |tab, _cx| tab.connect_dialog().clone());
        let session = tab.read_with(cx, |tab, _cx| tab.session().clone());
        let settings_state = tab.read_with(cx, |tab, _cx| tab.settings().clone());
        let api_key_input = dialog.read_with(cx, |d, _cx| d.api_key_input().clone());
        let kilo_focus = tab
            .read_with(cx, |tab, _cx| {
                tab.focus_handle_for(&recommended_connect_selector("kilo"))
            })
            .expect("kilo recommended focus handle");
        let kilo_reconnect_focus = tab
            .read_with(cx, |tab, _cx| {
                tab.focus_handle_for(&connected_reconnect_selector("kilo"))
            })
            .expect("kilo reconnect focus handle");

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));

        click_selector(&mut vcx, SettingsTab::Translation.element_id());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            settings_view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::Translation
        );

        // Open Connect nested above Settings.
        click_selector(
            &mut vcx,
            selector_static(recommended_connect_selector("kilo")),
        );
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            dialog.read_with(cx, |d, _cx| d.is_open()),
            "connect dialog opens nested"
        );
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "settings stays open below the nested dialog"
        );
        vcx.update(|window, cx| {
            assert!(
                api_key_input.read(cx).focus_handle(cx).is_focused(window),
                "the key field is focused on open"
            );
        });

        // ST-10 (#365): the nested card keeps Iced's 360px
        // width; the 340px height is the kit minimum for the
        // three-field custom form and is recorded as the
        // accepted deviation in P8 audit section 4.
        let surface = vcx
            .debug_bounds("dialog-1")
            .expect("the nested Connect surface is painted");
        assert!(
            (surface.size.width - gpui_kit::px(360.)).abs() <= gpui_kit::px(1.),
            "Connect keeps the legacy 360px width: {:?}",
            surface.size
        );
        assert!(
            (surface.size.height - gpui_kit::px(340.)).abs() <= gpui_kit::px(1.),
            "Connect keeps the accepted 340px height: {:?}",
            surface.size
        );

        // Cancel path: the invoker row button still exists,
        // so close restores focus straight to it.
        click_selector(&mut vcx, CONNECT_CANCEL_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!dialog.read_with(cx, |d, _cx| d.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                kilo_focus.is_focused(window),
                "cancel restores focus to the invoking Connect button"
            );
        });

        // Reopen and submit for real.
        click_selector(
            &mut vcx,
            selector_static(recommended_connect_selector("kilo")),
        );
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(dialog.read_with(cx, |d, _cx| d.is_open()));
        vcx.update(|window, cx| {
            api_key_input.update(cx, |state, cx| {
                state.set_value("sk-kilo-4242", window, cx);
            });
        });

        // Submit: stored in both stores, dialog closes. The
        // invoker (Recommended row) no longer exists -- kilo
        // moved to Connected -- so focus lands on its new
        // Connected-row Reconnect button.
        click_selector(&mut vcx, CONNECT_SUBMIT_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!dialog.read_with(cx, |d, _cx| d.is_open()));
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
        assert!(session.read_with(cx, |s, _cx| s.has_connection("kilo")));
        let stored_key = settings_state.read_with(cx, |s, _cx| {
            s.settings()
                .connections
                .get("kilo")
                .map(|c| c.api_key.clone())
        });
        assert_eq!(stored_key.as_deref(), Some("sk-kilo-4242"));
        vcx.update(|window, _cx| {
            assert!(
                kilo_reconnect_focus.is_focused(window),
                "successful connect focuses the new Connected row button"
            );
        });

        // Disconnect from the Connected row.
        click_selector(
            &mut vcx,
            selector_static(connected_disconnect_selector("kilo")),
        );
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!session.read_with(cx, |s, _cx| s.has_connection("kilo")));
        assert!(
            !settings_state.read_with(cx, |s, _cx| {
                s.settings().connections.contains_key("kilo")
            })
        );

        // Re-connect through the Recommended row again.
        click_selector(
            &mut vcx,
            selector_static(recommended_connect_selector("kilo")),
        );
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(dialog.read_with(cx, |d, _cx| d.is_open()));
        vcx.update(|window, cx| {
            api_key_input.update(cx, |state, cx| {
                state.set_value("sk-kilo-9999", window, cx);
            });
        });
        click_selector(&mut vcx, CONNECT_SUBMIT_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!dialog.read_with(cx, |d, _cx| d.is_open()));
        assert!(session.read_with(cx, |s, _cx| s.has_connection("kilo")));
        let stored_key = settings_state.read_with(cx, |s, _cx| {
            s.settings()
                .connections
                .get("kilo")
                .map(|c| c.api_key.clone())
        });
        assert_eq!(stored_key.as_deref(), Some("sk-kilo-9999"));
        vcx.update(|window, _cx| {
            assert!(
                kilo_reconnect_focus.is_focused(window),
                "re-connect also focuses the Connected row button"
            );
        });
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
    }

    /// ST-19: the Options card's Manage Models row opens the
    /// shell-owned Manage Models dialog nested above Settings,
    /// and closing it restores focus to the row button.
    #[gpui_kit::test]
    fn options_manage_models_row_opens_shell_dialog(cx: &mut TestAppContext) {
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
        let tab = settings_view.read_with(cx, |view, _cx| view.translation_tab().clone());
        let manage_dialog = tab.read_with(cx, |tab, _cx| tab.manage_models().clone());
        let button_focus = tab.read_with(cx, |tab, _cx| tab.manage_models_button_focus());

        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, "host-open-settings");
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(&mut vcx, SettingsTab::Translation.element_id());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            settings_view.read_with(cx, |view, _cx| view.active_tab()),
            SettingsTab::Translation
        );
        assert!(!manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()));

        // The Options card is the last card on a long tab; the
        // legacy search term "manage" filters the body to that
        // card so the row under test is in the viewport.
        let search_input =
            settings_view.read_with(cx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            search_input.update(cx, |state, cx| state.set_value("manage", window, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));

        click_selector(&mut vcx, TRANSLATION_MANAGE_MODELS_SELECTOR);
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()),
            "the Options row opens the retained Manage Models dialog nested"
        );
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "Settings stays open below the nested dialog"
        );

        vcx.update(|window, cx| {
            manage_dialog.update(cx, |dialog, cx| dialog.close(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!manage_dialog.read_with(cx, |dialog, _cx| dialog.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                button_focus.is_focused(window),
                "closing the dialog restores focus to the Options row button"
            );
        });
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
    }
}
