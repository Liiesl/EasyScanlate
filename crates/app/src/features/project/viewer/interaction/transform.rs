//! Entry transform drags (issue #142, plan 7.4): the
//! retained drag machine for rotating, skewing, and
//! corner-distorting the selected entry, plus its
//! gradient-angle drag, stored in ViewerState beside
//! MoveResizeInput (interaction/move_resize.rs) and
//! driven by the element listeners the same way.
//!
//! The pure motion maths ports the legacy viewer
//! (ui/src/main_area/viewer/motion.rs rotate_quad /
//! skew_quad / distort_quad / gradient_* and the
//! distort topology guard) to window-space seeds
//! resolved at press: the element hands over the
//! press-time image quad plus the tile frame, and this
//! machine converts every pointer position back to
//! image space through the tile scale, so a drag lands
//! on the same image result at any zoom. Shift snaps
//! rotation and gradient angles to 15 degrees, Shift
//! axis-locks distort (horizontal / vertical / 45
//! degree diagonal) and skew (dominant quad-local
//! axis), all as legacy.
//!
//! Commit rule (acceptance, the #141 pattern): the
//! in-flight quad or gradient angle lives only here, as
//! a live preview the element substitutes while
//! painting. The model updates exactly once per drag,
//! at release: finish hands the outcome out once and
//! the element emits one TransformEvent, which the
//! editor applies through ProjectModel::set_view_quad
//! (rotate / skew / distort) or set_entry_style with
//! the one gradient angle field changed. Degenerate
//! distort/skew results never reach the model: the
//! legacy topology guard clamps the drag to the
//! largest valid point along the press-to-cursor
//! segment, and a drag clamped back to its press quad
//! commits nothing.

use easyscanlate_model::{EntryId, Quad};
use gpui_kit::{Bounds, EventEmitter, Modifiers, Pixels, Point, point, px};

use super::super::handles::{
    GradientDragPaint, GradientField, gradient_box_center, gradient_pointer_angle,
    gradient_release_factor, wrap_angle_delta,
};
use super::super::hit_test::ResizeHandle;
use super::super::input::DRAG_THRESHOLD;
use super::super::state::ViewerState;
use super::super::text::rotated_rect_geometry;
use super::move_resize::{MIN_BOX_EDGE, MoveResizeSeed, tile_scale, window_to_image};

/// Semantic events emitted by ViewerState for finished
/// transform drags (plan 7.4, the MoveResizeEvent twin
/// for the transform machine). Each fires exactly once
/// per finished drag, never per move frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TransformEvent {
    /// Rotate, skew, or distort finished: the editor
    /// commits the quad once through set_view_quad.
    EntryTransformed {
        page_index: usize,
        id: EntryId,
        quad: Quad,
    },
    /// Gradient-angle drag finished: the editor commits
    /// the one angle field through set_entry_style.
    GradientAngleChanged {
        page_index: usize,
        id: EntryId,
        field: GradientField,
        angle: f32,
    },
}

impl EventEmitter<TransformEvent> for ViewerState {}

/// Which gesture an active transform drag belongs to.
/// Distort and skew reuse the resize handles under the
/// command modifier (legacy), hence the handle payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// gradient field/endpoint also live in GradientState
pub(crate) enum TransformKind {
    Rotate,
    Distort {
        corner: usize,
    },
    Skew {
        handle: ResizeHandle,
    },
    Gradient {
        field: GradientField,
        endpoint: usize,
    },
}

/// The command-modifier transform for a resize handle
/// press, if any (legacy mod.rs: command + corner falls
/// to distort, command + edge falls to skew, anything
/// else stays a resize). GPUI has separate control and
/// platform modifiers where legacy had one command()
/// (Ctrl on Windows/Linux, Cmd on macOS), so either
/// counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleTransform {
    Distort { corner: usize },
    Skew { handle: ResizeHandle },
}

/// Map a handle press plus modifiers to its transform
/// kind (see HandleTransform).
pub(crate) fn handle_transform(
    handle: ResizeHandle,
    modifiers: Modifiers,
) -> Option<HandleTransform> {
    if !modifiers.control && !modifiers.platform {
        return None;
    }
    match handle.corner() {
        Some(corner) => Some(HandleTransform::Distort { corner }),
        None => Some(HandleTransform::Skew { handle }),
    }
}

/// Press-time seed the element resolves from its
/// prepaint state: the entry committed image-space quad
/// plus the tile rect and source width mapping window
/// points back to image points (the MoveResizeSeed
/// frame), and for gradient drags the window-space
/// entry bounds the gradient runs over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TransformSeed {
    pub(crate) page_index: usize,
    pub(crate) id: EntryId,
    pub(crate) quad: Quad,
    pub(crate) tile_bounds: Bounds<Pixels>,
    pub(crate) source_width: f32,
    pub(crate) gradient_box: Option<Bounds<Pixels>>,
}

impl TransformSeed {
    /// The same press frame as a move/resize seed (the
    /// element resolves one seed list per frame for all
    /// drag machines).
    pub(crate) fn from_move_resize_seed(seed: &MoveResizeSeed) -> Self {
        Self {
            page_index: seed.page_index,
            id: seed.id,
            quad: seed.quad,
            tile_bounds: seed.tile_bounds,
            source_width: seed.source_width,
            gradient_box: None,
        }
    }
}

/// One in-flight gradient-angle drag: its field and
/// grabbed endpoint, the press-time start angle, the
/// raw pointer angle at press (the relative-mapping
/// anchor, legacy GradientPending.press_angle), the
/// live preview angle, the entry box, and the latest
/// cursor for the exact-cursor paint.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GradientState {
    field: GradientField,
    endpoint: usize,
    start_angle: f32,
    press_angle: f32,
    current_angle: f32,
    box_bounds: Bounds<Pixels>,
    cursor: Point<Pixels>,
}

