//! Shared connect-form body and connection status wording.
//!
//! Moved here (#165) because both Settings' Connect dialog and the onboarding translation step
//! render the same field body, and both need the same masked status wording; keeping it in
//! settings-ui forced onboarding to depend on the whole settings screen.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputContentType, InputState};
use gpui_kit::{
    App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, Window, div,
};
use easyscanlate_settings::Connection;

use crate::{catalog_provider, is_custom, is_local};
use easyscanlate_app_kit::theme::{TEXT_LABEL, TEXT_SMALL};

/// The custom OpenAI-compatible connection slot id (mirrors
/// easyscanlate_translation::CUSTOM_OPENAI; the app crate does not depend on the pure translation
/// crate directly, and the session crate re-exports only the catalog helpers listed in its lib.rs
/// -- the id is pinned by the session connect tests and by the custom-row tests here).
pub const CUSTOM_OPENAI_ID: &str = "custom-openai";

/// The custom Anthropic-compatible connection slot id (see CUSTOM_OPENAI_ID).
pub const CUSTOM_ANTHROPIC_ID: &str = "custom-anthropic";

/// Both custom connection slot ids, in legacy tab order.
pub const CUSTOM_PROVIDER_IDS: [&str; 2] = [CUSTOM_OPENAI_ID, CUSTOM_ANTHROPIC_ID];

/// Local endpoint placeholders (legacy connect modal wording, keyed by the local provider ids).
fn local_base_url_placeholder(provider_id: &str) -> &'static str {
    match provider_id {
        "ollama" => "http://localhost:11434",
        "vllm" => "http://localhost:8000/v1",
        "llama cpp" => "http://localhost:8080/v1",
        _ => "http://localhost:11434",
    }
}

/// Which fields the connect form shows for one provider, plus the base-URL placeholder example
/// (legacy ui/src/connect.rs parity). Pure: derived only from the provider id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderFields {
    /// Cloud and custom providers collect an API key; local providers do not.
    pub show_api_key: bool,
    /// Custom endpoints and local providers collect a base URL.
    pub show_base_url: bool,
    /// Only custom endpoints collect a model id (local models are discovered from the endpoint).
    pub show_model: bool,
    /// Example base URL shown under the field while it is empty (legacy placeholder text per
    /// provider kind).
    pub base_url_placeholder: &'static str,
}

/// Field visibility for 'provider_id': local providers show only the base URL, customs show all
/// three fields, and every other provider shows only the API key.
pub fn fields_for_provider(provider_id: &str) -> ProviderFields {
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

/// Build the stored connection from the raw dialog field text (legacy handle_connect_modal_submit
/// parity): values are trimmed; a local provider's api_key is its own id; base URL is stored only
/// for custom/local providers and the model only for customs. Pure validation stays with
/// TranslationSession::connect (the pure translation::validate_connection_for rules); this fn only
/// shapes the payload.
pub fn build_connection(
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

/// The connect form's field body as a value-like element over caller-owned InputStates (the #118
/// onboarding reuse seam): renders the API-key (masked), base-URL, and model fields that apply to
/// 'provider_id', the local-endpoint hint, and the inline error. Owns no retained state; the caller
/// keeps the inputs, seeding, validation/submit, and buttons.
#[derive(IntoElement)]
pub struct ConnectDialogContent {
    /// Provider being configured (drives field visibility).
    pub provider_id: SharedString,
    /// Masked API-key input (shared with the dialog entity).
    pub api_key_input: Entity<InputState>,
    /// Base-URL input.
    pub base_url_input: Entity<InputState>,
    /// Model-id input.
    pub model_input: Entity<InputState>,
    /// Inline validation error to show under the fields.
    pub error: Option<SharedString>,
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


/// The provider row's "not connected" label (legacy wording).
pub const NOT_CONNECTED: &str = "Not connected";

/// The last-four style mask for status lines (legacy mask_key parity, char-safe): long keys show
/// their first six and last four characters around an ellipsis, shorter keys show a fixed bullet
/// mask. Never returns the full key.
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

/// Legacy status wording for one provider row: "Not connected", "Connected \u{00B7} {masked key}"
/// for cloud/custom, or "Connected \u{00B7} Local [\u{00B7} {base URL}]" for local providers
/// (falling back to the catalog endpoint).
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

