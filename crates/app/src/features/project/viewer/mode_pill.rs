//! The View|Compare mode pill (issue #144, plan 8):
//! the GPUI port of the legacy floating mode switcher
//! (ui/src/main_area/mode.rs view_compare_pill), pinned
//! to the centre-top of the viewer by the hosting panel.
//!
//! A value-like RenderOnce (coding-guides: controlled
//! values, RenderOnce for value-like elements): the
//! caller supplies the current CompareConfig, the pill
//! reports the requested mode, and the owner (the
//! ProjectEditor, reached through the ViewerPanel event)
//! alone decides what a switch means. No mode state is
//! duplicated here -- the selected tab is derived from
//! the config every frame, so a mode change from the
//! menu or a command re-renders the pill selected
//! without any pill-side bookkeeping.
//!
//! Legacy geometry: a fixed 180px-wide segmented pill
//! with 6px padding (mode.rs scale::s(180) / padding 6),
//! centred over the main area. The segmented TabBar is
//! the kit pattern the results panel mode switch already
//! uses (panels/results/modes.rs).
//!
//! Manual modes hide the tabs entirely (legacy: the
//! pill is replaced by the manual banner -- ManualBanner
//! owns that surface since #407, and the editor swaps the
//! two before this pill is built. The pill keeps an inert
//! empty slot for direct hosts, and CompareConfig::
//! effective_mode forces View, so there is nothing to
//! switch).
//!
//! Reduced motion: the pill owns no clock. The segmented
//! indicator is kit/Base motion, which snaps to its
//! target with no animated frames when the App
//! reduce-motion preference is set (gpui-guide
//! animation.md), and the mode transition itself is an
//! instant layout change (the legacy row appears on the
//! next frame, unanimated) -- so a switch lands at its
//! final geometry with or without motion. The visual
//! test sets the preference and asserts the switch
//! still reports immediately.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;

use super::super::commands::EditorViewMode;
use super::compare::CompareConfig;
use crate::shell::segmented::SegmentedGroup;
use crate::shell::theme::design_rems;

/// Debug selector for the pill surface.
pub const MODE_PILL_SELECTOR: &str = "viewer-mode-pill";
/// Debug selector for the bordered segmented well inside the pill.
pub const MODE_PILL_GROUP_SELECTOR: &str = "viewer-mode-pill-group";

/// Pill width as a rem (legacy scale::s(180) container).
pub const MODE_PILL_WIDTH: Rems = design_rems(180.0);
/// Pill container padding as a rem (legacy scale::s(6)).
pub const MODE_PILL_PADDING: Rems = design_rems(6.0);

/// TabBar index of a mode in the segmented pill.
pub fn mode_index(mode: EditorViewMode) -> usize {
    match mode {
        EditorViewMode::View => 0,
        EditorViewMode::Compare => 1,
    }
}

/// The mode named by a pill tab index, if valid.
pub fn mode_for_index(ix: usize) -> Option<EditorViewMode> {
    match ix {
        0 => Some(EditorViewMode::View),
        1 => Some(EditorViewMode::Compare),
        _ => None,
    }
}

/// The floating View|Compare pill: a value-like
/// RenderOnce built from the current config each frame.
/// Clicks report the requested mode to the owner.
#[derive(IntoElement)]
pub struct ModePill {
    config: CompareConfig,
    on_mode_change: Rc<dyn Fn(EditorViewMode, &mut Window, &mut App) + 'static>,
}

impl ModePill {
    pub fn new(
        config: CompareConfig,
        on_mode_change: Rc<dyn Fn(EditorViewMode, &mut Window, &mut App) + 'static>,
    ) -> Self {
        Self {
            config,
            on_mode_change,
        }
    }
}

