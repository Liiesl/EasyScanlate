//! Aurora hue wheel for the Appearance tab (P8 visual
//! ST-11, legacy ui/src/settings.rs:610-672 and
//! ui/src/background.rs:532-821).
//!
//! The legacy picker is a 180x180 Iced canvas: a hue
//! wheel with a radial saturation/value falloff, a
//! border, ghost handles for the generated aurora
//! palette and a main handle for the picked color.
//! Dragging writes the color under the pointer into
//! the settings store, so the hex field and the live
//! palette follow every step.
//!
//! GPUI has no canvas program, so this module is the
//! same surface as a custom `Element`: request_layout
//! fills the parent, prepaint caches the wheel raster
//! and inserts the hitbox, and paint submits the
//! raster, draws the handles and registers the
//! frame-local pointer listeners. Elements are
//! frame-local values, so the raster cache is
//! thread-local and keyed by (mode, pixel size);
//! rasterization only happens on a cache miss, never
//! in paint (guide: element.md / paint.md).
//!
//! Hue orientation follows the Iced canvas: red at
//! the top, then hue increasing counter-clockwise
//! (violet right, cyan bottom, chartreuse left). The
//! picker inverts that same mapping, so the color
//! under the pointer is the color that gets stored.
//! (The Iced canvas drew this order but its picker
//! computed the opposite one, so its handle could
//! sit on a different hue than the pixel below it.)

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;

use crate::shell::theme::{
    AuroraSchema, color_to_hsv, generate_aurora_palette, hsla, hsv_to_color,
};

use super::general::GeneralTab;

/// Logical wheel size at the legacy 12pt base font
/// (legacy `WHEEL_SIZE`).
pub(crate) const WHEEL_SIZE: f32 = 180.0;
/// The legacy scale base (`ui/src/scale.rs`
/// `DEFAULT_FONT_SIZE`): rem 12 draws the wheel at
/// its 180px design size.
const LEGACY_BASE_FONT_SIZE: f32 = 12.0;
/// Inset of the wheel border and the handle clamp
/// (legacy `WHEEL_MARGIN`).
pub(crate) const WHEEL_MARGIN: f32 = 5.0;
/// Brightest value the dark wheel paints and picks
/// (legacy `WHEEL_DM_MAX`).
const DARK_VALUE_MAX: f32 = 0.45;
/// Darkest value the dark wheel picks at the edge
/// (legacy `WHEEL_DM_MIN`).
const DARK_VALUE_MIN: f32 = 0.06;
/// Raster resolution cap: the wheel is 180px at the
/// default zoom, so this only guards extreme rem
/// values from allocating a huge buffer.
const MAX_RASTER_SIZE: u32 = 256;
const HANDLE_GHOST_RADIUS: f32 = 6.0;
const HANDLE_MAIN_RADIUS: f32 = 8.0;

/// The wheel's side length for the current rem size
/// (legacy `scale::s(WHEEL_SIZE)`).
pub(crate) fn wheel_size(rem_size: Pixels) -> Pixels {
    px((f32::from(rem_size) * WHEEL_SIZE / LEGACY_BASE_FONT_SIZE).max(1.0))
}

/// Radius the wheel edges map to: half the inset
/// square's diagonal, so the square's corners sit at
/// distance 1.0 while the edge midpoints sit at
/// about 0.707 (legacy `max_radius`).
fn max_radius(size: f32) -> f32 {
    let rect_size = (size - WHEEL_MARGIN * 2.0).max(0.0);
    (rect_size / 2.0 * std::f32::consts::SQRT_2).max(1.0)
}

/// Hue (0..1, 0 = red) for a point in the wheel box.
/// 0 at the top, increasing counter-clockwise to
/// match the painted order.
pub(crate) fn wheel_hue_at(x: f32, y: f32, size: f32) -> f32 {
    let center = size / 2.0;
    let from_top =
        (y - center).atan2(x - center) + std::f32::consts::FRAC_PI_2;
    (1.0 - from_top / std::f32::consts::TAU).rem_euclid(1.0)
}

