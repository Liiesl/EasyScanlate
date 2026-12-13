//! Actions bar of the project editor (issue #130, plan
//! section 8.1; legacy parity: ui/src/panel/actions.rs).
//!
//! A thin RenderOnce surface across the top of the editor: the
//! Start/Stop OCR button with its progress readout, plus the
//! model status line. The editor derives an ActionsBarSnapshot
//! from the model and the run entities (P6, #250) and
//! passes it in; the bar derives label, icon, disabled state
//! and progress from that snapshot and reports Start/Stop
//! intents out through the builder callbacks. No OCR or busy
//! state is duplicated here.
//!
//! The callbacks are the bar's dispatch seam: commands.rs
//! (#124) owns the canonical GPUI Actions, keybindings, and
//! enabled-state policy, and the editor wires these callbacks
//! to the same handlers the Actions invoke. Shortcut hints
//! arrive through the snapshot as already-formatted text (the
//! Kbd seam commands.rs owns); when a binding is absent the
//! hint is None and the tooltip is the plain Start/Stop label,
//! as in the legacy bar.
//!
//! The legacy bar also carried a Settings button; the GPUI
//! shell title bar already owns Settings (P3-06/#116), and the
//! tool rail keeps the legacy rail copy, so the bar stays the
//! Start OCR / progress row section 8.1 specifies.

use std::rc::Rc;

use gpui_kit::Rems;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;

use gpui_kit::*;

use crate::features::project::runs::availability::Availability;
use crate::features::project::toolbar::tooltip_text;
use crate::shell::theme::design_rems;

/// Debug selector for the whole actions bar surface.
pub(crate) const ACTIONS_BAR_SELECTOR: &str = "project-editor-actions-bar";
/// Debug selector wrapping the Start/Stop OCR button.
pub(crate) const OCR_BUTTON_SELECTOR: &str = "project-editor-actions-bar-ocr-button";
/// Debug selector wrapping the OCR progress readout.
pub(crate) const OCR_PROGRESS_SELECTOR: &str = "project-editor-actions-bar-ocr-progress";
/// Debug selector wrapping the actions-bar Settings button (the Iced
/// actions row carries its own gear beside the status line).
pub(crate) const ACTIONS_SETTINGS_SELECTOR: &str =
    "project-editor-actions-bar-settings";

/// Iced progress bar length (ui/src/panel/actions.rs:38-40). The bar
/// rides inside the Start/Stop button, in its content row.
const OCR_PROGRESS_LENGTH: Rems = design_rems(60.0);
/// Fixed percentage lane beside the bar: Iced reserves
/// `scale::s(38.0)` so 99 -> 100 % cannot resize the Stop button.
const OCR_PROGRESS_PERCENT_WIDTH: Rems = design_rems(38.0);

/// Pure actions-bar state, derived by the editor from the
/// model (images, status line) and the run snapshots (busy,
/// running, progress). Progress is the legacy pipeline
/// fraction in 0.0..=1.0; derivation clamps it for display.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActionsBarSnapshot {
    pub(crate) has_images: bool,
    pub(crate) bulk_busy: bool,
    pub(crate) ocr_running: bool,
    pub(crate) progress: Option<f32>,
    pub(crate) status: SharedString,
    /// This build's OCR availability (#267): a feature-off
    /// build disables Start and explains the limitation in the
    /// button tooltip instead of offering a dead action.
    pub(crate) ocr_availability: Availability,
    pub(crate) start_shortcut: Option<SharedString>,
    pub(crate) stop_shortcut: Option<SharedString>,
}

impl ActionsBarSnapshot {
    /// Idle defaults: nothing running, no progress, no
    /// shortcut hints bound yet.
    pub(crate) fn new(has_images: bool, status: impl Into<SharedString>) -> Self {
        Self {
            has_images,
            bulk_busy: false,
            ocr_running: false,
            progress: None,
            status: status.into(),
            ocr_availability: Availability::Available,
            start_shortcut: None,
            stop_shortcut: None,
        }
    }

    /// The Start button reads as Stop while a raw OCR run is
    /// active (legacy: the stop case takes the button over).
    pub(crate) fn is_stop_ocr(&self) -> bool {
        self.ocr_running
    }

