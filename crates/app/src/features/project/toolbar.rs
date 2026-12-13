//! Vertical tool rail of the project editor (issue #130, plan
//! section 8.1; legacy parity: ui/src/toolbar.rs).
//!
//! A thin RenderOnce surface: the editor owns every piece of
//! state (overlay/inpaint visibility, the manual mode, whether a
//! run is busy) and passes a pure ToolRailSnapshot in; the
//! rail derives each control's checked, disabled and tooltip
//! state from that snapshot and reports intents out through the
//! builder callbacks. No command state is duplicated here.
//!
//! The callbacks are the rail's dispatch seam: commands.rs
//! (#124) owns the canonical GPUI Actions, keybindings, and
//! enabled-state policy, and the editor wires these callbacks
//! to the same handlers the Actions invoke. Shortcut hints
//! therefore arrive through the snapshot as already-formatted
//! text (the Kbd::binding_for_action seam commands.rs owns);
//! when a binding is absent the hint is None and the tooltip is
//! the plain legacy label, exactly as in the legacy rail.
//!
//! Icons use the component subset the app's bundled asset source
//! actually serves (bootstrap installs Assets, the default
//! component bundle): Eye/EyeOff, Frame, Palette, Search,
//! Settings, Close. The legacy Lucide names (MessageCircle,
//! Image, Brush, ScanSearch) are not in that bundle and would
//! render blank, so the closest bundled equivalents stand in;
//! the icon swap carries the on/off reading the legacy buttons
//! drew, and the button keeps the toggle pressed state for
//! assistive technology.
//!
//! Layout note: the exclusive manual-mode pair stays two stacked
//! buttons, keeping the one-column Iced rail. Every rail control is
//! the legacy filled 36px square with a 16px icon, spaced by the
//! Iced 6px (ED-05).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

/// Debug selector for the whole tool rail surface.
pub(crate) const TOOL_RAIL_SELECTOR: &str = "project-editor-tool-rail";
/// Debug selector wrapping the overlay-text toggle.
pub(crate) const TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR: &str =
    "project-editor-tool-rail-overlay-text-toggle";
/// Debug selector wrapping the inpaint-layer toggle.
pub(crate) const TOOL_RAIL_INPAINT_LAYER_SELECTOR: &str =
    "project-editor-tool-rail-inpaint-layer-toggle";
/// Debug selector wrapping the exclusive manual-mode group.
pub(crate) const TOOL_RAIL_MANUAL_GROUP_SELECTOR: &str =
    "project-editor-tool-rail-manual-mode-group";
/// Debug selector for the manual-inpaint button.
pub(crate) const TOOL_RAIL_MANUAL_INPAINT_SELECTOR: &str =
    "project-editor-tool-rail-manual-inpaint";
/// Debug selector for the manual-OCR button.
pub(crate) const TOOL_RAIL_MANUAL_OCR_SELECTOR: &str = "project-editor-tool-rail-manual-ocr";
/// Debug selector wrapping the Settings button.
pub(crate) const TOOL_RAIL_SETTINGS_SELECTOR: &str = "project-editor-tool-rail-settings";

/// Fixed rail width (Iced `TOOLBAR_WIDTH`): the rail is never resizable
/// and the editor reserves exactly this lane for it.
pub(crate) const TOOL_RAIL_WIDTH: f32 = 36.0;

/// One rail control: the legacy `panel::button_style` filled square
/// (ui/src/toolbar.rs:24-152) at the rail's own width, with the
/// Iced 16px icon and the style's zero border.
fn rail_button(id: &'static str, icon: IconName) -> Button {
    Button::new(id)
        .small()
        .icon(Icon::new(icon).with_size(px(16.0)))
        .border_0()
        .w(px(TOOL_RAIL_WIDTH))
        .h(px(TOOL_RAIL_WIDTH))
}

/// The exclusive manual tool mode the rail edits, one enum so
/// the two manual entries can never both be active at once.
/// Mirrors the legacy ManualMode (without its Reset/Start
/// steps, which belong to the viewer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ManualToolMode {
    #[default]
    None,
    Ocr,
    Inpaint,
}

