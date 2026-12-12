//! The custom viewer Element (issue #136, plan 7.2):
//! three GPUI phases over a fresh per-render snapshot.
//!
//! - request_layout registers a full-size style with no
//!   children (the element owns its viewport; there is no
//!   nested scroll region) and captures the scroll offset
//!   from the retained ViewerState into ViewerLayout,
//!   which flows to both later phases (element.md).
//! - prepaint is the first phase with resolved bounds, so
//!   it computes the content width, the stacked tile
//!   rects, and the visible range, and keeps only the
//!   visible tiles for painting. It publishes that
//!   measurement (bounds, range, content height) into
//!   ViewerState and performs no business operation: it
//!   never touches the PageCache (the host panel forwards
//!   the published range from its observer path).
//! - paint submits window.paint_image for each visible
//!   tile that has a decoded tier, clipped to the element
//!   bounds. No hitboxes, input listeners, overlays, or
//!   text: those are #138/#139/#140.
//!
//! Geometry mirrors the legacy tile maths
//! (ui/src/main_area/viewer/layout.rs + scroll.rs):
//! tile height = content width * source height / source
//! width, stacked in order, and a tile is visible when
//! its span intersects the scrolled viewport with strict
//! inequalities (y + height > top && y < bottom). The
//! GPUI constants it adds on top are the viewer padding
//! and page spacing pinned in mod.rs.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::ImageId;
use gpui_kit::{
    App, Bounds, Corners, Element, ElementId, Entity, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, RenderImage, Style, Window, point, px, relative, size,
};

use super::super::page_cache::PageEntry;
use super::{VIEWER_PAGE_PADDING, VIEWER_PAGE_SPACING, ViewerState};

/// One page as the viewer needs it for one frame: stable
/// identity, source geometry for the tile rect, and the
/// best retained tier image handle from the PageCache.
/// Cloning a PageView clones the Arc only; page pixels are
/// never allocated per frame.
#[derive(Clone)]
pub(crate) struct PageView {
    pub(crate) image_id: ImageId,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) image: Option<Arc<RenderImage>>,
}

impl PageView {
    /// Snapshot one cache entry for this frame (best tier:
    /// full when decoded, thumb otherwise, via
    /// PageEntry::image).
    pub(crate) fn from_entry(entry: &PageEntry) -> Self {
        Self {
            image_id: entry.image_id(),
            width: entry.width(),
            height: entry.height(),
            image: entry.image().cloned(),
        }
    }
}

/// Carried from request_layout into prepaint and paint: the
/// scroll offset the layout pass read from ViewerState.
pub(crate) struct ViewerLayout {
    scroll_offset_y: Pixels,
}

/// One visible page prepared by prepaint: its rect in
/// window coordinates (unclipped; paint masks to the
/// element bounds) and its image handle, when decoded.
struct ViewerTile {
    bounds: Bounds<Pixels>,
    image: Option<Arc<RenderImage>>,
}

/// Carried from prepaint into paint: only the visible
/// tiles, plus the frame's range and content height for
/// the phases and tests that read measurements back.
#[allow(dead_code)]
pub(crate) struct ViewerPrepaint {
    tiles: Vec<ViewerTile>,
    visible_range: Range<usize>,
    content_height: Pixels,
}

/// Width available to page tiles inside the viewport:
/// the current page-list padding on both sides (#132
/// p_3), clamped at zero.
fn content_width(viewport_width: Pixels) -> Pixels {
    let width = f32::from(viewport_width) - 2.0 * VIEWER_PAGE_PADDING;
    px(width.max(0.0))
}

/// One page's span in stacked content coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TileSpan {
    y: Pixels,
    height: Pixels,
}

/// Stack the pages at the given viewport width and
/// return the spans, the total content height (padding
/// included; 0 for an empty project), and the content
/// width the heights were derived from. A page with no
/// usable source width lays out at height 0, as in the
/// legacy tile_layout.
fn layout_tiles(
    pages: &[PageView],
    viewport_width: Pixels,
) -> (Vec<TileSpan>, Pixels, Pixels) {
    let width = content_width(viewport_width);
    let mut spans = Vec::with_capacity(pages.len());
    let mut y = px(VIEWER_PAGE_PADDING);
    for (index, page) in pages.iter().enumerate() {
        if index > 0 {
            y = y + px(VIEWER_PAGE_SPACING);
        }
        let height = if f32::from(width) > 0.0 && page.width > 0.0 {
            px(f32::from(width) * page.height / page.width)
        } else {
            px(0.0)
        };
        spans.push(TileSpan { y, height });
        y = y + height;
    }
    let content_height = if pages.is_empty() {
        px(0.0)
    } else {
        y + px(VIEWER_PAGE_PADDING)
    };
    (spans, content_height, width)
}

