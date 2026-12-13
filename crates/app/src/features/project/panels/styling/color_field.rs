//! Project-owned full custom color picker (issue #128,
//! plan section 8.7, ADR-0001 D2/D5): `StyleColorField`
//! is the closed pill (swatch opener plus inline RGB
//! hex, alpha percent, and gradient-angle editors) and
//! `ColorPickerView` is the retained popover body with
//! solid + gradient editing, hex entry, the shared
//! library/recents, and the Windows eyedropper.
//!
//! Deliberately NOT `gpui_component::ColorPicker`: the
//! kit picker has no gradient stops/angle and no
//! library/recents seeding (ADR D5), so the whole
//! surface is composed here from kit primitives that do
//! exist: `Popover` (trigger + dismissal/focus),
//! `Slider` (the invisible interaction layer under the
//! hue and alpha tracks), `Input` (the panel's retained
//! hex states), `NumberInput` (gradient angle), and plain
//! `div` swatches. The gradient preview is a row of
//! interpolated segments.
//!
//! Iced parity (SP-02): the legacy 149px saturation/value
//! square plus the colored hue strip are painted here from
//! layered linear gradients and flex segments instead of
//! four flat theme-colored slider tracks. Each strip keeps
//! a transparent kit `Slider` over it so drag, focus and
//! keyboard stepping still work; the square keeps the
//! remembered hue while saturation/value reach zero (iced
//! never re-derives it there).
//!
//! Iced parity (SP-03): the library tab bar keeps iced's set
//! management — a trailing "+" opens an inline name prompt
//! (Add/Cancel, Enter submits), and every tab carries a close
//! "x" while more than one set exists; the last set cannot be
//! closed (iced `swatch_remove_index`).
//!
//! Iced parity (SP-04): the popover footer matches the
//! legacy picker — Original/New comparison panels at the
//! top of the body and Reset/OK below it. "Original" is
//! the value captured when the popover opens; Reset
//! restores it live and keeps the picker open; OK records
//! the settled value as a recent and dismisses. Outside
//! click and Escape stay the cancel path (the legacy
//! inline picker has no Cancel button either).
//!
//! Iced parity (SP-05): the picker's channel section has
//! the legacy RGB/HSV tabs and four rows each (R/G/B/A or
//! H/S/V/A) with colored tracks, drag/keyboard stepping
//! and editable value fields. Alpha reads and edits as a
//! percentage everywhere (the retained slider, the A row
//! and its field), matching the closed pill rather than a
//! raw 0-255 byte.
//!
//! Iced parity (SP-06): gradient mode keeps iced's stop
//! bar with two colored pins, a Rect/HSV/RGBA editor tab
//! and one continuous angle-aware preview. Dragging a pin
//! sets that stop's offset (clamped so the stops cannot
//! cross); clicking a pin (or the bar) selects the stop
//! the sliders and hex field edit. Offsets are view-local:
//! the styling model stores only the two stop colors, as
//! the legacy app did.
//!
//! Iced parity (SP-08): the eyedropper button keeps iced's
//! pipette glyph (an icon-only button, selected while
//! picking) and, while picking, the cursor carries the
//! legacy magnifier lens - a 13x13 grid of 12px source
//! pixels with a crosshair ring on the exact pixel sampled
//! and a 20px `#RRGGBB` pill below it. The lens is a
//! deferred window-relative overlay, flipped and clamped
//! inside the window exactly like iced's
//! `lens_backdrop_rect`.
//!
//! Iced parity (SP-12): the popover keeps iced's top-level
//! `[Color | Gradient | Library]` tabs, so the shared library
//! and recents render on their own page instead of expanding
//! under every editor, and the 300px column caps at iced's
//! 700px dialog height (or the current window) with an inner
//! scroll instead of clipping against the window/dock.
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
//! samples the 13x13 pixel neighborhood under the cursor
//! (GDI `GetPixel` at `GetCursorPos`) for the live lens,
//! and the next left-button press (`GetAsyncKeyState`)
//! commits the center pixel. No screenshot or hook
//! machinery: the OS call reads the desktop pixels
//! directly, a superset of the legacy window-screenshot
//! picker. Other platforms render the button disabled
//! (the capability seam is explicit in
//! [`eyedropper_available`]).

use easyscanlate_model::{EntryStyle, format_hex_rgba};
use gpui_kit::Focusable as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::*;

use super::HexField;
use super::StylingPanel;
use super::presets::{checkerboard_layer, rgba_to_hsla};
use super::sections::ColorKind;
use crate::features::project::color_library::{ColorLibrary, PickedColor};
use crate::shell::theme::design_rems;
use crate::shell::theme::TEXT_SMALL;

/// Iced parity (SP-12): the 300px single-column dialog
/// body (`color_picker/overlay.rs` `CONTENT_WIDTH`).
const PICKER_BODY_WIDTH: f32 = 300.0;
/// Iced's `DIALOG_MAX_SIZE.height`: the tallest picker
/// content (SP-12).
const PICKER_BODY_MAX_HEIGHT: f32 = 700.0;
/// Window/popover chrome reserved when clamping the picker
/// body against a short window: title bar, popover padding
/// and the pinned Reset/OK footer (SP-12).
const PICKER_WINDOW_RESERVE: f32 = 160.0;
/// Height of the picker's top tab row and its gap, kept
/// outside the scrolling body (SP-12).
const PICKER_TAB_ROW_HEIGHT: f32 = 36.0;
/// Iced parity (SP-02): the 149px saturation/value square
/// (`color_picker/overlay.rs` `SQUARE_DIM`).
const SV_SQUARE_DIM: f32 = 149.0;
/// Height of the colored hue/alpha strips (iced's
/// `HUE_SLIDER_HEIGHT`).
const TRACK_HEIGHT: f32 = 16.0;
/// Diameter of a strip handle and of the square indicator.
const TRACK_HANDLE_DIM: f32 = 16.0;

/// Iced parity (SP-08): the eyedropper magnifier geometry
/// (legacy `LENS_SRC_RADIUS`, `LENS_CELL`, `LENS_GAP`,
/// `LENS_PAD`, `LENS_PILL_HEIGHT`, `LENS_CURSOR_MARGIN`).
/// The lens samples a 13x13 pixel neighborhood around the
/// hovered pixel, one 12px cell per pixel with a 1px grid
/// gap, inside a 5px-padded backdrop with a 20px hex pill.
const LENS_SRC_RADIUS: usize = 6;
const LENS_GRID: usize = 2 * LENS_SRC_RADIUS + 1;
const LENS_CELLS: usize = LENS_GRID * LENS_GRID;
/// Index of the hovered pixel inside `LENS_CELLS`.
const LENS_CENTER: usize = LENS_SRC_RADIUS * LENS_GRID + LENS_SRC_RADIUS;
const LENS_CELL: f32 = 12.0;
const LENS_GAP: f32 = 1.0;
const LENS_PAD: f32 = 5.0;
const LENS_PILL_HEIGHT: f32 = 20.0;
const LENS_CURSOR_MARGIN: f32 = 18.0;
/// Total span of the magnifier pixel grid (legacy
/// `lens_grid_span`).
const LENS_GRID_SPAN: f32 = LENS_GRID as f32 * LENS_CELL + (LENS_GRID as f32 - 1.0) * LENS_GAP;
/// Full size of the lens backdrop (legacy
/// `lens_backdrop_size`).
const LENS_BACKDROP_WIDTH: f32 = LENS_GRID_SPAN + 2.0 * LENS_PAD;
const LENS_BACKDROP_HEIGHT: f32 = LENS_PAD + LENS_GRID_SPAN + LENS_PAD + LENS_PILL_HEIGHT;
/// Iced renders pixels outside the captured frame with its
/// checkerboard's second tone (#C8C8C8).
#[cfg(windows)]
const LENS_MISSING_PIXEL: [u8; 4] = [0xC8, 0xC8, 0xC8, 255];
/// Deferred-layer priority: above pickers/popovers (`100`),
/// below tooltips (`200`).
const LENS_PRIORITY: usize = 150;

/// Iced parity (SP-06): the gradient stop bar's geometry
/// (legacy `GRADIENT_BAR_HEIGHT` / `GRADIENT_PIN_*`). The
/// pins sit in their own row above the 28px color strip.
const GRADIENT_BAR_HEIGHT: f32 = 28.0;
const GRADIENT_PIN_WIDTH: f32 = 22.0;
const GRADIENT_PIN_HEIGHT: f32 = 20.0;
const GRADIENT_PIN_GAP: f32 = 2.0;
const GRADIENT_PIN_ROW: f32 = GRADIENT_PIN_HEIGHT + GRADIENT_PIN_GAP;
const GRADIENT_BAR_TOTAL: f32 = GRADIENT_PIN_ROW + GRADIENT_BAR_HEIGHT;
/// The two stops cannot cross (legacy `MIN_STOP_GAP`).
const GRADIENT_MIN_STOP_GAP: f32 = 0.02;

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
/// (clamped to `0..=1`), rounded to whole bytes. The
/// angle-aware preview now uses GPUI's native gradient, so
/// this helper only backs the byte-level tests.
#[cfg(test)]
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

/// Move one gradient stop's offset, keeping the pair in
/// `0..=1` and `GRADIENT_MIN_STOP_GAP` apart so the pins
/// cannot cross (legacy `Gradient::set_stop_offset`).
fn set_gradient_stop_offset(offsets: &mut [f32; 2], stop: GradientStop, offset: f32) {
    let offset = offset.clamp(0.0, 1.0);
    match stop {
        GradientStop::Start => {
            offsets[0] = offset
                .min(offsets[1] - GRADIENT_MIN_STOP_GAP)
                .max(0.0);
        }
        GradientStop::End => {
            offsets[1] = offset
                .max(offsets[0] + GRADIENT_MIN_STOP_GAP)
                .min(1.0);
        }
    }
}

/// The two-stop gradient fill for a bar/preview: the stop
/// colors at their view-local offsets, along `angle` in the
/// domain's convention (0 = bottom->top, 90 = left->right).
fn gradient_background(
    a: [u8; 4],
    b: [u8; 4],
    angle: f32,
    offsets: [f32; 2],
) -> Background {
    let angle = if angle.is_finite() {
        super::normalize_angle(angle)
    } else {
        180.0
    };
    linear_gradient(
        angle,
        linear_color_stop(rgba_to_hsla(a), offsets[0]),
        linear_color_stop(rgba_to_hsla(b), offsets[1]),
    )
}

/// Whether the eyedropper capture path exists on this
/// platform (Windows: yes; elsewhere the button renders
/// disabled rather than silently doing nothing).
pub(crate) fn eyedropper_available() -> bool {
    cfg!(windows)
}

