//! Shared segmented "pill" primitive (P8 visual TH-04).
//!
//! Legacy Iced's `segmented_group` (`ui/src/segmented.rs:215-227`)
//! is a bordered well: `INPUT_BG` fill, a 1px `BORDER` edge, 4px
//! radius, 2px inner padding and 2px between segments. The GPUI
//! port wrapped bare kit TabBars/buttons in the page row, so the
//! surface disappeared. [`SegmentedGroup`] restores that well;
//! [`segment_button`] paints one Iced-style segment inside it
//! (accent text on the panel fill while active, transparent over
//! the well while idle, panel hover/pressed feedback).
//!
//! Every value is a design rem (`theme::design_rems`), not kit px,
//! so the pill follows the `ui_font_size` zoom exactly like the
//! legacy `scale::s` calls (TH-01).

use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::*;

use crate::shell::theme::{
    design_rems, input_bg, panel_bg, panel_border, panel_hover, panel_muted, panel_pressed,
    panel_text,
};

/// Iced group inner padding (`scale::s(2)`).
pub(crate) const SEGMENTED_GROUP_PADDING: Rems = design_rems(2.0);
/// Iced spacing between segments (`scale::s(2)`).
pub(crate) const SEGMENTED_GROUP_GAP: Rems = design_rems(2.0);
/// Iced group corner radius (`scale::s(4)`).
pub(crate) const SEGMENTED_GROUP_RADIUS: Rems = design_rems(4.0);
/// Iced group hairline border (`scale::s(1)`).
pub(crate) const SEGMENTED_GROUP_BORDER: Rems = design_rems(1.0);

/// A bordered `INPUT_BG` well holding equal-width segments.
#[derive(Default, IntoElement)]
pub(crate) struct SegmentedGroup {
    selector: Option<&'static str>,
    children: Vec<AnyElement>,
}

impl SegmentedGroup {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Test/debug selector for the group surface.
    pub(crate) fn debug_selector(mut self, selector: &'static str) -> Self {
        self.selector = Some(selector);
        self
    }

    pub(crate) fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
}

impl RenderOnce for SegmentedGroup {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let group = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .gap(SEGMENTED_GROUP_GAP)
            .p(SEGMENTED_GROUP_PADDING)
            .bg(input_bg())
            .border(SEGMENTED_GROUP_BORDER)
            .border_color(panel_border())
            .rounded(SEGMENTED_GROUP_RADIUS);
        let group = match self.selector {
            Some(selector) => group.debug_selector(move || selector.to_string()),
            None => group,
        };
        group.children(self.children)
    }
}

/// One Iced-style segment cell: the caller adds the label/icon,
/// tooltip and click handler. Active cells use the accent over the
/// panel fill (the legacy selected segment); idle cells stay
/// transparent so the group's `INPUT_BG` well shows through.
pub(crate) fn segment_button(
    id: &'static str,
    active: bool,
    enabled: bool,
    cx: &App,
) -> Button {
    let foreground = if active {
        cx.theme().primary
    } else if !enabled {
        panel_muted()
    } else {
        panel_text()
    };
    let button = Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(foreground)
                .hover(panel_hover())
                .active(panel_pressed()),
        )
        .small()
        // Iced segments have no horizontal padding (`padding: [y, 0]`).
        .px(px(0.0))
        .rounded(px(0.0))
        .selected(active)
        .disabled(!enabled)
        .text_color(foreground);
    if active {
        // The selected segment keeps Iced's PANEL_BG fill instead of
        // the kit's stock selected-button token.
        button.bg(panel_bg())
    } else {
        button
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
        ParentElement as _, Render, Styled as _, TestAppContext, Window, div, px,
    };

    use super::{SEGMENTED_GROUP_GAP, SEGMENTED_GROUP_PADDING, SegmentedGroup, segment_button};
    use crate::bootstrap::init_app;

    const GROUP_SELECTOR: &str = "segmented-group-test-well";
    const FIRST_SELECTOR: &str = "segmented-group-test-first";
    const SECOND_SELECTOR: &str = "segmented-group-test-second";

    struct GroupHost {
        hits: Rc<RefCell<Vec<usize>>>,
    }

    impl Render for GroupHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let first = self.hits.clone();
            let second = self.hits.clone();
            div()
                .w(px(320.0))
                .h(px(120.0))
                .p(px(20.0))
                .child(
                    SegmentedGroup::new()
                        .debug_selector(GROUP_SELECTOR)
                        .child(
                            div()
                                .debug_selector(|| FIRST_SELECTOR.to_string())
                                .flex_1()
                                .min_w_0()
                                .child(
                                    segment_button("segmented-test-first", false, true, cx)
                                        .w_full()
                                        .on_click(move |_event, _window, _cx| {
                                            first.borrow_mut().push(0);
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(|| SECOND_SELECTOR.to_string())
                                .flex_1()
                                .min_w_0()
                                .child(
                                    segment_button("segmented-test-second", true, true, cx)
                                        .w_full()
                                        .on_click(move |_event, _window, _cx| {
                                            second.borrow_mut().push(1);
                                        }),
                                ),
                        ),
                )
        }
    }

    /// Acceptance (TH-04): the group draws the Iced well around
    /// equal-width, 2px-spaced segments, and the segments stay
    /// interactive.
    #[gpui_kit::test]
    fn group_paints_iced_well_and_reports_clicks(cx: &mut TestAppContext) {
        cx.update(init_app);
        let hits = Rc::new(RefCell::new(Vec::new()));
        let host_hits = hits.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| GroupHost { hits: host_hits });
        // Design rems resolve against the app's 12pt base font.
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let group = vcx
            .debug_bounds(GROUP_SELECTOR)
            .expect("group well is drawn");
        let first = vcx
            .debug_bounds(FIRST_SELECTOR)
            .expect("first segment is drawn");
        let second = vcx
            .debug_bounds(SECOND_SELECTOR)
            .expect("second segment is drawn");

        let padding = SEGMENTED_GROUP_PADDING.0 * 12.0;
        let gap = SEGMENTED_GROUP_GAP.0 * 12.0;
        let first_inset = f32::from(first.origin.x) - f32::from(group.origin.x);
        assert!(
            first_inset >= padding && first_inset <= padding + 1.5,
            "segment starts inside the 2px well padding and 1px border: {first_inset}"
        );
        let actual_gap = f32::from(second.origin.x)
            - (f32::from(first.origin.x) + f32::from(first.size.width));
        assert!(
            (actual_gap - gap).abs() < 0.5,
            "segments are separated by the 2px group gap: {actual_gap}"
        );
        let width_delta = (f32::from(first.size.width) - f32::from(second.size.width)).abs();
        assert!(
            width_delta < 0.5,
            "the two segments share the row equally: {width_delta}"
        );
        assert!(
            f32::from(group.size.height) >= f32::from(first.size.height) + padding * 2.0,
            "the well wraps the segments with its 2px padding"
        );

        let second_center = second.center();
        vcx.simulate_mouse_down(second_center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(second_center, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            hits.borrow().as_slice(),
            [1],
            "the right segment reports its index"
        );

        let first_center = first.center();
        vcx.simulate_mouse_down(first_center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(first_center, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert_eq!(
            hits.borrow().as_slice(),
            [1, 0],
            "the left segment reports its index"
        );
    }
}