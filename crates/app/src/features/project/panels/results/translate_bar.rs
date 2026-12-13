//! The bottom translate bar of the results panel (issue
//! #126, plan section 8.1): the merged provider/model
//! combobox, the target-language picker, and the Translate
//! button shown in translate mode.
//!
//! Legacy parity (`ui/src/panel/results.rs` `translate_bar`):
//! the merged model dropdown is grouped by provider and
//! searchable, the language picker offers the translation
//! service's languages with the retained `translate_lang`
//! selected, and the bar collapses to a
//! "Translation service: Not connected" status row when no
//! provider is connected. The bar sits on the legacy dark
//! inset strip (Iced `BOX_BG`, radius 4): above the legacy
//! 360 design-px breakpoint the dropdown shares one row with
//! `To:`, the language picker and the Send translate button;
//! below it the dropdown takes its own full-width row above
//! them (RES-05, #382). GPUI has no container queries, so the
//! bar measures its content width in prepaint and the panel
//! re-renders once when the measured width crosses the
//! breakpoint, the one-frame-lag pattern the viewer toolbar
//! uses for its prepaint bounds. The status row keeps the
//! legacy gear: it
//! reports an open-settings intent through the panel's event
//! seam (the panel owns no settings dialog handle), so the
//! editor can route it to the shell-owned Settings dialog on
//! the Translation tab (RES-03, #448). Likewise the model
//! dropdown keeps the Iced footer row: "Manage models..."
//! reports a manage-models intent through the same seam and
//! the shell opens the retained Manage Models dialog above
//! Settings (RES-04, #449).
//!
//! Dispatch is a seam, not an execution (issue #126 scope;
//! runs are #133): the button reports through the handler
//! the panel supplies, and the panel emits
//! `ResultsPanelEvent::TranslateRequested` with a
//! [`TranslatePayload`] snapshot. Model/language picks write
//! through the pickers the panel subscribes to, so the
//! payload built at click time always matches what the
//! retained states show.

use std::cell::Cell;
use std::rc::Rc;

use easyscanlate_model::ProfileId;
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::Combobox;
use gpui_kit::component::select::Select;
use gpui_kit::*;

use super::controls::{LangSelectState, ModelComboboxState};
use super::modes::TargetProfileSelection;
use crate::shell::theme::design_rems;

/// Debug selector for the whole translate bar.
pub(crate) const TRANSLATE_BAR_SELECTOR: &str = "results-translate-bar";
/// Debug selector wrapping the Translate button.
pub(crate) const TRANSLATE_BUTTON_SELECTOR: &str = "results-translate-button";
/// Debug selector wrapping the model combobox trigger.
pub(crate) const TRANSLATE_MODEL_COMBOBOX_SELECTOR: &str = "results-translate-model-combobox";
/// Debug selector wrapping the model dropdown's
/// "Manage models..." footer row.
pub(crate) const TRANSLATE_MANAGE_MODELS_SELECTOR: &str = "results-translate-manage-models";
/// Debug selector wrapping the not-connected gear that opens
/// Settings on the Translation tab.
pub(crate) const TRANSLATE_SETTINGS_BUTTON_SELECTOR: &str = "results-translate-settings";

/// Iced `TRANSLATE_BAR_BREAKPOINT` in design pixels (12pt
/// base): below it the dropdown takes its own full-width row;
/// at or above it the bar keeps one row. Compared against the
/// window rem so the breakpoint follows the application zoom,
/// like Iced's `scale::s` comparison.
const TRANSLATE_BAR_BREAKPOINT: f32 = 360.0;

/// Whether the bar uses the stacked narrow layout at
/// `width`. An unmeasured bar (first frame) starts stacked -
/// the safe layout for the narrow dock column - and prepaint
/// asks for one more frame when the measured width lands in
/// the other bucket.
fn stacks(width: Option<Pixels>, rem: Pixels) -> bool {
    let Some(width) = width else {
        return true;
    };
    let breakpoint = f32::from(rem) * (TRANSLATE_BAR_BREAKPOINT / 12.0);
    f32::from(width) < breakpoint
}