/// Tooltip text for label, with its formatted shortcut hint
/// appended in parentheses when the binding owner (#124)
/// supplied one: the ShellTabBar "Home (Ctrl+1)" shape. An
/// empty hint reads as no hint.
pub(crate) fn tooltip_text(label: &str, shortcut: Option<&SharedString>) -> SharedString {
    match shortcut {
        Some(shortcut) if !shortcut.as_str().is_empty() => format!("{label} ({shortcut})").into(),
        _ => SharedString::from(label),
    }
}

/// Pure rail state, derived by the editor from the model and
/// (once they land) the run entities. Busy/empty enter only
/// through this snapshot, so button, menu and shortcut disabled
/// state can all read the same derivation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolRailSnapshot {
    pub(crate) has_images: bool,
    pub(crate) bulk_busy: bool,
    pub(crate) show_overlay_text: bool,
    pub(crate) show_inpaint_layer: bool,
    pub(crate) manual_mode: ManualToolMode,
    pub(crate) overlay_shortcut: Option<SharedString>,
    pub(crate) inpaint_layer_shortcut: Option<SharedString>,
    pub(crate) manual_inpaint_shortcut: Option<SharedString>,
    pub(crate) manual_ocr_shortcut: Option<SharedString>,
    pub(crate) settings_shortcut: Option<SharedString>,
}

impl ToolRailSnapshot {
    /// Idle defaults: not busy, no shortcut hints bound yet.
    pub(crate) fn new(
        has_images: bool,
        show_overlay_text: bool,
        show_inpaint_layer: bool,
        manual_mode: ManualToolMode,
    ) -> Self {
        Self {
            has_images,
            bulk_busy: false,
            show_overlay_text,
            show_inpaint_layer,
            manual_mode,
            overlay_shortcut: None,
            inpaint_layer_shortcut: None,
            manual_inpaint_shortcut: None,
            manual_ocr_shortcut: None,
            settings_shortcut: None,
        }
    }

    /// Legacy parity: both visibility toggles need images;
    /// busy alone does not gate them.
    pub(crate) fn can_toggle_layers(&self) -> bool {
        self.has_images
    }

    /// Entering manual inpaint needs images and no bulk run;
    /// leaving it (the active entry) is always available, even
    /// busy or emptied, so the user can always cancel out.
    pub(crate) fn manual_inpaint_enabled(&self) -> bool {
        self.manual_mode == ManualToolMode::Inpaint || (self.has_images && !self.bulk_busy)
    }

    /// Manual OCR entry/cancel gate; same shape as inpaint.
    pub(crate) fn manual_ocr_enabled(&self) -> bool {
        self.manual_mode == ManualToolMode::Ocr || (self.has_images && !self.bulk_busy)
    }

    pub(crate) fn overlay_text_tooltip(&self) -> SharedString {
        tooltip_text("Toggle text overlay", self.overlay_shortcut.as_ref())
    }

    pub(crate) fn inpaint_layer_tooltip(&self) -> SharedString {
        tooltip_text("Toggle inpaint layer", self.inpaint_layer_shortcut.as_ref())
    }

    pub(crate) fn manual_inpaint_tooltip(&self) -> SharedString {
        let label = if self.manual_mode == ManualToolMode::Inpaint {
            "Exit inpaint"
        } else {
            "Inpaint (multi-select)"
        };
        tooltip_text(label, self.manual_inpaint_shortcut.as_ref())
    }

    pub(crate) fn manual_ocr_tooltip(&self) -> SharedString {
        let label = if self.manual_mode == ManualToolMode::Ocr {
            "Exit manual OCR"
        } else {
            "Manual OCR (multi-select)"
        };
        tooltip_text(label, self.manual_ocr_shortcut.as_ref())
    }

    pub(crate) fn settings_tooltip(&self) -> SharedString {
        tooltip_text("Settings", self.settings_shortcut.as_ref())
    }
}

