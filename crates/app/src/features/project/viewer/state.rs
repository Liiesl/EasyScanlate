//! Retained viewer state (issue #137, plan 7.2): the
//! Entity<ViewerState> the ViewerElement reads its scroll
//! offset from and publishes measurements into. It owns, in
//! one place:
//!
//! - the scroll offset (content y at the viewport top),
//!   always clamped against the last measured geometry once
//!   one exists;
//! - anchor preservation: when a measurement arrives with
//!   new geometry (viewport resize, View/Compare width
//!   change that re-derives every page height),
//!   resolve_offset_for_measurement restores the
//!   offset from the previous normalised centre anchor, so
//!   the centred row does not jump. Degenerate frames (zero
//!   viewport, content that fits) never clobber the offset
//!   or the stored anchor; a scroll_to_anchor or reveal
//!   requested before any valid geometry is held pending
//!   and applied at the next valid measurement, mirroring
//!   the legacy layout() consumption order (anchor first,
//!   then reveal, then clamp);
//! - reveal: reveal_content_rect centres an already
//!   resolved content-space rect (a future entry-rect seam
//!   resolves (page index, EntryId) to a rect and calls
//!   this; the centring maths lives in scroll.rs);
//! - rem invalidation: the last rem_size seen and a layout
//!   revision that bumps whenever the rem size, viewport
//!   size, or content height changes. Anything cached from
//!   resolved layout (tile geometry now, shaped overlay
//!   text with #140) keys on this revision, so an
//!   application zoom (Root sets rem_size from the theme
//!   base font) invalidates it, per coding-guides.md.
//!
//! Measurement resolution runs inside the element prepaint
//! (the first phase with resolved bounds). It is geometry
//! resolution, not a business operation: no cache calls, no
//! notify from inside prepaint (the returned offset feeds
//! the same frame tile computation, and the hosting panel
//! observes this entity for the ranges its cache needs).

use std::ops::Range;

use gpui_kit::{Bounds, Context, Pixels, px};

use super::input::PointerInput;
use super::interaction::manual::ManualInput;
use super::interaction::move_resize::MoveResizeInput;
use super::interaction::transform::TransformInput;
use super::scroll::{self, ScrollbarGeometry};
use super::text_cache::TextCache;

/// A reveal target in content coordinates, held until a
/// valid geometry measurement can centre it.
#[derive(Debug, Clone, Copy)]
struct PendingReveal {
    top: Pixels,
    height: Pixels,
}

/// Retained viewer state: scroll offset, last prepaint
/// measurement, last valid centre anchor, and the geometry
/// revision future layout caches key on.
pub struct ViewerState {
    scroll_offset_y: Pixels,
    viewport_bounds: Option<Bounds<Pixels>>,
    visible_range: Option<Range<usize>>,
    /// Panel-relative selected-entry bounds published
    /// by the element prepaint (#146): the hosting
    /// panel positions the entry toolbar overlay from
    /// the last published rect (the plan 7.4 one-frame
    /// lag). Measurement only, like visible_range.
    selected_entry_bounds: Option<Bounds<Pixels>>,
    content_height: Pixels,
    scrollbar: Option<ScrollbarGeometry>,
    last_anchor: Option<f32>,
    pending_anchor: Option<f32>,
    pending_reveal: Option<PendingReveal>,
    last_rem_size: Option<Pixels>,
    layout_revision: u64,
    pointer: PointerInput,
    manual: ManualInput,
    move_resize: MoveResizeInput,
    transform: TransformInput,
    /// Retained shaped overlay text (#140): the element
    /// takes it out (mem::take) for the synchronous
    /// prepaint shaping pass and puts it back before
    /// paint, so no &mut Window is ever captured into an
    /// entity update closure.
    text_cache: TextCache,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a geometry pair can carry an anchor: a positive
/// viewport that the content actually overflows (legacy
/// geometry_valid in viewer layout()).
fn geometry_valid(content_height: Pixels, viewport_height: Pixels) -> bool {
    let content = f32::from(content_height);
    let viewport = f32::from(viewport_height);
    viewport > f32::EPSILON && content > viewport + f32::EPSILON
}

impl ViewerState {
    pub fn new() -> Self {
        Self {
            scroll_offset_y: px(0.0),
            viewport_bounds: None,
            visible_range: None,
            selected_entry_bounds: None,
            content_height: px(0.0),
            scrollbar: None,
            last_anchor: None,
            pending_anchor: None,
            pending_reveal: None,
            last_rem_size: None,
            layout_revision: 0,
            pointer: PointerInput::new(),
            manual: ManualInput::new(),
            move_resize: MoveResizeInput::new(),
            transform: TransformInput::new(),
            text_cache: TextCache::new(),
        }
    }

