//! Connect-to-provider dialog: nested Root dialog over Settings
//! collecting an API key, base URL, and model id for one
//! translation provider (issue #115, plan section 8.6).
//!
//! Ownership: this entity belongs to the settings-ui feature
//! and is retained by the Translation tab (tabs/translation.rs),
//! which opens it as a nested dialog above Settings through the
//! window's single Root (window.open_dialog, the
//! SettingsView/ManageModelsDialog precedent from #109/#117).
//! This module never creates a second Root and never renders
//! overlay layers itself; close() goes through the stored
//! DialogId, so it stays targeted while Settings remains open
//! below it and focus returns to the invoking provider-row
//! button.
//!
//! The shared translation-session entity (#99) stays data-only
//! and is only consumed here: submit delegates validation and
//! storage to TranslationSession::connect (which runs the pure
//! translation::validate_connection_for rules and returns the
//! first error as ConnectError::Validation), then mirrors the
//! connection into the shell-owned Entity<SettingsState>
//! write-through store (ADR-0001 D7, the ManageModelsDialog
//! persistence precedent), kicks the session-owned model
//! refresh task, and closes. A validation failure leaves both
//! stores untouched, keeps the dialog open, and shows the
//! message inline under the fields (legacy ConnectModal parity).
//!
//! The API-key InputState is masked (guide: component/input.md
//! password input): while masked the value stays out of the
//! clipboard and selection, and this module never logs it.
//! On a successful submit the retained key field is cleared;
//! the next open re-seeds from the persisted connection, like
//! the legacy handle_connect seeding.
//!
//! Field visibility mirrors the legacy modal
//! (ui/src/connect.rs): cloud providers collect only an API
//! key; the two custom endpoints collect key + base URL +
//! model; local providers (Ollama/vLLM/llama.cpp) collect only
//! a base URL (their stored api_key is the provider id itself,
//! and models are discovered from the endpoint). The base-URL
//! placeholder is the provider's own example (ST-19), reseeded
//! per opening from \`fields_for_provider\`.
//!
//! Reuse seam for onboarding (#118): ConnectDialogContent is
//! the dialog's field body as a value-like RenderOnce over
//! caller-owned InputStates, and build_connection is the pure
//! submit-payload construction, so the onboarding translation
//! step can render the same fields without opening a dialog.
//! No onboarding wizard lives here (out of scope, #115).

use std::cell::Cell;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputContentType, InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, ParentElement as _, Pixels, Render, RenderOnce, SharedString,
    Styled as _, Subscription, Window, div, px,
};

use easyscanlate_settings::Connection;
use easyscanlate_translation_session::{TranslationSession, is_custom, is_local, provider_name};

use crate::settings_state::SettingsState;
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

/// Requested width of the connect dialog. The Dialog layer
/// caps it to the viewport minus margins (dialog guide). Iced
/// drew the same modal at 360px (ui/src/connect.rs:19), so the
/// width is restored exactly (ST-10, #365).
pub(crate) const CONNECT_DIALOG_WIDTH: Pixels = px(360.);

/// Requested height of the connect dialog (capped to the
/// viewport by the Dialog layer). Iced's card was 250px tall
/// (ui/src/connect.rs:20), but the kit dialog spends 84px on
/// chrome (16px paddings, the title row and two 16px gaps) and
/// the custom form is built from 32px kit inputs, so 250px
/// would hide the third field and the Connect row behind the
/// body scrollbar. 340px keeps the three custom fields and
/// the Cancel/Connect row on screen; the residual height is
/// the accepted deviation recorded in P8 audit section 4
/// (ST-10, #365).
pub(crate) const CONNECT_DIALOG_HEIGHT: Pixels = px(340.);

/// Debug selector / element id of the dialog's Connect
/// (submit) button.
pub(crate) const CONNECT_SUBMIT_SELECTOR: &str = "connect-dialog-connect";

/// Debug selector / element id of the dialog's Cancel button.
pub(crate) const CONNECT_CANCEL_SELECTOR: &str = "connect-dialog-cancel";

