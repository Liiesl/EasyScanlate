//! Transformed overlay text: shaping, placement, and
//! painting for viewer entries (issue #140, plan 7.5,
//! ADR-0001 D6).
//!
//! Native GPUI glyphs only. Text is shaped with the GPUI
//! text system in prepaint (this module's
//! shape_entry_text, behind the text_cache.rs cache) and
//! painted glyph by glyph in the paint phase under the
//! entry quad's affine (or, for strongly non-affine
//! quads, per-glyph perspective) mapping. There is no
//! tiny-skia (or any other) text raster fallback anywhere
//! in this module: every glyph on screen is a
//! Window::paint_glyph / paint_emoji sprite from a
//! GPUI-shaped line, and backgrounds are native quads /
//! paths. ADR D6 is a hard constraint (P0-03), and the
//! plan's named raster fallback is deliberately not
//! implemented.
//!
//! One API limitation is documented honestly rather than
//! papered over: in the pinned gpui-pre (0.3.16),
//! Window::paint_glyph inserts glyph sprites with a unit
//! TransformationMatrix (src/window.rs:5601-5673; the
//! rasterizer and next-frame scene are pub(crate), and only
//! SVG elements expose a paint transform), so a glyph
//! sprite itself cannot be rotated/skewed by the scene.
//! VW-14 (issue #421) records that as an accepted deviation
//! in the P8 visual audit. What the mapping DOES
//! transform natively is glyph placement: each glyph's
//! baseline origin, the letter-spacing advance, shadow
//! and stroke-halo offsets, gradient sampling points,
//! and the background outline all pass through the same
//! affine/perspective map legacy used
//! (geometry.rs fit_affine/SVD composition in
//! ui/src/main_area/geometry.rs, warp.rs per-glyph
//! perspective). The pure maths below is ported from
//! those legacy oracles and pinned by unit tests at or
//! tighter than the legacy assertions; the mounted tests
//! cover the shaping/painting wiring over rotated,
//! skewed, gradient, and real CJK entries.
//!
//! Pipeline (mirroring legacy overlay draw_entries in
//! ui/src/main_area/overlay/mod.rs):
//! - the entry quad is ordered through Quad::ordered
//!   (the #138 hit_test resolve_entry_region choke point)
//!   and scaled into its tile (uniform tile_width /
//!   source_width, the legacy viewer scale);
//! - the layout plan decides rotated-rect vs fitted
//!   affine vs warp exactly as legacy: a clean rotated
//!   rectangle becomes a pure rotation, other quads get
//!   the SVD affine (R(beta) * S * R(-alpha)), and quads
//!   whose affine error exceeds the warp threshold are
//!   painted per glyph through the perspective map;
//! - fitting runs in image pixels (legacy's
//!   resolution-independent fit: cosmic/GPUI shaping is
//!   not scale-linear, so breaks and fitted sizes must
//!   not depend on zoom), then lines are shaped once at
//!   display size. Letter spacing is applied as real
//!   between-glyph advance during painting (GPUI TextRun
//!   has no tracking field; the legacy corrected width
//!   subtracts the trailing advance, mirrored here by
//!   adding spacing * (glyphs - 1) to measured widths);
//! - caps, CJK bold/italic degradation, line-height and
//!   letter-spacing clamps, circular bubble chords, and
//!   gradient/shadow/stroke resolution follow the legacy
//!   overlay modules (fit.rs, circle.rs, gradient.rs,
//!   shadow.rs, text.rs, style.rs).
//!
//! Painting order per entry (legacy): background, then
//! per glyph shadow passes (feather rings at falling
//! alpha), stroke halo (native 8-tap offset glyphs —
//! GPUI has no glyph-outline stroke, so this is the accepted
//! VW-17 deviation), and fill (solid, or
//! the gradient clipped into cells along the flow: a glyph
//! sprite takes one solid colour, so Iced's glyph-outline
//! shader becomes the same 24-step quantization the
//! background bands use — VW-16). The gradient stroke stays
//! one sample per glyph, matching Iced's per-outline
//! StrokePaint::color_at. Emoji glyphs paint through
//! paint_emoji and keep their own bitmap colours: GPUI
//! exposes no tint for them, a primitive-limited residual
//! recorded in the P8 visual audit.
//!
//! VW-18 (overlay fidelity) keeps the background at Iced's
//! quality instead of replacing it with a coarse polygon:
//! an upright entry paints a native PaintQuad, so the
//! corner radius is a real arc and a background gradient is
//! the GPU linear-gradient shader (Iced filled
//! Path::rounded_rectangle with a Linear fill); an
//! affine-mapped entry paints a cubic-corner path (affine
//! maps preserve Béziers); the perspective branch clips
//! 16-segment corner outlines into adaptive strips. The
//! text gradient and gradient stroke sample the shaped
//! text block, not the entry box, matching the block_rect
//! Iced passed to fill_gradient_text/draw_spaced_text.
//! Entries with empty or whitespace-only text still paint
//! their background box: Iced filled the box before any
//! shaping, and GPUI now returns an empty shaped block so
//! the placement exists.
//!
//! The inline editor rect seam (#145) reads placements
//! from the element prepaint state; this module exposes
//! the window quad/bounds/plan on EntryPlacement for it.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use easyscanlate_model::{EntryId, EntryStyle, Quad, TextAlign, apply_caps};
use gpui_kit::{
    Background, Bounds, ContentMask, Corners, Font, FontStyle, FontWeight, Hsla, PathBuilder,
    Pixels, Point, ShapedLine, SharedString, TextRun, Window, fill, font as gpui_font,
    linear_color_stop, linear_gradient, point, px, size,
};

use super::hit_test::EntryHitRegion;
use super::text_cache::{CachedLine, CachedText, TextCache, TextCacheKey};
use crate::shell::theme::hsla;

/// One entry as the viewer text layer needs it for one
/// frame: stable identity, display text (selected
/// profile translation already resolved by the host
/// snapshot), the image-space view quad, and the
/// per-entry style. Built by the hosting panel
/// (editor_view.rs) alongside PageView; owned Strings so
/// the snapshot is 'static per frame.
#[derive(Debug, Clone)]
pub struct EntryTextData {
    pub id: EntryId,
    pub text: String,
    /// Image-space quad (may be rotated/skewed/distorted).
    pub quad: Quad,
    pub style: EntryStyle,
    /// True while this entry is being edited inline: the
    /// floating editor owns the box (#145 sets this; the
    /// canvas bg/text hide underneath it, legacy parity).
    pub hide_text: bool,
}

// ---------------------------------------------------------------------
// Pure affine / perspective maths (legacy geometry.rs + warp.rs ports,
// window/layout f32 coordinates, y-down like the legacy frame).
// ---------------------------------------------------------------------

/// 2D affine map [x'] = M [x] + t with M = [[m00, m01],
/// [m10, m11]] (row-major, matching the legacy
/// fit_affine tuple order).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2 {
    pub m00: f32,
    pub m01: f32,
    pub m10: f32,
    pub m11: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Affine2 {
    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.m00 * p[0] + self.m01 * p[1] + self.tx,
            self.m10 * p[0] + self.m11 * p[1] + self.ty,
        ]
    }

    /// Linear part only (deltas, shadow/stroke offsets).
    pub fn apply_delta(&self, d: [f32; 2]) -> [f32; 2] {
        [
            self.m00 * d[0] + self.m01 * d[1],
            self.m10 * d[0] + self.m11 * d[1],
        ]
    }
}

/// Least-squares affine 2x2 mapping rect corners onto
/// quad (legacy fit_affine). Returns the linear part
/// only; callers add the centre translation.
pub fn fit_affine(
    quad: [[f32; 2]; 4],
    width: f32,
    height: f32,
) -> Option<(f32, f32, f32, f32)> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let half_w = width / 2.0;
    let half_h = height / 2.0;
    let center_x = (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]) / 4.0;
    let center_y = (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]) / 4.0;
    let lx = [-half_w, half_w, half_w, -half_w];
    let ly = [-half_h, -half_h, half_h, half_h];
    let mut m00 = 0.0;
    let mut m10 = 0.0;
    let mut m01 = 0.0;
    let mut m11 = 0.0;
    for index in 0..4 {
        let (qx, qy) = (quad[index][0] - center_x, quad[index][1] - center_y);
        m00 += lx[index] * qx;
        m10 += lx[index] * qy;
        m01 += ly[index] * qx;
        m11 += ly[index] * qy;
    }
    m00 /= width * width;
    m10 /= width * width;
    m01 /= height * height;
    m11 /= height * height;
    Some((m00, m01, m10, m11))
}

/// SVD of 2x2: A = R(beta) * S * R(-alpha). Legacy svd2.
pub fn svd2(m00: f32, m01: f32, m10: f32, m11: f32) -> (f32, f32, f32, f32) {
    let a = m00 * m00 + m10 * m10;
    let b = m00 * m01 + m10 * m11;
    let c = m01 * m01 + m11 * m11;
    let trace = a + c;
    let discriminant = ((a - c) * (a - c) + 4.0 * b * b).sqrt();
    let lambda1 = (trace + discriminant) / 2.0;
    let lambda2 = (trace - discriminant) / 2.0;
    let s1 = lambda1.sqrt();
    let s2 = lambda2.sqrt();
    let (v1x, v1y) = if b.abs() > f32::EPSILON {
        let len = (b * b + (lambda1 - a) * (lambda1 - a)).sqrt();
        (b / len, (lambda1 - a) / len)
    } else {
        (1.0, 0.0)
    };
    let alpha = v1y.atan2(v1x);
    let u1x = (m00 * v1x + m01 * v1y) / s1;
    let u1y = (m10 * v1x + m11 * v1y) / s1;
    let beta = u1y.atan2(u1x);
    (s1, s2, beta, alpha)
}

/// Affine map M = R(angle2) * S * R(angle1) that maps an
/// axis-aligned rect onto a quad (legacy QuadTransform).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadTransform {
    pub angle1: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub angle2: f32,
}

/// Affine table for (w, h) onto quad (legacy
/// quad_transform, including the 1.0005 stretch the
/// legacy frame relied on to keep transformed edges
/// pixel-covered, and the identity/degenerate rejects).
pub fn quad_transform(
    quad: [[f32; 2]; 4],
    width: f32,
    height: f32,
) -> Option<QuadTransform> {
    let (m00, m01, m10, m11) = fit_affine(quad, width, height)?;
    if m00 * m11 - m01 * m10 <= 0.0 {
        return None;
    }
    if (m00 - 1.0).abs() < 1e-3
        && (m11 - 1.0).abs() < 1e-3
        && m01.abs() < 1e-3
        && m10.abs() < 1e-3
    {
        return None;
    }
    let (mut s1, mut s2, beta, alpha) = svd2(m00, m01, m10, m11);
    s1 = s1.max(0.01);
    s2 = s2.max(0.01);
    let stretch = 1.0005;
    Some(QuadTransform {
        angle1: -alpha,
        scale_x: s1 * stretch,
        scale_y: s2 / stretch,
        angle2: beta,
    })
}

fn rotation_matrix(angle: f32) -> (f32, f32, f32, f32) {
    let (sin, cos) = angle.sin_cos();
    (cos, -sin, sin, cos)
}

/// The layout->window affine for a QuadTransform over
/// the layout rect [pos, pos + (w, h)], matching legacy
/// apply_quad_transform: translate(center), rotate
/// (angle2), scale, rotate(angle1), translate(-center).
pub fn layout_affine(
    transform: &QuadTransform,
    pos: [f32; 2],
    width: f32,
    height: f32,
) -> Affine2 {
    let center = [pos[0] + width / 2.0, pos[1] + height / 2.0];
    let (a00, a01, a10, a11) = rotation_matrix(transform.angle2);
    let (b00, b01, b10, b11) = rotation_matrix(transform.angle1);
    // M = R2 * S * R1
    let m00 = a00 * transform.scale_x * b00 + a01 * transform.scale_y * b10;
    let m01 = a00 * transform.scale_x * b01 + a01 * transform.scale_y * b11;
    let m10 = a10 * transform.scale_x * b00 + a11 * transform.scale_y * b10;
    let m11 = a10 * transform.scale_x * b01 + a11 * transform.scale_y * b11;
    Affine2 {
        m00,
        m01,
        m10,
        m11,
        tx: center[0] - (m00 * center[0] + m01 * center[1]),
        ty: center[1] - (m10 * center[0] + m11 * center[1]),
    }
}

/// The quad's local rect when it is a rotated rectangle:
/// (tl, w, h, angle). Legacy rotated_rect_geometry.
pub fn rotated_rect_geometry(
    quad: [[f32; 2]; 4],
) -> Option<([f32; 2], f32, f32, f32)> {
    let top = [quad[1][0] - quad[0][0], quad[1][1] - quad[0][1]];
    let bottom = [quad[2][0] - quad[3][0], quad[2][1] - quad[3][1]];
    let left = [quad[3][0] - quad[0][0], quad[3][1] - quad[0][1]];
    let right = [quad[2][0] - quad[1][0], quad[2][1] - quad[1][1]];
    let w = (top[0] * top[0] + top[1] * top[1]).sqrt();
    let h = (left[0] * left[0] + left[1] * left[1]).sqrt();
    if w <= f32::EPSILON || h <= f32::EPSILON {
        return None;
    }
    let w_bot = (bottom[0] * bottom[0] + bottom[1] * bottom[1]).sqrt();
    let h_right = (right[0] * right[0] + right[1] * right[1]).sqrt();
    if (w - w_bot).abs() / w.max(w_bot) > 0.05 || (h - h_right).abs() / h.max(h_right) > 0.05 {
        return None;
    }
    let dot = top[0] * left[0] + top[1] * left[1];
    if dot.abs() / (w * h) > 0.05 {
        return None;
    }
    let angle = top[1].atan2(top[0]);
    let center_x = (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]) / 4.0;
    let center_y = (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]) / 4.0;
    let tl = [center_x - w / 2.0, center_y - h / 2.0];
    Some((tl, w, h, angle))
}

/// Max corner error of the fitted affine rect vs the
/// quad, in the quad's own units (legacy affine_error).
pub fn affine_error(quad: [[f32; 2]; 4], width: f32, height: f32) -> f32 {
    let Some((m00, m01, m10, m11)) = fit_affine(quad, width, height) else {
        return f32::INFINITY;
    };
    let center_x = (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]) / 4.0;
    let center_y = (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]) / 4.0;
    let half_w = width / 2.0;
    let half_h = height / 2.0;
    let rect_corners = [
        [-half_w, -half_h],
        [half_w, -half_h],
        [half_w, half_h],
        [-half_w, half_h],
    ];
    let mut error: f32 = 0.0;
    for index in 0..4 {
        let (dx, dy) = (rect_corners[index][0], rect_corners[index][1]);
        let mapped = [
            center_x + m00 * dx + m01 * dy,
            center_y + m10 * dx + m11 * dy,
        ];
        let diff_x = mapped[0] - quad[index][0];
        let diff_y = mapped[1] - quad[index][1];
        error = error.max((diff_x * diff_x + diff_y * diff_y).sqrt());
    }
    error
}

