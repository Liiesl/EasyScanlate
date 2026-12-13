//! Entry move/resize drags (issue #141, plan 7.4): the
//! retained drag machine for dragging a selected entry
//! by its body (move) or one of its eight resize handles,
//! stored in ViewerState beside PointerInput (input.rs)
//! and ManualInput (interaction/manual.rs), driven by
//! the element listeners the same way.
//!
//! The pure motion maths ports the legacy viewer
//! (ui/src/main_area/viewer/motion.rs drag_grab/drag_quad
//! and resize_quad, geometry.rs rotated_rect_geometry)
//! to window-space inputs: the element resolves the
//! press to a seed (image-space quad, tile rect, source
//! width) at prepaint, this machine converts every
//! pointer position back to image space through the tile
//! scale, so a drag lands on the same image quad at any
//! zoom. The canvas align snap and its pink guides port
//! with the maths (P8 visual VW-07, align.rs); the Shift
//! axis lock and Alt/Shift resize modifiers port as before.
//!
//! Commit rule (acceptance): the in-flight quad lives
//! only here, as a live preview the element substitutes
//! for the snapshot quad while painting. The model
//! updates exactly once per drag, at release: finish
//! hands the outcome out once and the element emits one
//! MoveResizeEvent, which the editor applies through
//! ProjectModel::set_view_quad (the domain EntryMoved
//! event, legacy parity for move and resize alike).
//! A press released before the drag threshold is a
//! click (selection), emitting no quad at all. The click
//! keeps the platform press count, so a body double-click
//! still reaches the editor's inline-edit subscriber
//! (P8 visual VW-08).

use easyscanlate_model::{EntryId, Quad};
use gpui_kit::{Bounds, EventEmitter, Modifiers, Pixels, Point, px};

use super::super::align::{self, AxisLockGuide};
use super::super::hit_test::ResizeHandle;
use super::super::input::DRAG_THRESHOLD;
use super::super::state::ViewerState;

/// Smallest box edge allowed while resizing, in window
/// px (legacy MIN_BOX_EDGE). Converted to image px
/// through the tile scale at resize time, so the floor
/// is the same physical size at every zoom.
pub const MIN_BOX_EDGE: f32 = 6.0;

/// Semantic events emitted by ViewerState for entry
/// selection and finished move/resize drags (plan 7.4:
/// events replace the legacy callback closures; the
/// editor subscribes and owns selection plus the model
/// commit). EntryMoved/EntryResized fire exactly once
/// per finished drag, never per move frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveResizeEvent {
    EntryClicked {
        page_index: usize,
        id: EntryId,
    },
    EntryMoved {
        page_index: usize,
        id: EntryId,
        quad: Quad,
    },
    EntryResized {
        page_index: usize,
        id: EntryId,
        handle: ResizeHandle,
        quad: Quad,
    },
}

impl EventEmitter<MoveResizeEvent> for ViewerState {}

/// Which gesture an active drag belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveResizeKind {
    Move,
    Resize(ResizeHandle),
}

/// Press-time seed the element resolves from its
/// prepaint state: the entry's committed image-space
/// quad plus the tile rect and source width that map
/// window points back to image points. Window-space
/// geometry is re-derived per frame by the element;
/// this seed is the drag's fixed frame of reference,
/// so a scroll mid-drag cannot shift the grab point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveResizeSeed {
    pub page_index: usize,
    pub id: EntryId,
    pub quad: Quad,
    pub tile_bounds: Bounds<Pixels>,
    pub source_width: f32,
}

/// One in-flight move/resize drag in window coordinates
/// (press point) with image-space quads (original at
/// press, current preview). The preview quad is what
/// the element paints and hit-tests mid-drag; it is
/// committed to the model only by finishing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveMoveResize {
    page_index: usize,
    id: EntryId,
    kind: MoveResizeKind,
    press: Point<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    original: Quad,
    current: Quad,
    started: bool,
    /// Platform press count from the mouse-down that started
    /// this gesture (single click vs double-click second press).
    click_count: usize,
    /// Canvas snap line (tile-local view x) resolved on
    /// the last move, None when not snapped (P8 VW-07).
    align_guide_x: Option<Pixels>,
    /// Shift axis lock resolved on the last move, None
    /// when Shift is not held (P8 VW-07).
    axis_lock: Option<AxisLockGuide>,
}

impl ActiveMoveResize {
    // test/diagnostic reads
    pub fn page_index(&self) -> usize {
        self.page_index
    }

    pub fn id(&self) -> EntryId {
        self.id
    }

    // test/diagnostic reads
    pub fn kind(&self) -> MoveResizeKind {
        self.kind
    }

    /// Live preview quad (image space): the committed
    /// quad until the threshold crosses, the drag
    /// result after.
    pub fn current_quad(&self) -> Quad {
        self.current
    }

    /// Canvas snap guide (tile-local view x) resolved on
    /// the last move, or None when nothing snapped.
    pub fn align_guide(&self) -> Option<Pixels> {
        self.align_guide_x
    }

    /// Shift axis-lock guide (tile-local view) resolved on
    /// the last move, or None when Shift is not held.
    pub fn axis_lock_guide(&self) -> Option<AxisLockGuide> {
        self.axis_lock
    }

