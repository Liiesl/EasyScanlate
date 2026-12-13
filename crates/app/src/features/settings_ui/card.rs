//! The settings card primitive (visual parity ST-07,
//! `ui/src/settings.rs:41-42,94-129`).
//!
//! Iced grouped every tab's fields in one reused card: a 6% white
//! `CARD_BG`, a 1px 8% white border, an 8px radius, 10px padding,
//! a 7px inner gap, a 14px accent Lucide icon, a 13px white title
//! with an 11px muted subtitle, and 1px 8% white `item_separator`
//! rules between rows. The GPUI port had drifted to bare `gap_*`
//! columns (and a border-only General card), which flattened the
//! hierarchy identically across Advanced, OCR, Inpaint, Styling,
//! Translation, Project and Manage Models.
//!
//! This module owns that one surface so every tab draws the same
//! card. Metrics are design rems (legacy `scale::s`), so a
//! `ui_font_size` change scales the padding, radius and icon with
//! the text (visual parity TH-01). The fill and hairlines are the
//! legacy white washes; the icon uses the theme's brand accent
//! (`theme.primary`, VW-03).
//!
//! `card` tags the surface, its header icon, title and subtitle
//! with stable debug selectors (`<id>`, `<id>-icon`, `<id>-title`,
//! `<id>-subtitle`) so interaction tests can measure the restored
//! metrics without reaching into styling.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    AnyElement, App, Div, InteractiveElement as _, ParentElement as _, Rems, SharedString,
    Styled as _, div, px, white,
};

use crate::shell::theme::design_rems;

/// Legacy `CARD_BG`: 6% white over the dialog surface.
pub(crate) const CARD_FILL_ALPHA: f32 = 0.06;
/// Legacy `CARD_BORDER` / `item_separator`: 8% white hairlines.
pub(crate) const CARD_LINE_ALPHA: f32 = 0.08;
/// Legacy `scale::s(8.0)` corner radius.
pub(crate) const CARD_RADIUS: Rems = design_rems(8.);
/// Legacy card padding: `padding(scale::s(10.0))`.
pub(crate) const CARD_PADDING: Rems = design_rems(10.);
/// Legacy inner spacing (the OCR/Inpaint cards used `scale::s(7.0)`).
pub(crate) const CARD_GAP: Rems = design_rems(7.);
/// Gap between the card icon and its title column.
pub(crate) const CARD_HEADER_GAP: Rems = design_rems(8.);
/// Gap between the title and the subtitle.
pub(crate) const CARD_TITLE_GAP: Rems = design_rems(1.);
/// Legacy `scale::s(14.0)` accent icon.
pub(crate) const CARD_ICON_SIZE: Rems = design_rems(14.);
/// Legacy `scale::s(13.0)` title.
pub(crate) const CARD_TITLE_SIZE: Rems = design_rems(13.);
/// Legacy `scale::s(11.0)` muted subtitle.
pub(crate) const CARD_SUBTITLE_SIZE: Rems = design_rems(11.);
/// Manage Models provider card radius (`scale::s(6.0)`).
pub(crate) const PROVIDER_CARD_RADIUS: Rems = design_rems(6.);
/// Manage Models provider card padding (`scale::s(8.0)`).
pub(crate) const PROVIDER_CARD_PADDING: Rems = design_rems(8.);
/// Manage Models gap between provider cards (`scale::s(10.0)`).
pub(crate) const PROVIDER_CARD_GAP: Rems = design_rems(10.);

/// The shared card surface (fill, border, radius, padding and
/// inner gap) without a header, for callers that draw their own.
pub(crate) fn card_surface() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(CARD_GAP)
        .p(CARD_PADDING)
        .rounded(CARD_RADIUS)
        .border_1()
        .border_color(white().opacity(CARD_LINE_ALPHA))
        .bg(white().opacity(CARD_FILL_ALPHA))
}