    /// Vertical scroll offset in content coordinates: the
    /// content y shown at the viewport top edge.
    pub fn scroll_offset_y(&self) -> Pixels {
        self.scroll_offset_y
    }

    /// Viewport height from the last measurement, or zero
    /// before the first one.
    fn viewport_height(&self) -> Pixels {
        self.viewport_bounds
            .map(|bounds| bounds.size.height)
            .unwrap_or_else(|| px(0.0))
    }

    /// Recompute the stored scrollbar geometry from the
    /// current offset and measurement. Single funnel so no
    /// mutator can leave the thumb stale.
    fn refresh_scrollbar(&mut self) {
        self.scrollbar = match self.viewport_bounds {
            Some(bounds) => {
                scroll::scrollbar_geometry(bounds, self.scroll_offset_y, self.content_height)
            }
            None => None,
        };
    }

    /// Store an offset and refresh derived geometry.
    /// Returns whether the offset changed. Never notifies:
    /// callers with a Context notify once after a coherent
    /// change; the prepaint resolution path must not.
    fn apply_offset(&mut self, offset: Pixels) -> bool {
        if offset != self.scroll_offset_y {
            self.scroll_offset_y = offset;
            self.refresh_scrollbar();
            true
        } else {
            false
        }
    }

    /// Clamp an offset against the measured geometry when
    /// one exists; before the first measurement only the
    /// non-negative, finite part applies, so a preset
    /// offset survives until geometry arrives.
    fn clamp_to_measured(&self, offset: Pixels) -> Pixels {
        if f32::from(self.content_height) > 0.0 {
            scroll::clamp_offset(offset, self.content_height, self.viewport_height())
        } else {
            let raw = f32::from(offset);
            px(if raw.is_finite() { raw.max(0.0) } else { 0.0 })
        }
    }

    /// Move the scroll offset (clamped against the measured
    /// content and viewport when known). Notifies so the
    /// hosting panel repaints.
    pub fn set_scroll_offset_y(&mut self, offset: Pixels, cx: &mut Context<Self>) {
        let clamped = self.clamp_to_measured(offset);
        if self.apply_offset(clamped) {
            cx.notify();
        }
    }

    /// Scroll by a relative delta, clamped at both ends.
    /// Returns whether the offset moved.
    pub fn scroll_by(&mut self, delta: Pixels, cx: &mut Context<Self>) -> bool {
        let next = if f32::from(self.content_height) > 0.0 {
            scroll::scrolled_offset_by(
                self.scroll_offset_y,
                delta,
                self.content_height,
                self.viewport_height(),
            )
        } else {
            self.clamp_to_measured(px(f32::from(self.scroll_offset_y) + f32::from(delta)))
        };
        let changed = self.apply_offset(next);
        if changed {
            cx.notify();
        }
        changed
    }

    /// Jump to the content start (P8 visual VW-05, legacy overlay
    /// GoTop: target offset 0). Returns whether the offset moved.
    pub fn scroll_to_top(&mut self, cx: &mut Context<Self>) -> bool {
        let before = self.scroll_offset_y;
        self.set_scroll_offset_y(px(0.0), cx);
        self.scroll_offset_y != before
    }

