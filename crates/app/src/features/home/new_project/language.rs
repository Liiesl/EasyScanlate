//! Original-language pills for the New Project dialog (NP-05).
//!
//! The port replaced Iced's three pill buttons
//! (ui/src/new_project.rs:22,187-217,390-395) with a free-text
//! input pre-filled "Korean" plus a validation error for any other
//! spelling. This module restores the legacy row: three 12px labels
//! in 7px/14px padding with a 20px radius on the slate INPUT_BG fill,
//! and the active pill drawn with the 25% purple accent fill, accent
//! border and accent text. Hover and pressed reuse the Iced panel
//! fills; the active pill ignores pointer state, exactly like the
//! legacy button style.
//!
//! The dialog owns the selection (`original_language`); the pills are
//! re-rendered from that value every frame, the same comparison the
//! Iced buttons made against `np.original_lang`. The kit Button is
//! deliberately not used: its fixed padding and 6px radius cannot
//! reproduce the legacy 7/14 padding and 20px radius.

use gpui_kit::{
    App, ClickEvent, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};

use crate::shell::theme::{
    design_rems, input_bg, language_pill_active_bg, panel_border, panel_hover, panel_pressed,
    panel_text,
};

/// Debug selector of the "Original language" label.
pub(crate) const LANGUAGE_LABEL_SELECTOR: &str = "new-project-language-label";

/// Debug selector of the pill row (NP-05 visual test).
pub(crate) const LANGUAGE_ROW_SELECTOR: &str = "new-project-language";

/// Debug selector of one pill, keyed by the stable language name.
/// Returns a 'static selector because the test lookup and the
/// debug-selector closure both need one stable string.
pub(crate) fn language_pill_selector(language: &str) -> &'static str {
    match language {
        "Korean" => "new-project-language-korean",
        "Japanese" => "new-project-language-japanese",
        "Chinese" => "new-project-language-chinese",
        _ => "new-project-language-other",
    }
}

/// One Original language pill. `accent` is the live brand accent
/// (legacy `crate::accent::accent()`); the active pill draws its
/// border and label from it and its fill from the fixed 25% purple
/// token, while the other pills keep the slate input surface.
pub(crate) fn language_pill(
    language: &'static str,
    active: bool,
    accent: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut pill = div()
        .id(language)
        .debug_selector(move || language_pill_selector(language).to_string())
        .role(gpui_kit::Role::Button)
        .aria_label(language)
        .aria_selected(active)
        .flex()
        .items_center()
        .justify_center()
        .px(design_rems(14.))
        .py(design_rems(7.))
        .rounded(design_rems(20.))
        .border_1()
        .border_color(if active { accent } else { panel_border() })
        .bg(if active {
            language_pill_active_bg()
        } else {
            input_bg()
        })
        .text_size(design_rems(12.))
        .text_color(if active { accent } else { panel_text() })
        .on_click(on_click);
    if !active {
        pill = pill
            .hover(|style| style.bg(panel_hover()))
            .active(|style| style.bg(panel_pressed()));
    }
    pill.child(language)
}