/// The custom OpenAI-compatible connection slot id (mirrors
/// easyscanlate_translation::CUSTOM_OPENAI; the app crate does
/// not depend on the pure translation crate directly, and the
/// session crate re-exports only the catalog helpers listed in
/// its lib.rs -- the id is pinned by the session connect tests
/// and by the custom-row tests here).
pub(crate) const CUSTOM_OPENAI_ID: &str = "custom-openai";

/// The custom Anthropic-compatible connection slot id (see
/// CUSTOM_OPENAI_ID).
pub(crate) const CUSTOM_ANTHROPIC_ID: &str = "custom-anthropic";

/// Both custom connection slot ids, in legacy tab order.
pub(crate) const CUSTOM_PROVIDER_IDS: [&str; 2] = [CUSTOM_OPENAI_ID, CUSTOM_ANTHROPIC_ID];

/// Local endpoint placeholders (legacy connect modal wording,
/// keyed by the local provider ids).
fn local_base_url_placeholder(provider_id: &str) -> &'static str {
    match provider_id {
        "ollama" => "http://localhost:11434",
        "vllm" => "http://localhost:8000/v1",
        "llama cpp" => "http://localhost:8080/v1",
        _ => "http://localhost:11434",
    }
}

/// Which fields the connect form shows for one provider, plus
/// the base-URL placeholder example (legacy ui/src/connect.rs
/// parity). Pure: derived only from the provider id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProviderFields {
    /// Cloud and custom providers collect an API key; local
    /// providers do not.
    pub(crate) show_api_key: bool,
    /// Custom endpoints and local providers collect a base URL.
    pub(crate) show_base_url: bool,
    /// Only custom endpoints collect a model id (local models
    /// are discovered from the endpoint).
    pub(crate) show_model: bool,
    /// Example base URL shown under the field while it is
    /// empty (legacy placeholder text per provider kind).
    pub(crate) base_url_placeholder: &'static str,
}

/// Field visibility for 'provider_id': local providers show
/// only the base URL, customs show all three fields, and
/// every other provider shows only the API key.
pub(crate) fn fields_for_provider(provider_id: &str) -> ProviderFields {
    let local = is_local(provider_id);
    let custom = is_custom(provider_id);
    ProviderFields {
        show_api_key: !local,
        show_base_url: custom || local,
        show_model: custom,
        base_url_placeholder: if local {
            local_base_url_placeholder(provider_id)
        } else {
            "http://localhost:11434/v1"
        },
    }
}

/// Build the stored connection from the raw dialog field text
/// (legacy handle_connect_modal_submit parity): values are
/// trimmed; a local provider's api_key is its own id; base URL
/// is stored only for custom/local providers and the model
/// only for customs. Pure validation stays with
/// TranslationSession::connect (the pure
/// translation::validate_connection_for rules); this fn only
/// shapes the payload.
pub(crate) fn build_connection(
    provider_id: &str,
    api_key: &str,
    base_url: &str,
    model: &str,
) -> Connection {
    let local = is_local(provider_id);
    let custom = is_custom(provider_id);
    Connection {
        api_key: if local {
            provider_id.to_string()
        } else {
            api_key.trim().to_string()
        },
        base_url: (local || custom).then(|| base_url.trim().to_string()),
        model: custom.then(|| model.trim().to_string()),
    }
}

/// Semantic events emitted by the connect dialog. Subscribers
/// retain their Subscription for their own lifetime; payloads
/// are snapshots at emit time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConnectDialogEvent {
    /// A connection was stored for this provider (payload:
    /// provider id). Emitted after Closed on a successful
    /// submit, once both stores hold the connection and the
    /// dialog has closed -- so handlers can focus the
    /// provider's new Connected-row button (its Recommended/
    /// Available invoker no longer exists after connecting).
    Connected(String),
    /// The dialog closed (programmatic close, Escape, or
    /// overlay close). Emitted exactly once per opening.
    Closed,
}