    /// Jump to the content end (P8 visual VW-05, legacy overlay
    /// GoBottom: target offset content_height - viewport_height,
    /// clamped when the content fits). Returns whether it moved.
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) -> bool {
        let max = scroll::max_offset(self.content_height, self.viewport_height());
        let before = self.scroll_offset_y;
        self.set_scroll_offset_y(max, cx);
        self.scroll_offset_y != before
    }

    /// Current normalised centre anchor: computed from the
    /// last measurement when its geometry is valid, else
    /// the last valid anchor (or 0.0 before any measurement).
    pub fn anchor(&self) -> f32 {
        if geometry_valid(self.content_height, self.viewport_height()) {
            scroll::normalized_center_anchor(
                self.scroll_offset_y,
                self.content_height,
                self.viewport_height(),
            )
        } else {
            self.last_anchor.unwrap_or(0.0)
        }
    }

    /// Scroll so the given normalised centre anchor sits at
    /// the viewport centre (legacy scroll_to). Applied now
    /// when the measured geometry is valid; otherwise held
    /// pending for the next valid measurement, so a
    /// degenerate frame cannot clobber a good position.
    /// Returns whether the offset moved now.
    pub fn scroll_to_anchor(&mut self, anchor: f32, cx: &mut Context<Self>) -> bool {
        if !anchor.is_finite() {
            return false;
        }
        if geometry_valid(self.content_height, self.viewport_height()) {
            let target = scroll::offset_from_normalized_anchor(
                anchor,
                self.content_height,
                self.viewport_height(),
            );
            let changed = self.apply_offset(target);
            if changed {
                cx.notify();
            }
            changed
        } else {
            self.pending_anchor = Some(anchor.clamp(0.0, 1.0));
            false
        }
    }

    /// Centre an entry-sized rect given in content
    /// coordinates (legacy reveal, applied once per
    /// selection change by the caller). No-op returning
    /// false when the rect is already fully visible. When
    /// no valid geometry has been measured yet the rect is
    /// held pending for the next valid measurement.
    /// Returns whether the offset moved now.
    pub fn reveal_content_rect(
        &mut self,
        top: Pixels,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let measured =
            f32::from(self.content_height) > 0.0 && f32::from(self.viewport_height()) > 0.0;
        if measured {
            match scroll::reveal_offset(
                self.scroll_offset_y,
                top,
                height,
                self.content_height,
                self.viewport_height(),
            ) {
                Some(target) if self.apply_offset(target) => {
                    cx.notify();
                    true
                }
                _ => false,
            }
        } else {
            self.pending_reveal = Some(PendingReveal {
                top: px(f32::from(top).max(0.0)),
                height: px(f32::from(height).max(0.0)),
            });
            false
        }
    }

    /// Resolved viewport bounds from the last prepaint.
    pub fn viewport_bounds(&self) -> Option<Bounds<Pixels>> {
        self.viewport_bounds
    }

    /// Page-index range intersecting the viewport at the
    /// last prepaint, in current display order.
    pub fn visible_range(&self) -> Option<Range<usize>> {
        self.visible_range.clone()
    }

    /// Total stacked content height (flush pages, no
    /// padding) at the last measured width.
    pub fn content_height(&self) -> Pixels {
        self.content_height
    }

    /// Scrollbar geometry for the current offset and
    /// measurement, or None when the content fits the
    /// viewport. The element paints exactly this.
    pub fn scrollbar(&self) -> Option<ScrollbarGeometry> {
        self.scrollbar
    }

    /// Rem size seen at the last measurement, if any.
    pub fn last_rem_size(&self) -> Option<Pixels> {
        self.last_rem_size
    }

