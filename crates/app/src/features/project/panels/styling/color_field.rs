//! Project-owned full custom color picker (issue #128,
//! plan section 8.7, ADR-0001 D2/D5): `StyleColorField`
//! is the closed field — a pill with the swatch, the
//! inline-editable hex, and the alpha percentage (or
//! gradient angle) with wheel/step handling, legacy
//! `HexColorInput` parity — and `ColorPickerView` is the
//! retained popover body with solid + gradient editing,
//! hex entry, the shared library/recents, and the
//! Windows eyedropper.
//!
//! Deliberately NOT `gpui_component::ColorPicker`: the
//! kit picker has no gradient stops/angle and no
//! library/recents seeding (ADR D5), so the whole
//! surface is composed here from kit primitives that do
//! exist: `Popover` (trigger + dismissal/focus),
//! `Slider` (hue/saturation/brightness/alpha), `Input`
//! (the panel's retained hex states), `NumberInput`
//! (gradient angle), and plain `div` swatches. The
//! gradient preview is a row of interpolated segments;
//! the SV-square of the legacy 12k-line Iced widget is
//! replaced by H/S/B sliders (the guide slider example
//! uses the same composition), which keeps every edit
//! keyboard-operable through the sliders' own handling.
//!
//! Ownership: one `ColorPickerView` entity per field,
//! created once by the Styling panel alongside its
//! retained control states. The view holds only a
//! `WeakEntity` back to the panel (the panel owns the
//! pickers strongly) plus the shared
//! `Entity<ColorLibrary>` handle. All edits land in the
//! panel's working copy through its existing setters
//! (`apply_hex_input`, gradient toggles), so the #127
//! commit contract (working copy -> selection change)
//! is untouched; picker applies additionally request a
//! control re-sync so the retained hex/number texts
//! follow. Recents record on discrete commits only
//! (swatch/library/eyedropper applies and slider
//! release), never on live drag changes.
//!
//! Eyedropper (D2, kept): on Windows the button arms a
//! picking loop — a per-frame `on_next_frame` poll
//! samples the pixel under the cursor (GDI `GetPixel`
//! at `GetCursorPos`) for a live preview, and the next
//! left-button press (`GetAsyncKeyState`) commits it.
//! No screenshot or hook machinery: the OS call reads
//! the desktop pixel directly, a superset of the legacy
//! window-screenshot picker. Other platforms render
//! the button disabled (the capability seam is explicit
//! in [`eyedropper_available`]).

use easyscanlate_model::{EntryStyle, format_hex_rgba};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::*;

use super::HexField;
use super::StylingPanel;
use super::presets::rgba_to_hsla;
use super::sections::ColorKind;
use crate::features::project::color_library::{ColorLibrary, PickedColor};

/// The unified value shown by one `StyleColorField`:
/// a solid RGBA, or a two-stop gradient with its angle
/// (the domain `EntryStyle` gradient shape). The angle
/// lives here (field state), not in the library value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ColorValue {
    Solid([u8; 4]),
    Gradient { a: [u8; 4], b: [u8; 4], angle: f32 },
}

impl ColorValue {
    /// The library-facing picked value (angle dropped:
    /// stored gradients carry stops only, legacy parity).
    pub(crate) fn picked(self) -> PickedColor {
        match self {
            ColorValue::Solid(rgba) => PickedColor::Solid(rgba),
            ColorValue::Gradient { a, b, .. } => PickedColor::Gradient { a, b },
        }
    }

    /// Closed-field button label: the canonical hex
    /// (model formatting, `"None"` for transparent), or
    /// `start -> end` for a gradient.
    pub(crate) fn label(self) -> String {
        match self {
            ColorValue::Solid(rgba) => format_hex_rgba(rgba),
            ColorValue::Gradient { a, b, .. } => {
                format!("{} -> {}", format_hex_rgba(a), format_hex_rgba(b))
            }
        }
    }
}

/// The working-copy value for `kind` (solid, or its
/// gradient with angle when the gradient toggle is on).
pub(crate) fn value_for_kind(kind: ColorKind, style: &EntryStyle) -> ColorValue {
    match kind {
        ColorKind::Fill if style.text_gradient => ColorValue::Gradient {
            a: style.gradient_a,
            b: style.gradient_b,
            angle: style.gradient_angle,
        },
        ColorKind::Stroke if style.stroke_gradient => ColorValue::Gradient {
            a: style.stroke_gradient_a,
            b: style.stroke_gradient_b,
            angle: style.stroke_gradient_angle,
        },
        ColorKind::Background if style.bg_gradient => ColorValue::Gradient {
            a: style.bg_gradient_a,
            b: style.bg_gradient_b,
            angle: style.bg_gradient_angle,
        },
        ColorKind::Fill => ColorValue::Solid(style.text_color),
        ColorKind::Stroke => ColorValue::Solid(style.stroke_color),
        ColorKind::Background => ColorValue::Solid(style.bg_color),
        ColorKind::Shadow => ColorValue::Solid(style.shadow_color),
    }
}