/// One translate dispatch, snapshotted at click time: the
/// session's selected provider/model wire ids, the panel's
/// retained target language, and its resolved base/target
/// profile selection. The editor forwards this to the
/// translate run (#133) untouched; building it here keeps
/// the payload rule in one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslatePayload {
    pub(crate) provider_id: String,
    pub(crate) model_id: String,
    pub(crate) lang: SharedString,
    pub(crate) base: Option<ProfileId>,
    pub(crate) target: TargetProfileSelection,
}

/// Build a dispatch payload from the session selection and
/// the panel's retained language/base/target. `None` while
/// no provider/model is selected (the button stays disabled
/// and no dispatch can be built).
pub(crate) fn build_payload(
    provider_id: &str,
    model_id: &str,
    lang: impl Into<SharedString>,
    base: Option<ProfileId>,
    target: TargetProfileSelection,
) -> Option<TranslatePayload> {
    if provider_id.is_empty() || model_id.is_empty() {
        return None;
    }
    Some(TranslatePayload {
        provider_id: provider_id.to_string(),
        model_id: model_id.to_string(),
        lang: lang.into(),
        base,
        target,
    })
}

/// The translate bar: value-like (`RenderOnce`), built from
/// the panel's retained picker states and connection flag
/// each frame. The combobox and language select are the
/// panel-owned entities; this element only arranges them
/// and reports button clicks to the panel-supplied handler.
#[derive(IntoElement)]
pub(crate) struct TranslateBar {
    connected: bool,
    model_state: Entity<ModelComboboxState>,
    lang_state: Entity<LangSelectState>,
    /// Retained content-width measurement (RES-05): the panel
    /// owns the cell so the bar reads the last prepaint width
    /// and its geometry tests observe the same value.
    measured_width: Rc<Cell<Option<Pixels>>>,
    can_translate: bool,
    on_translate: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
    on_open_settings: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
    on_manage_models: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
}

impl TranslateBar {
    pub(crate) fn new(
        connected: bool,
        model_state: Entity<ModelComboboxState>,
        lang_state: Entity<LangSelectState>,
        measured_width: Rc<Cell<Option<Pixels>>>,
        can_translate: bool,
        on_translate: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
        on_open_settings: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
        on_manage_models: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
    ) -> Self {
        Self {
            connected,
            model_state,
            lang_state,
            measured_width,
            can_translate,
            on_translate,
            on_open_settings,
            on_manage_models,
        }
    }
}