    /// Layout revision: bumps when the rem size, viewport
    /// size, or content height changes between measurements.
    /// Cache keys for anything derived from resolved layout
    /// must include this (or the rem size itself), so an
    /// application zoom invalidates them.
    pub fn layout_revision(&self) -> u64 {
        self.layout_revision
    }

    /// Retained pointer input state (#138: hover region,
    /// active press, latest modifiers, in input.rs).
    /// The element listeners mutate it through
    /// pointer_mut and apply the returned outcomes
    /// (scroll targets via the scroll seams above,
    /// events via cx.emit); paint reads it for the
    /// active-press cursor. Scroll resolution in
    /// prepaint never touches it.
    pub fn pointer(&self) -> &PointerInput {
        &self.pointer
    }

    /// Mutable pointer state for the element listeners
    /// (#138). The input.rs transitions own all gesture
    /// invariants; this accessor is the only mutation
    /// path.
    pub fn pointer_mut(&mut self) -> &mut PointerInput {
        &mut self.pointer
    }

    /// Retained manual-marquee input state (#143: the
    /// synced exclusive OCR/inpaint mode and the drag
    /// in flight, in interaction/manual.rs). The element
    /// listeners mutate it through manual_mut and emit
    /// ManualEvent from the outcomes; paint reads it for
    /// the rubber band. Completed selections are NOT
    /// stored here: ProjectEditor owns the accumulated
    /// list (plan 7.3 drops the legacy snapshot mirror)
    /// and hands the element a render snapshot to paint.
    pub fn manual(&self) -> &ManualInput {
        &self.manual
    }

    /// Mutable manual-drag state for the element
    /// listeners (#143). The manual.rs transitions own
    /// the mode-switch and finish-once invariants; this
    /// accessor is the only mutation path.
    pub fn manual_mut(&mut self) -> &mut ManualInput {
        &mut self.manual
    }

    /// Retained entry move/resize drag state (#141:
    /// the press in flight, its live preview quad, and
    /// the once-per-release commit outcome, in
    /// interaction/move_resize.rs). The element
    /// listeners mutate it through move_resize_mut and
    /// emit MoveResizeEvent from the outcomes; paint
    /// reads it for the preview substitution and the
    /// grabbing cursor. Committed quads themselves are
    /// NOT stored here: ProjectModel owns them and the
    /// element snapshot carries them per frame.
    pub fn move_resize(&self) -> &MoveResizeInput {
        &self.move_resize
    }

    /// Mutable move/resize drag state for the element
    /// listeners (#141). The move_resize.rs transitions
    /// own the threshold and finish-once invariants;
    /// this accessor is the only mutation path.
    pub fn move_resize_mut(&mut self) -> &mut MoveResizeInput {
        &mut self.move_resize
    }

    /// Retained transform drag state (#142: rotate,
    /// skew, distort, and gradient-angle drags in
    /// interaction/transform.rs, with the gradient
    /// rest factor). The element listeners mutate it
    /// through transform_mut and emit TransformEvent
    /// from the outcomes; paint reads it for the
    /// preview substitution. Committed quads and
    /// angles themselves are NOT stored here:
    /// ProjectModel owns them.
    pub fn transform(&self) -> &TransformInput {
        &self.transform
    }

    /// Mutable transform drag state for the element
    /// listeners (#142). The transform.rs transitions
    /// own the threshold, topology-guard, and
    /// finish-once invariants; this accessor is the
    /// only mutation path.
    pub fn transform_mut(&mut self) -> &mut TransformInput {
        &mut self.transform
    }

    /// Whether any drag machine owns a gesture in flight (#307): a manual
    /// marquee, an entry move/resize, or a transform handle drag. Drives
    /// the panel root's drag=active key fact and the Escape CancelDrag
    /// binding; the pointer press machine is excluded because it covers
    /// scrolling, not entry drags.
    pub fn drag_active(&self) -> bool {
        self.manual.active().is_some()
            || self.move_resize.active().is_some()
            || self.transform.active().is_some()
    }