/// RGBA bytes -> HSV (hue `0..360`, saturation and value
/// `0..1`). Achromatic colors report hue `0`.
pub(crate) fn rgba_to_hsv(rgba: [u8; 4]) -> (f32, f32, f32) {
    let r = f32::from(rgba[0]) / 255.0;
    let g = f32::from(rgba[1]) / 255.0;
    let b = f32::from(rgba[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        (60.0 * ((g - b) / delta) + 360.0) % 360.0
    } else if max == g {
        60.0 * ((b - r) / delta) + 120.0
    } else {
        60.0 * ((r - g) / delta) + 240.0
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max };
    (hue, saturation, max)
}

/// HSV (hue `0..360`, saturation/value `0..1`) + alpha
/// byte -> RGBA bytes. Inputs are clamped; channels are
/// rounded to the nearest byte.
pub(crate) fn hsv_to_rgba(hue: f32, saturation: f32, value: f32, alpha: u8) -> [u8; 4] {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let chroma = value * saturation;
    let sector = hue / 60.0;
    let x = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let m = value - chroma;
    let (r, g, b) = match sector as i32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let channel = |c: f32| ((c + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [channel(r), channel(g), channel(b), alpha]
}

/// Per-channel linear interpolation `a -> b` at `t`
/// (clamped to `0..=1`), rounded to whole bytes. Used
/// by the gradient preview strip.
pub(crate) fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        channel(a[0], b[0]),
        channel(a[1], b[1]),
        channel(a[2], b[2]),
        channel(a[3], b[3]),
    ]
}

/// Parse the closed field's alpha percentage text
/// (`0..=100`, sentence- and space-tolerant) into a
/// `0..=100` value. In-progress text ("", "-") and
/// non-numbers parse to `None`, so live typing never
/// clobbers the working copy with junk.
pub(crate) fn parse_alpha_percent(text: &str) -> Option<f32> {
    let value: f32 = text.trim().parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(value.clamp(0.0, 100.0))
}

/// A `0..=100` alpha percentage as its rounded byte
/// (legacy percentage field -> `0..=255` alpha).
pub(crate) fn alpha_percent_to_byte(percent: f32) -> u8 {
    (percent.clamp(0.0, 100.0) / 100.0 * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// An alpha byte as the rounded `0..=100` percentage the
/// closed field shows (legacy `alpha_pct`).
pub(crate) fn alpha_byte_to_percent(alpha: u8) -> i32 {
    (f32::from(alpha) / 255.0 * 100.0).round() as i32
}

/// Whether `state`'s input currently owns keyboard focus
/// (drives the closed field's focus border and text
/// sync guards).
fn input_focused(state: &Entity<InputState>, window: &Window, cx: &App) -> bool {
    state.read(cx).focus_handle(cx).is_focused(window)
}

/// Write `text` into `state` when the input is idle (not
/// focused) and the text differs. `set_value` emits no
/// change event, so this cannot feed back into the
/// setters.
fn sync_input_text(
    state: &Entity<InputState>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    if input_focused(state, window, cx) {
        return;
    }
    if state.read(cx).value() != text {
        state.update(cx, |state, cx| {
            state.set_value(text, window, cx);
        });
    }
}

/// One wheel notch over a stepper zone: `(+1, shift)`
/// for a scroll towards the content start, `(-1, shift)`
/// for the other direction, `None` for no movement
/// (legacy `WheelScrolled` stepper parity).
fn scroll_step(event: &ScrollEvent) -> Option<(i32, bool)> {
    let y = f32::from(event.delta.pixel_delta(px(20.0)).y);
    if !y.is_finite() || y == 0.0 {
        return None;
    }
    Some((if y > 0.0 { 1 } else { -1 }, event.modifiers.shift))
}

/// Whether the eyedropper capture path exists on this
/// platform (Windows: yes; elsewhere the button renders
/// disabled rather than silently doing nothing).
pub(crate) fn eyedropper_available() -> bool {
    cfg!(windows)
}

/// The RGBA pixel currently under the mouse cursor, or
/// `None` when unavailable/capture failed. Windows
/// implementation in the `eyedropper` module below.
pub(crate) fn sample_under_cursor() -> Option<[u8; 4]> {
    #[cfg(windows)]
    {
        eyedropper::sample_under_cursor()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether the left mouse button is currently pressed
/// (picking-commit edge detection on Windows).
fn pick_button_down() -> bool {
    #[cfg(windows)]
    {
        eyedropper::left_button_down()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Convert a Win32 `COLORREF` (`0x00BBGGRR`) to RGBA
/// bytes with full alpha. Pure; unit-tested everywhere.
/// Gate: only the Windows eyedropper and the tests call it
/// (#291).
#[cfg(any(windows, test))]
fn colorref_to_rgba(value: u32) -> [u8; 4] {
    [
        (value & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
        255,
    ]
}

/// Windows eyedropper capture: `GetCursorPos` + GDI
/// `GetPixel` on the screen DC. Raw FFI (no new crate
/// dependency), following the `preflight.rs` precedent
/// for `AttachConsole`. Compiled only on Windows;
/// CI (Linux) exercises the pure conversion above and
/// the disabled-button path.
#[cfg(windows)]
mod eyedropper {
    use std::ffi::c_void;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    type Hdc = *mut c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetDC(window: *mut c_void) -> Hdc;
        fn GetPixel(dc: Hdc, x: i32, y: i32) -> u32;
        fn ReleaseDC(window: *mut c_void, dc: Hdc) -> i32;
    }

    const VK_LBUTTON: i32 = 0x01;
    /// `GetPixel` failure sentinel (`CLR_INVALID`).
    const CLR_INVALID: u32 = 0xFFFF_FFFF;

    pub(super) fn sample_under_cursor() -> Option<[u8; 4]> {
        let mut point = Point { x: 0, y: 0 };
        let fetched = unsafe { GetCursorPos(&mut point) };
        if fetched == 0 {
            return None;
        }
        let dc = unsafe { GetDC(std::ptr::null_mut()) };
        if dc.is_null() {
            return None;
        }
        let pixel = unsafe { GetPixel(dc, point.x, point.y) };
        unsafe {
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        if pixel == CLR_INVALID {
            None
        } else {
            Some(super::colorref_to_rgba(pixel))
        }
    }

    pub(super) fn left_button_down() -> bool {
        let state = unsafe { GetAsyncKeyState(VK_LBUTTON) };
        state < 0
    }
}

/// Which gradient stop the sliders/hex currently edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GradientStop {
    Start,
    End,
}

/// Whether `kind`'s working style currently uses its
/// gradient (shadows are solid-only, legacy parity).
fn gradient_on(kind: ColorKind, style: &EntryStyle) -> bool {
    match kind {
        ColorKind::Fill => style.text_gradient,
        ColorKind::Stroke => style.stroke_gradient,
        ColorKind::Background => style.bg_gradient,
        ColorKind::Shadow => false,
    }
}

/// The panel hex field for `kind`'s solid color.
fn solid_hex_field(kind: ColorKind) -> HexField {
    match kind {
        ColorKind::Fill => HexField::TextColor,
        ColorKind::Stroke => HexField::StrokeColor,
        ColorKind::Background => HexField::BgColor,
        ColorKind::Shadow => HexField::ShadowColor,
    }
}

/// The panel hex field for one gradient stop of `kind`
/// (shadows have no stops; their solid is returned).
fn stop_hex_field(kind: ColorKind, stop: GradientStop) -> HexField {
    match (kind, stop) {
        (ColorKind::Fill, GradientStop::Start) => HexField::GradientA,
        (ColorKind::Fill, GradientStop::End) => HexField::GradientB,
        (ColorKind::Stroke, GradientStop::Start) => HexField::StrokeGradientA,
        (ColorKind::Stroke, GradientStop::End) => HexField::StrokeGradientB,
        (ColorKind::Background, GradientStop::Start) => HexField::BgGradientA,
        (ColorKind::Background, GradientStop::End) => HexField::BgGradientB,
        (ColorKind::Shadow, _) => HexField::ShadowColor,
    }
}

/// Toggle `kind`'s gradient mode on the panel (no-op
/// for shadows). Enabling seeds both stops from the
/// solid color (the panel setter's legacy parity).
fn set_gradient_mode(
    panel: &mut StylingPanel,
    kind: ColorKind,
    enabled: bool,
    cx: &mut Context<StylingPanel>,
) {
    match kind {
        ColorKind::Fill => panel.set_fill_gradient(enabled, cx),
        ColorKind::Stroke => panel.set_stroke_gradient(enabled, cx),
        ColorKind::Background => panel.set_bg_gradient(enabled, cx),
        ColorKind::Shadow => {}
    }
}

/// Set `kind`'s gradient angle on the panel (shadows
/// have no gradient; no-op). Normalized to `0..360`.
fn set_gradient_angle_on(
    panel: &mut StylingPanel,
    kind: ColorKind,
    angle: f32,
    cx: &mut Context<StylingPanel>,
) {
    let angle = angle.rem_euclid(360.0);
    match kind {
        ColorKind::Fill => panel.set_gradient_angle(angle, cx),
        ColorKind::Stroke => panel.set_stroke_gradient_angle(angle, cx),
        ColorKind::Background => panel.set_bg_gradient_angle(angle, cx),
        ColorKind::Shadow => {}
    }
}

/// Muted section caption inside the picker ("Library",
/// "Recents").
fn picker_title(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

/// One library/recents swatch: a bordered 24px tile
/// (solid fill, or two halves for a gradient) that
/// applies its value on click. Reports through the
/// supplied handler at the UI boundary.
fn swatch(
    key: &'static str,
    index: usize,
    picked: PickedColor,
    border: Hsla,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = format!("{key}-{index}");
    let halves = match picked {
        PickedColor::Solid(rgba) => div()
            .size_full()
            .bg(rgba_to_hsla(rgba))
            .into_any_element(),
        PickedColor::Gradient { a, b } => div().flex().flex_row()
            .size_full()
            .child(div().flex_1().h_full().bg(rgba_to_hsla(a)))
            .child(div().flex_1().h_full().bg(rgba_to_hsla(b)))
            .into_any_element(),
    };
    div()
        .id((key, index))
        .debug_selector(move || selector.clone())
        .w(px(24.0))
        .h(px(24.0))
        .flex_none()
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .child(halves)
        .on_click(move |_event, window, cx| on_click(window, cx))
}

/// Retained popover body for one color field: sliders,
/// hex input, gradient controls, library/recents, and
/// the eyedropper state machine. Created once by the
/// panel; rendered by `StyleColorField`'s popover.
pub(crate) struct ColorPickerView {
    /// Weak back-reference (the panel owns this view).
    panel: WeakEntity<StylingPanel>,
    kind: ColorKind,
    /// The one shared application library handle.
    library: Entity<ColorLibrary>,
    /// Retained hex inputs (the panel's, shared with
    /// its subscriptions/sync): solid + both stops.
    solid_hex: Entity<InputState>,
    gradient_a_hex: Entity<InputState>,
    gradient_b_hex: Entity<InputState>,
    /// Retained gradient-angle number input (`None` for
    /// the solid-only shadow field).
    angle_state: Option<Entity<InputState>>,
    /// Retained alpha percentage input for the closed
    /// field (legacy `100 %` pill field; the picker's
    /// slider stays the 0..=255 source).
    alpha_pct: Entity<InputState>,
    hue: Entity<SliderState>,
    saturation: Entity<SliderState>,
    brightness: Entity<SliderState>,
    alpha: Entity<SliderState>,
    active_stop: GradientStop,
    /// Eyedropper picking loop state (Windows).
    picking: bool,
    /// True once the arming click has been released, so
    /// the next press commits instead of the arm click.
    pick_armed: bool,
    pick_sample: Option<[u8; 4]>,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerView {
    /// Create the picker once: slider states seeded at
    /// black (the render-time drift guard syncs them to
    /// the edited color before first paint), slider
    /// subscriptions wired to the panel setters.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        panel: WeakEntity<StylingPanel>,
        kind: ColorKind,
        library: Entity<ColorLibrary>,
        solid_hex: Entity<InputState>,
        gradient_a_hex: Entity<InputState>,
        gradient_b_hex: Entity<InputState>,
        angle_state: Option<Entity<InputState>>,
    ) -> Self {
        let alpha_pct = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("100")
                .step(1.0)
                .min(0.0)
                .max(100.0)
        });
        let hue = cx.new(|_| {
            SliderState::new().min(0.0).max(360.0).step(1.0).default_value(0.0)
        });
        let saturation = cx.new(|_| {
            SliderState::new().min(0.0).max(100.0).step(1.0).default_value(0.0)
        });
        let brightness = cx.new(|_| {
            SliderState::new().min(0.0).max(100.0).step(1.0).default_value(0.0)
        });
        let alpha = cx.new(|_| {
            SliderState::new().min(0.0).max(255.0).step(1.0).default_value(255.0)
        });
        let mut subscriptions = Vec::new();
        for slider in [&hue, &saturation, &brightness, &alpha] {
            subscriptions.push(cx.subscribe(slider, |this, _state, event: &SliderEvent, cx| {
                match event {
                    SliderEvent::Change(_) => this.on_slider_change(cx),
                    SliderEvent::Release(_) => this.on_slider_release(cx),
                }
            }));
        }
        subscriptions.push(cx.subscribe(&alpha_pct, |this, _state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_alpha_pct_change(cx);
            }
        }));
        Self {
            panel,
            kind,
            library,
            solid_hex,
            gradient_a_hex,
            gradient_b_hex,
            angle_state,
            alpha_pct,
            hue,
            saturation,
            brightness,
            alpha,
            active_stop: GradientStop::Start,
            picking: false,
            pick_armed: false,
            pick_sample: None,
            _subscriptions: subscriptions,
        }
    }

    /// Run `apply` against the panel when it still
    /// lives (it owns this view, so a dead weak handle
    /// only happens during teardown).
    fn with_panel(
        &self,
        cx: &mut App,
        apply: impl FnOnce(&mut StylingPanel, &mut Context<StylingPanel>),
    ) {
        if let Some(panel) = self.panel.upgrade() {
            panel.update(cx, apply);
        }
    }

    /// Record `picked` in the shared library recents
    /// (deduped, persisted on change).
    fn record_recent(&self, picked: PickedColor, cx: &mut App) {
        self.library.update(cx, |library, cx| {
            if library.record_recent(picked) {
                library.persist();
                cx.notify();
            }
        });
    }

    /// The rgba currently targeted by sliders/hex: the
    /// solid, or the active gradient stop.
    fn edited_rgba(&self, value: ColorValue) -> [u8; 4] {
        match value {
            ColorValue::Solid(rgba) => rgba,
            ColorValue::Gradient { a, b, .. } => match self.active_stop {
                GradientStop::Start => a,
                GradientStop::End => b,
            },
        }
    }

    /// Sync the four sliders to `rgba` when they drift
    /// (external edits: hex typing, swatches, selection
    /// loads). `set_value` emits no event, so this
    /// cannot feedback into the change handlers; the
    /// half-step epsilon keeps an active drag stable
    /// (HSV round-trips land well inside it).
    fn sync_sliders(&self, window: &mut Window, cx: &mut App, rgba: [u8; 4]) {
        let (hue, saturation, value) = rgba_to_hsv(rgba);
        let targets: [(&Entity<SliderState>, f32); 4] = [
            (&self.hue, hue),
            (&self.saturation, saturation * 100.0),
            (&self.brightness, value * 100.0),
            (&self.alpha, f32::from(rgba[3])),
        ];
        for (state, target) in targets {
            if (state.read(cx).value().start() - target).abs() > 0.5 {
                state.update(cx, |slider, cx| {
                    slider.set_value(target, window, cx);
                });
            }
        }
    }

    /// Apply one edited rgba to the slot the sliders/hex
    /// target (solid, or the active gradient stop),
    /// through the panel's hex setter so working-copy
    /// semantics stay in one place.
    fn apply_edited(&mut self, rgba: [u8; 4], cx: &mut Context<Self>) {
        let kind = self.kind;
        let stop = self.active_stop;
        self.with_panel(cx, |panel, cx| {
            let field = if gradient_on(kind, panel.working_style()) {
                stop_hex_field(kind, stop)
            } else {
                solid_hex_field(kind)
            };
            panel.apply_hex_input(field, &format_hex_rgba(rgba), cx);
            panel.request_control_sync();
        });
    }

    /// The hex state the closed field edits: the solid
    /// color, or the gradient's start stop (legacy pill
    /// shows `solid_color()`, which is stop 0).
    pub(crate) fn closed_hex_state(&self, gradient: bool) -> Entity<InputState> {
        if gradient {
            self.gradient_a_hex.clone()
        } else {
            self.solid_hex.clone()
        }
    }

    /// The closed field's alpha percentage state
    /// (solid values only; gradients hide alpha, legacy
    /// parity).
    pub(crate) fn alpha_pct_state(&self) -> Entity<InputState> {
        self.alpha_pct.clone()
    }

    /// The gradient angle state, when this field supports
    /// gradients (shadows do not).
    pub(crate) fn angle_input(&self) -> Option<Entity<InputState>> {
        self.angle_state.clone()
    }

    /// The edited RGBA for the current working value.
    fn current_rgba(&self, cx: &App) -> Option<[u8; 4]> {
        let panel = self.panel.upgrade()?;
        let value = value_for_kind(self.kind, panel.read(cx).working_style());
        Some(self.edited_rgba(value))
    }

    /// Closed-field alpha typing: apply the parsed
    /// percentage to the edited slot's alpha, keeping its
    /// RGB (legacy `% ` field edits alpha only).
    fn on_alpha_pct_change(&mut self, cx: &mut Context<Self>) {
        let text = self.alpha_pct.read(cx).value();
        let Some(percent) = parse_alpha_percent(&text) else {
            return;
        };
        let Some(mut rgba) = self.current_rgba(cx) else {
            return;
        };
        rgba[3] = alpha_percent_to_byte(percent);
        self.apply_edited(rgba, cx);
    }

    /// Wheel/stepper alpha step in percentage points.
    /// Clamped to `0..=100`; a step at the bound is a
    /// no-op (legacy stepper behavior).
    pub(crate) fn step_alpha(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(rgba) = self.current_rgba(cx) else {
            return;
        };
        let next = (alpha_byte_to_percent(rgba[3]) + delta).clamp(0, 100);
        let mut rgba = rgba;
        rgba[3] = alpha_percent_to_byte(next as f32);
        self.apply_edited(rgba, cx);
        cx.notify();
    }

    /// Wheel/stepper gradient-angle step in degrees
    /// (wraps through `0..360`).
    pub(crate) fn step_angle(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some(panel) = self.panel.upgrade() else {
            return;
        };
        let value = value_for_kind(self.kind, panel.read(cx).working_style());
        let ColorValue::Gradient { angle, .. } = value else {
            return;
        };
        let kind = self.kind;
        self.with_panel(cx, |panel, cx| {
            set_gradient_angle_on(panel, kind, angle + delta, cx);
            panel.request_control_sync();
        });
        cx.notify();
    }

    /// Keep the closed alpha text on the current value when
    /// the input is not focused (external edits, slider
    /// drags, eyedropper commits). `set_value` emits no
    /// change event, so this cannot feed back.
    fn sync_alpha_pct(&self, window: &mut Window, cx: &mut App, alpha: u8) {
        sync_input_text(
            &self.alpha_pct,
            SharedString::from(format!("{}", alpha_byte_to_percent(alpha))),
            window,
            cx,
        );
    }

    /// Apply a whole picked value (library/recents
    /// swatch, eyedropper commit in solid context):
    /// solids turn the gradient off, gradients set both
    /// stops (angle unchanged). Records a recent.
    pub(crate) fn apply_picked_color(&mut self, picked: PickedColor, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.with_panel(cx, |panel, cx| {
            match picked {
                PickedColor::Solid(rgba) => {
                    set_gradient_mode(panel, kind, false, cx);
                    panel.apply_hex_input(
                        solid_hex_field(kind),
                        &format_hex_rgba(rgba),
                        cx,
                    );
                }
                PickedColor::Gradient { a, b } => {
                    set_gradient_mode(panel, kind, true, cx);
                    panel.apply_hex_input(
                        stop_hex_field(kind, GradientStop::Start),
                        &format_hex_rgba(a),
                        cx,
                    );
                    panel.apply_hex_input(
                        stop_hex_field(kind, GradientStop::End),
                        &format_hex_rgba(b),
                        cx,
                    );
                }
            }
            panel.request_control_sync();
        });
        self.record_recent(picked, cx);
        cx.notify();
    }

    /// Live slider drag: recompose HSVA from the four
    /// slider values and apply to the edited slot.
    fn on_slider_change(&mut self, cx: &mut Context<Self>) {
        let rgba = self.slider_rgba(cx);
        self.apply_edited(rgba, cx);
    }

    /// Slider commit (release/keyboard step): record
    /// the settled color as a recent.
    fn on_slider_release(&mut self, cx: &mut Context<Self>) {
        let rgba = self.slider_rgba(cx);
        self.record_recent(PickedColor::Solid(rgba), cx);
    }

    /// Current HSVA slider composition as RGBA bytes.
    fn slider_rgba(&self, cx: &App) -> [u8; 4] {
        let hue = self.hue.read(cx).value().start();
        let saturation = self.saturation.read(cx).value().start() / 100.0;
        let value = self.brightness.read(cx).value().start() / 100.0;
        let alpha = self.alpha.read(cx).value().start().round().clamp(0.0, 255.0) as u8;
        hsv_to_rgba(hue, saturation, value, alpha)
    }

    /// Toggle solid/gradient mode (gradient-capable
    /// fields only; shadows never reach here).
    fn set_mode(&mut self, gradient: bool, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.with_panel(cx, |panel, cx| {
            set_gradient_mode(panel, kind, gradient, cx);
            panel.request_control_sync();
        });
        cx.notify();
    }

    /// Arm/disarm the eyedropper picking loop.
    fn toggle_picking(&mut self, cx: &mut Context<Self>) {
        if self.picking {
            self.picking = false;
        } else if eyedropper_available() {
            self.picking = true;
            self.pick_armed = false;
            self.pick_sample = None;
        }
        cx.notify();
    }

    /// One picking-loop tick (registered per frame from
    /// render while picking): refresh the live sample,
    /// arm after the arming click releases, and commit
    /// on the next left-button press.
    fn poll_pick(&mut self, cx: &mut Context<Self>) {
        if !self.picking {
            return;
        }
        if let Some(sample) = sample_under_cursor() {
            self.pick_sample = Some(sample);
        }
        if !self.pick_armed {
            if !pick_button_down() {
                self.pick_armed = true;
            }
        } else if pick_button_down() {
            self.picking = false;
            if let Some(rgba) = self.pick_sample {
                self.apply_edited(rgba, cx);
                self.record_recent(PickedColor::Solid(rgba), cx);
            }
        }
        cx.notify();
    }

    /// One labeled slider row (label, slider, value).
    fn slider_row(
        &self,
        label: &'static str,
        state: &Entity<SliderState>,
        shown: String,
        cx: &App,
    ) -> impl IntoElement {
        div().flex().flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(72.0))
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(Slider::new(state)))
            .child(
                div()
                    .w(px(28.0))
                    .flex_none()
                    .text_xs()
                    .child(shown),
            )
    }
}

impl Render for ColorPickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(panel) = self.panel.upgrade() else {
            return div()
                .child("Color picker unavailable.")
                .into_any_element();
        };
        // While picking, poll once per frame (the poll
        // notifies, which re-renders and re-registers).
        if self.picking {
            let this = cx.entity();
            window.on_next_frame(move |_window, cx| {
                this.update(cx, |this, cx| this.poll_pick(cx));
            });
        }
        let (value, enabled) = {
            let panel_state = panel.read(cx);
            (
                value_for_kind(self.kind, panel_state.working_style()),
                panel_state.bound_entry().is_some(),
            )
        };
        let edited_rgba = self.edited_rgba(value);
        self.sync_sliders(window, cx, edited_rgba);
        self.sync_alpha_pct(window, cx, edited_rgba[3]);
        let gradient = matches!(value, ColorValue::Gradient { .. });
        let capable = self.kind != ColorKind::Shadow;
        let ix = self.kind.ix();
        let theme = cx.theme();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let this = cx.entity();

        let mut body = div()
            .w(px(300.0))
            .flex()
            .flex_col()
            .gap_2();

        // Mode toggle + eyedropper.
        let mut mode_row = div().flex().flex_row().items_center().gap_2();
        if capable {
            let solid_this = this.clone();
            let gradient_this = this.clone();
            mode_row = mode_row
                .child(
                    Button::new(("color-picker-mode-solid", ix))
                        .small()
                        .label("Solid")
                        .selected(!gradient)
                        .disabled(!enabled)
                        .on_click(move |_event, _window, cx| {
                            solid_this.update(cx, |this, cx| this.set_mode(false, cx));
                        }),
                )
                .child(
                    Button::new(("color-picker-mode-gradient", ix))
                        .small()
                        .label("Gradient")
                        .selected(gradient)
                        .disabled(!enabled)
                        .on_click(move |_event, _window, cx| {
                            gradient_this.update(cx, |this, cx| this.set_mode(true, cx));
                        }),
                );
        }
        let pick_this = this.clone();
        let picking = self.picking;
        mode_row = mode_row
            .child(div().flex_1().min_w_0())
            .child(
            Button::new(("color-picker-eyedropper", ix))
                .small()
                .label(if picking { "Cancel pick" } else { "Pick" })
                .disabled(!enabled || !eyedropper_available())
                .on_click(move |_event, _window, cx| {
                    pick_this.update(cx, |this, cx| this.toggle_picking(cx));
                }),
        );
        body = body.child(mode_row);

        // Live eyedropper preview while picking.
        if picking {
            let (sample_bg, sample_text) = match self.pick_sample {
                Some(rgba) => (
                    rgba_to_hsla(rgba),
                    SharedString::from(format_hex_rgba(rgba)),
                ),
                None => (theme.muted, SharedString::from("…")),
            };
            body = body.child(
                div().flex().flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(border)
                            .bg(sample_bg),
                    )
                    .child(div().text_xs().child(sample_text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child("Click anywhere to pick the pixel under the cursor."),
                    ),
            );
        }

        // HSVA sliders for the edited slot.
        let hue_value = self.hue.read(cx).value().start();
        let saturation_value = self.saturation.read(cx).value().start();
        let brightness_value = self.brightness.read(cx).value().start();
        let alpha_value = self.alpha.read(cx).value().start();
        body = body
            .child(self.slider_row(
                "Hue",
                &self.hue,
                format!("{}", hue_value.round() as i32),
                cx,
            ))
            .child(self.slider_row(
                "Saturation",
                &self.saturation,
                format!("{}%", saturation_value.round() as i32),
                cx,
            ))
            .child(self.slider_row(
                "Brightness",
                &self.brightness,
                format!("{}%", brightness_value.round() as i32),
                cx,
            ))
            .child(self.slider_row(
                "Alpha",
                &self.alpha,
                format!("{}", alpha_value.round() as i32),
                cx,
            ));

        // Hex entry for the edited slot (+ stop picker).
        let (hex_label, hex_state) = if gradient {
            match self.active_stop {
                GradientStop::Start => ("Start hex", self.gradient_a_hex.clone()),
                GradientStop::End => ("End hex", self.gradient_b_hex.clone()),
            }
        } else {
            ("Hex", self.solid_hex.clone())
        };
        let mut hex_row = div().flex().flex_row().items_center().gap_2();
        if gradient {
            for (stop, label) in [
                (GradientStop::Start, "Start"),
                (GradientStop::End, "End"),
            ] {
                let stop_this = this.clone();
                let color = match (stop, value) {
                    (GradientStop::Start, ColorValue::Gradient { a, .. }) => a,
                    (_, ColorValue::Gradient { b, .. }) => b,
                    _ => [0, 0, 0, 255],
                };
                let stop_ix = ix * 2 + usize::from(stop == GradientStop::End);
                hex_row = hex_row
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(border)
                            .bg(rgba_to_hsla(color)),
                    )
                    .child(
                        Button::new(("color-picker-stop", stop_ix))
                            .small()
                            .label(label)
                            .selected(self.active_stop == stop)
                            .disabled(!enabled)
                            .on_click(move |_event, _window, cx| {
                                stop_this.update(cx, |this, cx| {
                                    this.active_stop = stop;
                                    cx.notify();
                                });
                            }),
                    );
            }
        }
        hex_row = hex_row
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(hex_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&hex_state).small().disabled(!enabled)),
            );
        body = body.child(hex_row);

        // Gradient preview strip + angle.
        if let ColorValue::Gradient { a, b, .. } = value {
            let segments: Vec<_> = (0..28)
                .map(|i| {
                    let t = i as f32 / 27.0;
                    div()
                        .flex_1()
                        .h(px(16.0))
                        .bg(rgba_to_hsla(lerp_rgba(a, b, t)))
                })
                .collect();
            body = body.child(
                div()
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .child(div().flex().flex_row().children(segments)),
            );
            if let Some(angle_state) = &self.angle_state {
                body = body.child(
                    div().flex().flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(72.0))
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .child("Angle"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(NumberInput::new(angle_state).small().disabled(!enabled)),
                        ),
                );
            }
        }

        // Shared library: set tabs + swatch grid + add.
        let stored = self.library.read(cx).stored().clone();
        let active = stored
            .active_tab
            .min(stored.sets.len().saturating_sub(1));
        body = body.child(picker_title("Library", cx));
        let mut set_row = div().flex().flex_row().flex_wrap().gap_1();
        for (set_ix, set) in stored.sets.iter().enumerate() {
            let library = self.library.clone();
            set_row = set_row.child(
                Button::new(("color-picker-set", set_ix))
                    .small()
                    .label(SharedString::from(set.name.clone()))
                    .selected(set_ix == active)
                    .disabled(!enabled)
                    .on_click(move |_event, _window, cx| {
                        library.update(cx, |library, cx| {
                            if library.set_active_tab(set_ix) {
                                library.persist();
                                cx.notify();
                            }
                        });
                    }),
            );
        }
        body = body.child(set_row);
        let mut library_grid = div()
            .id("color-picker-library-grid")
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1();
        let active_colors: Vec<PickedColor> = stored
            .sets
            .get(active)
            .map(|set| {
                set.colors
                    .iter()
                    .filter_map(PickedColor::from_stored)
                    .collect()
            })
            .unwrap_or_default();
        if active_colors.is_empty() {
            library_grid = library_grid.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("No swatches in this set yet."),
            );
        }
        for (swatch_ix, picked) in active_colors.iter().enumerate() {
            let picked = *picked;
            let picker = this.clone();
            library_grid = library_grid.child(swatch(
                "color-picker-library-swatch",
                swatch_ix,
                picked,
                border,
                move |_window, cx| {
                    picker.update(cx, |this, cx| this.apply_picked_color(picked, cx));
                },
            ));
        }
        body = body
            .child(
                div()
                    .debug_selector({
                        let ix = self.kind.ix();
                        move || format!("color-picker-library-{ix}")
                    })
                    .child(library_grid),
            )
            .child({
                let library = self.library.clone();
                let current = value.picked();
                Button::new(("color-picker-add-current", ix))
                    .small()
                    .label("Add current to library")
                    .disabled(!enabled)
                    .on_click(move |_event, _window, cx| {
                        library.update(cx, |library, cx| {
                            if library.add_to_active_set(current) {
                                library.persist();
                                cx.notify();
                            }
                        });
                    })
            });

        // Recents (newest first), click to re-apply.
        body = body.child(picker_title("Recents", cx));
        let recents: Vec<PickedColor> = stored
            .recents
            .iter()
            .filter_map(PickedColor::from_stored)
            .collect();
        let mut recents_grid = div()
            .id("color-picker-recents-grid")
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1();
        if recents.is_empty() {
            recents_grid = recents_grid.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("No recent colors yet."),
            );
        }
        for (recent_ix, picked) in recents.iter().enumerate() {
            let picked = *picked;
            let picker = this.clone();
            recents_grid = recents_grid.child(swatch(
                "color-picker-recents-swatch",
                recent_ix,
                picked,
                border,
                move |_window, cx| {
                    picker.update(cx, |this, cx| this.apply_picked_color(picked, cx));
                },
            ));
        }
        body = body.child(
            div()
                .debug_selector({
                    let ix = self.kind.ix();
                    move || format!("color-picker-recents-{ix}")
                })
                .child(recents_grid),
        );

        body.into_any_element()
    }
}