    /// Legacy parity: starting needs images and no bulk run
    /// (pipeline/translate/inpaint/manual work), no run already
    /// active, and the OCR subsystem in this build (#267).
    pub(crate) fn can_start_ocr(&self) -> bool {
        self.has_images
            && !self.bulk_busy
            && !self.ocr_running
            && self.ocr_availability.is_available()
    }

    /// Stop stays enabled whenever a run is active, even if a
    /// bulk run is also reported; Start is disabled exactly
    /// when it cannot start. One derivation for the button,
    /// and the same one #124's menu/shortcut policy reads.
    pub(crate) fn is_ocr_button_disabled(&self) -> bool {
        !self.is_stop_ocr() && !self.can_start_ocr()
    }

    pub(crate) fn ocr_label(&self) -> &'static str {
        if self.is_stop_ocr() {
            "Stop OCR"
        } else {
            "Start OCR"
        }
    }

    /// Display percentage for the progress bar and its text:
    /// the fraction clamped into 0..=100. A non-finite
    /// fraction reports no progress instead of painting NaN.
    pub(crate) fn progress_percent(&self) -> Option<f32> {
        self.progress.and_then(|fraction| {
            if fraction.is_finite() {
                Some(fraction.clamp(0.0, 1.0) * 100.0)
            } else {
                None
            }
        })
    }

    pub(crate) fn ocr_tooltip(&self) -> SharedString {
        if self.is_stop_ocr() {
            return tooltip_text("Stop OCR", self.stop_shortcut.as_ref());
        }
        if let Some(message) = self.ocr_availability.message() {
            return message.into();
        }
        tooltip_text("Start OCR", self.start_shortcut.as_ref())
    }
}

/// The actions bar: Start/Stop OCR button (carrying its progress
/// readout when a run reports one) and the status line.
/// Value-like (RenderOnce): controlled snapshot in, Start/Stop
/// intent callbacks out. The click handler is attached only
/// when the corresponding action is actually available, so a
/// disabled Start button dispatches nothing by construction.
#[derive(IntoElement)]
pub(crate) struct ActionsBar {
    snapshot: ActionsBarSnapshot,
    on_start_ocr: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
    on_stop_ocr: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
    on_open_settings: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl ActionsBar {
    pub(crate) fn new(snapshot: ActionsBarSnapshot) -> Self {
        Self {
            snapshot,
            on_start_ocr: None,
            on_stop_ocr: None,
            on_open_settings: None,
        }
    }

    /// Intent for starting OCR (reported only in Start mode
    /// while starting is allowed).
    pub(crate) fn on_start_ocr<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_start_ocr = Some(Rc::new(handler));
        self
    }

    /// Intent for stopping OCR (reported only in Stop mode).
    pub(crate) fn on_stop_ocr<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_stop_ocr = Some(Rc::new(handler));
        self
    }

    /// Intent for the Settings gear at the trailing edge.
    pub(crate) fn on_open_settings<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_open_settings = Some(Rc::new(handler));
        self
    }

    fn render_ocr_button(&self) -> impl IntoElement {
        let snapshot = &self.snapshot;
        // Iced uses the neutral panel-button style here
        // (ui/src/panel/actions.rs), not a filled primary button.
        let mut button = Button::new("project-editor-start-ocr")
            .small()
            .label(snapshot.ocr_label())
            .icon(if snapshot.is_stop_ocr() {
                IconName::Square
            } else {
                IconName::Play
            })
            .tooltip(snapshot.ocr_tooltip())
            .disabled(snapshot.is_ocr_button_disabled());
        // The legacy progress bar and its percentage ride inside the
        // Start/Stop button's click surface (ui/src/panel/actions.rs:27-56),
        // so the whole readout is part of the stop target.
        if let Some(percent) = snapshot.progress_percent() {
            button = button.child(Self::render_progress(percent));
        }
        // Dispatch follows the snapshot mode, mirroring the
        // legacy on_press_maybe: Stop while running, Start
        // only when starting is allowed, nothing otherwise.
        if snapshot.is_stop_ocr() {
            if let Some(handler) = self.on_stop_ocr.clone() {
                button = button.on_click(move |event, window, cx| handler(event, window, cx));
            }
        } else if snapshot.can_start_ocr() {
            if let Some(handler) = self.on_start_ocr.clone() {
                button = button.on_click(move |event, window, cx| handler(event, window, cx));
            }
        }
        div()
            .debug_selector(|| OCR_BUTTON_SELECTOR.to_string())
            .child(button)
    }

    /// Legacy progress readout (ui/src/panel/actions.rs:38-51): the
    /// 60px live bar plus the percentage in its fixed 38px lane, both
    /// inside the button's content row so the readout cannot resize
    /// the button as the digits change.
    fn render_progress(percent: f32) -> impl IntoElement {
        div()
            .debug_selector(|| OCR_PROGRESS_SELECTOR.to_string())
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(
                div().w(OCR_PROGRESS_LENGTH).flex_shrink_0().child(
                    Progress::new("project-editor-ocr-progress")
                        .value(percent)
                        .small()
                        .accessibility_label("OCR progress"),
                ),
            )
            .child(
                div()
                    .w(OCR_PROGRESS_PERCENT_WIDTH)
                    .flex_shrink_0()
                    .text_size(super::PANEL_LABEL_SIZE)
                    .child(format!("{percent:.0}%")),
            )
    }

    fn render_settings_button(&self) -> impl IntoElement {
        let mut button = Button::new("project-editor-actions-settings")
            .ghost()
            .small()
            .icon(IconName::Settings)
            .tooltip("Settings");
        if let Some(handler) = self.on_open_settings.clone() {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        div()
            .debug_selector(|| ACTIONS_SETTINGS_SELECTOR.to_string())
            .child(button)
    }
}

