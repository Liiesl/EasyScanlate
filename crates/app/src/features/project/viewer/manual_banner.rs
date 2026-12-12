//! The manual-mode banner (P8 visual VW-01, issue #407):
//! the GPUI port of the legacy card that replaces the
//! View|Compare pill while a manual inpaint/OCR mode is
//! active (ui/src/main_area/mode.rs manual_banner).
//!
//! Legacy geometry: a fixed 420px card, 10px padding, 10px
//! radius, a 1px translucent border and the panel
//! background, pinned to the centre-top of the main area
//! with an 8px inset. Content: the mode title, the drag
//! instructions, the selection count and Start / Reset /
//! Cancel actions.
//!
//! A value-like RenderOnce (coding-guides: controlled
//! values, RenderOnce for value-like elements): the caller
//! supplies the current mode, the editor-owned selection
//! count and the bulk-busy gate, and every button reports
//! its intent back to the owner (the ViewerPanel, reached
//! through the ProjectEditor subscription). No manual state
//! is duplicated here.
//!
//! The sizes are the Iced base-scale values (scale::s at the
//! default 12pt); the separate UI-zoom pass (#TH-01) owns
//! re-deriving viewer chrome from rem.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::features::project::toolbar::ManualToolMode;
use crate::shell::theme::{manual_banner_border, manual_banner_muted, panel_bg, panel_text};

/// Debug selector for the banner card.
pub const MANUAL_BANNER_SELECTOR: &str = "viewer-manual-banner";
/// Debug selector for the Start Inpaint/OCR action.
pub const MANUAL_BANNER_START_SELECTOR: &str = "viewer-manual-banner-start";
/// Debug selector for the Reset action.
pub const MANUAL_BANNER_RESET_SELECTOR: &str = "viewer-manual-banner-reset";
/// Debug selector for the Cancel action.
pub const MANUAL_BANNER_CANCEL_SELECTOR: &str = "viewer-manual-banner-cancel";

/// Banner width in px (legacy scale::s(420) card).
pub const MANUAL_BANNER_WIDTH: f32 = 420.0;
/// Card padding in px (legacy padding 10).
pub const MANUAL_BANNER_PADDING: f32 = 10.0;
/// Card corner radius in px (legacy rounded 10).
pub const MANUAL_BANNER_RADIUS: f32 = 10.0;
/// Top inset around the card in px (legacy container padding 8).
pub const MANUAL_BANNER_INSET: f32 = 8.0;

/// Legacy title line for the active manual mode.
pub fn manual_banner_title(mode: ManualToolMode) -> &'static str {
    match mode {
        ManualToolMode::Inpaint => "Manual Inpaint Mode",
        ManualToolMode::Ocr => "Manual OCR Mode",
        ManualToolMode::None => "",
    }
}

/// Legacy instruction line for the active manual mode.
pub fn manual_banner_description(mode: ManualToolMode) -> &'static str {
    match mode {
        ManualToolMode::Inpaint => {
            "Drag on the image to select areas to inpaint \u{2022} Multiple selections"
        }
        ManualToolMode::Ocr => {
            "Drag on the image to select text areas to OCR \u{2022} Multiple selections"
        }
        ManualToolMode::None => "",
    }
}

/// Legacy selection count label ("No selections", "1 selection",
/// "N selections").
pub fn manual_selection_label(count: usize) -> SharedString {
    match count {
        0 => SharedString::from("No selections"),
        1 => SharedString::from("1 selection"),
        count => format!("{count} selections").into(),
    }
}

/// Legacy Start action label carrying the pending selection count.
pub fn manual_start_label(mode: ManualToolMode, count: usize) -> SharedString {
    match mode {
        ManualToolMode::Inpaint => format!("Start Inpaint ({count})").into(),
        ManualToolMode::Ocr => format!("Start OCR ({count})").into(),
        ManualToolMode::None => SharedString::from("Start"),
    }
}

/// The floating manual-mode banner: title, instructions,
/// selection count and Start / Reset / Cancel, over the
/// current editor-owned state.
#[derive(IntoElement)]
pub struct ManualBanner {
    mode: ManualToolMode,
    selection_count: usize,
    busy: bool,
    on_start: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    on_reset: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    on_cancel: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
}