    /// The press-time tile frame (window space): paint
    /// matches its pane column for the guide segments.
    pub fn tile_bounds(&self) -> Bounds<Pixels> {
        self.tile_bounds
    }

    // test/diagnostic reads
    pub fn is_started(&self) -> bool {
        self.started
    }
}

/// The result of one finished press, handed out exactly
/// once by finish. The element maps it to the emitted
/// MoveResizeEvent; a finished drag whose quad never
/// changed hands out None instead (no model write).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveResizeOutcome {
    Click {
        page_index: usize,
        id: EntryId,
        /// Platform press count (1 for a single click, 2 for
        /// the second press of a double-click). The element
        /// forwards the double-click to the inline editor.
        click_count: usize,
    },
    Moved {
        page_index: usize,
        id: EntryId,
        quad: Quad,
    },
    Resized {
        page_index: usize,
        id: EntryId,
        handle: ResizeHandle,
        quad: Quad,
    },
}

impl MoveResizeOutcome {
    pub fn event(self) -> MoveResizeEvent {
        match self {
            Self::Click { page_index, id, .. } => MoveResizeEvent::EntryClicked { page_index, id },
            Self::Moved {
                page_index,
                id,
                quad,
            } => MoveResizeEvent::EntryMoved {
                page_index,
                id,
                quad,
            },
            Self::Resized {
                page_index,
                id,
                handle,
                quad,
            } => MoveResizeEvent::EntryResized {
                page_index,
                id,
                handle,
                quad,
            },
        }
    }
}

/// Uniform tile scale (window px per image px) for one
/// tile rect, or None for an unusable source width or
/// tile (the resolve_entry_region guard, hit_test.rs).
pub fn tile_scale(tile_bounds: Bounds<Pixels>, source_width: f32) -> Option<f32> {
    let tile_width = f32::from(tile_bounds.size.width);
    if !source_width.is_finite() || source_width <= 0.0 || tile_width <= 0.0 {
        return None;
    }
    Some(tile_width / source_width)
}

/// Window-space point to image space through one tile
/// rect (legacy drag_grab/drag_quad conversion): tile
/// origin removed, divided by the uniform scale. The
/// inverse of hit_test::resolve_entry_region placement.
pub fn window_to_image(
    position: Point<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
) -> Option<[f32; 2]> {
    let scale = tile_scale(tile_bounds, source_width)?;
    Some([
        (f32::from(position.x) - f32::from(tile_bounds.origin.x)) / scale,
        (f32::from(position.y) - f32::from(tile_bounds.origin.y)) / scale,
    ])
}

/// Shift axis-lock orientation (legacy drag_quad): true
/// when the vertical window travel dominates, so X is
/// frozen and the drag runs vertically.
pub fn shift_locks_vertical(press_window: Point<Pixels>, current_window: Point<Pixels>) -> bool {
    let travel_x = f32::from(current_window.x) - f32::from(press_window.x);
    let travel_y = f32::from(current_window.y) - f32::from(press_window.y);
    travel_y.abs() > travel_x.abs()
}

/// Move result (legacy drag_quad): the original quad
/// translated by the image-space press-to-current delta.
/// Shift locks to the dominant window-space axis measured
/// from the press point (horizontal travel keeps the press
/// row, vertical keeps the press column), as legacy. The
/// canvas align snap is applied by the move update on the
/// resulting box (align.rs).
pub fn moved_quad(
    original: Quad,
    press_image: [f32; 2],
    current_image: [f32; 2],
    press_window: Point<Pixels>,
    current_window: Point<Pixels>,
    modifiers: Modifiers,
) -> Quad {
    let mut dx = current_image[0] - press_image[0];
    let mut dy = current_image[1] - press_image[1];
    if modifiers.shift {
        if shift_locks_vertical(press_window, current_window) {
            dx = 0.0;
        } else {
            dy = 0.0;
        }
    }
    original.translate(dx, dy)
}

/// Edge/rotation angle of a true rotated rectangle in
/// ordered points (legacy geometry::rotated_rect_geometry
/// validation: opposite edges match within 5% and the
/// corner dot product is within 5% of orthogonal).
/// None for skewed/free quads, whose resize falls back
/// to the average top/bottom edge direction (legacy).
fn rotated_rect_angle(ordered: [[f32; 2]; 4]) -> Option<f32> {
    let top = [ordered[1][0] - ordered[0][0], ordered[1][1] - ordered[0][1]];
    let bottom = [ordered[2][0] - ordered[3][0], ordered[2][1] - ordered[3][1]];
    let left = [ordered[3][0] - ordered[0][0], ordered[3][1] - ordered[0][1]];
    let right = [ordered[2][0] - ordered[1][0], ordered[2][1] - ordered[1][1]];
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
    Some(top[1].atan2(top[0]))
}