/// One in-flight transform drag in window coordinates
/// (press point) with image-space quads (original at
/// press, current preview). Gradient drags keep the
/// quad fixed and carry their state separately.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ActiveTransform {
    page_index: usize,
    id: EntryId,
    kind: TransformKind,
    press: Point<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    original: Quad,
    current: Quad,
    started: bool,
    /// Rotate pivot in image space (quad centroid) and
    /// in window space (legacy center_img/center_view).
    center_img: [f32; 2],
    center_view: Point<Pixels>,
    gradient: Option<GradientState>,
}

impl ActiveTransform {
    pub(crate) fn id(&self) -> EntryId {
        self.id
    }

    /// Whether the drag has crossed the legacy 3px
    /// threshold. The element hides the selection
    /// decorations while a started transform owns the
    /// entry (legacy draw_selection_decorations), so a
    /// sub-threshold press keeps them visible.
    pub(crate) fn is_started(&self) -> bool {
        self.started
    }

    /// Live preview quad (image space): the press quad
    /// until the threshold crosses, the drag result
    /// after. Gradient drags report None (their preview
    /// is the angle, substituted into the style).
    pub(crate) fn quad_preview(&self) -> Option<(EntryId, Quad)> {
        if self.gradient.is_some() {
            None
        } else {
            Some((self.id, self.current))
        }
    }

    /// Live gradient preview: entry, field, and current
    /// angle, for the element style substitution.
    pub(crate) fn gradient_preview(&self) -> Option<(EntryId, GradientField, f32)> {
        self.gradient.map(|g| (self.id, g.field, g.current_angle))
    }

    /// Mid-drag paint state for the gradient handles
    /// (endpoint, live cursor, threshold crossed).
    pub(crate) fn gradient_drag_paint(&self) -> Option<GradientDragPaint> {
        self.gradient.map(|g| GradientDragPaint {
            endpoint: g.endpoint,
            cursor: g.cursor,
            started: self.started,
        })
    }

    /// Recompute the preview from the press-time
    /// original at a new pointer position (the legacy
    /// release handlers recompute the same way, so
    /// finish calls this once more at the release
    /// point). Returns whether anything painted
    /// changed; never touches the model.
    fn recompute(&mut self, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        if let Some(mut gradient) = self.gradient {
            gradient.cursor = position;
            let delta = wrap_angle_delta(
                gradient_pointer_angle(gradient.box_bounds, position) - gradient.press_angle,
            );
            let mut angle = (gradient.start_angle + delta).rem_euclid(360.0);
            if modifiers.shift {
                angle = ((angle / 15.0).round() * 15.0).rem_euclid(360.0);
            }
            let changed = angle != gradient.current_angle;
            gradient.current_angle = angle;
            self.gradient = Some(gradient);
            // The exact-cursor squares move with the
            // cursor even when the snapped angle holds.
            changed || position != self.press
        } else {
            let Some(current_image) =
                window_to_image(position, self.tile_bounds, self.source_width)
            else {
                return false;
            };
            let scale = tile_scale(self.tile_bounds, self.source_width).unwrap_or(0.0);
            let new_quad = match self.kind {
                TransformKind::Rotate => Some(rotated_quad(
                    self.original,
                    self.center_img,
                    self.center_view,
                    self.press,
                    position,
                    modifiers.shift,
                )),
                TransformKind::Distort { corner } => {
                    distort_quad(self.original, corner, current_image, scale, modifiers.shift)
                }
                TransformKind::Skew { handle } => {
                    let press_image =
                        window_to_image(self.press, self.tile_bounds, self.source_width);
                    press_image.and_then(|press| {
                        skew_quad(
                            self.original,
                            handle,
                            press,
                            current_image,
                            scale,
                            modifiers.shift,
                        )
                    })
                }
                TransformKind::Gradient { .. } => None,
            };
            match new_quad {
                Some(new_quad) if new_quad != self.current => {
                    self.current = new_quad;
                    true
                }
                _ => false,
            }
        }
    }
}

/// The result of one finished press, handed out exactly
/// once by finish. The element maps it to the emitted
/// TransformEvent; a finished drag whose result never
/// changed (or clamped back to the press state) hands
/// out None instead (no model write).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TransformOutcome {
    Transformed {
        page_index: usize,
        id: EntryId,
        quad: Quad,
    },
    GradientAngle {
        page_index: usize,
        id: EntryId,
        field: GradientField,
        angle: f32,
    },
}

impl TransformOutcome {
    pub(crate) fn event(self) -> TransformEvent {
        match self {
            Self::Transformed {
                page_index,
                id,
                quad,
            } => TransformEvent::EntryTransformed {
                page_index,
                id,
                quad,
            },
            Self::GradientAngle {
                page_index,
                id,
                field,
                angle,
            } => TransformEvent::GradientAngleChanged {
                page_index,
                id,
                field,
                angle,
            },
        }
    }
}

/// Cached resting radius of the free-floating gradient
/// handles, as a factor of the box edge distance at
/// the release angle (legacy GradientRest; 1.0 rests
/// the squares on the entry border).
#[derive(Debug, Clone, Copy, PartialEq)]
struct GradientRest {
    page_index: usize,
    id: EntryId,
    field: GradientField,
    factor: f32,
}

/// Retained transform drag state: the one drag in
/// flight, if any, plus the gradient rest factor
/// (legacy TileViewState.gradient_rest). Pure
/// transitions only (the move/resize machine pattern);
/// the element applies outcomes (notify, emit).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TransformInput {
    active: Option<ActiveTransform>,
    gradient_rest: Option<GradientRest>,
}

impl TransformInput {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The drag in flight, if any. The element paints
    /// its preview quad or gradient angle while
    /// resolving regions.
    pub(crate) fn active(&self) -> Option<ActiveTransform> {
        self.active
    }

    /// Resting radius factor for this entry and field,
    /// or 1.0 when nothing was dropped yet (legacy
    /// gradient_rest_factor).
    pub(crate) fn gradient_rest_factor(
        &self,
        page_index: usize,
        id: EntryId,
        field: GradientField,
    ) -> f32 {
        match self.gradient_rest {
            Some(rest) if rest.page_index == page_index && rest.id == id && rest.field == field => {
                rest.factor
            }
            _ => 1.0,
        }
    }