/// The 13x13 RGBA pixel grid currently under the mouse
/// cursor, or `None` when unavailable/capture failed
/// (legacy `LENS_SRC_RADIUS` neighborhood). Windows
/// implementation in the `eyedropper` module below.
fn sample_lens_under_cursor() -> Option<[[u8; 4]; LENS_CELLS]> {
    #[cfg(windows)]
    {
        eyedropper::sample_lens_under_cursor()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// One live eyedropper lens frame: the window-relative
/// cursor it follows and the sampled 13x13 grid. Rendering
/// is independent of `picking` so tests can inject a frame
/// without arming the platform capture loop.
#[derive(Clone, Debug)]
struct PickLens {
    cursor: Point<Pixels>,
    samples: [[u8; 4]; LENS_CELLS],
}

impl PickLens {
    /// The hovered pixel (legacy's crosshair cell).
    fn center(&self) -> [u8; 4] {
        self.samples[LENS_CENTER]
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

    pub(super) fn sample_lens_under_cursor() -> Option<[[u8; 4]; super::LENS_CELLS]> {
        let mut point = Point { x: 0, y: 0 };
        let fetched = unsafe { GetCursorPos(&mut point) };
        if fetched == 0 {
            return None;
        }
        let dc = unsafe { GetDC(std::ptr::null_mut()) };
        if dc.is_null() {
            return None;
        }
        let mut samples = [[0u8; 4]; super::LENS_CELLS];
        let radius = super::LENS_SRC_RADIUS as i32;
        for row in 0..super::LENS_GRID {
            for col in 0..super::LENS_GRID {
                let dx = col as i32 - radius;
                let dy = row as i32 - radius;
                let pixel = unsafe { GetPixel(dc, point.x + dx, point.y + dy) };
                samples[row * super::LENS_GRID + col] = if pixel == CLR_INVALID {
                    super::LENS_MISSING_PIXEL
                } else {
                    super::colorref_to_rgba(pixel)
                };
            }
        }
        unsafe {
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        Some(samples)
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

impl GradientStop {
    const fn index(self) -> usize {
        match self {
            GradientStop::Start => 0,
            GradientStop::End => 1,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            GradientStop::Start => "start",
            GradientStop::End => "end",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            GradientStop::Start => "Start",
            GradientStop::End => "End",
        }
    }
}

/// Iced parity (SP-05): the picker's channel sub-tab
/// (legacy `ActiveTab`). RGB shows R/G/B/A rows, HSV shows
/// H/S/V/A; the alpha row (and percent field) is shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ChannelTab {
    #[default]
    Rgb,
    Hsv,
}

impl ChannelTab {
    const fn key(self) -> &'static str {
        match self {
            ChannelTab::Rgb => "rgb",
            ChannelTab::Hsv => "hsv",
        }
    }

    const fn ix(self) -> usize {
        match self {
            ChannelTab::Rgb => 0,
            ChannelTab::Hsv => 1,
        }
    }
}

/// Iced parity (SP-06): the gradient editor's sub-tab
/// (legacy `GradientEditorTab`). Rect is the S/V square
/// plus hue strip, HSV/RGBA are the four channel rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GradientEditorTab {
    #[default]
    Rect,
    Hsv,
    Rgba,
}

impl GradientEditorTab {
    const fn key(self) -> &'static str {
        match self {
            GradientEditorTab::Rect => "rect",
            GradientEditorTab::Hsv => "hsv",
            GradientEditorTab::Rgba => "rgba",
        }
    }

    const fn ix(self) -> usize {
        match self {
            GradientEditorTab::Rect => 0,
            GradientEditorTab::Hsv => 1,
            GradientEditorTab::Rgba => 2,
        }
    }
}

/// The retained slider backing one channel row. The
/// subscription carries this so a change recomposes from
/// the right scale (RGB bytes, HSV fraction, alpha
/// percent) instead of always treating it as HSVA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelSlider {
    Red,
    Green,
    Blue,
    Hue,
    Saturation,
    Value,
    Alpha,
}

/// Channel row order for each tab (legacy
/// `active_tab_channels`: `[R,G,B,A]` / `[H,S,V,A]`) and
/// the row metadata indexed by channel
/// `[R,G,B,A,H,S,V]`.
const RGB_ROWS: [usize; 4] = [0, 1, 2, 3];
const HSV_ROWS: [usize; 4] = [4, 5, 6, 3];
const CHANNEL_KEYS: [&str; 7] = ["r", "g", "b", "a", "h", "s", "v"];
const CHANNEL_LABELS: [&str; 7] = ["R", "G", "B", "A", "H", "S", "V"];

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

/// Muted section caption inside the picker ("Library",
/// "Recents").
fn picker_title(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(TEXT_SMALL)
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

/// The picker popover's page frame (SP-12): the fixed
/// `[Color | Gradient | Library]` tab row above the scrollable
/// body, so the tabs stay reachable while a tall page scrolls.
fn picker_page(top_tabs: AnyElement, body: AnyElement) -> AnyElement {
    div()
        .w(px(PICKER_BODY_WIDTH))
        .flex()
        .flex_col()
        .gap_2()
        .child(top_tabs)
        .child(body)
        .into_any_element()
}

/// Positions the magnifier backdrop relative to the cursor,
/// flipping to the opposite quadrant near the right/bottom
/// edges and clamping so it stays fully inside `viewport`
/// (legacy `lens_backdrop_rect`).
fn lens_origin(cursor: Point<Pixels>, viewport: Size<Pixels>) -> Point<Pixels> {
    let cursor_x = f32::from(cursor.x);
    let cursor_y = f32::from(cursor.y);
    let viewport_width = f32::from(viewport.width);
    let viewport_height = f32::from(viewport.height);
    let mut x = cursor_x + LENS_CURSOR_MARGIN;
    let mut y = cursor_y + LENS_CURSOR_MARGIN;
    if x + LENS_BACKDROP_WIDTH > viewport_width {
        x = cursor_x - LENS_CURSOR_MARGIN - LENS_BACKDROP_WIDTH;
    }
    if y + LENS_BACKDROP_HEIGHT > viewport_height {
        y = cursor_y - LENS_CURSOR_MARGIN - LENS_BACKDROP_HEIGHT;
    }
    x = x
        .max(0.0)
        .min((viewport_width - LENS_BACKDROP_WIDTH).max(0.0));
    y = y
        .max(0.0)
        .min((viewport_height - LENS_BACKDROP_HEIGHT).max(0.0));
    point(px(x), px(y))
}

/// Iced's eyedropper magnifier (SP-08): a 13x13 grid of
/// zoomed source pixels, a crosshair ring on the exact
/// hovered pixel and a `#RRGGBB` pill below the grid.
fn pick_lens_element(ix: usize, lens: &PickLens, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let black = rgba_to_hsla([0, 0, 0, 255]);
    let center = lens.center();
    let hex = format!("#{:02X}{:02X}{:02X}", center[0], center[1], center[2]);
    let pitch = LENS_CELL + LENS_GAP;
    let center_offset = LENS_PAD + LENS_SRC_RADIUS as f32 * pitch;
    let grid = div()
        .debug_selector(move || format!("color-picker-lens-grid-{ix}"))
        .absolute()
        .left(px(LENS_PAD))
        .top(px(LENS_PAD))
        .flex()
        .flex_col()
        .gap(px(LENS_GAP))
        .children((0..LENS_GRID).map(|row| {
            div()
                .flex()
                .flex_row()
                .gap(px(LENS_GAP))
                .children((0..LENS_GRID).map(|col| {
                    let selector = format!("color-picker-lens-cell-{row}-{col}-{ix}");
                    div()
                        .debug_selector(move || selector.clone())
                        .w(px(LENS_CELL))
                        .h(px(LENS_CELL))
                        .rounded(px(2.0))
                        .bg(rgba_to_hsla(lens.samples[row * LENS_GRID + col]))
                }))
        }));
    let crosshair = div()
        .debug_selector(move || format!("color-picker-lens-crosshair-{ix}"))
        .absolute()
        .left(px(center_offset - 2.0))
        .top(px(center_offset - 2.0))
        .w(px(LENS_CELL + 4.0))
        .h(px(LENS_CELL + 4.0))
        .rounded(px(4.0))
        .border_2()
        .border_color(theme.primary);
    let pill = div()
        .debug_selector(move || format!("color-picker-lens-hex-{ix}"))
        .absolute()
        .left(px(LENS_PAD))
        .top(px(LENS_PAD + LENS_GRID_SPAN + LENS_PAD))
        .w(px(LENS_GRID_SPAN))
        .h(px(LENS_PILL_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover.blend(black.opacity(0.5)))
        .text_size(px(13.0))
        .text_color(theme.foreground)
        .child(hex);
    div()
        .debug_selector(move || format!("color-picker-lens-{ix}"))
        .relative()
        .w(px(LENS_BACKDROP_WIDTH))
        .h(px(LENS_BACKDROP_HEIGHT))
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.background)
        .bg(theme.popover.blend(black.opacity(0.35)))
        .child(grid)
        .child(crosshair)
        .child(pill)
        .into_any_element()
}

/// One library/recents swatch: a bordered 24px tile
/// (solid fill, or two halves for a gradient) over the
/// transparency checkerboard that applies its value on
/// click. Reports through the supplied handler at the UI
/// boundary.
fn swatch(
    key: &'static str,
    index: usize,
    picked: PickedColor,
    border: Hsla,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = format!("{key}-{index}");
    let checker_selector = format!("{key}-checker-{index}");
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
        .relative()
        .w(px(24.0))
        .h(px(24.0))
        .flex_none()
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .child(checkerboard_layer(checker_selector))
        .child(halves)
        .on_click(move |_event, window, cx| on_click(window, cx))
}

/// Iced parity (SP-04): one Original/New comparison panel
/// — a 44px checkerboard-backed fill (solid or horizontal
/// gradient) with the label underneath (legacy
/// `PREVIEW_HEIGHT` / `preview_placeholder`).
fn preview_panel(
    key: &'static str,
    ix: usize,
    label: &'static str,
    value: ColorValue,
    border: Hsla,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let fill: AnyElement = match value {
        ColorValue::Solid(rgba) => div()
            .absolute()
            .size_full()
            .bg(rgba_to_hsla(rgba))
            .into_any_element(),
        ColorValue::Gradient { a, b, angle } => div()
            .absolute()
            .size_full()
            .bg(gradient_background(a, b, angle, [0.0, 1.0]))
            .into_any_element(),
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .debug_selector(move || format!("{key}-{ix}"))
                .h(px(44.0))
                .relative()
                .rounded(px(4.0))
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .child(checkerboard_layer(format!("{key}-checker-{ix}")))
                .child(fill),
        )
        .child(
            div()
                .text_size(TEXT_SMALL)
                .text_color(theme.muted_foreground)
                .text_center()
                .child(label),
        )
}

/// One colored slider strip (SP-02): a gradient track,
/// a handle at `fraction`, and an invisible kit `Slider`
/// on top. The slider owns hit testing, drag capture,
/// focus and keyboard stepping; its track and thumb are
/// transparent so the gradient below is what shows.
fn colored_track_row(
    key: &'static str,
    ix: usize,
    label: &'static str,
    state: &Entity<SliderState>,
    fraction: f32,
    track: AnyElement,
    shown: String,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let transparent = theme.transparent;
    let handle_bg = theme.foreground;
    let handle_border = theme.background;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(72.0))
                .flex_none()
                .text_size(TEXT_SMALL)
                .text_color(muted)
                .child(label),
        )
        .child(
            div()
                .debug_selector(move || format!("{key}-{ix}"))
                .flex_1()
                .min_w_0()
                .h(px(24.0))
                .relative()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px((24.0 - TRACK_HEIGHT) / 2.0))
                        .h(px(TRACK_HEIGHT))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(track),
                )
                .child(
                    div()
                        .absolute()
                        .top(px((24.0 - TRACK_HANDLE_DIM) / 2.0))
                        .left(relative(fraction.clamp(0.0, 1.0)))
                        .ml(px(-TRACK_HANDLE_DIM / 2.0))
                        .w(px(TRACK_HANDLE_DIM))
                        .h(px(TRACK_HANDLE_DIM))
                        .rounded_full()
                        .border_2()
                        .border_color(handle_border)
                        .bg(handle_bg),
                )
                .child(
                    Slider::new(state)
                        .h(px(24.0))
                        .bg(transparent)
                        .text_color(transparent)
                        .accessibility_label(label),
                ),
        )
        .child(
            div()
                .w(px(28.0))
                .flex_none()
                .text_size(TEXT_SMALL)
                .child(shown),
        )
}

/// Display text for one channel row (iced's seven value
/// fields). Alpha and S/V read as whole percentages, hue as
/// whole degrees, R/G/B as raw bytes.
fn channel_text(channel: usize, rgba: [u8; 4]) -> String {
    let (hue, saturation, value) = rgba_to_hsv(rgba);
    match channel {
        0..=2 => rgba[channel].to_string(),
        3 => super::alpha_pct(rgba[3]).to_string(),
        4 => format!("{}", hue.round() as i32 % 360),
        5 => format!("{}", (saturation * 100.0).round() as i32),
        _ => format!("{}", (value * 100.0).round() as i32),
    }
}

/// Unit suffix for one channel field (`%` for alpha and
/// HSV S/V, `°` for hue, none for raw bytes).
fn channel_suffix(channel: usize) -> Option<&'static str> {
    match channel {
        3 | 5 | 6 => Some("%"),
        4 => Some("°"),
        _ => None,
    }
}

/// Accessible name for one channel field.
fn channel_accessible_label(channel: usize) -> &'static str {
    match channel {
        0 => "Red channel",
        1 => "Green channel",
        2 => "Blue channel",
        3 => "Alpha percent",
        4 => "Hue degrees",
        5 => "Saturation percent",
        _ => "Value percent",
    }
}

/// Whole percent alpha -> byte (the picker reads and edits
/// alpha as a percentage everywhere, matching the closed
/// pill).
fn alpha_pct_to_byte(percent: f32) -> u8 {
    (percent.clamp(0.0, 100.0) * 2.55).round().clamp(0.0, 255.0) as u8
}

/// Apply one parsed channel value to `rgba` (iced's
/// `on_value_input`): byte channels clamp to 0-255, alpha
/// and S/V to 0-100 %, hue wraps in degrees. Hue edits on
/// an achromatic color use the reported hue; S/V edits use
/// the picker's remembered hue so a gray does not snap to
/// red (iced keeps `state.hue` the same way).
fn channel_edit(channel: usize, parsed: f32, rgba: [u8; 4], hue: f32) -> Option<[u8; 4]> {
    if !parsed.is_finite() {
        return None;
    }
    let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    let percent = |value: f32| value.clamp(0.0, 100.0);
    let (_, saturation, value) = rgba_to_hsv(rgba);
    Some(match channel {
        0 => [byte(parsed), rgba[1], rgba[2], rgba[3]],
        1 => [rgba[0], byte(parsed), rgba[2], rgba[3]],
        2 => [rgba[0], rgba[1], byte(parsed), rgba[3]],
        3 => [rgba[0], rgba[1], rgba[2], alpha_pct_to_byte(percent(parsed))],
        4 => hsv_to_rgba(parsed.rem_euclid(360.0), saturation, value, rgba[3]),
        5 => hsv_to_rgba(hue, percent(parsed) / 100.0, value, rgba[3]),
        _ => hsv_to_rgba(hue, saturation, percent(parsed) / 100.0, rgba[3]),
    })
}

/// The hue strip shared by the picker's hue slider and the
/// HSV tab's H row (iced's rainbow groove).
fn hue_rainbow_track() -> AnyElement {
    div()
        .flex()
        .flex_row()
        .size_full()
        .children((0..60).map(|step| {
            let hue = step as f32 / 60.0 * 360.0;
            div()
                .flex_1()
                .h_full()
                .bg(rgba_to_hsla(hsv_to_rgba(hue, 1.0, 1.0, 255)))
        }))
        .into_any_element()
}

/// Alpha groove: checkerboard under the color's transparent
/// -> opaque ramp.
fn alpha_track_element(rgba: [u8; 4]) -> AnyElement {
    let color = rgba_to_hsla(rgba);
    let black = rgba_to_hsla([0, 0, 0, 255]);
    div()
        .relative()
        .size_full()
        .bg(rgba_to_hsla([255, 255, 255, 255]))
        .child(
            div()
                .absolute()
                .size_full()
                .bg(checkerboard(black.opacity(0.12), 6.0)),
        )
        .child(div().absolute().size_full().bg(linear_gradient(
            90.0,
            linear_color_stop(color.opacity(0.0), 0.0),
            linear_color_stop(color, 1.0),
        )))
        .into_any_element()
}

/// The groove for one channel row, built from iced's
/// `groove_color`: R/G/B ramp between the other channels'
/// bytes, hue rainbow, S/V ramps at the current hue, alpha
/// over a checkerboard.
fn channel_track(channel: usize, rgba: [u8; 4], hue: f32) -> AnyElement {
    let (_, saturation, value) = rgba_to_hsv(rgba);
    match channel {
        0..=2 => {
            let mut lo = rgba;
            let mut hi = rgba;
            lo[channel] = 0;
            hi[channel] = 255;
            div()
                .size_full()
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(rgba_to_hsla(lo), 0.0),
                    linear_color_stop(rgba_to_hsla(hi), 1.0),
                ))
                .into_any_element()
        }
        3 => alpha_track_element(rgba),
        4 => hue_rainbow_track(),
        5 => div()
            .size_full()
            .bg(linear_gradient(
                90.0,
                linear_color_stop(rgba_to_hsla(hsv_to_rgba(hue, 0.0, value, 255)), 0.0),
                linear_color_stop(rgba_to_hsla(hsv_to_rgba(hue, 1.0, value, 255)), 1.0),
            ))
            .into_any_element(),
        _ => div()
            .size_full()
            .bg(linear_gradient(
                90.0,
                linear_color_stop(rgba_to_hsla(hsv_to_rgba(hue, saturation, 0.0, 255)), 0.0),
                linear_color_stop(rgba_to_hsla(hsv_to_rgba(hue, saturation, 1.0, 255)), 1.0),
            ))
            .into_any_element(),
    }
}