/// Resize result (legacy resize_quad): the dragged
/// handle edges follow the cursor in the quad-local
/// (unrotated) frame, every edge floored at
/// MIN_BOX_EDGE/scale, then the local box maps back
/// onto the quad points so rotation and skew survive.
/// Alt resizes from the centre, Shift preserves the
/// press aspect ratio, both as legacy. Computed from
/// the press-time quad on every call: repeated moves
/// never accumulate error.
pub fn resized_quad(
    original: Quad,
    handle: ResizeHandle,
    cursor_image: [f32; 2],
    scale: f32,
    modifiers: Modifiers,
) -> Option<Quad> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let (left, right, top, bottom) = match handle {
        ResizeHandle::NW => (true, false, true, false),
        ResizeHandle::N => (false, false, true, false),
        ResizeHandle::NE => (false, true, true, false),
        ResizeHandle::E => (false, true, false, false),
        ResizeHandle::SE => (false, true, false, true),
        ResizeHandle::S => (false, false, false, true),
        ResizeHandle::SW => (true, false, false, true),
        ResizeHandle::W => (true, false, false, false),
    };
    let min_edge = MIN_BOX_EDGE / scale;
    let ordered = original.ordered();

    let angle = rotated_rect_angle(ordered).unwrap_or_else(|| {
        let top_dx = ordered[1][0] - ordered[0][0];
        let top_dy = ordered[1][1] - ordered[0][1];
        let bot_dx = ordered[2][0] - ordered[3][0];
        let bot_dy = ordered[2][1] - ordered[3][1];
        let avg_dx = (top_dx + bot_dx) * 0.5;
        let avg_dy = (top_dy + bot_dy) * 0.5;
        if avg_dx.abs() < f32::EPSILON && avg_dy.abs() < f32::EPSILON {
            top_dy.atan2(top_dx)
        } else {
            avg_dy.atan2(avg_dx)
        }
    });

    let center = [
        (ordered[0][0] + ordered[1][0] + ordered[2][0] + ordered[3][0]) / 4.0,
        (ordered[0][1] + ordered[1][1] + ordered[2][1] + ordered[3][1]) / 4.0,
    ];
    let (sin, cos) = angle.sin_cos();
    let rotate = |p: [f32; 2], s: f32, c: f32| -> [f32; 2] {
        let dx = p[0] - center[0];
        let dy = p[1] - center[1];
        [center[0] + dx * c - dy * s, center[1] + dx * s + dy * c]
    };

    let local_points: [[f32; 2]; 4] = ordered.map(|p| rotate(p, -sin, cos));
    let mut min_lx = f32::INFINITY;
    let mut min_ly = f32::INFINITY;
    let mut max_lx = f32::NEG_INFINITY;
    let mut max_ly = f32::NEG_INFINITY;
    for p in local_points {
        min_lx = min_lx.min(p[0]);
        min_ly = min_ly.min(p[1]);
        max_lx = max_lx.max(p[0]);
        max_ly = max_ly.max(p[1]);
    }
    let old_local = [min_lx, min_ly, max_lx, max_ly];
    if (max_lx - min_lx).abs() < f32::EPSILON || (max_ly - min_ly).abs() < f32::EPSILON {
        let start = original.bounds();
        let [mut min_x, mut min_y, mut max_x, mut max_y] = start;
        if left {
            min_x = cursor_image[0].min(max_x - min_edge);
        }
        if right {
            max_x = cursor_image[0].max(min_x + min_edge);
        }
        if top {
            min_y = cursor_image[1].min(max_y - min_edge);
        }
        if bottom {
            max_y = cursor_image[1].max(min_y + min_edge);
        }
        return Some(original.refit(start, [min_x, min_y, max_x, max_y]));
    }

    let cursor_local = rotate(cursor_image, -sin, cos);
    let mut new_local = old_local;
    if left {
        new_local[0] = cursor_local[0].min(new_local[2] - min_edge);
    }
    if right {
        new_local[2] = cursor_local[0].max(new_local[0] + min_edge);
    }
    if top {
        new_local[1] = cursor_local[1].min(new_local[3] - min_edge);
    }
    if bottom {
        new_local[3] = cursor_local[1].max(new_local[1] + min_edge);
    }

    let centered = modifiers.alt;
    let preserve = modifiers.shift;
    if centered {
        let cx = (old_local[0] + old_local[2]) * 0.5;
        let cy = (old_local[1] + old_local[3]) * 0.5;
        if left || right {
            let hw = (cursor_local[0] - cx).abs().max(min_edge * 0.5);
            new_local[0] = cx - hw;
            new_local[2] = cx + hw;
        }
        if top || bottom {
            let hh = (cursor_local[1] - cy).abs().max(min_edge * 0.5);
            new_local[1] = cy - hh;
            new_local[3] = cy + hh;
        }
    }
    if preserve {
        let old_w = (old_local[2] - old_local[0]).max(f32::EPSILON);
        let old_h = (old_local[3] - old_local[1]).max(f32::EPSILON);
        let new_w = (new_local[2] - new_local[0]).max(f32::EPSILON);
        let new_h = (new_local[3] - new_local[1]).max(f32::EPSILON);
        let is_corner = (left || right) && (top || bottom);
        let is_h = (left || right) && !(top || bottom);
        let is_v = !(left || right) && (top || bottom);
        let mut s = if is_corner {
            let sx0 = new_w / old_w;
            let sy0 = new_h / old_h;
            if (sx0 - 1.0).abs() >= (sy0 - 1.0).abs() {
                sx0
            } else {
                sy0
            }
        } else if is_h {
            new_w / old_w
        } else if is_v {
            new_h / old_h
        } else {
            1.0
        };
        s = s.max(min_edge / old_w).max(min_edge / old_h).max(0.01);
        let nw = old_w * s;
        let nh = old_h * s;
        if is_corner {
            if centered {
                let cx = (old_local[0] + old_local[2]) * 0.5;
                let cy = (old_local[1] + old_local[3]) * 0.5;
                new_local = [cx - nw * 0.5, cy - nh * 0.5, cx + nw * 0.5, cy + nh * 0.5];
            } else {
                if right {
                    new_local[0] = old_local[0];
                    new_local[2] = old_local[0] + nw;
                } else {
                    new_local[2] = old_local[2];
                    new_local[0] = old_local[2] - nw;
                }
                if bottom {
                    new_local[1] = old_local[1];
                    new_local[3] = old_local[1] + nh;
                } else {
                    new_local[3] = old_local[3];
                    new_local[1] = old_local[3] - nh;
                }
            }
        } else if is_h {
            if centered {
                let cx = (old_local[0] + old_local[2]) * 0.5;
                let cy = (old_local[1] + old_local[3]) * 0.5;
                new_local = [cx - nw * 0.5, cy - nh * 0.5, cx + nw * 0.5, cy + nh * 0.5];
            } else {
                if right {
                    new_local[0] = old_local[0];
                    new_local[2] = old_local[0] + nw;
                } else {
                    new_local[2] = old_local[2];
                    new_local[0] = old_local[2] - nw;
                }
                let cy = (old_local[1] + old_local[3]) * 0.5;
                new_local[1] = cy - nh * 0.5;
                new_local[3] = cy + nh * 0.5;
            }
        } else if is_v {
            if centered {
                let cx = (old_local[0] + old_local[2]) * 0.5;
                let cy = (old_local[1] + old_local[3]) * 0.5;
                new_local = [cx - nw * 0.5, cy - nh * 0.5, cx + nw * 0.5, cy + nh * 0.5];
            } else {
                if bottom {
                    new_local[1] = old_local[1];
                    new_local[3] = old_local[1] + nh;
                } else {
                    new_local[3] = old_local[3];
                    new_local[1] = old_local[3] - nh;
                }
                let cx = (old_local[0] + old_local[2]) * 0.5;
                new_local[0] = cx - nw * 0.5;
                new_local[2] = cx + nw * 0.5;
            }
        }
    }

    let sx = (new_local[2] - new_local[0]) / (old_local[2] - old_local[0]).max(f32::EPSILON);
    let sy = (new_local[3] - new_local[1]) / (old_local[3] - old_local[1]).max(f32::EPSILON);

    let new_local_points: [[f32; 2]; 4] = std::array::from_fn(|i| {
        let [x, y] = local_points[i];
        let nx = new_local[0] + (x - old_local[0]) * sx;
        let ny = new_local[1] + (y - old_local[1]) * sy;
        rotate([nx, ny], sin, cos)
    });

    Some(Quad {
        points: new_local_points,
    })
}

