//! Onboarding step bodies (issue #118, plan section 8.5):
//! welcome, preferences, models, translation, and done,
//! rendered as helpers on `OnboardingView` (shell/commands.rs
//! precedent for splitting an entity's impl across files).
//!
//! The translation step reuses the Settings Connect dialog's
//! field body (`ConnectDialogContent`) over the wizard's own
//! retained inputs, and its pure `build_connection` payload
//! builder for submit (mod.rs) - the #115 reuse seam. Row
//! partitioning and status wording mirror the legacy wizard
//! and the Translation settings tab: Connected, Recommended
//! (deduped against connections), then Available. Status text
//! never shows a full API key (the tab's masked-key helper).
//!
//! Every dynamic control carries a stable debug selector
//! derived from the provider/model id, and row buttons track
//! the focus handles created once in `OnboardingView::new`.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App, Context, Hsla, InteractiveElement, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, px,
};

use easyscanlate_translation_session::{
    RECOMMENDED, SUPPORTED_PROVIDERS, catalog_provider, provider_name,
};

use crate::features::settings_ui::connect::{CUSTOM_PROVIDER_IDS, ConnectDialogContent};
use crate::features::settings_ui::tabs::translation::connection_status;

use super::OnboardingView;
use super::downloads::DownloadStatus;
use super::state::{AutoPreference, MAX_FONT_SIZE, MIN_FONT_SIZE, OnboardingStep};

/// Debug selector / element id of the inline Connect submit.
pub(crate) const CONNECT_SUBMIT_SELECTOR: &str = "onboarding-connect-submit";
/// Debug selector / element id of the inline Connect cancel.
pub(crate) const CONNECT_CANCEL_SELECTOR: &str = "onboarding-connect-cancel";
/// Debug selector of the Download-all button.
pub(crate) const DOWNLOAD_ALL_SELECTOR: &str = "onboarding-download-all";

/// Stable selector for one model's Retry button.
pub(crate) fn download_retry_selector(id: &str) -> String {
    format!("onboarding-download-retry:{id}")
}

/// Stable selector for one model's Cancel button.
pub(crate) fn download_cancel_selector(id: &str) -> String {
    format!("onboarding-download-cancel:{id}")
}

/// Stable selector for an Available row's Connect button.
pub(crate) fn provider_connect_selector(id: &str) -> String {
    format!("onboarding-connect:{id}")
}

/// Stable selector for a Connected row's Reconnect button.
pub(crate) fn provider_reconnect_selector(id: &str) -> String {
    format!("onboarding-reconnect:{id}")
}

/// Stable selector for a Recommended row's Docs button.
pub(crate) fn provider_docs_selector(id: &str) -> String {
    format!("onboarding-docs:{id}")
}

/// One legacy Lucide icon at the Iced wizard size/color. The
/// complete catalog is registered through `AllAssets` (bootstrap).
fn step_icon(icon: IconName, size: f32, color: Hsla) -> gpui_kit::Div {
    div()
        .flex_shrink_0()
        .child(Icon::new(icon).with_size(px(size)).text_color(color))
}

/// Provider ids partitioned for the translation step, in
/// legacy order. Pure: connected ids are tested against the
/// catalog order (SUPPORTED_PROVIDERS, then the custom slots),
/// recommended ids (RECOMMENDED order) exclude connected
/// providers, and available ids are the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderPartition {
    /// Connected provider ids.
    pub(crate) connected: Vec<String>,
    /// Recommended provider ids not yet connected.
    pub(crate) recommended: Vec<String>,
    /// Available provider ids (not connected, not recommended).
    pub(crate) available: Vec<String>,
}

/// Partition 'connected_ids' into the three step sections.
pub(crate) fn partition_providers(connected_ids: &[String]) -> ProviderPartition {
    let is_connected = |id: &str| connected_ids.iter().any(|connected| connected == id);
    let recommended_ids: Vec<String> = RECOMMENDED
        .iter()
        .map(|info| info.id.to_string())
        .collect();

    let mut connected = Vec::new();
    let mut available = Vec::new();
    for provider in SUPPORTED_PROVIDERS.iter() {
        if is_connected(&provider.id) {
            connected.push(provider.id.clone());
        } else if !recommended_ids.iter().any(|id| id == &provider.id) {
            available.push(provider.id.clone());
        }
    }
    for id in CUSTOM_PROVIDER_IDS {
        if is_connected(id) {
            connected.push(id.to_string());
        } else {
            available.push(id.to_string());
        }
    }
    let recommended = recommended_ids
        .into_iter()
        .filter(|id| !is_connected(id) && catalog_provider(id).is_some())
        .collect();
    ProviderPartition {
        connected,
        recommended,
        available,
    }
}

