//! Onboarding step bodies (issue #118, plan section 8.5):
//! welcome, models, preferences, translation, and done,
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
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, px,
};

use easyscanlate_translation_session::{
    RECOMMENDED, SUPPORTED_PROVIDERS, catalog_provider, provider_name,
};

use crate::features::settings_ui::connect::{CUSTOM_PROVIDER_IDS, ConnectDialogContent};
use crate::features::settings_ui::tabs::translation::connection_status;
use crate::shell::theme::{design_rems, inner_card_bg, inner_card_border};

use super::OnboardingView;
use super::downloads::DownloadStatus;
use super::state::{AutoPreference, MAX_FONT_SIZE, MIN_FONT_SIZE, OnboardingStep};
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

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

/// Stable selector for a provider row's 6px status dot.
pub(crate) fn provider_dot_selector(id: &str) -> String {
    format!("onboarding-provider-dot:{id}")
}

/// Stable selector for a Connected row's Disconnect button.
pub(crate) fn provider_disconnect_selector(id: &str) -> String {
    format!("onboarding-disconnect:{id}")
}

/// Stable selector for a row's Close button while its inline form
/// is expanded.
pub(crate) fn provider_close_selector(id: &str) -> String {
    format!("onboarding-provider-close:{id}")
}

/// Stable selector for a Recommended row's accent chip.
pub(crate) fn recommended_badge_selector(id: &str) -> String {
    format!("onboarding-recommended-badge:{id}")
}

/// Stable selector for a Recommended row's Docs button.
pub(crate) fn provider_docs_selector(id: &str) -> String {
    format!("onboarding-docs:{id}")
}

/// Debug selector / element id of the welcome Sparkles illustration.
pub(crate) const WELCOME_SPARKLES_SELECTOR: &str = "onboarding-welcome-sparkles";
/// Debug selector / element id of the welcome Download bullet icon.
pub(crate) const WELCOME_DOWNLOAD_ICON_SELECTOR: &str = "onboarding-welcome-icon:download";
/// Debug selector / element id of the welcome Palette bullet icon.
pub(crate) const WELCOME_PALETTE_ICON_SELECTOR: &str = "onboarding-welcome-icon:palette";
/// Debug selector / element id of the welcome Languages bullet icon.
pub(crate) const WELCOME_LANGUAGES_ICON_SELECTOR: &str = "onboarding-welcome-icon:languages";
/// Debug selector / element id of the welcome benefits card.
pub(crate) const WELCOME_CARD_SELECTOR: &str = "onboarding-welcome-card";
/// Debug selector / element id of the welcome benefits content.
pub(crate) const WELCOME_BENEFITS_SELECTOR: &str = "onboarding-welcome-benefits";
/// Debug selector / element id of the Appearance card title icon.
pub(crate) const APPEARANCE_ICON_SELECTOR: &str = "onboarding-appearance-icon";
/// Debug selector / element id of the Automation card title icon.
pub(crate) const AUTOMATION_ICON_SELECTOR: &str = "onboarding-automation-icon";
/// Debug selector / element id of the Appearance card.
pub(crate) const APPEARANCE_CARD_SELECTOR: &str = "onboarding-appearance-card";
/// Debug selector / element id of the Appearance card content.
pub(crate) const APPEARANCE_CONTENT_SELECTOR: &str = "onboarding-appearance-content";
/// Debug selector / element id of the Automation card.
pub(crate) const AUTOMATION_CARD_SELECTOR: &str = "onboarding-automation-card";
/// Debug selector / element id of the Automation card content.
pub(crate) const AUTOMATION_CONTENT_SELECTOR: &str = "onboarding-automation-content";
/// Debug selector / element id of the translation Connected card.
pub(crate) const CONNECTED_CARD_SELECTOR: &str = "onboarding-connected-card";
/// Debug selector / element id of the translation Recommended card.
pub(crate) const RECOMMENDED_CARD_SELECTOR: &str = "onboarding-recommended-card";
/// Debug selector / element id of the translation Available card.
pub(crate) const AVAILABLE_CARD_SELECTOR: &str = "onboarding-available-card";
/// Debug selector / element id of the translation Tip card.
pub(crate) const TIP_CARD_SELECTOR: &str = "onboarding-tip-card";
/// Debug selector / element id of the Done step's Next steps card.
pub(crate) const NEXT_STEPS_CARD_SELECTOR: &str = "onboarding-next-steps-card";
/// Debug selector / element id of the Done step's Sparkles illustration.
pub(crate) const DONE_SPARKLES_SELECTOR: &str = "onboarding-done-sparkles";
/// Debug selector / element id of the models footer's ready Check icon.
pub(crate) const MODELS_READY_ICON_SELECTOR: &str = "onboarding-models-ready-icon";
/// Debug selector / element id of the models footer's RefreshCw icon.
pub(crate) const MODELS_DOWNLOADING_ICON_SELECTOR: &str = "onboarding-models-downloading-icon";

