//! Aurora hue wheel (legacy parity: the Appearance picker
//! ui/src/background.rs AuroraWheel, finding ST-11).
//!
//! The legacy Appearance card drew a 180x180 square hue wheel with
//! the current primary color as a draggable handle and the other
//! aurora palette colors as ghost handles (a "live palette" preview).
//! The GPUI port kept only the validated hex row, so users could not
//! pick a hue visually. This module restores the wheel as a custom
//! GPUI element:
//!
//! - The raster is generated from the same color-theory palette as
//!   the theme (shell/theme.rs generate_aurora_palette): the wheel
//!   base (saturation ramp in light mode, the legacy dark ring) plus
//!   the ghost handles and main handle. It is cached by
//!   (config, pixel size) in the tab entity, mirroring the aurora
//!   backdrop cache: paint only submits the Arc, never rasterizes.
//! - Interaction is a port of the legacy canvas program: press
//!   anywhere sets the drag, every move while held writes the hue /
//!   saturation under the pointer through the tab's single settings
//!   write funnel, and release ends the drag.
//! - One deliberate legacy fix, recorded here: Iced drew hue
//!   = 1 - angle/2PI and a flat dark value, but picked hue = angle/2PI
//!   with a radial dark value ramp, so its handle did not show the
//!   visible color. The port rasterizes the wheel from the same
//!   `color_at_position` mapping it picks with (drawn hue
//!   1 - angle/2PI, radial dark ramp), so the handle always sits on
//!   the color it reports.
//! - Tests: pure geometry/raster unit tests plus an interaction test
//!   in general.rs that presses and drags the rendered wheel.

use std::cell::{Cell, RefCell};
use std::f32::consts::{FRAC_PI_2, PI, SQRT_2};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    App, Bounds, Corners, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, RenderImage, Style, Window, rems,
};

use crate::bgra;
use crate::shell::theme::{AuroraSchema, color_to_hsv, generate_aurora_palette, hsv_to_color};

/// Legacy design size at 12pt (WHEEL_SIZE 180 / DEFAULT_FONT_SIZE 12),
/// expressed in rems so the wheel scales with the UI font size like
/// every other legacy \`scale::s\` size.
const WHEEL_REMS: f32 = 15.0;
/// Legacy WHEEL_MARGIN at the 180 design size.
const WHEEL_MARGIN_RATIO: f32 = 5.0 / 180.0;
/// Legacy WHEEL_DM_MIN / WHEEL_DM_MAX: dark-mode value range of the
/// radial saturation/value ramp.
const WHEEL_DM_MIN: f32 = 0.06;
const WHEEL_DM_MAX: f32 = 0.45;

/// One frame's wheel inputs (legacy AuroraWheel carried the whole
/// AuroraConfig; only these fields drive the picker).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WheelConfig {
    pub(crate) color: [u8; 4],
    pub(crate) blob_count: u8,
    pub(crate) schema: AuroraSchema,
    pub(crate) is_dark: bool,
}

impl WheelConfig {
    fn blobs(&self) -> Vec<[u8; 4]> {
        generate_aurora_palette(
            self.color,
            self.blob_count.clamp(1, 5) as usize,
            self.is_dark,
            self.schema,
        )
    }
}

/// Legacy \`color_at_position\` geometry: the wheel fills a square with
/// a margin; radius 0 is the center, \`max_radius\` reaches the square
/// corners.
fn wheel_geometry(size: f32) -> (f32, f32) {
    let margin = size * WHEEL_MARGIN_RATIO;
    let rect = (size - margin * 2.0).max(0.0);
    let center = size / 2.0;
    let max_radius = (rect / 2.0 * SQRT_2).max(1.0);
    (center, max_radius)
}

/// Color under \`position\` on a wheel drawn into \`bounds\`.
///
/// Light mode ramps saturation from the center to full at the square
/// corners; dark mode ramps saturation to 0.5 radius, then value down
/// to \`WHEEL_DM_MIN\`. Hue follows the drawn wheel: the legacy draw
/// uses hue = 1 - angle/2PI, so the picker uses the same mapping.
pub(crate) fn color_at_position(
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
    is_dark: bool,
) -> [u8; 4] {
    let size = f32::from(bounds.size.width.min(bounds.size.height)).max(1.0);
    let (center, max_radius) = wheel_geometry(size);
    let dx = f32::from(position.x - bounds.origin.x) - center;
    let dy = f32::from(position.y - bounds.origin.y) - center;
    wheel_color_at(dx, dy, max_radius, is_dark)
}