/// Pages intersecting the scrolled viewport, with the
/// legacy strict-intersection semantics. When nothing
/// intersects (empty project, zero-height viewport, or
/// scrolled past the end) the range is empty at the end
/// of the list, which the PageCache clamps on intake.
fn visible_range(
    spans: &[TileSpan],
    scroll_offset_y: Pixels,
    viewport_height: Pixels,
) -> Range<usize> {
    let page_count = spans.len();
    let top = f32::from(scroll_offset_y);
    let bottom = top + f32::from(viewport_height);
    let mut first: Option<usize> = None;
    let mut last: Option<usize> = None;
    for (index, span) in spans.iter().enumerate() {
        let y = f32::from(span.y);
        if y + f32::from(span.height) > top && y < bottom {
            if first.is_none() {
                first = Some(index);
            }
            last = Some(index);
        }
    }
    match (first, last) {
        (Some(first), Some(last)) => first..last + 1,
        _ => page_count..page_count,
    }
}

/// The viewer element: a fresh value per render (plan
/// 7.2), built by the hosting panel from a PageCache
/// snapshot and the retained ViewerState handle.
pub(crate) struct ViewerElement {
    pages: Rc<Vec<PageView>>,
    viewer_state: Entity<ViewerState>,
}

impl ViewerElement {
    pub(crate) fn new(pages: Rc<Vec<PageView>>, state: Entity<ViewerState>) -> Self {
        Self {
            pages,
            viewer_state: state,
        }
    }
}

// No manual IntoElement impl: gpui-pre provides the
// blanket impl for Element types (aurora.rs precedent),
// and a manual one conflicts with it (E0119, CI run
// 48934599083).

impl Element for ViewerElement {
    type RequestLayoutState = ViewerLayout;
    type PrepaintState = ViewerPrepaint;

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
        // No children and no nested scroll: the element
        // fills the bounds its parent offers and owns the
        // viewport inside them (aurora.rs precedent).
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        let layout = ViewerLayout {
            scroll_offset_y: self.viewer_state.read(cx).scroll_offset_y(),
        };
        (window.request_layout(style, None, cx), layout)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        _: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (spans, content_height, width) = layout_tiles(&self.pages, bounds.size.width);
        let range = visible_range(&spans, layout.scroll_offset_y, bounds.size.height);
        let mut tiles = Vec::with_capacity(range.end - range.start);
        for index in range.clone() {
            let span = &spans[index];
            tiles.push(ViewerTile {
                bounds: Bounds {
                    origin: point(
                        bounds.origin.x + px(VIEWER_PAGE_PADDING),
                        bounds.origin.y + span.y - layout.scroll_offset_y,
                    ),
                    size: size(width, span.height),
                },
                image: self.pages[index].image.clone(),
            });
        }
        // Measurement publication only (plan 7.2): record
        // what this frame resolved so the host panel and
        // later phases (#137 scroll clamping, the editor's
        // inline-edit rect) can read current geometry
        // without re-deriving it. No cache calls, no
        // notify from inside prepaint.
        let _ = self.viewer_state.update(cx, |state, _cx| {
            state.publish_measurement(bounds, range.clone(), content_height)
        });
        ViewerPrepaint {
            tiles,
            visible_range: range,
            content_height,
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
        // Only visible tiles are in the prepaint state, so
        // a 100-page project paints its on-screen pages
        // and nothing else. The element bounds are the
        // content mask, clipping tiles that straddle the
        // viewport edge. Pages without a decoded tier
        // paint nothing yet (placeholder treatment is
        // painting-tier work, #139).
        for tile in &prepaint.tiles {
            if let Some(image) = &tile.image {
                let _ = window.paint_image(
                    tile.bounds,
                    bounds,
                    Corners::default(),
                    Arc::clone(image),
                    0,
                    false,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use easyscanlate_model::ImageId;
    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, RenderImage,
        Styled as _, TestAppContext, Window, div, px,
    };
    use gpui_kit::test::TestWindowExt as _;

    use super::{PageView, ViewerElement, content_width, layout_tiles, visible_range};
    use crate::bootstrap::init_app;
    use crate::features::project::viewer::ViewerState;

    fn page(id: u64, width: f32, height: f32) -> PageView {
        PageView {
            image_id: ImageId(id),
            width,
            height,
            image: None,
        }
    }

    fn hundred_pages() -> Vec<PageView> {
        (0..100).map(|id| page(id, 100.0, 100.0)).collect()
    }

    /// Acceptance: content width and page spacing match
    /// the current layout constants (page_list p_3/gap_3:
    /// 12px padding each side, 12px between pages).
    #[test]
    fn content_width_and_stacking_match_current_constants() {
        assert_eq!(content_width(px(412.0)), px(388.0));
        assert_eq!(content_width(px(24.0)), px(0.0));
        assert_eq!(content_width(px(10.0)), px(0.0));

        let pages = vec![page(0, 100.0, 100.0), page(1, 100.0, 50.0), page(2, 50.0, 100.0)];
        let (spans, content_height, width) = layout_tiles(&pages, px(124.0));
        assert_eq!(width, px(100.0));
        assert_eq!(spans[0].y, px(12.0));
        assert_eq!(spans[0].height, px(100.0));
        assert_eq!(spans[1].y, px(124.0));
        assert_eq!(spans[1].height, px(50.0));
        assert_eq!(spans[2].y, px(186.0));
        assert_eq!(spans[2].height, px(200.0));
        assert_eq!(content_height, px(398.0));
    }

    /// Acceptance: a 100-page fixture resolves to only
    /// the visible pages at the top, and to the final
    /// page when scrolled to the bottom.
    #[test]
    fn visible_range_covers_first_and_last_of_100_pages() {
        let pages = hundred_pages();
        let (spans, content_height, _width) = layout_tiles(&pages, px(124.0));
        assert_eq!(content_height, px(11212.0));

        let at_top = visible_range(&spans, px(0.0), px(224.0));
        assert_eq!(at_top, 0..2, "only the pages on screen are visible");

        let bottom_scroll = px(f32::from(content_height) - 224.0);
        let at_bottom = visible_range(&spans, bottom_scroll, px(224.0));
        assert_eq!(at_bottom, 98..100);
        assert!(at_bottom.contains(&99), "last page is visible at the bottom");

        // Strict legacy intersection: a tile ending
        // exactly at the scroll top is not visible.
        let at_edge = visible_range(&spans, px(112.0), px(224.0));
        assert_eq!(at_edge, 1..3);
    }

    /// Empty project and scrolled-past-the-end both yield
    /// an empty range instead of a bogus page.
    #[test]
    fn visible_range_is_empty_without_pages_or_past_the_end() {
        let (empty_spans, empty_height, _w) = layout_tiles(&[], px(124.0));
        assert_eq!(empty_height, px(0.0));
        assert_eq!(visible_range(&empty_spans, px(0.0), px(224.0)), 0..0);

        let pages = hundred_pages();
        let (spans, _h, _w) = layout_tiles(&pages, px(124.0));
        assert_eq!(visible_range(&spans, px(99999.0), px(224.0)), 100..100);
    }

    struct ViewerHost {
        pages: Rc<Vec<PageView>>,
        state: Entity<ViewerState>,
    }

    impl Render for ViewerHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(124.0))
                .h(px(224.0))
                .child(ViewerElement::new(self.pages.clone(), self.state.clone()))
        }
    }

