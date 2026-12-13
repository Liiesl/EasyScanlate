//! The shared GPUI translation-session entity.
//!
//! The app shell constructs one [`TranslationSession`] (from the persisted
//! settings snapshot, see [`TranslationSession::from_settings`]) and clones
//! the resulting `Entity<TranslationSession>` handle into every feature that
//! needs provider state — Home, Settings, onboarding, and the project
//! editor all observe the same entity instead of each keeping its own copy
//! of the connection state (plan sections 3.1, 4.1).
//!
//! The entity is data-only: it has no `Render` implementation and owns no
//! dialog. The Connect dialog that edits a connection through this entity
//! lands in a later issue (`connect.rs`, P3-12 / #115); this crate creates
//! the model boundary that dialog will consume.
//!
//! # Layering
//!
//! Dependencies point downward: this crate wraps the pure
//! `easyscanlate_translation::Session` service and the
//! `easyscanlate_settings` persisted types, and adds GPUI retained state
//! (entity identity, notifications, typed events, owned refresh tasks) on
//! top. All connection/catalog rules — selection fallback, free-only and
//! hidden-model filtering, model-group construction — stay in the pure
//! service; the entity delegates to it and adds notification around each
//! mutation.
//!
//! Persistence boundary: the entity is the in-memory source of truth for
//! session state while the app runs. It does not write the settings store;
//! persisting connections/filters (today: `easyscanlate_settings::modify`)
//! stays with the settings owner until the settings Entity/Global work
//! (ADR-0001 D7, P2-07 / #102). Mutations emit
//! [`TranslationSessionEvent`]s so an owner that persists can react to the
//! same change; [`TranslationSession::from_settings`] is the boot-time
//! snapshot in the other direction.
//!
//! # Retained text
//!
//! Provider/model data stays the pure service's owned `String` DTOs (the
//! retained-text boundary from P2-03 / #173): accessors here lend borrows
//! or clones of those `String`s for the caller's current frame. A GPUI view
//! that retains provider/model labels across frames converts them to
//! `SharedString` itself when storing them in view state; this crate never
//! rewrites the DTOs.
//!
//! # Model refresh
//!
//! [`TranslationSession::refresh_models`] starts an owned
//! `Task` (dropping/replacing the handle cancels the work) that fetches
//! fresh provider listings through the pure service and applies them under
//! a generation check: a completion whose generation is no longer current
//! (superseded by a newer refresh, or invalidated by a connect/disconnect)
//! is rejected instead of overwriting newer state. Previous usable catalog
//! data stays visible while a refresh is in flight and after a failed one;
//! failures surface as [`RefreshStatus::Failed`] and
//! [`TranslationSessionEvent::RefreshFailed`], never as log-only errors.
//! Offline/on-disk cached listings enter through
//! [`TranslationSession::apply_fetched_providers`].

pub mod connect;

use std::collections::HashMap;

use gpui_kit::{Context, EventEmitter, Task};

/// A stored translation connection (API key plus custom/local endpoint
/// fields), owned by the settings crate and re-exported by the pure
/// translation service.
pub use easyscanlate_settings::Connection;
/// One translation gateway: provider id, display name, API base, wire
/// kind, and its selectable models.
pub use easyscanlate_translation::Provider;
/// Recommended-provider metadata (docs URL and description) shown between
/// the connected and available sections of the settings UI.
pub use easyscanlate_translation::RECOMMENDED;
/// The supported gateways offered for connecting, with offline fallback
/// model lists.
pub use easyscanlate_translation::SUPPORTED_PROVIDERS;
/// Looks up a supported gateway by provider id.
pub use easyscanlate_translation::catalog_provider;
/// Whether `id` is one of the two free-form custom connection slots.
pub use easyscanlate_translation::is_custom;
/// Whether `id` is a local provider that needs an endpoint but no API key.
pub use easyscanlate_translation::is_local;
/// Display name for a connection id (catalog name, custom/local label,
/// or the id itself).
pub use easyscanlate_translation::provider_name;
/// Model-picker groups from the pure service: `(provider id, display name,
/// model pairs)`, where each pair is `(model id, display name)`. The
/// strings stay owned `String` DTOs; views convert to `SharedString` where
/// they retain the text (see the crate-level retained-text note).
pub use easyscanlate_translation::session::{ModelGroup, ModelPair};