fn wheel_color_at(dx: f32, dy: f32, max_radius: f32, is_dark: bool) -> [u8; 4] {
    let dist = (dx * dx + dy * dy).sqrt();
    let angle = dy.atan2(dx) + FRAC_PI_2;
    let hue = (1.0 - angle / (2.0 * PI)).rem_euclid(1.0);
    let dist_pct = (dist / max_radius).min(1.0);
    let (s, v) = if is_dark {
        if dist_pct < 0.5 {
            (dist_pct * 2.0, WHEEL_DM_MAX)
        } else {
            let outer = (dist_pct - 0.5) * 2.0;
            (1.0, WHEEL_DM_MAX - outer * (WHEEL_DM_MAX - WHEEL_DM_MIN))
        }
    } else {
        (dist_pct, 1.0)
    };
    hsv_f_to_color(hue, s, v)
}

/// Legacy \`hsv_f_to_color\`: normalized float HSV to opaque RGBA bytes.
fn hsv_f_to_color(h: f32, s: f32, v: f32) -> [u8; 4] {
    let hi = ((h % 1.0 + 1.0) % 1.0 * 360.0).round() as i32 % 360;
    let si = (s.clamp(0.0, 1.0) * 255.0).round() as u8;
    let vi = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    hsv_to_color(hi, si, vi)
}

/// Lowercase \`#rrggbb\` (legacy wheel dropped alpha: the aurora color
/// is stored opaque).
pub(crate) fn aurora_hex(color: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

/// Legacy handle placement: hue drives the angle, saturation (light)
/// or the dark value ramp drives the radius; clamp inside the wheel
/// square like the legacy canvas.
fn handle_position(
    size: f32,
    h: f32,
    s: f32,
    v: f32,
    is_dark: bool,
) -> (f32, f32) {
    let (center, max_radius) = wheel_geometry(size);
    let margin = size * WHEEL_MARGIN_RATIO;
    let dist_pct = if is_dark {
        if v >= WHEEL_DM_MAX - 0.01 {
            s * 0.5
        } else {
            let range = (WHEEL_DM_MAX - WHEEL_DM_MIN).max(f32::EPSILON);
            let darkness = (WHEEL_DM_MAX - v) / range;
            0.5 + darkness * 0.5
        }
    } else {
        s
    };
    let angle = h * 2.0 * PI - FRAC_PI_2;
    let dist = dist_pct * max_radius;
    let x = (center + dist * angle.cos()).clamp(margin, size - margin);
    let y = (center + dist * angle.sin()).clamp(margin, size - margin);
    (x, y)
}

fn blend_pixel(out: &mut [u8], size: u32, x: i32, y: i32, color: [u8; 4], alpha: f32) {
    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
        return;
    }
    let idx = ((y as usize) * (size as usize) + x as usize) * 4;
    let alpha = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - alpha;
    for channel in 0..3 {
        out[idx + channel] = (color[channel] as f32 * alpha
            + out[idx + channel] as f32 * inv)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    out[idx + 3] = 255;
}

fn draw_circle(
    out: &mut [u8],
    size: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    fill: [u8; 4],
    border: Option<([u8; 4], f32)>,
) {
    let reach = radius + border.map(|(_, w)| w).unwrap_or(0.0) + 1.0;
    let x0 = (cx - reach).floor() as i32;
    let x1 = (cx + reach).ceil() as i32;
    let y0 = (cy - reach).floor() as i32;
    let y1 = (cy + reach).ceil() as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            if d <= radius {
                blend_pixel(out, size, x, y, fill, 1.0);
            }
            if let Some((color, width)) = border
                && d >= radius - width / 2.0
                && d <= radius + width / 2.0
            {
                blend_pixel(out, size, x, y, color, 1.0);
            }
        }
    }
}

fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
    };
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn draw_line(
    out: &mut [u8],
    size: u32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    color: [u8; 4],
    alpha: f32,
    width: f32,
) {
    let pad = width / 2.0 + 1.0;
    let x0 = (ax.min(bx) - pad).floor() as i32;
    let x1 = (ax.max(bx) + pad).ceil() as i32;
    let y0 = (ay.min(by) - pad).floor() as i32;
    let y1 = (ay.max(by) + pad).ceil() as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            if distance_to_segment(x as f32 + 0.5, y as f32 + 0.5, ax, ay, bx, by)
                <= width / 2.0
            {
                blend_pixel(out, size, x, y, color, alpha);
            }
        }
    }
}

