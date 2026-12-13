//! Transform handles for the selected viewer entry
//! (issue #142, plan 7.4): the rotate knob on a stem
//! above the selected quad and the two gradient-angle
//! stop squares, ported from the legacy viewer
//! (motion.rs top_decor_geometry and the gradient_*
//! family, draw.rs draw_top_decor /
//! draw_gradient_handle) to window-space GPUI geometry.
//!
//! Everything here is pure Pixels maths over the
//! prepaint-resolved selected quad and bounds
//! (hit_test.rs coordinate spaces) plus the paint calls
//! the element drives; the drag machine consuming these
//! handles lives in interaction/transform.rs. Handle
//! sizes are fixed physical px (the legacy HANDLE_SIZE
//! and GRADIENT_SQUARE through the UI scale, already
//! logical in GPUI), never tile-zoom scaled, so the knob
//! and squares stay grabbable at 50% and 200% zoom while
//! their positions re-derive from the quad each frame.
//!
//! Gradient visibility (VW-12): legacy showed the squares
//! only while a gradient picker was open for one style
//! field, on that picker's Gradient tab, and painted the
//! working copy live. The Styling panel forwards the open
//! picker's field and working angle/stops as a
//! GradientHandleSource; the element paints a handle pair
//! only for that field, never a pristine pair for every
//! gradient-styled entry. A started drag keeps its own
//! source alive from the transform machine because the kit
//! popover dismisses on the canvas press that begins it.
//! Geometry and drag maths are unchanged.

use easyscanlate_model::{EntryId, EntryStyle};
use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};

use super::hit_test::{HANDLE_SIZE, handle_rect};
use super::text::gradient_start_end_angle;
use crate::shell::theme::hsla;

/// Stem length from the selected quad top edge to the
/// rotate knob, in px (legacy ROTATE_STEM).
pub(crate) const ROTATE_STEM: f32 = 16.0;
/// Side of a gradient stop square, in px (legacy
/// GRADIENT_SQUARE).
pub(crate) const GRADIENT_SQUARE: f32 = 14.0;
/// Extra hit slop around a gradient square, in px
/// (legacy GRADIENT_HIT_PAD).
pub(crate) const GRADIENT_HIT_PAD: f32 = 4.0;
/// Radius of the white dot painted at each gradient
/// handle centre (legacy draw_gradient_handle).
const GRADIENT_DOT_RADIUS: f32 = 3.0;
/// Segments of the polygon approximating a painted
/// circle (the rotate knob and gradient dots).
const CIRCLE_SEGMENTS: usize = 24;

/// Which entry gradient field a gradient-angle drag
/// edits (the GPUI twin of the legacy StyleField subset
/// that carries an angle). Fill and Stroke and
/// Background each own an angle plus two stop colors in
/// EntryStyle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GradientField {
    Fill,
    Stroke,
    Background,
}

impl GradientField {
    /// Whether this field paints a gradient in `style`.
    /// The gradient handles need the field's picker open on
    /// its Gradient tab (VW-12), which the Styling panel
    /// mirrors into this flag.
    pub(crate) fn is_enabled(self, style: &EntryStyle) -> bool {
        match self {
            Self::Fill => style.text_gradient,
            Self::Stroke => style.stroke_gradient,
            Self::Background => style.bg_gradient,
        }
    }

    /// Current angle in degrees (0..360) for this field.
    pub(crate) fn angle(self, style: &EntryStyle) -> f32 {
        match self {
            Self::Fill => style.gradient_angle,
            Self::Stroke => style.stroke_gradient_angle,
            Self::Background => style.bg_gradient_angle,
        }
    }

    /// Store an angle (normalized to 0..360) for this
    /// field. The drag machine normalizes already; this
    /// keeps any other caller honest too.
    pub(crate) fn set_angle(self, style: &mut EntryStyle, angle: f32) {
        let normalized = angle.rem_euclid(360.0);
        match self {
            Self::Fill => style.gradient_angle = normalized,
            Self::Stroke => style.stroke_gradient_angle = normalized,
            Self::Background => style.bg_gradient_angle = normalized,
        }
    }

    /// Gradient stop colors (start, end) for this field.
    pub(crate) fn colors(self, style: &EntryStyle) -> ([u8; 4], [u8; 4]) {
        match self {
            Self::Fill => (style.gradient_a, style.gradient_b),
            Self::Stroke => (style.stroke_gradient_a, style.stroke_gradient_b),
            Self::Background => (style.bg_gradient_a, style.bg_gradient_b),
        }
    }
}