/// Closed color field: current-value swatch plus a
/// button (value label) opening the full picker
/// popover. Value-like (`RenderOnce`): the caller
/// passes the current value snapshot and the retained
/// picker entity created once by the panel.
#[derive(IntoElement)]
pub(crate) struct StyleColorField {
    kind: ColorKind,
    label: Option<SharedString>,
    value: ColorValue,
    enabled: bool,
    picker: Entity<ColorPickerView>,
}

impl StyleColorField {
    pub(crate) fn new(
        kind: ColorKind,
        label: Option<SharedString>,
        value: ColorValue,
        enabled: bool,
        picker: Entity<ColorPickerView>,
    ) -> Self {
        Self {
            kind,
            label,
            value,
            enabled,
            picker,
        }
    }
}

impl RenderOnce for StyleColorField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ix = self.kind.ix();
        let theme = cx.theme();
        let gradient = matches!(self.value, ColorValue::Gradient { .. });
        let (hex_state, alpha_state, angle_state) = {
            let picker = self.picker.read(cx);
            (
                picker.closed_hex_state(gradient),
                picker.alpha_pct_state(),
                picker.angle_input(),
            )
        };
        // Keep the inline alpha text on the current value while the
        // closed pill renders the authoritative working copy.
        if let ColorValue::Solid(rgba) = self.value {
            sync_input_text(
                &alpha_state,
                SharedString::from(format!("{}", alpha_byte_to_percent(rgba[3]))),
                window,
                cx,
            );
        }
        // Iced's pill border: hover brightens, focus uses the accent.
        let focused = input_focused(&hex_state, window, cx)
            || (!gradient && input_focused(&alpha_state, window, cx))
            || (gradient
                && angle_state
                    .as_ref()
                    .is_some_and(|state| input_focused(state, window, cx)));
        let pill_border = if focused { theme.ring } else { theme.border };
        let ring = theme.ring;
        let swatch = match self.value {
            ColorValue::Solid(rgba) => div()
                .w(px(20.0))
                .h(px(20.0))
                .flex_none()
                .rounded(px(4.0))
                .border_1()
                .border_color(theme.border)
                .bg(rgba_to_hsla(rgba))
                .into_any_element(),
            ColorValue::Gradient { a, b, .. } => div()
                .w(px(20.0))
                .h(px(20.0))
                .flex_none()
                .rounded(px(4.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border)
                .child(
                    div().flex().flex_row()
                        .size_full()
                        .child(div().flex_1().h_full().bg(rgba_to_hsla(a)))
                        .child(div().flex_1().h_full().bg(rgba_to_hsla(b))),
                )
                .into_any_element(),
        };
        // Swatch opens the retained picker (the rest of the pill is
        // inline-editable, legacy HexColorInput parity).
        let swatch_trigger = Button::new(("style-color-swatch", ix))
            .ghost()
            .small()
            .p(px(0.0))
            .w(px(20.0))
            .h(px(20.0))
            .accessibility_label(format!("Color {}", self.value.label()))
            .tooltip("Open color picker")
            .disabled(!self.enabled)
            .child(swatch);
        let popover = Popover::new(("style-color-popover", ix))
            .trigger(swatch_trigger)
            .child(self.picker.clone());

        // Editable hex, inline in the pill: typing applies through
        // the panel's existing hex subscription (live, legacy).
        let hex_input = div()
            .debug_selector(move || format!("style-color-hex-{ix}"))
            .flex_1()
            .min_w_0()
            .child(
                Input::new(&hex_state)
                    .small()
                    .appearance(false)
                    .focus_bordered(false)
                    .disabled(!self.enabled),
            );

        let alpha_picker = self.picker.clone();
        let alpha_scroll = move |event: &ScrollEvent, _window: &mut Window, cx: &mut App| {
            let Some((steps, large)) = scroll_step(event) else {
                return;
            };
            let delta = if large { steps * 10 } else { steps };
            alpha_picker.update(cx, |this, cx| this.step_alpha(delta, cx));
            cx.stop_propagation();
        };
        let alpha_control = div()
            .debug_selector(move || format!("style-color-alpha-{ix}"))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(1.0))
            .flex_none()
            .on_scroll(alpha_scroll)
            .child(
                NumberInput::new(&alpha_state)
                    .small()
                    .appearance(false)
                    .stepper(false)
                    .w(px(32.0))
                    .disabled(!self.enabled),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.muted_foreground)
                    .child("%"),
            );

        let angle_picker = self.picker.clone();
        let angle_scroll = move |event: &ScrollEvent, _window: &mut Window, cx: &mut App| {
            let Some((steps, large)) = scroll_step(event) else {
                return;
            };
            let step = if large { 15.0 } else { 1.0 };
            angle_picker.update(cx, |this, cx| {
                this.step_angle(f32::from(steps) * step, cx);
            });
            cx.stop_propagation();
        };
        let angle_control = angle_state.as_ref().map(|state| {
            div()
                .debug_selector(move || format!("style-color-angle-{ix}"))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .flex_none()
                .text_size(px(12.0))
                .on_scroll(angle_scroll)
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(IconName::Compass),
                )
                .child(
                    NumberInput::new(state)
                        .small()
                        .appearance(false)
                        .stepper(false)
                        .w(px(32.0))
                        .disabled(!self.enabled),
                )
        });

        let mut pill = div()
            .id(("style-color-pill", ix))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(24.0))
            .w_full()
            .min_w_0()
            .rounded(px(4.0))
            .border_1()
            .border_color(pill_border)
            .bg(theme.input_background())
            .px(px(2.0))
            .hover(move |style| style.border_color(ring))
            .child(popover)
            .child(hex_input);
        // Legacy pill: solid shows the alpha percentage, a gradient
        // shows the shared angle (alpha is hidden for gradients).
        if gradient {
            if let Some(angle_control) = angle_control {
                pill = pill.child(angle_control);
            }
        } else {
            pill = pill.child(alpha_control);
        }
        let mut wrapped = div()
            .debug_selector(move || format!("style-color-field-{ix}"))
            .child(pill);
        if let Some(label) = self.label {
            wrapped = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(wrapped);
        }
        wrapped
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, ImageId, NewEntry, Project, Quad};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, point, px,
    };

    use super::{
        ColorValue, alpha_byte_to_percent, alpha_percent_to_byte, colorref_to_rgba,
        eyedropper_available, hsv_to_rgba, lerp_rgba, parse_alpha_percent, rgba_to_hsv,
        scroll_step,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::color_library::PickedColor;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::panels::styling::StylingPanel;
    use crate::features::project::panels::styling::sections::ColorKind;

    #[test]
    fn hsv_round_trips_known_colors() {
        // Primaries and secondaries land exactly.
        for (rgba, hsv) in [
            ([255, 0, 0, 255], (0.0, 1.0, 1.0)),
            ([0, 255, 0, 255], (120.0, 1.0, 1.0)),
            ([0, 0, 255, 255], (240.0, 1.0, 1.0)),
            ([255, 255, 0, 255], (60.0, 1.0, 1.0)),
            ([0, 255, 255, 255], (180.0, 1.0, 1.0)),
            ([255, 0, 255, 255], (300.0, 1.0, 1.0)),
            ([255, 255, 255, 255], (0.0, 0.0, 1.0)),
            ([0, 0, 0, 255], (0.0, 0.0, 0.0)),
        ] {
            assert_eq!(rgba_to_hsv(rgba), hsv, "{rgba:?}");
            assert_eq!(hsv_to_rgba(hsv.0, hsv.1, hsv.2, 255), rgba);
        }
        // Gray keeps hue 0/saturation 0 and round-trips.
        let gray = [128, 128, 128, 200];
        let (h, s, v) = rgba_to_hsv(gray);
        assert_eq!(h, 0.0);
        assert_eq!(s, 0.0);
        assert_eq!(hsv_to_rgba(h, s, v, gray[3]), gray);
        // Arbitrary colors round-trip within one byte.
        for rgba in [[10, 20, 30, 255], [200, 130, 45, 90], [1, 2, 3, 4]] {
            let (h, s, v) = rgba_to_hsv(rgba);
            let back = hsv_to_rgba(h, s, v, rgba[3]);
            for channel in 0..3 {
                assert!(
                    (i32::from(back[channel]) - i32::from(rgba[channel])).abs() <= 1,
                    "{rgba:?} -> {back:?}"
                );
            }
            assert_eq!(back[3], rgba[3]);
        }
    }

    #[test]
    fn hsv_clamps_and_wraps() {
        assert_eq!(hsv_to_rgba(360.0, 1.0, 1.0, 255), [255, 0, 0, 255]);
        assert_eq!(hsv_to_rgba(-120.0, 1.0, 1.0, 255), [0, 0, 255, 255]);
        assert_eq!(hsv_to_rgba(0.0, 2.0, 2.0, 255), [255, 0, 0, 255]);
        assert_eq!(hsv_to_rgba(0.0, -1.0, -1.0, 255), [0, 0, 0, 255]);
    }

    #[test]
    fn lerp_hits_endpoints_and_midpoint() {
        let a = [0, 0, 0, 255];
        let b = [255, 100, 50, 0];
        assert_eq!(lerp_rgba(a, b, 0.0), a);
        assert_eq!(lerp_rgba(a, b, 1.0), b);
        assert_eq!(lerp_rgba(a, b, 0.5), [128, 50, 25, 128]);
        assert_eq!(lerp_rgba(a, b, -1.0), a);
        assert_eq!(lerp_rgba(a, b, 2.0), b);
    }

    #[test]
    fn colorref_converts_bgr_byte_order() {
        // COLORREF 0x00BBGGRR: R=0x33, G=0x22, B=0x11.
        assert_eq!(colorref_to_rgba(0x0011_2233), [0x33, 0x22, 0x11, 255]);
        assert_eq!(colorref_to_rgba(0x0000_0000), [0, 0, 0, 255]);
        assert_eq!(colorref_to_rgba(0x00FF_FFFF), [255, 255, 255, 255]);
    }

    #[test]
    fn eyedropper_availability_matches_platform() {
        assert_eq!(eyedropper_available(), cfg!(windows));
    }

    #[test]
    fn alpha_percentage_parses_and_clamps() {
        assert_eq!(parse_alpha_percent("50"), Some(50.0));
        assert_eq!(parse_alpha_percent(" 12.5 "), Some(12.5));
        assert_eq!(parse_alpha_percent("250"), Some(100.0));
        assert_eq!(parse_alpha_percent("-3"), Some(0.0));
        for junk in ["", "-", "abc", "NaN"] {
            assert_eq!(parse_alpha_percent(junk), None, "{junk:?}");
        }
        assert_eq!(alpha_percent_to_byte(0.0), 0);
        assert_eq!(alpha_percent_to_byte(50.0), 128);
        assert_eq!(alpha_percent_to_byte(100.0), 255);
        assert_eq!(alpha_byte_to_percent(0), 0);
        assert_eq!(alpha_byte_to_percent(128), 50);
        assert_eq!(alpha_byte_to_percent(255), 100);
    }

    #[test]
    fn wheel_steps_follow_scroll_direction_and_shift() {
        let mut event = ScrollEvent {
            position: point(px(0.0), px(0.0)),
            delta: ScrollDelta::Lines(point(0.0, 1.0)),
            ..Default::default()
        };
        assert_eq!(scroll_step(&event), Some((1, false)));
        event.delta = ScrollDelta::Lines(point(0.0, -2.0));
        assert_eq!(scroll_step(&event), Some((-1, false)));
        event.modifiers = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(scroll_step(&event), Some((-1, true)));
        event.delta = ScrollDelta::Pixels(point(px(0.0), px(0.0)));
        assert_eq!(scroll_step(&event), None);
    }

    #[test]
    fn color_value_labels_use_model_hex() {
        assert_eq!(ColorValue::Solid([255, 128, 0, 255]).label(), "#FF8000");
        assert_eq!(ColorValue::Solid([0, 0, 0, 0]).label(), "None");
        let gradient = ColorValue::Gradient {
            a: [255, 0, 0, 255],
            b: [0, 0, 255, 128],
            angle: 90.0,
        };
        assert_eq!(gradient.label(), "#FF0000 -> #0000FF80");
        assert_eq!(
            gradient.picked(),
            PickedColor::Gradient {
                a: [255, 0, 0, 255],
                b: [0, 0, 255, 128]
            }
        );
    }

    fn model_with_one_entry(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::Entity<ProjectModel>, easyscanlate_model::EntryId) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id: ImageId = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "alpha".to_string(),
                        score: 0.9,
                        quad: Quad {
                            points: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                        },
                    }],
                    cx,
                )
            })
            .expect("non-empty entry batch");
        (model, ids[0])
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: gpui_kit::Entity<ProjectModel>,
    ) -> (gpui_kit::Entity<StylingPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|window, cx| StylingPanel::new(window, model, cx));
        (panel, vcx.clone())
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    /// Acceptance: solid + gradient applies land in the
    /// working copy (and record recents), and slider
    /// edits retarget the active gradient stop.
    #[gpui_kit::test]
    fn picker_applies_solid_gradient_and_slider_edits(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        let changed = panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        assert!(changed);
        draw(&mut vcx);

        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        let orange = [255, 128, 0, 255];
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(PickedColor::Solid(orange), cx)
        });
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color, orange);
        assert!(!working.text_gradient);
        // The apply recorded a recent in the shared library.
        let recents = picker.update(cx, |picker, cx| {
            picker
                .library
                .read(cx)
                .stored()
                .recents
                .clone()
        });
        assert_eq!(
            recents.first(),
            Some(&PickedColor::Solid(orange).to_stored())
        );

        // Gradient apply: stops land, angle (default 180)
        // is preserved, and the gradient turns on.
        let gradient = PickedColor::Gradient {
            a: [255, 0, 0, 255],
            b: [0, 0, 255, 255],
        };
        picker.update(cx, |picker, cx| picker.apply_picked_color(gradient, cx));
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert!(working.text_gradient);
        assert_eq!(working.gradient_a, [255, 0, 0, 255]);
        assert_eq!(working.gradient_b, [0, 0, 255, 255]);
        assert_eq!(working.gradient_angle, 180.0);

        // Slider edit: hue 240 / sat 100 / brightness 100
        // retargets the active (start) stop to blue.
        let (hue, saturation, brightness) = picker.update(cx, |picker, _cx| {
            (picker.hue.clone(), picker.saturation.clone(), picker.brightness.clone())
        });
        vcx.update(|window, cx| {
            for (state, value) in [(&hue, 240.0), (&saturation, 100.0), (&brightness, 100.0)] {
                state.update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        });
        picker.update(cx, |picker, cx| picker.on_slider_change(cx));
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.gradient_a, [0, 0, 255, 255]);
        assert_eq!(working.gradient_b, [0, 0, 255, 255]);
    }

    /// Acceptance: the closed pill is inline-editable —
    /// typing hex and alpha in the pill applies live with
    /// no popover, and a gradient swaps the alpha field for
    /// the editable angle (legacy `HexColorInput` parity).
    #[gpui_kit::test]
    fn closed_field_edits_hex_alpha_and_angle_inline(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        // The editable fields are in the closed pill; the
        // picker body stays closed.
        assert!(vcx.debug_bounds("style-color-hex-0").is_some());
        assert!(vcx.debug_bounds("style-color-alpha-0").is_some());
        assert!(vcx.debug_bounds("color-picker-library-0").is_none());

        // Hex edit: focus, select all, type over.
        let hex = vcx.debug_bounds("style-color-hex-0").unwrap();
        vcx.simulate_mouse_down(hex.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(hex.center(), MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("#00FF00");
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color, [0, 255, 0, 255]);

        // Alpha edit: same pill, percentage only.
        let alpha = vcx.debug_bounds("style-color-alpha-0").unwrap();
        vcx.simulate_mouse_down(alpha.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(alpha.center(), MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("50");
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color, [0, 255, 0, 128]);

        // Gradient: alpha is hidden, the angle input takes its place.
        panel.update(cx, |panel, cx| panel.set_fill_gradient(true, cx));
        draw(&mut vcx);
        assert!(vcx.debug_bounds("style-color-angle-0").is_some());
        assert!(vcx.debug_bounds("style-color-alpha-0").is_none());
    }

    /// Visual: the closed field draws, and clicking its
    /// swatch opens the picker popover with library + recents.
    #[gpui_kit::test]
    fn field_opens_picker_popover_with_library(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let bounds = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-library-0").is_some(),
            "picker popover shows the library section"
        );
        assert!(
            vcx.debug_bounds("color-picker-recents-0").is_some(),
            "picker popover shows the recents section"
        );
    }
}