/// Rasterize one wheel frame (RGBA, opaque) at \`size\` pixels square.
///
/// Paint order matches the legacy canvas: hue wheel, 1px
/// white/15% border, ghost handles (line + 6px dot + 1px white ring),
/// main handle (8px dot + 2px black/white ring).
pub(crate) fn rasterize(config: &WheelConfig, size: u32) -> Vec<u8> {
    let size = size.max(1);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    let size_f = size as f32;
    let (center, max_radius) = wheel_geometry(size_f);
    let margin = size_f * WHEEL_MARGIN_RATIO;

    // Hue wheel base (the legacy draw has no radial fade overlay).
    let v_base = if config.is_dark { WHEEL_DM_MAX } else { 1.0 };
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx) + FRAC_PI_2;
            let hue = (1.0 - angle / (2.0 * PI)).rem_euclid(1.0);
            let dist_pct = (dist / max_radius).min(1.0);
            let (s, v) = if config.is_dark {
                if dist_pct < 0.5 {
                    (dist_pct * 2.0, v_base)
                } else {
                    let outer = (dist_pct - 0.5) * 2.0;
                    (1.0, WHEEL_DM_MAX - outer * (WHEEL_DM_MAX - WHEEL_DM_MIN))
                }
            } else {
                (dist_pct, v_base)
            };
            let color = hsv_f_to_color(hue, s, v);
            let idx = ((y as usize) * (size as usize) + x as usize) * 4;
            out[idx..idx + 4].copy_from_slice(&color);
        }
    }

    // Border rect (legacy stroke_rectangle at WHEEL_MARGIN, white 15%).
    let frame = [255, 255, 255, 255];
    let lo = margin - 0.5;
    let hi = size_f - margin - 0.5;
    for y in 0..size {
        for x in 0..size {
            let xf = x as f32;
            let yf = y as f32;
            let on_h = (xf - lo).abs() < 0.5 || (xf - hi).abs() < 0.5;
            let on_v = (yf - lo).abs() < 0.5 || (yf - hi).abs() < 0.5;
            if (on_h && yf >= lo && yf <= hi) || (on_v && xf >= lo && xf <= hi) {
                blend_pixel(&mut out, size, x as i32, y as i32, frame, 0.15);
            }
        }
    }

    let blobs = config.blobs();
    // Ghost handles for every palette color after the main one.
    for color in blobs.iter().skip(1) {
        let (h_raw, s_raw, v_raw) = color_to_hsv(*color);
        let h = if h_raw == -1 { 0.0 } else { h_raw as f32 / 360.0 };
        let (hx, hy) = handle_position(
            size_f,
            h,
            s_raw as f32 / 255.0,
            v_raw as f32 / 255.0,
            config.is_dark,
        );
        draw_line(&mut out, size, center, center, hx, hy, frame, 1.0, 1.0);
        draw_circle(
            &mut out,
            size,
            hx,
            hy,
            6.0 * size_f / 180.0,
            *color,
            Some((frame, 1.0)),
        );
    }

    // Main handle: preview color (light mode clamps saturation/value
    // like the legacy draw) and a contrasting ring.
    let (h_raw, s_raw, v_raw) = color_to_hsv(config.color);
    let h = if h_raw == -1 { 0.0 } else { h_raw as f32 / 360.0 };
    let (hx, hy) = handle_position(
        size_f,
        h,
        s_raw as f32 / 255.0,
        v_raw as f32 / 255.0,
        config.is_dark,
    );
    let preview = if !config.is_dark {
        hsv_to_color(
            h_raw.max(0),
            (s_raw as f32).max(100.0) as u8,
            (v_raw as f32).min(230.0) as u8,
        )
    } else {
        config.color
    };
    let ring = if preview[0] > 178 && preview[1] > 178 && preview[2] > 178 {
        [0, 0, 0, 255]
    } else {
        frame
    };
    draw_circle(
        &mut out,
        size,
        hx,
        hy,
        8.0 * size_f / 180.0,
        preview,
        Some((ring, 2.0 * size_f / 180.0)),
    );

    out
}