/// Why a [`TranslationSession::connect`] call was rejected. The session
/// state is unchanged when either variant is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// The provider id is neither a catalog gateway (built-in or local)
    /// nor a custom connection slot.
    UnknownProvider(String),
    /// The connection fields failed `translation::validate_connection_for`
    /// (blank API key, or a missing base URL/model where required).
    /// Carries the validation message for inline display.
    Validation(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownProvider(id) => write!(f, "Unknown translation provider: {id}"),
            Self::Validation(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ConnectError {}

/// Why a [`TranslationSession::disconnect`] call was rejected. The session
/// state is unchanged when this is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectError {
    /// No stored connection exists for the provider id.
    NotConnected(String),
}

impl std::fmt::Display for DisconnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConnected(id) => write!(f, "Provider is not connected: {id}"),
        }
    }
}

impl std::error::Error for DisconnectError {}

/// Explicit state of the model-catalog refresh (see the crate-level
/// "Model refresh" note). The previous catalog stays usable in the
/// `Loading` and `Failed` states.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RefreshStatus {
    /// No refresh is in flight; the last completed refresh (if any)
    /// succeeded.
    #[default]
    Idle,
    /// A refresh with this generation is in flight. Completions carrying
    /// any other generation are stale and rejected.
    Loading {
        /// The in-flight refresh generation.
        generation: u64,
    },
    /// The current-generation refresh failed; `message` describes the
    /// failure. Previous catalog data is preserved.
    Failed(String),
}

/// Semantic facts emitted by [`TranslationSession`] for owners that react
/// to more than "state changed" (the `cx.observe` signal). Views that only
/// redraw can ignore events and observe `cx.notify()` instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationSessionEvent {
    /// A provider was connected (payload: provider id).
    Connected(String),
    /// A provider was disconnected (payload: provider id).
    Disconnected(String),
    /// Fresh provider listings were merged into the catalog.
    ModelsRefreshed,
    /// A refresh failed (payload: error message). Previous catalog data
    /// was preserved.
    RefreshFailed(String),
}

/// The shared translation-session state as a data-only GPUI entity.
///
/// Construct once (via [`TranslationSession::from_settings`]) inside
/// `cx.new(...)`, then clone the `Entity<TranslationSession>` handle into
/// every feature that reads or mutates the session. Never recreate the
/// entity per view: owners share the one instance, mutate it through
/// `Entity::update`, and observe it for redraws.
///
/// The pure rules live in the wrapped `easyscanlate_translation::Session`;
/// this type adds the GPUI lifetime (owned refresh `Task`), notifications
/// after every mutation, and the typed [`TranslationSessionEvent`]s.
#[derive(Default)]
pub struct TranslationSession {
    session: easyscanlate_translation::Session,
    refresh_status: RefreshStatus,
    refresh_generation: u64,
    refresh_task: Option<Task<()>>,
}

impl TranslationSession {
    /// Builds the session from a persisted settings snapshot: stored
    /// connections, the last-used provider, the free-only filter, and the
    /// per-provider hidden-model sets. This mirrors the legacy boot sync
    /// (settings fields first, then a model sync), so the catalog fallback
    /// lists are usable immediately, before any refresh completes.
    ///
    /// The shell constructs the entity once from this snapshot at boot;
    /// later writes flow through the entity's mutation methods.
    pub fn from_settings(settings: &easyscanlate_settings::Settings) -> Self {
        let mut session = easyscanlate_translation::Session::new(
            settings.connections.clone(),
            settings.last_provider.clone(),
        );
        session.free_only = settings.free_models_only;
        session.hidden_models = settings.hidden_models.clone();
        session.sync_models();
        Self {
            session,
            refresh_status: RefreshStatus::Idle,
            refresh_generation: 0,
            refresh_task: None,
        }
    }