/// The vertical tool rail: overlay/inpaint visibility toggles,
/// the exclusive manual-mode pair, and Settings, in
/// legacy column order. Value-like (RenderOnce): controlled
/// snapshot in, intent callbacks out.
#[derive(IntoElement)]
pub(crate) struct ToolRail {
    snapshot: ToolRailSnapshot,
    on_toggle_overlay_text: Option<Rc<dyn Fn(&bool, &mut Window, &mut App) + 'static>>,
    on_toggle_inpaint_layer: Option<Rc<dyn Fn(&bool, &mut Window, &mut App) + 'static>>,
    on_manual_mode_change: Option<Rc<dyn Fn(&ManualToolMode, &mut Window, &mut App) + 'static>>,
    on_open_settings: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl ToolRail {
    pub(crate) fn new(snapshot: ToolRailSnapshot) -> Self {
        Self {
            snapshot,
            on_toggle_overlay_text: None,
            on_toggle_inpaint_layer: None,
            on_manual_mode_change: None,
            on_open_settings: None,
        }
    }

    /// Intent for the overlay-text toggle; receives the new
    /// checked (shown) state.
    pub(crate) fn on_toggle_overlay_text<F>(mut self, handler: F) -> Self
    where
        F: Fn(&bool, &mut Window, &mut App) + 'static,
    {
        self.on_toggle_overlay_text = Some(Rc::new(handler));
        self
    }

    /// Intent for the inpaint-layer toggle; receives the new
    /// checked (shown) state.
    pub(crate) fn on_toggle_inpaint_layer<F>(mut self, handler: F) -> Self
    where
        F: Fn(&bool, &mut Window, &mut App) + 'static,
    {
        self.on_toggle_inpaint_layer = Some(Rc::new(handler));
        self
    }

    /// Intent for the manual-mode group; receives the resolved
    /// next mode (the clicked mode, the other mode on a switch,
    /// or None when the active entry is clicked to exit).
    pub(crate) fn on_manual_mode_change<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ManualToolMode, &mut Window, &mut App) + 'static,
    {
        self.on_manual_mode_change = Some(Rc::new(handler));
        self
    }

    /// Intent for the Settings button.
    pub(crate) fn on_open_settings<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_open_settings = Some(Rc::new(handler));
        self
    }

    fn render_overlay_toggle(&self) -> impl IntoElement {
        let shown = self.snapshot.show_overlay_text;
        let mut button = rail_button(
            "project-editor-overlay-text-toggle",
            if shown {
                IconName::MessageCircle
            } else {
                IconName::MessageCircleOff
            },
        )
        .toggled(shown)
        .disabled(!self.snapshot.can_toggle_layers())
        .tooltip(self.snapshot.overlay_text_tooltip());
        if let Some(handler) = self.on_toggle_overlay_text.clone() {
            let next = !shown;
            button = button.on_click(move |_event, window, cx| handler(&next, window, cx));
        }
        div()
            .debug_selector(|| TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR.to_string())
            .child(button)
    }

    fn render_inpaint_layer_toggle(&self) -> impl IntoElement {
        let shown = self.snapshot.show_inpaint_layer;
        let mut button = rail_button(
            "project-editor-inpaint-layer-toggle",
            if shown {
                IconName::Image
            } else {
                IconName::ImageOff
            },
        )
        .toggled(shown)
        .disabled(!self.snapshot.can_toggle_layers())
        .tooltip(self.snapshot.inpaint_layer_tooltip());
        if let Some(handler) = self.on_toggle_inpaint_layer.clone() {
            let next = !shown;
            button = button.on_click(move |_event, window, cx| handler(&next, window, cx));
        }
        div()
            .debug_selector(|| TOOL_RAIL_INPAINT_LAYER_SELECTOR.to_string())
            .child(button)
    }

    fn render_manual_group(&self) -> impl IntoElement {
        let inpaint_active = self.snapshot.manual_mode == ManualToolMode::Inpaint;
        let ocr_active = self.snapshot.manual_mode == ManualToolMode::Ocr;

        // The Iced rail is one vertical column (ui/src/toolbar.rs).
        // The kit ToggleGroup bakes a horizontal row, so two
        // independent buttons keep the single-column rail footprint.
        let inpaint_next = if inpaint_active {
            ManualToolMode::None
        } else {
            ManualToolMode::Inpaint
        };
        let ocr_next = if ocr_active {
            ManualToolMode::None
        } else {
            ManualToolMode::Ocr
        };

        let mut inpaint = rail_button(
            "project-editor-manual-inpaint-toggle",
            if inpaint_active {
                IconName::Close
            } else {
                IconName::Brush
            },
        )
        .selected(inpaint_active)
        .disabled(!self.snapshot.manual_inpaint_enabled())
        .tooltip(self.snapshot.manual_inpaint_tooltip());
        if let Some(handler) = self.on_manual_mode_change.clone() {
            inpaint =
                inpaint.on_click(move |_event, window, cx| handler(&inpaint_next, window, cx));
        }

        let mut ocr = rail_button(
            "project-editor-manual-ocr-toggle",
            if ocr_active {
                IconName::Close
            } else {
                IconName::ScanSearch
            },
        )
        .selected(ocr_active)
        .disabled(!self.snapshot.manual_ocr_enabled())
        .tooltip(self.snapshot.manual_ocr_tooltip());
        if let Some(handler) = self.on_manual_mode_change.clone() {
            ocr = ocr.on_click(move |_event, window, cx| handler(&ocr_next, window, cx));
        }

        div()
            .debug_selector(|| TOOL_RAIL_MANUAL_GROUP_SELECTOR.to_string())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| TOOL_RAIL_MANUAL_INPAINT_SELECTOR.to_string())
                    .child(inpaint),
            )
            .child(
                div()
                    .debug_selector(|| TOOL_RAIL_MANUAL_OCR_SELECTOR.to_string())
                    .child(ocr),
            )
    }

    fn render_settings_button(&self) -> impl IntoElement {
        let mut button = rail_button("project-editor-settings-button", IconName::Settings)
            .tooltip(self.snapshot.settings_tooltip());
        if let Some(handler) = self.on_open_settings.clone() {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        div()
            .debug_selector(|| TOOL_RAIL_SETTINGS_SELECTOR.to_string())
            .child(button)
    }
}