    fn begin(
        &mut self,
        seed: TransformSeed,
        kind: TransformKind,
        gradient: Option<GradientState>,
        position: Point<Pixels>,
    ) -> bool {
        if self.active.is_some() {
            return false;
        }
        let center_img = [
            (seed.quad.points[0][0]
                + seed.quad.points[1][0]
                + seed.quad.points[2][0]
                + seed.quad.points[3][0])
                / 4.0,
            (seed.quad.points[0][1]
                + seed.quad.points[1][1]
                + seed.quad.points[2][1]
                + seed.quad.points[3][1])
                / 4.0,
        ];
        let center_view = match tile_scale(seed.tile_bounds, seed.source_width) {
            Some(scale) => point(
                seed.tile_bounds.origin.x + px(center_img[0] * scale),
                seed.tile_bounds.origin.y + px(center_img[1] * scale),
            ),
            None => seed.tile_bounds.origin,
        };
        self.active = Some(ActiveTransform {
            page_index: seed.page_index,
            id: seed.id,
            kind,
            press: position,
            tile_bounds: seed.tile_bounds,
            source_width: seed.source_width,
            original: seed.quad,
            current: seed.quad,
            started: false,
            center_img,
            center_view,
            gradient,
        });
        true
    }

    /// Rotate-knob press: a pending rotation about the
    /// quad centroid. Refused without a usable tile
    /// frame (no window centre to measure angles from).
    pub(crate) fn begin_rotate(&mut self, seed: TransformSeed, position: Point<Pixels>) -> bool {
        if tile_scale(seed.tile_bounds, seed.source_width).is_none() {
            return false;
        }
        self.begin(seed, TransformKind::Rotate, None, position)
    }

    /// Command + corner press: a pending corner distort
    /// of that ordered corner (legacy seeds the ordered
    /// quad).
    pub(crate) fn begin_distort(
        &mut self,
        mut seed: TransformSeed,
        corner: usize,
        position: Point<Pixels>,
    ) -> bool {
        if corner >= 4 {
            return false;
        }
        seed.quad = Quad {
            points: seed.quad.ordered(),
        };
        let kind = TransformKind::Distort { corner };
        self.begin(seed, kind, None, position)
    }

    /// Command + edge press: a pending edge skew of
    /// that ordered edge (legacy seeds the ordered
    /// quad).
    pub(crate) fn begin_skew(
        &mut self,
        mut seed: TransformSeed,
        handle: ResizeHandle,
        position: Point<Pixels>,
    ) -> bool {
        if handle.edge().is_none() {
            return false;
        }
        seed.quad = Quad {
            points: seed.quad.ordered(),
        };
        let kind = TransformKind::Skew { handle };
        self.begin(seed, kind, None, position)
    }

    /// Gradient stop press: a pending gradient-angle
    /// drag for one field and endpoint, seeded with the
    /// press-time angle and entry box (relative mapping:
    /// the handle starts exactly under the cursor, the
    /// legacy GradientPending behaviour).
    pub(crate) fn begin_gradient(
        &mut self,
        seed: TransformSeed,
        field: GradientField,
        start_angle: f32,
        endpoint: usize,
        position: Point<Pixels>,
    ) -> bool {
        let Some(box_bounds) = seed.gradient_box else {
            return false;
        };
        if endpoint > 1 || !start_angle.is_finite() {
            return false;
        }
        let gradient = GradientState {
            field,
            endpoint,
            start_angle,
            press_angle: gradient_pointer_angle(box_bounds, position),
            current_angle: start_angle,
            box_bounds,
            cursor: position,
        };
        let kind = TransformKind::Gradient { field, endpoint };
        self.begin(seed, kind, Some(gradient), position)
    }

    /// Drag move: crosses into started once at the
    /// legacy 3px window threshold, then recomputes the
    /// preview from the press-time original. Returns
    /// whether anything painted changed; sub-threshold
    /// travel stays silent and nothing here ever
    /// touches the model.
    pub(crate) fn update(&mut self, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        let became_started = if active.started {
            false
        } else {
            let dx = f32::from(position.x) - f32::from(active.press.x);
            let dy = f32::from(position.y) - f32::from(active.press.y);
            if dx * dx + dy * dy < DRAG_THRESHOLD * DRAG_THRESHOLD {
                return false;
            }
            active.started = true;
            true
        };
        active.recompute(position, modifiers) || became_started
    }

    /// Release at the given position: recomputes the
    /// preview one last time (legacy release parity),
    /// takes the finished press out exactly once (a
    /// repeated release returns None), and on a started
    /// gradient drag caches the drop radius as the new
    /// rest factor (legacy GradientRest, only when the
    /// cursor rested at least 1px from the centre).
    /// Unstarted presses and drags clamped back to
    /// their press state commit nothing.
    pub(crate) fn finish(
        &mut self,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) -> Option<TransformOutcome> {
        let mut active = self.active.take()?;
        if !active.started {
            return None;
        }
        let _ = active.recompute(position, modifiers);
        if let Some(gradient) = active.gradient {
            let center = gradient_box_center(gradient.box_bounds);
            let dx = f32::from(gradient.cursor.x) - f32::from(center.x);
            let dy = f32::from(gradient.cursor.y) - f32::from(center.y);
            let radius = dx.hypot(dy);
            if radius >= 1.0 {
                let factor = gradient_release_factor(
                    gradient.box_bounds,
                    gradient.current_angle,
                    radius,
                    active.tile_bounds,
                );
                self.gradient_rest = Some(GradientRest {
                    page_index: active.page_index,
                    id: active.id,
                    field: gradient.field,
                    factor,
                });
            }
            let diff = (gradient.current_angle - gradient.start_angle).rem_euclid(360.0);
            if diff < 1e-4 || diff > 360.0 - 1e-4 {
                return None;
            }
            return Some(TransformOutcome::GradientAngle {
                page_index: active.page_index,
                id: active.id,
                field: gradient.field,
                angle: gradient.current_angle,
            });
        }
        if active.current == active.original {
            return None;
        }
        Some(TransformOutcome::Transformed {
            page_index: active.page_index,
            id: active.id,
            quad: active.current,
        })
    }