/// One editable channel row (SP-05): centered label, groove
/// with an invisible kit `Slider` over it, and the retained
/// number field. The A row keeps iced's alpha groove and
/// the SP-02 `color-picker-alpha-track` selector; every row
/// also exposes `color-picker-channel-{key}`.
fn channel_row(
    channel: usize,
    ix: usize,
    state: &Entity<SliderState>,
    fraction: f32,
    track: AnyElement,
    value: AnyElement,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let transparent = theme.transparent;
    let handle_bg = theme.foreground;
    let handle_border = theme.background;
    let key = CHANNEL_KEYS[channel.min(CHANNEL_KEYS.len() - 1)];
    let row_selector = format!("color-picker-channel-{key}-{ix}");
    let track_selector = if channel == 3 {
        format!("color-picker-alpha-track-{ix}")
    } else {
        format!("color-picker-channel-track-{key}-{ix}")
    };
    let value_selector = format!("color-picker-channel-value-{key}-{ix}");
    div()
        .debug_selector(move || row_selector.clone())
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(24.0))
        .child(
            div()
                .w(px(24.0))
                .flex_none()
                .text_size(TEXT_SMALL)
                .text_color(muted)
                .child(CHANNEL_LABELS[channel.min(CHANNEL_LABELS.len() - 1)]),
        )
        .child(
            div()
                .debug_selector(move || track_selector.clone())
                .flex_1()
                .min_w_0()
                .h(px(24.0))
                .relative()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px((24.0 - TRACK_HEIGHT) / 2.0))
                        .h(px(TRACK_HEIGHT))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(track),
                )
                .child(
                    div()
                        .absolute()
                        .top(px((24.0 - TRACK_HANDLE_DIM) / 2.0))
                        .left(relative(fraction.clamp(0.0, 1.0)))
                        .ml(px(-TRACK_HANDLE_DIM / 2.0))
                        .w(px(TRACK_HANDLE_DIM))
                        .h(px(TRACK_HANDLE_DIM))
                        .rounded_full()
                        .border_2()
                        .border_color(handle_border)
                        .bg(handle_bg),
                )
                .child(
                    Slider::new(state)
                        .h(px(24.0))
                        .bg(transparent)
                        .text_color(transparent)
                        .accessibility_label(CHANNEL_LABELS[channel.min(CHANNEL_LABELS.len() - 1)]),
                ),
        )
        .child(
            div()
                .debug_selector(move || value_selector.clone())
                .w(px(48.0))
                .flex_none()
                .child(value),
        )
}