impl RenderOnce for ToolRail {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .debug_selector(|| TOOL_RAIL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .w(px(TOOL_RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .child(self.render_overlay_toggle())
            .child(self.render_inpaint_layer_toggle())
            .child(self.render_manual_group())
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
        ManualToolMode, TOOL_RAIL_INPAINT_LAYER_SELECTOR, TOOL_RAIL_MANUAL_GROUP_SELECTOR,
        TOOL_RAIL_MANUAL_INPAINT_SELECTOR, TOOL_RAIL_MANUAL_OCR_SELECTOR,
        TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR, TOOL_RAIL_SELECTOR, TOOL_RAIL_SETTINGS_SELECTOR,
        TOOL_RAIL_WIDTH, ToolRail, ToolRailSnapshot, tooltip_text,
    };
    use crate::bootstrap::init_app;

    fn snapshot(manual: ManualToolMode) -> ToolRailSnapshot {
        ToolRailSnapshot::new(true, true, true, manual)
    }

    /// Pure derivation (legacy parity): visibility toggles need
    /// images and ignore busy; manual entry needs images and
    /// idle, manual exit is always available.
    #[test]
    fn enabled_derivation_matches_legacy_gates() {
        let ready = snapshot(ManualToolMode::None);
        assert!(ready.can_toggle_layers());
        assert!(ready.manual_inpaint_enabled());
        assert!(ready.manual_ocr_enabled());

        let empty = ToolRailSnapshot::new(false, true, true, ManualToolMode::None);
        assert!(!empty.can_toggle_layers());
        assert!(!empty.manual_inpaint_enabled());
        assert!(!empty.manual_ocr_enabled());

        let mut busy = snapshot(ManualToolMode::None);
        busy.bulk_busy = true;
        assert!(busy.can_toggle_layers(), "toggles ignore busy");
        assert!(!busy.manual_inpaint_enabled());
        assert!(!busy.manual_ocr_enabled());

        // Exit precedence: the active manual entry stays
        // enabled while busy (and even with no images), the
        // other entry does not.
        let mut busy_ocr = snapshot(ManualToolMode::Ocr);
        busy_ocr.bulk_busy = true;
        assert!(busy_ocr.manual_ocr_enabled());
        assert!(!busy_ocr.manual_inpaint_enabled());

        let mut empty_inpaint = ToolRailSnapshot::new(false, true, true, ManualToolMode::Inpaint);
        empty_inpaint.bulk_busy = true;
        assert!(empty_inpaint.manual_inpaint_enabled());
        assert!(!empty_inpaint.manual_ocr_enabled());
    }

    /// Tooltips carry the legacy labels, flip to the exit
    /// wording for the active manual entry, and append a
    /// formatted shortcut hint when one is supplied.
    #[test]
    fn tooltips_use_legacy_labels_and_append_hints() {
        let idle = snapshot(ManualToolMode::None);
        assert_eq!(idle.overlay_text_tooltip().as_str(), "Toggle text overlay");
        assert_eq!(
            idle.inpaint_layer_tooltip().as_str(),
            "Toggle inpaint layer"
        );
        assert_eq!(
            idle.manual_inpaint_tooltip().as_str(),
            "Inpaint (multi-select)"
        );
        assert_eq!(
            idle.manual_ocr_tooltip().as_str(),
            "Manual OCR (multi-select)"
        );
        assert_eq!(idle.settings_tooltip().as_str(), "Settings");

        let ocr = snapshot(ManualToolMode::Ocr);
        assert_eq!(ocr.manual_ocr_tooltip().as_str(), "Exit manual OCR");
        assert_eq!(
            ocr.manual_inpaint_tooltip().as_str(),
            "Inpaint (multi-select)"
        );

        let mut hinted = snapshot(ManualToolMode::None);
        hinted.manual_ocr_shortcut = Some("Ctrl+Shift+O".into());
        assert_eq!(
            hinted.manual_ocr_tooltip().as_str(),
            "Manual OCR (multi-select) (Ctrl+Shift+O)"
        );
        assert_eq!(
            tooltip_text("Label", Some(&"H".into())).as_str(),
            "Label (H)"
        );
        assert_eq!(tooltip_text("Label", Some(&"".into())).as_str(), "Label");
        assert_eq!(tooltip_text("Label", None).as_str(), "Label");
    }

    /// Test host: renders the rail over a fixed snapshot and
    /// records every intent the rail reports, in order.
    struct RailHost {
        snapshot: ToolRailSnapshot,
        recorded: Rc<RefCell<Vec<String>>>,
    }

    impl Render for RailHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let recorded = self.recorded.clone();
            let overlay_recorded = recorded.clone();
            let inpaint_recorded = recorded.clone();
            let manual_recorded = recorded.clone();
            ToolRail::new(self.snapshot.clone())
                .on_toggle_overlay_text(move |shown: &bool, _window, _cx| {
                    overlay_recorded
                        .borrow_mut()
                        .push(format!("overlay:{shown}"));
                })
                .on_toggle_inpaint_layer(move |shown: &bool, _window, _cx| {
                    inpaint_recorded
                        .borrow_mut()
                        .push(format!("inpaint-layer:{shown}"));
                })
                .on_manual_mode_change(move |mode: &ManualToolMode, _window, _cx| {
                    manual_recorded
                        .borrow_mut()
                        .push(format!("manual:{mode:?}"));
                })
                .on_open_settings(move |_event, _window, _cx| {
                    recorded.borrow_mut().push("settings".to_string());
                })
                .into_any_element()
        }
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// Click one of the two stacked manual-mode buttons by its own
    /// debug selector (they share no group hit area).
    fn click_manual_item(cx: &mut VisualTestContext, first: bool) {
        let selector = if first {
            TOOL_RAIL_MANUAL_INPAINT_SELECTOR
        } else {
            TOOL_RAIL_MANUAL_OCR_SELECTOR
        };
        click_selector(cx, selector);
    }

    fn assert_drawn(cx: &mut VisualTestContext) {
        for selector in [
            TOOL_RAIL_SELECTOR,
            TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR,
            TOOL_RAIL_INPAINT_LAYER_SELECTOR,
            TOOL_RAIL_MANUAL_GROUP_SELECTOR,
            TOOL_RAIL_SETTINGS_SELECTOR,
        ] {
            let bounds = cx.debug_bounds(selector).expect("rail control is drawn");
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{selector} has positive size: {bounds:?}"
            );
        }
    }