/// The gradient handle the element shows for one
/// selected entry this frame (legacy
/// GradientHandleSpec, minus the page index the GPUI
/// regions resolve separately).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GradientHandleSpec {
    pub(crate) page_index: usize,
    pub(crate) id: EntryId,
    pub(crate) field: GradientField,
    /// Current angle in degrees (0..360).
    pub(crate) angle: f32,
    /// First stop color (square at the gradient start).
    pub(crate) color_a: [u8; 4],
    /// Second stop color (square at the gradient end).
    pub(crate) color_b: [u8; 4],
}

/// Picker-gated gradient handle source (VW-12, legacy
/// GradientHandleSpec fed from the working copy while
/// `style_picker == field`): the field whose styling picker
/// is open on its Gradient tab, with the working angle and
/// stop colors the canvas pair paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GradientHandleSource {
    pub(crate) id: EntryId,
    pub(crate) field: GradientField,
    pub(crate) angle: f32,
    pub(crate) color_a: [u8; 4],
    pub(crate) color_b: [u8; 4],
}

impl GradientHandleSource {
    /// Source for `field` when its gradient is enabled in
    /// the working copy the picker edits, or None while the
    /// field is still solid (legacy hid the pair on the Color
    /// tab).
    pub(crate) fn from_style(
        id: EntryId,
        field: GradientField,
        style: &EntryStyle,
    ) -> Option<Self> {
        if !field.is_enabled(style) {
            return None;
        }
        Some(Self::for_style(id, field, style))
    }

    /// Source for a field without the tab gate: an in-flight
    /// gradient drag outlives the popover that gated it,
    /// because the canvas press that started the drag
    /// dismissed the popover. The stops come from `style`
    /// (the angle rides the drag preview).
    pub(crate) fn for_style(id: EntryId, field: GradientField, style: &EntryStyle) -> Self {
        let (color_a, color_b) = field.colors(style);
        Self {
            id,
            field,
            angle: field.angle(style),
            color_a,
            color_b,
        }
    }

    /// This frame's handle spec for the selected entry, or
    /// None when the source belongs to another entry (the
    /// panel can still be bound to a previous selection for
    /// a frame).
    pub(crate) fn spec_for(self, page_index: usize, id: EntryId) -> Option<GradientHandleSpec> {
        if self.id != id {
            return None;
        }
        Some(GradientHandleSpec {
            page_index,
            id,
            field: self.field,
            angle: self.angle,
            color_a: self.color_a,
            color_b: self.color_b,
        })
    }
}

/// Rotate-knob geometry for the selected entry (legacy
/// TopDecor minus the revert button, which is toolbar
/// chrome owned by #146): the stem runs from the quad
/// edge midpoint outward along its normal, and the knob
/// anchor rests ROTATE_STEM px out, flipped to the
/// bottom edge when the top knob would leave the
/// viewport and clamped inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RotateHandle {
    /// Edge midpoint the stem leaves from.
    pub(crate) stem_from: Point<Pixels>,
    /// Knob centre (also the painted circle centre).
    pub(crate) anchor: Point<Pixels>,
}

fn midpoint(a: Point<Pixels>, b: Point<Pixels>) -> Point<Pixels> {
    point(
        px((f32::from(a.x) + f32::from(b.x)) / 2.0),
        px((f32::from(a.y) + f32::from(b.y)) / 2.0),
    )
}

/// Rotate-knob geometry for an ordered window-space quad
/// (legacy top_decor_geometry in window space: quad and
/// entry bounds are window rects, viewport_top/bottom
/// are the viewport bounds edges, and the entry origin
/// test uses the entry bounds top).
pub(crate) fn rotate_handle(
    quad: [Point<Pixels>; 4],
    entry_bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
) -> RotateHandle {
    let center = midpoint(midpoint(quad[0], quad[2]), midpoint(quad[1], quad[3]));
    let outward = |a: Point<Pixels>, b: Point<Pixels>| -> Point<Pixels> {
        let mid = midpoint(a, b);
        let edge = [
            f32::from(b.x) - f32::from(a.x),
            f32::from(b.y) - f32::from(a.y),
        ];
        let mut normal = [-edge[1], edge[0]];
        let toward = [
            f32::from(mid.x) - f32::from(center.x),
            f32::from(mid.y) - f32::from(center.y),
        ];
        if normal[0] * toward[0] + normal[1] * toward[1] < 0.0 {
            normal = [edge[1], -edge[0]];
        }
        let len = (normal[0] * normal[0] + normal[1] * normal[1])
            .sqrt()
            .max(f32::EPSILON);
        point(
            mid.x + px(normal[0] / len * ROTATE_STEM),
            mid.y + px(normal[1] / len * ROTATE_STEM),
        )
    };
    let stem_up = outward(quad[0], quad[1]);
    let stem_down = outward(quad[3], quad[2]);
    let half = HANDLE_SIZE / 2.0;
    let viewport_top = f32::from(viewport.origin.y);
    let viewport_bottom = viewport_top + f32::from(viewport.size.height);
    let flip = f32::from(stem_up.y) - half < viewport_top
        && f32::from(entry_bounds.origin.y) > viewport_top;
    let (stem_from, mut anchor) = if flip {
        (midpoint(quad[2], quad[3]), stem_down)
    } else {
        (midpoint(quad[0], quad[1]), stem_up)
    };
    let min_y = viewport_top + half;
    let max_y = viewport_bottom - half;
    if min_y <= max_y {
        anchor.y = px(f32::from(anchor.y).clamp(min_y, max_y));
    }
    RotateHandle { stem_from, anchor }
}