/// Retained entity for the Connect dialog. Created once by the
/// Translation tab with the shared session/settings handles;
/// the three InputStates are created once in new() and survive
/// re-renders and close/reopen cycles -- prepare() reseeds
/// their values from the persisted connection per opening.
pub(crate) struct ConnectDialog {
    /// The one shared translation-session entity (#99): the
    /// target of connect writes and the source of validation.
    session: Entity<TranslationSession>,
    /// The one shell-owned settings entity (ADR-0001 D7):
    /// successful submits mirror the connection here so it
    /// persists through the store.
    settings: Entity<SettingsState>,
    /// Provider being configured in the current opening
    /// (empty until the first prepare).
    provider_id: String,
    /// Masked API-key input; created once, never rebuilt.
    api_key_input: Entity<InputState>,
    /// Base-URL input (custom/local only); created once.
    base_url_input: Entity<InputState>,
    /// Model-id input (custom only); created once.
    model_input: Entity<InputState>,
    /// Inline validation error from the last submit attempt.
    error: Option<SharedString>,
    invoking_focus: Option<FocusHandle>,
    dialog_id: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectDialogEvent> for ConnectDialog {}

impl ConnectDialog {
    /// Create the dialog entity exactly once. The session and
    /// settings handles are the shell-owned shared entities.
    /// Field subscriptions are taken once here: edits clear the
    /// inline error (legacy parity) and Enter submits.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        session: Entity<TranslationSession>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("sk-\u{2026}")
        });
        let base_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:11434/v1"));
        let model_input = cx.new(|cx| InputState::new(window, cx).placeholder("llama-3.1-8b"));

        let mut subscriptions = Vec::with_capacity(3);
        for input in [&api_key_input, &base_url_input, &model_input] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _state, event, window, cx| match event {
                    InputEvent::Change => {
                        if this.error.is_some() {
                            this.error = None;
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.submit(window, cx);
                    }
                    _ => {}
                },
            ));
        }

        Self {
            session,
            settings,
            provider_id: String::new(),
            api_key_input,
            base_url_input,
            model_input,
            error: None,
            invoking_focus: None,
            dialog_id: None,
            _subscriptions: subscriptions,
        }
    }

    /// The shared translation-session entity this dialog writes.
    #[cfg(test)]
    pub(crate) fn session(&self) -> &Entity<TranslationSession> {
        &self.session
    }

    /// The shell-owned settings entity submits persist through.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// The provider being configured in the current opening.
    pub(crate) fn provider_id(&self) -> &str {
        &self.provider_id
    }

    /// The retained (masked) API-key input handle.
    #[cfg(test)]
    pub(crate) fn api_key_input(&self) -> &Entity<InputState> {
        &self.api_key_input
    }

    /// The retained base-URL input handle.
    #[cfg(test)]
    pub(crate) fn base_url_input(&self) -> &Entity<InputState> {
        &self.base_url_input
    }

    /// The retained model-id input handle.
    #[cfg(test)]
    pub(crate) fn model_input(&self) -> &Entity<InputState> {
        &self.model_input
    }

    /// The current inline validation error, if any.
    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether this dialog is currently open on the Root layer.
    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.dialog_id.is_some()
    }

    /// The first field to focus per opening: the API key when
    /// shown, otherwise the base URL (local providers).
    fn first_field_input(&self) -> Entity<InputState> {
        if fields_for_provider(&self.provider_id).show_api_key {
            self.api_key_input.clone()
        } else {
            self.base_url_input.clone()
        }
    }

    /// Seed the form for 'provider_id' from the persisted
    /// connection (legacy handle_connect parity: re-connecting
    /// starts from the stored key/base URL/model, blank when
    /// never connected) and clear any inline error. Called by
    /// open_for before the dialog opens, so the builder's
    /// one-time focus lands on seeded fields.
    pub(crate) fn prepare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        provider_id: &str,
    ) {
        self.provider_id = provider_id.to_string();
        self.error = None;
        let existing = self
            .settings
            .read(cx)
            .settings()
            .connections
            .get(provider_id)
            .cloned();
        let (api_key, base_url, model) = match &existing {
            Some(connection) => (
                if is_local(provider_id) {
                    String::new()
                } else {
                    connection.api_key.clone()
                },
                connection.base_url.clone().unwrap_or_default(),
                connection.model.clone().unwrap_or_default(),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        self.api_key_input
            .update(cx, |state, cx| state.set_value(api_key, window, cx));
        // The base-URL placeholder is provider-specific (legacy
        // ui/src/connect.rs:70-89: ollama 11434, vLLM 8000,
        // llama.cpp 8080, customs 11434/v1). The input is
        // created once, so reseed the placeholder per opening
        // instead of collapsing to one example.
        let base_url_placeholder = fields_for_provider(provider_id).base_url_placeholder;
        self.base_url_input.update(cx, |state, cx| {
            state.set_placeholder(base_url_placeholder, window, cx);
            state.set_value(base_url, window, cx);
        });
        self.model_input
            .update(cx, |state, cx| state.set_value(model, window, cx));
        cx.notify();
    }

    /// Persist one settings mutation through the shell-owned
    /// settings entity (write-through store). Persist failures
    /// are ignored like the legacy store writes; the in-memory
    /// session mutation that preceded the call stays the picker
    /// truth for this run (ManageModelsDialog precedent).
    fn persist_settings(
        &self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) {
        self.settings.update(cx, |state, cx| {
            let _ = state.update(mutate, cx);
        });
    }

    /// Submit the form: build the connection, let the session
    /// validate and store it, mirror it into the settings
    /// store, start the session model refresh, and close.
    /// Validation failures (ConnectError) stay inline and the
    /// dialog remains open with both stores untouched.
    /// Returns whether the submit succeeded. Also the
    /// Enter-key and Connect-button handler.
    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.provider_id.is_empty() {
            self.error = Some(SharedString::from("Choose a provider first."));
            cx.notify();
            return false;
        }
        let provider_id = self.provider_id.clone();
        let connection = build_connection(
            &provider_id,
            &self.api_key_input.read(cx).value(),
            &self.base_url_input.read(cx).value(),
            &self.model_input.read(cx).value(),
        );
        let submitted = self.session.update(cx, |session, cx| {
            session.connect(provider_id.clone(), connection.clone(), cx)
        });
        if let Err(error) = submitted {
            self.error = Some(SharedString::from(error.to_string()));
            cx.notify();
            return false;
        }
        self.error = None;
        let stored_id = provider_id.clone();
        let stored_connection = connection.clone();
        self.persist_settings(cx, move |s| {
            s.connections.insert(stored_id.clone(), stored_connection);
            s.last_provider = Some(stored_id);
        });
        // Skipped in unit tests: the deterministic GPUI test
        // scheduler polls tasks on the test thread, where
        // hyper's DNS spawn_blocking has no Tokio reactor
        // (and an entered reactor wakes the task from a
        // worker thread, which the scheduler rejects as
        // nondeterministic). The session crate's tests cover
        // refresh generation handling without a real fetch;
        // production builds always kick the refresh here.
        #[cfg(not(test))]
        self.session
            .update(cx, |session, cx| session.refresh_models(cx));
        self.api_key_input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.close(window, cx);
        cx.emit(ConnectDialogEvent::Connected(provider_id));
        true
    }

    /// Open the dialog for 'provider_id' as a nested dialog
    /// over Settings on the window's Root layer.
    ///
    /// invoking_focus is the provider-row button that invoked
    /// the dialog; when given, it is focused before opening so
    /// the Dialog layer remembers it for focus restoration,
    /// and it is also stored for close(). The form is seeded
    /// via prepare() first; the builder captures the entity
    /// handle (created before opening, per the open_dialog
    /// contract) and renders this entity as the dialog content;
    /// its first invocation moves focus to the first field and
    /// later rebuilds leave focus alone. Re-opening while
    /// already open returns the stored DialogId and refocuses
    /// the first field (the modal layer blocks other rows, so
    /// a re-prepare for a different provider cannot race from
    /// the tab while open).
    pub(crate) fn open_for(
        dialog: &Entity<Self>,
        invoking_focus: Option<FocusHandle>,
        provider_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        let provider_id = provider_id.to_string();
        dialog.update(cx, |this, cx| {
            this.prepare(window, cx, &provider_id);
        });
        Self::open(dialog, invoking_focus, window, cx)
    }

    /// Open the already-prepared dialog (see open_for).
    pub(crate) fn open(
        dialog: &Entity<Self>,
        invoking_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        if let Some(id) = dialog.read(cx).dialog_id {
            let first_field = dialog.read(cx).first_field_input();
            first_field.read(cx).focus_handle(cx).focus(window, cx);
            return id;
        }
        dialog.update(cx, |this, cx| {
            this.invoking_focus = invoking_focus.clone();
            cx.notify();
        });
        if let Some(handle) = &invoking_focus {
            handle.focus(window, cx);
        }
        let title = SharedString::from(provider_name(dialog.read(cx).provider_id()));
        let first_field = dialog.read(cx).first_field_input();
        let dialog_for_builder = dialog.clone();
        let dialog_for_cancel = dialog.clone();
        let initial_focus = Cell::new(true);
        let id = window.open_dialog(cx, move |dlg, window, cx| {
            if initial_focus.replace(false) {
                first_field.read(cx).focus_handle(cx).focus(window, cx);
            }
            let for_cancel = dialog_for_cancel.clone();
            dlg.title(title.clone())
                .w(CONNECT_DIALOG_WIDTH)
                .h(CONNECT_DIALOG_HEIGHT)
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
        cx.emit(ConnectDialogEvent::Closed);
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
            cx.emit(ConnectDialogEvent::Closed);
        }
    }
}

impl Render for ConnectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(ConnectDialogContent {
                provider_id: SharedString::from(self.provider_id.clone()),
                api_key_input: self.api_key_input.clone(),
                base_url_input: self.base_url_input.clone(),
                model_input: self.model_input.clone(),
                error: self.error.clone(),
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| CONNECT_CANCEL_SELECTOR.to_string())
                            .child(
                                Button::new(CONNECT_CANCEL_SELECTOR)
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.close(window, cx);
                                    })),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .debug_selector(|| CONNECT_SUBMIT_SELECTOR.to_string())
                            .child(
                                Button::new(CONNECT_SUBMIT_SELECTOR)
                                    .primary()
                                    .label("Connect")
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.submit(window, cx);
                                    })),
                            ),
                    ),
            )
    }
}