/// One prepared provider row for the current render.
struct ProviderRow {
    id: String,
    name: String,
    status: String,
    connected: bool,
}

impl OnboardingView {
    /// Dispatch to the current step body.
    pub(super) fn render_step_content(
        &mut self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.step {
            OnboardingStep::Welcome => self.render_welcome_step(cx).into_any_element(),
            OnboardingStep::Preferences => self.render_preferences_step(cx).into_any_element(),
            OnboardingStep::Models => self.render_models_step(cx).into_any_element(),
            OnboardingStep::Translation => self.render_translation_step(cx).into_any_element(),
            OnboardingStep::Done => self.render_done_step(cx).into_any_element(),
        }
    }

    /// Welcome step: what setup covers, in legacy order.
    fn render_welcome_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                step_icon(IconName::Sparkles, 28., cx.theme().primary)
                    .debug_selector(|| "onboarding-welcome-icon".to_string()),
            )
            .child(div().text_xl().child("Welcome to EasyScanlate"))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("EasyScanlate \u{2014} manga / manhwa OCR, translation and inpainting."),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                step_icon(IconName::Download, 14., cx.theme().primary)
                                    .debug_selector(|| "onboarding-welcome-download-icon".to_string()),
                            )
                            .child(div().text_sm().child(
                                "Downloads required models (OCR, styling, segmentation, inpainting)",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(step_icon(IconName::Palette, 14., cx.theme().primary))
                            .child(
                                div()
                                    .text_sm()
                                    .child("Pick appearance & automation preferences"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(step_icon(IconName::Languages, 14., cx.theme().primary))
                            .child(div().text_sm().child(
                                "Connect a translation service (optional \u{2014} you can skip this)",
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Required models are needed for full features \u{2014} setup stays on the models step until every download finishes."),
            )
    }

    /// Preferences step: appearance card plus automation
    /// switches, writing live through the settings entity
    /// (legacy onboarding parity; every value re-reads from
    /// the entity per render, no local copies).
    fn render_preferences_step(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let (is_dark, font_size, auto_style, auto_sfx, auto_inpaint) = {
            let settings = self.settings.read(cx).settings();
            (
                settings.aurora_is_dark,
                settings.ui_font_size,
                settings.auto_style_detect,
                settings.auto_sfx_filter,
                settings.auto_inpaint,
            )
        };
        let auto_values = [auto_style, auto_sfx, auto_inpaint];

        let appearance = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        step_icon(IconName::Palette, 14., primary)
                            .debug_selector(|| "onboarding-appearance-icon".to_string()),
                    )
                    .child(div().text_base().child("Appearance")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(80.)).text_sm().child("Theme"))
                    .child(
                        div()
                            .debug_selector(|| "onboarding-theme-toggle".to_string())
                            .child(
                                Button::new("onboarding-theme-toggle")
                                    .label(if is_dark { "Dark" } else { "Light" })
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.toggle_theme(cx);
                                    })),
                            ),
                    )
                    .child(div().w(px(80.)).text_sm().child("Font size"))
                    .child(
                        div()
                            .debug_selector(|| "onboarding-font-dec".to_string())
                            .child(
                                Button::new("onboarding-font-dec")
                                    .label("-")
                                    .disabled(font_size <= MIN_FONT_SIZE)
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.adjust_font_size(false, cx);
                                    })),
                            ),
                    )
                    .child(div().text_sm().child(font_size.to_string()))
                    .child(
                        div()
                            .debug_selector(|| "onboarding-font-inc".to_string())
                            .child(
                                Button::new("onboarding-font-inc")
                                    .label("+")
                                    .disabled(font_size >= MAX_FONT_SIZE)
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.adjust_font_size(true, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Changes apply instantly \u{2014} you can fine-tune everything later in Settings."),
            );

        let mut automation = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        step_icon(IconName::Sparkles, 14., primary)
                            .debug_selector(|| "onboarding-automation-icon".to_string()),
                    )
                    .child(div().text_base().child("Automation")),
            );
        for (preference, value) in AutoPreference::ALL.into_iter().zip(auto_values.iter()) {
            let selector = preference.selector();
            automation = automation.child(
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
                            .child(div().text_sm().child(preference.label()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(preference.helper()),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || selector.to_string())
                            .child(
                                Switch::new(selector)
                                    .checked(*value)
                                    .accessibility_label(preference.label())
                                    .on_change(cx.listener(move |this, checked, _window, cx| {
                                        this.set_auto_preference(preference, *checked, cx);
                                    })),
                            ),
                    ),
            );
        }
        automation = automation.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("You can change these anytime in Settings."),
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(appearance)
            .child(automation)
    }

    /// Models step: overall progress, one Progress row per
    /// mandatory model with retry/cancel, and Download all.
    fn render_models_step(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let danger = cx.theme().danger;
        let overall = self.downloads.overall_progress();
        let all_done = self.downloads.is_all_done();
        let has_failure = self.downloads.has_failure();
        let any_downloading = self.downloads.is_any_downloading();
        let startable = self
            .downloads
            .rows()
            .iter()
            .any(|row| !matches!(row.status, DownloadStatus::Done | DownloadStatus::Downloading { .. }));

        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_base().child("Download models"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("All models are required. Interrupted downloads pick up where they left off."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "Overall {}%",
                                (overall * 100.0).round() as u32
                            ))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Progress::new("onboarding-overall-progress")
                                    .value(overall * 100.0),
                            ),
                    ),
            );

        for row in self.downloads.rows().to_vec() {
            let status_label = row.status.label();
            let is_failed = matches!(row.status, DownloadStatus::Failed(_));
            let mut actions = div().flex().items_center().gap_2();
            if row.status.is_downloading() {
                let selector = download_cancel_selector(&row.id);
                let button_id = selector.clone();
                let model_id = row.id.clone();
                let mut cancel = Button::new(button_id).label("Cancel");
                if let Some(handle) = self.focus_handles.get(&selector) {
                    cancel = cancel.track_focus(handle);
                }
                actions = actions.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .child(
                            cancel.on_click(cx.listener(move |this, _event, _window, cx| {
                                this.cancel_download(&model_id, cx);
                            })),
                        ),
                );
            } else if matches!(
                row.status,
                DownloadStatus::Failed(_) | DownloadStatus::Cancelled
            ) {
                let selector = download_retry_selector(&row.id);
                let button_id = selector.clone();
                let model_id = row.id.clone();
                let mut retry = Button::new(button_id).label("Retry");
                if let Some(handle) = self.focus_handles.get(&selector) {
                    retry = retry.track_focus(handle);
                }
                actions = actions.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .child(
                            retry.on_click(cx.listener(move |this, _event, _window, cx| {
                                this.start_download(&model_id, cx);
                            })),
                        ),
                );
            }
            let row_debug_id = row.id.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .debug_selector(move || format!("onboarding-model-row:{row_debug_id}"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(110.)).text_sm().child(row.id.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(row.description.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if is_failed { danger } else { muted })
                                    .child(status_label),
                            )
                            .child(actions),
                    )
                    .child(
                        Progress::new(format!("onboarding-model-progress:{}", row.id))
                            .value(row.status.fraction() * 100.0),
                    ),
            );
        }

        let footer = if all_done {
            div()
                .flex()
                .items_center()
                .gap_2()
                .debug_selector(|| "onboarding-models-ready".to_string())
                .child(
                    step_icon(IconName::Check, 14., primary)
                        .debug_selector(|| "onboarding-models-ready-icon".to_string()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(primary)
                        .child("All models ready"),
                )
        } else {
            let label = if has_failure {
                "Retry failed downloads"
            } else {
                "Download all models"
            };
            let mut button = Button::new(DOWNLOAD_ALL_SELECTOR)
                .primary()
                .icon(IconName::Download)
                .label(label)
                .disabled(!startable);
            if let Some(handle) = self.focus_handles.get(DOWNLOAD_ALL_SELECTOR) {
                button = button.track_focus(handle);
            }
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .debug_selector(|| DOWNLOAD_ALL_SELECTOR.to_string())
                        .child(
                            button.on_click(cx.listener(|this, _event, _window, cx| {
                                this.download_all(cx);
                            })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .child(if any_downloading {
                            step_icon(IconName::RefreshCw, 14., primary)
                        } else {
                            div()
                        })
                        .child(if any_downloading {
                            "Downloading\u{2026} progress is saved if a download stops"
                        } else {
                            ""
                        }),
                )
        };
        body.child(footer)
    }

    /// The inline connect form for the currently selected
    /// provider: the shared ConnectDialogContent over the
    /// wizard's retained inputs, plus Cancel/Connect buttons.
    fn render_connect_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let provider_id = self.connect_provider.clone()?;
        let form = div()
            .flex()
            .flex_col()
            .gap_3()
            .debug_selector(|| "onboarding-connect-form".to_string())
            .child(ConnectDialogContent {
                provider_id: SharedString::from(provider_id.clone()),
                api_key_input: self.api_key_input.clone(),
                base_url_input: self.base_url_input.clone(),
                model_input: self.model_input.clone(),
                error: self.connect_error.clone(),
            })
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
                                        this.cancel_connect(window, cx);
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
                                        this.submit_connect(window, cx);
                                    })),
                            ),
                    ),
            );
        Some(form.into_any_element())
    }

    /// One provider row (connected/available sections) with
    /// its inline form appended when selected.
    fn render_provider_row(
        &self,
        row: &ProviderRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let selector = if row.connected {
            provider_reconnect_selector(&row.id)
        } else {
            provider_connect_selector(&row.id)
        };
        let label = if row.connected { "Reconnect\u{2026}" } else { "Connect" };
        let button_id = selector.clone();
        let provider_id = row.id.clone();
        let mut button = Button::new(button_id).label(label);
        if let Some(handle) = self.focus_handles.get(&selector) {
            button = button.track_focus(handle);
        }
        let info = div()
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
                    .child(div().text_sm().child(row.name.clone()))
                    .child(div().text_xs().text_color(muted).child(row.status.clone())),
            )
            .child(
                div()
                    .debug_selector(move || selector.clone())
                    .child(
                        button.on_click(cx.listener(move |this, _event, window, cx| {
                            this.select_provider(&provider_id, window, cx);
                        })),
                    ),
            );
        let mut column = div().flex().flex_col().gap_2().child(info);
        if self.connect_provider.as_deref() == Some(row.id.as_str())
            && let Some(form) = self.render_connect_form(cx)
        {
            column = column.child(form);
        }
        column
    }

    /// Translation step: Connected / Recommended / Available
    /// sections with the inline connect form (legacy wizard
    /// parity; the step itself is skippable via the nav row).
    fn render_translation_step(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let (partition, connections) = {
            let session = self.session.read(cx);
            let partition = partition_providers(session.connected_ids());
            let connections = self
                .settings
                .read(cx)
                .settings()
                .connections
                .clone();
            (partition, connections)
        };
        let build_row = |id: &str| ProviderRow {
            id: id.to_string(),
            name: provider_name(id).to_string(),
            status: connection_status(id, connections.get(id)),
            connected: connections.contains_key(id),
        };
        let connected_rows: Vec<ProviderRow> = partition
            .connected
            .iter()
            .map(|id| build_row(id))
            .collect();
        let available_rows: Vec<ProviderRow> = partition
            .available
            .iter()
            .map(|id| build_row(id))
            .collect();

        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_base().child("Translation Service"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Connect a translation service to machine-translate your text \u{2014} optional, and you can skip it. You can also connect later from Settings \u{2192} Translation."),
                    ),
            )
            .child(section_heading(
                "Connected",
                format!("{} connected", connected_rows.len()),
                IconName::PlugZap,
                primary,
                "onboarding-connected-icon",
                cx,
            ));
        if connected_rows.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Nothing connected yet \u{2014} pick a provider below."),
            );
        } else {
            for row in &connected_rows {
                body = body.child(self.render_provider_row(row, cx));
            }
        }

        if !partition.recommended.is_empty() {
            body = body.child(section_heading(
                "Recommended",
                format!("{} recommended", partition.recommended.len()),
                IconName::Star,
                primary,
                "onboarding-recommended-icon",
                cx,
            ));
            for id in &partition.recommended {
                let Some(info) = RECOMMENDED.iter().find(|info| info.id == id.as_str()) else {
                    continue;
                };
                let Some(provider) = catalog_provider(id) else {
                    continue;
                };
                let docs_url = info.docs_url;
                let docs_selector = provider_docs_selector(id);
                let docs_button_id = docs_selector.clone();
                let selector = provider_connect_selector(id);
                let button_id = selector.clone();
                let provider_id = id.clone();
                let mut connect = Button::new(button_id).label("Connect");
                if let Some(handle) = self.focus_handles.get(&selector) {
                    connect = connect.track_focus(handle);
                }
                let mut row_column = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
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
                                    .child(div().text_sm().child(provider.name.clone()))
                                    .child(div().text_xs().text_color(muted).child(info.description))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(
                                                step_icon(IconName::Info, 12., muted).debug_selector(
                                                    || "onboarding-not-connected-info".to_string(),
                                                ),
                                            )
                                            .child("Not connected yet"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .debug_selector(move || docs_selector.clone())
                                            .child(
                                                Button::new(docs_button_id)
                                                    .ghost()
                                                    .label("Docs")
                                                    .on_click(cx.listener(
                                                        move |_this, _event, _window, _cx| {
                                                            let _ = open::that(docs_url);
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .debug_selector(move || selector.clone())
                                            .child(
                                                connect.on_click(cx.listener(
                                                    move |this, _event, window, cx| {
                                                        this.select_provider(
                                                            &provider_id, window, cx,
                                                        );
                                                    },
                                                )),
                                            ),
                                    ),
                            ),
                    );
                if self.connect_provider.as_deref() == Some(id.as_str())
                    && let Some(form) = self.render_connect_form(cx)
                {
                    row_column = row_column.child(form);
                }
                body = body.child(row_column);
            }
        }

        body = body.child(section_heading(
            "Available",
            format!("{} available", available_rows.len()),
            IconName::Globe,
            muted,
            "onboarding-available-icon",
            cx,
        ));
        if available_rows.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("You\u{2019}ve connected every available provider."),
            );
        } else {
            for row in &available_rows {
                body = body.child(self.render_provider_row(row, cx));
            }
        }

        body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().child("Tip"))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Cloud providers need an API key. Local providers (Ollama, vLLM) only need a Base URL \u{2014} for example http://localhost:11434 \u{2014} and no key at all."),
                ),
        )
    }

    /// Done step: completion summary before Finish persists
    /// the flag (mod.rs).
    fn render_done_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .items_center()
            .child(
                step_icon(IconName::Sparkles, 28., cx.theme().primary)
                    .debug_selector(|| "onboarding-done-icon".to_string()),
            )
            .child(div().text_xl().child("You\u{2019}re all set!"))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Your models are ready and your preferences are saved. You can run this setup again anytime from Settings \u{2192} General."),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child("Next steps"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("\u{2022} Create a new project or open an existing one"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("\u{2022} Fine-tune anything in Settings \u{2014} appearance, OCR, inpaint"),
                    ),
            )
    }
}