/// Whether a window-space point grabs the rotate knob
/// (legacy hit_top_decor Rotate arm: the HANDLE_SIZE
/// square centred on the anchor).
pub(crate) fn hit_rotate_handle(handle: RotateHandle, position: Point<Pixels>) -> bool {
    handle_rect(handle.anchor).contains(&position)
}

/// Centre of a bounds rect (legacy gradient_box_center).
pub(crate) fn gradient_box_center(box_bounds: Bounds<Pixels>) -> Point<Pixels> {
    point(
        box_bounds.origin.x + box_bounds.size.width / 2.0,
        box_bounds.origin.y + box_bounds.size.height / 2.0,
    )
}

fn box_xywh(box_bounds: Bounds<Pixels>) -> [f32; 4] {
    [
        f32::from(box_bounds.origin.x),
        f32::from(box_bounds.origin.y),
        f32::from(box_bounds.size.width),
        f32::from(box_bounds.size.height),
    ]
}

/// Gradient endpoints in window coords for a box and
/// angle (legacy gradient_handle_points over the
/// overlay paint maths in text.rs).
pub(crate) fn gradient_handle_points(
    box_bounds: Bounds<Pixels>,
    angle: f32,
) -> (Point<Pixels>, Point<Pixels>) {
    let (start, end) = gradient_start_end_angle(angle, box_xywh(box_bounds));
    (
        point(px(start[0]), px(start[1])),
        point(px(end[0]), px(end[1])),
    )
}

/// Centre to either clamped endpoint distance (legacy
/// gradient_edge_distance: half the endpoint span,
/// floored so a degenerate box never divides by zero).
pub(crate) fn gradient_edge_distance(box_bounds: Bounds<Pixels>, angle: f32) -> f32 {
    let (start, end) = gradient_handle_points(box_bounds, angle);
    let dx = f32::from(end.x) - f32::from(start.x);
    let dy = f32::from(end.y) - f32::from(start.y);
    (dx.hypot(dy) / 2.0).max(f32::EPSILON)
}

/// Free handle endpoints: centre plus/minus the angle
/// direction times the edge distance times factor
/// (legacy gradient_free_points; 1.0 rests the squares
/// on the entry border, larger floats them outside).
pub(crate) fn gradient_free_points(
    box_bounds: Bounds<Pixels>,
    angle: f32,
    factor: f32,
) -> (Point<Pixels>, Point<Pixels>) {
    let (start, end) = gradient_handle_points(box_bounds, angle);
    let mut dx = f32::from(end.x) - f32::from(start.x);
    let mut dy = f32::from(end.y) - f32::from(start.y);
    let len = dx.hypot(dy).max(f32::EPSILON);
    dx /= len;
    dy /= len;
    let center = gradient_box_center(box_bounds);
    let radius = gradient_edge_distance(box_bounds, angle) * factor.max(0.2);
    (
        point(center.x - px(dx * radius), center.y - px(dy * radius)),
        point(center.x + px(dx * radius), center.y + px(dy * radius)),
    )
}

/// Square centred at a handle point (legacy
/// gradient_square_rect; fixed px at every zoom).
pub(crate) fn gradient_square_rect(center: Point<Pixels>) -> Bounds<Pixels> {
    let half = GRADIENT_SQUARE / 2.0;
    Bounds {
        origin: point(center.x - px(half), center.y - px(half)),
        size: size(px(GRADIENT_SQUARE), px(GRADIENT_SQUARE)),
    }
}

/// Hit rect for one square: the square grown by
/// GRADIENT_HIT_PAD on every side (legacy hit slop).
pub(crate) fn gradient_hit_rect(square: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            square.origin.x - px(GRADIENT_HIT_PAD),
            square.origin.y - px(GRADIENT_HIT_PAD),
        ),
        size: size(
            px(f32::from(square.size.width) + GRADIENT_HIT_PAD * 2.0),
            px(f32::from(square.size.height) + GRADIENT_HIT_PAD * 2.0),
        ),
    }
}