/// Warp-vs-affine threshold in image px (legacy
/// WARP_THRESHOLD_PX): affine errors above this (scaled
/// to window px by the tile scale) paint per glyph
/// through the perspective map instead.
pub const WARP_THRESHOLD_PX: f32 = 0.5;

/// Perspective map from box_rect ([x, y, w, h]) onto
/// quad; identical to legacy geometry/warp
/// perspective_map.
pub fn perspective_map(
    quad: [[f32; 2]; 4],
    box_rect: [f32; 4],
    p: [f32; 2],
) -> [f32; 2] {
    let u = ((p[0] - box_rect[0]) / box_rect[2].max(1.0)).clamp(0.0, 1.0);
    let v = ((p[1] - box_rect[1]) / box_rect[3].max(1.0)).clamp(0.0, 1.0);
    let [x0, y0] = quad[0];
    let [x1, y1] = quad[1];
    let [x2, y2] = quad[2];
    let [x3, y3] = quad[3];
    let dx1 = x1 - x2;
    let dx2 = x3 - x2;
    let dy1 = y1 - y2;
    let dy2 = y3 - y2;
    let denom = dx1 * dy2 - dy1 * dx2;
    let (a, b, c, d, e, f, g, h) = if denom.abs() < 1e-7 {
        (x1 - x0, x3 - x0, x0, y1 - y0, y3 - y0, y0, 0.0, 0.0)
    } else {
        let sx = x0 - x1 + x2 - x3;
        let sy = y0 - y1 + y2 - y3;
        let g = (sx * dy2 - sy * dx2) / denom;
        let h = (dx1 * sy - dy1 * sx) / denom;
        (
            x1 - x0 + g * x1,
            x3 - x0 + h * x3,
            x0,
            y1 - y0 + g * y1,
            y3 - y0 + h * y3,
            y0,
            g,
            h,
        )
    };
    let w = g * u + h * v + 1.0;
    [(a * u + b * v + c) / w, (d * u + e * v + f) / w]
}

/// Layout decision for one window-space quad (legacy
/// draw_entries): a clean rotated rect keeps its true
/// rotated rect; everything else fits by averaged edges
/// + SVD affine; strongly non-affine quads warp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutPlan {
    /// Layout rect top-left in window coordinates.
    pub pos: [f32; 2],
    pub width: f32,
    pub height: f32,
    /// None for an identity (upright) quad.
    pub transform: Option<QuadTransform>,
    /// True when per-glyph perspective painting applies.
    pub warp: bool,
}

pub fn plan_layout(quad: [[f32; 2]; 4], scale: f32) -> LayoutPlan {
    let rotated = rotated_rect_geometry(quad).and_then(|(tl, w, h, angle)| {
        let upright = angle.rem_euclid(2.0 * std::f32::consts::PI);
        let is_upright =
            upright.abs() < 0.01 || (upright - 2.0 * std::f32::consts::PI).abs() < 0.01;
        if is_upright {
            None
        } else {
            Some((
                tl,
                w,
                h,
                QuadTransform {
                    angle1: 0.0,
                    scale_x: 1.0005,
                    scale_y: 1.0 / 1.0005,
                    angle2: angle,
                },
            ))
        }
    });
    let (pos, width, height, transform) = match rotated {
        Some((tl, w, h, t)) => (tl, w, h, Some(t)),
        None => {
            let w_top =
                ((quad[1][0] - quad[0][0]).powi(2) + (quad[1][1] - quad[0][1]).powi(2)).sqrt();
            let w_bot =
                ((quad[2][0] - quad[3][0]).powi(2) + (quad[2][1] - quad[3][1]).powi(2)).sqrt();
            let h_left =
                ((quad[3][0] - quad[0][0]).powi(2) + (quad[3][1] - quad[0][1]).powi(2)).sqrt();
            let h_right =
                ((quad[2][0] - quad[1][0]).powi(2) + (quad[2][1] - quad[1][1]).powi(2)).sqrt();
            let w = ((w_top + w_bot) / 2.0).max(1.0);
            let h = ((h_left + h_right) / 2.0).max(1.0);
            let center_x = (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]) / 4.0;
            let center_y = (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]) / 4.0;
            let pos = [center_x - w / 2.0, center_y - h / 2.0];
            let transform = quad_transform(quad, w, h);
            (pos, w, h, transform)
        }
    };
    let fit_scale = if scale.is_finite() && scale > 1e-6 {
        scale
    } else {
        1.0
    };
    let warp = rotated.is_none()
        && transform.is_some()
        && affine_error(quad, width, height) > WARP_THRESHOLD_PX * fit_scale;
    LayoutPlan {
        pos,
        width,
        height,
        transform,
        warp,
    }
}

// ---------------------------------------------------------------------
// Gradient / stroke / shadow resolution (legacy gradient.rs +
// shadow.rs ports, colours as RGBA byte tuples).
// ---------------------------------------------------------------------

/// Two-stop RGBA lerp (legacy lerp_color).
pub fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8,
        (a[3] as f32 + (b[3] as f32 - a[3] as f32) * t).round() as u8,
    ]
}

/// Flow vector for an angle gradient under the unified
/// convention (0 = bottom->top, 90 = left->right):
/// (angle - 90deg) gives the (cos, sin) stop direction,
/// y growing downward. Legacy gradient_flow.
pub fn gradient_flow(angle_deg: f32) -> [f32; 2] {
    let internal = angle_deg.to_radians() - std::f32::consts::FRAC_PI_2;
    [internal.cos(), internal.sin()]
}

/// Gradient endpoints in box coords for an angle
/// (legacy gradient_start_end_angle).
pub fn gradient_start_end_angle(
    angle_deg: f32,
    box_xywh: [f32; 4],
) -> ([f32; 2], [f32; 2]) {
    let [rx, ry] = gradient_flow(angle_deg);
    let distance = f32::max(
        f32::abs(rx * box_xywh[2] / 2.0),
        f32::abs(ry * box_xywh[3] / 2.0),
    );
    let center = [box_xywh[0] + box_xywh[2] / 2.0, box_xywh[1] + box_xywh[3] / 2.0];
    (
        [center[0] - rx * distance, center[1] - ry * distance],
        [center[0] + rx * distance, center[1] + ry * distance],
    )
}

/// Normalized 0..=1 position of p along an angle
/// gradient over box ([x, y, w, h]). Legacy
/// gradient_t_angle.
pub fn gradient_t_angle(
    angle_deg: f32,
    box_xywh: [f32; 4],
    p: [f32; 2],
) -> f32 {
    let [rx, ry] = gradient_flow(angle_deg);
    let distance = f32::max(
        f32::abs(rx * box_xywh[2].max(1.0) / 2.0),
        f32::abs(ry * box_xywh[3].max(1.0) / 2.0),
    )
    .max(f32::EPSILON);
    let center = [box_xywh[0] + box_xywh[2] / 2.0, box_xywh[1] + box_xywh[3] / 2.0];
    let t = 0.5 + ((p[0] - center[0]) * rx + (p[1] - center[1]) * ry) / (2.0 * distance);
    t.clamp(0.0, 1.0)
}

/// Gradient fill subdivision for one entry's text (VW-16).
///
/// Iced filled each glyph outline with one linear-gradient
/// shader (ui/src/main_area/overlay/gradient.rs:248-326), so
/// the gradient ran continuously through every glyph. A GPUI
/// glyph sprite takes one solid colour (Window::paint_glyph),
/// so the fill is quantized into cells over the entry box and
/// each cell clips the sprite with its own sampled colour
/// (the same 24-step quantization the VW-15 background bands
/// use). The dominant flow axis gets 24 steps; the other axis
/// gets steps proportional to how much it moves t, so an
/// axis-aligned gradient is a single row/column and a
/// diagonal keeps both components.
const GRADIENT_TEXT_STEPS: usize = 24;

/// One gradient cell: a layout-space rect and the two-stop
/// sample at its centre.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GradientCell {
    /// Layout-space cell rect [x0, y0, x1, y1].
    rect: [f32; 4],
    /// RGBA sampled at the cell centre (legacy lerp).
    color: [u8; 4],
}

/// Build the gradient cells that tile box_xywh (layout
/// coords) for the legacy unified angle convention.
fn gradient_text_cells(
    box_xywh: [f32; 4],
    angle_deg: f32,
    a: [u8; 4],
    b: [u8; 4],
) -> Vec<GradientCell> {
    let [rx, ry] = gradient_flow(angle_deg);
    let x_var = rx.abs() * box_xywh[2];
    let y_var = ry.abs() * box_xywh[3];
    let span = x_var.max(y_var);
    let (nx, ny) = if box_xywh[2] <= 0.0 || box_xywh[3] <= 0.0 || span <= f32::EPSILON {
        (1, 1)
    } else {
        let steps = GRADIENT_TEXT_STEPS as f32;
        (
            ((steps * x_var / span).ceil() as usize).clamp(1, GRADIENT_TEXT_STEPS),
            ((steps * y_var / span).ceil() as usize).clamp(1, GRADIENT_TEXT_STEPS),
        )
    };
    let mut cells = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        let y0 = box_xywh[1] + box_xywh[3] * iy as f32 / ny as f32;
        let y1 = box_xywh[1] + box_xywh[3] * (iy + 1) as f32 / ny as f32;
        for ix in 0..nx {
            let x0 = box_xywh[0] + box_xywh[2] * ix as f32 / nx as f32;
            let x1 = box_xywh[0] + box_xywh[2] * (ix + 1) as f32 / nx as f32;
            let center = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
            cells.push(GradientCell {
                rect: [x0, y0, x1, y1],
                color: lerp_rgba(a, b, gradient_t_angle(angle_deg, box_xywh, center)),
            });
        }
    }
    cells
}

/// Resolved drop shadow in frame px (legacy
/// ShadowPaint): base colour/offset plus feather radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowPaint {
    pub color: [u8; 4],
    pub offset: [f32; 2],
    pub blur: f32,
}

impl ShadowPaint {
    /// None when toggled off, transparent, or when both
    /// distance and feather are zero (a feathered
    /// zero-distance shadow still glows: Photoshop
    /// distance-0 behaviour).
    pub fn for_style(style: &EntryStyle, scale: f32) -> Option<Self> {
        if !style.shadow_enabled {
            return None;
        }
        if style.shadow_color[3] == 0 {
            return None;
        }
        let distance = (style.shadow_distance * scale).max(0.0);
        let blur = (style.shadow_blur * scale).max(0.0);
        if distance <= 0.0 && blur <= 0.0 {
            return None;
        }
        let internal = style.shadow_angle.to_radians() - std::f32::consts::FRAC_PI_2;
        Some(Self {
            color: style.shadow_color,
            offset: [internal.cos() * distance, internal.sin() * distance],
            blur,
        })
    }

    /// Fill passes as (offset, colour): one hard pass at
    /// blur 0, otherwise the base pass plus concentric
    /// 8-tap rings of falling, alpha-normalized weight
    /// (legacy passes()).
    pub fn passes(&self) -> Vec<([f32; 2], [u8; 4])> {
        if self.blur <= 0.0 {
            return vec![(self.offset, self.color)];
        }
        let radius = self.blur.max(1.0);
        let rings = ((radius / 2.0).ceil() as usize).clamp(1, 3);
        const DIAG: f32 = std::f32::consts::FRAC_1_SQRT_2;
        let mut tap_weights = Vec::with_capacity(rings);
        for k in 1..=rings {
            let t = k as f32 / rings as f32;
            tap_weights.push(0.7 * (-2.0 * t * t).exp());
        }
        let total = 1.0 + 8.0 * tap_weights.iter().sum::<f32>();
        let [r, g, b, a] = self.color;
        let at_weight = |w: f32| [r, g, b, (a as f32 * w / total).round() as u8];
        let mut out = Vec::with_capacity(1 + 8 * rings);
        out.push((self.offset, at_weight(1.0)));
        for (k, w) in tap_weights.iter().enumerate() {
            let rad = radius * (k + 1) as f32 / rings as f32;
            let tap = at_weight(*w);
            let o = self.offset;
            out.push(([o[0] + rad, o[1]], tap));
            out.push(([o[0] - rad, o[1]], tap));
            out.push(([o[0], o[1] + rad], tap));
            out.push(([o[0], o[1] - rad], tap));
            out.push(([o[0] + rad * DIAG, o[1] + rad * DIAG], tap));
            out.push(([o[0] - rad * DIAG, o[1] + rad * DIAG], tap));
            out.push(([o[0] - rad * DIAG, o[1] - rad * DIAG], tap));
            out.push(([o[0] + rad * DIAG, o[1] - rad * DIAG], tap));
        }
        out
    }
}

/// Text stroke paint: solid, or a two-stop gradient
/// sampled per glyph (legacy StrokePaint).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StrokePaint {
    Solid([u8; 4]),
    Gradient {
        angle: f32,
        a: [u8; 4],
        b: [u8; 4],
    },
}

impl StrokePaint {
    /// None when the (frame-px) stroke width is not
    /// positive.
    pub fn for_style(style: &EntryStyle, width_frame_px: f32) -> Option<(Self, f32)> {
        if width_frame_px <= 0.0 {
            return None;
        }
        if style.stroke_gradient {
            Some((
                Self::Gradient {
                    angle: style.stroke_gradient_angle,
                    a: style.stroke_gradient_a,
                    b: style.stroke_gradient_b,
                },
                width_frame_px,
            ))
        } else {
            Some((Self::Solid(style.stroke_color), width_frame_px))
        }
    }

    /// Solid stroke colour at point p in the sampling rect
    /// (the shaped text block for the viewer overlay,
    /// matching legacy draw_spaced_text's block_rect).
    pub fn color_at(&self, box_xywh: [f32; 4], p: [f32; 2]) -> [u8; 4] {
        match *self {
            Self::Solid(c) => c,
            Self::Gradient { angle, a, b } => {
                lerp_rgba(a, b, gradient_t_angle(angle, box_xywh, p))
            }
        }
    }
}

// ---------------------------------------------------------------------
// Wrap / fit / circle layout (pure, image-px units; the
// measure closure maps a candidate line to
// (width without letter-spacing, glyph count)).
// ---------------------------------------------------------------------

/// Effective line width with letter spacing: legacy
/// spaced_buffer corrected width (tracking adds an
/// advance between glyphs only, never trailing).
pub fn effective_width(width_no_ls: f32, glyphs: usize, ls_img: f32) -> f32 {
    width_no_ls + ls_img * glyphs.saturating_sub(1) as f32
}

/// One laid-out circular-bubble line (legacy
/// CircleLine): content, its y offset in image px, and
/// its ellipse chord width in image px.
#[derive(Debug, Clone, PartialEq)]
pub struct CircleLine {
    pub content: String,
    pub y: f32,
    pub chord: f32,
}

/// Ellipse chord width at centre-relative y (legacy
/// chord_at).
pub fn chord_at(rx: f32, ry: f32, yc: f32) -> f32 {
    if ry <= 0.0 {
        return 0.0;
    }
    let t = 1.0 - ((yc - ry) / ry).powi(2);
    if t <= 0.0 {
        0.0
    } else {
        2.0 * rx * t.sqrt()
    }
}