/// Stable selector for one model row's card.
pub(crate) fn model_card_selector(id: &str) -> String {
    format!("onboarding-model-card:{id}")
}

/// Stable selector for one model row's progress bar (also the kit
/// Progress element id, so the painted tint is measurable).
pub(crate) fn download_progress_selector(id: &str) -> String {
    format!("onboarding-model-progress:{id}")
}

/// Stable selector for one translation section's heading icon.
pub(crate) fn section_icon_selector(title: &str) -> String {
    format!("onboarding-section-icon:{title}")
}

/// Stable selector for one Recommended row's Info status icon.
pub(crate) fn recommended_info_selector(id: &str) -> String {
    format!("onboarding-recommended-info:{id}")
}

/// Stable selector for one translation section's heading rule.
pub(crate) fn section_rule_selector(title: &str) -> String {
    format!("onboarding-section-rule:{title}")
}

/// Legacy inner card surface (ui/src/onboarding.rs:22-33): 6% white
/// fill, 8% white 1px border, radius 8 at the 12pt design size.
/// Callers add the legacy padding (12 for welcome benefits, 8 for
/// model rows, 10 for the preference/translation cards) and their
/// internal gap.
fn inner_card() -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .rounded(design_rems(8.0))
        .border_1()
        .border_color(inner_card_border())
        .bg(inner_card_bg())
}

/// Legacy section heading rule (ui/src/onboarding.rs:44-54): a 1px
/// 8%-white full-width rule, not the kit's default separator tone.
/// Fixed at 1px like the card border so the hairline stays crisp
/// instead of snapping to a fractional device pixel at other zooms.
fn section_rule() -> gpui_kit::Div {
    div().h(px(1.)).w_full().bg(inner_card_border())
}

/// Legacy 28px accent illustration at the top of the welcome and
/// done steps (ui/src/onboarding.rs:549,1101). The size rides the
/// same design rem as every other onboarding length.
fn hero_sparkles(cx: &mut App) -> Icon {
    Icon::new(IconName::Sparkles)
        .size(design_rems(28.0))
        .text_color(cx.theme().primary)
}

/// Legacy 14px accent bullet/heading icon (ui/src/onboarding.rs:557-565,
/// 734,784,830,962,1010).
fn accent_icon(icon: IconName, design_px: f32, cx: &mut App) -> Icon {
    Icon::new(icon)
        .size(design_rems(design_px))
        .text_color(cx.theme().primary)
}

/// Legacy muted icon (Available heading, Info status;
/// ui/src/onboarding.rs:474,1046).
fn muted_icon(icon: IconName, design_px: f32, cx: &mut App) -> Icon {
    Icon::new(icon)
        .size(design_rems(design_px))
        .text_color(cx.theme().muted_foreground)
}

/// An icon plus its own debug selector, so the visual test can
/// measure the drawn SVG instead of guessing from its container.
fn debug_icon(selector: impl Into<String>, icon: Icon) -> gpui_kit::Div {
    let selector = selector.into();
    div()
        .debug_selector(move || selector.clone())
        .child(icon)
}