    /// Cancel the in-flight drag without committing
    /// (the keyboard/escape twin of a release; the
    /// keyboard wiring itself is #146).
    pub(crate) fn cancel(&mut self) -> bool {
        self.active.take().is_some()
    }
}

/// Signed angle change in radians from press to current
/// around a window-space centre, wrapped to -PI..PI,
/// optionally snapped to 15-degree steps (legacy
/// delta_angle; Shift is the snap).
pub(crate) fn delta_angle(
    center: Point<Pixels>,
    from: Point<Pixels>,
    to: Point<Pixels>,
    snap: bool,
) -> f32 {
    let from_angle =
        (f32::from(from.y) - f32::from(center.y)).atan2(f32::from(from.x) - f32::from(center.x));
    let to_angle =
        (f32::from(to.y) - f32::from(center.y)).atan2(f32::from(to.x) - f32::from(center.x));
    let mut delta = to_angle - from_angle;
    while delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    while delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    if snap {
        const ROTATE_SNAP_DEGREES: f32 = 15.0;
        let step = ROTATE_SNAP_DEGREES.to_radians();
        delta = (delta / step).round() * step;
    }
    delta
}

/// Rotate result (legacy rotate_quad): the press quad
/// rotated about its image centroid by the window-space
/// pointer delta around the view centre.
pub(crate) fn rotated_quad(
    quad: Quad,
    center_img: [f32; 2],
    center_view: Point<Pixels>,
    press: Point<Pixels>,
    current: Point<Pixels>,
    snap: bool,
) -> Quad {
    quad.rotate(center_img, delta_angle(center_view, press, current, snap))
}

/// Shift-lock for a corner drag delta: within 22.5
/// degrees of horizontal keeps only dx, within 22.5 of
/// vertical keeps only dy, otherwise the diagonal keeps
/// both signs with magnitude max(|dx|, |dy|) (legacy
/// constrain_corner_delta).
pub(crate) fn constrain_corner_delta(dx: f32, dy: f32) -> (f32, f32) {
    if !dx.is_finite() || !dy.is_finite() {
        return (dx, dy);
    }
    let ax = dx.abs();
    let ay = dy.abs();
    if ax < f32::EPSILON && ay < f32::EPSILON {
        return (dx, dy);
    }
    let angle = ay.atan2(ax).to_degrees();
    if angle < 22.5 {
        (dx, 0.0)
    } else if angle > 67.5 {
        (0.0, dy)
    } else {
        let m = ax.max(ay);
        let sx = if dx < 0.0 { -1.0 } else { 1.0 };
        let sy = if dy < 0.0 { -1.0 } else { 1.0 };
        (sx * m, sy * m)
    }
}

/// Shift-lock for a skew in the quad-local frame: keep
/// only the dominant axis, ties fall through to
/// horizontal (legacy constrain_skew_local).
pub(crate) fn constrain_skew_local(ldx: f32, ldy: f32) -> (f32, f32) {
    if !ldx.is_finite() || !ldy.is_finite() {
        return (ldx, ldy);
    }
    if ldx.abs() >= ldy.abs() {
        (ldx, 0.0)
    } else {
        (0.0, ldy)
    }
}

/// Corner distort result (legacy distort_quad): the
/// ordered corner follows the cursor in image space,
/// optionally axis-locked by Shift, under the topology
/// guard (strictly convex, consistently wound,
/// non-collapsed). Invalid targets clamp to the
/// largest valid point along the press-to-cursor
/// segment; None when even the press quad is invalid
/// and the target does not heal it.
pub(crate) fn distort_quad(
    original: Quad,
    corner: usize,
    cursor_image: [f32; 2],
    scale: f32,
    shift_lock: bool,
) -> Option<Quad> {
    if corner >= 4 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    if !cursor_image[0].is_finite() || !cursor_image[1].is_finite() {
        return None;
    }
    let reference = original.ordered();
    let reference_sign = quad_winding(reference);
    let (min_len, min_area) = distort_floors(reference, MIN_BOX_EDGE / scale);
    let start = reference[corner];
    let mut target = cursor_image;
    if shift_lock {
        let (dx, dy) = constrain_corner_delta(target[0] - start[0], target[1] - start[1]);
        target = [start[0] + dx, start[1] + dy];
    }
    let mut candidate = reference;
    candidate[corner] = target;
    if distort_valid(candidate, reference_sign, min_len, min_area) {
        return Some(Quad { points: candidate });
    }
    if !distort_valid(reference, reference_sign, min_len, min_area) {
        return None;
    }
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        let mut probe = reference;
        probe[corner] = [
            start[0] + (target[0] - start[0]) * mid,
            start[1] + (target[1] - start[1]) * mid,
        ];
        if distort_valid(probe, reference_sign, min_len, min_area) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if lo <= 0.0 {
        return None;
    }
    let mut clamped = reference;
    clamped[corner] = [
        start[0] + (target[0] - start[0]) * lo,
        start[1] + (target[1] - start[1]) * lo,
    ];
    if distort_valid(clamped, reference_sign, min_len, min_area) {
        Some(Quad { points: clamped })
    } else {
        None
    }
}