/// Squares centred at the free handle endpoints.
pub(crate) fn gradient_handle_squares(
    box_bounds: Bounds<Pixels>,
    angle: f32,
    factor: f32,
) -> [Bounds<Pixels>; 2] {
    let (start, end) = gradient_free_points(box_bounds, angle, factor);
    [gradient_square_rect(start), gradient_square_rect(end)]
}

/// Hit-test the free squares with padding; returns the
/// endpoint index 0 (start) or 1 (end), in that order
/// (legacy gradient_handle_hit).
pub(crate) fn gradient_handle_hit(
    box_bounds: Bounds<Pixels>,
    angle: f32,
    factor: f32,
    position: Point<Pixels>,
) -> Option<usize> {
    gradient_handle_squares(box_bounds, angle, factor)
        .into_iter()
        .position(|square| gradient_hit_rect(square).contains(&position))
}

/// Raw pointer angle in degrees around the box centre
/// (-180..180). Unlike gradient_angle_from_point this
/// has no gradient convention folded in, so differences
/// between two calls are pure cursor deltas, independent
/// of which stop square was grabbed (legacy
/// gradient_pointer_angle).
pub(crate) fn gradient_pointer_angle(box_bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let center = gradient_box_center(box_bounds);
    (f32::from(position.y) - f32::from(center.y))
        .atan2(f32::from(position.x) - f32::from(center.x))
        .to_degrees()
}

/// Wrap an angle delta in degrees to -180..180 (legacy
/// wrap_angle_delta).
pub(crate) fn wrap_angle_delta(delta: f32) -> f32 {
    (delta + 540.0).rem_euclid(360.0) - 180.0
}

/// Angle in degrees (0..360) of a point around the box
/// centre, inverting the gradient flow convention
/// (legacy gradient_angle_from_point). The drag machine
/// uses the relative pointer-angle delta instead; this
/// absolute form stays as the parity oracle.
// parity oracle; the machine maps relatively
pub(crate) fn gradient_angle_from_point(
    box_bounds: Bounds<Pixels>,
    position: Point<Pixels>,
) -> f32 {
    let center = gradient_box_center(box_bounds);
    let internal = (f32::from(position.y) - f32::from(center.y))
        .atan2(f32::from(position.x) - f32::from(center.x));
    (internal + std::f32::consts::FRAC_PI_2)
        .to_degrees()
        .rem_euclid(360.0)
}

/// Radius factor for a drop at distance radius from the
/// centre, clamped so the squares stay reachable: at
/// least 0.2 (no centre collapse) and at most the tile
/// frame (minus a square margin) along the drop
/// direction (legacy gradient_release_factor; the
/// centre is taken relative to the tile origin because
/// GPUI boxes are window-space while the frame is the
/// tile rect).
pub(crate) fn gradient_release_factor(
    box_bounds: Bounds<Pixels>,
    angle: f32,
    radius: f32,
    tile_bounds: Bounds<Pixels>,
) -> f32 {
    let edge = gradient_edge_distance(box_bounds, angle);
    let (start, end) = gradient_handle_points(box_bounds, angle);
    let mut dx = f32::from(end.x) - f32::from(start.x);
    let mut dy = f32::from(end.y) - f32::from(start.y);
    let len = dx.hypot(dy).max(f32::EPSILON);
    dx /= len;
    dy /= len;
    let center = gradient_box_center(box_bounds);
    let center_rel = [
        f32::from(center.x) - f32::from(tile_bounds.origin.x),
        f32::from(center.y) - f32::from(tile_bounds.origin.y),
    ];
    let margin = GRADIENT_SQUARE / 2.0 + 2.0;
    let frame_w = f32::from(tile_bounds.size.width);
    let frame_h = f32::from(tile_bounds.size.height);
    let mut reach = f32::INFINITY;
    let eps = 1e-6;
    if dx > eps {
        reach = reach.min((frame_w - margin - center_rel[0]) / dx);
    } else if dx < -eps {
        reach = reach.min((margin - center_rel[0]) / dx);
    }
    if dy > eps {
        reach = reach.min((frame_h - margin - center_rel[1]) / dy);
    } else if dy < -eps {
        reach = reach.min((margin - center_rel[1]) / dy);
    }
    let max_factor = (reach / edge).max(0.2);
    (radius / edge).clamp(0.2, max_factor)
}

/// Mid-drag paint state for the gradient handles: the
/// grabbed endpoint index and the live window cursor,
/// plus whether the drag crossed its threshold
/// (legacy draw.rs exact-cursor branch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GradientDragPaint {
    pub(crate) endpoint: usize,
    pub(crate) cursor: Point<Pixels>,
    pub(crate) started: bool,
}