    /// Whether a provider is currently connected (has a stored
    /// connection). See also [`Self::is_connected`] for any selection.
    pub fn has_connection(&self, id: &str) -> bool {
        self.session.connections.contains_key(id)
    }

    /// Whether a provider is selected (connected == has entry, selected
    /// falls back to the first connected provider).
    pub fn is_connected(&self) -> bool {
        self.session.is_connected()
    }

    /// The selected provider id, or an empty string when nothing is
    /// connected.
    pub fn selected_id(&self) -> &str {
        &self.session.selected_id
    }

    /// The selected model id, or an empty string when the selected
    /// provider has no selectable models.
    pub fn selected_model(&self) -> &str {
        &self.session.selected_model
    }

    /// Connected provider ids in catalog order, then the custom slots.
    pub fn connected_ids(&self) -> &[String] {
        &self.session.connected_ids
    }

    /// The selected provider's visible model ids (free-only filter and
    /// hidden set applied, with the pure service's fallback rules).
    pub fn models(&self) -> &[String] {
        &self.session.models
    }

    /// Every connected provider's visible models, grouped by provider,
    /// for the merged model picker. Borrows the pure service's cache;
    /// retain the text by converting to `SharedString` in view state.
    pub fn model_groups(&self) -> &[ModelGroup] {
        self.session.model_groups()
    }

    /// All usable models per connected provider, ignoring the free-only
    /// filter and the hidden set, for the Manage Models overlay toggles.
    pub fn all_model_groups(&self) -> Vec<ModelGroup> {
        self.session.all_model_groups()
    }

    /// Whether the free-only model filter is on.
    pub fn is_free_only(&self) -> bool {
        self.session.free_only
    }

    /// Whether `model` of `provider` is currently hidden by the user.
    pub fn is_model_hidden(&self, provider: &str, model: &str) -> bool {
        self.session.is_hidden(provider, model)
    }

    /// The requestable provider for the selected connection (fetched
    /// listing preferred for built-ins), for translation runs.
    pub fn selected_provider(&self) -> Option<Provider> {
        self.session.selected_provider()
    }

    /// The stored API key of the selected connection, if any.
    pub fn selected_api_key(&self) -> Option<String> {
        self.session.selected_api_key()
    }

    /// The current refresh state.
    pub fn refresh_status(&self) -> &RefreshStatus {
        &self.refresh_status
    }

    /// The current refresh generation. Bumped by every refresh start and
    /// by connect/disconnect (which invalidate any in-flight refresh);
    /// completions carrying an older generation are stale.
    pub fn refresh_generation(&self) -> u64 {
        self.refresh_generation
    }

    /// Whether a model refresh is currently in flight.
    pub fn is_refreshing(&self) -> bool {
        matches!(self.refresh_status, RefreshStatus::Loading { .. })
    }

    /// Stores `connection` for provider `id` and selects it.
    ///
    /// The id must be a catalog gateway or a custom slot, and the fields
    /// must pass the pure service's connection validation; otherwise the
    /// matching [`ConnectError`] is returned and state is unchanged. On
    /// success the catalog fallback models are selectable immediately;
    /// call [`Self::refresh_models`] to fetch fresh listings. Persisting
    /// the connection to the settings store is the caller's/settings
    /// owner's job (see the crate-level persistence note) — the
    /// [`TranslationSessionEvent::Connected`] event carries the id.
    pub fn connect(
        &mut self,
        id: String,
        connection: Connection,
        cx: &mut Context<Self>,
    ) -> Result<(), ConnectError> {
        if catalog_provider(&id).is_none() && !is_custom(&id) {
            return Err(ConnectError::UnknownProvider(id));
        }
        let validation = easyscanlate_translation::validate_connection_for(
            &id,
            &connection.api_key,
            connection.base_url.as_deref().unwrap_or(""),
            connection.model.as_deref().unwrap_or(""),
        );
        if let Some(message) = validation {
            return Err(ConnectError::Validation(message));
        }
        self.invalidate_refresh();
        self.session.connect(id.clone(), connection);
        cx.notify();
        cx.emit(TranslationSessionEvent::Connected(id));
        Ok(())
    }