/// Retained popover body for one color field: the S/V
/// square, colored hue track, RGB/HSV channel tabs and
/// editable rows, hex input, gradient controls,
/// library/recents, and the eyedropper state machine.
/// Created once by the panel; rendered by
/// `StyleColorField`'s popover.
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
    hue: Entity<SliderState>,
    saturation: Entity<SliderState>,
    brightness: Entity<SliderState>,
    alpha: Entity<SliderState>,
    /// RGB tab channel sliders (bytes 0-255; the square and
    /// HSV tab own S/V and hue).
    red: Entity<SliderState>,
    green: Entity<SliderState>,
    blue: Entity<SliderState>,
    /// Active channel sub-tab (iced `ActiveTab`).
    channel_tab: ChannelTab,
    /// Retained editable channel fields, indexed
    /// `[R,G,B,A,H,S,V]` (iced's seven value inputs).
    channel_inputs: [Entity<InputState>; 7],
    active_stop: GradientStop,
    /// Active gradient editor sub-tab (iced's
    /// `GradientEditorTab`; Rect is the default).
    gradient_editor: GradientEditorTab,
    /// View-local positions of the two stop pins. The
    /// styling model stores only the stop colors, so these
    /// reset to the ends when a whole gradient is applied
    /// (legacy parity: iced's app kept no offsets either).
    stop_offsets: [f32; 2],
    /// Measured stop-bar bounds (written from prepaint,
    /// read by the pin drag).
    gradient_bar_bounds: Option<Bounds<Pixels>>,
    /// The stop being dragged on the stop bar.
    dragging_stop: Option<GradientStop>,
    /// The value captured when the popover opened: the
    /// "Original" preview and the Reset target (iced's
    /// `initial_picked` snapshot; never follows later
    /// tab switches or live edits).
    initial_value: Option<ColorValue>,
    /// Measured S/V square bounds (written from prepaint,
    /// read by the pointer handlers).
    sv_bounds: Option<Bounds<Pixels>>,
    /// Whether a square drag is in progress.
    sv_dragging: bool,
    /// Retained "new swatch set" name input (iced's inline
    /// name prompt) and whether that prompt is open.
    new_set_name: Entity<InputState>,
    naming_new_set: bool,
    /// Whether the popover shows iced's Library page
    /// (`[Color | Gradient | Library]` top tabs, SP-12)
    /// instead of the color/gradient editor. The library and
    /// recents are therefore not always expanded under the
    /// editor.
    showing_library: bool,
    /// Retained scroll handle for the popover body (SP-12):
    /// the 300px column caps at iced's dialog height (or the
    /// window) and scrolls its content instead of clipping.
    body_scroll: ScrollHandle,
    /// Eyedropper picking loop state (Windows).
    picking: bool,
    /// True once the arming click has been released, so
    /// the next press commits instead of the arm click.
    pick_armed: bool,
    pick_sample: Option<[u8; 4]>,
    /// Latest magnifier frame while picking (SP-08); also
    /// rendered when tests inject one without the platform
    /// capture loop.
    pick_lens: Option<PickLens>,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerView {
    /// Create the picker once: slider/channel states seeded
    /// empty (the render-time drift guards sync them to the
    /// edited color before first paint), subscriptions
    /// wired to the panel setters.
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
            SliderState::new().min(0.0).max(100.0).step(1.0).default_value(100.0)
        });
        let red = cx.new(|_| {
            SliderState::new().min(0.0).max(255.0).step(1.0).default_value(0.0)
        });
        let green = cx.new(|_| {
            SliderState::new().min(0.0).max(255.0).step(1.0).default_value(0.0)
        });
        let blue = cx.new(|_| {
            SliderState::new().min(0.0).max(255.0).step(1.0).default_value(0.0)
        });
        // Retained channel fields (SP-05): each row keeps its
        // own number state so switching tabs preserves text.
        let channel_inputs = std::array::from_fn(|channel| {
            let (min, max) = match channel {
                0 | 1 | 2 => (0.0, 255.0),
                4 => (0.0, 360.0),
                _ => (0.0, 100.0),
            };
            cx.new(|cx| {
                InputState::new(window, cx)
                    .step(1.0)
                    .min(min)
                    .max(max)
            })
        });
        let new_set_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Set name\u{2026}")
        });
        let mut subscriptions = Vec::new();
        for (slider, channel) in [
            (&hue, ChannelSlider::Hue),
            (&saturation, ChannelSlider::Saturation),
            (&brightness, ChannelSlider::Value),
            (&alpha, ChannelSlider::Alpha),
            (&red, ChannelSlider::Red),
            (&green, ChannelSlider::Green),
            (&blue, ChannelSlider::Blue),
        ] {
            subscriptions.push(cx.subscribe(slider, move |this, _state, event: &SliderEvent, cx| {
                match event {
                    SliderEvent::Change(_) => this.on_slider_change(channel, cx),
                    SliderEvent::Release(_) => this.on_slider_release(cx),
                }
            }));
        }
        for (channel, input) in channel_inputs.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, state, event, _window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = state.read(cx).value();
                        this.on_channel_input(channel, &text, cx);
                    }
                },
            ));
        }
        // Every picker's library section follows the one
        // shared library, including changes made in another
        // field or tab.
        subscriptions.push(cx.observe(&library, |_this, _library, cx| cx.notify()));
        // Enter in the name prompt commits the set, matching
        // iced's text-input submit.
        subscriptions.push(cx.subscribe_in(
            &new_set_name,
            window,
            |this, _input, event, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.commit_new_set(cx);
                }
            },
        ));
        Self {
            panel,
            kind,
            library,
            solid_hex,
            gradient_a_hex,
            gradient_b_hex,
            angle_state,
            new_set_name,
            naming_new_set: false,
            showing_library: false,
            body_scroll: ScrollHandle::new(),
            hue,
            saturation,
            brightness,
            alpha,
            red,
            green,
            blue,
            channel_tab: ChannelTab::default(),
            channel_inputs,
            active_stop: GradientStop::Start,
            gradient_editor: GradientEditorTab::default(),
            stop_offsets: [0.0, 1.0],
            gradient_bar_bounds: None,
            dragging_stop: None,
            initial_value: None,
            sv_bounds: None,
            sv_dragging: false,
            picking: false,
            pick_armed: false,
            pick_sample: None,
            pick_lens: None,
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

    /// Open the inline "new swatch set" name prompt
    /// (iced's "+" tab): clear and focus the retained input.
    fn begin_new_set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming_new_set = true;
        let input = self.new_set_name.clone();
        input.update(cx, |state, cx| state.set_value("", window, cx));
        let focus = input.read(cx).focus_handle(cx).clone();
        cx.defer_in(window, move |_this, window, cx| {
            focus.focus(window, cx);
        });
        cx.notify();
    }

    /// Create + select the named set. A blank name keeps the
    /// prompt open (iced ignored the submission instead of
    /// adding an unnamed tab).
    fn commit_new_set(&mut self, cx: &mut Context<Self>) {
        let name = self.new_set_name.read(cx).value().to_string();
        let added = self.library.update(cx, |library, cx| {
            if library.add_set(&name) {
                library.persist();
                cx.notify();
                true
            } else {
                false
            }
        });
        if added {
            self.naming_new_set = false;
        }
        cx.notify();
    }

    /// Close the name prompt without creating a set.
    fn cancel_new_set(&mut self, cx: &mut Context<Self>) {
        self.naming_new_set = false;
        cx.notify();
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

    /// Sync the retained slider states to `rgba` when they
    /// drift (external edits: hex typing, swatches,
    /// selection loads). `set_value` emits no event, so
    /// this cannot feedback into the change handlers; the
    /// half-step epsilon keeps an active drag stable
    /// (HSV round-trips land well inside it). Achromatic
    /// colors report hue 0, so the hue keeps its last
    /// remembered value instead of snapping the square to
    /// red (iced keeps `state.hue` the same way).
    fn sync_sliders(&self, window: &mut Window, cx: &mut App, rgba: [u8; 4]) {
        let (hue, saturation, value) = rgba_to_hsv(rgba);
        if saturation > 0.0 && value > 0.0 {
            if (self.hue.read(cx).value().start() - hue).abs() > 0.5 {
                self.hue.update(cx, |slider, cx| {
                    slider.set_value(hue, window, cx);
                });
            }
        }
        let targets: [(&Entity<SliderState>, f32); 6] = [
            (&self.saturation, saturation * 100.0),
            (&self.brightness, value * 100.0),
            (&self.alpha, f32::from(super::alpha_pct(rgba[3]))),
            (&self.red, f32::from(rgba[0])),
            (&self.green, f32::from(rgba[1])),
            (&self.blue, f32::from(rgba[2])),
        ];
        for (state, target) in targets {
            if (state.read(cx).value().start() - target).abs() > 0.5 {
                state.update(cx, |slider, cx| {
                    slider.set_value(target, window, cx);
                });
            }
        }
    }

    /// Sync the seven retained channel fields to the edited
    /// color (SP-05). Focused fields keep the user's
    /// in-progress text, same as the hex/number editors.
    fn sync_channel_texts(&self, window: &mut Window, cx: &mut App, rgba: [u8; 4]) {
        for (channel, state) in self.channel_inputs.iter().enumerate() {
            sync_input_text(state, channel_text(channel, rgba), window, cx);
        }
    }

    /// Sync the retained hex/angle texts to `value` when
    /// they drift (closed-field edits, swatches, selection
    /// loads). Focused fields keep the user's in-progress
    /// text; the closed pill has the same guard.
    fn sync_texts(&self, window: &mut Window, cx: &mut App, value: ColorValue) {
        match value {
            ColorValue::Solid(rgba) => {
                sync_input_text(&self.solid_hex, format_hex_rgba(rgba), window, cx);
            }
            ColorValue::Gradient { a, b, angle } => {
                sync_input_text(&self.gradient_a_hex, format_hex_rgba(a), window, cx);
                sync_input_text(&self.gradient_b_hex, format_hex_rgba(b), window, cx);
                if let Some(angle_state) = &self.angle_state {
                    sync_input_text(angle_state, super::fmt_num(angle), window, cx);
                }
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
        self.active_stop = GradientStop::Start;
        self.stop_offsets = [0.0, 1.0];
        self.record_recent(picked, cx);
        cx.notify();
    }

    /// Popover open change: capture the pre-open value for
    /// the "Original" preview and Reset (iced snapshots
    /// `initial_picked` when the picker opens), and report
    /// the field to the panel so the viewer gates its
    /// gradient-angle pair on the open picker (VW-12,
    /// legacy `style_picker`).
    fn on_popover_open_change(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            if let Some(panel) = self.panel.upgrade() {
                self.initial_value =
                    Some(value_for_kind(self.kind, panel.read(cx).working_style()));
            }
            self.active_stop = GradientStop::Start;
            self.stop_offsets = [0.0, 1.0];
            self.dragging_stop = None;
            self.showing_library = false;
            self.body_scroll = ScrollHandle::new();
        }
        let kind = self.kind;
        if let Some(panel) = self.panel.upgrade() {
            panel.update(cx, |panel, cx| panel.set_picker_open(kind, open, cx));
        }
        cx.notify();
    }

    /// Apply a whole value through the panel setters: the
    /// gradient mode, both stop colors and the angle. Used
    /// by Reset, which must restore the angle too (the
    /// per-stop hex path cannot carry it).
    fn apply_value(&mut self, value: ColorValue, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.with_panel(cx, |panel, cx| {
            match value {
                ColorValue::Solid(rgba) => {
                    set_gradient_mode(panel, kind, false, cx);
                    panel.apply_hex_input(
                        solid_hex_field(kind),
                        &format_hex_rgba(rgba),
                        cx,
                    );
                }
                ColorValue::Gradient { a, b, angle } => {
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
                    match kind {
                        ColorKind::Fill => panel.set_gradient_angle(angle, cx),
                        ColorKind::Stroke => panel.set_stroke_gradient_angle(angle, cx),
                        ColorKind::Background => panel.set_bg_gradient_angle(angle, cx),
                        ColorKind::Shadow => {}
                    }
                }
            }
            panel.request_control_sync();
        });
        self.stop_offsets = [0.0, 1.0];
        self.dragging_stop = None;
    }

    /// Iced parity (SP-04): the footer Reset button restores
    /// the value the picker opened with. Live apply so the
    /// comparison updates; the picker stays open and no
    /// recent is recorded (iced's `reset_to_initial` +
    /// `notify_changed`, then it selects the first stop).
    fn reset_to_initial(&mut self, cx: &mut Context<Self>) {
        let Some(initial) = self.initial_value else {
            return;
        };
        self.apply_value(initial, cx);
        self.active_stop = GradientStop::Start;
        cx.notify();
    }

    /// Iced parity (SP-04): the footer OK button commits
    /// the live value — record it as a recent; the caller
    /// emits the dismissal. Every edit already landed in
    /// the working copy, so OK itself changes no color.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.panel.upgrade() else {
            return;
        };
        let value = {
            let panel = panel.read(cx);
            if panel.bound_entry().is_none() {
                return;
            }
            value_for_kind(self.kind, panel.working_style())
        };
        self.record_recent(value.picked(), cx);
    }

    /// The edited slot's current bytes (solid, or the
    /// active gradient stop), or `None` without a panel.
    fn current_rgba(&self, cx: &App) -> Option<[u8; 4]> {
        let panel = self.panel.upgrade()?;
        let value = value_for_kind(self.kind, panel.read(cx).working_style());
        Some(self.edited_rgba(value))
    }

    /// One retained slider as a byte (RGB rows).
    fn slider_byte(&self, state: &Entity<SliderState>, cx: &App) -> u8 {
        state.read(cx).value().start().round().clamp(0.0, 255.0) as u8
    }

    /// The alpha slider (whole percent) as a byte.
    fn alpha_slider_byte(&self, cx: &App) -> u8 {
        alpha_pct_to_byte(self.alpha.read(cx).value().start())
    }

    /// Live slider drag (SP-05): recompose from the slider
    /// that moved — an RGB byte row writes that byte, the A
    /// row writes the percent alpha, and the HSV rows keep
    /// the existing HSVA composition.
    fn on_slider_change(&mut self, which: ChannelSlider, cx: &mut Context<Self>) {
        let Some(current) = self.current_rgba(cx) else {
            return;
        };
        let rgba = match which {
            ChannelSlider::Red => {
                [self.slider_byte(&self.red, cx), current[1], current[2], current[3]]
            }
            ChannelSlider::Green => {
                [current[0], self.slider_byte(&self.green, cx), current[2], current[3]]
            }
            ChannelSlider::Blue => {
                [current[0], current[1], self.slider_byte(&self.blue, cx), current[3]]
            }
            ChannelSlider::Alpha => {
                [current[0], current[1], current[2], self.alpha_slider_byte(cx)]
            }
            ChannelSlider::Hue
            | ChannelSlider::Saturation
            | ChannelSlider::Value => self.slider_rgba(cx),
        };
        self.apply_edited(rgba, cx);
    }

    /// Slider commit (release/keyboard step): record
    /// the settled color as a recent.
    fn on_slider_release(&mut self, cx: &mut Context<Self>) {
        if let Some(rgba) = self.current_rgba(cx) {
            self.record_recent(PickedColor::Solid(rgba), cx);
        }
    }

    /// One channel field edit (SP-05): parse the retained
    /// text and apply the channel to the edited slot.
    /// Non-numeric/incomplete text leaves the color alone.
    fn on_channel_input(&mut self, channel: usize, text: &str, cx: &mut Context<Self>) {
        let Ok(parsed) = text.trim().parse::<f32>() else {
            return;
        };
        let Some(current) = self.current_rgba(cx) else {
            return;
        };
        let hue = self.hue.read(cx).value().start();
        if let Some(rgba) = channel_edit(channel, parsed, current, hue) {
            self.apply_edited(rgba, cx);
            cx.notify();
        }
    }

    /// Current HSVA slider composition as RGBA bytes.
    fn slider_rgba(&self, cx: &App) -> [u8; 4] {
        let hue = self.hue.read(cx).value().start();
        let saturation = self.saturation.read(cx).value().start() / 100.0;
        let value = self.brightness.read(cx).value().start() / 100.0;
        hsv_to_rgba(hue, saturation, value, self.alpha_slider_byte(cx))
    }

    /// Saturation/value at a window point inside the square,
    /// clamped to its edges (iced clamps the drag the same
    /// way). `None` before the square's first measured frame.
    fn sv_point(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.sv_bounds?;
        let width = f32::from(bounds.size.width).max(1.0);
        let height = f32::from(bounds.size.height).max(1.0);
        let saturation = f32::from(position.x - bounds.origin.x) / width;
        let value = f32::from(position.y - bounds.origin.y) / height;
        Some((saturation.clamp(0.0, 1.0), value.clamp(0.0, 1.0)))
    }

    /// Apply a saturation/value pair from the square: step
    /// the retained slider states (the square now owns S/V
    /// editing), then apply the composed color to the
    /// edited slot.
    fn apply_sv(
        &mut self,
        saturation: f32,
        value: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saturation = (saturation.clamp(0.0, 1.0) * 100.0).round();
        let value = (value.clamp(0.0, 1.0) * 100.0).round();
        if (self.saturation.read(cx).value().start() - saturation).abs() >= 0.5 {
            self.saturation
                .update(cx, |state, cx| state.set_value(saturation, window, cx));
        }
        if (self.brightness.read(cx).value().start() - value).abs() >= 0.5 {
            self.brightness
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let rgba = self.slider_rgba(cx);
        self.apply_edited(rgba, cx);
        cx.notify();
    }

    /// Square press: start the drag and apply the point.
    fn on_sv_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panel.upgrade() else {
            return;
        };
        if panel.read(cx).bound_entry().is_none() {
            return;
        }
        if let Some((saturation, value)) = self.sv_point(event.position) {
            self.sv_dragging = true;
            self.apply_sv(saturation, value, window, cx);
        }
    }

    /// Square drag: apply every move while the press is held.
    fn on_sv_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sv_dragging {
            return;
        }
        if let Some((saturation, value)) = self.sv_point(event.position) {
            self.apply_sv(saturation, value, window, cx);
        }
    }

    /// Square release: end the drag and record the settled
    /// color as a recent (live drags never do).
    fn on_sv_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sv_dragging {
            self.sv_dragging = false;
            let rgba = self.slider_rgba(cx);
            self.record_recent(PickedColor::Solid(rgba), cx);
            cx.notify();
        }
    }

    /// Toggle solid/gradient mode (gradient-capable
    /// fields only; shadows never reach here). The Color and
    /// Gradient top tabs land here, so they also leave the
    /// Library page (SP-12).
    fn set_mode(&mut self, gradient: bool, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.with_panel(cx, |panel, cx| {
            set_gradient_mode(panel, kind, gradient, cx);
            panel.request_control_sync();
        });
        self.active_stop = GradientStop::Start;
        self.stop_offsets = [0.0, 1.0];
        self.dragging_stop = None;
        self.showing_library = false;
        self.body_scroll = ScrollHandle::new();
        cx.notify();
    }

    /// Switch between the editor and iced's Library page
    /// (SP-12). The body scroll resets so the new page opens
    /// at its top.
    fn show_library(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.showing_library != show {
            self.showing_library = show;
            self.body_scroll = ScrollHandle::new();
            cx.notify();
        }
    }

    /// Arm/disarm the eyedropper picking loop.
    fn toggle_picking(&mut self, cx: &mut Context<Self>) {
        if self.picking {
            self.picking = false;
            self.pick_lens = None;
        } else if eyedropper_available() {
            self.picking = true;
            self.pick_armed = false;
            self.pick_sample = None;
            self.pick_lens = None;
        }
        cx.notify();
    }

    /// One picking-loop tick (registered per frame from
    /// render while picking): refresh the live sample,
    /// arm after the arming click releases, and commit
    /// on the next left-button press.
    fn poll_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.picking {
            return;
        }
        if let Some(samples) = sample_lens_under_cursor() {
            let lens = PickLens {
                cursor: window.mouse_position(),
                samples,
            };
            self.pick_sample = Some(lens.center());
            self.pick_lens = Some(lens);
        }
        if !self.pick_armed {
            if !pick_button_down() {
                self.pick_armed = true;
            }
        } else if pick_button_down() {
            self.picking = false;
            self.pick_lens = None;
            if let Some(rgba) = self.pick_sample {
                self.apply_edited(rgba, cx);
                self.record_recent(PickedColor::Solid(rgba), cx);
            }
        }
        cx.notify();
    }

    /// Iced parity (SP-06): the stop bar with its two pins.
    /// The strip is inset by half a pin width so the end
    /// pins point at its edges (legacy `gradient_strip_rect`).
    fn gradient_stop_bar(
        &self,
        ix: usize,
        value: ColorValue,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ColorValue::Gradient { a, b, .. } = value else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let border = theme.border;
        let selected_border = theme.primary;
        let selected_bg = theme.background;
        let muted_bg = theme.muted;
        let pin = |stop: GradientStop, color: [u8; 4]| {
            let selected = self.active_stop == stop;
            let offset = self.stop_offsets[stop.index()].clamp(0.0, 1.0);
            div()
                .debug_selector(move || {
                    format!("color-picker-gradient-pin-{}-{ix}", stop.key())
                })
                .absolute()
                .top_0()
                .left(relative(offset))
                .ml(px(-GRADIENT_PIN_WIDTH / 2.0))
                .w(px(GRADIENT_PIN_WIDTH))
                .h(px(GRADIENT_PIN_HEIGHT))
                .rounded(px(4.0))
                .border_1()
                .border_color(if selected { selected_border } else { border })
                .bg(if selected { selected_bg } else { muted_bg })
                .p(px(3.0))
                .child(
                    div()
                        .size_full()
                        .rounded(px(2.0))
                        .bg(rgba_to_hsla(color)),
                )
        };
        let bar_this = cx.entity();
        div()
            .id(("color-picker-gradient-bar", ix))
            .debug_selector(move || format!("color-picker-gradient-bar-{ix}"))
            .relative()
            .flex_none()
            .w_full()
            .h(px(GRADIENT_BAR_TOTAL))
            .opacity(if enabled { 1.0 } else { 0.55 })
            .child(
                div()
                    .absolute()
                    .left(px(GRADIENT_PIN_WIDTH / 2.0))
                    .right(px(GRADIENT_PIN_WIDTH / 2.0))
                    .top(px(GRADIENT_PIN_ROW))
                    .h(px(GRADIENT_BAR_HEIGHT))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .bg(gradient_background(a, b, 90.0, self.stop_offsets)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(GRADIENT_PIN_WIDTH / 2.0))
                    .right(px(GRADIENT_PIN_WIDTH / 2.0))
                    .top_0()
                    .h(px(GRADIENT_PIN_ROW))
                    .child(pin(GradientStop::Start, a))
                    .child(pin(GradientStop::End, b)),
            )
            .on_prepaint(move |bounds, _window, cx| {
                bar_this.update(cx, |this, _| this.gradient_bar_bounds = Some(bounds));
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_gradient_bar_mouse_down),
            )
            .on_mouse_move(cx.listener(Self::on_gradient_bar_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(Self::on_gradient_bar_mouse_up),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_gradient_bar_mouse_up),
            )
            .into_any_element()
    }

    /// The pointer's position on the stop strip, clamped to
    /// `0..=1` (legacy's `(x - strip.x) / strip.width`).
    fn gradient_bar_fraction(&self, position: Point<Pixels>) -> Option<f32> {
        let bounds = self.gradient_bar_bounds?;
        let width = f32::from(bounds.size.width) - GRADIENT_PIN_WIDTH;
        if width <= 1.0 {
            return None;
        }
        let x = f32::from(position.x - bounds.origin.x) - GRADIENT_PIN_WIDTH / 2.0;
        Some((x / width).clamp(0.0, 1.0))
    }

    /// Move one stop pin, keeping the pair ordered.
    fn set_stop_offset(&mut self, stop: GradientStop, offset: f32) {
        set_gradient_stop_offset(&mut self.stop_offsets, stop, offset);
    }

    /// Stop-bar press: select the nearest pin, jump it to
    /// the click and start the drag (iced selects the
    /// nearest stop and moves it when the click is on the
    /// strip).
    fn on_gradient_bar_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panel.upgrade() else {
            return;
        };
        if panel.read(cx).bound_entry().is_none() {
            return;
        }
        let Some(fraction) = self.gradient_bar_fraction(event.position) else {
            return;
        };
        let start_distance = (self.stop_offsets[0] - fraction).abs();
        let end_distance = (self.stop_offsets[1] - fraction).abs();
        let stop = if start_distance <= end_distance {
            GradientStop::Start
        } else {
            GradientStop::End
        };
        self.active_stop = stop;
        self.dragging_stop = Some(stop);
        self.set_stop_offset(stop, fraction);
        cx.notify();
    }

    /// Stop-bar drag: move the pressed pin with the pointer.
    fn on_gradient_bar_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(stop) = self.dragging_stop else {
            return;
        };
        let Some(fraction) = self.gradient_bar_fraction(event.position) else {
            return;
        };
        self.set_stop_offset(stop, fraction);
        cx.notify();
    }

    /// Stop-bar release: end the drag.
    fn on_gradient_bar_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_stop.take().is_some() {
            cx.notify();
        }
    }

    /// The four editable channel rows for one tab (SP-05 /
    /// SP-06): RGB(A) for the solid RGB tab and the
    /// gradient RGBA tab, HSV(A) for the solid HSV tab and
    /// the gradient HSV tab.
    fn channel_rows(
        &self,
        rows: &[usize; 4],
        ix: usize,
        enabled: bool,
        edited: [u8; 4],
        cx: &App,
    ) -> impl IntoElement {
        let hue_value = self.hue.read(cx).value().start();
        let saturation_value = self.saturation.read(cx).value().start();
        let brightness_value = self.brightness.read(cx).value().start();
        let alpha_value = self.alpha.read(cx).value().start();
        let muted = cx.theme().muted_foreground;
        let mut body = div().flex().flex_col().gap_2();
        for &channel in rows {
            let (slider, fraction) = match channel {
                0 => (&self.red, f32::from(edited[0]) / 255.0),
                1 => (&self.green, f32::from(edited[1]) / 255.0),
                2 => (&self.blue, f32::from(edited[2]) / 255.0),
                3 => (&self.alpha, alpha_value / 100.0),
                4 => (&self.hue, hue_value / 360.0),
                5 => (&self.saturation, saturation_value / 100.0),
                _ => (&self.brightness, brightness_value / 100.0),
            };
            let mut field = NumberInput::new(&self.channel_inputs[channel])
                .small()
                .stepper(false)
                .appearance(false)
                .accessibility_label(channel_accessible_label(channel))
                .disabled(!enabled);
            if let Some(suffix) = channel_suffix(channel) {
                field = field.suffix(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(suffix),
                );
            }
            body = body.child(channel_row(
                channel,
                ix,
                slider,
                fraction,
                channel_track(channel, edited, hue_value),
                field.into_any_element(),
                cx,
            ));
        }
        body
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
            window.on_next_frame(move |window, cx| {
                this.update(cx, |this, cx| this.poll_pick(window, cx));
            });
        }
        let (value, enabled) = {
            let panel_state = panel.read(cx);
            (
                value_for_kind(self.kind, panel_state.working_style()),
                panel_state.bound_entry().is_some(),
            )
        };
        self.sync_texts(window, cx, value);
        self.sync_sliders(window, cx, self.edited_rgba(value));
        self.sync_channel_texts(window, cx, self.edited_rgba(value));
        let gradient = matches!(value, ColorValue::Gradient { .. });
        let capable = self.kind != ColorKind::Shadow;
        let ix = self.kind.ix();
        let theme = cx.theme();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let this = cx.entity();

        // Iced parity (SP-12): the legacy picker's top-level
        // `[Color | Gradient | Library]` tab row. Color/Gradient
        // keep the port's solid/gradient switch; Library swaps the
        // editor for the shared swatch sets and recents instead of
        // expanding them under every editor tab.
        let mut top_tabs = div().flex().flex_row().items_center().gap_1();
        {
            let color_this = this.clone();
            top_tabs = top_tabs.child(
                div()
                    .debug_selector(move || format!("color-picker-top-tab-color-{ix}"))
                    .child(
                        Button::new(("color-picker-top-tab-color", ix))
                            .small()
                            .label("Color")
                            .selected(!gradient && !self.showing_library)
                            .disabled(!enabled)
                            .on_click(move |_event, _window, cx| {
                                color_this.update(cx, |this, cx| this.set_mode(false, cx));
                            }),
                    ),
            );
        }
        if capable {
            let gradient_this = this.clone();
            top_tabs = top_tabs.child(
                div()
                    .debug_selector(move || format!("color-picker-top-tab-gradient-{ix}"))
                    .child(
                        Button::new(("color-picker-top-tab-gradient", ix))
                            .small()
                            .label("Gradient")
                            .selected(gradient && !self.showing_library)
                            .disabled(!enabled)
                            .on_click(move |_event, _window, cx| {
                                gradient_this.update(cx, |this, cx| this.set_mode(true, cx));
                            }),
                    ),
            );
        }
        {
            let library_this = this.clone();
            top_tabs = top_tabs.child(
                div()
                    .debug_selector(move || format!("color-picker-top-tab-library-{ix}"))
                    .child(
                        Button::new(("color-picker-top-tab-library", ix))
                            .small()
                            .label("Library")
                            .selected(self.showing_library)
                            .disabled(!enabled)
                            .on_click(move |_event, _window, cx| {
                                library_this.update(cx, |this, cx| this.show_library(true, cx));
                            }),
                    ),
            );
        }

        // Eyedropper (iced draws it beside the hue slider; the
        // port keeps it on the tab row so it stays reachable from
        // both editor pages).
        let pick_this = this.clone();
        let picking = self.picking;
        top_tabs = top_tabs
            .child(div().flex_1().min_w_0())
            .child(
                div()
                    .debug_selector(move || format!("color-picker-eyedropper-{ix}"))
                    .child(
                        Button::new(("color-picker-eyedropper", ix))
                            .small()
                            .icon(IconName::Pipette)
                            .selected(picking)
                            .tooltip(if picking {
                                "Cancel pick"
                            } else {
                                "Pick a color from the screen"
                            })
                            .accessibility_label(if picking {
                                "Cancel picking a color"
                            } else {
                                "Pick a color from the screen"
                            })
                            .disabled(!enabled || !eyedropper_available())
                            .on_click(move |_event, _window, cx| {
                                pick_this.update(cx, |this, cx| this.toggle_picking(cx));
                            }),
                    ),
            );
        let top_tabs = top_tabs.into_any_element();

        // SP-12: cap the 300px body at iced's 700px dialog height,
        // and against the current window, with an inner scroll so a
        // full library or a short window never clips the picker
        // against the window/dock.
        let content_max_height =
            (f32::from(window.viewport_size().height) - PICKER_WINDOW_RESERVE)
                .clamp(240.0, PICKER_BODY_MAX_HEIGHT)
                - PICKER_TAB_ROW_HEIGHT;
        let body_scroll = self.body_scroll.clone();
        let mut body = div()
            .id(("color-picker-body", ix))
            .debug_selector(move || format!("color-picker-body-{ix}"))
            .w_full()
            .max_h(px(content_max_height.max(200.0)))
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .track_scroll(&body_scroll);

        // Iced parity (SP-04): Original vs New comparison at
        // the top of the picker (the pre-open snapshot next
        // to the live value).
        if let Some(initial) = self.initial_value {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(preview_panel(
                        "color-picker-preview-original",
                        ix,
                        "Original",
                        initial,
                        border,
                        cx,
                    ))
                    .child(preview_panel(
                        "color-picker-preview-new",
                        ix,
                        "New",
                        value,
                        border,
                        cx,
                    )),
            );
        }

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
                    .child(div().text_size(TEXT_SMALL).child(sample_text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child("Click anywhere to pick the pixel under the cursor."),
                    ),
            );
        }

        // Iced parity (SP-08): the magnifier lens follows the
        // cursor, painted above every picker surface.
        if let Some(lens) = &self.pick_lens {
            let origin = lens_origin(lens.cursor, window.viewport_size());
            body = body.child(
                deferred(anchored().position(origin).child(pick_lens_element(ix, lens, cx)))
                    .with_priority(LENS_PRIORITY),
            );
        }

        // Iced parity (SP-12): the Library page swaps the editor out
        // instead of expanding the shared sets and recents under it.
        if self.showing_library {
            // Shared library: set tabs (iced's tabs carry a close
            // "x" once another set exists) plus the "+" name prompt,
            // then the active set's swatch grid and the add-current
            // button.
            let stored = self.library.read(cx).stored().clone();
            let active = stored
                .active_tab
                .min(stored.sets.len().saturating_sub(1));
            let closable = stored.sets.len() > 1;
            body = body.child(picker_title("Library", cx));
            let mut set_row = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1();
            for (set_ix, set) in stored.sets.iter().enumerate() {
                let library = self.library.clone();
                let switch_this = this.clone();
                let tab = Button::new(("color-picker-set", set_ix))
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
                        switch_this.update(cx, |_this, cx| cx.notify());
                    });
                if closable {
                    let close_library = self.library.clone();
                    let close_this = this.clone();
                    set_row = set_row.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(tab)
                            .child(
                                Button::new(("color-picker-set-close", set_ix))
                                    .xsmall()
                                    .ghost()
                                    .label("x")
                                    .tooltip("Remove set")
                                    .debug_selector(move || {
                                        format!("color-picker-set-close-{set_ix}")
                                    })
                                    .disabled(!enabled)
                                    .on_click(move |_event, _window, cx| {
                                        close_library.update(cx, |library, cx| {
                                            if library.remove_set(set_ix) {
                                                library.persist();
                                                cx.notify();
                                            }
                                        });
                                        close_this.update(cx, |_this, cx| cx.notify());
                                    }),
                            ),
                    );
                } else {
                    set_row = set_row.child(tab);
                }
            }
            {
                let add_this = this.clone();
                set_row = set_row.child(
                    Button::new(("color-picker-set-add", ix))
                        .small()
                        .ghost()
                        .label("+")
                        .tooltip("New set")
                        .debug_selector(move || format!("color-picker-set-add-{ix}"))
                        .disabled(!enabled)
                        .on_click(move |_event, window, cx| {
                            add_this.update(cx, |this, cx| this.begin_new_set(window, cx));
                        }),
                );
            }
            body = body.child(set_row);

            if self.naming_new_set {
                // Iced's "+" opens an inline name prompt (input +
                // Add + Cancel) in place of the swatch page.
                let input = self.new_set_name.clone();
                let commit_this = this.clone();
                let cancel_this = this.clone();
                body = body.child(
                    div()
                        .debug_selector(move || format!("color-picker-set-prompt-{ix}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w_0().child(Input::new(&input).small()))
                        .child(
                            Button::new(("color-picker-set-add-confirm", ix))
                                .small()
                                .label("Add")
                                .debug_selector(move || {
                                    format!("color-picker-set-add-confirm-{ix}")
                                })
                                .disabled(!enabled)
                                .on_click(move |_event, _window, cx| {
                                    commit_this.update(cx, |this, cx| this.commit_new_set(cx));
                                }),
                        )
                        .child(
                            Button::new(("color-picker-set-add-cancel", ix))
                                .small()
                                .outline()
                                .label("Cancel")
                                .debug_selector(move || {
                                    format!("color-picker-set-add-cancel-{ix}")
                                })
                                .on_click(move |_event, _window, cx| {
                                    cancel_this.update(cx, |this, cx| this.cancel_new_set(cx));
                                }),
                        ),
                );
            } else {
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
                            .text_size(TEXT_SMALL)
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
                        let add_current_this = this.clone();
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
                                add_current_this.update(cx, |_this, cx| cx.notify());
                            })
                    });
            }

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
                        .text_size(TEXT_SMALL)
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

            return picker_page(top_tabs, body.into_any_element());
        }

        // HSV picker (SP-02, iced parity): the 149px
        // saturation/value square plus colored hue and
        // alpha tracks. Saturation/brightness keep their
        // retained slider states (sync + tests) but are
        // driven by pointer drags inside the square.
        let hue_value = self.hue.read(cx).value().start();
        let saturation_value = self.saturation.read(cx).value().start();
        let brightness_value = self.brightness.read(cx).value().start();
        let saturation_fraction = saturation_value / 100.0;
        let value_fraction = brightness_value / 100.0;
        let white = rgba_to_hsla([255, 255, 255, 255]);
        let black = rgba_to_hsla([0, 0, 0, 255]);
        let indicator = if value_fraction >= 0.5 { black } else { white };
        let square_this = this.clone();
        let square_down = cx.listener(Self::on_sv_mouse_down);
        let square_move = cx.listener(Self::on_sv_mouse_move);
        let square_up = cx.listener(Self::on_sv_mouse_up);
        let square_up_out = cx.listener(Self::on_sv_mouse_up);
        let square: AnyElement = div()
            .id(("color-picker-sv-square", ix))
            .debug_selector(move || format!("color-picker-sv-square-{ix}"))
            .relative()
            .w(px(SV_SQUARE_DIM))
            .h(px(SV_SQUARE_DIM))
            .self_center()
            .flex_none()
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(rgba_to_hsla(hsv_to_rgba(hue_value, 1.0, 1.0, 255)))
            .child(div().absolute().size_full().bg(linear_gradient(
                90.0,
                linear_color_stop(white, 0.0),
                linear_color_stop(white.opacity(0.0), 1.0),
            )))
            .child(div().absolute().size_full().bg(linear_gradient(
                180.0,
                linear_color_stop(black.opacity(0.0), 0.0),
                linear_color_stop(black, 1.0),
            )))
            .child(
                div()
                    .absolute()
                    .left(relative(saturation_fraction))
                    .top(relative(value_fraction))
                    .ml(px(-6.0))
                    .mt(px(-6.0))
                    .w(px(12.0))
                    .h(px(12.0))
                    .rounded_full()
                    .border_2()
                    .border_color(indicator),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(border),
            )
            .on_prepaint(move |bounds, _window, cx| {
                square_this.update(cx, |this, _| this.sv_bounds = Some(bounds));
            })
            .on_mouse_down(MouseButton::Left, square_down)
            .on_mouse_move(square_move)
            .on_mouse_up(MouseButton::Left, square_up)
            .on_mouse_up_out(MouseButton::Left, square_up_out)
            .into_any_element();
        let sv_readout: AnyElement = div()
            .flex()
            .flex_row()
            .justify_center()
            .gap_3()
            .text_size(TEXT_SMALL)
            .text_color(muted)
            .child(format!("S {}%", saturation_value.round() as i32))
            .child(format!("V {}%", brightness_value.round() as i32))
            .into_any_element();

        // Colored hue strip (iced's 16px rainbow bar).
        let hue_row: AnyElement = colored_track_row(
            "color-picker-hue-track",
            ix,
            "Hue",
            &self.hue,
            hue_value / 360.0,
            hue_rainbow_track(),
            format!("{}", hue_value.round() as i32),
            cx,
        )
        .into_any_element();

        // Iced parity (SP-05/SP-06): solid mode keeps the
        // RGB/HSV channel tabs; gradient mode uses iced's
        // Rect/HSV/RGBA editor tabs for the selected stop.
        // The A row (shared by both tabs) carries the SP-02
        // alpha strip: a checkerboard under a transparent ->
        // opaque ramp of the edited color.
        let edited = self.edited_rgba(value);
        let mut tab_row = div().flex().flex_row().items_center().gap_1();
        if gradient {
            for (tab, label) in [
                (GradientEditorTab::Rect, "Rect"),
                (GradientEditorTab::Hsv, "HSV"),
                (GradientEditorTab::Rgba, "RGBA"),
            ] {
                let tab_this = this.clone();
                tab_row = tab_row.child(
                    div()
                        .debug_selector(move || {
                            format!("color-picker-gradient-tab-{}-{ix}", tab.key())
                        })
                        .child(
                            Button::new(("color-picker-gradient-tab", tab.ix()))
                                .small()
                                .label(label)
                                .selected(self.gradient_editor == tab)
                                .disabled(!enabled)
                                .on_click(move |_event, _window, cx| {
                                    tab_this.update(cx, |this, cx| {
                                        if this.gradient_editor != tab {
                                            this.gradient_editor = tab;
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                );
            }
        } else {
            for (tab, label) in [(ChannelTab::Rgb, "RGB"), (ChannelTab::Hsv, "HSV")] {
                let tab_this = this.clone();
                tab_row = tab_row.child(
                    div()
                        .debug_selector(move || {
                            format!("color-picker-tab-{}-{ix}", tab.key())
                        })
                        .child(
                            Button::new(("color-picker-tab", tab.ix()))
                                .small()
                                .label(label)
                                .selected(self.channel_tab == tab)
                                .disabled(!enabled)
                                .on_click(move |_event, _window, cx| {
                                    tab_this.update(cx, |this, cx| {
                                        if this.channel_tab != tab {
                                            this.channel_tab = tab;
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                );
            }
        }
        let tab_row = tab_row.into_any_element();
        let rows: Option<&[usize; 4]> = if gradient {
            match self.gradient_editor {
                GradientEditorTab::Rect => None,
                GradientEditorTab::Hsv => Some(&HSV_ROWS),
                GradientEditorTab::Rgba => Some(&RGB_ROWS),
            }
        } else {
            Some(match self.channel_tab {
                ChannelTab::Rgb => &RGB_ROWS,
                ChannelTab::Hsv => &HSV_ROWS,
            })
        };

        if gradient {
            body = body.child(self.gradient_stop_bar(ix, value, enabled, cx));
            body = body.child(tab_row);
            if self.gradient_editor == GradientEditorTab::Rect {
                body = body.child(square).child(sv_readout).child(hue_row);
            }
        } else {
            body = body.child(square).child(sv_readout).child(hue_row);
            body = body.child(tab_row);
        }
        if let Some(rows) = rows {
            body = body.child(self.channel_rows(rows, ix, enabled, edited, cx));
        }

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
            let color = match (self.active_stop, value) {
                (GradientStop::Start, ColorValue::Gradient { a, .. }) => a,
                (GradientStop::End, ColorValue::Gradient { b, .. }) => b,
                _ => [0, 0, 0, 255],
            };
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
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(self.active_stop.label()),
                );
        }
        hex_row = hex_row
            .child(
                div()
                    .text_size(TEXT_SMALL)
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

        // Gradient preview + angle (SP-06): one continuous
        // fill oriented by the stored angle instead of the
        // legacy port's fixed 28-band horizontal strip.
        if let ColorValue::Gradient { a, b, angle } = value {
            body = body.child(
                div()
                    .debug_selector(move || format!("color-picker-gradient-preview-{ix}"))
                    .h(px(28.0))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .bg(gradient_background(a, b, angle, self.stop_offsets)),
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
                                .text_size(TEXT_SMALL)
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

        picker_page(top_tabs, body.into_any_element())
    }
}

/// The retained editors the closed field renders for one
/// `ColorKind` (issue SP-01): inline RGB hex, inline alpha
/// percent, and a separate inline gradient angle (None for
/// solid-only shadows).
#[derive(Clone)]
pub(crate) struct ColorFieldStates {
    pub(crate) hex: Entity<InputState>,
    pub(crate) alpha: Entity<InputState>,
    pub(crate) angle: Option<Entity<InputState>>,
}

/// Drift guard for a retained text state: rewrite it only
/// when the value actually differs and the field is not
/// being edited (an external apply must not move the
/// caret mid-typing).
fn sync_input_text(state: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
    if state.read(cx).focus_handle(cx).is_focused(window) {
        return;
    }
    if state.read(cx).value() != text {
        state.update(cx, |state, cx| state.set_value(text, window, cx));
    }
}

/// One wheel notch in edit units: `step` normally,
/// `large` with Shift (legacy alpha 1/10 and angle 1/15).
fn wheel_step(event: &ScrollEvent, window: &Window, step: f32, large: f32) -> Option<f32> {
    let y = f32::from(event.delta.pixel_delta(window.line_height()).y);
    if !y.is_finite() || y == 0.0 {
        return None;
    }
    let magnitude = if event.modifiers.shift { large } else { step };
    Some(if y > 0.0 { magnitude } else { -magnitude })
}

/// Step `kind`'s solid alpha by `delta` whole percent
/// points through the panel setter, then re-sync the
/// retained percent text.
fn step_color_alpha(
    panel: &Entity<StylingPanel>,
    state: &Entity<InputState>,
    kind: ColorKind,
    delta: f32,
    window: &mut Window,
    cx: &mut App,
) {
    if panel.read(cx).bound_entry().is_none() {
        return;
    }
    let current = state.read(cx).value().trim().parse::<f32>().unwrap_or_else(|_| {
        f32::from(super::alpha_pct(super::color_alpha(
            kind,
            panel.read(cx).working_style(),
        )))
    });
    let next = (current + delta).clamp(0.0, 100.0);
    if (next - current).abs() < 0.5 {
        return;
    }
    state.update(cx, |state, cx| state.set_value(super::fmt_num(next), window, cx));
    panel.update(cx, |panel, cx| panel.set_color_alpha(kind, next, cx));
}

/// Wrap-step `kind`'s gradient angle through the panel
/// setter, then re-sync the retained angle text.
fn step_color_angle(
    panel: &Entity<StylingPanel>,
    state: &Entity<InputState>,
    kind: ColorKind,
    delta: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let style = panel.read(cx).working_style().clone();
    if panel.read(cx).bound_entry().is_none() {
        return;
    }
    let current = match value_for_kind(kind, &style) {
        ColorValue::Gradient { angle, .. } => angle,
        ColorValue::Solid(_) => return,
    };
    let next = super::normalize_angle(current + delta);
    if (next - current).abs() < f32::EPSILON {
        return;
    }
    state.update(cx, |state, cx| state.set_value(super::fmt_num(next), window, cx));
    panel.update(cx, |panel, cx| match kind {
        ColorKind::Fill => panel.set_gradient_angle(next, cx),
        ColorKind::Stroke => panel.set_stroke_gradient_angle(next, cx),
        ColorKind::Background => panel.set_bg_gradient_angle(next, cx),
        ColorKind::Shadow => {}
    });
}

/// Closed color field: the Iced-style pill itself is the
/// editor (issue SP-01) — swatch button opens the full
/// picker popover, while the inline RGB hex, alpha percent
/// and gradient angle stay editable in place with
/// wheel/Shift-wheel and arrow stepping. Value-like
/// (`RenderOnce`): the caller passes the current value
/// snapshot, the panel handle (retained states + setters),
/// and the picker entity created once by the panel.
#[derive(IntoElement)]
pub(crate) struct StyleColorField {
    kind: ColorKind,
    label: Option<SharedString>,
    value: ColorValue,
    enabled: bool,
    picker: Entity<ColorPickerView>,
    panel: Entity<StylingPanel>,
}

impl StyleColorField {
    pub(crate) fn new(
        kind: ColorKind,
        label: Option<SharedString>,
        value: ColorValue,
        enabled: bool,
        picker: Entity<ColorPickerView>,
        panel: Entity<StylingPanel>,
    ) -> Self {
        Self {
            kind,
            label,
            value,
            enabled,
            picker,
            panel,
        }
    }
}

impl RenderOnce for StyleColorField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ix = self.kind.ix();
        let kind = self.kind;
        let enabled = self.enabled;
        let panel = self.panel.clone();
        let states = panel.read(cx).color_field_states(kind);
        let theme = cx.theme();
        let border = theme.border;
        let hover_border = theme.foreground;
        let focus_border = theme.primary;
        let muted = theme.muted_foreground;
        let pill_bg = theme.muted;
        let gradient = matches!(self.value, ColorValue::Gradient { .. });
        match self.value {
            ColorValue::Solid(rgba) => {
                sync_input_text(&states.hex, super::inline_hex_text(rgba), window, cx);
                sync_input_text(&states.alpha, super::alpha_pct(rgba[3]).to_string(), window, cx);
            }
            ColorValue::Gradient { angle, .. } => {
                if let Some(angle_state) = &states.angle {
                    sync_input_text(angle_state, super::fmt_num(angle), window, cx);
                }
            }
        }
        let focused = if gradient {
            states
                .angle
                .as_ref()
                .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window))
        } else {
            states.hex.read(cx).focus_handle(cx).is_focused(window)
                || states.alpha.read(cx).focus_handle(cx).is_focused(window)
        };

        let swatch = match self.value {
            ColorValue::Solid(rgba) => div()
                .debug_selector(move || format!("style-color-swatch-{ix}"))
                .w(px(20.0))
                .h(px(20.0))
                .flex_none()
                .rounded(px(4.0))
                .border_1()
                .border_color(border)
                .bg(rgba_to_hsla(rgba))
                .into_any_element(),
            ColorValue::Gradient { a, b, angle } => div()
                .debug_selector(move || format!("style-color-swatch-{ix}"))
                .w(px(20.0))
                .h(px(20.0))
                .flex_none()
                .rounded(px(4.0))
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .bg(gradient_background(a, b, angle, [0.0, 1.0]))
                .into_any_element(),
        };
        let swatch_button = Button::new(("style-color-swatch-button", ix))
            .ghost()
            .compact()
            .accessibility_label(self.value.label())
            .disabled(!enabled)
            .child(swatch);

        // Hex is editable for solids; gradients keep Iced's static
        // "gradient" label and expose the angle instead.
        let hex_editor: AnyElement = if gradient {
            div()
                .flex_1()
                .min_w_0()
                .text_size(design_rems(12.0))
                .text_color(muted)
                .child("gradient")
                .into_any_element()
        } else {
            div()
                .debug_selector(move || format!("style-color-hex-{ix}"))
                .flex_1()
                .min_w_0()
                .child(
                    Input::new(&states.hex)
                        .small()
                        .w_full()
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .aria_label("Color hex")
                        .disabled(!enabled),
                )
                .into_any_element()
        };

        let alpha_editor = if gradient {
            None
        } else {
            let alpha_state = states.alpha.clone();
            let scroll_alpha = alpha_state.clone();
            let scroll_panel = panel.clone();
            Some(
                div()
                    .id(("style-color-alpha", ix))
                    .debug_selector(move || format!("style-color-alpha-{ix}"))
                    .flex_none()
                    .w(px(52.0))
                    .on_scroll(move |event, window, cx| {
                        if let Some(delta) = wheel_step(event, window, 1.0, 10.0) {
                            step_color_alpha(
                                &scroll_panel,
                                &scroll_alpha,
                                kind,
                                delta,
                                window,
                                cx,
                            );
                        }
                        cx.stop_propagation();
                    })
                    .child(
                        NumberInput::new(&alpha_state)
                            .small()
                            .w_full()
                            .stepper(false)
                            .appearance(false)
                            .accessibility_label("Color alpha percent")
                            .suffix(div().text_size(TEXT_SMALL).text_color(muted).child("%"))
                            .disabled(!enabled),
                    ),
            )
        };

        let angle_editor = if gradient {
            states.angle.as_ref().map(|angle| {
                let angle_state = angle.clone();
                let scroll_angle = angle_state.clone();
                let scroll_panel = panel.clone();
                div()
                    .id(("style-color-angle", ix))
                    .debug_selector(move || format!("style-color-angle-{ix}"))
                    .flex_none()
                    .w(px(62.0))
                    .on_scroll(move |event, window, cx| {
                        if let Some(delta) = wheel_step(event, window, 1.0, 15.0) {
                            step_color_angle(
                                &scroll_panel,
                                &scroll_angle,
                                kind,
                                delta,
                                window,
                                cx,
                            );
                        }
                        cx.stop_propagation();
                    })
                    .child(
                        NumberInput::new(&angle_state)
                            .small()
                            .w_full()
                            .stepper(false)
                            .appearance(false)
                            .accessibility_label("Gradient angle")
                            .prefix(div().text_color(muted).child(IconName::Compass))
                            .suffix(div().text_size(TEXT_SMALL).text_color(muted).child("°"))
                            .disabled(!enabled),
                    )
            })
        } else {
            None
        };

        let mut pill = div()
            .id(("style-color-pill", ix))
            .debug_selector(move || format!("style-color-field-{ix}"))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(26.0))
            .px(px(2.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if focused { focus_border } else { border })
            .bg(pill_bg)
            .child({
                let picker = self.picker.clone();
                let open_picker = picker.clone();
                let body_picker = picker.clone();
                let reset_picker = picker.clone();
                let ok_picker = picker.clone();
                Popover::new(("style-color-popover", ix))
                    .trigger(swatch_button)
                    .on_open_change(move |open, _window, cx| {
                        open_picker.update(cx, |picker, cx| {
                            picker.on_popover_open_change(*open, cx);
                        });
                    })
                    .content(
                        move |_state: &mut PopoverState,
                              _window: &mut Window,
                              cx: &mut Context<PopoverState>| {
                            // Iced parity (SP-04): Reset restores the
                            // pre-open value and OK commits the live one;
                            // both sit under the picker body.
                            let reset_picker = reset_picker.clone();
                            let ok_picker = ok_picker.clone();
                            div()
                                .w(px(PICKER_BODY_WIDTH))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(body_picker.clone())
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("color-picker-reset-{ix}")
                                                })
                                                .child(
                                                    Button::new(("color-picker-reset", ix))
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::RotateCcw)
                                                        .tooltip("Reset to original")
                                                        .accessibility_label("Reset to original")
                                                        .disabled(!enabled)
                                                        .on_click(move |_event, _window, cx| {
                                                            reset_picker.update(
                                                                cx,
                                                                |picker, cx| {
                                                                    picker.reset_to_initial(cx)
                                                                },
                                                            );
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .debug_selector(move || {
                                                    format!("color-picker-ok-{ix}")
                                                })
                                                .child(
                                                    Button::new(("color-picker-ok", ix))
                                                        .small()
                                                        .w_full()
                                                        .label("OK")
                                                        .disabled(!enabled)
                                                        .on_click(cx.listener(
                                                            move |_state,
                                                                  _event,
                                                                  _window,
                                                                  cx| {
                                                                ok_picker.update(
                                                                    cx,
                                                                    |picker, cx| {
                                                                        picker.commit(cx)
                                                                    },
                                                                );
                                                                cx.emit(DismissEvent);
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                        },
                    )
            })
            .child(hex_editor);
        if enabled && !focused {
            pill = pill.hover(move |this| this.border_color(hover_border));
        }
        if let Some(alpha) = alpha_editor {
            pill = pill.child(alpha);
        }
        if let Some(angle) = angle_editor {
            pill = pill.child(angle);
        }

        if let Some(label) = self.label {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(label),
                )
                .child(pill)
                .into_any_element()
        } else {
            pill.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, ImageId, NewEntry, Project, Quad};
    use easyscanlate_settings::color_library::{StoredLibrary, StoredPicked, StoredSwatchSet};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, point, px, size,
    };

    use super::{
        ChannelSlider, ColorValue, GradientStop, LENS_BACKDROP_HEIGHT, LENS_BACKDROP_WIDTH,
        LENS_CELLS, LENS_GRID_SPAN, PickLens, colorref_to_rgba, eyedropper_available,
        hsv_to_rgba, lens_origin, lerp_rgba, rgba_to_hsv, set_gradient_stop_offset,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::color_library::{ColorLibrary, PickedColor};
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
    fn gradient_stop_offsets_clamp_and_cannot_cross() {
        let mut offsets = [0.0, 1.0];
        set_gradient_stop_offset(&mut offsets, GradientStop::Start, 0.4);
        assert!((offsets[0] - 0.4).abs() < f32::EPSILON);
        // The start pin cannot reach or pass the end pin.
        set_gradient_stop_offset(&mut offsets, GradientStop::Start, 1.0);
        assert!((offsets[0] - (1.0 - 0.02)).abs() < f32::EPSILON);
        // The end pin cannot reach or pass the start pin.
        let mut offsets = [0.0, 1.0];
        set_gradient_stop_offset(&mut offsets, GradientStop::End, 0.0);
        assert!((offsets[1] - 0.02).abs() < f32::EPSILON);
        // Out-of-range pointers clamp to the bar.
        let mut offsets = [0.0, 1.0];
        set_gradient_stop_offset(&mut offsets, GradientStop::Start, -2.0);
        set_gradient_stop_offset(&mut offsets, GradientStop::End, 3.0);
        assert_eq!(offsets, [0.0, 1.0]);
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

    /// Click the fill picker's iced Library top tab (SP-12).
    fn open_library_page(vcx: &mut VisualTestContext) {
        let tab = vcx
            .debug_bounds("color-picker-top-tab-library-0")
            .expect("the picker draws its Library top tab");
        vcx.simulate_click(tab.center(), Modifiers::default());
        draw(vcx);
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
        picker.update(cx, |picker, cx| picker.on_slider_change(ChannelSlider::Hue, cx));
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.gradient_a, [0, 0, 255, 255]);
        assert_eq!(working.gradient_b, [0, 0, 255, 255]);
    }

    /// Visual: the closed field draws, and clicking it opens the
    /// picker popover on iced's Color tab. The library and recents
    /// live behind the Library top tab (SP-12), not under the
    /// editor.
    #[gpui_kit::test]
    fn field_opens_picker_popover_on_color_tab(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let bounds = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color field swatch is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        for selector in [
            "color-picker-top-tab-color-0",
            "color-picker-top-tab-gradient-0",
            "color-picker-top-tab-library-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "picker popover draws the {selector} top tab"
            );
        }
        assert!(
            vcx.debug_bounds("color-picker-library-0").is_none(),
            "the editor page does not expand the library"
        );
        assert!(
            vcx.debug_bounds("color-picker-recents-0").is_none(),
            "the editor page does not expand the recents"
        );

        open_library_page(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-library-0").is_some(),
            "the Library tab shows the shared library"
        );
        assert!(
            vcx.debug_bounds("color-picker-recents-0").is_some(),
            "the Library tab shows the recents"
        );
    }

    /// Acceptance (SP-12): the shared library and recents are the
    /// iced Library top tab instead of always-expanded sections,
    /// and the 300px picker body caps its height and scrolls its
    /// content instead of clipping against the window/dock.
    #[gpui_kit::test]
    fn picker_library_is_tabbed_and_body_scrolls(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-library-0").is_none(),
            "the library is not expanded under the editor"
        );
        assert!(
            vcx.debug_bounds("color-picker-recents-0").is_none(),
            "the recents are not expanded under the editor"
        );

        // Shrink the window: the editor body caps below the
        // window height and scrolls instead of clipping.
        vcx.simulate_resize(size(px(1024.0), px(500.0)));
        draw(&mut vcx);
        let body = vcx
            .debug_bounds("color-picker-body-0")
            .expect("the picker body is drawn");
        assert!(
            (f32::from(body.size.width) - 300.0).abs() < 0.5,
            "iced's 300px column, got {:?}",
            body.size.width
        );
        assert!(
            f32::from(body.size.height) <= 320.0,
            "the body caps below a 500px window, got {:?}",
            body.size.height
        );
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        assert!(
            picker.update(cx, |picker, _cx| picker.body_scroll.max_offset().y) > px(0.0),
            "a tall editor overflows the capped body"
        );
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
            ..Default::default()
        });
        draw(&mut vcx);
        assert!(
            picker.update(cx, |picker, _cx| picker.body_scroll.offset().y) < px(0.0),
            "the wheel scrolls the picker body"
        );

        // The Library tab swaps the editor out; the Color tab
        // swaps it back.
        open_library_page(&mut vcx);
        assert!(vcx.debug_bounds("color-picker-library-0").is_some());
        assert!(vcx.debug_bounds("color-picker-recents-0").is_some());
        assert!(
            vcx.debug_bounds("color-picker-sv-square-0").is_none(),
            "the editor page is swapped out on the Library tab"
        );
        let color_tab = vcx
            .debug_bounds("color-picker-top-tab-color-0")
            .expect("the picker draws its Color top tab");
        vcx.simulate_click(color_tab.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(vcx.debug_bounds("color-picker-sv-square-0").is_some());
        assert!(vcx.debug_bounds("color-picker-library-0").is_none());
    }

    /// Acceptance (SP-03): the library's set tabs manage named
    /// sets as iced did — "+" opens an inline name prompt that
    /// creates and selects the set, every tab carries a close
    /// mark once another set exists, and the last set cannot be
    /// removed.
    #[gpui_kit::test]
    fn library_tabs_add_and_remove_named_sets(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        // Isolate the test from the developer's persisted
        // library: the fill picker reads a fresh one-set
        // library on a throwaway path.
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        let library = cx.new(|_| {
            ColorLibrary::with_stored(
                StoredLibrary::default(),
                std::env::temp_dir().join(format!(
                    "sp-03-color-library-test-{}.json",
                    std::process::id()
                )),
            )
        });
        picker.update(cx, |picker, _cx| picker.library = library);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);
        // SP-12: the sets live on iced's Library top tab.
        open_library_page(&mut vcx);

        // One set: the close marks are hidden, the "+" tab is
        // present and opens the inline name prompt.
        assert!(
            vcx.debug_bounds("color-picker-set-close-0").is_none(),
            "the last real set has no close mark"
        );
        let plus = vcx
            .debug_bounds("color-picker-set-add-0")
            .expect("the tab bar has a + tab");
        vcx.simulate_click(plus.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-set-prompt-0").is_some(),
            "the + tab opens the name prompt"
        );

        // Typing a name and pressing Enter creates and selects
        // the set (iced's text-input submit).
        vcx.simulate_input("Ink");
        vcx.simulate_keystrokes("enter");
        draw(&mut vcx);
        let (names, active) = picker.update(cx, |picker, cx| {
            let stored = picker.library.read(cx).stored();
            (
                stored.sets.iter().map(|set| set.name.clone()).collect::<Vec<_>>(),
                stored.active_tab,
            )
        });
        assert_eq!(names, vec!["Default".to_string(), "Ink".to_string()]);
        assert_eq!(active, 1, "the new set becomes the active tab");
        assert!(
            vcx.debug_bounds("color-picker-set-prompt-0").is_none(),
            "a successful add closes the prompt"
        );

        // With two sets every tab carries a close mark; closing
        // one removes it and leaves the other selected.
        let close = vcx
            .debug_bounds("color-picker-set-close-0")
            .expect("a set close mark is drawn once another set exists");
        assert!(vcx.debug_bounds("color-picker-set-close-1").is_some());
        vcx.simulate_click(close.center(), Modifiers::default());
        draw(&mut vcx);
        let (names, active) = picker.update(cx, |picker, cx| {
            let stored = picker.library.read(cx).stored();
            (
                stored.sets.iter().map(|set| set.name.clone()).collect::<Vec<_>>(),
                stored.active_tab,
            )
        });
        assert_eq!(names, vec!["Ink".to_string()]);
        assert_eq!(active, 0);
        assert!(
            vcx.debug_bounds("color-picker-set-close-0").is_none(),
            "the last remaining set cannot be closed"
        );
    }

    /// Acceptance (SP-04): the picker footer draws the
    /// Original/New comparison, Reset restores the pre-open
    /// value without closing, and OK records the live value
    /// and dismisses the popover.
    #[gpui_kit::test]
    fn picker_footer_previews_reset_and_ok(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        // Isolate the test from the developer's persisted
        // library: the fill picker reads a fresh one-set
        // library on a throwaway path.
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        let library = cx.new(|_| {
            ColorLibrary::with_stored(
                StoredLibrary::default(),
                std::env::temp_dir().join(format!(
                    "sp-04-color-library-test-{}.json",
                    std::process::id()
                )),
            )
        });
        picker.update(cx, |picker, _cx| picker.library = library);

        let red = [255, 0, 0, 255];
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(PickedColor::Solid(red), cx)
        });
        draw(&mut vcx);

        // Open the popover: the footer snapshots red as
        // "Original" and shows the live "New".
        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);
        for selector in [
            "color-picker-preview-original-0",
            "color-picker-preview-new-0",
            "color-picker-reset-0",
            "color-picker-ok-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "picker footer draws {selector}"
            );
        }

        // Live edit, then Reset: the working copy returns to
        // the pre-open value and the popover stays open.
        let blue = [0, 0, 255, 255];
        picker.update(cx, |picker, cx| picker.apply_edited(blue, cx));
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().text_color),
            blue
        );
        let reset = vcx
            .debug_bounds("color-picker-reset-0")
            .expect("footer reset button is drawn");
        vcx.simulate_click(reset.center(), Modifiers::default());
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().text_color),
            red,
            "reset restores the color captured when the picker opened"
        );
        assert!(
            vcx.debug_bounds("color-picker-ok-0").is_some(),
            "reset keeps the picker open"
        );

        // Edit again, then OK: the popover dismisses and the
        // committed value lands in the shared recents.
        picker.update(cx, |picker, cx| picker.apply_edited(blue, cx));
        draw(&mut vcx);
        let ok = vcx
            .debug_bounds("color-picker-ok-0")
            .expect("footer OK button is drawn");
        vcx.simulate_click(ok.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-top-tab-library-0").is_none(),
            "OK dismisses the picker popover"
        );
        let recents = picker.update(cx, |picker, cx| {
            picker.library.read(cx).stored().recents.clone()
        });
        assert_eq!(
            recents.first(),
            Some(&PickedColor::Solid(blue).to_stored()),
            "OK records the settled color as a recent"
        );
    }

    /// Acceptance (SP-07): every surface that can show a
    /// semi-transparent color keeps iced's transparency
    /// checkerboard under it - the picker's Original/New
    /// previews, the library and recents swatches, and the
    /// preset strip tiles.
    #[gpui_kit::test]
    fn checkerboards_back_swatches_previews_and_presets(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        // Isolate the test from the developer's persisted
        // library and seed one half-transparent swatch plus a
        // half-transparent recent.
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        let library = cx.new(|_| {
            ColorLibrary::with_stored(
                StoredLibrary {
                    sets: vec![StoredSwatchSet {
                        name: "Default".to_string(),
                        colors: vec![StoredPicked::Solid {
                            rgba: [255, 0, 0, 128],
                        }],
                    }],
                    recents: vec![StoredPicked::Solid {
                        rgba: [0, 0, 255, 128],
                    }],
                    active_tab: 0,
                },
                std::env::temp_dir().join(format!(
                    "sp-07-color-library-test-{}.json",
                    std::process::id()
                )),
            )
        });
        picker.update(cx, |picker, _cx| picker.library = library);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);

        for selector in [
            "color-picker-preview-original-checker-0",
            "color-picker-preview-new-checker-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "transparency checkerboard is drawn for {selector}"
            );
        }
        // SP-12: the swatch and recents checkerboards live on the
        // Library top tab.
        open_library_page(&mut vcx);
        for selector in [
            "color-picker-library-swatch-checker-0",
            "color-picker-recents-swatch-checker-0",
            "styling-preset-0-checker",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "transparency checkerboard is drawn for {selector}"
            );
        }
    }

    /// Acceptance (SP-08): the eyedropper keeps the pipette
    /// button and, while picking, draws iced's magnifier
    /// lens - a 13x13 px grid, the crosshair ring and the
    /// hex pill.
    #[gpui_kit::test]
    fn eyedropper_draws_pipette_and_magnifier_lens(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);

        assert!(
            vcx.debug_bounds("color-picker-eyedropper-0").is_some(),
            "the eyedropper keeps an icon button"
        );

        // Inject a capture frame: the platform loop cannot
        // arm on Linux CI, and the lens render is independent
        // of `picking` so the geometry and selectors stay
        // testable everywhere.
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        picker.update(cx, |picker, cx| {
            picker.pick_lens = Some(PickLens {
                cursor: point(px(120.0), px(120.0)),
                samples: [[0x33, 0x66, 0x99, 255]; LENS_CELLS],
            });
            picker.pick_sample = Some([0x33, 0x66, 0x99, 255]);
            cx.notify();
        });
        draw(&mut vcx);

        let lens = vcx
            .debug_bounds("color-picker-lens-0")
            .expect("magnifier lens is drawn");
        assert!(
            (f32::from(lens.size.width) - LENS_BACKDROP_WIDTH).abs() < 2.0,
            "legacy lens backdrop width, got {:?}",
            lens.size.width
        );
        assert!(
            (f32::from(lens.size.height) - LENS_BACKDROP_HEIGHT).abs() < 2.0,
            "legacy lens backdrop height, got {:?}",
            lens.size.height
        );
        let grid = vcx
            .debug_bounds("color-picker-lens-grid-0")
            .expect("lens draws its pixel grid");
        assert!(
            (f32::from(grid.size.width) - LENS_GRID_SPAN).abs() < 0.5,
            "the zoomed grid spans 13 cells, got {:?}",
            grid.size.width
        );
        assert!(
            (f32::from(grid.size.height) - LENS_GRID_SPAN).abs() < 0.5,
            "the zoomed grid is square, got {:?}",
            grid.size.height
        );
        for selector in [
            "color-picker-lens-cell-0-0-0",
            "color-picker-lens-cell-0-12-0",
            "color-picker-lens-cell-12-0-0",
            "color-picker-lens-cell-12-12-0",
            "color-picker-lens-cell-6-6-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "lens draws grid cell {selector}"
            );
        }
        assert!(
            vcx.debug_bounds("color-picker-lens-crosshair-0").is_some(),
            "lens marks the sampled pixel with a crosshair ring"
        );
        assert!(
            vcx.debug_bounds("color-picker-lens-hex-0").is_some(),
            "lens keeps the #RRGGBB readout pill"
        );

        // Near the edges the lens flips to the opposite
        // quadrant and clamps fully inside the window.
        let cursor = point(px(120.0), px(120.0));
        let viewport = size(px(800.0), px(600.0));
        assert_eq!(
            lens_origin(cursor, viewport),
            point(px(138.0), px(138.0)),
            "the lens sits below/right of the cursor by the legacy margin"
        );
        assert_eq!(
            lens_origin(point(px(700.0), px(500.0)), viewport),
            point(px(504.0), px(284.0)),
            "the lens flips to the opposite quadrant near the edges"
        );
        assert_eq!(
            lens_origin(point(px(-50.0), px(900.0)), viewport),
            point(px(0.0), px(402.0)),
            "the lens clamps fully inside the window"
        );
    }

    /// Acceptance (SP-02): the picker draws iced's 149px
    /// S/V square plus colored hue/alpha tracks, and pointer
    /// input on the square and strips edits the working color.
    #[gpui_kit::test]
    fn picker_draws_sv_square_and_colored_tracks(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);

        let square = vcx
            .debug_bounds("color-picker-sv-square-0")
            .expect("picker draws the saturation/value square");
        assert!(
            (f32::from(square.size.width) - 149.0).abs() < 0.5,
            "iced's square is 149px, got {:?}",
            square.size.width
        );
        assert!(
            vcx.debug_bounds("color-picker-hue-track-0").is_some(),
            "picker draws the colored hue track"
        );
        assert!(
            vcx.debug_bounds("color-picker-alpha-track-0").is_some(),
            "picker draws the colored alpha track"
        );

        // Square click: the center of a red field is 50%
        // saturation at 50% value.
        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(PickedColor::Solid([255, 0, 0, 255]), cx)
        });
        draw(&mut vcx);
        let square = vcx.debug_bounds("color-picker-sv-square-0").unwrap();
        vcx.simulate_click(square.center(), Modifiers::default());
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            (i32::from(color[0]) - 128).abs() <= 2
                && (i32::from(color[1]) - 64).abs() <= 2
                && (i32::from(color[2]) - 64).abs() <= 2,
            "center of the square is 50% saturation/value red: {color:?}"
        );

        // Drag to the bottom-right: saturation and value rise to full.
        let bottom_right = point(
            square.origin.x + square.size.width * 0.98,
            square.origin.y + square.size.height * 0.98,
        );
        vcx.simulate_mouse_down(square.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(bottom_right, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bottom_right, MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            color[0] >= 250 && color[1] <= 5 && color[2] <= 5,
            "bottom-right of the square is full red: {color:?}"
        );

        // Hue track: a third of the way is 120 degrees (green).
        let hue_track = vcx.debug_bounds("color-picker-hue-track-0").unwrap();
        let hue_click = point(
            hue_track.origin.x + hue_track.size.width * (1.0 / 3.0),
            hue_track.center().y,
        );
        vcx.simulate_click(hue_click, Modifiers::default());
        draw(&mut vcx);
        let hue = picker.update(cx, |picker, cx| picker.hue.read(cx).value().start());
        assert!(
            (hue - 120.0).abs() <= 3.0,
            "a third across the hue track is 120 degrees, got {hue}"
        );
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            color[1] > color[0] && color[1] > color[2],
            "hue 120 at full value is green: {color:?}"
        );

        // Alpha track: the midpoint is ~50% opacity.
        let alpha_track = vcx.debug_bounds("color-picker-alpha-track-0").unwrap();
        vcx.simulate_click(alpha_track.center(), Modifiers::default());
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            (i32::from(color[3]) - 128).abs() <= 3,
            "the middle of the alpha track is ~50%: {color:?}"
        );
    }

    /// Acceptance (SP-05): the picker draws iced's RGB/HSV
    /// channel tabs with four editable value fields each;
    /// typing a channel (and dragging its track) edits the
    /// working color, and alpha reads/edits as a percent.
    #[gpui_kit::test]
    fn picker_channel_tabs_edit_values(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);

        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(PickedColor::Solid([255, 0, 0, 255]), cx)
        });
        draw(&mut vcx);

        // RGB is the default tab: R/G/B/A rows with editable
        // fields and the shared alpha groove.
        for selector in [
            "color-picker-tab-rgb-0",
            "color-picker-tab-hsv-0",
            "color-picker-channel-r-0",
            "color-picker-channel-g-0",
            "color-picker-channel-b-0",
            "color-picker-channel-a-0",
            "color-picker-channel-value-r-0",
            "color-picker-channel-value-a-0",
            "color-picker-alpha-track-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "picker draws {selector}"
            );
        }
        let alpha_text = picker.update(cx, |picker, cx| {
            picker.channel_inputs[3].read(cx).value()
        });
        assert_eq!(alpha_text, "100", "alpha reads as a percent");

        // Typing a channel value edits the working color.
        let red_field = vcx
            .debug_bounds("color-picker-channel-value-r-0")
            .expect("red value field is drawn");
        vcx.simulate_click(red_field.center(), Modifiers::default());
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("200");
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert_eq!(color[0], 200, "typing R edits the fill red channel");

        // Alpha is a percentage field (0-100), not a raw byte.
        let alpha_field = vcx
            .debug_bounds("color-picker-channel-value-a-0")
            .expect("alpha value field is drawn");
        vcx.simulate_click(alpha_field.center(), Modifiers::default());
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("50");
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert_eq!(color[3], 128, "50 % alpha is 128/255");

        // Dragging a groove edits that channel too (G midpoint).
        let green_track = vcx
            .debug_bounds("color-picker-channel-track-g-0")
            .expect("green groove is drawn");
        vcx.simulate_click(green_track.center(), Modifiers::default());
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            (i32::from(color[1]) - 128).abs() <= 3,
            "the middle of the green groove is ~50 %: {color:?}"
        );

        // HSV tab swaps the rows to H/S/V/A and keeps A shared.
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(PickedColor::Solid([255, 0, 0, 255]), cx)
        });
        let hsv_tab = vcx
            .debug_bounds("color-picker-tab-hsv-0")
            .expect("HSV tab button is drawn");
        vcx.simulate_click(hsv_tab.center(), Modifiers::default());
        draw(&mut vcx);
        for selector in [
            "color-picker-channel-h-0",
            "color-picker-channel-s-0",
            "color-picker-channel-v-0",
            "color-picker-channel-a-0",
            "color-picker-channel-value-h-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "HSV tab draws {selector}"
            );
        }
        assert!(
            vcx.debug_bounds("color-picker-channel-r-0").is_none(),
            "HSV tab replaces the RGB rows"
        );

        // H 120 turns the red fill green; S/V read 100.
        let hue_field = vcx
            .debug_bounds("color-picker-channel-value-h-0")
            .expect("hue value field is drawn");
        vcx.simulate_click(hue_field.center(), Modifiers::default());
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("120");
        draw(&mut vcx);
        let color = panel.update(cx, |panel, _cx| panel.working_style().text_color);
        assert!(
            color[1] > color[0] && color[1] > color[2],
            "hue 120 at full value is green: {color:?}"
        );
        let texts = picker.update(cx, |picker, cx| {
            [4, 5, 6].map(|channel| picker.channel_inputs[channel].read(cx).value())
        });
        assert_eq!(texts[0], "120", "hue reads 120 degrees");
        assert_eq!(texts[1], "100", "saturation reads as a percent");
        assert_eq!(texts[2], "100", "value reads as a percent");
    }

    /// Acceptance (SP-06): gradient mode draws iced's stop
    /// bar with two draggable pins and Rect/HSV/RGBA editor
    /// tabs. Dragging a pin sets its offset, selecting a
    /// pin retargets the hex/sliders, and the preview is one
    /// continuous angle-aware fill.
    #[gpui_kit::test]
    fn picker_gradient_pins_and_editor_tabs(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        let picker = panel.update(cx, |panel, _cx| panel.color_picker(ColorKind::Fill));
        picker.update(cx, |picker, cx| {
            picker.apply_picked_color(
                PickedColor::Gradient {
                    a: [255, 0, 0, 255],
                    b: [0, 0, 255, 255],
                },
                cx,
            );
        });
        let swatch = vcx
            .debug_bounds("style-color-swatch-0")
            .expect("fill color field swatch is drawn");
        vcx.simulate_click(swatch.center(), Modifiers::default());
        draw(&mut vcx);

        for selector in [
            "color-picker-gradient-bar-0",
            "color-picker-gradient-pin-start-0",
            "color-picker-gradient-pin-end-0",
            "color-picker-gradient-tab-rect-0",
            "color-picker-gradient-tab-hsv-0",
            "color-picker-gradient-tab-rgba-0",
            "color-picker-gradient-preview-0",
            "color-picker-sv-square-0",
            "color-picker-hue-track-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "gradient mode draws {selector}"
            );
        }

        // Drag the start pin a quarter of the way along the
        // bar: only the view-local offset moves; the style
        // stops stay put (the domain stores colors only).
        let bar = vcx
            .debug_bounds("color-picker-gradient-bar-0")
            .expect("stop bar is drawn");
        let pin = vcx
            .debug_bounds("color-picker-gradient-pin-start-0")
            .expect("start pin is drawn");
        let target = point(
            bar.origin.x + bar.size.width * 0.25,
            pin.center().y,
        );
        vcx.simulate_mouse_down(pin.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        let (offsets, active) = picker.update(cx, |picker, _cx| {
            (picker.stop_offsets, picker.active_stop)
        });
        assert!(
            (offsets[0] - 0.25).abs() < 0.04,
            "the start pin moved to its pointer, got {offsets:?}"
        );
        assert_eq!(active, GradientStop::Start);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.gradient_a, [255, 0, 0, 255]);
        assert_eq!(working.gradient_b, [0, 0, 255, 255]);

        // Clicking the end pin selects the end stop for the
        // hex field and channel rows.
        let end_pin = vcx
            .debug_bounds("color-picker-gradient-pin-end-0")
            .expect("end pin is drawn");
        vcx.simulate_click(end_pin.center(), Modifiers::default());
        draw(&mut vcx);
        let active = picker.update(cx, |picker, _cx| picker.active_stop);
        assert_eq!(active, GradientStop::End);

        // HSV tab swaps Rect's square for H/S/V/A rows.
        let hsv_tab = vcx
            .debug_bounds("color-picker-gradient-tab-hsv-0")
            .expect("HSV tab is drawn");
        vcx.simulate_click(hsv_tab.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-sv-square-0").is_none(),
            "HSV replaces the Rect square"
        );
        for selector in [
            "color-picker-channel-h-0",
            "color-picker-channel-s-0",
            "color-picker-channel-v-0",
            "color-picker-channel-a-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "gradient HSV draws {selector}"
            );
        }

        // RGBA tab swaps to R/G/B/A rows.
        let rgba_tab = vcx
            .debug_bounds("color-picker-gradient-tab-rgba-0")
            .expect("RGBA tab is drawn");
        vcx.simulate_click(rgba_tab.center(), Modifiers::default());
        draw(&mut vcx);
        for selector in [
            "color-picker-channel-r-0",
            "color-picker-channel-g-0",
            "color-picker-channel-b-0",
            "color-picker-channel-a-0",
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "gradient RGBA draws {selector}"
            );
        }
        assert!(
            vcx.debug_bounds("color-picker-channel-h-0").is_none(),
            "RGBA replaces the HSV rows"
        );

        // Rect returns the S/V square + hue strip.
        let rect_tab = vcx
            .debug_bounds("color-picker-gradient-tab-rect-0")
            .expect("Rect tab is drawn");
        vcx.simulate_click(rect_tab.center(), Modifiers::default());
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds("color-picker-sv-square-0").is_some(),
            "Rect restores the S/V square"
        );
        assert!(vcx.debug_bounds("color-picker-hue-track-0").is_some());
    }

    /// Acceptance (SP-01): the closed pill itself edits hex,
    /// alpha and gradient angle — typing, arrow stepping and
    /// wheel stepping land in the working copy without
    /// opening the picker.
    #[gpui_kit::test]
    fn closed_field_edits_hex_alpha_and_angle_inline(cx: &mut TestAppContext) {
        let (model, entry) = model_with_one_entry(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(entry), cx));
        draw(&mut vcx);

        // Inline RGB hex: type over the six digits.
        let hex_bounds = vcx
            .debug_bounds("style-color-hex-0")
            .expect("closed field draws its inline hex editor");
        vcx.simulate_mouse_down(hex_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(hex_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_keystrokes("ctrl-a");
        vcx.simulate_input("FF8800");
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color, [255, 136, 0, 255]);
        assert!(
            vcx.debug_bounds("color-picker-library-0").is_none(),
            "inline hex editing does not open the picker"
        );

        // Alpha: arrow keys step the focused percent field.
        let alpha_bounds = vcx
            .debug_bounds("style-color-alpha-0")
            .expect("solid field draws its inline alpha editor");
        vcx.simulate_mouse_down(alpha_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(alpha_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_keystrokes("down down");
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(
            working.text_color[3], 250,
            "two percent points down from 100%"
        );

        // Alpha: one wheel notch steps one percent point.
        vcx.simulate_event(ScrollEvent {
            position: alpha_bounds.center(),
            delta: ScrollDelta::Lines(point(0.0, 1.0)),
            ..Default::default()
        });
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color[3], 252);

        // Gradient mode exposes the inline angle editor.
        panel.update(cx, |panel, cx| panel.set_fill_gradient(true, cx));
        draw(&mut vcx);
        let angle_bounds = vcx
            .debug_bounds("style-color-angle-0")
            .expect("gradient field draws its inline angle editor");
        vcx.simulate_mouse_down(angle_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(angle_bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_keystrokes("down");
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.gradient_angle, 179.0);

        vcx.simulate_event(ScrollEvent {
            position: angle_bounds.center(),
            delta: ScrollDelta::Lines(point(0.0, 1.0)),
            ..Default::default()
        });
        draw(&mut vcx);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.gradient_angle, 180.0);
    }
}