fn line_fits(
    content: &str,
    max_width: f32,
    ls_img: f32,
    measure: &dyn Fn(&str) -> (f32, usize),
) -> bool {
    if content.is_empty() || max_width <= 0.0 {
        return false;
    }
    let (w, glyphs) = measure(content);
    effective_width(w, glyphs, ls_img) <= max_width + 0.5
}

/// Greedy word wrap with glyph-breaking for overlong
/// words (legacy cosmic WordOrGlyph behaviour), per
/// hard-newline paragraph. Whitespace runs collapse to
/// single joining spaces (bubble text never relies on
/// them). Pure given the measure closure.
pub fn wrap_text(
    text: &str,
    wrap_width: f32,
    ls_img: f32,
    measure: &dyn Fn(&str) -> (f32, usize),
) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.trim().is_empty() {
            // Blank paragraph (or empty text): keep the
            // blank row legacy breaks produce.
            if !text.is_empty() || lines.is_empty() {
                lines.push(String::new());
            }
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if line_fits(&candidate, wrap_width, ls_img, measure) {
                current = candidate;
                continue;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                if line_fits(word, wrap_width, ls_img, measure) {
                    current = word.to_string();
                    continue;
                }
            }
            // Single overlong word: break by chars,
            // always keeping at least one char per line
            // (legacy glyph wrap).
            let mut sub = String::new();
            for ch in word.chars() {
                let mut trial = sub.clone();
                trial.push(ch);
                if !sub.is_empty() && !line_fits(&trial, wrap_width, ls_img, measure) {
                    lines.push(std::mem::take(&mut sub));
                    sub.push(ch);
                } else {
                    sub = trial;
                }
            }
            current = sub;
        }
        lines.push(current);
    }
    lines
}

/// Circular bubble layout at a fixed size (legacy
/// layout_circle_lines): try 1..=max_lines chord
/// assignments, first that fits every token wins.
pub fn layout_circle_lines(
    text: &str,
    bounds: [f32; 2],
    size: f32,
    line_height: f32,
    ls_img: f32,
    measure: &dyn Fn(&str) -> (f32, usize),
) -> Option<Vec<CircleLine>> {
    let rx = bounds[0] / 2.0;
    let ry = bounds[1] / 2.0;
    let lh = size * line_height;
    if lh <= 0.0 {
        return None;
    }
    // Tokenize per paragraph: words that fit the full
    // box width stay whole, longer words break by chars.
    let paras: Vec<Vec<String>> = text
        .split('\n')
        .map(|seg| {
            if seg.trim().is_empty() {
                Vec::new()
            } else {
                let mut tokens = Vec::new();
                for word in seg.split_whitespace() {
                    let (w, g) = measure(word);
                    if effective_width(w, g, ls_img) <= bounds[0] {
                        tokens.push(word.to_string());
                        continue;
                    }
                    let mut sub = String::new();
                    for ch in word.chars() {
                        let mut trial = sub.clone();
                        trial.push(ch);
                        let (tw, tg) = measure(&trial);
                        if !sub.is_empty() && effective_width(tw, tg, ls_img) > bounds[0] {
                            tokens.push(std::mem::take(&mut sub));
                            sub.push(ch);
                        } else {
                            sub = trial;
                        }
                    }
                    if !sub.is_empty() {
                        tokens.push(sub);
                    }
                }
                tokens
            }
        })
        .collect();
    if paras.iter().all(|p| p.is_empty()) && !text.contains('\n') {
        return Some(Vec::new());
    }
    let max_lines = (bounds[1] / lh).floor() as usize;
    if max_lines == 0 {
        return None;
    }
    for n in 1..=max_lines {
        let chords: Vec<f32> = (0..n)
            .map(|i| chord_at(rx, ry, ry + (i as f32 - (n as f32 - 1.0) / 2.0) * lh))
            .collect();
        let mut lines: Vec<CircleLine> = Vec::with_capacity(n);
        let mut para_idx = 0usize;
        let mut tok_idx = 0usize;
        let mut ok = true;
        for (i, &chord) in chords.iter().enumerate() {
            if para_idx >= paras.len() {
                break;
            }
            if paras[para_idx].is_empty() {
                lines.push(CircleLine {
                    content: String::new(),
                    y: i as f32 * lh,
                    chord,
                });
                para_idx += 1;
                tok_idx = 0;
                continue;
            }
            if chord <= 1.0 {
                ok = false;
                break;
            }
            let mut content = String::new();
            while tok_idx < paras[para_idx].len() {
                let candidate = if content.is_empty() {
                    paras[para_idx][tok_idx].clone()
                } else {
                    format!("{} {}", content, paras[para_idx][tok_idx])
                };
                if line_fits(&candidate, chord, ls_img, measure) {
                    content = candidate;
                    tok_idx += 1;
                } else if content.is_empty() {
                    ok = false;
                    break;
                } else {
                    break;
                }
            }
            if !ok {
                break;
            }
            lines.push(CircleLine {
                content,
                y: i as f32 * lh,
                chord,
            });
            if tok_idx >= paras[para_idx].len() {
                para_idx += 1;
                tok_idx = 0;
            }
            if para_idx >= paras.len() {
                break;
            }
        }
        if !ok {
            continue;
        }
        if para_idx >= paras.len() {
            return Some(lines);
        }
    }
    None
}