    /// Removes the connection for `id` (and its fetched listing) and
    /// reselects. Returns [`DisconnectError::NotConnected`] when no such
    /// connection exists; state is unchanged then. Any in-flight refresh
    /// is invalidated so a late completion cannot resurrect the provider.
    /// Removing the stored API key from disk is the caller's/settings
    /// owner's job; the [`TranslationSessionEvent::Disconnected`] event
    /// carries the id.
    pub fn disconnect(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), DisconnectError> {
        if !self.session.connections.contains_key(id) {
            return Err(DisconnectError::NotConnected(id.to_string()));
        }
        self.invalidate_refresh();
        self.session.disconnect(id);
        cx.notify();
        cx.emit(TranslationSessionEvent::Disconnected(id.to_string()));
        Ok(())
    }

    /// Selects provider `id` when it is connected. Returns whether the
    /// selection changed (no notification is sent for a no-op). Persisting
    /// `last_provider` is the caller's/settings owner's job.
    pub fn select(&mut self, id: String, cx: &mut Context<Self>) -> bool {
        let before = self.session.selected_id.clone();
        self.session.select(id);
        let changed = self.session.selected_id != before;
        if changed {
            cx.notify();
        }
        changed
    }

    /// Selects provider `id` and pins `model` for it in one step (the
    /// merged model picker's behavior). Returns whether the selection
    /// changed.
    pub fn select_model(&mut self, id: String, model: String, cx: &mut Context<Self>) -> bool {
        let before = (
            self.session.selected_id.clone(),
            self.session.selected_model.clone(),
        );
        self.session.select_model(id, model);
        let changed = (
            self.session.selected_id.clone(),
            self.session.selected_model.clone(),
        ) != before;
        if changed {
            cx.notify();
        }
        changed
    }

    /// Sets the free-only model filter. Returns whether it changed.
    /// Persisting `free_models_only` is the caller's/settings owner's job.
    pub fn set_free_only(&mut self, free_only: bool, cx: &mut Context<Self>) -> bool {
        let before = self.session.free_only;
        self.session.set_free_only(free_only);
        let changed = self.session.free_only != before;
        if changed {
            cx.notify();
        }
        changed
    }

    /// Shows or hides one model in the pickers (Manage Models toggle).
    /// Returns whether visibility changed. Persisting the hidden set is
    /// the caller's/settings owner's job.
    pub fn set_model_visible(
        &mut self,
        provider: String,
        model: String,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let before = self.session.is_hidden(&provider, &model);
        self.session.set_model_visible(provider, model, visible);
        // Visibility changed exactly when the previous hidden state
        // already matched the requested visibility (visible == not hidden).
        let changed = before == visible;
        if changed {
            cx.notify();
        }
        changed
    }

    /// Resets one provider's hidden set to its default (older paid family
    /// members hidden, free and `*-latest` visible).
    pub fn reset_hidden_to_default(&mut self, provider: String, cx: &mut Context<Self>) {
        self.session.reset_hidden_to_default(&provider);
        cx.notify();
    }

    /// Shows every model of one provider (clears its hidden set).
    pub fn clear_hidden(&mut self, provider: String, cx: &mut Context<Self>) {
        self.session.clear_hidden(&provider);
        cx.notify();
    }