impl ManualBanner {
    pub fn new(
        mode: ManualToolMode,
        selection_count: usize,
        busy: bool,
        on_start: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        on_reset: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        on_cancel: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    ) -> Self {
        Self {
            mode,
            selection_count,
            busy,
            on_start,
            on_reset,
            on_cancel,
        }
    }
}

impl RenderOnce for ManualBanner {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // Legacy on_press_maybe gates: Start needs a selection
        // and no bulk run; Reset needs a selection; Cancel is
        // always available so the user can leave the mode.
        let can_start = self.selection_count > 0 && !self.busy;
        let can_reset = self.selection_count > 0;

        let mut start = Button::new("viewer-manual-banner-start")
            .small()
            .label(manual_start_label(self.mode, self.selection_count))
            .disabled(!can_start);
        if can_start {
            let handler = self.on_start.clone();
            start = start.on_click(move |event, window, cx| handler(event, window, cx));
        }

        let mut reset = Button::new("viewer-manual-banner-reset")
            .small()
            .label("Reset")
            .disabled(!can_reset);
        if can_reset {
            let handler = self.on_reset.clone();
            reset = reset.on_click(move |event, window, cx| handler(event, window, cx));
        }

        let cancel_handler = self.on_cancel.clone();

        // The id turns the card into a stateful element so the
        // accessible label has a named group to attach to.
        div()
            .id("viewer-manual-banner-card")
            .debug_selector(|| MANUAL_BANNER_SELECTOR.to_string())
            .w(px(MANUAL_BANNER_WIDTH))
            .p(px(MANUAL_BANNER_PADDING))
            .rounded(px(MANUAL_BANNER_RADIUS))
            .bg(panel_bg())
            .border_1()
            .border_color(manual_banner_border())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .aria_label(manual_banner_title(self.mode))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(panel_text())
                    .child(manual_banner_title(self.mode)),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(manual_banner_muted())
                    .child(manual_banner_description(self.mode)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.0))
                            .text_color(panel_text())
                            .child(manual_selection_label(self.selection_count)),
                    )
                    .child(
                        div()
                            .debug_selector(|| MANUAL_BANNER_START_SELECTOR.to_string())
                            .child(start),
                    )
                    .child(
                        div()
                            .debug_selector(|| MANUAL_BANNER_RESET_SELECTOR.to_string())
                            .child(reset),
                    )
                    .child(
                        div()
                            .debug_selector(|| MANUAL_BANNER_CANCEL_SELECTOR.to_string())
                            .child(
                                Button::new("viewer-manual-banner-cancel")
                                    .small()
                                    .label("Cancel")
                                    .on_click(move |event, window, cx| {
                                        cancel_handler(event, window, cx)
                                    }),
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

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
    };

    use super::{
        MANUAL_BANNER_CANCEL_SELECTOR, MANUAL_BANNER_RESET_SELECTOR, MANUAL_BANNER_SELECTOR,
        MANUAL_BANNER_START_SELECTOR, MANUAL_BANNER_WIDTH, ManualBanner,
        manual_banner_description, manual_banner_title, manual_selection_label,
        manual_start_label,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::toolbar::ManualToolMode;

    #[test]
    fn labels_match_the_legacy_banner_copy() {
        assert_eq!(
            manual_banner_title(ManualToolMode::Inpaint),
            "Manual Inpaint Mode"
        );
        assert_eq!(manual_banner_title(ManualToolMode::Ocr), "Manual OCR Mode");
        assert_eq!(
            manual_banner_description(ManualToolMode::Inpaint),
            "Drag on the image to select areas to inpaint \u{2022} Multiple selections"
        );
        assert_eq!(
            manual_banner_description(ManualToolMode::Ocr),
            "Drag on the image to select text areas to OCR \u{2022} Multiple selections"
        );
        assert_eq!(manual_selection_label(0).as_str(), "No selections");
        assert_eq!(manual_selection_label(1).as_str(), "1 selection");
        assert_eq!(manual_selection_label(3).as_str(), "3 selections");
        assert_eq!(
            manual_start_label(ManualToolMode::Inpaint, 2).as_str(),
            "Start Inpaint (2)"
        );
        assert_eq!(
            manual_start_label(ManualToolMode::Ocr, 0).as_str(),
            "Start OCR (0)"
        );
    }

    /// Test host: renders the banner over a fixed snapshot and
    /// records every action the banner reports, in order.
    struct BannerHost {
        mode: ManualToolMode,
        selection_count: usize,
        busy: bool,
        recorded: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for BannerHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let recorded = self.recorded.clone();
            let start_recorded = recorded.clone();
            let reset_recorded = recorded.clone();
            div()
                .w(px(640.0))
                .h(px(180.0))
                .child(ManualBanner::new(
                    self.mode,
                    self.selection_count,
                    self.busy,
                    Rc::new(move |_event, _window, _cx| {
                        start_recorded.borrow_mut().push("start");
                    }),
                    Rc::new(move |_event, _window, _cx| {
                        reset_recorded.borrow_mut().push("reset");
                    }),
                    Rc::new(move |_event, _window, _cx| {
                        recorded.borrow_mut().push("cancel");
                    }),
                ))
        }
    }

    fn mount<'a>(
        cx: &'a mut TestAppContext,
        mode: ManualToolMode,
        selection_count: usize,
        busy: bool,
    ) -> (Rc<RefCell<Vec<&'static str>>>, &'a mut VisualTestContext) {
        let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| BannerHost {
            mode,
            selection_count,
            busy,
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        (recorded, vcx)
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) -> bool {
        let Some(bounds) = cx.debug_bounds(selector) else {
            return false;
        };
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        true
    }

    /// Acceptance (visual): the banner draws as the legacy
    /// 420px card and every action reports its intent.
    #[gpui_kit::test]
    fn banner_renders_and_dispatches_start_reset_cancel(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (recorded, vcx) = mount(cx, ManualToolMode::Inpaint, 2, false);
        let bounds = vcx
            .debug_bounds(MANUAL_BANNER_SELECTOR)
            .expect("banner is drawn");
        let width = f32::from(bounds.size.width);
        assert!(
            (width - MANUAL_BANNER_WIDTH).abs() <= 2.0,
            "banner is the legacy 420px card: {width}"
        );
        assert!(f32::from(bounds.size.height) > 0.0, "card has height");
        assert!(click_selector(vcx, MANUAL_BANNER_START_SELECTOR));
        assert!(click_selector(vcx, MANUAL_BANNER_RESET_SELECTOR));
        assert!(click_selector(vcx, MANUAL_BANNER_CANCEL_SELECTOR));
        assert_eq!(recorded.borrow().as_slice(), ["start", "reset", "cancel"]);
    }

    /// Legacy disabled gates: no Start or Reset without a
    /// selection; Cancel always reports so the mode is
    /// escapable.
    #[gpui_kit::test]
    fn banner_gates_start_and_reset_without_selection(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (recorded, vcx) = mount(cx, ManualToolMode::Ocr, 0, false);
        assert!(click_selector(vcx, MANUAL_BANNER_START_SELECTOR));
        assert!(click_selector(vcx, MANUAL_BANNER_RESET_SELECTOR));
        assert!(click_selector(vcx, MANUAL_BANNER_CANCEL_SELECTOR));
        assert_eq!(recorded.borrow().as_slice(), ["cancel"]);
    }

    /// Legacy busy gate: a bulk run blocks Start but not Reset,
    /// so the pending spans can still be discarded mid-run.
    #[gpui_kit::test]
    fn banner_blocks_start_while_busy(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (recorded, vcx) = mount(cx, ManualToolMode::Ocr, 2, true);
        assert!(click_selector(vcx, MANUAL_BANNER_START_SELECTOR));
        assert!(click_selector(vcx, MANUAL_BANNER_RESET_SELECTOR));
        assert_eq!(
            recorded.borrow().as_slice(),
            ["reset"],
            "busy blocks Start only"
        );
    }
}