#[derive(Clone, PartialEq, Eq)]
struct WheelKey {
    size: u32,
    config: WheelConfig,
}

/// Raster cache owned by the General tab (the aurora backdrop cache
/// pattern): one entry per wheel, regenerated only when the config or
/// pixel size changes.
#[derive(Default)]
pub(crate) struct WheelCache {
    entry: Option<(WheelKey, Arc<RenderImage>)>,
    #[cfg(test)]
    generations: usize,
}

impl WheelCache {
    pub(crate) fn image_for(&mut self, size: u32, config: WheelConfig) -> Arc<RenderImage> {
        let size = size.max(1);
        let key = WheelKey { size, config };
        if let Some((cached, image)) = &self.entry
            && *cached == key
        {
            return Arc::clone(image);
        }
        let rgba = rasterize(&config, size);
        let buffer = bgra::image_from_rgba(size, size, rgba).unwrap_or_else(|| {
            image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]))
        });
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        #[cfg(test)]
        {
            self.generations += 1;
        }
        self.entry = Some((key, Arc::clone(&image)));
        image
    }

    #[cfg(test)]
    pub(crate) fn generation_count(&self) -> usize {
        self.generations
    }
}

/// Frame-local wheel element: carries this frame's config, the tab's
/// raster cache and drag flag, and the tab callback. Rebuilt every
/// render like every Element.
pub(crate) struct AuroraWheelElement {
    config: WheelConfig,
    cache: Rc<RefCell<WheelCache>>,
    dragging: Rc<Cell<bool>>,
    on_pick: Rc<dyn Fn([u8; 4], &mut Window, &mut App)>,
}

impl AuroraWheelElement {
    pub(crate) fn new(
        config: WheelConfig,
        cache: Rc<RefCell<WheelCache>>,
        dragging: Rc<Cell<bool>>,
        on_pick: Rc<dyn Fn([u8; 4], &mut Window, &mut App)>,
    ) -> Self {
        Self {
            config,
            cache,
            dragging,
            on_pick,
        }
    }
}

impl Element for AuroraWheelElement {
    type RequestLayoutState = ();
    type PrepaintState = (Arc<RenderImage>, Hitbox);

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
        let mut style = Style::default();
        style.size.width = rems(WHEEL_REMS).into();
        style.size.height = rems(WHEEL_REMS).into();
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
        let logical = f32::from(bounds.size.width.min(bounds.size.height)).max(1.0);
        let pixels = (logical * window.scale_factor()).round().max(1.0) as u32;
        let image = self
            .cache
            .borrow_mut()
            .image_for(pixels, self.config);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        (image, hitbox)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (image, hitbox) = prepaint;
        let _ = window.paint_image(
            bounds,
            bounds,
            Corners::default(),
            Arc::clone(image),
            0,
            false,
        );