    /// Cancel the in-flight drag without committing (#307, the Escape
    /// action's one funnel): every machine drops its press and live
    /// preview, so the eventual release hands out no outcome. Returns
    /// whether anything was in flight, so the caller can leave Escape to
    /// other handlers when the viewer has nothing to cancel. One press
    /// belongs to one machine; each is cleared regardless so a stale twin
    /// can never survive.
    pub fn cancel_drags(&mut self) -> bool {
        let manual = self.manual.cancel();
        let move_resize = self.move_resize.cancel();
        let transform = self.transform.cancel();
        manual || move_resize || transform
    }

    /// Retained shaped-text cache (#140, text_cache.rs).
    /// The element snapshots it with mem::take around
    /// the prepaint shaping pass (which needs &mut
    /// Window) and restores it before paint; read access
    /// serves tests/diagnostics.
    // test/diagnostic reads
    pub fn text_cache(&self) -> &TextCache {
        &self.text_cache
    }

    /// Mutable shaped-text cache (#140). The take/put-back
    /// dance in prepaint is the only caller today.
    pub fn text_cache_mut(&mut self) -> &mut TextCache {
        &mut self.text_cache
    }

    /// Resolve the effective scroll offset for a new
    /// measurement (bounds, content height, and rem size at
    /// the current frame) and record that measurement.
    ///
    /// current_offset is the offset captured from this
    /// state at request_layout time (the element phase
    /// contract); the returned offset is what prepaint must
    /// use for this frame tile computation. Resolution
    /// order mirrors legacy layout(): a pending anchor
    /// wins, else a geometry change restores the previous
    /// centre anchor, then a pending reveal centres its
    /// rect, then the result clamps to the legal range.
    /// Degenerate geometry (zero-height viewport) keeps the
    /// current offset and every pending request. Does not
    /// notify: this runs inside prepaint.
    pub fn resolve_offset_for_measurement(
        &mut self,
        current_offset: Pixels,
        bounds: Bounds<Pixels>,
        content_height: Pixels,
        rem_size: Pixels,
    ) -> Pixels {
        let viewport_height = bounds.size.height;
        let rem_changed = self.last_rem_size != Some(rem_size);
        let had_measurement = self.viewport_bounds.is_some();
        let previous_size = self.viewport_bounds.map(|previous| previous.size);
        let viewport_changed = previous_size != Some(bounds.size);
        let content_changed = !had_measurement || self.content_height != content_height;
        let geometry_changed = rem_changed || viewport_changed || content_changed;

        // Centre anchor of the previous frame, computed
        // from its geometry when that geometry was valid;
        // otherwise the last valid anchor (legacy layout()
        // fallback for degenerate frames).
        let previous_height = self.viewport_height();
        let old_anchor = if had_measurement && geometry_valid(self.content_height, previous_height)
        {
            scroll::normalized_center_anchor(
                self.scroll_offset_y,
                self.content_height,
                previous_height,
            )
        } else {
            self.last_anchor.unwrap_or(0.0)
        };

        let valid = geometry_valid(content_height, viewport_height);
        let mut offset = current_offset;
        if valid {
            if let Some(anchor) = self.pending_anchor {
                offset =
                    scroll::offset_from_normalized_anchor(anchor, content_height, viewport_height);
                self.pending_anchor = None;
            } else if geometry_changed && (had_measurement || self.last_anchor.is_some()) {
                offset = scroll::offset_from_normalized_anchor(
                    old_anchor,
                    content_height,
                    viewport_height,
                );
            }
            if let Some(pending) = self.pending_reveal.take() {
                if let Some(target) = scroll::reveal_offset(
                    offset,
                    pending.top,
                    pending.height,
                    content_height,
                    viewport_height,
                ) {
                    offset = target;
                }
            }
        }

        if f32::from(viewport_height) > f32::EPSILON {
            offset = scroll::clamp_offset(offset, content_height, viewport_height);
        } else {
            let raw = f32::from(offset);
            offset = px(if raw.is_finite() { raw.max(0.0) } else { 0.0 });
        }

        self.viewport_bounds = Some(bounds);
        self.content_height = content_height;
        self.last_rem_size = Some(rem_size);
        if geometry_changed {
            self.layout_revision = self.layout_revision.saturating_add(1);
        }
        if valid {
            self.last_anchor = Some(scroll::normalized_center_anchor(
                offset,
                content_height,
                viewport_height,
            ));
        }
        self.apply_offset(offset);
        self.refresh_scrollbar();
        self.scroll_offset_y
    }