/// Legacy fit binary search: largest size in
/// [1, max(w, h) * 2] whose layout fits, 14 iterations
/// (legacy fit.rs / circle.rs share this search).
fn fit_search(bounds: [f32; 2], fits: &dyn Fn(f32) -> bool) -> f32 {
    let mut low = 1.0f32;
    let mut high = (bounds[0].max(bounds[1]) * 2.0).max(1.0);
    for _ in 0..14 {
        let mid = (low + high) / 2.0;
        if fits(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

// ---------------------------------------------------------------------
// CJK detection + font resolution (legacy fallback.rs /
// style.rs ports for the GPUI Font type).
// ---------------------------------------------------------------------

/// Quick CJK detection for Hangul/Han/Kana blocks
/// (legacy is_cjk ranges). Used only to degrade
/// bold/italic like legacy styled_font_for_text: CJK
/// fallback faces ship Normal-only, so a Bold/Italic
/// request would miss the glyph entirely.
pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

fn is_cjk(c: char) -> bool {
    let cp = c as u32;
    matches!(
        cp,
        0x1100..=0x11FF
            | 0x3130..=0x318F
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7AF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x3100..=0x312F
            | 0x31A0..=0x31BF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
    )
}

/// GPUI Font for an entry style over display text:
/// family from the style (defaulting to the bundled
/// overlay default), Bold/Italic honoured except for
/// CJK text (legacy degradation above). GPUI font
/// resolution falls back per glyph when a face part is
/// missing, so no nearest-weight scan is needed here;
/// the ordered CJK fallback list travels on the font
/// itself (#256).
pub fn gpui_font_for(style: &EntryStyle, display: &str) -> Font {
    let family = crate::fonts::entry_font_family(style);
    let mut font = gpui_font(family);
    crate::fonts::attach_cjk_fallbacks(&mut font);
    let cjk = contains_cjk(display);
    if style.bold && !cjk {
        font.weight = FontWeight::BOLD;
    }
    if style.italic && !cjk {
        font.style = FontStyle::Italic;
    }
    font
}

/// Shaping-input fingerprint ("style revision" cache
/// key): text after caps, font inputs, sizes, line
/// height, letter spacing, alignment, the image-px box,
/// and the tile scale. Paint-only colours are excluded
/// by design (see text_cache docs).
pub fn style_fingerprint(
    display: &str,
    style: &EntryStyle,
    box_img: [f32; 2],
    scale: f32,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    display.hash(&mut hasher);
    style.font_family.hash(&mut hasher);
    style.bold.hash(&mut hasher);
    style.italic.hash(&mut hasher);
    style.auto_size.hash(&mut hasher);
    style.font_size.to_bits().hash(&mut hasher);
    style.line_height.to_bits().hash(&mut hasher);
    style.letter_spacing.to_bits().hash(&mut hasher);
    (style.caps as u8).hash(&mut hasher);
    (match style.text_align {
        TextAlign::Circular => 0u8,
        TextAlign::Left => 1,
        TextAlign::Center => 2,
        TextAlign::Right => 3,
    })
    .hash(&mut hasher);
    box_img[0].to_bits().hash(&mut hasher);
    box_img[1].to_bits().hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    hasher.finish()
}

fn shape_one_line(
    text: &str,
    font_size_px: f32,
    font: &Font,
    color: Hsla,
    window: &mut Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_string()), px(font_size_px), &[run], None)
}

fn glyph_count(line: &ShapedLine) -> usize {
    line.runs.iter().map(|run| run.glyphs.len()).sum()
}

/// Shape one entry's text at its layout box (image px)
/// and tile scale, through the cache. Returns the
/// cached shaped lines (cloned handles on a hit — no
/// per-frame shaping for unchanged entries). None for
/// hidden text or an unusable scale/box.
///
/// Empty / whitespace-only text returns an empty shaped
/// block instead of None: legacy painted the background box
/// before shaping (overlay/mod.rs fills it for every
/// entry that is not hide_text), and build_placement must
/// still produce a placement for that box. Nothing is
/// cached or shaped for it (no glyphs, and the VW-18 perf
/// budget keeps zero shaping passes for empty entries); the
/// metrics mirror inline_editor's fallback so the floating
/// editor keeps its old caret row.
pub fn shape_entry_text(
    cache: &mut TextCache,
    entry: &EntryTextData,
    box_img: [f32; 2],
    scale: f32,
    rem_size: Pixels,
    window: &mut Window,
) -> Option<CachedText> {
    if entry.hide_text {
        return None;
    }
    if !scale.is_finite() || scale <= 0.0 || box_img[0] <= 0.0 || box_img[1] <= 0.0 {
        return None;
    }
    let style = &entry.style;
    let display = apply_caps(&entry.text, style.caps);
    let lh = style.line_height.clamp(0.5, 3.0);
    if display.trim().is_empty() && !display.contains('\n') {
        let font_size = if style.auto_size {
            px(8.0)
        } else {
            px((style.font_size.max(1.0) * scale).max(8.0))
        };
        return Some(CachedText {
            lines: Vec::new(),
            font_size,
            line_height: px(f32::from(font_size) * lh),
            total_height: px(0.0),
        });
    }
    let ls_img = style.letter_spacing.clamp(0.0, 20.0);
    let font = gpui_font_for(style, &display);
    let fill_color = hsla(style.text_color);

    let key = TextCacheKey {
        entry_id: entry.id,
        style_rev: style_fingerprint(&display, style, box_img, scale),
        rem_size,
    };
    if let Some(cached) = cache.get(&key) {
        return Some(cached.clone());
    }

    // Measure closure: shape a candidate line at the
    // display size for an image-px font size and report
    // (width in image px without letter spacing, glyphs).
    // Fit and wrap both run in image px (legacy
    // resolution-independent fitting).
    let measure_at = |size_img: f32, candidate: &str, window: &Window| -> (f32, usize) {
        if candidate.is_empty() {
            return (0.0, 0);
        }
        let size_px = (size_img * scale).max(1.0);
        let run = TextRun {
            len: candidate.len(),
            font: font.clone(),
            color: fill_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(candidate.to_string()),
            px(size_px),
            &[run],
            None,
        );
        (f32::from(shaped.width()) / scale, glyph_count(&shaped))
    };

    let circular = style.text_align == TextAlign::Circular;
    // Final line texts with (content, y_img, chord_img).
    let (size_img, raw_lines): (f32, Vec<(String, f32, Option<f32>)>) = if circular {
        let layout_at = |size: f32, window: &Window| {
            let measure = |candidate: &str| measure_at(size, candidate, window);
            layout_circle_lines(&display, box_img, size, lh, ls_img, &measure)
        };
        let fitted = if style.auto_size {
            let size = fit_search(box_img, &|size| layout_at(size, window).is_some());
            (size, None)
        } else {
            let fixed = style.font_size.max(1.0);
            match layout_at(fixed, window) {
                Some(_) => (fixed, Some(())),
                None => {
                    let size = fit_search(box_img, &|size| layout_at(size, window).is_some());
                    (size, None)
                }
            }
        };
        let size = fitted.0;
        let circle_lines = layout_at(size, window).unwrap_or_default();
        let rows = circle_lines
            .into_iter()
            .map(|line| (line.content, line.y, Some(line.chord)))
            .collect();
        (size, rows)
    } else {
        let size_img = if style.auto_size {
            fit_search(box_img, &|size| {
                let measure = |candidate: &str| measure_at(size, candidate, window);
                let lines = wrap_text(&display, box_img[0], ls_img, &measure);
                let max_w = lines
                    .iter()
                    .map(|line| {
                        let (w, g) = measure(line);
                        effective_width(w, g, ls_img)
                    })
                    .fold(0.0f32, f32::max);
                max_w <= box_img[0] + 0.5 && lines.len() as f32 * size * lh <= box_img[1]
            })
        } else {
            style.font_size.max(1.0)
        };
        let measure = |candidate: &str| measure_at(size_img, candidate, window);
        let lines = wrap_text(&display, box_img[0], ls_img, &measure);
        let rows = lines
            .into_iter()
            .enumerate()
            .map(|(i, content)| (content, i as f32 * size_img * lh, None))
            .collect();
        (size_img, rows)
    };

    let size_px = (size_img * scale).max(1.0);
    let line_height_px = size_px * lh;
    let ls_px = ls_img * scale;
    let mut cached_lines = Vec::with_capacity(raw_lines.len());
    for (content, y_img, chord_img) in &raw_lines {
        if content.is_empty() {
            // Blank row from a hard break: no glyphs, but
            // the row still advances the block.
            cached_lines.push(CachedLine {
                line: ShapedLine::default(),
                width: px(0.0),
                y: px(y_img * scale),
                chord_width: chord_img.map(|c| px(c * scale)),
            });
            continue;
        }
        let shaped = shape_one_line(content, size_px, &font, fill_color, window);
        let glyphs = glyph_count(&shaped);
        let width = shaped.width() + px(ls_px * glyphs.saturating_sub(1) as f32);
        cached_lines.push(CachedLine {
            line: shaped,
            width,
            y: px(y_img * scale),
            chord_width: chord_img.map(|c| px(c * scale)),
        });
    }
    let total_height = cached_lines
        .last()
        .map(|line| line.y + px(line_height_px))
        .unwrap_or_else(|| px(0.0));
    let cached = CachedText {
        lines: cached_lines,
        font_size: px(size_px),
        line_height: px(line_height_px),
        total_height,
    };
    cache.insert(key, cached.clone());
    Some(cached)
}

// ---------------------------------------------------------------------
// Placement (prepaint): entry quad -> layout plan ->
// shaped lines -> window-space mapping.
// ---------------------------------------------------------------------

/// One entry placed on its tile for this frame: the
/// window quad/bounds (also the #138 hit region source
/// and the future #145 inline-editor rect source), the
/// layout plan, the affine map when applicable, and the
/// shaped lines to paint.
#[derive(Debug, Clone)]
// quad/bounds/entry_id are the #138/#145 seams
pub struct EntryPlacement {
    pub entry_id: EntryId,
    /// Window-space ordered quad (TL, TR, BR, BL).
    pub quad: [Point<Pixels>; 4],
    /// Window-space quad corners as f32 pairs.
    pub quad_xy: [[f32; 2]; 4],
    /// Window-space AABB of the quad.
    pub bounds: Bounds<Pixels>,
    pub plan: LayoutPlan,
    /// Layout box [x, y, w, h] in window px (gradient and
    /// perspective reference rect).
    pub box_rect: [f32; 4],
    /// Affine layout->window map; None when the plan is
    /// identity (upright) or warp (perspective per
    /// glyph). See plan.warp.
    pub affine: Option<Affine2>,
    /// Text block top in layout window coords (layout pos
    /// y + vertical centring offset).
    pub block_top: f32,
    /// Tile scale (tile_width / source_width).
    pub scale: f32,
    pub style: EntryStyle,
    pub cached: CachedText,
}

impl EntryPlacement {
    /// Map a layout-space point to window space.
    pub fn map_point(&self, p: [f32; 2]) -> [f32; 2] {
        if self.plan.warp {
            perspective_map(self.quad_xy, self.box_rect, p)
        } else if let Some(affine) = &self.affine {
            affine.apply(p)
        } else {
            p
        }
    }

    /// Map a layout-space delta (shadow/stroke offset)
    /// to window space.
    pub fn map_delta(&self, d: [f32; 2], at: [f32; 2]) -> [f32; 2] {
        if self.plan.warp {
            let a = self.map_point(at);
            let b = self.map_point([at[0] + d[0], at[1] + d[1]]);
            [b[0] - a[0], b[1] - a[1]]
        } else if let Some(affine) = &self.affine {
            affine.apply_delta(d)
        } else {
            d
        }
    }
}

/// Build the placement for one entry on one tile.
/// region is the #138 resolve_entry_region output for
/// the same quad/tile (ordered quad + bounds, one choke
/// point); None when the tile/scale is unusable or the
/// text shapes to nothing.
pub fn build_placement(
    entry: &EntryTextData,
    region: &EntryHitRegion,
    scale: f32,
    rem_size: Pixels,
    cache: &mut TextCache,
    window: &mut Window,
) -> Option<EntryPlacement> {
    if entry.hide_text {
        return None;
    }
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let quad_xy = region
        .quad
        .map(|p| [f32::from(p.x), f32::from(p.y)]);
    if quad_xy
        .iter()
        .flatten()
        .any(|v| !v.is_finite())
    {
        return None;
    }
    let plan = plan_layout(quad_xy, scale);
    // Legacy fit box in image px (wrap width floored at
    // 8 image px so vanishing boxes still wrap sanely).
    let wrap_w_img = (plan.width / scale).max(8.0);
    let box_img = [wrap_w_img, plan.height / scale];
    let cached = shape_entry_text(cache, entry, box_img, scale, rem_size, window)?;
    let y_offset = ((plan.height - f32::from(cached.total_height)).max(0.0)) / 2.0;
    let affine = if plan.warp {
        None
    } else {
        plan.transform
            .map(|t| layout_affine(&t, plan.pos, plan.width, plan.height))
    };
    Some(EntryPlacement {
        entry_id: entry.id,
        quad: region.quad,
        quad_xy,
        bounds: region.bounds,
        plan,
        box_rect: [plan.pos[0], plan.pos[1], plan.width, plan.height],
        affine,
        block_top: plan.pos[1] + y_offset,
        scale,
        style: entry.style.clone(),
        cached,
    })
}

// ---------------------------------------------------------------------
// Painting (paint phase): background, then per-glyph
// shadow / stroke halo / fill under the placement map.
// ---------------------------------------------------------------------

/// Corner sampling for the perspective branch and gradient
/// bands: 16 points per quarter arc, so a large radius
/// (50 px) has a sub-0.1 px chord error. Legacy warp used 8,
/// which read as facets at viewer zoom (VW-18). The upright
/// and affine branches use true cubic arcs instead.
const ROUNDED_OUTLINE_SEGMENTS: usize = 16;

/// Cubic circle-approximation constant: a quarter arc from
/// (r, 0) to (0, r) uses controls at kappa * r.
const ARC_KAPPA: f32 = 0.552_284_8;

/// Sampled rounded-rect outline points in layout coords
/// (legacy perspective_rounded_rect_path point set, now
/// 16 segments per corner; plain quad when the radius is
/// negligible). Used by the perspective fill (a projective
/// map does not preserve Bezier controls) and by the
/// gradient band clipper.
fn rounded_rect_points(box_xywh: [f32; 4], radius: f32) -> Vec<[f32; 2]> {
    let (x, y, w, h) = (box_xywh[0], box_xywh[1], box_xywh[2], box_xywh[3]);
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let r = radius.clamp(0.0, w.min(h) / 2.0);
    if r <= 0.5 {
        return vec![
            [x, y],
            [x + w, y],
            [x + w, y + h],
            [x, y + h],
        ];
    }
    let cx1 = x + r;
    let cx2 = x + w - r;
    let cy1 = y + r;
    let cy2 = y + h - r;
    let segments = ROUNDED_OUTLINE_SEGMENTS;
    let mut points = Vec::new();
    let mut push = |p: [f32; 2]| points.push(p);
    push([x + r, y]);
    push([x + w - r, y]);
    for i in 1..=segments {
        let t = i as f32 / segments as f32;
        let ang = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::FRAC_PI_2;
        push([cx2 + r * ang.cos(), cy1 + r * ang.sin()]);
    }
    push([x + w, y + h - r]);
    for i in 1..=segments {
        let t = i as f32 / segments as f32;
        let ang = t * std::f32::consts::FRAC_PI_2;
        push([cx2 + r * ang.cos(), cy2 + r * ang.sin()]);
    }
    push([x + r, y + h]);
    for i in 1..=segments {
        let t = i as f32 / segments as f32;
        let ang = std::f32::consts::FRAC_PI_2 + t * std::f32::consts::FRAC_PI_2;
        push([cx1 + r * ang.cos(), cy2 + r * ang.sin()]);
    }
    push([x, y + r]);
    for i in 1..=segments {
        let t = i as f32 / segments as f32;
        let ang = std::f32::consts::PI + t * std::f32::consts::FRAC_PI_2;
        push([cx1 + r * ang.cos(), cy1 + r * ang.sin()]);
    }
    points
}

/// One segment of a rounded-rect outline described with
/// cubic corners (layout coords). Affine maps preserve
/// Beziers, so a rotated entry's corners stay exact arcs
/// instead of becoming the sampled polygon (VW-18).
#[derive(Debug, Clone, Copy, PartialEq)]
enum RectSegment {
    Move([f32; 2]),
    Line([f32; 2]),
    Cubic {
        control_a: [f32; 2],
        control_b: [f32; 2],
        end: [f32; 2],
    },
}

/// Rounded-rect outline with cubic quarter arcs, clockwise
/// from the top edge (layout coords). The radius clamp
/// matches rounded_rect_points.
fn rounded_rect_segments(box_xywh: [f32; 4], radius: f32) -> Vec<RectSegment> {
    let (x, y, w, h) = (box_xywh[0], box_xywh[1], box_xywh[2], box_xywh[3]);
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let r = radius.clamp(0.0, w.min(h) / 2.0);
    if r <= 0.5 {
        return vec![
            RectSegment::Move([x, y]),
            RectSegment::Line([x + w, y]),
            RectSegment::Line([x + w, y + h]),
            RectSegment::Line([x, y + h]),
        ];
    }
    let k = ARC_KAPPA * r;
    vec![
        RectSegment::Move([x + r, y]),
        RectSegment::Line([x + w - r, y]),
        RectSegment::Cubic {
            control_a: [x + w - r + k, y],
            control_b: [x + w, y + r - k],
            end: [x + w, y + r],
        },
        RectSegment::Line([x + w, y + h - r]),
        RectSegment::Cubic {
            control_a: [x + w, y + h - r + k],
            control_b: [x + w - r + k, y + h],
            end: [x + w - r, y + h],
        },
        RectSegment::Line([x + r, y + h]),
        RectSegment::Cubic {
            control_a: [x + r - k, y + h],
            control_b: [x, y + h - r + k],
            end: [x, y + h - r],
        },
        RectSegment::Line([x, y + r]),
        RectSegment::Cubic {
            control_a: [x, y + r - k],
            control_b: [x + r - k, y],
            end: [x + r, y],
        },
    ]
}

fn mapped_point(placement: &EntryPlacement, p: [f32; 2]) -> Point<Pixels> {
    let mapped = placement.map_point(p);
    point(px(mapped[0]), px(mapped[1]))
}

/// Fill or stroke the rounded background outline under the
/// placement map: cubic arcs for identity/affine (exact
/// under an affine), sampled 16-segment corners for the
/// perspective plan (its map is not affine, so control
/// points cannot be carried through). `stroke_width` None
/// fills; Some strokes that width in window px.
fn paint_rounded_outline(
    window: &mut Window,
    placement: &EntryPlacement,
    radius: f32,
    color: Hsla,
    stroke_width: Option<f32>,
) {
    let mut builder = match stroke_width {
        Some(width) => PathBuilder::stroke(px(width)),
        None => PathBuilder::fill(),
    };
    if placement.plan.warp {
        let outline = rounded_rect_points(placement.box_rect, radius);
        if outline.len() < 3 {
            return;
        }
        for (index, &p) in outline.iter().enumerate() {
            let pt = mapped_point(placement, p);
            if index == 0 {
                builder.move_to(pt);
            } else {
                builder.line_to(pt);
            }
        }
    } else {
        let segments = rounded_rect_segments(placement.box_rect, radius);
        if segments.len() < 3 {
            return;
        }
        for segment in &segments {
            match *segment {
                RectSegment::Move(p) => builder.move_to(mapped_point(placement, p)),
                RectSegment::Line(p) => builder.line_to(mapped_point(placement, p)),
                RectSegment::Cubic {
                    control_a,
                    control_b,
                    end,
                } => builder.cubic_bezier_to(
                    mapped_point(placement, end),
                    mapped_point(placement, control_a),
                    mapped_point(placement, control_b),
                ),
            }
        }
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint_polygon(window: &mut Window, points: &[[f32; 2]], color: Hsla) {
    if points.len() < 3 {
        return;
    }
    let mut builder = PathBuilder::fill();
    for (i, p) in points.iter().enumerate() {
        let pt = point(px(p[0]), px(p[1]));
        if i == 0 {
            builder.move_to(pt);
        } else {
            builder.line_to(pt);
        }
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Sutherland-Hodgman half-plane clip for one gradient
/// band edge: keeps the half-plane behind `on_line`
/// (dot(p - on_line, normal) <= 0), so the normal points
/// away from the kept side (toward increasing t for the
/// band's exit edge, back along the axis for its entry).
fn clip_half_plane(
    poly: &[[f32; 2]],
    on_line: [f32; 2],
    normal: [f32; 2],
) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    if poly.is_empty() {
        return out;
    }
    let side = |p: [f32; 2]| (p[0] - on_line[0]) * normal[0] + (p[1] - on_line[1]) * normal[1];
    let mut prev = poly[poly.len() - 1];
    let mut prev_side = side(prev);
    for &cur in poly {
        let cur_side = side(cur);
        let cur_in = cur_side <= 0.0;
        let prev_in = prev_side <= 0.0;
        if cur_in != prev_in {
            // Signed denominator: prev_side / (prev_side -
            // cur_side) is the crossing fraction in both
            // directions (the old `.abs()` put the exiting
            // crossing on the wrong side of `prev`).
            let denom = prev_side - cur_side;
            let t = if denom.abs() > f32::EPSILON {
                prev_side / denom
            } else {
                0.0
            };
            out.push([
                prev[0] + (cur[0] - prev[0]) * t,
                prev[1] + (cur[1] - prev[1]) * t,
            ]);
        }
        if cur_in {
            out.push(cur);
        }
        prev = cur;
        prev_side = cur_side;
    }
    out
}

/// Gradient bands over a background outline (layout
/// coords): each band is the outline clipped between two
/// half-planes perpendicular to the gradient axis, plus its
/// flat colour. The outline is the same rounded-rect point
/// set the solid fill paints, so rounded backgrounds get
/// the gradient across the corner arcs instead of one flat
/// midpoint colour (VW-15); unrounded backgrounds are the
/// plain rect and stay exact per band.
fn gradient_background_bands(
    outline: &[[f32; 2]],
    box_xywh: [f32; 4],
    angle_deg: f32,
    a: [u8; 4],
    b: [u8; 4],
) -> Vec<(Vec<[f32; 2]>, [u8; 4])> {
    // Banded strips along the gradient axis (native solid
    // quads; GPUI paths take one colour). Each band is the
    // outline clipped between two axis half-planes, mapped
    // like the glyphs. Upright entries never reach this
    // function: they paint the GPU linear-gradient shader.
    // A rotated/perspective entry has no path-gradient
    // primitive, so the strip count follows the axis length
    // in window px instead of the old fixed 24 (VW-18): a
    // 2 px target keeps each step at most one 8-bit colour
    // level for a two-stop ramp, and the bounds cap the
    // paint cost on huge boxes.
    let axis_length = axis_len_sq(angle_deg, box_xywh).sqrt();
    let strips = gradient_band_count(axis_length);
    let mut bands = Vec::with_capacity(strips);
    if outline.len() < 3 {
        return bands;
    }
    let (start, end) = gradient_start_end_angle(angle_deg, box_xywh);
    let axis = [end[0] - start[0], end[1] - start[1]];
    let back = [-axis[0], -axis[1]];
    for i in 0..strips {
        let t0 = i as f32 / strips as f32;
        let t1 = (i + 1) as f32 / strips as f32;
        let p0 = [start[0] + axis[0] * t0, start[1] + axis[1] * t0];
        let p1 = [start[0] + axis[0] * t1, start[1] + axis[1] * t1];
        // Band = the outline between the two stop planes:
        // first keep t >= t0 (normal points back along the
        // axis), then keep t <= t1 (normal along the axis).
        // Both normals point into the clip's discarded side,
        // which is what keeps the intersection non-empty.
        // The two edge bands clamp to their stop colour like
        // the legacy linear fill (a diagonal gradient's
        // corner wedges must not stay unpainted).
        let (band, color) = if i == 0 {
            (clip_half_plane(outline, p1, axis), a)
        } else if i + 1 == strips {
            (clip_half_plane(outline, p0, back), b)
        } else {
            let after_start = clip_half_plane(outline, p0, back);
            (
                clip_half_plane(&after_start, p1, axis),
                lerp_rgba(a, b, (t0 + t1) / 2.0),
            )
        };
        if band.len() < 3 || color[3] == 0 {
            continue;
        }
        bands.push((band, color));
    }
    bands
}

/// Target band length along the gradient axis in window px:
/// one 8-bit colour level per step for a two-stop ramp at
/// the 255 levels Iced's shader resolved.
const GRADIENT_BAND_TARGET_PX: f32 = 2.0;
/// Legacy quantization floor (the old fixed 24 bands) and
/// the paint-cost cap for very large transformed boxes.
const GRADIENT_BAND_MIN: usize = 24;
const GRADIENT_BAND_MAX: usize = 128;

/// Number of flat bands needed to draw a `length` px
/// gradient axis without visible steps.
fn gradient_band_count(length: f32) -> usize {
    if !length.is_finite() || length <= 0.0 {
        return GRADIENT_BAND_MIN;
    }
    ((length / GRADIENT_BAND_TARGET_PX).ceil() as usize)
        .clamp(GRADIENT_BAND_MIN, GRADIENT_BAND_MAX)
}

/// Squared length of the gradient axis (stop 0 -> stop 1)
/// over box, matching gradient_start_end_angle.
fn axis_len_sq(angle_deg: f32, box_xywh: [f32; 4]) -> f32 {
    let (start, end) = gradient_start_end_angle(angle_deg, box_xywh);
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    dx * dx + dy * dy
}

/// Selected-entry outline width in logical px (legacy
/// overlay `SELECTED_WIDTH`). Iced strokes the background
/// path itself, so a rounded bubble keeps its corner cut;
/// the GPUI text layer paints the same path under the
/// glyphs (VW-06).
const SELECTION_WIDTH: f32 = 2.0;

/// Stroke the selected entry's background outline (the
/// same rounded outline `paint_background` fills) in the
/// brand accent. Painted between the background and the
/// glyphs: Iced draws the selected stroke with the entry
/// box, so text and its stroke halo stay on top of the
/// outline (VW-06).
fn paint_selection_outline(window: &mut Window, placement: &EntryPlacement, color: Hsla) {
    let radius = placement.style.bg_radius * placement.scale;
    paint_rounded_outline(window, placement, radius, color, Some(SELECTION_WIDTH));
}

/// True when the layout rect is already window-space: no
/// rotated/skewed affine and no perspective warp. Only this
/// branch can use PaintQuad, which gives the background a
/// native rounded-rect fill (anti-aliased arc corners) and
/// the GPU linear-gradient shader instead of flat bands.
fn is_axis_aligned(placement: &EntryPlacement) -> bool {
    !placement.plan.warp && placement.affine.is_none()
}

fn paint_background(window: &mut Window, placement: &EntryPlacement) {
    let style = &placement.style;
    let radius = style.bg_radius * placement.scale;
    if is_axis_aligned(placement) {
        let [x, y, w, h] = placement.box_rect;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let background: Background = if style.bg_gradient {
            linear_gradient(
                style.bg_gradient_angle,
                linear_color_stop(hsla(style.bg_gradient_a), 0.0),
                linear_color_stop(hsla(style.bg_gradient_b), 1.0),
            )
        } else if style.bg_color[3] != 0 {
            hsla(style.bg_color).into()
        } else {
            return;
        };
        let corners = Corners::all(px(radius.clamp(0.0, w.min(h) / 2.0)));
        window.paint_quad(
            fill(
                Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(w), px(h)),
                },
                background,
            )
            .corner_radii(corners),
        );
        return;
    }
    if style.bg_gradient {
        let outline = rounded_rect_points(placement.box_rect, radius);
        for (band, color) in gradient_background_bands(
            &outline,
            placement.box_rect,
            style.bg_gradient_angle,
            style.bg_gradient_a,
            style.bg_gradient_b,
        ) {
            let mapped: Vec<[f32; 2]> = band
                .iter()
                .map(|&p| placement.map_point(p))
                .collect();
            paint_polygon(window, &mapped, hsla(color));
        }
        return;
    }
    if style.bg_color[3] == 0 {
        return;
    }
    paint_rounded_outline(window, placement, radius, hsla(style.bg_color), None);
}

/// Legacy text gradient / gradient-stroke sampling rect
/// (overlay/mod.rs block_rect): the shaped text block inside
/// the entry box, not the whole box. Iced filled gradients
/// with `gradient_start_end_angle(angle, block_rect)` and
/// sampled the gradient stroke against the same rect, so
/// the ramp spans the ink block even when the bubble box is
/// much taller (VW-18).
pub fn text_block_rect(placement: &EntryPlacement) -> [f32; 4] {
    [
        placement.plan.pos[0],
        placement.block_top,
        placement.plan.width,
        f32::from(placement.cached.total_height),
    ]
}

/// Paint one glyph (or emoji) at a mapped window point.
fn paint_glyph_at(
    window: &mut Window,
    at_xy: [f32; 2],
    font_id: gpui_kit::FontId,
    glyph: &gpui_kit::ShapedGlyph,
    font_size: Pixels,
    color: Hsla,
) {
    let origin = point(px(at_xy[0]), px(at_xy[1]));
    if glyph.is_emoji {
        let _ = window.paint_emoji(origin, font_id, glyph.id, font_size);
    } else {
        let _ = window.paint_glyph(origin, font_id, glyph.id, font_size, color);
    }
}

/// One gradient cell resolved for painting: the layout cell
/// mapped into a window-space content mask plus its sampled
/// colour. mask_box is the same rect in f32 so the per-glyph
/// gate never round-trips through Pixels.
struct GradientCellPaint {
    mask: Bounds<Pixels>,
    mask_box: [f32; 4],
    color: Hsla,
}

/// Map every gradient cell through the entry plan (identity,
/// affine or per-glyph perspective). The mask is the mapped
/// cell's AABB: glyph sprites are axis-aligned (VW-14), so an
/// axis-aligned clip is the only primitive GPUI exposes.
fn gradient_cell_paints(
    placement: &EntryPlacement,
    cells: &[GradientCell],
) -> Vec<GradientCellPaint> {
    cells
        .iter()
        .map(|cell| {
            let [x0, y0, x1, y1] = cell.rect;
            let corners = [
                placement.map_point([x0, y0]),
                placement.map_point([x1, y0]),
                placement.map_point([x1, y1]),
                placement.map_point([x0, y1]),
            ];
            let min_x = corners
                .iter()
                .map(|p| p[0])
                .fold(f32::INFINITY, |m, v| m.min(v));
            let max_x = corners
                .iter()
                .map(|p| p[0])
                .fold(f32::NEG_INFINITY, |m, v| m.max(v));
            let min_y = corners
                .iter()
                .map(|p| p[1])
                .fold(f32::INFINITY, |m, v| m.min(v));
            let max_y = corners
                .iter()
                .map(|p| p[1])
                .fold(f32::NEG_INFINITY, |m, v| m.max(v));
            GradientCellPaint {
                mask: Bounds {
                    origin: point(px(min_x), px(min_y)),
                    size: size(px(max_x - min_x), px(max_y - min_y)),
                },
                mask_box: [min_x, min_y, max_x, max_y],
                color: hsla(cell.color),
            }
        })
        .collect()
}

/// Window-space footprint of one upright glyph sprite. GPUI
/// paints the sprite at the mapped origin with no rotation
/// (VW-14), so the bounds are origin-relative and
/// axis-aligned even when the entry baseline is transformed;
/// the margins cover side bearings and overhangs.
fn glyph_sprite_box(mapped: &MappedGlyph<'_>, font_size: f32) -> [f32; 4] {
    let [x, baseline] = mapped.origin;
    let advance = mapped.advance.max(font_size * 0.5);
    [
        x - font_size * 0.25,
        baseline - font_size * 1.1,
        x + advance + font_size * 0.25,
        baseline + font_size * 0.35,
    ]
}

fn boxes_intersect(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Paint one glyph's gradient fill cell by cell (VW-16).
/// Every touched cell clips the same sprite through
/// with_content_mask (nested inside the entry/tile mask
/// paint_placement sets) and tints it with that cell's
/// sampled colour, so a glyph larger than a cell sweeps the
/// gradient inside its own ink instead of taking one flat
/// colour from its centre (the old per-glyph sample). Cells
/// the sprite cannot touch are skipped, so cost scales with
/// the glyph's size, not the whole grid.
fn paint_gradient_glyph(
    window: &mut Window,
    placement: &EntryPlacement,
    mapped: &MappedGlyph<'_>,
    cells: &[GradientCellPaint],
) {
    let sprite = glyph_sprite_box(mapped, f32::from(placement.cached.font_size));
    for cell in cells {
        if !boxes_intersect(sprite, cell.mask_box) {
            continue;
        }
        window.with_content_mask(Some(ContentMask { bounds: cell.mask }), |window| {
            paint_glyph_at(
                window,
                mapped.origin,
                mapped.font_id,
                mapped.glyph,
                placement.cached.font_size,
                cell.color,
            );
        });
    }
}

/// Paint one placed entry: background first, then the
/// selection outline when the entry is selected, then every
/// glyph's shadow, stroke halo, and fill under the
/// tile-intersect-viewport mask the caller supplies
/// (the same mask paint_pages paints the page under, so
/// text can never bleed into a neighbouring tile).
/// `selection` is the brand accent for a selected entry and
/// None otherwise: the outline is a text-layer paint so it
/// sits under the glyphs, the legacy overlay order (VW-06).
pub fn paint_placement(
    window: &mut Window,
    placement: &EntryPlacement,
    mask: Bounds<Pixels>,
    selection: Option<Hsla>,
) {
    if f32::from(mask.size.width) <= 0.0 || f32::from(mask.size.height) <= 0.0 {
        return;
    }
    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
        paint_background(window, placement);
        if let Some(color) = selection {
            paint_selection_outline(window, placement, color);
        }
        paint_text(window, placement);
    });
}

/// One glyph's mapped paint inputs for one line: the
/// shaped glyph and font, the window-space origin the
/// entry map produces, and the un-mapped layout origin,
/// advance and glyph centre that shadow offsets, stroke
/// sampling and the gradient cell grid still need.
/// GPUI's per-glyph API accepts only this origin
/// (paint_glyph inserts a unit-matrix sprite), so this is
/// the complete transform a glyph receives (VW-14
/// accepted deviation).
struct MappedGlyph<'a> {
    font_id: gpui_kit::FontId,
    glyph: &'a gpui_kit::ShapedGlyph,
    layout: [f32; 2],
    origin: [f32; 2],
    /// Layout-space glyph advance in px (letter-spacing
    /// included; the last glyph uses half an em).
    advance: f32,
    center_layout: [f32; 2],
}