/// One welcome benefit row: the legacy 14px accent icon plus a
/// 12pt label (ui/src/onboarding.rs:557-565).
fn welcome_benefit(
    selector: &'static str,
    icon: IconName,
    text: &'static str,
    cx: &mut App,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(debug_icon(selector.to_string(), accent_icon(icon, 14.0, cx)))
        .child(div().text_size(TEXT_LABEL).child(text))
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
            OnboardingStep::Models => self.render_models_step(cx).into_any_element(),
            OnboardingStep::Preferences => self.render_preferences_step(cx).into_any_element(),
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
            .items_center()
            // 28px accent illustration above the title (ON-05, #352;
            // ui/src/onboarding.rs:549).
            .child(debug_icon(
                WELCOME_SPARKLES_SELECTOR.to_string(),
                hero_sparkles(cx),
            ))
            .child(div().text_xl().child("Welcome to EasyScanlate"))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child("EasyScanlate \u{2014} manga / manhwa OCR, translation and inpainting."),
            )
            .child(
                // Benefits card (ON-04, #350): the legacy welcome
                // step wraps its three benefits in a 12px-padded
                // inner card (ui/src/onboarding.rs:566-571).
                inner_card()
                    .debug_selector(|| WELCOME_CARD_SELECTOR.to_string())
                    .w_full()
                    .p(design_rems(12.0))
                    .gap_2()
                    .child(

                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .debug_selector(|| WELCOME_BENEFITS_SELECTOR.to_string())
                            // 14px accent icons replace the dropped
                            // text bullets (ON-05, #352;
                            // ui/src/onboarding.rs:557-565).
                            .child(welcome_benefit(
                                WELCOME_DOWNLOAD_ICON_SELECTOR,
                                IconName::Download,
                                "Downloads required models (OCR, styling, segmentation, inpainting)",
                                cx,
                            ))
                            .child(welcome_benefit(
                                WELCOME_PALETTE_ICON_SELECTOR,
                                IconName::Palette,
                                "Pick appearance & automation preferences",
                                cx,
                            ))
                            .child(welcome_benefit(
                                WELCOME_LANGUAGES_ICON_SELECTOR,
                                IconName::Languages,
                                "Connect a translation service (optional \u{2014} you can skip this)",
                                cx,
                            )),

                    ),
            )
            .child(
                div()
                    .text_size(TEXT_SMALL)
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

        // Appearance + Automation cards (ON-04, #350): the legacy
        // preference step wraps each group in a 10px-padded inner
        // card (ui/src/onboarding.rs:686-691,800-801).
        let appearance_content = div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| APPEARANCE_CONTENT_SELECTOR.to_string())
            .child(
                // Palette title icon (ON-05, #352;
                // ui/src/onboarding.rs:784).
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(debug_icon(
                        APPEARANCE_ICON_SELECTOR.to_string(),
                        accent_icon(IconName::Palette, 14.0, cx),
                    ))
                    .child(div().text_base().child("Appearance")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(80.)).text_size(TEXT_LABEL).child("Theme"))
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
                    .child(div().w(px(80.)).text_size(TEXT_LABEL).child("Font size"))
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
                    .child(div().text_size(TEXT_LABEL).child(font_size.to_string()))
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
                    .text_size(TEXT_SMALL)
                    .text_color(muted)
                    .child("Changes apply instantly \u{2014} you can fine-tune everything later in Settings."),
            );
        let appearance = inner_card()
            .debug_selector(|| APPEARANCE_CARD_SELECTOR.to_string())
            .p(design_rems(10.0))
            .child(appearance_content);

        let mut automation_content = div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| AUTOMATION_CONTENT_SELECTOR.to_string())
            .child(
                // Sparkles title icon (ON-05, #352;
                // ui/src/onboarding.rs:830).
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(debug_icon(
                        AUTOMATION_ICON_SELECTOR.to_string(),
                        accent_icon(IconName::Sparkles, 14.0, cx),
                    ))
                    .child(div().text_base().child("Automation")),
            );
        for (preference, value) in AutoPreference::ALL.into_iter().zip(auto_values.iter()) {
            let selector = preference.selector();
            automation_content = automation_content.child(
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
                            .child(div().text_size(TEXT_LABEL).child(preference.label()))
                            .child(
                                div()
                                    .text_size(TEXT_SMALL)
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
        automation_content = automation_content.child(
            div()
                .text_size(TEXT_SMALL)
                .text_color(muted)
                .child("You can change these anytime in Settings."),
        );
        let automation = inner_card()
            .debug_selector(|| AUTOMATION_CARD_SELECTOR.to_string())
            .p(design_rems(10.0))
            .child(automation_content);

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
                    .text_size(TEXT_SMALL)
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
                            .text_size(TEXT_SMALL)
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
            let card_id = row.id.clone();
            let progress_selector = download_progress_selector(&row.id);
            // A failed download keeps the legacy red bar tint (ON-07,
            // #354; ui/src/onboarding.rs:647-670): failure resets the
            // fraction to 0 in both toolkits, so the danger tone reads
            // through the kit Progress, which derives its track from
            // the same bar color, instead of the label alone.
            let mut progress = Progress::new(format!("onboarding-model-progress:{}", row.id))
                .value(row.status.fraction() * 100.0);
            if is_failed {
                progress = progress.color(danger);
            }
            // Per-model inner card (ON-04, #350): the legacy models
            // step wraps each row in an 8px-padded card
            // (ui/src/onboarding.rs:856-861).
            body = body.child(
                inner_card()
                    .debug_selector(move || model_card_selector(&card_id))
                    .p(design_rems(8.0))
                    .child(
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
                            .child(div().w(px(110.)).text_size(TEXT_LABEL).child(row.id.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(TEXT_SMALL)
                                    .text_color(muted)
                                    .child(row.description.clone()),
                            )
                            .child(
                                div()
                                    .text_size(TEXT_SMALL)
                                    .text_color(if is_failed { danger } else { muted })
                                    .child(status_label),
                            )
                            .child(actions),
                    )
                    .child(
                        div()
                            .debug_selector(move || progress_selector.clone())
                            .child(progress),
                    ),
                ),
            );
        }

        let footer = if all_done {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .debug_selector(|| "onboarding-models-ready".to_string())
                // Legacy ready footer: 14px accent Check plus the
                // label (ON-05, #352; ui/src/onboarding.rs:706).
                .child(debug_icon(
                    MODELS_READY_ICON_SELECTOR.to_string(),
                    accent_icon(IconName::Check, 14.0, cx),
                ))
                .child(div().text_size(TEXT_LABEL).child("All models ready"))
        } else {
            let label = if has_failure {
                "Retry failed downloads"
            } else {
                "Download all models"
            };
            // Legacy Download footer action carries the Download
            // icon (ON-05, #352; ui/src/onboarding.rs:734); the
            // button owns its icon size, like every kit button.
            let mut button = Button::new(DOWNLOAD_ALL_SELECTOR)
                .primary()
                .icon(Icon::new(IconName::Download))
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
                .child(if any_downloading {
                    // Legacy downloading footer: 14px accent
                    // RefreshCw beside the status line (ON-05,
                    // #352; ui/src/onboarding.rs:720).
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(debug_icon(
                            MODELS_DOWNLOADING_ICON_SELECTOR.to_string(),
                            accent_icon(IconName::RefreshCw, 14.0, cx),
                        ))
                        .child(
                            div()
                                .text_size(TEXT_SMALL)
                                .text_color(muted)
                                .child("Downloading\u{2026} progress is saved if a download stops"),
                        )
                } else {
                    div()
                })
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

    /// One provider row (connected/available sections) with the
    /// legacy controls (ui/src/onboarding.rs:252-292): a 6px
    /// accent/muted status dot, the name + masked status, and one
    /// action that follows the row state - Disconnect when
    /// connected, Connect when not, and Close (collapse) in place
    /// of both while the inline form is expanded.
    fn render_provider_row(
        &self,
        row: &ProviderRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let expanded = self.connect_provider.as_deref() == Some(row.id.as_str());
        let selector = if expanded {
            provider_close_selector(&row.id)
        } else if row.connected {
            provider_disconnect_selector(&row.id)
        } else {
            provider_connect_selector(&row.id)
        };
        let label = if expanded {
            "Close"
        } else if row.connected {
            "Disconnect"
        } else {
            "Connect"
        };
        let button_id = selector.clone();
        let debug_selector = selector.clone();
        let provider_id = row.id.clone();
        let connected = row.connected;
        let mut button = Button::new(button_id).label(label);
        if let Some(handle) = self.focus_handles.get(&selector) {
            button = button.track_focus(handle);
        }
        let dot_selector = provider_dot_selector(&row.id);
        let info = div()
            .flex()
            .items_center()
            .gap(design_rems(8.0))
            .child(
                div()
                    .w(design_rems(6.0))
                    .h(design_rems(6.0))
                    .rounded_full()
                    .bg(if row.connected {
                        cx.theme().primary
                    } else {
                        muted
                    })
                    .debug_selector(move || dot_selector.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(TEXT_LABEL).child(row.name.clone()))
                    .child(div().text_size(TEXT_SMALL).text_color(muted).child(row.status.clone())),
            )
            .child(
                div()
                    .debug_selector(move || debug_selector.clone())
                    .child(
                        button.on_click(cx.listener(move |this, _event, window, cx| {
                            if expanded {
                                this.cancel_connect(window, cx);
                            } else if connected {
                                this.disconnect_provider(&provider_id, cx);
                            } else {
                                this.select_provider(&provider_id, window, cx);
                            }
                        })),
                    ),
            );
        let mut column = div().flex().flex_col().gap_2().child(info);
        if expanded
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

        // Translation sections (ON-04, #350): the legacy step wraps
        // Connected / Recommended / Available and the Tip in
        // 10px-padded inner cards, and each heading carries a
        // full-width 8%-white rule (ui/src/onboarding.rs:985-1113).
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
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("Connect a translation service to machine-translate your text \u{2014} optional, and you can skip it. You can also connect later from Settings \u{2192} Translation."),
                    ),
            );

        let mut connected_card = inner_card()
            .debug_selector(|| CONNECTED_CARD_SELECTOR.to_string())
            .p(design_rems(10.0))
            .gap_1p5()
            .child(section_heading(
                "Connected",
                format!("{} connected", connected_rows.len()),
                None,
                IconName::PlugZap,
                false,
                cx,
            ));
        if connected_rows.is_empty() {
            connected_card = connected_card.child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(muted)
                    .child("Nothing connected yet \u{2014} pick a provider below."),
            );
        } else {
            for row in &connected_rows {
                connected_card = connected_card.child(self.render_provider_row(row, cx));
            }
        }
        body = body.child(connected_card);

        if !partition.recommended.is_empty() {
            let mut recommended_card = inner_card()
                .debug_selector(|| RECOMMENDED_CARD_SELECTOR.to_string())
                .p(design_rems(10.0))
                .gap_1p5()
                .child(section_heading(
                    "Recommended",
                    format!("{} recommended", partition.recommended.len()),
                    Some("Not sure where to start? Try one of these."),
                    IconName::Star,
                    false,
                    cx,
                ));
            for id in &partition.recommended {
                let Some(info) = RECOMMENDED.iter().find(|info| info.id == id.as_str()) else {
                    continue;
                };
                let Some(provider) = catalog_provider(id) else {
                    continue;
                };
                let expanded = self.connect_provider.as_deref() == Some(id.as_str());
                let docs_url = info.docs_url;
                let docs_selector = provider_docs_selector(id);
                let docs_button_id = docs_selector.clone();
                let selector = provider_connect_selector(id);
                let button_id = selector.clone();
                let provider_id = id.clone();
                let close_selector = provider_close_selector(id);
                let close_button_id = close_selector.clone();
                let badge_selector = recommended_badge_selector(id);
                let mut connect = Button::new(button_id).label("Connect");
                if let Some(handle) = self.focus_handles.get(&selector) {
                    connect = connect.track_focus(handle);
                }
                let mut close = Button::new(close_button_id).label("Close");
                if let Some(handle) = self.focus_handles.get(&close_selector) {
                    close = close.track_focus(handle);
                }
                let mut actions = div().flex().items_center().gap_2();
                if expanded {
                    // The expanded row swaps Docs/Connect for
                    // Close, like the legacy row
                    // (ui/src/onboarding.rs:437-451).
                    actions = actions.child(
                        div()
                            .debug_selector(move || close_selector.clone())
                            .child(close.on_click(cx.listener(
                                |this, _event, window, cx| {
                                    this.cancel_connect(window, cx);
                                },
                            ))),
                    );
                } else {
                    actions = actions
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
                        );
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
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(design_rems(6.0))
                                            .child(
                                                div()
                                                    .text_size(TEXT_LABEL)
                                                    .child(provider.name.clone()),
                                            )
                                            // Legacy accent "Recommended"
                                            // chip (ui/src/onboarding.rs:437-451).
                                            .child(
                                                div()
                                                    .debug_selector(move || {
                                                        badge_selector.clone()
                                                    })
                                                    .px(design_rems(6.0))
                                                    .py(design_rems(2.0))
                                                    .rounded(design_rems(4.0))
                                                    .bg(cx.theme().primary.opacity(0.15))
                                                    .text_size(design_rems(9.0))
                                                    .text_color(cx.theme().primary)
                                                    .child("Recommended"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(TEXT_SMALL)
                                            .text_color(muted)
                                            .child(info.description),
                                    )
                                    // Legacy status line carries a
                                    // muted 12px Info icon (ON-05,
                                    // #352; ui/src/onboarding.rs:474).
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(debug_icon(
                                                recommended_info_selector(id),
                                                muted_icon(IconName::Info, 12.0, cx),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(TEXT_SMALL)
                                                    .text_color(muted)
                                                    .child("Not connected yet"),
                                            ),
                                    ),
                            )
                            .child(actions),
                    );
                if expanded
                    && let Some(form) = self.render_connect_form(cx)
                {
                    row_column = row_column.child(form);
                }
                recommended_card = recommended_card.child(row_column);
            }
            body = body.child(recommended_card);
        }

        let mut available_card = inner_card()
            .debug_selector(|| AVAILABLE_CARD_SELECTOR.to_string())
            .p(design_rems(10.0))
            .gap_1p5()
            .child(section_heading(
                "Available",
                format!("{} available", available_rows.len()),
                None,
                IconName::Globe,
                true,
                cx,
            ));
        if available_rows.is_empty() {
            available_card = available_card.child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(muted)
                    .child("You\u{2019}ve connected every available provider."),
            );
        } else {
            for row in &available_rows {
                available_card = available_card.child(self.render_provider_row(row, cx));
            }
        }
        body = body.child(available_card);

        // Tip card (ON-04, #350): legacy wraps the tip in the same
        // 10px-padded inner card (ui/src/onboarding.rs:1082-1086).
        body.child(
            inner_card()
                .debug_selector(|| TIP_CARD_SELECTOR.to_string())
                .p(design_rems(10.0))
                .gap_1()
                .child(div().text_size(TEXT_LABEL).child("Tip"))
                .child(
                    div()
                        .text_size(TEXT_SMALL)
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
            // 28px accent celebration illustration (ON-05, #352;
            // ui/src/onboarding.rs:1101).
            .child(debug_icon(
                DONE_SPARKLES_SELECTOR.to_string(),
                hero_sparkles(cx),
            ))
            .child(div().text_xl().child("You\u{2019}re all set!"))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child("Your models are ready and your preferences are saved. You can run this setup again anytime from Settings \u{2192} General."),
            )
            // Next steps card (ON-04, #350): the legacy done step
            // wraps the list in a 10px-padded card
            // (ui/src/onboarding.rs:1038-1044).
            .child(
                inner_card()
                    .debug_selector(|| NEXT_STEPS_CARD_SELECTOR.to_string())
                    .w_full()
                    .p(design_rems(10.0))
                    .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(TEXT_LABEL).child("Next steps"))
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("\u{2022} Create a new project or open an existing one"),
                    )
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("\u{2022} Fine-tune anything in Settings \u{2014} appearance, OCR, inpaint"),
                    ),
                    ),
            )
    }
}