    /// Record the visible range computed for this frame.
    /// Called from the element prepaint after offset
    /// resolution (measurement only); returns whether the
    /// range changed. Does not notify: publishing must not
    /// schedule a render from inside prepaint. The element
    /// turns a changed result into one deferred notify
    /// (#258), so the host panel forwards the new range to
    /// the PageCache from its observer path after the
    /// frame.
    /// Panel-relative bounds of the selected entry
    /// from the last prepaint (#146), or None when
    /// nothing is selected (or nothing has painted).
    pub fn selected_entry_bounds(&self) -> Option<Bounds<Pixels>> {
        self.selected_entry_bounds
    }

    /// Record the selected entry's panel-relative
    /// bounds for this frame (measurement only, from
    /// prepaint; does not notify, like
    /// publish_visible_range). Returns whether it
    /// changed.
    pub fn publish_selected_entry_bounds(&mut self, bounds: Option<Bounds<Pixels>>) -> bool {
        let changed = self.selected_entry_bounds != bounds;
        self.selected_entry_bounds = bounds;
        changed
    }

    pub fn publish_visible_range(&mut self, visible_range: Range<usize>) -> bool {
        let changed = self.visible_range.as_ref() != Some(&visible_range);
        self.visible_range = Some(visible_range);
        changed
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Bounds, Pixels, TestAppContext, point, px, size};

    use super::ViewerState;
    use crate::bootstrap::init_app;