        let config = self.config;
        let dragging = Rc::clone(&self.dragging);
        let on_pick = Rc::clone(&self.on_pick);
        let pick: Arc<dyn Fn(Point<Pixels>, &mut Window, &mut App)> =
            Arc::new(move |position, window, cx| {
                let color = color_at_position(position, bounds, config.is_dark);
                (on_pick)(color, window, cx);
            });
        {
            let down_hitbox = hitbox.clone();
            let down_pick = Arc::clone(&pick);
            let down_dragging = Rc::clone(&dragging);
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble() || event.button != MouseButton::Left {
                    return;
                }
                if down_hitbox.is_hovered_at(event.position, window) {
                    down_dragging.set(true);
                    down_pick(event.position, window, cx);
                }
            });
            let move_dragging = Rc::clone(&dragging);
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble()
                    || !move_dragging.get()
                    || event.pressed_button != Some(MouseButton::Left)
                {
                    return;
                }
                pick(event.position, window, cx);
            });
        }
        {
            let dragging = Rc::clone(&dragging);
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, _cx| {
                if phase.bubble() && event.button == MouseButton::Left {
                    dragging.set(false);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Bounds, point, px, size};

    fn sample(is_dark: bool) -> WheelConfig {
        WheelConfig {
            color: [0x3b, 0x06, 0x00, 255],
            blob_count: 4,
            schema: AuroraSchema::Contrast,
            is_dark,
        }
    }

    fn wheel_bounds() -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(180.0), px(180.0)),
        }
    }

    #[test]
    fn picker_center_is_achromatic_in_both_modes() {
        let center = point(px(90.0), px(90.0));
        assert_eq!(color_at_position(center, wheel_bounds(), false), [255, 255, 255, 255]);
        // Legacy dark center: value = WHEEL_DM_MAX (0.45 * 255 = 115).
        assert_eq!(color_at_position(center, wheel_bounds(), true), [115, 115, 115, 255]);
    }

    #[test]
    fn picker_quadrants_follow_the_drawn_wheel() {
        let b = wheel_bounds();
        let (center, max_radius) = wheel_geometry(180.0);
        let r = max_radius * 0.6;
        let at = |dx: f32, dy: f32| {
            color_at_position(point(px(center + dx), px(center + dy)), b, false)
        };
        // Legacy draw hue = 1 - angle/2PI: up is red, right is
        // violet (hue 0.75), down is cyan (0.5), left is lime (0.25).
        let up = at(0.0, -r);
        assert!(up[0] > 180 && up[1] == up[2] && up[1] < 180, "up {up:?}");
        let right = at(r, 0.0);
        assert!(right[2] > 180 && right[0] > right[1], "right {right:?}");
        let down = at(0.0, r);
        assert!(down[1] > 180 && down[2] > 180 && down[0] < 120, "down {down:?}");
        let left = at(-r, 0.0);
        assert!(left[1] > 180 && left[0] > 150 && left[2] < 120, "left {left:?}");
    }

    #[test]
    fn chroma_ramp_saturates_toward_the_corners() {
        let b = wheel_bounds();
        // Both samples right of center (violet side): the green
        // channel falls as saturation grows toward the corner.
        let near = color_at_position(point(px(95.0), px(90.0)), b, false);
        let far = color_at_position(point(px(110.0), px(90.0)), b, false);
        assert!(
            near[1] > far[1] && near[2] == far[2],
            "near center is less saturated: {near:?} {far:?}"
        );
    }

    #[test]
    fn raster_is_opaque_square_with_wheel_colors() {
        let pixels = rasterize(&sample(false), 90);
        assert_eq!(pixels.len(), 90 * 90 * 4);
        assert!(pixels.chunks_exact(4).all(|px| px[3] == 255));
        let at = |x: u32, y: u32| {
            let i = ((y * 90 + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };
        let top = at(45, 20);
        assert!(top[0] > 200 && top[1] < 200, "top is reddish: {top:?}");
        let center = at(45, 45);
        assert_eq!(center, [255, 255, 255, 255]);
    }

    #[test]
    fn raster_handles_follow_the_palette() {
        // Ghost handles for blob_count=1 are absent; with four blobs
        // the raster differs at the same size/config.
        let mut one = sample(false);
        one.blob_count = 1;
        let solid = rasterize(&one, 120);
        let palette = rasterize(&sample(false), 120);
        assert_ne!(solid, palette, "palette ghosts must paint into the wheel");

        // A different main color repaints the base wheel (the
        // raster is keyed by config, not just blob count).
        let mut other = sample(false);
        other.color = [0, 120, 255, 255];
        assert_ne!(rasterize(&other, 120), palette);
    }

    #[test]
    fn cache_reuses_the_arc_until_config_or_size_changes() {
        let mut cache = WheelCache::default();
        let first = cache.image_for(180, sample(false));
        assert_eq!(cache.generation_count(), 1);
        let again = cache.image_for(180, sample(false));
        assert_eq!(cache.generation_count(), 1);
        assert!(Arc::ptr_eq(&first, &again));
        let resized = cache.image_for(200, sample(false));
        assert_eq!(cache.generation_count(), 2);
        assert!(!Arc::ptr_eq(&first, &resized));
        let dark = cache.image_for(200, sample(true));
        assert_eq!(cache.generation_count(), 3);
        // Same key again after a miss: hit.
        let repeated = cache.image_for(200, sample(true));
        assert_eq!(cache.generation_count(), 3);
        assert!(Arc::ptr_eq(&dark, &repeated));
    }

    #[test]
    fn hex_matches_the_legacy_wheel_format() {
        assert_eq!(aurora_hex([0x3b, 0x06, 0x00, 255]), "#3b0600".to_string());
        assert_eq!(aurora_hex([255, 255, 255, 255]), "#ffffff".to_string());
    }
}