impl RenderOnce for ModePill {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Manual mode: the pill is replaced by the
        // manual banner (#143). Render an empty slot so
        // the host layout (centre-top overlay) is
        // unchanged and there is no tab to click.
        if self.config.manual_active {
            return div()
                .debug_selector(|| MODE_PILL_SELECTOR.to_string())
                .w(MODE_PILL_WIDTH)
                .into_any_element();
        }
        let handler = self.on_mode_change.clone();
        let active_ix = mode_index(self.config.effective_mode());
        let active = cx.theme().primary;
        let idle = cx.theme().foreground;
        let tab_label = |ix: usize, label: &'static str| {
            div()
                .text_size(design_rems(12.0))
                .text_color(if ix == active_ix { active } else { idle })
                .child(label)
        };
        div()
            .debug_selector(|| MODE_PILL_SELECTOR.to_string())
            .w(MODE_PILL_WIDTH)
            .p(MODE_PILL_PADDING)
            .child(
                SegmentedGroup::new()
                    .debug_selector(MODE_PILL_GROUP_SELECTOR)
                    .child(
                        TabBar::new("viewer-mode-pill")
                            .w_full()
                            .segmented()
                            // Iced's segmented_group is the only
                            // surface: the bar itself is transparent
                            // inside the shared INPUT_BG well.
                            .bg(cx.theme().transparent)
                            .px(px(0.0))
                            .last_empty_space(div())
                            .selected_index(active_ix)
                            .on_click(move |ix, window, cx| {
                                if let Some(mode) = mode_for_index(*ix) {
                                    handler(mode, window, cx);
                                }
                            })
                            .child(
                                Tab::new()
                                    .flex_1()
                                    .aria_label("View")
                                    .child(tab_label(0, "View")),
                            )
                            .child(
                                Tab::new()
                                    .flex_1()
                                    .aria_label("Compare")
                                    .child(tab_label(1, "Compare")),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{
        AppContext as _, Context, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
    };
    use gpui_kit::test::TestWindowExt as _;

    use super::{
        MODE_PILL_GROUP_SELECTOR, MODE_PILL_SELECTOR, ModePill, mode_for_index, mode_index,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::commands::EditorViewMode;
    use crate::features::project::viewer::compare::CompareConfig;

    /// Test host: records every requested mode, in order.
    struct PillHost {
        config: CompareConfig,
        recorded: Rc<RefCell<Vec<EditorViewMode>>>,
    }

    impl Render for PillHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let recorded = self.recorded.clone();
            div()
                .w(px(360.0))
                .h(px(120.0))
                .child(ModePill::new(
                    self.config,
                    Rc::new(move |mode, _window, _cx| {
                        recorded.borrow_mut().push(mode);
                    }),
                ))
                .into_any_element()
        }
    }

    fn click_pill_segment(cx: &mut VisualTestContext, compare: bool) {
        let bounds = cx
            .debug_bounds(MODE_PILL_SELECTOR)
            .expect("pill is drawn");
        // Segments are centred halves of the pill (the
        // toolbar manual-group quarter precedent): the
        // left quarter is View, the right quarter Compare.
        let quarter = if compare { 0.75 } else { 0.25 };
        let target = point(
            px(f32::from(bounds.origin.x) + f32::from(bounds.size.width) * quarter),
            bounds.center().y,
        );
        cx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    }

    fn mount<'a>(
        cx: &'a mut TestAppContext,
        config: CompareConfig,
    ) -> (Rc<RefCell<Vec<EditorViewMode>>>, &'a mut VisualTestContext) {
        let recorded: Rc<RefCell<Vec<EditorViewMode>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| PillHost {
            config,
            recorded: host_recorded,
        });
        // Match the application's 12pt base font: the pill geometry is
        // rem-based (legacy scale::s), and an unset test window would
        // otherwise resolve it against GPUI's 16px default.
        vcx.update(|window, _cx| window.set_rem_size(px(12.)));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        (recorded, vcx)
    }

    #[test]
    fn mode_index_round_trips_and_rejects_unknown_tabs() {
        assert_eq!(mode_index(EditorViewMode::View), 0);
        assert_eq!(mode_index(EditorViewMode::Compare), 1);
        assert_eq!(mode_for_index(0), Some(EditorViewMode::View));
        assert_eq!(mode_for_index(1), Some(EditorViewMode::Compare));
        assert_eq!(mode_for_index(2), None);
    }

    /// Acceptance (visual): the mounted pill reports
    /// Compare from its right segment and View from its
    /// left, over a drawn positive-size surface.
    #[gpui_kit::test]
    fn mode_pill_reports_view_and_compare(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (recorded, mut vcx) = mount(cx, CompareConfig::default());
        let bounds = vcx
            .debug_bounds(MODE_PILL_SELECTOR)
            .expect("pill is drawn");
        assert!(
            f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
            "pill has positive size: {bounds:?}"
        );
        // TH-04: the pill holds the bordered segmented well, inset by
        // the legacy 6px container padding.
        let group = vcx
            .debug_bounds(MODE_PILL_GROUP_SELECTOR)
            .expect("pill group well is drawn");
        assert!(
            f32::from(group.size.width) > 0.0 && f32::from(group.size.height) > 0.0,
            "group well has positive size: {group:?}"
        );
        assert!(
            f32::from(group.size.width) < f32::from(bounds.size.width),
            "the well sits inside the pill's padding: {group:?} in {bounds:?}"
        );
        click_pill_segment(vcx, true);
        click_pill_segment(vcx, false);
        vcx.run_until_parked();
        assert_eq!(
            recorded.borrow().as_slice(),
            [EditorViewMode::Compare, EditorViewMode::View]
        );
    }

    /// Acceptance (visual, reduced motion): with the App
    /// reduce-motion preference set, the pill owns no
    /// animated transition -- clicking still reports the
    /// mode immediately and the switch lands at its
    /// final state with no motion frames required.
    #[gpui_kit::test]
    fn mode_pill_switches_without_motion_when_reduced(cx: &mut TestAppContext) {
        cx.update(init_app);
        cx.update(|app| app.set_reduce_motion(true));
        let reduced = cx.update(|app| app.reduce_motion());
        assert!(reduced, "reduce-motion preference is set for this test");
        let (recorded, mut vcx) = mount(cx, CompareConfig::default());
        click_pill_segment(vcx, true);
        vcx.run_until_parked();
        assert_eq!(
            recorded.borrow().as_slice(),
            [EditorViewMode::Compare],
            "reduced motion still switches modes immediately"
        );
    }

    /// Manual mode hides the tabs: clicking where the
    /// Compare segment would be reports nothing (the
    /// banner surface is #143; the effective mode is
    /// forced View in compare.rs).
    #[gpui_kit::test]
    fn mode_pill_is_inert_while_manual_active(cx: &mut TestAppContext) {
        cx.update(init_app);
        let config = CompareConfig {
            manual_active: true,
            ..CompareConfig::default()
        };
        let (recorded, mut vcx) = mount(cx, config);
        // The pill slot sits at the host origin; the
        // Compare segment would occupy its right side.
        let target = point(px(170.0), px(15.0));
        vcx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        assert!(
            recorded.borrow().is_empty(),
            "no tabs to click while manual mode replaced the pill"
        );
    }
}