/// Section heading row for the translation step (title plus a
/// muted count, Translation tab precedent).
fn section_heading(
    title: &'static str,
    count: String,
    icon: IconName,
    icon_color: Hsla,
    icon_selector: &'static str,
    cx: &mut App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(step_icon(icon, 14., icon_color).debug_selector(move || icon_selector.to_string()))
        .child(div().text_base().child(title))
        .child(div().flex_1())
        .child(div().text_xs().text_color(muted).child(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_orders_and_dedupes_sections() {
        // Connect one recommended provider and one custom slot.
        let connected: Vec<String> = {
            let recommended_id = RECOMMENDED[0].id.to_string();
            vec![recommended_id, CUSTOM_PROVIDER_IDS[0].to_string()]
        };
        let partition = partition_providers(&connected);

        assert_eq!(partition.connected, connected, "connected keeps catalog+custom order");
        assert!(
            !partition.recommended.iter().any(|id| connected.contains(id)),
            "recommended must dedupe connected providers"
        );
        assert!(
            !partition.available.iter().any(|id| connected.contains(id)),
            "available must exclude connected providers"
        );
        assert!(
            !partition
                .available
                .iter()
                .any(|id| partition.recommended.contains(id)),
            "available must exclude recommended providers"
        );
        // Every catalog provider lands in exactly one section.
        let total: usize = partition.connected.len()
            + partition.recommended.len()
            + partition.available.len();
        // Connections counted once: catalog providers plus both
        // custom slots are the full universe.
        let universe = SUPPORTED_PROVIDERS.len() + CUSTOM_PROVIDER_IDS.len();
        assert_eq!(total, universe);
    }

    #[test]
    fn partition_with_no_connections() {
        let partition = partition_providers(&[]);
        assert!(partition.connected.is_empty());
        assert_eq!(partition.recommended.len(), RECOMMENDED.len());
        assert!(partition.available.contains(&CUSTOM_PROVIDER_IDS[1].to_string()));
        assert!(
            partition
                .available
                .iter()
                .all(|id| !partition.recommended.contains(id))
        );
    }

    #[test]
    fn selectors_are_stable_and_id_scoped() {
        assert_eq!(provider_connect_selector("deepseek"), "onboarding-connect:deepseek");
        assert_eq!(
            provider_reconnect_selector("ollama"),
            "onboarding-reconnect:ollama"
        );
        assert_eq!(download_retry_selector("a"), "onboarding-download-retry:a");
        assert_eq!(download_cancel_selector("a"), "onboarding-download-cancel:a");
        assert_ne!(provider_connect_selector("a"), provider_connect_selector("b"));
    }
}