    /// Acceptance (visual): the mounted element paints
    /// from the 100-page fixture, prepaint publishes the
    /// first pages' range at scroll 0, and after jumping
    /// the retained scroll offset to the bottom the same
    /// surface publishes a range ending at the last page.
    #[gpui_kit::test]
    fn viewer_element_paints_100_page_fixture_first_and_last(cx: &mut TestAppContext) {
        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let pages: Rc<Vec<PageView>> = Rc::new(
            (0..100)
                .map(|id| PageView {
                    image_id: ImageId(id),
                    width: 100.0,
                    height: 100.0,
                    image: Some(Arc::clone(&image)),
                })
                .collect(),
        );
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, cx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
        });
        cx.update(|window, cx| window.render_frame(cx));

        let at_top = state.read_with(cx, |state, _cx| state.visible_range());
        assert_eq!(at_top, Some(0..2), "first pages visible at scroll 0");
        let bounds = state.read_with(cx, |state, _cx| state.viewport_bounds());
        let bounds = bounds.expect("prepaint publishes viewport bounds");
        assert_eq!(f32::from(bounds.size.width), 124.0);
        assert_eq!(f32::from(bounds.size.height), 224.0);

        // Scroll to the very bottom through the retained
        // state (the #137 seam), then repaint.
        cx.update(|_window, cx| {
            state.update(cx, |state, cx| {
                state.set_scroll_offset_y(px(10988.0), cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        let content_height = state.read_with(cx, |state, _cx| state.content_height());
        assert_eq!(content_height, px(11212.0), "100 pages stack to the pinned height");
        let at_bottom = state.read_with(cx, |state, _cx| state.visible_range());
        assert_eq!(
            at_bottom,
            Some(98..100),
            "range ends at the last page when scrolled to the bottom"
        );
    }
}