/// Edge skew result (legacy skew_quad): both corners of
/// the ordered edge translate by the press-to-cursor
/// delta, round-tripped through the quad-local frame
/// (the rotated-rect angle, else the average
/// top/bottom edge direction) so the shear follows
/// quad rotation, optionally axis-locked by Shift in
/// that frame, under the same topology guard as
/// distort.
pub(crate) fn skew_quad(
    original: Quad,
    handle: ResizeHandle,
    press_image: [f32; 2],
    cursor_image: [f32; 2],
    scale: f32,
    shift_lock: bool,
) -> Option<Quad> {
    let edge = handle.edge()?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    if !press_image[0].is_finite()
        || !press_image[1].is_finite()
        || !cursor_image[0].is_finite()
        || !cursor_image[1].is_finite()
    {
        return None;
    }
    let reference = original.ordered();
    let (a, b) = match edge {
        0 => (0, 1),
        1 => (1, 2),
        2 => (2, 3),
        3 => (3, 0),
        _ => return None,
    };
    let angle = match rotated_rect_geometry(reference) {
        Some((_, _, _, angle)) => angle,
        None => {
            let top_dx = reference[1][0] - reference[0][0];
            let top_dy = reference[1][1] - reference[0][1];
            let bot_dx = reference[2][0] - reference[3][0];
            let bot_dy = reference[2][1] - reference[3][1];
            let avg_dx = (top_dx + bot_dx) * 0.5;
            let avg_dy = (top_dy + bot_dy) * 0.5;
            if avg_dx.abs() < f32::EPSILON && avg_dy.abs() < f32::EPSILON {
                top_dy.atan2(top_dx)
            } else {
                avg_dy.atan2(avg_dx)
            }
        }
    };
    let (sin, cos) = angle.sin_cos();
    let dx = cursor_image[0] - press_image[0];
    let dy = cursor_image[1] - press_image[1];
    let (local_dx, local_dy) = {
        let ldx = dx * cos + dy * sin;
        let ldy = -dx * sin + dy * cos;
        if shift_lock {
            constrain_skew_local(ldx, ldy)
        } else {
            (ldx, ldy)
        }
    };
    let eff_dx = local_dx * cos - local_dy * sin;
    let eff_dy = local_dx * sin + local_dy * cos;
    let reference_sign = quad_winding(reference);
    let (min_len, min_area) = distort_floors(reference, MIN_BOX_EDGE / scale);
    let apply = |t: f32| -> [[f32; 2]; 4] {
        let mut out = reference;
        out[a] = [reference[a][0] + eff_dx * t, reference[a][1] + eff_dy * t];
        out[b] = [reference[b][0] + eff_dx * t, reference[b][1] + eff_dy * t];
        out
    };
    let candidate = apply(1.0);
    if distort_valid(candidate, reference_sign, min_len, min_area) {
        return Some(Quad { points: candidate });
    }
    if !distort_valid(reference, reference_sign, min_len, min_area) {
        return None;
    }
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if distort_valid(apply(mid), reference_sign, min_len, min_area) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if lo <= 0.0 {
        return None;
    }
    let clamped = apply(lo);
    if distort_valid(clamped, reference_sign, min_len, min_area) {
        Some(Quad { points: clamped })
    } else {
        None
    }
}

/// Signed double area (positive for TL/TR/BR/BL order).
/// Zero means flat (legacy quad_area2).
fn quad_area2(points: [[f32; 2]; 4]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..4 {
        let [x0, y0] = points[i];
        let [x1, y1] = points[(i + 1) % 4];
        sum += x0 * y1 - x1 * y0;
    }
    sum
}

/// Winding of the press quad; defaults to +1 for a
/// degenerate press so the convexity test still has a
/// reference direction (legacy quad_winding).
fn quad_winding(points: [[f32; 2]; 4]) -> f32 {
    let area2 = quad_area2(points);
    if area2 > 1e-6 {
        1.0
    } else if area2 < -1e-6 {
        -1.0
    } else {
        1.0
    }
}

/// Collapse floors in image px. Adaptive so tiny OCR
/// boxes (already smaller than MIN_BOX_EDGE/scale)
/// stay distortable down to half their press size
/// instead of freezing on grab (legacy
/// distort_floors).
fn distort_floors(press: [[f32; 2]; 4], min_edge: f32) -> (f32, f32) {
    let mut smallest = f32::INFINITY;
    for i in 0..4 {
        let [x0, y0] = press[i];
        let [x1, y1] = press[(i + 1) % 4];
        if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() {
            smallest = smallest.min((x1 - x0).hypot(y1 - y0));
        }
    }
    let min_len = if smallest.is_finite() {
        min_edge.min(smallest * 0.5).max(1.0)
    } else {
        min_edge.max(1.0)
    };
    (min_len, min_len * min_len)
}