    /// Merges already-fetched provider listings into the catalog (the
    /// on-disk cache path at boot and after an offline load), seeding
    /// default hidden sets for providers that have no entry yet. Empty
    /// input is a no-op.
    pub fn apply_fetched_providers(
        &mut self,
        providers: HashMap<String, Provider>,
        cx: &mut Context<Self>,
    ) {
        if providers.is_empty() {
            return;
        }
        self.session.on_fetched(providers);
        self.session.ensure_default_hidden_seeded();
        cx.notify();
        cx.emit(TranslationSessionEvent::ModelsRefreshed);
    }

    /// Starts a model refresh for every connected provider that needs one
    /// (cloud listings from the models mirror, local listings from their
    /// endpoints), as an owned task: starting a new refresh (or a
    /// connect/disconnect) drops the previous handle, cancelling that
    /// work. The previous catalog stays visible while loading.
    ///
    /// When nothing needs fetching the refresh settles straight back to
    /// [`RefreshStatus::Idle`] with no task. Completions are applied
    /// through the generation check in `apply_refresh_result`; the pure
    /// fetchers fall back to catalog listings on network errors, so a
    /// failed network read surfaces as fallback data rather than a failed
    /// refresh — [`RefreshStatus::Failed`] is reserved for completions
    /// that report an error explicitly.
    pub fn refresh_models(&mut self, cx: &mut Context<Self>) {
        let cloud_ids = self.session.fetch_ids();
        let local_endpoints = self.session.local_fetch_endpoints();
        if cloud_ids.is_empty() && local_endpoints.is_empty() {
            let was_active = !matches!(self.refresh_status, RefreshStatus::Idle);
            self.invalidate_refresh();
            self.refresh_status = RefreshStatus::Idle;
            if was_active {
                cx.notify();
            }
            return;
        }
        let generation = self.begin_refresh(cx);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let mut providers = easyscanlate_translation::fetch_providers(cloud_ids).await;
            if !local_endpoints.is_empty() {
                providers
                    .extend(easyscanlate_translation::fetch_local_providers(local_endpoints).await);
            }
            _ = this.update(cx, |session, cx| {
                session.apply_refresh_result(generation, Ok(providers), cx);
            });
        }));
    }

    /// Marks a new refresh generation in flight and returns it. The
    /// previous task handle is left for the caller to replace (dropping
    /// it cancels that work).
    pub(crate) fn begin_refresh(&mut self, cx: &mut Context<Self>) -> u64 {
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let generation = self.refresh_generation;
        self.refresh_status = RefreshStatus::Loading { generation };
        cx.notify();
        generation
    }

    /// Applies a refresh completion iff `generation` is still the
    /// in-flight one. Stale completions change nothing and return
    /// `false`. A current `Ok` merges the listings (seeding default
    /// hidden sets) and settles to [`RefreshStatus::Idle`]; a current
    /// `Err` settles to [`RefreshStatus::Failed`] and preserves the
    /// previous catalog. Both notify and emit the matching event.
    pub(crate) fn apply_refresh_result(
        &mut self,
        generation: u64,
        result: Result<HashMap<String, Provider>, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let in_flight = matches!(
            self.refresh_status,
            RefreshStatus::Loading {
                generation: current
            } if current == generation
        );
        if generation != self.refresh_generation || !in_flight {
            return false;
        }
        match result {
            Ok(providers) => {
                self.session.on_fetched(providers);
                self.session.ensure_default_hidden_seeded();
                self.refresh_status = RefreshStatus::Idle;
                cx.notify();
                cx.emit(TranslationSessionEvent::ModelsRefreshed);
            }
            Err(error) => {
                self.refresh_status = RefreshStatus::Failed(error.clone());
                cx.notify();
                cx.emit(TranslationSessionEvent::RefreshFailed(error));
            }
        }
        true
    }

    /// Invalidates any in-flight refresh: bumps the generation so a late
    /// completion is rejected, drops the task handle (cancelling the
    /// work), and settles a loading state back to idle.
    fn invalidate_refresh(&mut self) {
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        self.refresh_task = None;
        if matches!(self.refresh_status, RefreshStatus::Loading { .. }) {
            self.refresh_status = RefreshStatus::Idle;
        }
    }
}