    /// Visual dispatch: every rail control reports the correct
    /// intent - toggles report their new checked state, the
    /// single manual group resolves enter/exit modes, Settings
    /// reports its click. With no images every entry is inert.
    #[gpui_kit::test]
    fn rail_dispatches_toggles_manual_modes_and_settings(cx: &mut TestAppContext) {
        cx.update(init_app);
        let recorded: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, mut vcx) = cx.add_window_view(move |_, _cx| RailHost {
            snapshot: snapshot(ManualToolMode::None),
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        assert_drawn(&mut vcx);

        // Both toggles start checked (shown); clicking reports
        // the flipped state.
        click_selector(&mut vcx, TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR);
        click_selector(&mut vcx, TOOL_RAIL_INPAINT_LAYER_SELECTOR);
        // Manual items in legacy column order: inpaint, OCR.
        click_manual_item(&mut vcx, true);
        click_manual_item(&mut vcx, false);
        click_selector(&mut vcx, TOOL_RAIL_SETTINGS_SELECTOR);
        vcx.run_until_parked();
        assert_eq!(
            recorded.borrow().as_slice(),
            [
                "overlay:false",
                "inpaint-layer:false",
                "manual:Inpaint",
                "manual:Ocr",
                "settings",
            ]
        );

        // No images: toggles and the manual group are disabled
        // and report nothing; Settings stays live (legacy).
        let empty_recorded: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let empty_host_recorded = empty_recorded.clone();
        let (_empty_host, mut empty_vcx) = cx.add_window_view(move |_, _cx| RailHost {
            snapshot: ToolRailSnapshot::new(false, true, true, ManualToolMode::None),
            recorded: empty_host_recorded,
        });
        empty_vcx.update(|window, cx| window.render_frame(cx));
        empty_vcx.run_until_parked();
        assert_drawn(&mut empty_vcx);
        click_selector(&mut empty_vcx, TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR);
        click_manual_item(&mut empty_vcx, true);
        empty_vcx.run_until_parked();
        assert!(
            empty_recorded.borrow().is_empty(),
            "disabled rail controls dispatch nothing"
        );
    }

    /// Acceptance (ED-05): the rail keeps the Iced metrics - every
    /// control is the filled 36x36 square that is exactly one rail
    /// wide, and the column advances by the Iced 6px between controls.
    #[gpui_kit::test]
    fn rail_controls_keep_the_iced_square_and_spacing(cx: &mut TestAppContext) {
        cx.update(init_app);
        let recorded: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let (_host, mut vcx) = cx.add_window_view(move |_, _cx| RailHost {
            snapshot: snapshot(ManualToolMode::None),
            recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let controls = [
            ("overlay toggle", TOOL_RAIL_OVERLAY_TOGGLE_SELECTOR),
            ("inpaint-layer toggle", TOOL_RAIL_INPAINT_LAYER_SELECTOR),
            ("manual inpaint", TOOL_RAIL_MANUAL_INPAINT_SELECTOR),
            ("manual OCR", TOOL_RAIL_MANUAL_OCR_SELECTOR),
            ("settings", TOOL_RAIL_SETTINGS_SELECTOR),
        ];
        let mut drawn = Vec::new();
        for (name, selector) in controls {
            let control = vcx.debug_bounds(selector).expect("rail control is drawn");
            assert!(
                (f32::from(control.size.width) - TOOL_RAIL_WIDTH).abs() < 0.5
                    && (f32::from(control.size.height) - TOOL_RAIL_WIDTH).abs() < 0.5,
                "{name} is the Iced {TOOL_RAIL_WIDTH}x{TOOL_RAIL_WIDTH} square: {control:?}"
            );
            drawn.push((name, control));
        }

        fn bottom(bounds: &gpui_kit::Bounds<gpui_kit::Pixels>) -> f32 {
            f32::from(bounds.origin.y) + f32::from(bounds.size.height)
        }
        // The column gap is the Iced spacing of 6 at the 12pt base:
        // half a rem. The test window's rem is not the runtime 12pt
        // base, so derive the expected pixels from it.
        let rem = vcx.update(|window, _cx| f32::from(window.rem_size()));
        let expected_gap = 0.5 * rem;
        for pair in drawn.windows(2) {
            let (upper_name, upper) = &pair[0];
            let (lower_name, lower) = &pair[1];
            let gap = f32::from(lower.origin.y) - bottom(upper);
            assert!(
                (gap - expected_gap).abs() < 0.5,
                "{upper_name} -> {lower_name} keeps the Iced 6px spacing, got {gap}"
            );
        }
    }
}