/// The color a press at `(x, y)` picks: hue from the
/// angle, saturation or value from the radius (legacy
/// `color_at_position`).
pub(crate) fn wheel_color_at(
    x: f32,
    y: f32,
    size: f32,
    is_dark: bool,
) -> [u8; 4] {
    let size = size.max(1.0);
    let center = size / 2.0;
    let dx = x - center;
    let dy = y - center;
    let distance = (dx * dx + dy * dy).sqrt();
    let radius_pct = (distance / max_radius(size)).clamp(0.0, 1.0);
    wheel_color_for(wheel_hue_at(x, y, size), radius_pct, is_dark)
}

/// The wheel color at one hue/radius pair. Light mode
/// fades saturation from white at the center to the
/// full hue at the edge; dark mode fades saturation
/// over the inner half and value over the outer half.
fn wheel_color_for(hue: f32, radius_pct: f32, is_dark: bool) -> [u8; 4] {
    let radius_pct = radius_pct.clamp(0.0, 1.0);
    let (saturation, value) = if is_dark {
        if radius_pct < 0.5 {
            (radius_pct * 2.0, DARK_VALUE_MAX)
        } else {
            let outer = (radius_pct - 0.5) * 2.0;
            (
                1.0,
                DARK_VALUE_MAX - outer * (DARK_VALUE_MAX - DARK_VALUE_MIN),
            )
        }
    } else {
        (radius_pct, 1.0)
    };
    hsv_bytes(hue, saturation, value)
}

/// HSV (hue 0..1, saturation/value 0..1) to RGBA via
/// the legacy integer conversion, so the wheel bytes
/// match `generate_aurora_palette`.
fn hsv_bytes(hue: f32, saturation: f32, value: f32) -> [u8; 4] {
    let hue = (hue.rem_euclid(1.0) * 360.0).round() as i32 % 360;
    let saturation = (saturation.clamp(0.0, 1.0) * 255.0).round() as u8;
    let value = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    hsv_to_color(hue, saturation, value)
}

/// Hue (0..1) and radius (0..1) at which a color's
/// handle sits (legacy `draw_handle` inversion).
pub(crate) fn handle_offset(color: [u8; 4], is_dark: bool) -> (f32, f32) {
    let (hue, saturation, value) = color_to_hsv(color);
    let hue = if hue < 0 {
        0.0
    } else {
        hue as f32 / 360.0
    };
    let saturation = saturation as f32 / 255.0;
    let value = value as f32 / 255.0;
    let radius = if is_dark {
        if value >= DARK_VALUE_MAX - 0.01 {
            saturation * 0.5
        } else {
            let darkness = ((DARK_VALUE_MAX - value)
                / (DARK_VALUE_MAX - DARK_VALUE_MIN))
                .clamp(0.0, 1.0);
            0.5 + darkness * 0.5
        }
    } else {
        saturation
    };
    (hue, radius)
}

/// Local (unclamped to the wheel box's origin) position
/// of a color's handle.
pub(crate) fn wheel_handle_position(
    size: f32,
    color: [u8; 4],
    is_dark: bool,
) -> (f32, f32) {
    let (hue, radius_pct) = handle_offset(color, is_dark);
    let center = size / 2.0;
    let angle =
        (1.0 - hue) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    let radius = radius_pct * max_radius(size);
    let x = center + radius * angle.cos();
    let y = center + radius * angle.sin();
    let min = WHEEL_MARGIN.min(center);
    let max = (size - WHEEL_MARGIN).max(min);
    (x.clamp(min, max), y.clamp(min, max))
}

thread_local! {
    /// One-slot raster cache: elements are rebuilt
    /// every frame, so the image lives here keyed by
    /// the mode and raster size.
    static WHEEL_RASTER: RefCell<Option<(bool, u32, Arc<RenderImage>)>> =
        const { RefCell::new(None) };
}