/// Retained move/resize drag state: the one drag in
/// flight, if any. Pure transitions only (the manual
/// machine pattern); the element applies outcomes
/// (notify, emit). One gesture at a time, as legacy.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MoveResizeInput {
    active: Option<ActiveMoveResize>,
}

impl MoveResizeInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// The drag in flight, if any. The element paints
    /// its preview quad and substitutes it for the
    /// snapshot quad while resolving regions.
    pub fn active(&self) -> Option<ActiveMoveResize> {
        self.active
    }

    fn begin(
        &mut self,
        seed: MoveResizeSeed,
        kind: MoveResizeKind,
        position: Point<Pixels>,
        click_count: usize,
    ) -> bool {
        if self.active.is_some() {
            return false;
        }
        self.active = Some(ActiveMoveResize {
            page_index: seed.page_index,
            id: seed.id,
            kind,
            press: position,
            tile_bounds: seed.tile_bounds,
            source_width: seed.source_width,
            original: seed.quad,
            current: seed.quad,
            started: false,
            click_count,
            align_guide_x: None,
            axis_lock: None,
        });
        true
    }

    /// Entry-body press: a pending move. `click_count` is
    /// the platform press count; an unstarted release hands
    /// it back on the click outcome so a double-click can
    /// open the inline editor (P8 VW-08). Ignored while a
    /// drag is already in flight.
    pub fn begin_move(
        &mut self,
        seed: MoveResizeSeed,
        position: Point<Pixels>,
        click_count: usize,
    ) -> bool {
        self.begin(seed, MoveResizeKind::Move, position, click_count)
    }

    /// Selected-entry handle press: a pending resize
    /// of that handle. Ignored while a drag is in flight.
    pub fn begin_resize(
        &mut self,
        seed: MoveResizeSeed,
        handle: ResizeHandle,
        position: Point<Pixels>,
    ) -> bool {
        // Handle presses never open the editor: a double
        // click that lands on a selected entry's handle is a
        // resize attempt, not a text edit (legacy handle
        // presses return before the click bookkeeping).
        self.begin(seed, MoveResizeKind::Resize(handle), position, 1)
    }

    /// Drag move: crosses into started once at the
    /// legacy 3px window threshold, then recomputes the
    /// preview quad from the press-time original. A move
    /// also re-resolves the canvas snap and its pink
    /// guides (P8 VW-07); a resize clears them.
    /// Returns whether anything painted changed (the
    /// start transition, a new preview quad, or a new
    /// guide), so sub-threshold travel stays silent and
    /// nothing here ever touches the model.
    pub fn update(&mut self, position: Point<Pixels>, modifiers: Modifiers) -> bool {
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
        let Some(current_image) =
            window_to_image(position, active.tile_bounds, active.source_width)
        else {
            return became_started;
        };
        let previous_guide = active.align_guide_x;
        let previous_axis = active.axis_lock;
        let new_quad = match active.kind {
            MoveResizeKind::Move => {
                let Some(press_image) =
                    window_to_image(active.press, active.tile_bounds, active.source_width)
                else {
                    return became_started;
                };
                let mut quad = moved_quad(
                    active.original,
                    press_image,
                    current_image,
                    active.press,
                    position,
                    modifiers,
                );
                // Canvas auto-align (P8 VW-07): snap the
                // moved box's left/centre/right to the
                // canvas when within the legacy threshold.
                // Alt and a Shift vertical lock disable it,
                // as legacy drag_quad.
                let vertical = modifiers.shift && shift_locks_vertical(active.press, position);
                let scale = tile_scale(active.tile_bounds, active.source_width).unwrap_or(0.0);
                if scale > 0.0 {
                    let bounds = quad.bounds();
                    let width = bounds[2] - bounds[0];
                    let (snapped_min_x, guide) = align::snap_image_min_x(
                        bounds[0],
                        width,
                        scale,
                        f32::from(active.tile_bounds.size.width),
                        !modifiers.alt && !vertical,
                    );
                    if snapped_min_x != bounds[0] {
                        quad = quad.translate(snapped_min_x - bounds[0], 0.0);
                    }
                    active.align_guide_x = guide.map(px);
                    active.axis_lock = if modifiers.shift {
                        align::axis_lock_guide(&quad, scale, vertical)
                    } else {
                        None
                    };
                } else {
                    active.align_guide_x = None;
                    active.axis_lock = None;
                }
                quad
            }
            MoveResizeKind::Resize(handle) => {
                // Resize never auto-aligns: clear any
                // guides a previous move in this gesture
                // set.
                active.align_guide_x = None;
                active.axis_lock = None;
                let scale = tile_scale(active.tile_bounds, active.source_width).unwrap_or(0.0);
                resized_quad(active.original, handle, current_image, scale, modifiers)
                    .unwrap_or(active.original)
            }
        };
        let guides_changed =
            active.align_guide_x != previous_guide || active.axis_lock != previous_axis;
        if new_quad != active.current {
            active.current = new_quad;
            true
        } else {
            became_started || guides_changed
        }
    }

    /// Left release: takes the finished press out
    /// exactly once (a repeated release returns None).
    /// Unstarted presses are clicks; started drags
    /// whose quad never changed (clamped back to the
    /// original) commit nothing.
    pub fn finish(&mut self) -> Option<MoveResizeOutcome> {
        let active = self.active.take()?;
        if !active.started {
            return Some(MoveResizeOutcome::Click {
                page_index: active.page_index,
                id: active.id,
                click_count: active.click_count,
            });
        }
        if active.current == active.original {
            return None;
        }
        Some(match active.kind {
            MoveResizeKind::Move => MoveResizeOutcome::Moved {
                page_index: active.page_index,
                id: active.id,
                quad: active.current,
            },
            MoveResizeKind::Resize(handle) => MoveResizeOutcome::Resized {
                page_index: active.page_index,
                id: active.id,
                handle,
                quad: active.current,
            },
        })
    }

    /// Cancel the in-flight drag without committing
    /// (the keyboard/escape twin of a release; the
    /// keyboard wiring itself is #146).
    pub fn cancel(&mut self) -> bool {
        self.active.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, Quad};
    use gpui_kit::{Bounds, Modifiers, point, px, size};

    use super::{
        ActiveMoveResize, AxisLockGuide, MIN_BOX_EDGE, MoveResizeInput, MoveResizeKind,
        MoveResizeOutcome, MoveResizeSeed, moved_quad, resized_quad, tile_scale, window_to_image,
    };
    use crate::features::project::viewer::hit_test::ResizeHandle;

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn seed(quad: Quad, tile: Bounds<gpui_kit::Pixels>, source_width: f32) -> MoveResizeSeed {
        MoveResizeSeed {
            page_index: 0,
            id: EntryId(7),
            quad,
            tile_bounds: tile,
            source_width,
        }
    }

    /// Acceptance: move lands on the same image quad
    /// at two zoom levels. The same image-space drag
    /// (press at image (150,150), current at (170,190))
    /// through tiles at 0.5x and 2x produces the
    /// identical translated quad; window travel scales,
    /// image travel does not.
    #[test]
    fn moved_quad_is_zoom_invariant() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let press_image = [150.0, 150.0];
        let current_image = [170.0, 190.0];
        let mut results = Vec::new();
        for tile_width in [500.0f32, 2000.0] {
            let scale = tile_width / 1000.0;
            let tile = bounds(10.0, 20.0, tile_width, tile_width);
            let press_window = point(
                px(10.0 + press_image[0] * scale),
                px(20.0 + press_image[1] * scale),
            );
            let current_window = point(
                px(10.0 + current_image[0] * scale),
                px(20.0 + current_image[1] * scale),
            );
            // The conversion round-trips through the
            // tile rect at this zoom.
            let round_trip =
                window_to_image(current_window, tile, 1000.0).expect("usable tile converts");
            assert!(approx(round_trip[0], current_image[0]));
            assert!(approx(round_trip[1], current_image[1]));
            let moved = moved_quad(
                quad,
                press_image,
                round_trip,
                press_window,
                current_window,
                Modifiers::default(),
            );
            results.push(moved);
        }
        assert_eq!(results[0], results[1], "one image result at both zooms");
        assert_eq!(
            results[0].bounds(),
            [120.0, 140.0, 320.0, 240.0],
            "translated by the image delta (20, 40)"
        );
        assert_eq!(tile_scale(bounds(0.0, 0.0, 0.0, 10.0), 1000.0), None);
        assert_eq!(
            window_to_image(point(px(0.0), px(0.0)), bounds(0.0, 0.0, 10.0, 10.0), 0.0),
            None
        );
    }

    /// Shift locks a move to the dominant window axis
    /// (legacy drag_quad): horizontal travel freezes
    /// the row, vertical travel freezes the column.
    #[test]
    fn moved_quad_shift_locks_the_dominant_axis() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let horizontal = moved_quad(
            quad,
            [150.0, 150.0],
            [190.0, 165.0],
            point(px(150.0), px(150.0)),
            point(px(190.0), px(165.0)),
            shift,
        );
        assert_eq!(horizontal.bounds(), [140.0, 100.0, 340.0, 200.0]);
        let vertical = moved_quad(
            quad,
            [150.0, 150.0],
            [165.0, 190.0],
            point(px(150.0), px(150.0)),
            point(px(165.0), px(190.0)),
            shift,
        );
        assert_eq!(vertical.bounds(), [100.0, 140.0, 300.0, 240.0]);
    }

    /// Acceptance: resize moves only the dragged
    /// edges, at two zooms. SE grows right+bottom with
    /// the top-left anchored; E grows only the right
    /// edge; NW moves only the top-left corner.
    #[test]
    fn resized_quad_moves_only_dragged_edges() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let se = resized_quad(
            quad,
            ResizeHandle::SE,
            [350.0, 260.0],
            0.5,
            Modifiers::default(),
        )
        .expect("usable resize");
        assert_eq!(se.bounds(), [100.0, 100.0, 350.0, 260.0]);
        let e = resized_quad(
            quad,
            ResizeHandle::E,
            [350.0, 999.0],
            0.5,
            Modifiers::default(),
        )
        .expect("usable resize");
        assert_eq!(e.bounds(), [100.0, 100.0, 350.0, 200.0]);
        let nw = resized_quad(
            quad,
            ResizeHandle::NW,
            [60.0, 70.0],
            2.0,
            Modifiers::default(),
        )
        .expect("usable resize");
        assert_eq!(nw.bounds(), [60.0, 70.0, 300.0, 200.0]);
        assert_eq!(
            resized_quad(
                quad,
                ResizeHandle::SE,
                [350.0, 260.0],
                0.0,
                Modifiers::default()
            ),
            None,
            "zero scale never resizes"
        );
    }

    /// Acceptance: handles hit-test and resize at
    /// small sizes. Dragging SE past the opposite
    /// corner floors every growing edge at
    /// MIN_BOX_EDGE in window px (6 image px at 1x,
    /// 12 at 0.5x): the box collapses to the floor,
    /// never inverts.
    #[test]
    fn resized_quad_floors_edges_at_small_sizes() {
        let quad = Quad::from_xyxy(100.0, 100.0, 112.0, 112.0);
        for scale in [0.5f32, 1.0, 2.0] {
            let floor = MIN_BOX_EDGE / scale;
            let shrunk = resized_quad(
                quad,
                ResizeHandle::SE,
                [0.0, 0.0],
                scale,
                Modifiers::default(),
            )
            .expect("usable resize");
            let [min_x, min_y, max_x, max_y] = shrunk.bounds();
            assert!(approx(max_x - min_x, floor), "width floor at scale {scale}");
            assert!(
                approx(max_y - min_y, floor),
                "height floor at scale {scale}"
            );
            assert!(approx(min_x, 100.0) && approx(min_y, 100.0), "NW anchored");
        }
    }

    /// A rotated entry resizes in its local frame:
    /// dragging SE outward along the quad diagonal
    /// grows both local edges and keeps the rotation.
    #[test]
    fn resized_quad_keeps_rotation() {
        let quad = Quad::from_xyxy(-50.0, -25.0, 50.0, 25.0).rotate([0.0, 0.0], 0.5);
        let ordered = quad.ordered();
        // SE corner pushed further out along the
        // centre-to-corner direction by 40px.
        let corner = ordered[2];
        let dir = [corner[0], corner[1]];
        let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
        let cursor = [
            corner[0] + dir[0] / len * 40.0,
            corner[1] + dir[1] / len * 40.0,
        ];
        let grown = resized_quad(quad, ResizeHandle::SE, cursor, 1.0, Modifiers::default())
            .expect("usable resize");
        let top_before = (ordered[1][0] - ordered[0][0]).hypot(ordered[1][1] - ordered[0][1]);
        let grown_ordered = grown.ordered();
        let top_after = (grown_ordered[1][0] - grown_ordered[0][0])
            .hypot(grown_ordered[1][1] - grown_ordered[0][1]);
        assert!(
            top_after > top_before,
            "local width grows: {top_before} -> {top_after}"
        );
        let angle_before = (ordered[1][1] - ordered[0][1]).atan2(ordered[1][0] - ordered[0][0]);
        let angle_after = (grown_ordered[1][1] - grown_ordered[0][1])
            .atan2(grown_ordered[1][0] - grown_ordered[0][0]);
        assert!(approx(angle_after, angle_before), "rotation kept");
        let anchored = grown_ordered[0];
        assert!(
            approx(anchored[0], ordered[0][0]) && approx(anchored[1], ordered[0][1]),
            "NW corner anchored"
        );
    }

    /// Acceptance: model updates once per drag end,
    /// not per frame. The machine lifecycle: a
    /// sub-threshold press finishes as a click, a
    /// crossed press previews without committing,
    /// finish hands the quad out once (repeated
    /// release is None), and a second press while a
    /// drag is active is ignored.
    #[test]
    fn drag_lifecycle_commits_once_at_release() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        // Tile 500 wide over source 1000: scale 0.5, so
        // window (85,70) is image (150,100)... press
        // image y from window y: (70-20)/0.5 = 100.
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let mut drag = MoveResizeInput::new();
        assert!(!drag.update(point(px(85.0), px(70.0)), Modifiers::default()));

        // Click: press and release under threshold.
        assert!(drag.begin_move(seed(quad, tile, 1000.0), point(px(85.0), px(95.0)), 1));
        assert!(
            !drag.update(point(px(86.0), px(95.0)), Modifiers::default()),
            "1px stays pending"
        );
        assert_eq!(
            drag.finish(),
            Some(MoveResizeOutcome::Click {
                page_index: 0,
                id: EntryId(7),
                click_count: 1,
            })
        );
        assert_eq!(drag.finish(), None, "finish hands out exactly once");

        // Move: cross threshold, preview twice, commit
        // once at release with the final quad.
        assert!(drag.begin_move(seed(quad, tile, 1000.0), point(px(85.0), px(95.0)), 1));
        assert!(
            !drag.begin_resize(
                seed(quad, tile, 1000.0),
                ResizeHandle::SE,
                point(px(85.0), px(95.0))
            ),
            "second press ignored mid-gesture"
        );
        assert!(
            drag.update(point(px(95.0), px(95.0)), Modifiers::default()),
            "10px window crosses"
        );
        let preview = drag.active().expect("drag in flight").current_quad();
        assert_eq!(preview.bounds(), [120.0, 100.0, 320.0, 200.0]);
        assert!(drag.update(point(px(105.0), px(115.0)), Modifiers::default()));
        // Nothing has been handed out yet: the outcome
        // below is the one and only commit payload.
        assert_eq!(
            drag.finish(),
            Some(MoveResizeOutcome::Moved {
                page_index: 0,
                id: EntryId(7),
                quad: Quad::from_xyxy(140.0, 140.0, 340.0, 240.0),
            })
        );
        assert_eq!(drag.finish(), None);

        // Resize: SE handle press at the corner window
        // point (image 300,200 -> window (160,120)),
        // dragged to image (340,240).
        assert!(drag.begin_resize(
            seed(quad, tile, 1000.0),
            ResizeHandle::SE,
            point(px(160.0), px(120.0))
        ));
        assert_eq!(
            drag.active().expect("drag in flight").kind(),
            MoveResizeKind::Resize(ResizeHandle::SE)
        );
        assert!(drag.update(point(px(180.0), px(140.0)), Modifiers::default()));
        assert_eq!(
            drag.finish(),
            Some(MoveResizeOutcome::Resized {
                page_index: 0,
                id: EntryId(7),
                handle: ResizeHandle::SE,
                quad: Quad::from_xyxy(100.0, 100.0, 340.0, 240.0),
            })
        );

        // Cancel twin: drops without an outcome.
        assert!(drag.begin_move(seed(quad, tile, 1000.0), point(px(85.0), px(95.0)), 1));
        assert!(drag.cancel());
        assert_eq!(drag.finish(), None);
        assert!(!drag.cancel());
    }

    /// Acceptance (VW-08): an entry-body press carries the
    /// platform click count into its click outcome, so the
    /// second press of a real double-click can be told apart
    /// from the first; a handle press stays single-click
    /// territory (legacy handle presses never start the
    /// inline editor).
    #[test]
    fn click_outcome_carries_the_press_click_count() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let press = point(px(85.0), px(95.0));
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_move(seed(quad, tile, 1000.0), press, 2));
        assert_eq!(
            drag.finish(),
            Some(MoveResizeOutcome::Click {
                page_index: 0,
                id: EntryId(7),
                click_count: 2,
            }),
            "the second press of a double-click reports count 2"
        );
        assert!(drag.begin_resize(seed(quad, tile, 1000.0), ResizeHandle::SE, press));
        assert_eq!(
            drag.finish(),
            Some(MoveResizeOutcome::Click {
                page_index: 0,
                id: EntryId(7),
                click_count: 1,
            }),
            "a handle click never seeds the inline editor"
        );
    }

    /// A started drag clamped back onto the original
    /// quad (resize floored at the press size) emits
    /// no outcome: the model is never written.
    #[test]
    fn started_drag_back_at_origin_commits_nothing() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_resize(
            seed(quad, tile, 1000.0),
            ResizeHandle::SE,
            point(px(160.0), px(120.0))
        ));
        // Out to image (340,240), then back to the
        // exact press corner: quad equals original.
        assert!(drag.update(point(px(180.0), px(140.0)), Modifiers::default()));
        let _ = drag.update(point(px(160.0), px(120.0)), Modifiers::default());
        assert_eq!(drag.finish(), None, "unchanged quad never commits");
    }

    #[test]
    fn active_drag_accessors_report_the_seed() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_move(seed(quad, tile, 1000.0), point(px(85.0), px(95.0)), 1));
        let active: ActiveMoveResize = drag.active().expect("drag in flight");
        assert_eq!(active.page_index(), 0);
        assert_eq!(active.id(), EntryId(7));
        assert_eq!(active.kind(), MoveResizeKind::Move);
        assert!(!active.is_started());
    }

    /// Acceptance (VW-07): a started move snaps the
    /// preview's right edge onto the canvas centre within
    /// the legacy 6px threshold and records the guide; the
    /// quad is snapped in image space, so release would
    /// commit the snapped box.
    #[test]
    fn move_snaps_to_canvas_and_records_the_guide() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let mut drag = MoveResizeInput::new();
        // Press at image (200,150); drag so the right
        // edge sits 3 view px short of the canvas centre
        // (image 294 + width 200 -> right 247 of 250).
        let press = point(px(110.0), px(95.0));
        let target = point(px(207.0), px(115.0));
        assert!(drag.begin_move(seed(quad, tile, 1000.0), press, 1));
        assert!(drag.update(target, Modifiers::default()));
        let active = drag.active().expect("drag in flight");
        // Image delta (194, 40); the 3 view px snap moves
        // X 6 image px right so bounds X = 300 (right at
        // view 250); Y is never touched.
        assert_eq!(active.current_quad().bounds(), [300.0, 140.0, 500.0, 240.0]);
        assert_eq!(active.align_guide(), Some(px(250.0)));
        assert_eq!(active.axis_lock_guide(), None);
    }

    /// Acceptance (VW-07): Shift records its axis-lock
    /// guide with the move. Horizontal travel keeps the
    /// row and reports the horizontal guide; vertical
    /// travel freezes the column, reports the vertical
    /// guide, and disables the snap (legacy drag_quad).
    #[test]
    fn shift_move_records_the_locked_axis_guide() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let press = point(px(110.0), px(95.0));

        // Horizontal: +40px window x, +5px y.
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_move(seed(quad, tile, 1000.0), press, 1));
        assert!(drag.update(point(px(150.0), px(100.0)), shift));
        let active = drag.active().expect("drag in flight");
        assert_eq!(active.current_quad().bounds(), [180.0, 100.0, 380.0, 200.0]);
        assert_eq!(
            active.axis_lock_guide(),
            Some(AxisLockGuide::Horizontal(px(75.0))),
            "the entry row is locked and guided"
        );
        assert!(drag.finish().is_some());

        // Vertical: +5px window x, +40px y freezes X.
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_move(seed(quad, tile, 1000.0), press, 1));
        assert!(drag.update(point(px(115.0), px(135.0)), shift));
        let active = drag.active().expect("drag in flight");
        assert_eq!(active.current_quad().bounds(), [100.0, 180.0, 300.0, 280.0]);
        assert_eq!(
            active.axis_lock_guide(),
            Some(AxisLockGuide::Vertical(px(100.0))),
            "the entry column is locked and guided"
        );
        assert_eq!(
            active.align_guide(),
            None,
            "a frozen X never snaps (a guide would mislead)"
        );
    }

    /// Alt disables the canvas snap on the same drag that
    /// otherwise lands 3 view px from the centre, and no
    /// guide is recorded (legacy Alt gate).
    #[test]
    fn alt_disables_the_canvas_snap() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let tile = bounds(10.0, 20.0, 500.0, 500.0);
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let mut drag = MoveResizeInput::new();
        assert!(drag.begin_move(seed(quad, tile, 1000.0), point(px(110.0), px(95.0)), 1));
        assert!(drag.update(point(px(207.0), px(115.0)), alt));
        let active = drag.active().expect("drag in flight");
        assert_eq!(
            active.current_quad().bounds(),
            [294.0, 140.0, 494.0, 240.0],
            "unsnapped image box keeps the raw delta"
        );
        assert_eq!(active.align_guide(), None);
        assert_eq!(active.axis_lock_guide(), None);
    }
}
