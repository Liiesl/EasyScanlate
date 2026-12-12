//! Custom viewer element for the GPUI editor (issue #136,
//! plan section 7.2): the Phase 5 skeleton that owns its
//! viewport, computes the visible page range, and paints
//! visible pages. Scroll anchoring (#137), hitboxes and
//! pointer input (#138), painting tiers beyond the cache's
//! best-tier image (#139), and transformed overlay text
//! (#140) are later Phase 5 issues; this module is phases
//! plus visible-range computation only.
//!
//! Ownership follows plan 7.2 and the guide's retained vs
//! fresh split (gpui-guide coding-guides.md, element.md):
//!
//! - ViewerElement (element.rs) is a fresh value per
//!   render carrying a rebuilt Rc<Vec<PageView>>
//!   snapshot (metadata plus cloned Arc<RenderImage>
//!   handles from the PageCache; no pixel allocation) and a
//!   cloned handle to the retained state.
//! - ViewerState (here) is the retained Entity the
//!   element reads its scroll offset from and publishes
//!   measurements into. Prepaint publishing bounds, the
//!   visible range, and the content height is measurement,
//!   not a business operation (plan 7.2, paint.md Brush
//!   pattern): the element never talks to the PageCache.
//!   The host panel reacts to the published range from its
//!   own observer path and forwards it to the cache, so
//!   the cache's settle/decode windows follow the real
//!   scroll range instead of the static list's whole-list
//!   window (#135 seam).

pub(crate) mod element;

use std::ops::Range;

use gpui_kit::{Bounds, Context, Pixels, px};

pub(crate) use element::{PageView, ViewerElement};

/// Inset between the viewport edge and the page column on
/// every side, and the vertical spacing between stacked
/// pages. These pin the current GPUI page-list layout
/// (#132: p_3 padding and gap_3 in page_list.rs at the
/// default 16px rem), so the viewer replacing that list
/// keeps the same content width and page spacing the
/// editor already shows. The legacy Iced tile layout
/// reserved a 10px scrollbar gutter instead
/// (ui/src/main_area/viewer/layout.rs); the GPUI viewer
/// draws its own scrollbar with scroll (#137), which is
/// where a gutter reservation belongs.
pub(crate) const VIEWER_PAGE_PADDING: f32 = 12.0;
/// See VIEWER_PAGE_PADDING.
pub(crate) const VIEWER_PAGE_SPACING: f32 = 12.0;

/// Retained viewer state (plan 7.2): the scroll offset
/// plus the last measurement prepaint published. Scroll
/// changes arrive with #137; until then the offset is
/// set programmatically through set_scroll_offset_y
/// (tests, and the future scroll handlers).
pub(crate) struct ViewerState {
    scroll_offset_y: Pixels,
    viewport_bounds: Option<Bounds<Pixels>>,
    visible_range: Option<Range<usize>>,
    content_height: Pixels,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewerState {
    pub(crate) fn new() -> Self {
        Self {
            scroll_offset_y: px(0.),
            viewport_bounds: None,
            visible_range: None,
            content_height: px(0.),
        }
    }

    /// Vertical scroll offset in content coordinates: the
    /// content y shown at the viewport's top edge.
    pub(crate) fn scroll_offset_y(&self) -> Pixels {
        self.scroll_offset_y
    }

    /// Move the scroll offset (clamped at the top; the
    /// bottom clamp against the measured content height is
    /// scroll behaviour owned by #137). Notifies so the
    /// hosting panel repaints.
    pub(crate) fn set_scroll_offset_y(&mut self, offset: Pixels, cx: &mut Context<Self>) {
        let clamped = if f32::from(offset) < 0.0 { px(0.) } else { offset };
        if clamped != self.scroll_offset_y {
            self.scroll_offset_y = clamped;
            cx.notify();
        }
    }

    /// Resolved viewport bounds from the last prepaint.
    pub(crate) fn viewport_bounds(&self) -> Option<Bounds<Pixels>> {
        self.viewport_bounds
    }

    /// Page-index range intersecting the viewport at the
    /// last prepaint, in current display order.
    pub(crate) fn visible_range(&self) -> Option<Range<usize>> {
        self.visible_range.clone()
    }

    /// Total stacked content height (padding included) at
    /// the last measured width.
    pub(crate) fn content_height(&self) -> Pixels {
        self.content_height
    }

    /// Record one frame's measurement. Called from the
    /// element's prepaint (measurement only, guide
    /// paint.md); returns whether anything changed. Does
    /// not notify: publishing must not schedule a render
    /// from inside prepaint. The host panel forwards the
    /// range to the PageCache from its observer path.
    pub(crate) fn publish_measurement(
        &mut self,
        bounds: Bounds<Pixels>,
        visible_range: Range<usize>,
        content_height: Pixels,
    ) -> bool {
        let changed = self.viewport_bounds != Some(bounds)
            || self.visible_range.as_ref() != Some(&visible_range)
            || self.content_height != content_height;
        self.viewport_bounds = Some(bounds);
        self.visible_range = Some(visible_range);
        self.content_height = content_height;
        changed
    }
}