/// The cached wheel image for `is_dark` at the given
/// logical size (rasterized in BGRA for
/// `RenderImage`).
fn wheel_image(is_dark: bool, size: f32) -> Arc<RenderImage> {
    let raster_size = size.round().clamp(1.0, MAX_RASTER_SIZE as f32) as u32;
    WHEEL_RASTER.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((cached_dark, cached_size, image)) = cache.as_ref()
            && *cached_dark == is_dark
            && *cached_size == raster_size
        {
            return image.clone();
        }
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(
            rasterize_wheel(is_dark, raster_size),
        )]));
        *cache = Some((is_dark, raster_size, image.clone()));
        image
    })
}

/// Rasterize the wheel into an `image` buffer the
/// `RenderImage` constructor accepts (RGBA -> BGRA via
/// the shared byte-order boundary).
fn rasterize_wheel(is_dark: bool, size: u32) -> image::RgbaImage {
    let side = size.max(1);
    let mut rgba = vec![0u8; (side as usize) * (side as usize) * 4];
    let side_f = side as f32;
    for y in 0..side {
        for x in 0..side {
            let color = wheel_color_at(
                x as f32 + 0.5,
                y as f32 + 0.5,
                side_f,
                is_dark,
            );
            let offset = ((y as usize) * (side as usize) + x as usize) * 4;
            rgba[offset..offset + 4].copy_from_slice(&color);
        }
    }
    crate::bgra::image_from_rgba(side, side, rgba)
        .expect("wheel raster dimensions match its buffer")
}

/// Frame data prepared in prepaint for paint. Public
/// because it is the `Element::PrepaintState` of the
/// crate-visible wheel element.
pub(crate) struct WheelPrepaint {
    hitbox: Hitbox,
    image: Arc<RenderImage>,
}

/// The Appearance tab's draggable hue wheel.
/// Frame-local: the owner and drag flag are retained
/// by `GeneralTab`, and the image is the shared cache
/// entry for this mode/size.
pub(crate) struct AuroraWheel {
    pub(crate) color: [u8; 4],
    pub(crate) blob_count: u8,
    pub(crate) is_dark: bool,
    pub(crate) schema: AuroraSchema,
    pub(crate) owner: WeakEntity<GeneralTab>,
    pub(crate) dragging: Rc<Cell<bool>>,
}

impl AuroraWheel {
    fn paint_handles(&self, window: &mut Window, bounds: Bounds<Pixels>) {
        let size = f32::from(bounds.size.width.min(bounds.size.height));
        let white = hsla([255, 255, 255, 255]);
        let center = point(
            bounds.origin.x + px(size / 2.0),
            bounds.origin.y + px(size / 2.0),
        );

        // Border around the inset square (legacy
        // stroke_rectangle at 15% white).
        let inset = WHEEL_MARGIN;
        let mut border = PathBuilder::stroke(px(1.0));
        border.move_to(point(bounds.origin.x + px(inset), bounds.origin.y + px(inset)));
        border.line_to(point(bounds.origin.x + px(size - inset), bounds.origin.y + px(inset)));
        border.line_to(point(bounds.origin.x + px(size - inset), bounds.origin.y + px(size - inset)));
        border.line_to(point(bounds.origin.x + px(inset), bounds.origin.y + px(size - inset)));
        border.close();
        if let Ok(path) = border.build() {
            window.paint_path(path, white.opacity(0.15));
        }

        let palette = generate_aurora_palette(
            self.color,
            usize::from(self.blob_count.clamp(1, 5)),
            self.is_dark,
            self.schema,
        );

        // Ghost handles for the generated blobs: a
        // white line to the center plus a 6px dot.
        for color in palette.iter().skip(1) {
            let (x, y) = wheel_handle_position(size, *color, self.is_dark);
            let position = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let mut line = PathBuilder::stroke(px(1.0));
            line.move_to(center);
            line.line_to(position);
            if let Ok(path) = line.build() {
                window.paint_path(path, white.opacity(0.588));
            }
            paint_circle(window, position, HANDLE_GHOST_RADIUS, None, hsla(*color));
            paint_circle(window, position, HANDLE_GHOST_RADIUS, Some(1.0), white);
        }

        // Main handle: the legacy light-mode preview
        // lifts saturation/value before painting, while
        // dark mode uses the stored color itself.
        let handle_color = palette.first().copied().unwrap_or(self.color);
        let fill = if self.is_dark {
            self.color
        } else {
            handle_color
        };
        let (x, y) = wheel_handle_position(size, self.color, self.is_dark);
        let position = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
        let handle_fill = hsla(fill);
        let border = if handle_fill.l > 0.7 {
            hsla([0, 0, 0, 255])
        } else {
            white
        };
        paint_circle(window, position, HANDLE_MAIN_RADIUS, None, handle_fill);
        paint_circle(window, position, HANDLE_MAIN_RADIUS, Some(2.0), border);
    }
}