/// A settings card with the legacy header: accent icon, 13px
/// title and 11px muted subtitle. The returned `Div` is the
/// card surface, so callers append their rows with `child`.
pub(crate) fn card(
    id: &'static str,
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Div {
    card_with_trailing(id, icon, title, subtitle, None, cx)
}

/// A card whose header carries a trailing element on the title
/// row (the legacy section count, e.g. "3 connected").
pub(crate) fn card_with_trailing(
    id: &'static str,
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    cx: &App,
) -> Div {
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let icon_selector = format!("{id}-icon");
    let title_selector = format!("{id}-title");
    let subtitle_selector = format!("{id}-subtitle");
    let mut title_column = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(CARD_TITLE_GAP)
        .child(
            div()
                .debug_selector(move || title_selector.clone())
                .text_size(CARD_TITLE_SIZE)
                .text_color(white())
                .child(title),
        );
    if !subtitle.is_empty() {
        title_column = title_column.child(
            div()
                .debug_selector(move || subtitle_selector.clone())
                .text_size(CARD_SUBTITLE_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child(subtitle),
        );
    }
    let mut header = div()
        .flex()
        .items_center()
        .gap(CARD_HEADER_GAP)
        .child(
            div()
                .flex_shrink_0()
                .debug_selector(move || icon_selector.clone())
                .child(
                    Icon::new(icon)
                        .size(CARD_ICON_SIZE)
                        .text_color(cx.theme().primary),
                ),
        )
        .child(title_column);
    if let Some(trailing) = trailing {
        header = header.child(trailing);
    }
    card_surface()
        .debug_selector(move || id.to_string())
        .child(header)
}

/// The legacy `item_separator` rule: 1px, 8% white, full width.
/// Callers can chain `.debug_selector(...)` when a test needs to
/// measure one.
pub(crate) fn plain_separator() -> Div {
    div()
        .w_full()
        .h(px(1.))
        .flex_shrink_0()
        .bg(white().opacity(CARD_LINE_ALPHA))
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
        TestAppContext, div, px,
    };

    use super::*;

    struct CardFixture;

    impl Render for CardFixture {
        fn render(
            &mut self,
            _window: &mut gpui_kit::Window,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            div().p(px(30.)).child(
                card(
                    "test-card",
                    IconName::Info,
                    "Card Title",
                    "Card subtitle",
                    cx,
                )
                .child(
                    div()
                        .debug_selector(|| "test-card-row-a".to_string())
                        .child("A"),
                )
                .child(plain_separator().debug_selector(|| "test-card-separator".to_string()))
                .child(
                    div()
                        .debug_selector(|| "test-card-row-b".to_string())
                        .child("B"),
                ),
            )
        }
    }

    /// ST-07: the shared card keeps Iced's metrics -- 10px
    /// padding, 8px radius surface, a 14px accent header icon, a
    /// 13px title and an 11px muted subtitle -- and the
    /// `item_separator` rule is a full-width 1px hairline between
    /// rows.
    #[gpui_kit::test]
    fn card_keeps_legacy_padding_icon_type_and_separator(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, vcx) = cx.add_window_view(|_window, _cx| CardFixture);
        vcx.update(|window, cx| window.render_frame(cx));

        // The standalone fixture window uses GPUI's default rem,
        // not the app's 12pt Root, so convert the design rems.
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        let card = vcx.debug_bounds("test-card").expect("card surface draws");
        let icon = vcx
            .debug_bounds("test-card-icon")
            .expect("card header icon draws");
        let title = vcx
            .debug_bounds("test-card-title")
            .expect("card title draws");
        let subtitle = vcx
            .debug_bounds("test-card-subtitle")
            .expect("card subtitle draws");
        let separator = vcx
            .debug_bounds("test-card-separator")
            .expect("card separator draws");
        let row_a = vcx.debug_bounds("test-card-row-a").expect("card row draws");

        // The icon starts after the 1px border plus the legacy
        // 10px design padding (scaled by the window's rem).
        let expected_inset = 1.0 + rem * 10.0 / 12.0;
        let inset_x = f32::from(icon.origin.x) - f32::from(card.origin.x);
        assert!(
            (f32::from(icon.origin.x) - f32::from(card.origin.x) - expected_inset).abs() <= 1.0,
            "card icon keeps the border + 10px padding inset: {inset_x} vs {expected_inset}"
        );
        // The header icon is the legacy 14px Lucide design size.
        let expected_icon = rem * 14.0 / 12.0;
        assert!(
            (f32::from(icon.size.width) - expected_icon).abs() <= 0.6
                && (f32::from(icon.size.height) - expected_icon).abs() <= 0.6,
            "card icon is the 14px design size: {:?} vs {expected_icon}",
            icon.size
        );
        // The 11px subtitle sits below the title in the header
        // column, and both start to the right of the icon.
        assert!(
            f32::from(subtitle.origin.y)
                >= f32::from(title.origin.y) + f32::from(title.size.height),
            "subtitle sits below the title"
        );
        assert!(
            f32::from(title.origin.x) > f32::from(icon.origin.x),
            "title column starts after the header icon"
        );
        // The separator is the legacy 1px full-width rule inside
        // the card's 10px padding.
        assert!(
            (f32::from(separator.size.height) - 1.0).abs() <= 0.5,
            "separator is a 1px hairline: {:?}",
            separator.size
        );
        let expected_separator = f32::from(card.size.width) - 2.0 * inset_x;
        assert!(
            (f32::from(separator.size.width) - expected_separator).abs() <= 1.0,
            "separator spans the card's inner width: {:?} vs card {:?}",
            separator.size,
            card.size
        );
        // The row after the separator keeps the card's 7px design
        // gap on both sides of the rule.
        let expected_gap = rem * 7.0 / 12.0;
        let above = f32::from(separator.origin.y)
            - f32::from(row_a.origin.y)
            - f32::from(row_a.size.height);
        assert!(
            (above - expected_gap).abs() <= 1.0,
            "row to separator gap is 7px: {above} vs {expected_gap}"
        );
    }
}