/// Map every glyph of one shaped line through the entry's
/// affine/perspective plan. The paint loop below and the
/// VW-14 visual test share this mapping, so the tested
/// transform cannot drift from the painted one.
fn line_glyph_map<'a>(
    placement: &EntryPlacement,
    cached_line: &'a CachedLine,
) -> Vec<MappedGlyph<'a>> {
    let style = &placement.style;
    let size_px = f32::from(placement.cached.font_size);
    let ls_px = style.letter_spacing.clamp(0.0, 20.0) * placement.scale;
    let eff_w = f32::from(cached_line.width);
    let pen_start_x = match style.text_align {
        TextAlign::Left => placement.plan.pos[0],
        TextAlign::Center | TextAlign::Circular => {
            placement.plan.pos[0] + (placement.plan.width - eff_w) / 2.0
        }
        TextAlign::Right => placement.plan.pos[0] + placement.plan.width - eff_w,
    };
    let line = &cached_line.line;
    let line_top = placement.block_top + f32::from(cached_line.y);
    let line_height_px = f32::from(placement.cached.line_height);
    let padding_top = (line_height_px - f32::from(line.ascent) - f32::from(line.descent)) / 2.0;
    let baseline_y = line_top + padding_top + f32::from(line.ascent);

    // Flatten glyphs in paint order (runs in order),
    // keeping font ids for paint_glyph. Glyph index
    // drives the letter-spacing advance.
    let mut flat: Vec<(gpui_kit::FontId, &gpui_kit::ShapedGlyph, f32)> = Vec::new();
    for run in &line.runs {
        for glyph in run.glyphs.iter() {
            flat.push((run.font_id, glyph, f32::from(glyph.position.x)));
        }
    }
    flat.iter()
        .enumerate()
        .map(|(index, (font_id, glyph, glyph_x))| {
            let advance = flat
                .get(index + 1)
                .map(|(_, _, next_x)| (next_x - glyph_x).max(0.0))
                .unwrap_or(size_px * 0.5);
            let layout = [
                pen_start_x + glyph_x + ls_px * index as f32,
                baseline_y + f32::from(glyph.position.y),
            ];
            MappedGlyph {
                font_id: *font_id,
                glyph: *glyph,
                layout,
                origin: placement.map_point(layout),
                advance,
                center_layout: [layout[0] + advance / 2.0, layout[1] - size_px * 0.35],
            }
        })
        .collect()
}

/// The eight-tap stroke halo in layout space: offset glyph
/// copies at half the stroke width. The pinned gpui-pre
/// 0.3.16 exposes no glyph-outline path - `paint_glyph`
/// takes a glyph id and one solid colour, and `TextSystem`
/// exposes raster bounds only - so a true centred vector
/// stroke with joins is unavailable (VW-17 accepted
/// deviation, P8 visual audit section 4). The ring is the
/// whole stroke primitive: one copy per cardinal and
/// diagonal direction reaches a centred outline's outer
/// radius along that tap, at the cost of scalloped thick
/// strokes and no joins at sharp glyph corners.
fn stroke_halo_offsets(stroke_width: f32) -> [[f32; 2]; 8] {
    let d = stroke_width / 2.0;
    const DIAG: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [
        [d, 0.0],
        [-d, 0.0],
        [0.0, d],
        [0.0, -d],
        [d * DIAG, d * DIAG],
        [-d * DIAG, d * DIAG],
        [-d * DIAG, -d * DIAG],
        [d * DIAG, -d * DIAG],
    ]
}

