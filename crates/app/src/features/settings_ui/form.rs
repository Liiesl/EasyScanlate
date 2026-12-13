//! The settings form-row primitive (visual parity ST-08,
//! `ui/src/settings.rs:408-421`).
//!
//! Iced laid every settings field out through one `field_row`: a
//! fixed `scale::s(160.0)` label column carrying a 12px white label,
//! an 8px gap, then the control at its intrinsic width, all
//! vertically centered; `helper_text` put an 11px muted line on the
//! next row. The GPUI port stacked labels above full-width controls
//! (or floated a 176px control to the right edge), left labels at
//! body size and flattened the label/helper hierarchy, so the
//! aligned label/control spine was lost and the cards grew taller.
//!
//! `field_row` restores that one spine and `helper_text` the 11px
//! helper. Both are design rems (legacy `scale::s`), so a
//! `ui_font_size` change scales the column, gap and type together
//! (visual parity TH-01). The row, label and control slots carry
//! stable debug selectors (`<id>`, `<id>-label`, `<id>-control`)
//! so interaction tests can measure the restored columns without
//! reaching into styling.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, Div, InteractiveElement as _, IntoElement, ParentElement as _, Rems, SharedString,
    Styled as _, div,
};

use crate::shell::theme::{TEXT_LABEL, design_rems};

/// Legacy `field_row` label column: `scale::s(160.0)`.
pub(crate) const LABEL_COLUMN: Rems = design_rems(160.);
/// Legacy `field_row` label: `scale::s(12.0)`.
pub(crate) const LABEL_SIZE: Rems = design_rems(12.);
/// Legacy `field_row` gap between the label column and the control.
pub(crate) const ROW_GAP: Rems = design_rems(8.);

/// One settings form row: a fixed 160 design-rem label column, an
/// 8 design-rem gap, then the control slot. The row centers the
/// label and control vertically; the slot takes the remaining
/// width, so intrinsic controls start on the label spine and
/// full-width controls (dropdowns) fill the rest.
pub(crate) fn field_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let row_id = String::from(&*id);
    let label_id = format!("{}-label", &*id);
    let control_id = format!("{}-control", &*id);
    div()
        .debug_selector(move || row_id.clone())
        .flex()
        .items_center()
        .gap(ROW_GAP)
        .child(
            div()
                .debug_selector(move || label_id.clone())
                .w(LABEL_COLUMN)
                .flex_shrink_0()
                .text_size(LABEL_SIZE)
                .child(label),
        )
        .child(
            div()
                .debug_selector(move || control_id.clone())
                .flex_1()
                .min_w_0()
                .child(control),
        )
}