impl RenderOnce for TranslateBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stacked = stacks(self.measured_width.get(), window.rem_size());
        let bar = div()
            .debug_selector(|| TRANSLATE_BAR_SELECTOR.to_string())
            .bg(crate::shell::theme::panel_field_bg())
            .rounded(design_rems(4.0))
            .p(design_rems(6.0));
        if !self.connected {
            let handler = self.on_open_settings.clone();
            return bar.child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(design_rems(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(design_rems(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child("Translation service: Not connected"),
                    )
                    .child(
                        div()
                            .debug_selector(|| TRANSLATE_SETTINGS_BUTTON_SELECTOR.to_string())
                            .child(
                                Button::new("results-translate-settings")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Settings)
                                    .tooltip("Open translation settings")
                                    .accessibility_label("Open translation settings")
                                    .on_click(move |_event, window, cx| {
                                        handler(window, cx);
                                    }),
                            ),
                    ),
            );
        }
        let handler = self.on_translate.clone();
        let manage_handler = self.on_manage_models.clone();
        let model = div()
            .debug_selector(|| TRANSLATE_MODEL_COMBOBOX_SELECTOR.to_string())
            .flex_1()
            .min_w_0()
            .child(
                Combobox::new(&self.model_state)
                    .placeholder("Select a model...")
                    .search_placeholder("Search models...")
                    .small()
                    .w_full()
                    .footer(move |_window, _cx| {
                        let handler = manage_handler.clone();
                        div()
                            .debug_selector(|| TRANSLATE_MANAGE_MODELS_SELECTOR.to_string())
                            .w_full()
                            .child(
                                Button::new("results-translate-manage-models")
                                    .ghost()
                                    .small()
                                    .label("Manage models…")
                                    .w_full()
                                    .on_click(move |_event, window, cx| {
                                        handler(window, cx);
                                    }),
                            )
                            .into_any_element()
                    }),
            );
        let lang = div().flex_1().min_w_0().child(
            Select::new(&self.lang_state)
                .accessibility_label("Target language")
                .small()
                .w_full(),
        );
        // The legacy action is the compact Send icon button on
        // the panel button style, not a primary text button.
        let translate = div()
            .debug_selector(|| TRANSLATE_BUTTON_SELECTOR.to_string())
            .flex_shrink_0()
            .child(
                Button::new("results-translate-button")
                    .ghost()
                    .small()
                    .icon(IconName::Send)
                    .tooltip("Translate")
                    .accessibility_label("Translate")
                    .disabled(!self.can_translate)
                    .on_click(move |_event, window, cx| {
                        handler(window, cx);
                    }),
            );
        let content = if stacked {
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(design_rems(6.0))
                .child(model)
                .child(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(design_rems(6.0))
                        .child(div().text_size(design_rems(12.0)).child("To:"))
                        .child(lang)
                        .child(translate),
                )
        } else {
            div()
                .flex()
                .w_full()
                .items_center()
                .gap(design_rems(6.0))
                .child(model)
                .child(div().text_size(design_rems(12.0)).child("To:"))
                .child(lang)
                .child(translate)
        };
        // Prepaint records the content width the responsive
        // branch needs; one more frame follows only when the
        // measured width moves into the other bucket.
        let measured_width = self.measured_width.clone();
        let view = window.current_view();
        bar.child(content.on_prepaint(move |bounds, window, _cx| {
            let width = bounds.size.width;
            measured_width.set(Some(width));
            if stacks(Some(width), window.rem_size()) != stacked {
                window.on_next_frame(move |_, cx| cx.notify(view));
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::ProfileId;
    use gpui_kit::px;

    use super::{TargetProfileSelection, build_payload, stacks};

    #[test]
    fn responsive_breakpoint_matches_the_iced_design_width() {
        // At the 12pt base rem the legacy scale::s(360) is 360px.
        assert!(stacks(None, px(12.0)), "an unmeasured bar starts stacked");
        assert!(stacks(Some(px(359.0)), px(12.0)));
        assert!(!stacks(Some(px(360.0)), px(12.0)));
        // The breakpoint follows the application zoom, like
        // Iced's scale::s comparison.
        assert!(stacks(Some(px(719.0)), px(24.0)));
        assert!(!stacks(Some(px(720.0)), px(24.0)));
    }

    #[test]
    fn payload_carries_wire_ids_language_and_profile_selection() {
        let payload = build_payload(
            "deepseek",
            "deepseek-chat",
            "Korean",
            Some(ProfileId(0)),
            TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string()),
        )
        .expect("a selected provider/model builds a payload");
        assert_eq!(payload.provider_id, "deepseek");
        assert_eq!(payload.model_id, "deepseek-chat");
        assert_eq!(payload.lang.as_str(), "Korean");
        assert_eq!(payload.base, Some(ProfileId(0)));
        assert_eq!(
            payload.target,
            TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string())
        );
    }

    #[test]
    fn payload_is_none_without_a_selected_provider_or_model() {
        let target = TargetProfileSelection::Existing(ProfileId(1));
        assert_eq!(build_payload("", "m", "Korean", None, target.clone()), None);
        assert_eq!(build_payload("p", "", "Korean", None, target.clone()), None);
        assert_eq!(build_payload("", "", "Korean", None, target), None);
    }
}