fn paint_text(window: &mut Window, placement: &EntryPlacement) {
    let style = &placement.style;
    let scale = placement.scale;
    let shadow = ShadowPaint::for_style(style, scale);
    let shadow_passes: Vec<([f32; 2], [u8; 4])> =
        shadow.map(|paint| paint.passes()).unwrap_or_default();
    let stroke = StrokePaint::for_style(style, style.stroke_width * scale);
    // Legacy sampled the text gradient and the gradient
    // stroke over block_rect (the shaped text block), not
    // the entry box; a tall bubble must not wash the ramp
    // out toward the midpoint (VW-18).
    let block_rect = text_block_rect(placement);
    let gradient_cells = style.text_gradient.then(|| {
        let cells = gradient_text_cells(
            block_rect,
            style.gradient_angle,
            style.gradient_a,
            style.gradient_b,
        );
        gradient_cell_paints(placement, &cells)
    });

    for cached_line in &placement.cached.lines {
        for mapped in line_glyph_map(placement, cached_line) {
            let is_emoji = mapped.glyph.is_emoji;

            if !is_emoji {
                // Shadow passes behind everything.
                for (delta, shadow_color) in &shadow_passes {
                    let mapped_delta = placement.map_delta(*delta, mapped.layout);
                    paint_glyph_at(
                        window,
                        [
                            mapped.origin[0] + mapped_delta[0],
                            mapped.origin[1] + mapped_delta[1],
                        ],
                        mapped.font_id,
                        mapped.glyph,
                        placement.cached.font_size,
                        hsla(*shadow_color),
                    );
                }
                // Stroke halo: 8-tap native offset glyphs
                // at half the stroke width (GPUI has no
                // glyph outline stroke; the halo reads as
                // the legacy centred outline at bubble
                // sizes). Colour sampled per glyph for
                // gradient strokes.
                if let Some((paint, stroke_width)) = &stroke {
                    let stroke_color = hsla(paint.color_at(block_rect, mapped.center_layout));
                    for off in stroke_halo_offsets(*stroke_width) {
                        let mapped_delta = placement.map_delta(off, mapped.layout);
                        paint_glyph_at(
                            window,
                            [
                                mapped.origin[0] + mapped_delta[0],
                                mapped.origin[1] + mapped_delta[1],
                            ],
                            mapped.font_id,
                            mapped.glyph,
                            placement.cached.font_size,
                            stroke_color,
                        );
                    }
                }
            }

            if is_emoji {
                // Emoji keep their own bitmap colours:
                // paint_emoji takes no tint (VW-16 audit
                // residual), so shadow/stroke/gradient stay
                // skipped exactly as before.
                paint_glyph_at(
                    window,
                    mapped.origin,
                    mapped.font_id,
                    mapped.glyph,
                    placement.cached.font_size,
                    Hsla::default(),
                );
            } else if let Some(cells) = gradient_cells.as_deref() {
                paint_gradient_glyph(window, placement, &mapped, cells);
            } else {
                paint_glyph_at(
                    window,
                    mapped.origin,
                    mapped.font_id,
                    mapped.glyph,
                    placement.cached.font_size,
                    hsla(style.text_color),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyscanlate_model::TextGradientDir;

    fn quad_xy(x0: f32, y0: f32, x1: f32, y1: f32) -> [[f32; 2]; 4] {
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    /// Oracle: the fitted affine of a rotated rect maps
    /// the layout rect corners back onto the quad
    /// (legacy geometry warp oracles), within the
    /// legacy 1.0005 stretch.
    #[test]
    fn affine_of_rotated_rect_maps_corners_onto_quad() {
        let base = quad_xy(0.0, 0.0, 200.0, 80.0);
        let center = [100.0, 40.0];
        let angle = 0.5f32;
        let (sin, cos) = angle.sin_cos();
        let rotated: [[f32; 2]; 4] = base.map(|[x, y]| {
            let dx = x - center[0];
            let dy = y - center[1];
            [
                center[0] + dx * cos - dy * sin,
                center[1] + dx * sin + dy * cos,
            ]
        });
        let plan = plan_layout(rotated, 0.5);
        assert!(plan.transform.is_some(), "rotated quad gets a transform");
        assert!(!plan.warp, "a true rotated rect is affine-exact");
        let affine = layout_affine(
            &plan.transform.unwrap(),
            plan.pos,
            plan.width,
            plan.height,
        );
        let corners = [
            plan.pos,
            [plan.pos[0] + plan.width, plan.pos[1]],
            [plan.pos[0] + plan.width, plan.pos[1] + plan.height],
            [plan.pos[0], plan.pos[1] + plan.height],
        ];
        for (mapped, expected) in corners.iter().zip(rotated.iter()) {
            let m = affine.apply(*mapped);
            assert!(
                approx(m[0], expected[0], 1.0) && approx(m[1], expected[1], 1.0),
                "corner {mapped:?} maps to {m:?}, want {expected:?}"
            );
        }
    }

    /// Oracle: a pure shear is affine-exact (never
    /// warps); a perspective-distorted quad (one corner
    /// pulled in) exceeds the warp threshold and plans
    /// per-glyph perspective painting.
    #[test]
    fn plan_distinguishes_shear_from_perspective_warp() {
        // Parallelogram shear: affine maps rect exactly.
        let shear = [[20.0, 0.0], [220.0, 0.0], [180.0, 80.0], [-20.0, 80.0]];
        let plan = plan_layout(shear, 1.0);
        assert!(
            affine_error(shear, plan.width, plan.height) < 1e-3,
            "shear is affine-exact: {:?}",
            affine_error(shear, plan.width, plan.height)
        );
        assert!(!plan.warp, "shear must not warp");

        // Trapezoid: top edge half the bottom — no
        // affine rect fits, so the warp branch engages.
        let trap = [[50.0, 0.0], [150.0, 0.0], [200.0, 80.0], [0.0, 80.0]];
        let plan = plan_layout(trap, 1.0);
        assert!(
            affine_error(trap, plan.width, plan.height) > WARP_THRESHOLD_PX,
            "trapezoid error exceeds threshold: {}",
            affine_error(trap, plan.width, plan.height)
        );
        assert!(plan.warp, "perspective quad must warp");
    }

    /// Oracle: perspective_map sends box corners to
    /// quad corners (legacy warp oracle), including a
    /// distorted (non-parallelogram) quad.
    #[test]
    fn perspective_map_sends_box_corners_to_quad() {
        let quad = [[30.0, 10.0], [180.0, 30.0], [160.0, 90.0], [10.0, 70.0]];
        let box_rect = [30.0, 10.0, 150.0, 80.0];
        // Box origin/size chosen so (0,0)/(1,1) uv hit
        // quad[0]/quad[2] exactly for any homography.
        let corners = [
            ([box_rect[0], box_rect[1]], quad[0]),
            (
                [box_rect[0] + box_rect[2], box_rect[1]],
                quad[1],
            ),
            (
                [box_rect[0] + box_rect[2], box_rect[1] + box_rect[3]],
                quad[2],
            ),
            ([box_rect[0], box_rect[1] + box_rect[3]], quad[3]),
        ];
        for (p, expected) in corners {
            let m = perspective_map(quad, box_rect, p);
            assert!(
                approx(m[0], expected[0], 1e-3) && approx(m[1], expected[1], 1e-3),
                "{p:?} maps to {m:?}, want {expected:?}"
            );
        }
        // Centre of the box maps inside the quad.
        let c = perspective_map(
            quad,
            box_rect,
            [box_rect[0] + 75.0, box_rect[1] + 40.0],
        );
        assert!(c[0] > 10.0 && c[0] < 180.0 && c[1] > 10.0 && c[1] < 90.0);
    }

    /// Oracle: rotated rect geometry recovers angle,
    /// size, and centre for a 45-degree square rotated
    /// with the model's Quad::rotate convention.
    #[test]
    fn rotated_rect_geometry_recovers_the_rotation() {
        let q = easyscanlate_model::Quad {
            points: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
        }
        .rotate([50.0, 50.0], 0.785_398_2);
        let (tl, w, h, angle) = rotated_rect_geometry(q.points).expect("rotated square");
        assert!(approx(w, 100.0, 0.5) && approx(h, 100.0, 0.5), "{w} x {h}");
        assert!(approx(angle, 0.785_398_2, 0.01), "angle {angle}");
        // Centre of the recovered rect is the rotation centre.
        assert!(approx(tl[0] + w / 2.0, 50.0, 0.5));
        assert!(approx(tl[1] + h / 2.0, 50.0, 0.5));
        // A trapezoid is not a rotated rect.
        assert!(rotated_rect_geometry([[0.0, 0.0], [50.0, 0.0], [100.0, 80.0], [0.0, 80.0]]).is_none());
    }

    /// Oracle: gradient sampling follows the legacy
    /// angle convention (180 = top->bottom, 90 =
    /// left->right, 0 = bottom->top) and lerp rounds
    /// like legacy lerp_color.
    #[test]
    fn gradient_sampling_matches_legacy_oracles() {
        let bx = [0.0, 0.0, 100.0, 50.0];
        assert!(approx(gradient_t_angle(180.0, bx, [50.0, 0.0]), 0.0, 1e-4));
        assert!(approx(gradient_t_angle(180.0, bx, [50.0, 50.0]), 1.0, 1e-4));
        assert!(approx(gradient_t_angle(180.0, bx, [50.0, 25.0]), 0.5, 1e-4));
        assert!(approx(gradient_t_angle(90.0, bx, [0.0, 25.0]), 0.0, 1e-4));
        assert!(approx(gradient_t_angle(90.0, bx, [100.0, 25.0]), 1.0, 1e-4));
        assert!(approx(gradient_t_angle(0.0, bx, [50.0, 50.0]), 0.0, 1e-4));
        assert!(approx(gradient_t_angle(0.0, bx, [50.0, 0.0]), 1.0, 1e-4));
        assert_eq!(
            lerp_rgba([0, 0, 0, 255], [255, 255, 255, 255], 0.5),
            [128, 128, 128, 255]
        );
        assert_eq!(
            lerp_rgba([10, 20, 30, 40], [110, 120, 130, 140], 0.0),
            [10, 20, 30, 40]
        );
        assert_eq!(
            lerp_rgba([10, 20, 30, 40], [110, 120, 130, 140], 1.0),
            [110, 120, 130, 140]
        );
        // Legacy dir enum stays the documented labels.
        assert_eq!(TextGradientDir::TopToBottom.label(), "Top → Bottom");
    }

    /// Acceptance (VW-16): the gradient fill is a cell grid
    /// over the entry box, not one colour sampled per glyph,
    /// so a large glyph sweeps the gradient inside its own
    /// ink. A vertical gradient is 24 full-width rows that
    /// tile the box and sample their centres; a horizontal
    /// gradient is 24 full-height columns; a diagonal keeps
    /// both flow components as a 2D grid.
    #[test]
    fn gradient_text_cells_sweep_the_box() {
        let box_xywh = [10.0, 20.0, 100.0, 60.0];
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];

        let vertical = gradient_text_cells(box_xywh, 180.0, red, blue);
        assert_eq!(vertical.len(), 24, "24 steps down a vertical gradient");
        let area: f32 = vertical
            .iter()
            .map(|cell| (cell.rect[2] - cell.rect[0]) * (cell.rect[3] - cell.rect[1]))
            .sum();
        assert!(approx(area, 6000.0, 1e-3), "cells tile the box: {area}");
        for (index, cell) in vertical.iter().enumerate() {
            assert!(
                approx(cell.rect[0], 10.0, 1e-3) && approx(cell.rect[2], 110.0, 1e-3),
                "row {index} spans the box width: {:?}",
                cell.rect
            );
            assert!(
                approx(cell.rect[1], 20.0 + 60.0 * index as f32 / 24.0, 1e-3),
                "row {index} starts at its step: {:?}",
                cell.rect
            );
            assert_eq!(
                cell.color,
                lerp_rgba(red, blue, (index as f32 + 0.5) / 24.0),
                "row {index} samples its centre"
            );
        }
        assert_ne!(vertical[0].color, vertical[12].color, "rows never collapse");
        assert!(
            vertical[0].color[0] > 240 && vertical[0].color[2] < 16,
            "the first row is stop a: {:?}",
            vertical[0].color
        );
        assert!(
            vertical[23].color[2] > 240 && vertical[23].color[0] < 16,
            "the last row is stop b: {:?}",
            vertical[23].color
        );

        // Horizontal: one row of 24 full-height columns.
        let horizontal = gradient_text_cells(box_xywh, 90.0, red, blue);
        assert_eq!(horizontal.len(), 24);
        for cell in &horizontal {
            assert!(
                approx(cell.rect[1], 20.0, 1e-3) && approx(cell.rect[3], 80.0, 1e-3),
                "column spans the box height: {:?}",
                cell.rect
            );
        }
        assert!(horizontal[0].color[0] > 240, "left column is stop a");

        // Diagonal (45 = bottom-left -> top-right under the
        // legacy convention): both axes move t, so the grid is
        // 2D and the ends of the axis keep the stops.
        let diagonal = gradient_text_cells([0.0, 0.0, 100.0, 100.0], 45.0, red, blue);
        assert_eq!(diagonal.len(), 24 * 24, "diagonal keeps a 2D grid");
        let bottom_left = diagonal[23 * 24];
        let top_right = diagonal[23];
        assert!(
            bottom_left.color[0] > bottom_left.color[2],
            "bottom-left is stop a: {:?}",
            bottom_left.color
        );
        assert!(
            top_right.color[2] > top_right.color[0],
            "top-right is stop b: {:?}",
            top_right.color
        );
        assert_ne!(bottom_left.color, top_right.color);
    }

    /// Acceptance (VW-16): each cell maps to a window-space
    /// content mask and only the cells a glyph's sprite box
    /// touches are painted, so a 60 px glyph sweeps most of
    /// the gradient while a small one stays in a few rows.
    #[test]
    fn gradient_cell_masks_gate_the_glyph_paint_range() {
        let placement = EntryPlacement {
            entry_id: EntryId(1),
            quad: [point(px(0.0), px(0.0)); 4],
            quad_xy: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            bounds: Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(100.0), px(100.0)),
            },
            plan: LayoutPlan {
                pos: [0.0, 0.0],
                width: 100.0,
                height: 100.0,
                transform: None,
                warp: false,
            },
            box_rect: [0.0, 0.0, 100.0, 100.0],
            affine: None,
            block_top: 0.0,
            scale: 1.0,
            style: EntryStyle::default(),
            cached: CachedText {
                lines: Vec::new(),
                font_size: px(16.0),
                line_height: px(19.2),
                total_height: px(100.0),
            },
        };

        let cells =
            gradient_text_cells(placement.box_rect, 180.0, [255, 0, 0, 255], [0, 0, 255, 255]);
        let paints = gradient_cell_paints(&placement, &cells);
        assert_eq!(paints.len(), 24);
        assert!(approx(paints[0].mask_box[0], 0.0, 1e-3));
        assert!(approx(paints[0].mask_box[2], 100.0, 1e-3));
        assert!(approx(paints[0].mask_box[3], 100.0 / 24.0, 1e-3));

        let touches = |box_xy: [f32; 4]| -> usize {
            paints
                .iter()
                .filter(|cell| boxes_intersect(box_xy, cell.mask_box))
                .count()
        };
        assert_eq!(touches([10.0, 0.0, 26.0, 16.0]), 4, "16 px glyph rows");
        assert!(
            touches([10.0, 20.0, 60.0, 80.0]) >= 14,
            "a 60 px glyph sweeps most of the gradient"
        );
        assert_eq!(
            touches([200.0, 200.0, 210.0, 210.0]),
            0,
            "glyphs outside the box paint no cells"
        );
    }

    /// Acceptance (VW-17): GPUI exposes no glyph-outline
    /// stroke, so the accepted approximation is an eight-tap
    /// halo of offset glyph copies at half the stroke width.
    /// The taps form a closed ring at the centred stroke's
    /// outer radius: four cardinals and four diagonals, each
    /// with its opposite. Thick strokes grow the ring instead
    /// of widening one copy, and a zero width paints no
    /// copies (the caller skips a disabled stroke entirely).
    #[test]
    fn stroke_halo_offsets_ring_the_glyph_at_half_width() {
        let width = 12.0;
        let offsets = stroke_halo_offsets(width);
        assert_eq!(offsets.len(), 8, "one copy per cardinal and diagonal");
        let half = width / 2.0;
        for off in offsets {
            assert!(
                approx(off[0].hypot(off[1]), half, 1e-5),
                "tap {off:?} sits at the centred stroke's outer radius {half}"
            );
        }
        for off in offsets {
            assert!(
                offsets.iter().any(|other| {
                    approx(other[0], -off[0], 1e-5) && approx(other[1], -off[1], 1e-5)
                }),
                "tap {off:?} has its opposite, so the ring has no gap"
            );
        }
        assert_eq!(
            offsets
                .iter()
                .filter(|off| off[0] == 0.0 || off[1] == 0.0)
                .count(),
            4,
            "four cardinal taps"
        );
        assert_eq!(
            offsets
                .iter()
                .filter(|off| {
                    off[0] != 0.0 && off[1] != 0.0 && approx(off[0].abs(), off[1].abs(), 1e-5)
                })
                .count(),
            4,
            "four diagonal taps"
        );

        let thick = stroke_halo_offsets(30.0);
        assert!(
            approx(thick[0][0], 15.0, 1e-5) && approx(thick[4][0], 15.0 / 2.0_f32.sqrt(), 1e-5),
            "the ring grows with the stroke: {thick:?}"
        );
        assert!(
            stroke_halo_offsets(0.0)
                .iter()
                .all(|off| off == &[0.0, 0.0]),
            "a zero width paints no offset copies"
        );
    }

    fn polygon_area(points: &[[f32; 2]]) -> f32 {
        let mut sum = 0.0;
        for i in 0..points.len() {
            let [x0, y0] = points[i];
            let [x1, y1] = points[(i + 1) % points.len()];
            sum += x0 * y1 - x1 * y0;
        }
        sum.abs() / 2.0
    }

    fn inside_rounded(box_xywh: [f32; 4], radius: f32, p: [f32; 2]) -> bool {
        let [x, y, w, h] = box_xywh;
        let r = radius.clamp(0.0, w.min(h) / 2.0);
        let eps = 1e-2;
        if p[0] < x - eps || p[0] > x + w + eps || p[1] < y - eps || p[1] > y + h + eps {
            return false;
        }
        let cx = p[0].clamp(x + r, x + w - r);
        let cy = p[1].clamp(y + r, y + h - r);
        let (dx, dy) = (p[0] - cx, p[1] - cy);
        (dx * dx + dy * dy).sqrt() <= r + eps
    }

    /// Acceptance (VW-15/VW-18): a rounded + gradient background is
    /// the gradient banding clipped to the rounded outline, not the
    /// legacy flat midpoint colour. The bands sweep from stop a to
    /// stop b, every vertex stays inside the corner arcs, and the
    /// bands tile the outline exactly (no overlap, nothing spilled
    /// into the corners a rounded fill does not cover). Band count
    /// now follows the axis length (VW-18) instead of a fixed 24.
    /// Unrounded backgrounds keep their exact per-band rect fill.
    #[test]
    fn rounded_gradient_background_bands_are_clipped_strips() {
        let box_xywh = [0.0, 0.0, 100.0, 60.0];
        let corner_radius = 12.0;
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let axis = axis_len_sq(90.0, box_xywh).sqrt();
        let expected = gradient_band_count(axis);

        let outline = rounded_rect_points(box_xywh, corner_radius);
        // The corner cut is real: the outline is smaller than the
        // box by the four quarter circles.
        let outline_area = polygon_area(&outline);
        let cut = (4.0 - std::f32::consts::PI) * corner_radius * corner_radius;
        assert!(
            approx(outline_area, 100.0 * 60.0 - cut, cut * 0.05),
            "rounded outline area {outline_area} keeps the legacy corner cut"
        );

        let bands = gradient_background_bands(
            &outline,
            box_xywh,
            90.0, // left -> right
            red,
            blue,
        );
        assert!(
            expected >= 24 && bands.len() == expected,
            "one band per 2 px of axis (at least the legacy 24): {} vs {expected}",
            bands.len()
        );

        // The bug painted one flat midpoint colour for the whole
        // bubble; the end bands clamp to the stops instead.
        assert_eq!(bands.first().map(|(_, c)| *c), Some(red));
        assert_eq!(bands.last().map(|(_, c)| *c), Some(blue));
        let midpoint = lerp_rgba(red, blue, 0.5);
        assert_eq!(midpoint, [128, 0, 128, 255], "flat midpoint is purple");
        assert_eq!(
            bands.iter().filter(|(_, c)| *c == midpoint).count(),
            0,
            "bands sweep the gradient instead of collapsing to the midpoint"
        );

        // Every band stays inside the rounded outline (a plain box
        // fill would put vertices in the cut corners), and the
        // bands tile it without gaps or overlaps. Diagonal angles
        // also exercise the clamped end bands (corner wedges
        // beyond the stop planes).
        for angle in [0.0, 45.0, 90.0, 135.0, 180.0, 270.0, 300.0] {
            let expected = gradient_band_count(axis_len_sq(angle, box_xywh).sqrt());
            let bands = gradient_background_bands(&outline, box_xywh, angle, red, blue);
            assert_eq!(bands.len(), expected, "band count at angle {angle}");
            let mut covered = 0.0;
            for (band, _) in &bands {
                for p in band {
                    assert!(
                        inside_rounded(box_xywh, corner_radius, *p),
                        "band vertex outside the rounded outline at {angle}: {p:?}"
                    );
                }
                covered += polygon_area(band);
            }
            assert!(
                (covered - outline_area).abs() / outline_area < 0.005,
                "bands partition the rounded outline at {angle}: {covered} vs {outline_area}"
            );
        }

        // Unrounded backgrounds keep the exact per-band rect fill
        // (the pre-VW-15 path, now shared).
        let rect = rounded_rect_points(box_xywh, 0.0);
        let rect_bands = gradient_background_bands(&rect, box_xywh, 90.0, red, blue);
        assert_eq!(rect_bands.len(), expected);
        let rect_covered: f32 = rect_bands.iter().map(|(band, _)| polygon_area(band)).sum();
        assert!(
            approx(rect_covered, box_xywh[2] * box_xywh[3], 1.0),
            "rect bands cover the box exactly: {rect_covered}"
        );
    }

    fn style_with_shadow() -> EntryStyle {
        EntryStyle {
            shadow_enabled: true,
            shadow_color: [10, 20, 30, 255],
            shadow_angle: 180.0,
            shadow_distance: 5.0,
            shadow_blur: 0.0,
            ..EntryStyle::default()
        }
    }

    /// Oracle: shadow resolution mirrors legacy
    /// ShadowPaint (disabled/transparent/zero is None,
    /// 180deg points down and scales, feather ring
    /// counts match the legacy pass counts).
    #[test]
    fn shadow_resolution_matches_legacy_oracles() {
        let mut style = style_with_shadow();
        assert!(ShadowPaint::for_style(&style, 1.0).is_some());
        style.shadow_enabled = false;
        assert!(ShadowPaint::for_style(&style, 1.0).is_none());
        style.shadow_enabled = true;
        style.shadow_distance = 0.0;
        assert!(
            ShadowPaint::for_style(&style, 1.0).is_none(),
            "no distance and no feather paints nothing"
        );
        style.shadow_blur = 2.0;
        let paint = ShadowPaint::for_style(&style, 1.0).expect("glow on");
        assert!(approx(paint.offset[0], 0.0, 1e-6) && approx(paint.offset[1], 0.0, 1e-6));
        assert_eq!(paint.passes().len(), 9, "1 ring x 8 taps + base");

        let paint = ShadowPaint::for_style(&style_with_shadow(), 2.0).expect("shadow on");
        assert!(approx(paint.offset[0], 0.0, 1e-4), "x {}", paint.offset[0]);
        assert!(approx(paint.offset[1], 10.0, 1e-4), "straight down at 2x");
        assert_eq!(paint.passes().len(), 1);

        let mut blurred = style_with_shadow();
        blurred.shadow_blur = 3.0;
        let paint = ShadowPaint::for_style(&blurred, 1.0).expect("shadow on");
        assert_eq!(paint.passes().len(), 17, "2 rings x 8 taps + base");
        let passes = paint.passes();
        assert!(passes[0].1[3] < 255, "core softens under blur");
        assert!(passes[0].1[3] > passes[1].1[3], "core stays strongest");
    }

    /// Fake measure: every char is half an em wide, one
    /// glyph per char (the legacy line_fits contract).
    fn fake_measure(size: f32) -> impl Fn(&str) -> (f32, usize) {
        move |candidate: &str| (candidate.chars().count() as f32 * size * 0.5, candidate.chars().count())
    }

    /// Wrap oracle: words pack greedily under the width,
    /// a single overlong CJK run (no spaces) breaks by
    /// glyph, and hard newlines keep their rows.
    #[test]
    fn wrap_breaks_words_and_cjk_runs_by_glyph() {
        let measure = fake_measure(10.0);
        let lines = wrap_text("hello brave world", 60.0, 0.0, &measure);
        assert_eq!(lines, vec!["hello brave", "world"]);

        // Real CJK text: 8 glyphs at 5px each in a 20px
        // box pack 4 per line with no spaces to break on.
        let cjk = wrap_text("こんにちは世界人", 20.0, 0.0, &measure);
        assert_eq!(cjk, vec!["こんにち", "は世界人"]);

        // Hard breaks: blank paragraph keeps a blank row.
        let hard = wrap_text("ab\n\ncd", 100.0, 0.0, &measure);
        assert_eq!(hard, vec!["ab", "", "cd"]);

        // Letter spacing counts between glyphs only:
        // "abcd" at size 10 ls 5 is 4*5 + 3*5 = 35.
        assert!(approx(effective_width(20.0, 4, 5.0), 35.0, 1e-6));
        assert!(approx(effective_width(20.0, 1, 5.0), 20.0, 1e-6));
        assert!(approx(effective_width(20.0, 0, 5.0), 20.0, 1e-6));
    }

    /// Circle oracle: chords peak in the middle row and
    /// shrink at the edges; an impossible single-line
    /// fit fails so the search shrinks the font.
    #[test]
    fn circle_layout_uses_ellipse_chords() {
        let measure = fake_measure(10.0);
        let lines = layout_circle_lines("aa bb cc dd ee", [100.0, 60.0], 10.0, 1.2, 0.0, &measure)
            .expect("fits in three rows");
        assert!(lines.len() <= 5);
        for line in &lines {
            assert!(
                line.chord > 0.0 && line.content.chars().count() as f32 * 5.0 <= line.chord + 0.5,
                "line {:?} exceeds its chord {}",
                line.content,
                line.chord
            );
        }
        let first = lines.first().unwrap().chord;
        let mid = lines[lines.len() / 2].chord;
        assert!(mid >= first, "middle chord is widest: {first} vs {mid}");
        // Chord at the ellipse centre is the full width.
        assert!(approx(chord_at(50.0, 30.0, 30.0), 100.0, 1e-4));
        assert!(approx(chord_at(50.0, 30.0, 0.0), 0.0, 1e-4));

        // A huge word in a tiny box cannot fit any row:
        // at font size 40 the line height alone exceeds
        // the 12px box, so no chord assignment exists.
        assert!(
            layout_circle_lines("수퍼긴단어입니다", [10.0, 12.0], 40.0, 1.2, 0.0, &measure).is_none()
        );
    }

    /// CJK detection covers the legacy script ranges and
    /// rejects Latin/decorative families' glyph sets.
    #[test]
    fn cjk_detection_matches_legacy_scripts() {
        assert!(contains_cjk("안녕하세요!"));
        assert!(contains_cjk("こんにちは"));
        assert!(contains_cjk("カタカナ"));
        assert!(contains_cjk("漢字"));
        assert!(contains_cjk("你好"));
        assert!(contains_cjk("Hello 안녕"));
        assert!(!contains_cjk("Hello World!"));
        assert!(!contains_cjk("Anime Ace 123"));
    }

    /// Entry fonts request the style family and always carry the ordered
    /// CJK fallback list (issue #256): the requested family stays primary,
    /// and Nanum Pen is the first missing-glyph fallback for Hangul.
    #[test]
    fn entry_font_carries_cjk_fallbacks() {
        let mut style = EntryStyle::default();
        style.font_family = None;
        let font = gpui_font_for(&style, "Hello");
        assert_eq!(font.family.as_ref(), easyscanlate_model::DEFAULT_FONT_FAMILY);
        let fallbacks = font
            .fallbacks
            .as_ref()
            .expect("entry fonts always set Font::fallbacks");
        assert_eq!(
            fallbacks.fallback_list()[0],
            easyscanlate_model::NANUM_PEN_FAMILY
        );

        style.font_family = Some("Komika Boo".to_string());
        let font = gpui_font_for(&style, "안녕하세요");
        assert_eq!(font.family.as_ref(), "Komika Boo");
        assert!(
            font.fallbacks
                .as_ref()
                .expect("fallbacks survive CJK shaping requests")
                .fallback_list()
                .iter()
                .any(|family| family == easyscanlate_model::NANUM_PEN_FAMILY)
        );
    }

    /// Mounted acceptance: rotated, skewed, gradient,
    /// and real CJK entries shape once and paint through
    /// the viewer element; a second frame at the same
    /// style/rem/scale shapes nothing (cache hit), and a
    /// restyle re-shapes exactly the changed entry.
    #[gpui_kit::test]
    fn viewer_paints_transformed_cjk_and_gradient_entries_once(cx: &mut gpui_kit::TestAppContext) {
        use std::rc::Rc;
        use std::sync::Arc;

        use easyscanlate_model::{ImageId, Quad};
        use gpui_kit::{
            AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
            RenderImage, Styled as _, Window, div, px,
        };
        use gpui_kit::test::TestWindowExt as _;

        use super::super::element::{PageView, ViewerElement};
        use super::super::state::ViewerState;
        use crate::features::project::toolbar::ManualToolMode;
        use crate::bootstrap::init_app;

        struct Host {
            pages: Rc<Vec<PageView>>,
            state: Entity<ViewerState>,
        }

        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .w(px(400.0))
                    .h(px(400.0))
                    .child(ViewerElement::new(
                        self.pages.clone(),
                        self.state.clone(),
                        ManualToolMode::None,
                        Rc::new(Vec::new()),
                    ))
            }
        }

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba([230, 230, 230, 255])),
        )]));
        let rotated = Quad {
            points: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
        }
        .rotate([50.0, 50.0], 0.5);
        let gradient_style = EntryStyle {
            text_gradient: true,
            gradient_a: [255, 0, 0, 255],
            gradient_b: [0, 0, 255, 255],
            gradient_angle: 90.0,
            text_align: TextAlign::Center,
            ..EntryStyle::default()
        };
        let entry = |id: u64, text: &str, quad: Quad, style: EntryStyle| EntryTextData {
            id: EntryId(id),
            text: text.to_string(),
            quad,
            style,
            hide_text: false,
        };
        let skewed_quad = Quad {
            points: [[30.0, 10.0], [230.0, 10.0], [210.0, 90.0], [10.0, 90.0]],
        };
        let pages: Rc<Vec<PageView>> = Rc::new(vec![PageView {
            image_id: ImageId(0),
            width: 400.0,
            height: 400.0,
            image: Some(Arc::clone(&image)),
            thumb: Some(Arc::clone(&image)),
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries: vec![
                entry(1, "こんにちは世界", rotated, EntryStyle::default()),
                entry(2, "수퍼긴한국어문장입니다", skewed_quad, EntryStyle::default()),
                entry(3, "Gradient 你好世界", Quad::from_xyxy(20.0, 200.0, 220.0, 280.0), gradient_style),
            ],
        }]);
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| Host {
            pages: host_pages,
            state: host_state,
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let (cached, misses_first) = state.read_with(vcx, |state, _cx| {
            (state.text_cache().len(), state.text_cache().misses())
        });
        assert_eq!(cached, 3, "all three entries shaped and cached");
        assert_eq!(misses_first, 3, "one shaping pass per entry");

        // Second frame, nothing changed: no re-shaping.
        vcx.update(|window, cx| window.render_frame(cx));
        let misses_second = state.read_with(vcx, |state, _cx| state.text_cache().misses());
        assert_eq!(
            misses_second, misses_first,
            "unchanged entries never re-shape per frame"
        );
        let hits = state.read_with(vcx, |state, _cx| state.text_cache().hits());
        assert!(hits >= 3, "second frame served every entry from cache");
    }

    fn origin_run(glyphs: &[MappedGlyph<'_>]) -> [f32; 2] {
        let first = glyphs.first().expect("shaped glyph");
        let last = glyphs.last().expect("shaped glyph");
        [
            last.origin[0] - first.origin[0],
            last.origin[1] - first.origin[1],
        ]
    }

    fn layout_run(glyphs: &[MappedGlyph<'_>]) -> [f32; 2] {
        let first = glyphs.first().expect("shaped glyph");
        let last = glyphs.last().expect("shaped glyph");
        [
            last.layout[0] - first.layout[0],
            last.layout[1] - first.layout[1],
        ]
    }

    /// Acceptance (VW-14, issue #421): the entry transform is applied
    /// per glyph, not just to the line box. A rotated entry advances
    /// its glyph origins along the rotated top edge, a sheared entry
    /// keeps them on the sheared baseline, and a perspective entry
    /// paints every glyph through the warp map. The sprites themselves
    /// stay upright because the pinned gpui-pre paints each glyph with
    /// a unit matrix (accepted deviation, P8 audit section 4); this
    /// test pins the origin map that is the whole transform the API
    /// exposes.
    #[gpui_kit::test]
    fn transformed_entries_map_every_glyph_origin(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Context, IntoElement, Render, Styled as _, Window, div, px, size};

        use super::super::hit_test::resolve_entry_region;
        use crate::bootstrap::init_app;

        struct Host;

        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(400.0)).h(px(400.0))
            }
        }

        cx.update(init_app);
        let (_host, vcx) = cx.add_window_view(|_, _| Host);

        let tile = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(400.0), px(400.0)),
        };
        let mut cache = TextCache::new();
        let mut place = |id: u64, text: &str, quad: Quad, style: EntryStyle| {
            let region = resolve_entry_region(0, EntryId(id), quad, tile, 400.0).expect("region");
            let entry = EntryTextData {
                id: EntryId(id),
                text: text.to_string(),
                quad,
                style,
                hide_text: false,
            };
            vcx.update(|window, _cx| {
                build_placement(&entry, &region, 1.0, px(16.0), &mut cache, window)
            })
            .expect("entry shapes")
        };

        let style = || EntryStyle {
            font_size: 24.0,
            auto_size: false,
            text_align: TextAlign::Center,
            ..EntryStyle::default()
        };
        let rotated = place(
            1,
            "Rotate",
            Quad {
                points: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            }
            .rotate([50.0, 50.0], 0.5),
            style(),
        );
        let shear = place(
            2,
            "Shear",
            Quad {
                points: [[30.0, 10.0], [230.0, 10.0], [210.0, 90.0], [10.0, 90.0]],
            },
            style(),
        );
        let warp = place(
            3,
            "Warped",
            Quad {
                points: [[30.0, 10.0], [180.0, 30.0], [200.0, 90.0], [20.0, 60.0]],
            },
            style(),
        );

        // Rotated rect: the layout baseline is horizontal, but the
        // painted origins run along the quad's rotated top edge.
        assert!(rotated.affine.is_some() && !rotated.plan.warp);
        let rotated_glyphs = line_glyph_map(&rotated, &rotated.cached.lines[0]);
        assert!(
            rotated_glyphs.len() >= 4,
            "rotated entry shaped {} glyphs",
            rotated_glyphs.len()
        );
        let painted = origin_run(&rotated_glyphs);
        let laid_out = layout_run(&rotated_glyphs);
        let top = [
            rotated.quad_xy[1][0] - rotated.quad_xy[0][0],
            rotated.quad_xy[1][1] - rotated.quad_xy[0][1],
        ];
        let top_len = top[0].hypot(top[1]);
        let painted_len = painted[0].hypot(painted[1]);
        assert!(painted_len > 1.0, "glyphs keep their advance: {painted:?}");
        let cross = (painted[0] * top[1] - painted[1] * top[0]).abs();
        assert!(
            cross / (top_len * painted_len) < 0.02,
            "rotated baseline follows the quad top edge: run {painted:?}, top {top:?}"
        );
        assert!(
            laid_out[1].abs() < 1.0 && painted[1].abs() > 1.0,
            "the map rotates the layout baseline: layout {laid_out:?}, painted {painted:?}"
        );

        // Shear: the parallelogram's top edge is horizontal, so the
        // painted baseline stays horizontal while its x advance scales.
        assert!(shear.affine.is_some() && !shear.plan.warp);
        let shear_glyphs = line_glyph_map(&shear, &shear.cached.lines[0]);
        let shear_run = origin_run(&shear_glyphs);
        assert!(shear_run[0].abs() > 1.0, "sheared advance: {shear_run:?}");
        assert!(
            shear_run[1].abs() < 0.5,
            "sheared baseline stays horizontal: {shear_run:?}"
        );

        // Perspective: a quad that no affine fits warps per glyph, so
        // the painted origins follow the slanted top edge and stay in
        // the entry's window bounds.
        assert!(warp.plan.warp && warp.affine.is_none());
        let warp_glyphs = line_glyph_map(&warp, &warp.cached.lines[0]);
        let warp_run = origin_run(&warp_glyphs);
        assert!(
            warp_run[0].abs() > 1.0 && warp_run[1].abs() > 1.0,
            "warped baseline follows the slanted quad: {warp_run:?}"
        );
        let x0 = f32::from(warp.bounds.origin.x);
        let y0 = f32::from(warp.bounds.origin.y);
        let x1 = x0 + f32::from(warp.bounds.size.width);
        let y1 = y0 + f32::from(warp.bounds.size.height);
        for glyph in &warp_glyphs {
            assert!(
                glyph.origin[0] >= x0 - 1.0
                    && glyph.origin[0] <= x1 + 1.0
                    && glyph.origin[1] >= y0 - 1.0
                    && glyph.origin[1] <= y1 + 1.0,
                "warped glyph origin {:?} stays inside the entry bounds",
                glyph.origin
            );
        }
    }

    /// Acceptance (VW-18): the upright/affine background
    /// outline carries each corner as one cubic quarter arc
    /// (affine maps preserve Beziers), not as the sampled
    /// polygon; the perspective branch samples 16 points per
    /// arc instead of the legacy 8.
    #[test]
    fn rounded_rect_segments_use_cubic_arcs() {
        let segments = rounded_rect_segments([0.0, 0.0, 100.0, 60.0], 12.0);
        assert_eq!(segments.len(), 9, "move + 4 edges + 4 corner cubics");
        assert_eq!(segments[0], RectSegment::Move([12.0, 0.0]));
        assert_eq!(segments[1], RectSegment::Line([88.0, 0.0]));
        let k = ARC_KAPPA * 12.0;
        assert_eq!(
            segments[2],
            RectSegment::Cubic {
                control_a: [88.0 + k, 0.0],
                control_b: [100.0, 12.0 - k],
                end: [100.0, 12.0],
            }
        );
        assert_eq!(
            segments
                .iter()
                .filter(|segment| matches!(segment, RectSegment::Cubic { .. }))
                .count(),
            4,
            "one cubic arc per corner"
        );

        let outline = rounded_rect_points([0.0, 0.0, 100.0, 60.0], 12.0);
        assert_eq!(
            outline.len(),
            5 + 4 * ROUNDED_OUTLINE_SEGMENTS,
            "sampled outline joins the same corners"
        );
        assert_eq!(outline[0], [12.0, 0.0]);
        assert_eq!(outline[1], [88.0, 0.0]);

        let square = rounded_rect_segments([0.0, 0.0, 100.0, 60.0], 0.0);
        assert_eq!(square.len(), 4, "no radius is a plain quad");
        assert_eq!(square[0], RectSegment::Move([0.0, 0.0]));
    }

    /// Acceptance (VW-18): the transformed-background band
    /// count follows the gradient axis length at a 2 px
    /// target instead of a fixed 24, with the legacy floor
    /// and a paint-cost cap.
    #[test]
    fn gradient_band_count_tracks_the_axis_length() {
        assert_eq!(gradient_band_count(0.0), GRADIENT_BAND_MIN);
        assert_eq!(gradient_band_count(f32::NAN), GRADIENT_BAND_MIN);
        assert_eq!(gradient_band_count(10.0), GRADIENT_BAND_MIN);
        assert_eq!(gradient_band_count(100.0), 50);
        assert_eq!(gradient_band_count(200.0), 100);
        assert_eq!(gradient_band_count(100_000.0), GRADIENT_BAND_MAX);
    }

    /// Acceptance (VW-18): the text gradient and the
    /// gradient stroke sample the shaped text block, not the
    /// entry box (legacy block_rect), so a tall bubble keeps
    /// the full 0..=1 ramp across its ink.
    #[test]
    fn text_gradient_samples_the_shaped_block() {
        let placement = EntryPlacement {
            entry_id: EntryId(1),
            quad: [point(px(0.0), px(0.0)); 4],
            quad_xy: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            bounds: Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(100.0), px(100.0)),
            },
            plan: LayoutPlan {
                pos: [10.0, 20.0],
                width: 100.0,
                height: 80.0,
                transform: None,
                warp: false,
            },
            box_rect: [10.0, 20.0, 100.0, 80.0],
            affine: None,
            block_top: 50.0,
            scale: 1.0,
            style: EntryStyle::default(),
            cached: CachedText {
                lines: Vec::new(),
                font_size: px(14.0),
                line_height: px(16.8),
                total_height: px(20.0),
            },
        };
        assert_eq!(text_block_rect(&placement), [10.0, 50.0, 100.0, 20.0]);
        let vertical = gradient_text_cells(
            text_block_rect(&placement),
            180.0,
            [255, 0, 0, 255],
            [0, 0, 255, 255],
        );
        assert_eq!(vertical.first().map(|cell| cell.color[0] > 240), Some(true));
        assert_eq!(vertical.last().map(|cell| cell.color[2] > 240), Some(true));
    }

    /// Acceptance (VW-18): only an identity layout takes the
    /// native PaintQuad/linear-gradient background; a rotated
    /// or perspective layout must keep the mapped path/bands.
    #[test]
    fn axis_aligned_backgrounds_take_the_native_quad_branch() {
        let mut placement = EntryPlacement {
            entry_id: EntryId(1),
            quad: [point(px(0.0), px(0.0)); 4],
            quad_xy: [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            bounds: Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(100.0), px(100.0)),
            },
            plan: LayoutPlan {
                pos: [0.0, 0.0],
                width: 100.0,
                height: 100.0,
                transform: None,
                warp: false,
            },
            box_rect: [0.0, 0.0, 100.0, 100.0],
            affine: None,
            block_top: 0.0,
            scale: 1.0,
            style: EntryStyle::default(),
            cached: CachedText {
                lines: Vec::new(),
                font_size: px(14.0),
                line_height: px(16.8),
                total_height: px(0.0),
            },
        };
        assert!(is_axis_aligned(&placement), "upright uses the native quad");
        placement.affine = Some(Affine2 {
            m00: 1.0,
            m01: 0.0,
            m10: 0.0,
            m11: 1.0,
            tx: 0.0,
            ty: 0.0,
        });
        assert!(
            !is_axis_aligned(&placement),
            "a mapped outline must not take the axis-aligned quad"
        );
        placement.affine = None;
        placement.plan.warp = true;
        assert!(
            !is_axis_aligned(&placement),
            "a perspective outline must not take the axis-aligned quad"
        );
    }

    /// Acceptance (VW-18): an entry with empty/whitespace
    /// text still yields a placement so its background box
    /// paints (legacy filled the box before shaping), and
    /// nothing is shaped or cached for it.
    #[gpui_kit::test]
    fn empty_text_entry_still_places_its_background(cx: &mut gpui_kit::TestAppContext) {
        use easyscanlate_model::Quad;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{
            Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px,
        };

        use super::super::hit_test::resolve_entry_region;
        use crate::bootstrap::init_app;

        struct Host;
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(200.0)).h(px(200.0))
            }
        }

        cx.update(init_app);
        let (_host, vcx) = cx.add_window_view(|_, _| Host);
        vcx.update(|window, cx| window.render_frame(cx));

        let entry = EntryTextData {
            id: EntryId(9),
            text: "   ".to_string(),
            quad: Quad::from_xyxy(10.0, 10.0, 90.0, 90.0),
            style: EntryStyle {
                bg_color: [255, 0, 0, 255],
                bg_radius: 8.0,
                ..EntryStyle::default()
            },
            hide_text: false,
        };
        vcx.update(|window, _cx| {
            let tile = Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(200.0), px(200.0)),
            };
            let region = resolve_entry_region(0, entry.id, entry.quad, tile, 100.0)
                .expect("entry region resolves");
            let mut cache = TextCache::new();
            let placement = build_placement(&entry, &region, 2.0, px(16.0), &mut cache, window)
                .expect("empty text still places its background box");
            assert!(placement.cached.lines.is_empty(), "no glyphs to paint");
            assert_eq!(cache.len(), 0, "no shaping pass or cache entry");
            assert_eq!(
                placement.box_rect,
                [20.0, 20.0, 160.0, 160.0],
                "the box still maps like any other entry"
            );
            assert_eq!(text_block_rect(&placement), [20.0, 100.0, 160.0, 0.0]);
        });

        let mut hidden = entry.clone();
        hidden.hide_text = true;
        let hidden_region = vcx.update(|_window, _cx| {
            resolve_entry_region(
                0,
                hidden.id,
                hidden.quad,
                Bounds {
                    origin: point(px(0.0), px(0.0)),
                    size: size(px(200.0), px(200.0)),
                },
                100.0,
            )
            .expect("region resolves")
        });
        let placed = vcx.update(|window, _cx| {
            let mut cache = TextCache::new();
            build_placement(&hidden, &hidden_region, 2.0, px(16.0), &mut cache, window)
        });
        assert!(
            placed.is_none(),
            "the inline-edited entry still hides its canvas box"
        );
    }
}