impl EventEmitter<TranslationSessionEvent> for TranslationSession {}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui_kit::{AppContext, TestAppContext};

    use super::*;

    fn connection(api_key: &str) -> Connection {
        Connection {
            api_key: api_key.to_string(),
            base_url: None,
            model: None,
        }
    }

    fn settings_with(connections: BTreeMap<String, Connection>) -> easyscanlate_settings::Settings {
        let mut settings = easyscanlate_settings::Settings::default();
        settings.connections = connections;
        settings
    }

    fn new_entity(
        cx: &mut TestAppContext,
        settings: &easyscanlate_settings::Settings,
    ) -> gpui_kit::Entity<TranslationSession> {
        cx.new(|_| TranslationSession::from_settings(settings))
    }

    /// Reads the entity through an `&mut App` (what `Entity::read`
    /// takes; a `TestAppContext` does not coerce to one).
    fn read_session<R>(
        session: &gpui_kit::Entity<TranslationSession>,
        cx: &mut TestAppContext,
        read: impl FnOnce(&TranslationSession) -> R,
    ) -> R {
        cx.update(|app| read(session.read(app)))
    }

    fn model(id: &str, free: bool) -> easyscanlate_translation::Model {
        easyscanlate_translation::Model {
            id: id.to_string(),
            name: id.to_string(),
            free,
            family: None,
            release_date: None,
            last_updated: None,
            wire: easyscanlate_translation::ModelWire::Chat,
        }
    }

    fn fetched_deepseek() -> Provider {
        Provider {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            api: "https://api.deepseek.com".to_string(),
            kind: easyscanlate_translation::CompatKind::OpenAI,
            api_key_env: "DEEPSEEK_API_KEY".to_string(),
            models: vec![model("free-1", true), model("paid-1", false)],
        }
    }

    fn fetched_map() -> HashMap<String, Provider> {
        HashMap::from([("deepseek".to_string(), fetched_deepseek())])
    }

    #[gpui_kit::test]
    fn cloned_handle_shares_the_one_session(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        let clone = session.clone();
        assert_eq!(session.entity_id(), clone.entity_id());

        let connected = clone.update(cx, |session, cx| {
            session.connect("deepseek".to_string(), connection("sk-d"), cx)
        });
        assert_eq!(connected, Ok(()));
        // The mutation through the clone is visible through the original.
        assert!(read_session(&session, cx, |s| s.has_connection("deepseek")));
        assert_eq!(
            read_session(&session, cx, |s| s.selected_id().to_string()).as_str(),
            "deepseek"
        );
    }

    #[gpui_kit::test]
    fn connect_selects_the_provider_with_catalog_models(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        session.update(cx, |session, cx| {
            session
                .connect("deepseek".to_string(), connection("sk-d"), cx)
                .expect("a valid cloud connection");
        });
        read_session(&session, cx, |s| {
            assert_eq!(s.selected_id(), "deepseek");
            assert_eq!(
                s.models(),
                ["deepseek-chat".to_string(), "deepseek-reasoner".to_string()].as_slice(),
                "catalog fallback models are usable before any refresh"
            );
        });
    }

    #[gpui_kit::test]
    fn connect_rejects_a_blank_api_key_without_changing_state(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        let result = session.update(cx, |session, cx| {
            session.connect("deepseek".to_string(), connection("  "), cx)
        });
        assert_eq!(
            result,
            Err(ConnectError::Validation("Enter an API key.".to_string()))
        );
        read_session(&session, cx, |s| {
            assert!(!s.has_connection("deepseek"));
            assert!(!s.is_connected());
        });
    }

    #[gpui_kit::test]
    fn connect_rejects_an_unknown_provider(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        let result = session.update(cx, |session, cx| {
            session.connect("bogus".to_string(), connection("sk-x"), cx)
        });
        assert_eq!(
            result,
            Err(ConnectError::UnknownProvider("bogus".to_string()))
        );
        assert!(!read_session(&session, cx, |s| s.has_connection("bogus")));
    }

    #[gpui_kit::test]
    fn connect_rejects_a_custom_connection_without_base_url_or_model(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        let result = session.update(cx, |session, cx| {
            session.connect(
                easyscanlate_translation::CUSTOM_OPENAI.to_string(),
                connection("sk-c"),
                cx,
            )
        });
        assert_eq!(
            result,
            Err(ConnectError::Validation("Enter a base URL.".to_string()))
        );
        assert!(!read_session(&session, cx, |s| {
            s.has_connection(easyscanlate_translation::CUSTOM_OPENAI)
        }));
    }

    #[gpui_kit::test]
    fn disconnect_removes_the_connection_and_reselects(cx: &mut TestAppContext) {
        let mut settings = settings_with(BTreeMap::from([
            ("openai".to_string(), connection("sk-o")),
            ("deepseek".to_string(), connection("sk-d")),
        ]));
        settings.last_provider = Some("deepseek".to_string());
        let session = new_entity(cx, &settings);
        assert_eq!(
            read_session(&session, cx, |s| s.selected_id().to_string()).as_str(),
            "deepseek"
        );

        let result = session.update(cx, |session, cx| session.disconnect("deepseek", cx));
        assert_eq!(result, Ok(()));
        read_session(&session, cx, |s| {
            assert!(!s.has_connection("deepseek"));
            assert_eq!(s.selected_id(), "openai");
        });
    }

    #[gpui_kit::test]
    fn disconnect_without_a_connection_is_an_explicit_error(cx: &mut TestAppContext) {
        let session = new_entity(cx, &settings_with(BTreeMap::new()));
        let result = session.update(cx, |session, cx| session.disconnect("deepseek", cx));
        assert_eq!(
            result,
            Err(DisconnectError::NotConnected("deepseek".to_string()))
        );
        assert!(!read_session(&session, cx, |s| s.is_connected()));
    }

    #[gpui_kit::test]
    fn stale_refresh_results_are_rejected_and_current_ones_applied(cx: &mut TestAppContext) {
        let session = new_entity(
            cx,
            &settings_with(BTreeMap::from([(
                "deepseek".to_string(),
                connection("sk-d"),
            )])),
        );
        let (generation, applied_stale) = session.update(cx, |session, cx| {
            let generation = session.begin_refresh(cx);
            let applied = session.apply_refresh_result(0, Ok(fetched_map()), cx);
            (generation, applied)
        });
        assert_eq!(generation, 1);
        assert!(!applied_stale, "generation 0 is no longer in flight");
        read_session(&session, cx, |s| {
            assert_eq!(
                s.refresh_status(),
                &RefreshStatus::Loading { generation: 1 }
            );
            assert_eq!(
                s.models(),
                ["deepseek-chat".to_string(), "deepseek-reasoner".to_string()].as_slice(),
                "the stale completion leaves the catalog untouched"
            );
        });

        let applied = session.update(cx, |session, cx| {
            session.apply_refresh_result(generation, Ok(fetched_map()), cx)
        });
        assert!(applied);
        read_session(&session, cx, |s| {
            assert_eq!(s.refresh_status(), &RefreshStatus::Idle);
            assert_eq!(
                s.models(),
                ["free-1".to_string(), "paid-1".to_string()].as_slice()
            );
            assert_eq!(s.selected_model(), "free-1");
        });
    }

    #[gpui_kit::test]
    fn failed_refresh_preserves_the_previous_catalog(cx: &mut TestAppContext) {
        let session = new_entity(
            cx,
            &settings_with(BTreeMap::from([(
                "deepseek".to_string(),
                connection("sk-d"),
            )])),
        );
        let (generation, applied) = session.update(cx, |session, cx| {
            let generation = session.begin_refresh(cx);
            let applied =
                session.apply_refresh_result(generation, Err("mirror unreachable".to_string()), cx);
            (generation, applied)
        });
        assert!(applied);
        read_session(&session, cx, |s| {
            assert_eq!(
                s.refresh_status(),
                &RefreshStatus::Failed("mirror unreachable".to_string())
            );
            assert!(!s.is_refreshing());
            assert_eq!(
                s.models(),
                ["deepseek-chat".to_string(), "deepseek-reasoner".to_string()].as_slice(),
                "the usable catalog fallback survives the failure"
            );
        });

        // A late success for the finished generation cannot overwrite the
        // failure either.
        let applied_late = session.update(cx, |session, cx| {
            session.apply_refresh_result(generation, Ok(fetched_map()), cx)
        });
        assert!(!applied_late);
        assert_eq!(
            read_session(&session, cx, |s| s.refresh_status().clone()),
            RefreshStatus::Failed("mirror unreachable".to_string())
        );
    }

    #[gpui_kit::test]
    fn disconnect_invalidates_an_in_flight_refresh(cx: &mut TestAppContext) {
        let session = new_entity(
            cx,
            &settings_with(BTreeMap::from([(
                "deepseek".to_string(),
                connection("sk-d"),
            )])),
        );
        let generation = session.update(cx, |session, cx| {
            let generation = session.begin_refresh(cx);
            session
                .disconnect("deepseek", cx)
                .expect("connected provider disconnects");
            generation
        });
        let applied = session.update(cx, |session, cx| {
            session.apply_refresh_result(generation, Ok(fetched_map()), cx)
        });
        assert!(!applied, "the pre-disconnect generation is stale");
        read_session(&session, cx, |s| {
            assert!(!s.has_connection("deepseek"));
            assert!(!s.is_connected());
            assert_eq!(s.refresh_status(), &RefreshStatus::Idle);
        });
    }

    #[gpui_kit::test]
    fn refresh_without_fetchable_providers_settles_without_a_task(cx: &mut TestAppContext) {
        let mut custom = connection("sk-c");
        custom.base_url = Some("http://localhost:11434/v1".to_string());
        custom.model = Some("llama-3.1-8b".to_string());
        let session = new_entity(
            cx,
            &settings_with(BTreeMap::from([(
                easyscanlate_translation::CUSTOM_OPENAI.to_string(),
                custom,
            )])),
        );
        session.update(cx, |session, cx| session.refresh_models(cx));
        read_session(&session, cx, |s| {
            assert!(!s.is_refreshing());
            assert_eq!(s.refresh_status(), &RefreshStatus::Idle);
            assert_eq!(s.refresh_generation(), 1);
        });
    }

    #[gpui_kit::test]
    fn free_only_and_hidden_filters_update_the_model_list(cx: &mut TestAppContext) {
        let session = new_entity(
            cx,
            &settings_with(BTreeMap::from([(
                "deepseek".to_string(),
                connection("sk-d"),
            )])),
        );
        session.update(cx, |session, cx| {
            session.apply_fetched_providers(fetched_map(), cx);
            assert!(session.set_free_only(true, cx));
            assert_eq!(session.models(), ["free-1".to_string()].as_slice());
            assert!(session.set_free_only(false, cx));
            assert!(session.set_model_visible(
                "deepseek".to_string(),
                "paid-1".to_string(),
                false,
                cx
            ));
            assert!(!session.set_model_visible(
                "deepseek".to_string(),
                "paid-1".to_string(),
                false,
                cx
            ));
        });
        read_session(&session, cx, |s| {
            assert!(!s.is_free_only());
            assert!(s.is_model_hidden("deepseek", "paid-1"));
            assert_eq!(s.models(), ["free-1".to_string()].as_slice());
            assert_eq!(
                s.model_groups().len(),
                1,
                "the hidden model leaves the picker group"
            );
        });
    }
}