impl RenderOnce for ActionsBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let status = self.snapshot.status.clone();
        // Transparent strip on the aurora backdrop, matching the Iced
        // actions row: neutral Start OCR, white status, gear at the end.
        let bar = div()
            .debug_selector(|| ACTIONS_BAR_SELECTOR.to_string())
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(super::ACTIONS_ROW_HEIGHT))
            .child(self.render_ocr_button());
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(super::PANEL_BODY_SIZE)
                .text_color(cx.theme().foreground)
                .truncate()
                .child(status),
        )
        .child(self.render_settings_button())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext,
        Window,
    };

    use super::{
        ACTIONS_BAR_SELECTOR, ActionsBar, ActionsBarSnapshot, OCR_BUTTON_SELECTOR,
        OCR_PROGRESS_SELECTOR,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::runs::availability::{Availability, Subsystem};

    fn snapshot() -> ActionsBarSnapshot {
        ActionsBarSnapshot::new(true, "Ready")
    }

    /// Pure derivation (legacy parity): Start needs images,
    /// idle and not bulk-busy; the running case turns the
    /// button into an always-enabled Stop.
    #[test]
    fn ocr_button_derivation_matches_legacy_gates() {
        let ready = snapshot();
        assert!(ready.can_start_ocr());
        assert!(!ready.is_stop_ocr());
        assert!(!ready.is_ocr_button_disabled());
        assert_eq!(ready.ocr_label(), "Start OCR");
        assert_eq!(ready.ocr_tooltip().as_str(), "Start OCR");

        let empty = ActionsBarSnapshot::new(false, "");
        assert!(!empty.can_start_ocr());
        assert!(empty.is_ocr_button_disabled());

        let mut busy = snapshot();
        busy.bulk_busy = true;
        assert!(!busy.can_start_ocr());
        assert!(busy.is_ocr_button_disabled());

        let mut running = snapshot();
        running.ocr_running = true;
        running.bulk_busy = true;
        assert!(running.is_stop_ocr());
        assert_eq!(running.ocr_label(), "Stop OCR");
        assert_eq!(running.ocr_tooltip().as_str(), "Stop OCR");
        assert!(
            !running.is_ocr_button_disabled(),
            "stop stays enabled while running, even when busy is reported"
        );
    }

    /// Progress derivation clamps the legacy fraction into a
    /// display percentage and drops non-finite readings.
    #[test]
    fn progress_percent_clamps_the_legacy_fraction() {
        let mut bar = snapshot();
        assert_eq!(bar.progress_percent(), None);
        bar.progress = Some(0.25);
        assert_eq!(bar.progress_percent(), Some(25.0));
        bar.progress = Some(1.5);
        assert_eq!(bar.progress_percent(), Some(100.0));
        bar.progress = Some(-0.5);
        assert_eq!(bar.progress_percent(), Some(0.0));
        bar.progress = Some(f32::NAN);
        assert_eq!(bar.progress_percent(), None);
    }

    /// Shortcut hints append to the mode's tooltip, Start and
    /// Stop each carrying their own hint.
    #[test]
    fn ocr_tooltip_appends_the_mode_shortcut() {
        let mut bar = snapshot();
        bar.start_shortcut = Some("Ctrl+Shift+O".into());
        bar.stop_shortcut = Some("Ctrl+Shift+X".into());
        assert_eq!(bar.ocr_tooltip().as_str(), "Start OCR (Ctrl+Shift+O)");
        bar.ocr_running = true;
        assert_eq!(bar.ocr_tooltip().as_str(), "Stop OCR (Ctrl+Shift+X)");
    }

    /// #267 acceptance: a feature-off build disables the
    /// Start button and puts the legacy "not available in
    /// this build" sentence in its tooltip, while Stop stays
    /// usable for a run that can only exist with the feature.
    #[test]
    fn unavailable_ocr_disables_start_and_explains_the_build_limit() {
        let mut bar = snapshot();
        bar.ocr_availability =
            Availability::Unavailable(Subsystem::Ocr.unavailable_message());
        assert!(!bar.can_start_ocr());
        assert!(!bar.is_stop_ocr());
        assert!(bar.is_ocr_button_disabled());
        assert_eq!(
            bar.ocr_tooltip().as_str(),
            Subsystem::Ocr.unavailable_message()
        );

        // A shortcut hint must not replace the build limitation.
        bar.start_shortcut = Some("Ctrl+Shift+O".into());
        assert_eq!(
            bar.ocr_tooltip().as_str(),
            Subsystem::Ocr.unavailable_message()
        );

        // Stop mode takes precedence; a running OCR implies the
        // subsystem exists.
        bar.ocr_running = true;
        assert!(bar.is_stop_ocr());
        assert!(!bar.is_ocr_button_disabled());
        assert_eq!(bar.ocr_tooltip().as_str(), "Stop OCR");
    }

    /// Test host: renders the bar over a fixed snapshot and
    /// records Start/Stop intents in order.
    struct BarHost {
        snapshot: ActionsBarSnapshot,
        recorded: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for BarHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let recorded = self.recorded.clone();
            let stop_recorded = recorded.clone();
            ActionsBar::new(self.snapshot.clone())
                .on_start_ocr(move |_event, _window, _cx| {
                    recorded.borrow_mut().push("start");
                })
                .on_stop_ocr(move |_event, _window, _cx| {
                    stop_recorded.borrow_mut().push("stop");
                })
                .into_any_element()
        }
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    fn assert_drawn(cx: &mut VisualTestContext) {
        for selector in [ACTIONS_BAR_SELECTOR, OCR_BUTTON_SELECTOR] {
            let bounds = cx.debug_bounds(selector).expect("bar control is drawn");
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{selector} has positive size: {bounds:?}"
            );
        }
    }

    /// #267: a feature-off snapshot's Start button is
    /// disabled at the component level, so a click dispatches
    /// nothing (the tooltip carries the build limitation).
    #[gpui_kit::test]
    fn unavailable_start_button_dispatches_nothing(cx: &mut TestAppContext) {
        cx.update(init_app);
        let mut bar = snapshot();
        bar.ocr_availability =
            Availability::Unavailable(Subsystem::Ocr.unavailable_message());
        let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, mut vcx) = cx.add_window_view(move |_, _cx| BarHost {
            snapshot: bar,
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        assert_drawn(&mut vcx);
        click_selector(&mut vcx, OCR_BUTTON_SELECTOR);
        vcx.run_until_parked();
        assert!(
            recorded.borrow().is_empty(),
            "feature-off Start OCR dispatches nothing"
        );
    }

    /// Visual dispatch: idle+images reports Start, running
    /// reports Stop and draws the progress readout, and a
    /// disabled Start (no images) reports nothing.
    #[gpui_kit::test]
    fn actions_bar_dispatches_start_stop_and_progress(cx: &mut TestAppContext) {
        cx.update(init_app);

        // Idle with images: Start dispatches, no progress row.
        let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, mut vcx) = cx.add_window_view(move |_, _cx| BarHost {
            snapshot: snapshot(),
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        assert_drawn(&mut vcx);
        assert!(
            vcx.debug_bounds(OCR_PROGRESS_SELECTOR).is_none(),
            "no progress readout while idle"
        );
        click_selector(&mut vcx, OCR_BUTTON_SELECTOR);
        vcx.run_until_parked();
        assert_eq!(recorded.borrow().as_slice(), ["start"]);

        // Running with progress: Stop dispatches and the
        // progress readout draws beside the button.
        let mut running = snapshot();
        running.ocr_running = true;
        running.progress = Some(0.5);
        let stop_recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let stop_host_recorded = stop_recorded.clone();
        let (_stop_host, mut stop_vcx) = cx.add_window_view(move |_, _cx| BarHost {
            snapshot: running,
            recorded: stop_host_recorded,
        });
        stop_vcx.update(|window, cx| window.render_frame(cx));
        stop_vcx.run_until_parked();
        assert_drawn(&mut stop_vcx);
        let progress_bounds = stop_vcx
            .debug_bounds(OCR_PROGRESS_SELECTOR)
            .expect("progress readout is drawn while running");
        assert!(f32::from(progress_bounds.size.width) > 0.0);
        click_selector(&mut stop_vcx, OCR_BUTTON_SELECTOR);
        stop_vcx.run_until_parked();
        assert_eq!(stop_recorded.borrow().as_slice(), ["stop"]);

        // No images: Start is disabled and dispatches nothing.
        let empty_recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let empty_host_recorded = empty_recorded.clone();
        let (_empty_host, mut empty_vcx) = cx.add_window_view(move |_, _cx| BarHost {
            snapshot: ActionsBarSnapshot::new(false, ""),
            recorded: empty_host_recorded,
        });
        empty_vcx.update(|window, cx| window.render_frame(cx));
        empty_vcx.run_until_parked();
        assert_drawn(&mut empty_vcx);
        click_selector(&mut empty_vcx, OCR_BUTTON_SELECTOR);
        empty_vcx.run_until_parked();
        assert!(
            empty_recorded.borrow().is_empty(),
            "disabled Start OCR dispatches nothing"
        );
    }

    /// Acceptance (ED-05): the progress readout lives inside the OCR
    /// button's click surface, so the bar itself stops the run, and the
    /// fixed percentage lane keeps one button width across 99 -> 100 %.
    #[gpui_kit::test]
    fn progress_readout_rides_inside_the_ocr_button(cx: &mut TestAppContext) {
        cx.update(init_app);
        let mut widths = Vec::new();
        for fraction in [0.99f32, 1.0] {
            let mut bar = snapshot();
            bar.ocr_running = true;
            bar.progress = Some(fraction);
            let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
            let host_recorded = recorded.clone();
            let (_host, mut vcx) = cx.add_window_view(move |_, _cx| BarHost {
                snapshot: bar,
                recorded: host_recorded,
            });
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();

            let button = vcx
                .debug_bounds(OCR_BUTTON_SELECTOR)
                .expect("OCR button is drawn");
            let progress = vcx
                .debug_bounds(OCR_PROGRESS_SELECTOR)
                .expect("progress readout is drawn inside the running button");
            let left = f32::from(button.origin.x);
            let top = f32::from(button.origin.y);
            let right = left + f32::from(button.size.width);
            let bottom = top + f32::from(button.size.height);
            let progress_left = f32::from(progress.origin.x);
            let progress_top = f32::from(progress.origin.y);
            let progress_right = progress_left + f32::from(progress.size.width);
            let progress_bottom = progress_top + f32::from(progress.size.height);
            assert!(
                progress_left >= left - 0.5
                    && progress_top >= top - 0.5
                    && progress_right <= right + 0.5
                    && progress_bottom <= bottom + 0.5,
                "progress readout is inside the click surface: progress {progress:?}, button {button:?}"
            );

            // The readout is part of the button: clicking the bar stops.
            let center = progress.center();
            vcx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
            vcx.run_until_parked();
            assert_eq!(recorded.borrow().as_slice(), ["stop"]);

            widths.push(f32::from(button.size.width));
        }
        assert!(
            (widths[0] - widths[1]).abs() < 0.5,
            "the fixed percentage lane keeps one button width at 99 and 100 %, got {widths:?}"
        );
    }
}