impl Element for AuroraWheel {
    type RequestLayoutState = ();
    type PrepaintState = WheelPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // Fill the square the Appearance tab gives us.
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        let size = f32::from(bounds.size.width.min(bounds.size.height));
        WheelPrepaint {
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            image: wheel_image(self.is_dark, size),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let _ = window.paint_image(
            bounds,
            bounds,
            Corners::default(),
            Arc::clone(&prepaint.image),
            0,
            false,
        );
        self.paint_handles(window, bounds);

        let size = f32::from(bounds.size.width.min(bounds.size.height));
        let origin = bounds.origin;
        let is_dark = self.is_dark;
        let down_owner = self.owner.clone();
        let move_owner = self.owner.clone();
        let dragging = self.dragging.clone();
        let move_dragging = self.dragging.clone();
        let down_hitbox = prepaint.hitbox.clone();
        let move_hitbox = prepaint.hitbox.clone();
        let up_dragging = self.dragging.clone();

        window.set_cursor_style(CursorStyle::Crosshair, &prepaint.hitbox);

        window.on_mouse_event(
            move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Left
                    || !down_hitbox.is_hovered_at(event.position, window)
                {
                    return;
                }
                dragging.set(true);
                let color = wheel_color_at(
                    f32::from(event.position.x - origin.x),
                    f32::from(event.position.y - origin.y),
                    size,
                    is_dark,
                );
                if let Some(tab) = down_owner.upgrade() {
                    tab.update(cx, |tab, cx| {
                        tab.pick_aurora_wheel_color(color, window, cx);
                    });
                }
            },
        );

        window.on_mouse_event(
            move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble()
                    || !move_dragging.get()
                    || !event.dragging()
                    || !move_hitbox.is_hovered_at(event.position, window)
                {
                    return;
                }
                let color = wheel_color_at(
                    f32::from(event.position.x - origin.x),
                    f32::from(event.position.y - origin.y),
                    size,
                    is_dark,
                );
                if let Some(tab) = move_owner.upgrade() {
                    tab.update(cx, |tab, cx| {
                        tab.pick_aurora_wheel_color(color, window, cx);
                    });
                }
            },
        );

        window.on_mouse_event(
            move |event: &MouseUpEvent, phase, _window, _cx| {
                if phase.bubble() && event.button == MouseButton::Left {
                    up_dragging.set(false);
                }
            },
        );
    }
}