/// Strictly convex, consistently wound, non-collapsed.
/// One test rejects bow-ties (mixed cross signs),
/// concave darts, flipped winding, and lines (legacy
/// distort_valid).
fn distort_valid(points: [[f32; 2]; 4], reference_sign: f32, min_len: f32, min_area: f32) -> bool {
    for p in points {
        if !p[0].is_finite() || !p[1].is_finite() {
            return false;
        }
    }
    for i in 0..4 {
        let [x0, y0] = points[i];
        let [x1, y1] = points[(i + 1) % 4];
        if ((x1 - x0).hypot(y1 - y0)) < min_len {
            return false;
        }
    }
    if quad_area2(points) * reference_sign <= min_area {
        return false;
    }
    for i in 0..4 {
        let [x0, y0] = points[i];
        let [x1, y1] = points[(i + 1) % 4];
        let [x2, y2] = points[(i + 2) % 4];
        let cross = (x1 - x0) * (y2 - y1) - (y1 - y0) * (x2 - x1);
        if cross * reference_sign <= 1e-6 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, Quad};
    use gpui_kit::{Bounds, Modifiers, Pixels, Point, point, px, size};

    use super::{
        HandleTransform, TransformInput, TransformOutcome, TransformSeed, constrain_corner_delta,
        constrain_skew_local, delta_angle, distort_quad, handle_transform, rotated_quad, skew_quad,
    };
    use crate::features::project::viewer::handles::GradientField;
    use crate::features::project::viewer::hit_test::ResizeHandle;

    fn pt(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: pt(x, y),
            size: size(px(w), px(h)),
        }
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    fn approx_tol(actual: f32, expected: f32, tol: f32) -> bool {
        (actual - expected).abs() <= tol
    }

    fn seed(quad: Quad, tile: Bounds<Pixels>, source_width: f32) -> TransformSeed {
        TransformSeed {
            page_index: 0,
            id: EntryId(7),
            quad,
            tile_bounds: tile,
            source_width,
            gradient_box: None,
        }
    }

    /// All four edge crosses share the positive sign
    /// (strictly convex TL/TR/BR/BL quad).
    fn convex(points: [[f32; 2]; 4]) -> bool {
        (0..4).all(|i| {
            let [x0, y0] = points[i];
            let [x1, y1] = points[(i + 1) % 4];
            let [x2, y2] = points[(i + 2) % 4];
            (x1 - x0) * (y2 - y1) - (y1 - y0) * (x2 - x1) > 0.0
        })
    }

    fn command() -> Modifiers {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }

    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Modifiers::default()
        }
    }

    /// Command routing (legacy mod.rs): corner handles
    /// distort, edge handles skew, both only under the
    /// command modifier (control or platform).
    #[test]
    fn handle_transform_routes_by_modifier_and_handle_kind() {
        assert_eq!(
            handle_transform(ResizeHandle::NW, command()),
            Some(HandleTransform::Distort { corner: 0 })
        );
        assert_eq!(
            handle_transform(
                ResizeHandle::SE,
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                }
            ),
            Some(HandleTransform::Distort { corner: 2 })
        );
        assert_eq!(
            handle_transform(ResizeHandle::N, command()),
            Some(HandleTransform::Skew {
                handle: ResizeHandle::N
            })
        );
        assert_eq!(
            handle_transform(ResizeHandle::NW, Modifiers::default()),
            None
        );
        assert_eq!(handle_transform(ResizeHandle::N, shift()), None);
    }

    /// delta_angle oracles (legacy): clockwise quarter
    /// turn is +90 degrees in y-down window space,
    /// Shift snaps a 7-degree move to 0, and a
    /// near-full turn wraps.
    #[test]
    fn delta_angle_matches_legacy_oracles() {
        let center = pt(200.0, 150.0);
        let quarter = delta_angle(center, pt(200.0, 100.0), pt(300.0, 150.0), false);
        assert!(
            approx_tol(quarter, std::f32::consts::FRAC_PI_2, 1e-4),
            "quarter turn {quarter}"
        );
        let rad = (-83.0f32).to_radians();
        let near = pt(200.0 + 100.0 * rad.cos(), 150.0 + 100.0 * rad.sin());
        let snapped = delta_angle(center, pt(200.0, 100.0), near, true);
        assert!(approx(snapped, 0.0), "7 degrees snaps to 0: {snapped}");
        let unsnapped = delta_angle(center, pt(200.0, 100.0), near, false);
        assert!(approx_tol(unsnapped, 7.0f32.to_radians(), 1e-3));
    }

    /// rotated_quad: a 90-degree pointer swing rotates
    /// every corner about the image centroid (TL lands
    /// where the legacy Quad::rotate puts it).
    #[test]
    fn rotated_quad_rotates_about_the_centroid() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let rotated = rotated_quad(
            quad,
            [200.0, 150.0],
            pt(200.0, 150.0),
            pt(200.0, 100.0),
            pt(300.0, 150.0),
            false,
        );
        assert!(
            approx(rotated.points[0][0], 250.0),
            "TL x {}",
            rotated.points[0][0]
        );
        assert!(
            approx(rotated.points[0][1], 50.0),
            "TL y {}",
            rotated.points[0][1]
        );
        // Edge lengths survive rotation.
        for i in 0..4 {
            let [x0, y0] = quad.points[i];
            let [x1, y1] = quad.points[(i + 1) % 4];
            let [rx0, ry0] = rotated.points[i];
            let [rx1, ry1] = rotated.points[(i + 1) % 4];
            let before = (x1 - x0).hypot(y1 - y0);
            let after = (rx1 - rx0).hypot(ry1 - ry0);
            assert!(approx(after, before), "edge {i} length preserved");
        }
    }

    /// constrain helpers (legacy oracles): corner zones
    /// at 22.5/67.5 degrees, skew keeps the dominant
    /// local axis.
    #[test]
    fn constrain_helpers_match_legacy_zones() {
        assert_eq!(constrain_corner_delta(60.0, 10.0), (60.0, 0.0));
        assert_eq!(constrain_corner_delta(10.0, 60.0), (0.0, 60.0));
        assert_eq!(constrain_corner_delta(60.0, 50.0), (60.0, 60.0));
        assert_eq!(constrain_corner_delta(-30.0, -40.0), (-40.0, -40.0));
        assert_eq!(constrain_corner_delta(0.0, 0.0), (0.0, 0.0));
        assert_eq!(constrain_skew_local(30.0, 40.0), (0.0, 40.0));
        assert_eq!(constrain_skew_local(-30.0, 10.0), (-30.0, 0.0));
        assert_eq!(
            constrain_skew_local(10.0, -10.0),
            (10.0, 0.0),
            "ties go horizontal"
        );
    }

    /// Distort moves only the dragged corner to the
    /// cursor (image space); the other three corners
    /// stay bit-identical.
    #[test]
    fn distort_quad_moves_only_the_dragged_corner() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = distort_quad(quad, 0, [80.0, 90.0], 0.5, false).expect("valid distort");
        assert_eq!(out.points[0], [80.0, 90.0]);
        assert_eq!(out.points[1], quad.points[1]);
        assert_eq!(out.points[2], quad.points[2]);
        assert_eq!(out.points[3], quad.points[3]);
        assert!(convex(out.points));
        assert_eq!(
            distort_quad(quad, 4, [0.0, 0.0], 1.0, false),
            None,
            "corner 4 refused"
        );
        assert_eq!(
            distort_quad(quad, 0, [0.0, 0.0], 0.0, false),
            None,
            "zero scale refused"
        );
    }

    /// Distort Shift lock (legacy): a mostly-horizontal
    /// corner delta zeroes dy before the guard.
    #[test]
    fn distort_quad_shift_locks_the_corner_delta() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = distort_quad(quad, 0, [160.0, 110.0], 1.0, true).expect("valid distort");
        assert_eq!(out.points[0], [160.0, 100.0]);
    }

    /// Degenerate distort targets clamp instead of
    /// committing a bow-tie or a flipped quad: dragging
    /// the TL corner past the opposite edge lands on
    /// the largest convex point along the segment.
    #[test]
    fn distort_quad_clamps_degenerate_targets() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = distort_quad(quad, 0, [400.0, 150.0], 0.5, false).expect("clamped distort");
        assert!(
            convex(out.points),
            "clamped quad stays convex: {:?}",
            out.points
        );
        assert!(
            out.points[0][0] < out.points[1][0],
            "dragged corner stays left of TR: {:?}",
            out.points[0]
        );
        // Collapsing a corner onto its edge midpoint also
        // clamps (edge-length floor), never a line.
        let flat = distort_quad(quad, 0, [200.0, 100.0], 0.5, false).expect("clamped distort");
        assert!(convex(flat.points), "flat target clamped convex");
    }

    /// Skew translates exactly the dragged edge pair by
    /// the press-to-cursor delta; the opposite edge is
    /// untouched (legacy skew_quad on an upright quad).
    #[test]
    fn skew_quad_moves_only_the_dragged_edge() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = skew_quad(
            quad,
            ResizeHandle::N,
            [200.0, 100.0],
            [230.0, 100.0],
            1.0,
            false,
        )
        .expect("valid skew");
        assert_eq!(out.points[0], [130.0, 100.0]);
        assert_eq!(out.points[1], [330.0, 100.0]);
        assert_eq!(out.points[2], quad.points[2]);
        assert_eq!(out.points[3], quad.points[3]);
        // A corner handle has no edge to skew.
        assert_eq!(
            skew_quad(quad, ResizeHandle::NW, [0.0, 0.0], [10.0, 0.0], 1.0, false),
            None
        );
    }

    /// Skew Shift lock keeps the dominant quad-local
    /// axis (legacy Ctrl+Shift skew): a (30, 40) drag on
    /// an upright quad shears only vertically.
    #[test]
    fn skew_quad_shift_locks_to_the_local_axis() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = skew_quad(
            quad,
            ResizeHandle::N,
            [200.0, 100.0],
            [230.0, 140.0],
            1.0,
            true,
        )
        .expect("valid skew");
        assert_eq!(out.points[0], [100.0, 140.0]);
        assert_eq!(out.points[1], [300.0, 140.0]);
        assert_eq!(out.points[2], quad.points[2]);
        assert_eq!(out.points[3], quad.points[3]);
    }

    /// Degenerate skew targets clamp to the largest
    /// valid shear along the segment (legacy topology
    /// guard), never a flipped quad.
    #[test]
    fn skew_quad_clamps_degenerate_targets() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let out = skew_quad(
            quad,
            ResizeHandle::N,
            [200.0, 100.0],
            [200.0, 600.0],
            1.0,
            false,
        )
        .expect("clamped skew");
        assert!(
            convex(out.points),
            "clamped skew stays convex: {:?}",
            out.points
        );
        assert_eq!(out.points[2], quad.points[2], "opposite edge fixed");
        assert_eq!(out.points[3], quad.points[3], "opposite edge fixed");
    }

    /// Acceptance: distort lands on the same image quad
    /// at two zooms through the machine (the move_resize
    /// zoom-invariance pattern).
    #[test]
    fn distort_is_zoom_invariant_through_the_machine() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let mut results = Vec::new();
        for (tile_width, press, current) in [
            (500.0f32, pt(50.0, 50.0), pt(40.0, 45.0)),
            (2000.0f32, pt(200.0, 200.0), pt(160.0, 180.0)),
        ] {
            let tile = bounds(0.0, 0.0, tile_width, tile_width);
            let mut drag = TransformInput::new();
            assert!(drag.begin_distort(seed(quad, tile, 1000.0), 0, press));
            assert!(drag.update(current, Modifiers::default()));
            let outcome = drag
                .finish(current, Modifiers::default())
                .expect("one commit");
            match outcome {
                TransformOutcome::Transformed { quad, .. } => results.push(quad),
                other => panic!("expected Transformed, got {other:?}"),
            }
            assert!(
                drag.finish(current, Modifiers::default()).is_none(),
                "finish hands out once"
            );
        }
        assert_eq!(results[0], results[1], "one image result at both zooms");
        assert_eq!(results[0].points[0], [80.0, 90.0]);
        assert!(approx(results[0].points[1][0], 300.0));
    }

    /// Rotate lifecycle: preview-only mid-drag, one
    /// commit at release carrying the preview quad, a
    /// drag back to the press point commits nothing,
    /// and a sub-threshold release is not a drag.
    #[test]
    fn rotate_lifecycle_commits_once_at_release() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(0.0, 0.0, 1000.0, 1000.0);
        let mut drag = TransformInput::new();
        assert!(drag.begin_rotate(seed(quad, tile, 1000.0), pt(200.0, 134.0)));
        assert!(
            !drag.update(pt(201.0, 135.0), Modifiers::default()),
            "1px stays pending"
        );
        assert!(
            drag.update(pt(300.0, 150.0), Modifiers::default()),
            "swing starts"
        );
        let preview = drag
            .active()
            .and_then(|a| a.quad_preview())
            .expect("preview");
        assert_eq!(preview.0, EntryId(7));
        assert!(
            approx(preview.1.points[0][0], 250.0),
            "preview TL x {}",
            preview.1.points[0][0]
        );
        assert!(
            approx(preview.1.points[0][1], 50.0),
            "preview TL y {}",
            preview.1.points[0][1]
        );
        let outcome = drag
            .finish(pt(300.0, 150.0), Modifiers::default())
            .expect("one commit at release");
        assert_eq!(
            outcome,
            TransformOutcome::Transformed {
                page_index: 0,
                id: EntryId(7),
                quad: preview.1,
            }
        );
        assert!(
            drag.finish(pt(300.0, 150.0), Modifiers::default())
                .is_none()
        );

        // Drag out and back to the press point: started,
        // but the quad equals the press quad, so no commit.
        let mut drag = TransformInput::new();
        assert!(drag.begin_rotate(seed(quad, tile, 1000.0), pt(200.0, 134.0)));
        assert!(drag.update(pt(300.0, 150.0), Modifiers::default()));
        assert!(drag.update(pt(200.0, 134.0), Modifiers::default()));
        assert!(
            drag.finish(pt(200.0, 134.0), Modifiers::default())
                .is_none(),
            "unchanged rotation commits nothing"
        );

        // Sub-threshold press/release: no outcome at all.
        let mut drag = TransformInput::new();
        assert!(drag.begin_rotate(seed(quad, tile, 1000.0), pt(200.0, 134.0)));
        assert!(
            drag.finish(pt(200.0, 134.0), Modifiers::default())
                .is_none()
        );
    }

    /// Gradient lifecycle (legacy relative mapping):
    /// grabbing the end stop below the centre and
    /// swinging to the right of the centre turns angle
    /// 180 to 90, preview-only until release, one commit
    /// with the field, and the drop radius caches as
    /// the rest factor (twice the edge distance = 2.0).
    #[test]
    fn gradient_lifecycle_commits_once_at_release() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(0.0, 0.0, 1000.0, 1000.0);
        let box_bounds = bounds(10.0, 20.0, 200.0, 100.0);
        let mut gradient_seed = seed(quad, tile, 1000.0);
        gradient_seed.gradient_box = Some(box_bounds);

        let mut drag = TransformInput::new();
        // End stop at angle 180 sits at centre + (0, 50).
        assert!(drag.begin_gradient(
            gradient_seed,
            GradientField::Fill,
            180.0,
            1,
            pt(110.0, 120.0)
        ));
        assert!(
            !drag.update(pt(111.0, 120.0), Modifiers::default()),
            "1px stays pending"
        );
        assert!(
            drag.update(pt(310.0, 70.0), Modifiers::default()),
            "swing starts"
        );
        let preview = drag
            .active()
            .and_then(|a| a.gradient_preview())
            .expect("gradient preview");
        assert_eq!(preview.0, EntryId(7));
        assert_eq!(preview.1, GradientField::Fill);
        assert!(approx(preview.2, 90.0), "preview angle {}", preview.2);
        assert!(drag.active().and_then(|a| a.quad_preview()).is_none());
        let outcome = drag
            .finish(pt(310.0, 70.0), Modifiers::default())
            .expect("one gradient commit at release");
        assert_eq!(
            outcome,
            TransformOutcome::GradientAngle {
                page_index: 0,
                id: EntryId(7),
                field: GradientField::Fill,
                angle: 90.0,
            }
        );
        assert!(drag.finish(pt(310.0, 70.0), Modifiers::default()).is_none());
        // Drop radius 200px at edge distance 100px, well
        // inside the 1000px tile frame: rest factor 2.0.
        let factor = drag.gradient_rest_factor(0, EntryId(7), GradientField::Fill);
        assert!(approx(factor, 2.0), "rest factor {factor}");
        assert!(approx(
            drag.gradient_rest_factor(0, EntryId(7), GradientField::Stroke),
            1.0
        ));

        // Shift snaps the preview (and the commit) to 15
        // degrees: pointer at 100 degrees is a +10 delta
        // on 180, snapping 190 to 195.
        let mut drag = TransformInput::new();
        assert!(drag.begin_gradient(
            gradient_seed,
            GradientField::Background,
            180.0,
            1,
            pt(110.0, 120.0)
        ));
        let rad = 100.0f32.to_radians();
        let swing = pt(110.0 + 100.0 * rad.cos(), 70.0 + 100.0 * rad.sin());
        assert!(drag.update(swing, shift()));
        let outcome = drag.finish(swing, shift()).expect("snapped commit");
        match outcome {
            TransformOutcome::GradientAngle { field, angle, .. } => {
                assert_eq!(field, GradientField::Background);
                assert!(approx(angle, 195.0), "snapped angle {angle}");
            }
            other => panic!("expected GradientAngle, got {other:?}"),
        }

        // Sub-threshold release commits nothing and does
        // not touch the rest factor.
        let mut drag = TransformInput::new();
        assert!(drag.begin_gradient(
            gradient_seed,
            GradientField::Fill,
            180.0,
            1,
            pt(110.0, 120.0)
        ));
        assert!(
            drag.finish(pt(110.0, 120.0), Modifiers::default())
                .is_none()
        );
        assert!(approx(
            drag.gradient_rest_factor(0, EntryId(7), GradientField::Fill),
            1.0
        ));
    }

    /// Unchanged distort commits nothing: a drag that
    /// returns the corner to its press point finishes
    /// with the press quad, so the machine hands out no
    /// outcome (the degenerate-rejection acceptance).
    #[test]
    fn unchanged_distort_commits_nothing() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(0.0, 0.0, 1000.0, 1000.0);
        let mut drag = TransformInput::new();
        assert!(drag.begin_distort(seed(quad, tile, 1000.0), 0, pt(100.0, 100.0)));
        assert!(drag.update(pt(80.0, 90.0), Modifiers::default()));
        assert!(drag.update(pt(100.0, 100.0), Modifiers::default()));
        assert!(
            drag.finish(pt(100.0, 100.0), Modifiers::default())
                .is_none()
        );
        // A second begin while active is refused.
        let mut drag = TransformInput::new();
        assert!(drag.begin_rotate(seed(quad, tile, 1000.0), pt(200.0, 134.0)));
        assert!(!drag.begin_rotate(seed(quad, tile, 1000.0), pt(200.0, 134.0)));
        assert!(drag.cancel());
        assert!(drag.active().is_none());
    }
}