/// The connect form's field body as a value-like element over
/// caller-owned InputStates (the #118 onboarding reuse seam):
/// renders the API-key (masked), base-URL, and model fields
/// that apply to 'provider_id', the local-endpoint hint, and
/// the inline error. Owns no retained state; the caller keeps
/// the inputs, seeding, validation/submit, and buttons.
#[derive(IntoElement)]
pub(crate) struct ConnectDialogContent {
    /// Provider being configured (drives field visibility).
    pub(crate) provider_id: SharedString,
    /// Masked API-key input (shared with the dialog entity).
    pub(crate) api_key_input: Entity<InputState>,
    /// Base-URL input.
    pub(crate) base_url_input: Entity<InputState>,
    /// Model-id input.
    pub(crate) model_input: Entity<InputState>,
    /// Inline validation error to show under the fields.
    pub(crate) error: Option<SharedString>,
}

impl RenderOnce for ConnectDialogContent {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fields = fields_for_provider(&self.provider_id);
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let mut body = div().flex().flex_col().gap_3();
        if fields.show_api_key {
            body = body
                .child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child("API key"),
                )
                .child(
                    Input::new(&self.api_key_input)
                        .content_type(InputContentType::Password)
                        .mask_toggle(),
                );
        }
        if fields.show_base_url {
            // The example lives inside the input as its
            // provider-specific placeholder (legacy text_input
            // parity); no extra helper line under the field.
            body = body
                .child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child("Base URL"),
                )
                .child(Input::new(&self.base_url_input));
            if is_local(&self.provider_id) {
                body = body.child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child("Models are loaded automatically from this address."),
                );
            }
        }
        if fields.show_model {
            body = body
                .child(div().text_size(TEXT_LABEL).text_color(muted).child("Model"))
                .child(Input::new(&self.model_input));
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(danger)
                    .debug_selector(|| "connect-dialog-error".to_string())
                    .child(error.clone()),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};

    use easyscanlate_settings::Connection;

    use super::*;

    fn connected_settings() -> easyscanlate_settings::Settings {
        let mut settings = easyscanlate_settings::Settings::default();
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

    /// Mount the dialog standalone (no Root layer needed for
    /// the seed/submit tests: submit with no open dialog layer
    /// is a safe no-op close) with fresh session/settings
    /// entities built from the same explicit settings value.
    fn mount_dialog(
        cx: &mut TestAppContext,
        settings: easyscanlate_settings::Settings,
    ) -> (
        Entity<ConnectDialog>,
        Entity<TranslationSession>,
        Entity<SettingsState>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let for_session = settings.clone();
        let for_settings = settings.clone();
        let (dialog, vcx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|_| TranslationSession::from_settings(&for_session));
            let settings = cx.new(|_| SettingsState::new(for_settings.clone()));
            ConnectDialog::new(window, cx, session, settings)
        });
        let (session, settings) = dialog.read_with(vcx, |dialog, _cx| {
            (dialog.session().clone(), dialog.settings().clone())
        });
        (dialog, session, settings, vcx)
    }

    fn prepare(vcx: &mut VisualTestContext, dialog: &Entity<ConnectDialog>, provider: &str) {
        let provider = provider.to_string();
        vcx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| dialog.prepare(window, cx, &provider));
        });
    }

    fn set_field(vcx: &mut VisualTestContext, input: &Entity<InputState>, value: &str) {
        let value = value.to_string();
        vcx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn submit(vcx: &mut VisualTestContext, dialog: &Entity<ConnectDialog>) -> bool {
        vcx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.submit(window, cx)))
    }

    fn input_value(vcx: &VisualTestContext, input: &Entity<InputState>) -> String {
        input.read_with(vcx, |state, _cx| state.value().to_string())
    }

    fn input_placeholder(vcx: &VisualTestContext, input: &Entity<InputState>) -> String {
        input.read_with(vcx, |state, _cx| {
            state.presentation().placeholder().to_string()
        })
    }

    #[test]
    fn fields_match_legacy_visibility_and_placeholders() {
        let cloud = fields_for_provider("deepseek");
        assert!(cloud.show_api_key);
        assert!(!cloud.show_base_url);
        assert!(!cloud.show_model);

        let custom = fields_for_provider(CUSTOM_OPENAI_ID);
        assert!(custom.show_api_key);
        assert!(custom.show_base_url);
        assert!(custom.show_model);
        assert_eq!(custom.base_url_placeholder, "http://localhost:11434/v1");

        let ollama = fields_for_provider("ollama");
        assert!(!ollama.show_api_key);
        assert!(ollama.show_base_url);
        assert!(!ollama.show_model);
        assert_eq!(ollama.base_url_placeholder, "http://localhost:11434");

        assert_eq!(
            fields_for_provider("vllm").base_url_placeholder,
            "http://localhost:8000/v1"
        );
        assert_eq!(
            fields_for_provider("llama cpp").base_url_placeholder,
            "http://localhost:8080/v1"
        );
        // Custom slot ids are the pure crate's ids.
        assert_eq!(CUSTOM_PROVIDER_IDS, ["custom-openai", "custom-anthropic"]);
        assert!(is_custom(CUSTOM_OPENAI_ID) && is_custom(CUSTOM_ANTHROPIC_ID));
    }

    #[test]
    fn build_connection_trims_and_shapes_per_kind() {
        let cloud = build_connection("deepseek", "  sk-1  ", "https://ignored", "m");
        assert_eq!(cloud.api_key, "sk-1");
        assert_eq!(cloud.base_url, None);
        assert_eq!(cloud.model, None);

        let local = build_connection("ollama", "ignored", "  http://x  ", "m");
        assert_eq!(local.api_key, "ollama");
        assert_eq!(local.base_url.as_deref(), Some("http://x"));
        assert_eq!(local.model, None);

        let custom = build_connection(CUSTOM_OPENAI_ID, " sk-c ", " http://y ", " llm ");
        assert_eq!(custom.api_key, "sk-c");
        assert_eq!(custom.base_url.as_deref(), Some("http://y"));
        assert_eq!(custom.model.as_deref(), Some("llm"));
    }

    /// Acceptance: a blank cloud key fails validation inline
    /// (the pure validate_connection_for message via the
    /// session) and writes nothing to either store.
    #[gpui_kit::test]
    fn blank_key_submit_shows_inline_error_and_writes_nothing(cx: &mut TestAppContext) {
        let (dialog, session, settings, vcx) =
            mount_dialog(cx, easyscanlate_settings::Settings::default());
        prepare(vcx, &dialog, "deepseek");
        let api_key = dialog.read_with(vcx, |d, _cx| d.api_key_input().clone());
        set_field(vcx, &api_key, "   ");

        assert!(!submit(vcx, &dialog));
        let error = dialog.read_with(vcx, |d, _cx| d.error().cloned());
        assert_eq!(error.as_deref(), Some("Enter an API key."));
        assert!(!session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        let (connections, revision) = settings.read_with(vcx, |s, _cx| {
            (s.settings().connections.clone(), s.revision())
        });
        assert!(connections.is_empty(), "failed validation persists nothing");
        assert_eq!(revision, 0);
    }

    /// Acceptance: a valid submit connects through the shared
    /// session, mirrors the trimmed connection + last provider
    /// into settings exactly once, and clears the retained key.
    #[gpui_kit::test]
    fn valid_submit_connects_persists_and_clears_key(cx: &mut TestAppContext) {
        let (dialog, session, settings, vcx) =
            mount_dialog(cx, easyscanlate_settings::Settings::default());
        prepare(vcx, &dialog, "deepseek");
        let api_key = dialog.read_with(vcx, |d, _cx| d.api_key_input().clone());
        set_field(vcx, &api_key, "  sk-live-9876  ");

        assert!(submit(vcx, &dialog));
        assert!(session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        assert_eq!(
            session
                .read_with(vcx, |s, _cx| s.selected_id().to_string())
                .as_str(),
            "deepseek"
        );
        let (stored, last_provider, revision) = settings.read_with(vcx, |s, _cx| {
            (
                s.settings().connections.clone(),
                s.settings().last_provider.clone(),
                s.revision(),
            )
        });
        assert_eq!(revision, 1, "one persisted settings write");
        assert_eq!(last_provider.as_deref(), Some("deepseek"));
        let connection = stored.get("deepseek").expect("connection persisted");
        assert_eq!(connection.api_key, "sk-live-9876");
        assert_eq!(connection.base_url, None);
        assert_eq!(connection.model, None);
        assert_eq!(
            input_value(vcx, &api_key),
            "",
            "the retained key field is cleared after submit"
        );
        assert!(dialog.read_with(vcx, |d, _cx| d.error().is_none()));
    }

    /// Custom endpoints validate base URL before model, in
    /// order, inline; a complete form stores all three fields.
    #[gpui_kit::test]
    fn custom_submit_validates_base_then_model_inline(cx: &mut TestAppContext) {
        let (dialog, session, settings, vcx) =
            mount_dialog(cx, easyscanlate_settings::Settings::default());
        prepare(vcx, &dialog, CUSTOM_OPENAI_ID);
        let api_key = dialog.read_with(vcx, |d, _cx| d.api_key_input().clone());
        let base_url = dialog.read_with(vcx, |d, _cx| d.base_url_input().clone());
        let model = dialog.read_with(vcx, |d, _cx| d.model_input().clone());
        set_field(vcx, &api_key, "sk-c");

        assert!(!submit(vcx, &dialog));
        assert_eq!(
            dialog
                .read_with(vcx, |d, _cx| d.error().map(|e| e.to_string()))
                .as_deref(),
            Some("Enter a base URL.")
        );
        set_field(vcx, &base_url, " http://localhost:11434/v1 ");
        assert!(!submit(vcx, &dialog));
        assert_eq!(
            dialog
                .read_with(vcx, |d, _cx| d.error().map(|e| e.to_string()))
                .as_deref(),
            Some("Enter a model id.")
        );
        set_field(vcx, &model, " llama-3.1-8b ");
        assert!(submit(vcx, &dialog));

        assert!(session.read_with(vcx, |s, _cx| s.has_connection(CUSTOM_OPENAI_ID)));
        let stored = settings.read_with(vcx, |s, _cx| {
            s.settings().connections.get(CUSTOM_OPENAI_ID).cloned()
        });
        let stored = stored.expect("custom connection persisted");
        assert_eq!(stored.api_key, "sk-c");
        assert_eq!(
            stored.base_url.as_deref(),
            Some("http://localhost:11434/v1")
        );
        assert_eq!(stored.model.as_deref(), Some("llama-3.1-8b"));
    }

    /// Local providers need only a base URL; the persisted
    /// api_key is the provider id itself.
    #[gpui_kit::test]
    fn local_submit_needs_base_url_and_stores_id_key(cx: &mut TestAppContext) {
        let (dialog, session, settings, vcx) =
            mount_dialog(cx, easyscanlate_settings::Settings::default());
        prepare(vcx, &dialog, "ollama");
        assert!(!submit(vcx, &dialog));
        assert_eq!(
            dialog
                .read_with(vcx, |d, _cx| d.error().map(|e| e.to_string()))
                .as_deref(),
            Some("Enter a base URL.")
        );
        let base_url = dialog.read_with(vcx, |d, _cx| d.base_url_input().clone());
        set_field(vcx, &base_url, " http://localhost:11434 ");
        assert!(submit(vcx, &dialog));
        assert!(session.read_with(vcx, |s, _cx| s.has_connection("ollama")));
        let stored = settings.read_with(vcx, |s, _cx| {
            s.settings().connections.get("ollama").cloned()
        });
        let stored = stored.expect("local connection persisted");
        assert_eq!(stored.api_key, "ollama");
        assert_eq!(stored.base_url.as_deref(), Some("http://localhost:11434"));
        assert_eq!(stored.model, None);
    }

    /// prepare() seeds from the persisted connection for
    /// re-connect and blanks for a fresh provider.
    #[gpui_kit::test]
    fn prepare_reseeds_existing_connection(cx: &mut TestAppContext) {
        let (dialog, _session, _settings, vcx) = mount_dialog(cx, connected_settings());
        let api_key = dialog.read_with(vcx, |d, _cx| d.api_key_input().clone());
        prepare(vcx, &dialog, "deepseek");
        assert_eq!(input_value(vcx, &api_key), "sk-old-1234");
        assert_eq!(
            dialog
                .read_with(vcx, |d, _cx| d.provider_id().to_string())
                .as_str(),
            "deepseek"
        );
        prepare(vcx, &dialog, "openai");
        assert_eq!(input_value(vcx, &api_key), "");
    }

    /// ST-19: the base-URL field shows the provider's own
    /// example (legacy connect modal), not one 11434 value for
    /// every endpoint; it is reseeded per opening because the
    /// retained input is created once.
    #[gpui_kit::test]
    fn prepare_sets_provider_specific_base_url_placeholder(cx: &mut TestAppContext) {
        let (dialog, _session, _settings, vcx) =
            mount_dialog(cx, easyscanlate_settings::Settings::default());
        let base_url = dialog.read_with(vcx, |d, _cx| d.base_url_input().clone());

        let cases = [
            ("ollama", "http://localhost:11434"),
            ("vllm", "http://localhost:8000/v1"),
            ("llama cpp", "http://localhost:8080/v1"),
            (CUSTOM_OPENAI_ID, "http://localhost:11434/v1"),
            (CUSTOM_ANTHROPIC_ID, "http://localhost:11434/v1"),
        ];
        for (provider, expected) in cases {
            prepare(vcx, &dialog, provider);
            assert_eq!(
                input_placeholder(vcx, &base_url),
                expected,
                "{provider} keeps its own base-URL example"
            );
        }
    }
}