/// The legacy `helper_text`: an 11px muted line on the row below its
/// control, starting on the card's leading edge.
pub(crate) fn helper_text(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let text: SharedString = text.into();
    let id: SharedString = id.into();
    let id = String::from(&*id);
    div()
        .debug_selector(move || id.clone())
        .text_size(TEXT_LABEL)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
        TestAppContext, VisualTestContext, div, px, white,
    };

    use super::*;

    struct FormFixture;

    impl Render for FormFixture {
        fn render(
            &mut self,
            _window: &mut gpui_kit::Window,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            div()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field_row(
                    "st08-row",
                    "Detection workers",
                    div()
                        .debug_selector(|| "st08-control".to_string())
                        .w(px(80.))
                        .h(px(24.))
                        .bg(white().opacity(0.12)),
                ))
                .child(helper_text(
                    "st08-helper",
                    "How many regions we detect at once.",
                    cx,
                ))
                .child(
                    div()
                        .debug_selector(|| "st08-role-12".to_string())
                        .text_size(LABEL_SIZE)
                        .child("Label role"),
                )
                .child(
                    div()
                        .debug_selector(|| "st08-role-11".to_string())
                        .text_size(TEXT_LABEL)
                        .child("Helper role"),
                )
        }
    }

    /// ST-08: the row keeps Iced's 160px label column, 8px gap to the
    /// control, vertical center line, a 12px label and an 11px muted
    /// helper that starts on the card's leading edge.
    #[gpui_kit::test]
    fn field_row_keeps_the_legacy_label_spine(cx: &mut TestAppContext) {
        // add_window_view hands back a borrowed VisualTestContext,
        // so the setup expands at each test (Advanced/Inpaint
        // precedent) instead of returning it from a helper.
        cx.update(crate::bootstrap::init_app);
        let (_view, vcx) = cx.add_window_view(|_window, _cx| FormFixture);
        vcx.update(|window, cx| window.render_frame(cx));
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));

        // The standalone fixture window uses GPUI's default rem,
        // not the app's 12pt Root, so convert the design rems.
        let row = vcx.debug_bounds("st08-row").expect("row draws");
        let label = vcx
            .debug_bounds("st08-row-label")
            .expect("label column draws");
        let slot = vcx
            .debug_bounds("st08-row-control")
            .expect("control slot draws");
        let control = vcx
            .debug_bounds("st08-control")
            .expect("control draws");
        let helper = vcx
            .debug_bounds("st08-helper")
            .expect("helper draws");
        let role_12 = vcx
            .debug_bounds("st08-role-12")
            .expect("12px role probe draws");
        let role_11 = vcx
            .debug_bounds("st08-role-11")
            .expect("11px role probe draws");

        // The label column is the legacy fixed 160px design width
        // and starts on the row's leading edge.
        let expected_column = rem * 160.0 / 12.0;
        assert!(
            (f32::from(label.size.width) - expected_column).abs() <= 0.6,
            "label column is the 160px design width: {:?} vs {expected_column}",
            label.size
        );
        assert!(
            (f32::from(label.origin.x) - f32::from(row.origin.x)).abs() <= 0.5,
            "label starts on the row's leading edge"
        );

        // The control slot follows after the legacy 8px gap, and the
        // control itself starts on that spine (not right-aligned).
        let expected_gap = rem * 8.0 / 12.0;
        let gap = f32::from(slot.origin.x)
            - (f32::from(label.origin.x) + f32::from(label.size.width));
        assert!(
            (gap - expected_gap).abs() <= 0.6,
            "label column to control gap is 8px: {gap} vs {expected_gap}"
        );
        assert!(
            (f32::from(control.origin.x) - f32::from(slot.origin.x)).abs() <= 0.5,
            "control sits at the start of its slot"
        );

        // Label and control share one vertical center line.
        let label_center =
            f32::from(label.origin.y) + f32::from(label.size.height) / 2.0;
        let control_center =
            f32::from(slot.origin.y) + f32::from(slot.size.height) / 2.0;
        assert!(
            (label_center - control_center).abs() <= 1.0,
            "label and control share a center line: {label_center} vs {control_center}"
        );

        // The label is the legacy 12px role and the helper the 11px
        // one (the kit's default body size would be larger).
        assert!(
            (f32::from(label.size.height) - f32::from(role_12.size.height)).abs()
                <= 0.6,
            "label uses the 12px role: {:?} vs {:?}",
            label.size,
            role_12.size
        );
        assert!(
            (f32::from(helper.size.height) - f32::from(role_11.size.height)).abs()
                <= 0.6,
            "helper uses the 11px role: {:?} vs {:?}",
            helper.size,
            role_11.size
        );
        assert!(
            f32::from(label.size.height) > f32::from(helper.size.height),
            "label outranks the helper in type size"
        );

        // The helper goes on the next line, on the card's leading
        // edge, so the row and its help form one reading block.
        assert!(
            (f32::from(helper.origin.x) - f32::from(row.origin.x)).abs() <= 0.5,
            "helper starts on the row's leading edge"
        );
        assert!(
            f32::from(helper.origin.y)
                >= f32::from(row.origin.y) + f32::from(row.size.height),
            "helper sits below the row"
        );
    }

    /// ST-08 zoom: the label column, gap and both type roles stay on
    /// the rem anchor, so a 12 -> 24 base doubles the whole spine
    /// instead of leaving a fixed column behind.
    #[gpui_kit::test]
    fn field_row_keeps_the_spine_on_the_rem_anchor(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, vcx) = cx.add_window_view(|_window, _cx| FormFixture);
        let measure = |vcx: &mut VisualTestContext, rem: f32| {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
            let label = vcx
                .debug_bounds("st08-row-label")
                .expect("label column draws");
            let slot = vcx
                .debug_bounds("st08-row-control")
                .expect("control slot draws");
            let helper = vcx
                .debug_bounds("st08-helper")
                .expect("helper draws");
            let gap = f32::from(slot.origin.x)
                - (f32::from(label.origin.x) + f32::from(label.size.width));
            (
                f32::from(label.size.width),
                gap,
                f32::from(label.size.height),
                f32::from(helper.size.height),
            )
        };

        let (column_12, gap_12, label_12, helper_12) = measure(&mut *vcx, 12.0);
        let (column_24, gap_24, label_24, helper_24) = measure(&mut *vcx, 24.0);
        assert!(
            (column_24 / column_12 - 2.0).abs() < 0.02,
            "24px base doubles the label column: {column_24} vs {column_12}"
        );
        assert!(
            (gap_24 / gap_12 - 2.0).abs() < 0.05,
            "24px base doubles the row gap: {gap_24} vs {gap_12}"
        );
        assert!(
            (label_24 / label_12 - 2.0).abs() < 0.05,
            "24px base doubles the label type: {label_24} vs {label_12}"
        );
        assert!(
            (helper_24 / helper_12 - 2.0).abs() < 0.05,
            "24px base doubles the helper type: {helper_24} vs {helper_12}"
        );
    }
}