/// Section heading for the translation step (title plus a muted
/// count, Translation tab precedent), optionally followed by the
/// section's description, and closed by the legacy full-width
/// 8%-white rule (ui/src/onboarding.rs:44-54,985-1113).
fn section_heading(
    title: &'static str,
    count: String,
    description: Option<&'static str>,
    icon: IconName,
    muted_icon_color: bool,
    cx: &mut App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    // Legacy section icons: PlugZap/Star carry the accent, Globe
    // stays muted (ON-05, #352; ui/src/onboarding.rs:962,1010,1046).
    let icon = if muted_icon_color {
        muted_icon(icon, 14.0, cx)
    } else {
        accent_icon(icon, 14.0, cx)
    };
    let mut heading = div().flex().flex_col().gap_1p5().child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(debug_icon(section_icon_selector(title), icon))
            .child(div().text_base().child(title))
            .child(div().flex_1())
            .child(div().text_size(TEXT_SMALL).text_color(muted).child(count)),
    );
    if let Some(description) = description {
        heading = heading.child(div().text_size(TEXT_SMALL).text_color(muted).child(description));
    }
    heading.child(section_rule().debug_selector(move || section_rule_selector(title)))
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
        assert_eq!(
            provider_dot_selector("deepseek"),
            "onboarding-provider-dot:deepseek"
        );
        assert_eq!(
            provider_disconnect_selector("deepseek"),
            "onboarding-disconnect:deepseek"
        );
        assert_eq!(
            provider_close_selector("deepseek"),
            "onboarding-provider-close:deepseek"
        );
        assert_eq!(
            recommended_badge_selector("kilo"),
            "onboarding-recommended-badge:kilo"
        );
        assert_eq!(download_retry_selector("a"), "onboarding-download-retry:a");
        assert_eq!(download_cancel_selector("a"), "onboarding-download-cancel:a");
        assert_eq!(
            download_progress_selector("a"),
            "onboarding-model-progress:a"
        );
        assert_ne!(provider_connect_selector("a"), provider_connect_selector("b"));
    }
}