/// Gradient handles resolved for painting and hit
/// testing this frame (legacy draw_selection_decorations
/// gradient branch): start/end points, their squares,
/// and the highlighted endpoint for the stroke.
#[derive(Debug, Clone, Copy, PartialEq)]
// centre/factor rides along for paint parity and tests
pub(crate) struct ResolvedGradientHandles {
    pub(crate) spec: GradientHandleSpec,
    /// Window-space entry bounds the gradient runs over.
    pub(crate) box_bounds: Bounds<Pixels>,
    pub(crate) center: Point<Pixels>,
    /// Start-stop point (gradient start at rest).
    pub(crate) start: Point<Pixels>,
    /// End-stop point (gradient end at rest).
    pub(crate) end: Point<Pixels>,
    /// Stop squares centred on start and end, in order.
    pub(crate) squares: [Bounds<Pixels>; 2],
    /// Resting radius factor the free points used.
    pub(crate) factor: f32,
    /// Highlighted endpoint: the grabbed endpoint
    /// mid-drag (hover at rest rides the element
    /// hitboxes, as in legacy paint order).
    pub(crate) hover: Option<usize>,
}

impl ResolvedGradientHandles {
    /// Endpoint under a window point, testing the
    /// padded squares in start, end order (the same
    /// areas the element inserts as hitboxes).
    pub(crate) fn hit(&self, position: Point<Pixels>) -> Option<usize> {
        self.squares
            .into_iter()
            .position(|square| gradient_hit_rect(square).contains(&position))
    }
}

/// Resolve the gradient handles for painting (legacy
/// draw.rs): while dragging, the grabbed square sticks
/// exactly to the cursor and the other mirrors across
/// the centre; otherwise both rest at the cached free
/// radius, with a pending press highlighting its
/// endpoint (legacy hover.or(dragging_endpoint), where
/// the hover half comes from the element hitboxes).
pub(crate) fn resolve_gradient_handles(
    spec: GradientHandleSpec,
    box_bounds: Bounds<Pixels>,
    factor: f32,
    drag: Option<GradientDragPaint>,
) -> ResolvedGradientHandles {
    let center = gradient_box_center(box_bounds);
    let exact_cursor = drag.filter(|d| d.started).and_then(|d| {
        let dx = f32::from(d.cursor.x) - f32::from(center.x);
        let dy = f32::from(d.cursor.y) - f32::from(center.y);
        (dx.hypot(dy) >= 1.0).then_some(d)
    });
    let (start, end, hover) = match exact_cursor {
        Some(d) => {
            let mirror = point(
                px(2.0 * f32::from(center.x) - f32::from(d.cursor.x)),
                px(2.0 * f32::from(center.y) - f32::from(d.cursor.y)),
            );
            let (s, e) = if d.endpoint == 0 {
                (d.cursor, mirror)
            } else {
                (mirror, d.cursor)
            };
            (s, e, Some(d.endpoint))
        }
        None => {
            let (s, e) = gradient_free_points(box_bounds, spec.angle, factor);
            (s, e, drag.map(|d| d.endpoint))
        }
    };
    ResolvedGradientHandles {
        spec,
        box_bounds,
        center,
        start,
        end,
        squares: [gradient_square_rect(start), gradient_square_rect(end)],
        factor,
        hover,
    }
}