fn paint_circle(
    window: &mut Window,
    center: Point<Pixels>,
    radius: f32,
    stroke_width: Option<f32>,
    color: Hsla,
) {
    let builder = match stroke_width {
        Some(width) => circle_builder(PathBuilder::stroke(px(width)), center, radius),
        None => circle_builder(PathBuilder::fill(), center, radius),
    };
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn circle_builder(
    mut builder: PathBuilder,
    center: Point<Pixels>,
    radius: f32,
) -> PathBuilder {
    const SEGMENTS: usize = 24;
    for i in 0..=SEGMENTS {
        let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let vertex = point(
            center.x + px(radius * angle.cos()),
            center.y + px(radius * angle.sin()),
        );
        if i == 0 {
            builder.move_to(vertex);
        } else {
            builder.line_to(vertex);
        }
    }
    builder.close();
    builder
}

#[cfg(test)]
mod tests {
    use super::{
        WHEEL_MARGIN, handle_offset, max_radius, wheel_color_at,
        wheel_handle_position, wheel_hue_at, wheel_image,
    };
    use crate::shell::theme::color_to_hsv;

    #[test]
    fn hue_order_matches_the_iced_canvas() {
        let size = 180.0;
        let center = size / 2.0;
        let top = wheel_hue_at(center, WHEEL_MARGIN, size);
        assert!(top < 1e-6 || 1.0 - top < 1e-6, "top hue {top}");
        assert!((wheel_hue_at(size - WHEEL_MARGIN, center, size) - 0.75).abs() < 1e-6);
        assert!((wheel_hue_at(center, size - WHEEL_MARGIN, size) - 0.5).abs() < 1e-6);
        assert!((wheel_hue_at(WHEEL_MARGIN, center, size) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn wheel_fades_light_mode_saturation_from_the_center() {
        let size = 180.0;
        let center = size / 2.0;
        assert_eq!(wheel_color_at(center, center, size, false), [255, 255, 255, 255]);
        // Edge midpoints sit at ~0.707 radius; corners at 1.0.
        let right = wheel_color_at(size - 1.0, center, size, false);
        let (hue, saturation, value) = color_to_hsv(right);
        assert_eq!(hue, 270);
        assert!(saturation > 150, "edge saturation {saturation}");
        assert_eq!(value, 255);
        let corner = wheel_color_at(size - 1.0, 1.0, size, false);
        assert_eq!(corner[3], 255);
        assert_eq!(*corner.iter().max().unwrap(), 255);
        assert_eq!(*corner.iter().min().unwrap(), 0);
    }

    #[test]
    fn wheel_dark_mode_caps_the_center_and_edge_value() {
        let size = 180.0;
        let center = size / 2.0;
        assert_eq!(wheel_color_at(center, center, size, true), [115, 115, 115, 255]);
        let edge = wheel_color_at(size / 2.0, WHEEL_MARGIN, size, true);
        assert!(*edge.iter().take(3).max().unwrap() <= 115);
        let corner = wheel_color_at(size - 1.0, 1.0, size, true);
        assert!(corner.iter().take(3).all(|channel| *channel <= 115));
    }

    #[test]
    fn picked_point_and_its_handle_round_trip() {
        let size = 180.0;
        for (x, y) in [
            (90.0, 6.0),
            (174.0, 90.0),
            (90.0, 174.0),
            (6.0, 90.0),
            (168.0, 12.0),
        ] {
            let color = wheel_color_at(x, y, size, false);
            let (handle_x, handle_y) = wheel_handle_position(size, color, false);
            assert!(
                (handle_x - x).abs() <= 3.0 && (handle_y - y).abs() <= 3.0,
                "picked ({x}, {y}) but the handle sits at ({handle_x}, {handle_y})"
            );
        }
    }

    #[test]
    fn dark_handle_uses_the_inner_half_for_full_value() {
        let size = 180.0;
        let (hue, radius) = handle_offset([59, 6, 0, 255], true);
        assert!(hue <= 0.02, "hue {hue}");
        assert!(radius > 0.7, "radius {radius}");
        // At the dark cap the radius is half the saturation, so
        // a fully saturated cap color sits halfway out and a grey
        // cap color sits at the center.
        let (_, saturated) = handle_offset([115, 0, 0, 255], true);
        assert!(
            (saturated - 0.5).abs() < 0.01,
            "saturated cap color radius {saturated}"
        );
        let (_, grey) = handle_offset([115, 115, 115, 255], true);
        assert!(grey <= 0.01, "grey cap color radius {grey}");
        assert!(max_radius(size) > size / 2.0);
    }

    #[test]
    fn raster_cache_reuses_only_matching_modes() {
        let light = wheel_image(false, 180.0);
        let again = wheel_image(false, 180.0);
        assert!(std::sync::Arc::ptr_eq(&light, &again));
        let dark = wheel_image(true, 180.0);
        assert!(!std::sync::Arc::ptr_eq(&light, &dark));
    }
}