    fn bounds(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(width), px(height)),
        }
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    /// Acceptance: anchor survives resize and zoom. A
    /// measurement whose content height changes (viewport
    /// width halved, View to Compare style, or rem zoom
    /// re-deriving padding) restores the offset from the
    /// previous centre anchor instead of keeping the stale
    /// absolute offset.
    #[test]
    fn anchor_survives_resize_and_rem_zoom() {
        let mut state = ViewerState::new();
        let frame = bounds(400.0, 200.0);

        // First measurement at offset 400 of content 1200:
        // centre anchor (400 + 100) / 1200 = 5/12.
        let offset = state.resolve_offset_for_measurement(px(400.0), frame, px(1200.0), px(16.0));
        assert_eq!(offset, px(400.0));
        assert!(
            approx(state.anchor(), 5.0 / 12.0),
            "anchor {}",
            state.anchor()
        );

        // Width halved: every page height halves, content
        // 600 at the same viewport and rem. The same row
        // stays centred: offset 150, anchor still 5/12.
        let offset = state.resolve_offset_for_measurement(
            state.scroll_offset_y(),
            bounds(200.0, 200.0),
            px(600.0),
            px(16.0),
        );
        assert!(approx(f32::from(offset), 150.0), "offset {offset:?}");
        assert!(
            approx(state.anchor(), 5.0 / 12.0),
            "anchor {}",
            state.anchor()
        );

        // A content height change (1100 here) restores the
        // anchor at the new geometry: offset 5/12 * 1100
        // - 100 = 358.33.
        let offset = state.resolve_offset_for_measurement(
            state.scroll_offset_y(),
            bounds(200.0, 200.0),
            px(1100.0),
            px(32.0),
        );
        assert!(approx(f32::from(offset), 358.33), "offset {offset:?}");
        assert!(
            approx(state.anchor(), 5.0 / 12.0),
            "anchor {}",
            state.anchor()
        );
        assert_eq!(state.last_rem_size(), Some(px(32.0)));
    }

    /// Degenerate frames (zero-height viewport) neither
    /// move the offset nor lose the stored anchor, and an
    /// identical measurement does not bump the revision.
    #[test]
    fn degenerate_frames_keep_offset_and_anchor() {
        let mut state = ViewerState::new();
        let frame = bounds(400.0, 200.0);
        state.resolve_offset_for_measurement(px(400.0), frame, px(1200.0), px(16.0));
        let revision = state.layout_revision();

        // Minimised: zero-height viewport with content 0.
        let offset = state.resolve_offset_for_measurement(
            state.scroll_offset_y(),
            bounds(400.0, 0.0),
            px(0.0),
            px(16.0),
        );
        assert_eq!(offset, px(400.0), "offset survives degenerate frames");
        assert!(approx(state.anchor(), 5.0 / 12.0), "anchor kept");

        // Restoring the real geometry recentres on the
        // kept anchor (no jump).
        let offset = state.resolve_offset_for_measurement(
            state.scroll_offset_y(),
            frame,
            px(1200.0),
            px(16.0),
        );
        assert_eq!(offset, px(400.0));
        assert!(
            state.layout_revision() > revision,
            "real geometry changes bump"
        );

        // Republishing identical geometry is a no-op for
        // the revision.
        let settled = state.layout_revision();
        state.resolve_offset_for_measurement(state.scroll_offset_y(), frame, px(1200.0), px(16.0));
        assert_eq!(state.layout_revision(), settled);
    }

    /// Acceptance: rem invalidation. The layout revision
    /// bumps when rem_size changes even when viewport and
    /// content heights are unchanged, because cached layout
    /// derived at the old rem (wrapped text) must not
    /// survive an application zoom.
    #[test]
    fn rem_change_bumps_layout_revision() {
        let mut state = ViewerState::new();
        let frame = bounds(400.0, 200.0);
        state.resolve_offset_for_measurement(px(0.0), frame, px(1200.0), px(16.0));
        let revision = state.layout_revision();
        assert_eq!(state.last_rem_size(), Some(px(16.0)));

        state.resolve_offset_for_measurement(px(0.0), frame, px(1200.0), px(24.0));
        assert_eq!(state.layout_revision(), revision + 1);
        assert_eq!(state.last_rem_size(), Some(px(24.0)));

        // Same rem again: no bump.
        state.resolve_offset_for_measurement(px(0.0), frame, px(1200.0), px(24.0));
        assert_eq!(state.layout_revision(), revision + 1);
    }

    #[test]
    fn publish_visible_range_reports_changes() {
        let mut state = ViewerState::new();
        assert!(state.publish_visible_range(0..2));
        assert!(!state.publish_visible_range(0..2));
        assert!(state.publish_visible_range(2..4));
        assert_eq!(state.visible_range(), Some(2..4));
    }

    /// Acceptance (entity): reveal centres the target,
    /// scroll clamps at both ends, and requests made before
    /// the first measurement (anchor or reveal) apply at
    /// the next valid measurement instead of being lost.
    #[gpui_kit::test]
    fn reveal_scroll_and_pending_requests(cx: &mut TestAppContext) {
        cx.update(init_app);
        let frame = bounds(400.0, 200.0);

        // Measured state: content 2000, viewport 200.
        let state = cx.new(|_| ViewerState::new());
        state.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(px(0.0), frame, px(2000.0), px(16.0));
        });

        // Reveal a rect at content top 1000 (height 100):
        // centres on offset 950.
        let moved = state.update(cx, |state, cx| {
            state.reveal_content_rect(px(1000.0), px(100.0), cx)
        });
        assert!(moved, "reveal moves the offset");
        let offset = state.read_with(cx, |state, _cx| state.scroll_offset_y());
        assert_eq!(offset, px(950.0));

        // Revealing the same rect again is a no-op: it is
        // already fully visible.
        let moved = state.update(cx, |state, cx| {
            state.reveal_content_rect(px(1000.0), px(100.0), cx)
        });
        assert!(!moved);
        let offset = state.read_with(cx, |state, _cx| state.scroll_offset_y());
        assert_eq!(offset, px(950.0));

        // Scroll clamps at the bottom (max 1800).
        let moved = state.update(cx, |state, cx| state.scroll_by(px(10000.0), cx));
        assert!(moved);
        let offset = state.read_with(cx, |state, _cx| state.scroll_offset_y());
        assert_eq!(offset, px(1800.0));
        let scrollbar = state.read_with(cx, |state, _cx| state.scrollbar());
        let scrollbar = scrollbar.expect("scrollbar at max offset");
        assert!(approx(
            f32::from(scrollbar.thumb.origin.y + scrollbar.thumb.size.height),
            f32::from(scrollbar.track.origin.y + scrollbar.track.size.height)
        ));

        // Pending anchor: requested before any measurement,
        // applied at the first valid one (0.5 * 2000 - 100).
        let pending_anchor = cx.new(|_| ViewerState::new());
        let moved = pending_anchor.update(cx, |state, cx| state.scroll_to_anchor(0.5, cx));
        assert!(!moved, "no geometry yet: held pending");
        let offset = pending_anchor.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(px(0.0), frame, px(2000.0), px(16.0))
        });
        assert_eq!(offset, px(900.0));

        // Pending reveal: same deferral, consumed once.
        let pending_reveal = cx.new(|_| ViewerState::new());
        let moved = pending_reveal.update(cx, |state, cx| {
            state.reveal_content_rect(px(1000.0), px(100.0), cx)
        });
        assert!(!moved, "no geometry yet: held pending");
        let offset = pending_reveal.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(px(0.0), frame, px(2000.0), px(16.0))
        });
        assert_eq!(offset, px(950.0));
    }

    /// Acceptance (VW-05): the overlay Up/Down quick actions jump to the
    /// content ends (legacy GoTop target 0 and GoBottom target
    /// content_height - viewport_height), not by one viewport.
    #[gpui_kit::test]
    fn quick_actions_jump_to_content_ends(cx: &mut TestAppContext) {
        cx.update(init_app);
        let frame = bounds(400.0, 200.0);
        let state = cx.new(|_| ViewerState::new());
        state.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(px(400.0), frame, px(2000.0), px(16.0));
        });

        let moved = state.update(cx, |state, cx| state.scroll_to_top(cx));
        assert!(moved, "Up moves a scrolled viewer to the top");
        assert_eq!(
            state.read_with(cx, |state, _cx| state.scroll_offset_y()),
            px(0.0)
        );

        let moved = state.update(cx, |state, cx| state.scroll_to_bottom(cx));
        assert!(moved, "Down moves to the clamped content end");
        assert_eq!(
            state.read_with(cx, |state, _cx| state.scroll_offset_y()),
            px(1800.0),
            "the end is content 2000 minus viewport 200, not one page"
        );

        // Already at the end: no notification-worthy change.
        let moved = state.update(cx, |state, cx| state.scroll_to_bottom(cx));
        assert!(!moved);

        // Content that fits keeps the legal offset 0.
        let fits = cx.new(|_| ViewerState::new());
        fits.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(px(0.0), frame, px(100.0), px(16.0));
        });
        let moved = fits.update(cx, |state, cx| state.scroll_to_bottom(cx));
        assert!(!moved);
        assert_eq!(
            fits.read_with(cx, |state, _cx| state.scroll_offset_y()),
            px(0.0)
        );
    }
}