fn circle_builder(mut builder: PathBuilder, center: Point<Pixels>, radius: f32) -> PathBuilder {
    for i in 0..=CIRCLE_SEGMENTS {
        let angle = i as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
        let pt = point(
            center.x + px(radius * angle.cos()),
            center.y + px(radius * angle.sin()),
        );
        if i == 0 {
            builder.move_to(pt);
        } else {
            builder.line_to(pt);
        }
    }
    builder.close();
    builder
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

/// Paint the rotate stem and knob (legacy
/// draw_top_decor): a 1.5px brand-accent stem from the
/// quad edge to the knob, the knob filled with the
/// legacy white HANDLE_FILL and stroked in the same
/// accent, matching the resize-handle squares the
/// element paints. `accent` is the semantic `primary`
/// brand role, never `accent` (the row-hover wash).
pub(crate) fn paint_rotate_handle(
    window: &mut Window,
    handle: RotateHandle,
    accent: Hsla,
    fill: Hsla,
) {
    let mut stem = PathBuilder::stroke(px(1.5));
    stem.move_to(handle.stem_from);
    stem.line_to(handle.anchor);
    if let Ok(path) = stem.build() {
        window.paint_path(path, accent);
    }
    let radius = HANDLE_SIZE / 2.0;
    paint_circle(window, handle.anchor, radius, None, fill);
    paint_circle(window, handle.anchor, radius, Some(1.5), accent);
}

/// Paint the gradient handles (legacy
/// draw_gradient_handle): a white line between the
/// handle points, white dots at the ends, and the two
/// stop-color squares stroked white (the brand accent
/// on the hovered or grabbed endpoint, the legacy
/// handle_border role).
pub(crate) fn paint_gradient_handles(
    window: &mut Window,
    resolved: &ResolvedGradientHandles,
    accent: Hsla,
) {
    let white = hsla([255, 255, 255, 255]);
    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(resolved.start);
    line.line_to(resolved.end);
    if let Ok(path) = line.build() {
        window.paint_path(path, white);
    }
    for endpoint in [resolved.start, resolved.end] {
        paint_circle(window, endpoint, GRADIENT_DOT_RADIUS, None, white);
    }
    let colors = [resolved.spec.color_a, resolved.spec.color_b];
    for (index, square) in resolved.squares.iter().enumerate() {
        window.paint_quad(fill(*square, hsla(colors[index])));
        let mut stroke = PathBuilder::stroke(px(2.0));
        let corners = [
            square.origin,
            point(square.origin.x + square.size.width, square.origin.y),
            point(
                square.origin.x + square.size.width,
                square.origin.y + square.size.height,
            ),
            point(square.origin.x, square.origin.y + square.size.height),
        ];
        for (i, corner) in corners.iter().enumerate() {
            if i == 0 {
                stroke.move_to(*corner);
            } else {
                stroke.line_to(*corner);
            }
        }
        stroke.close();
        if let Ok(path) = stroke.build() {
            let color = if resolved.hover == Some(index) {
                accent
            } else {
                white
            };
            window.paint_path(path, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, EntryStyle};
    use gpui_kit::{Bounds, Pixels, Point, point, px, size};

    use super::{
        GradientDragPaint, GradientField, GradientHandleSource, gradient_angle_from_point,
        gradient_box_center, gradient_edge_distance, gradient_free_points, gradient_handle_hit,
        gradient_pointer_angle, gradient_release_factor, hit_rotate_handle,
        resolve_gradient_handles, rotate_handle, wrap_angle_delta,
    };

    fn pt(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: pt(x, y),
            size: size(px(w), px(h)),
        }
    }

    fn quad_xyxy(x0: f32, y0: f32, x1: f32, y1: f32) -> [Point<Pixels>; 4] {
        [pt(x0, y0), pt(x1, y0), pt(x1, y1), pt(x0, y1)]
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    fn source_with_angle(angle: f32) -> GradientHandleSource {
        let mut style = EntryStyle::default();
        style.text_gradient = true;
        style.gradient_angle = angle;
        GradientHandleSource::from_style(EntryId(7), GradientField::Fill, &style)
            .expect("gradient source")
    }

    fn spec_with_angle(angle: f32) -> super::GradientHandleSpec {
        source_with_angle(angle)
            .spec_for(0, EntryId(7))
            .expect("gradient spec")
    }

    /// Rotate knob: on an axis-aligned entry the stem
    /// leaves the top-edge midpoint straight up by
    /// ROTATE_STEM, and only the knob square hits.
    #[test]
    fn rotate_handle_sits_above_the_top_edge() {
        let quad = quad_xyxy(100.0, 100.0, 300.0, 200.0);
        let handle = rotate_handle(
            quad,
            rect(100.0, 100.0, 200.0, 100.0),
            rect(0.0, 0.0, 400.0, 400.0),
        );
        assert_eq!(handle.stem_from, pt(200.0, 100.0));
        assert_eq!(
            handle.anchor,
            pt(200.0, 84.0),
            "16px stem above the top edge"
        );
        assert!(hit_rotate_handle(handle, pt(200.0, 84.0)));
        assert!(
            !hit_rotate_handle(handle, pt(200.0, 100.0)),
            "stem base is not the knob"
        );
        assert!(
            !hit_rotate_handle(handle, pt(207.0, 84.0)),
            "outside the 8px square"
        );
    }

    /// Rotate knob flips to the bottom edge, clamped
    /// inside the viewport, when the top knob would
    /// leave the viewport (legacy flip + clamp).
    #[test]
    fn rotate_handle_flips_and_clamps_at_the_viewport_top() {
        let quad = quad_xyxy(100.0, 10.0, 300.0, 60.0);
        let handle = rotate_handle(
            quad,
            rect(100.0, 10.0, 200.0, 50.0),
            rect(0.0, 0.0, 400.0, 70.0),
        );
        assert_eq!(
            handle.stem_from,
            pt(200.0, 60.0),
            "flipped to the bottom edge"
        );
        assert_eq!(
            handle.anchor,
            pt(200.0, 66.0),
            "76 clamped to viewport bottom minus half handle"
        );
    }

    /// Rotate knob follows quad rotation: the stem
    /// normal tracks the rotated top edge (diamond
    /// fixture, knob out along the edge normal).
    #[test]
    fn rotate_handle_follows_a_rotated_quad() {
        let quad = [
            pt(100.0, 50.0),
            pt(150.0, 100.0),
            pt(100.0, 150.0),
            pt(50.0, 100.0),
        ];
        let handle = rotate_handle(
            quad,
            rect(50.0, 50.0, 100.0, 100.0),
            rect(0.0, 0.0, 400.0, 400.0),
        );
        assert_eq!(handle.stem_from, pt(125.0, 75.0));
        let want = 16.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            approx(f32::from(handle.anchor.x), 125.0 + want),
            "anchor x {}",
            handle.anchor.x
        );
        assert!(
            approx(f32::from(handle.anchor.y), 75.0 - want),
            "anchor y {}",
            handle.anchor.y
        );
    }

    /// Gradient geometry oracles (legacy motion.rs):
    /// angle 180 runs top to bottom, so the free points
    /// at factor 1.0 rest on the border midpoints and
    /// factor 2.0 floats them twice as far out.
    #[test]
    fn gradient_free_points_rest_on_the_border_at_factor_one() {
        let box_bounds = rect(0.0, 0.0, 100.0, 50.0);
        assert_eq!(gradient_box_center(box_bounds), pt(50.0, 25.0));
        assert!(approx(gradient_edge_distance(box_bounds, 180.0), 25.0));
        let (start, end) = gradient_free_points(box_bounds, 180.0, 1.0);
        assert_eq!(start, pt(50.0, 0.0));
        assert_eq!(end, pt(50.0, 50.0));
        let (start, end) = gradient_free_points(box_bounds, 180.0, 2.0);
        assert_eq!(start, pt(50.0, -25.0));
        assert_eq!(end, pt(50.0, 75.0));
        let (start, end) = gradient_free_points(box_bounds, 90.0, 1.0);
        assert_eq!(start, pt(0.0, 25.0));
        assert_eq!(end, pt(100.0, 25.0));
    }

    /// Gradient hit squares keep their fixed physical
    /// size (and padded hit area) at two tile zooms:
    /// the endpoint centres scale with the box, the
    /// square does not.
    #[test]
    fn gradient_squares_stay_grabbable_at_any_zoom() {
        for (box_bounds, start, end) in [
            (rect(0.0, 0.0, 100.0, 50.0), pt(50.0, 0.0), pt(50.0, 50.0)),
            (
                rect(500.0, 0.0, 200.0, 100.0),
                pt(600.0, 0.0),
                pt(600.0, 100.0),
            ),
        ] {
            let resolved = resolve_gradient_handles(spec_with_angle(180.0), box_bounds, 1.0, None);
            assert_eq!(resolved.start, start);
            assert_eq!(resolved.end, end);
            for square in resolved.squares {
                assert_eq!(
                    square.size,
                    size(px(14.0), px(14.0)),
                    "square is zoom-invariant"
                );
            }
            assert_eq!(resolved.hit(start), Some(0));
            assert_eq!(resolved.hit(end), Some(1));
            let near = point(start.x + px(10.0), start.y);
            let far = point(start.x + px(12.0), start.y);
            assert_eq!(
                gradient_handle_hit(box_bounds, 180.0, 1.0, near),
                Some(0),
                "7px half square + 4px pad still hits at 10px"
            );
            assert_eq!(gradient_handle_hit(box_bounds, 180.0, 1.0, far), None);
        }
    }

    /// Gradient pointer maths (legacy oracles): pointer
    /// angles are raw atan2 degrees, deltas wrap to
    /// -180..180, and the absolute form folds the
    /// gradient convention back in (below centre is
    /// angle 180, right of centre is 90).
    #[test]
    fn gradient_pointer_angle_oracles() {
        let box_bounds = rect(0.0, 0.0, 100.0, 50.0);
        assert!(approx(
            gradient_pointer_angle(box_bounds, pt(150.0, 25.0)),
            0.0
        ));
        assert!(approx(
            gradient_pointer_angle(box_bounds, pt(50.0, 125.0)),
            90.0
        ));
        assert!(approx(wrap_angle_delta(-340.0), 20.0));
        assert!(approx(wrap_angle_delta(190.0), -170.0));
        assert!(approx(
            gradient_angle_from_point(box_bounds, pt(50.0, 125.0)),
            180.0
        ));
        assert!(approx(
            gradient_angle_from_point(box_bounds, pt(150.0, 25.0)),
            90.0
        ));
        assert!(approx(
            gradient_angle_from_point(box_bounds, pt(50.0, -75.0)),
            0.0
        ));
    }

    /// Release factor (legacy oracle): a drop at twice
    /// the edge distance rests at factor 2.0, a drop at
    /// the centre clamps to the 0.2 floor, and the tile
    /// origin offset does not change the result.
    #[test]
    fn gradient_release_factor_oracles() {
        let box_bounds = rect(0.0, 0.0, 100.0, 50.0);
        let tile = rect(0.0, 0.0, 400.0, 400.0);
        assert!(approx(
            gradient_release_factor(box_bounds, 180.0, 50.0, tile),
            2.0
        ));
        assert!(approx(
            gradient_release_factor(box_bounds, 180.0, 2.5, tile),
            0.2
        ));
        let offset_box = rect(100.0, 200.0, 100.0, 50.0);
        let offset_tile = rect(100.0, 200.0, 400.0, 400.0);
        assert!(approx(
            gradient_release_factor(offset_box, 180.0, 50.0, offset_tile),
            2.0
        ));
    }

    /// Mid-drag resolution (legacy draw branch): the
    /// grabbed square sticks to the cursor and the other
    /// mirrors across the centre; a pending (unstarted)
    /// press still rests at the free points with its
    /// endpoint highlighted.
    #[test]
    fn gradient_drag_resolution_sticks_to_the_cursor() {
        let box_bounds = rect(0.0, 0.0, 100.0, 50.0);
        let spec = spec_with_angle(180.0);
        let drag = GradientDragPaint {
            endpoint: 0,
            cursor: pt(150.0, 25.0),
            started: true,
        };
        let resolved = resolve_gradient_handles(spec, box_bounds, 1.0, Some(drag));
        assert_eq!(resolved.start, pt(150.0, 25.0));
        assert_eq!(resolved.end, pt(-50.0, 25.0));
        assert_eq!(resolved.hover, Some(0));

        let pending = GradientDragPaint {
            endpoint: 1,
            cursor: pt(50.0, 50.0),
            started: false,
        };
        let resolved = resolve_gradient_handles(spec, box_bounds, 1.0, Some(pending));
        assert_eq!(
            resolved.start,
            pt(50.0, 0.0),
            "pending rests at the free points"
        );
        assert_eq!(resolved.end, pt(50.0, 50.0));
        assert_eq!(resolved.hover, Some(1));
    }

    /// VW-12 source derivation: a solid field yields no
    /// source, and every enabled gradient field builds its
    /// own source with its angle and stops (the open picker
    /// decides which one paints, never a first-enabled
    /// fallback). A source built for another entry resolves
    /// no spec, and set_angle still normalizes the field it
    /// owns.
    #[test]
    fn gradient_source_follows_the_open_picker_field() {
        let mut style = EntryStyle::default();
        assert_eq!(
            GradientHandleSource::from_style(EntryId(7), GradientField::Fill, &style),
            None,
            "solid fields have no gradient handles"
        );

        style.stroke_gradient = true;
        style.stroke_gradient_angle = 10.0;
        style.stroke_gradient_a = [1, 2, 3, 255];
        let stroke = GradientHandleSource::from_style(EntryId(7), GradientField::Stroke, &style)
            .expect("stroke source");
        assert_eq!(stroke.field, GradientField::Stroke);
        assert!(approx(stroke.angle, 10.0));
        assert_eq!(stroke.color_a, [1, 2, 3, 255]);
        assert_eq!(
            stroke.spec_for(0, EntryId(7)).map(|s| s.page_index),
            Some(0)
        );
        assert_eq!(
            stroke.spec_for(0, EntryId(8)),
            None,
            "another entry gets no handles"
        );

        style.text_gradient = true;
        style.gradient_angle = 45.0;
        let fill = GradientHandleSource::from_style(EntryId(7), GradientField::Fill, &style)
            .expect("fill source");
        assert_eq!(
            fill.field,
            GradientField::Fill,
            "fill source is its own field"
        );
        assert!(approx(fill.angle, 45.0));
        let spec = fill.spec_for(2, EntryId(7)).expect("fill spec");
        assert_eq!(spec.page_index, 2);
        assert!(approx(spec.angle, 45.0));
        // Both gradients enabled: the stroke source still
        // builds stroke values instead of collapsing to fill.
        let stroke = GradientHandleSource::from_style(EntryId(7), GradientField::Stroke, &style)
            .expect("stroke source");
        assert!(approx(stroke.angle, 10.0));
        assert_eq!(stroke.color_a, [1, 2, 3, 255]);

        GradientField::Fill.set_angle(&mut style, 450.0);
        assert!(approx(style.gradient_angle, 90.0), "set_angle normalizes");
        GradientField::Stroke.set_angle(&mut style, -90.0);
        assert!(approx(style.stroke_gradient_angle, 270.0));

        let mut bg_only = EntryStyle::default();
        bg_only.bg_gradient = true;
        bg_only.bg_gradient_angle = 270.0;
        let bg = GradientHandleSource::from_style(EntryId(7), GradientField::Background, &bg_only)
            .expect("bg source");
        assert_eq!(bg.field, GradientField::Background);
        assert!(approx(bg.angle, 270.0));
    }
}
