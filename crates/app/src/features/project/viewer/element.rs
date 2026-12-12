//! The custom viewer Element (issue #136, plan 7.2):
//! three GPUI phases over a fresh per-render snapshot.
//!
//! - request_layout registers a full-size style with no
//!   children (the element owns its viewport; there is no
//!   nested scroll region) and captures the scroll offset
//!   from the retained ViewerState into ViewerLayout,
//!   which flows to both later phases (element.md).
//! - prepaint is the first phase with resolved bounds, so
//!   it computes the content width (rem-derived padding),
//!   the stacked tile rects, and the visible range, and
//!   keeps only the visible tiles for painting. Before the
//!   range it resolves the scroll offset for this frame
//!   geometry through ViewerState (#137: centre-anchor
//!   preservation across resize/zoom, pending anchor and
//!   reveal requests, rem invalidation revision), so the
//!   tiles already use the corrected offset. It publishes
//!   that measurement (bounds, range, content height) into
//!   ViewerState and performs no business operation: it
//!   never touches the PageCache (the host panel forwards
//!   the published range from its observer path).
//! - paint submits window.paint_image for each visible
//!   tile that has a decoded tier, clipped to the element
//!   bounds, then the scrollbar track and thumb quads from
//!   the resolved geometry (#137). Prepaint also inserts
//!   hitboxes for the viewport, the clipped visible tiles,
//!   and the scrollbar strip (#138), and paint registers
//!   the pointer listeners those hitboxes gate: pure
//!   input::resolve_hit decides the region, the input.rs
//!   state machine transitions it, and scrollbar drags
//!   drive the #137 scroll seams. Entry/handle/toolbar
//!   hitboxes join when those layers paint (#139/#140);
//!   overlays and text are later Phase 5 work.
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
use gpui_kit::component::Theme;
use gpui_kit::{
    App, Bounds, Corners, CursorStyle, Element, ElementId, Entity, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, RenderImage, Style, Window, fill, point, px, relative, size,
};

use super::super::page_cache::PageEntry;
use super::input::{HitContext, ScrollDragGeometry, resolve_hit};
use super::scroll::{ScrollbarGeometry, scrollbar_geometry};
use super::{ViewerState, viewer_page_padding, viewer_page_spacing};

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

/// Scrollbar hitboxes inserted in prepaint (front-most,
/// #138): the track strip and the thumb itself, carrying
/// the paint-phase cursor style and gating nothing by
/// themselves (the pure resolver assigns precedence).
struct ScrollbarHitboxes {
    track: Hitbox,
    thumb: Hitbox,
}

/// Carried from prepaint into paint: only the visible
/// tiles, the scrollbar geometry when the content
/// overflows the viewport, the frame hitboxes (#138),
/// plus the frame range and content height for the
/// phases and tests that read measurements back.
#[allow(dead_code)]
pub(crate) struct ViewerPrepaint {
    tiles: Vec<ViewerTile>,
    visible_range: Range<usize>,
    content_height: Pixels,
    scrollbar: Option<ScrollbarGeometry>,
    viewport_hitbox: Hitbox,
    tile_hitboxes: Vec<(usize, Hitbox)>,
    scrollbar_hitboxes: Option<ScrollbarHitboxes>,
}

/// Width available to page tiles inside the viewport:
/// the rem-derived page padding on both sides (#132 p_3),
/// clamped at zero. Keyed by rem_size so an application
/// zoom re-derives the width (coding-guides: cached layout
/// must include window.rem_size() in its key).
fn content_width(viewport_width: Pixels, rem_size: Pixels) -> Pixels {
    let width = f32::from(viewport_width) - 2.0 * f32::from(viewer_page_padding(rem_size));
    px(width.max(0.0))
}

/// Intersection of two window-space rects, clamped to
/// a non-negative size (empty when disjoint). Tile
/// hitboxes use it so a tile straddling the viewport
/// edge is hoverable only where it is actually painted
/// and clipped, never in the region below/above the
/// viewport that its unclipped rect extends into.
fn intersect_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Bounds<Pixels> {
    let left = f32::from(a.origin.x).max(f32::from(b.origin.x));
    let top = f32::from(a.origin.y).max(f32::from(b.origin.y));
    let right = (f32::from(a.origin.x) + f32::from(a.size.width))
        .min(f32::from(b.origin.x) + f32::from(b.size.width));
    let bottom = (f32::from(a.origin.y) + f32::from(a.size.height))
        .min(f32::from(b.origin.y) + f32::from(b.size.height));
    Bounds {
        origin: point(px(left), px(top)),
        size: size(px((right - left).max(0.0)), px((bottom - top).max(0.0))),
    }
}

/// One page's span in stacked content coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TileSpan {
    y: Pixels,
    height: Pixels,
}

/// Stack the pages at the given viewport width and rem
/// size and return the spans, the total content height
/// (padding included; 0 for an empty project), and the
/// content width the heights were derived from. A page
/// with no usable source width lays out at height 0, as
/// in the legacy tile_layout.
fn layout_tiles(
    pages: &[PageView],
    viewport_width: Pixels,
    rem_size: Pixels,
) -> (Vec<TileSpan>, Pixels, Pixels) {
    let width = content_width(viewport_width, rem_size);
    let padding = viewer_page_padding(rem_size);
    let spacing = viewer_page_spacing(rem_size);
    let mut spans = Vec::with_capacity(pages.len());
    let mut y = padding;
    for (index, page) in pages.iter().enumerate() {
        if index > 0 {
            y = y + spacing;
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
        y + padding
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
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Rem size is read here, in the first phase with a
        // resolved window: padding, content width, and the
        // state layout revision all key on it, so an
        // application zoom re-derives the geometry instead
        // of painting the old zoom layout.
        let rem_size = window.rem_size();
        let padding = viewer_page_padding(rem_size);
        let (spans, content_height, width) =
            layout_tiles(&self.pages, bounds.size.width, rem_size);
        // Scroll resolution (#137): the offset captured at
        // request_layout is resolved against this frame
        // geometry (anchor preservation, pending anchor /
        // reveal, clamping, rem revision) before the range
        // and tiles are computed, so they use the corrected
        // offset in this same frame. Measurement resolution
        // only: no cache calls, no notify from prepaint.
        let effective_offset = self.viewer_state.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(
                layout.scroll_offset_y,
                bounds,
                content_height,
                rem_size,
            )
        });
        let range = visible_range(&spans, effective_offset, bounds.size.height);
        let mut tiles = Vec::with_capacity(range.end - range.start);
        for index in range.clone() {
            let span = &spans[index];
            tiles.push(ViewerTile {
                bounds: Bounds {
                    origin: point(
                        bounds.origin.x + padding,
                        bounds.origin.y + span.y - effective_offset,
                    ),
                    size: size(width, span.height),
                },
                image: self.pages[index].image.clone(),
            });
        }
        // Publication only (plan 7.2): record the range this
        // frame resolved so the host panel (which forwards
        // it to the PageCache from its observer path) and
        // later phases (the editor inline-edit rect) can
        // read current geometry without re-deriving it.
        let scrollbar = scrollbar_geometry(bounds, effective_offset, content_height);
        // Hitboxes (#138, element.md: prepaint owns
        // hit testing). Insertion order is paint order:
        // viewport first, clipped tiles next, scrollbar
        // strip front-most. All Normal behaviour: they
        // do not occlude each other; input::resolve_hit
        // assigns precedence in the listeners.
        let viewport_hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut tile_hitboxes = Vec::with_capacity(tiles.len());
        for (offset_in_range, tile) in tiles.iter().enumerate() {
            let clipped = intersect_bounds(tile.bounds, bounds);
            if f32::from(clipped.size.width) > 0.0 && f32::from(clipped.size.height) > 0.0 {
                tile_hitboxes.push((
                    range.start + offset_in_range,
                    window.insert_hitbox(clipped, HitboxBehavior::Normal),
                ));
            }
        }
        let scrollbar_hitboxes = scrollbar.map(|geometry| ScrollbarHitboxes {
            track: window.insert_hitbox(geometry.track, HitboxBehavior::Normal),
            thumb: window.insert_hitbox(geometry.thumb, HitboxBehavior::Normal),
        });
        let _ = self.viewer_state.update(cx, |state, _cx| {
            state.publish_visible_range(range.clone())
        });
        ViewerPrepaint {
            tiles,
            visible_range: range,
            content_height,
            scrollbar,
            viewport_hitbox,
            tile_hitboxes,
            scrollbar_hitboxes,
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
        cx: &mut App,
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
        // Scrollbar (#137): theme-derived track and thumb
        // quads over the painted pages. Geometry comes from
        // the pure scroll maths resolved in prepaint. No raw
        // color literals: both tones derive from the
        // semantic muted-foreground token at different
        // opacities.
        if let Some(scrollbar) = &prepaint.scrollbar {
            let muted = Theme::global(cx).muted_foreground;
            window.paint_quad(fill(scrollbar.track, muted.opacity(0.12)));
            window.paint_quad(fill(scrollbar.thumb, muted.opacity(0.38)));
        }

        // Pointer input (#138): hover/press positions are
        // gated on the prepaint hitboxes (element.md
        // pattern); region resolution itself is the pure
        // input::resolve_hit over the same rects, so
        // routed input matches the tested maths. The
        // listeners are frame-local (cleared next frame,
        // re-registered by the next paint). Entry/handle/
        // toolbar regions join the resolver context when
        // those layers paint (#139/#140); the scrollbar
        // drag below is live today and drives the #137
        // scroll seams. Tile hitboxes ride along in the
        // prepaint state for the per-region cursors those
        // issues attach.
        if let Some(scrollbar_hitboxes) = &prepaint.scrollbar_hitboxes {
            // Legacy cursor mapping (input.rs): pointing
            // hand over the scrollbar strip. Page tiles
            // and the bare viewport keep the default
            // arrow, so they set no style.
            window.set_cursor_style(CursorStyle::PointingHand, &scrollbar_hitboxes.track);
            window.set_cursor_style(CursorStyle::PointingHand, &scrollbar_hitboxes.thumb);
        }
        // An active press grabs everywhere (legacy: every
        // non-None interaction), including past the
        // viewport edge; the window style takes precedence
        // over hitbox styles.
        if self.viewer_state.read(cx).pointer().is_press_active() {
            window.set_window_cursor_style(CursorStyle::ClosedHand);
        }

        let tile_rects: Rc<Vec<(usize, Bounds<Pixels>)>> = Rc::new(
            prepaint
                .visible_range
                .clone()
                .zip(prepaint.tiles.iter().map(|tile| tile.bounds))
                .collect(),
        );
        let scrollbar_snapshot = prepaint.scrollbar;
        let viewport_bounds = bounds;

        let down_state = self.viewer_state.clone();
        let down_rects = tile_rects.clone();
        let down_viewport_hitbox = prepaint.viewport_hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            if !down_viewport_hitbox.is_hovered_at(event.position, window) {
                return;
            }
            let ctx = HitContext {
                viewport: viewport_bounds,
                tiles: &down_rects,
                entries: &[],
                selected: None,
                scrollbar: scrollbar_snapshot,
                show_overlay_buttons: false,
            };
            let region = resolve_hit(&ctx, event.position);
            let _ = down_state.update(cx, |state, cx| {
                let outcome = state.pointer_mut().on_down(
                    region,
                    event.position,
                    event.modifiers,
                    event.click_count,
                    scrollbar_snapshot,
                );
                if let Some(offset) = outcome.scroll_to {
                    state.set_scroll_offset_y(offset, cx);
                }
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });

        let move_state = self.viewer_state.clone();
        let move_rects = tile_rects.clone();
        let move_viewport_hitbox = prepaint.viewport_hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let _ = move_state.update(cx, |state, cx| {
                let press_active = state.pointer().is_press_active();
                if !press_active
                    && !move_viewport_hitbox.is_hovered_at(event.position, window)
                {
                    return;
                }
                let hover_region = if press_active {
                    None
                } else {
                    let ctx = HitContext {
                        viewport: viewport_bounds,
                        tiles: &move_rects,
                        entries: &[],
                        selected: None,
                        scrollbar: scrollbar_snapshot,
                        show_overlay_buttons: false,
                    };
                    resolve_hit(&ctx, event.position)
                };
                // Live scrollbar geometry at the current
                // offset, rebuilt per move (as legacy
                // rebuilt thumb_rect); the grab offset
                // stored in the press does the rest.
                let drag_geometry = state.scrollbar().map(|geometry| ScrollDragGeometry {
                    track: geometry.track,
                    thumb: geometry.thumb,
                    content_height: state.content_height(),
                    viewport_height: state
                        .viewport_bounds()
                        .map(|measured| measured.size.height)
                        .unwrap_or_else(|| px(0.0)),
                });
                let outcome = state.pointer_mut().on_move(
                    hover_region,
                    event.position,
                    event.modifiers,
                    drag_geometry,
                );
                if let Some(offset) = outcome.scroll_to {
                    state.set_scroll_offset_y(offset, cx);
                }
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });

        let up_state = self.viewer_state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            let _ = up_state.update(cx, |state, cx| {
                let outcome = state.pointer_mut().on_up(event.modifiers);
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });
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
    /// the rem-derived layout constants (page_list
    /// p_3/gap_3 = 0.75rem: at a 16px rem that is the 12px
    /// padding each side, 12px between pages the skeleton
    /// pinned; at a 32px rem the same classes derive 24px).
    #[test]
    fn content_width_and_stacking_match_current_constants() {
        let rem = px(16.0);
        assert_eq!(content_width(px(412.0), rem), px(388.0));
        assert_eq!(content_width(px(24.0), rem), px(0.0));
        assert_eq!(content_width(px(10.0), rem), px(0.0));
        // Rem invalidation: zooming the base font to 32px
        // re-derives the padding instead of reusing 12px.
        assert_eq!(content_width(px(124.0), px(32.0)), px(76.0));

        let pages = vec![page(0, 100.0, 100.0), page(1, 100.0, 50.0), page(2, 50.0, 100.0)];
        let (spans, content_height, width) = layout_tiles(&pages, px(124.0), rem);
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
        let (spans, content_height, _width) = layout_tiles(&pages, px(124.0), px(16.0));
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
        let (empty_spans, empty_height, _w) = layout_tiles(&[], px(124.0), px(16.0));
        assert_eq!(empty_height, px(0.0));
        assert_eq!(visible_range(&empty_spans, px(0.0), px(224.0)), 0..0);

        let pages = hundred_pages();
        let (spans, _h, _w) = layout_tiles(&pages, px(124.0), px(16.0));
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

        // Rem-derived stacking (#137): expected content
        // height from the window rem size the frame
        // actually resolved (0.75rem padding and spacing).
        let rem = f32::from(cx.update(|window, _cx| window.rem_size()));
        let padding = 0.75 * rem;
        let page_height = (124.0 - 2.0 * padding).max(0.0);
        let expected_content = padding + 100.0 * page_height + 99.0 * padding + padding;
        let content_height = state.read_with(cx, |state, _cx| state.content_height());
        assert!(
            (f32::from(content_height) - expected_content).abs() <= 0.01,
            "100 pages stack to the rem-derived height: {content_height:?} vs {expected_content}"
        );
        let rem_seen = state.read_with(cx, |state, _cx| state.last_rem_size());
        assert_eq!(rem_seen, Some(px(rem)), "prepaint records the frame rem size");

        // At scroll 0 the scrollbar thumb sits at the
        // track top (#137 geometry published on the state).
        let scrollbar = state.read_with(cx, |state, _cx| state.scrollbar());
        let scrollbar = scrollbar.expect("scrollbar published while content overflows");
        assert_eq!(scrollbar.thumb.origin.y, scrollbar.track.origin.y);

        // Scroll to the very bottom through the retained
        // state (the #137 seam), then repaint.
        let bottom = px(f32::from(content_height) - 224.0);
        cx.update(|_window, cx| {
            state.update(cx, |state, cx| {
                state.set_scroll_offset_y(bottom, cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        let at_bottom = state.read_with(cx, |state, _cx| state.visible_range());
        let at_bottom = at_bottom.expect("range published at the bottom");
        assert_eq!(at_bottom.end, 100, "range ends at the last page at the bottom");
        assert!(at_bottom.contains(&99), "last page is visible at the bottom");

        // At max offset the thumb bottom reaches the track
        // bottom: the scrollbar reflects the bottom.
        let scrollbar = state.read_with(cx, |state, _cx| state.scrollbar());
        let scrollbar = scrollbar.expect("scrollbar still published at the bottom");
        let thumb_bottom = f32::from(scrollbar.thumb.origin.y + scrollbar.thumb.size.height);
        let track_bottom = f32::from(scrollbar.track.origin.y + scrollbar.track.size.height);
        assert!(
            (thumb_bottom - track_bottom).abs() <= 0.01,
            "thumb reaches track bottom at max offset: {thumb_bottom} vs {track_bottom}"
        );
    }

    /// Acceptance (#138): VisualTestContext covers click
    /// and drag over the mounted element. Hovering the
    /// scrollbar thumb records the hover region (and its
    /// pointing-hand cursor mapping); pressing it, moving,
    /// and releasing scrolls through the #137 seam to the
    /// pure drag-maths offset and emits DragStarted /
    /// DragEnded exactly once (a repeated release emits
    /// nothing); a tile press/release is a click-side
    /// gesture with no drag events and no stuck press.
    #[gpui_kit::test]
    fn viewer_scrollbar_drag_scrolls_and_emits_once(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::{CursorStyle, Modifiers, MouseButton, point};

        use crate::features::project::viewer::hit_test::{
            scrollbar_grab_offset, scrollbar_offset_for_pointer,
        };
        use crate::features::project::viewer::input::{
            HitRegion, ViewerDragKind, ViewerEvent, cursor_for_region,
        };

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

        // Record every ViewerEvent delivered after this
        // subscription (the home_view test pattern).
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event, _app| {
                seen.borrow_mut().push(*event);
            })
        });

        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let geometry = state
            .read_with(vcx, |state, _cx| state.scrollbar())
            .expect("scrollbar published while content overflows");
        let content_height = state.read_with(vcx, |state, _cx| state.content_height());
        let thumb_centre = point(
            geometry.thumb.origin.x + geometry.thumb.size.width / 2.0,
            geometry.thumb.origin.y + geometry.thumb.size.height / 2.0,
        );

        // Hover over the thumb: region recorded, cursor
        // mapping is the pointing hand.
        vcx.simulate_mouse_move(
            thumb_centre,
            Option::<MouseButton>::None,
            Modifiers::default(),
        );
        let hover = state.read_with(vcx, |state, _cx| state.pointer().hover());
        assert_eq!(hover, Some(HitRegion::ScrollbarThumb), "thumb hover recorded");
        assert_eq!(cursor_for_region(hover), CursorStyle::PointingHand);

        // Press: DragStarted once, no scroll yet.
        vcx.simulate_mouse_down(thumb_centre, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 1, "one drag-start on press: {events:?}");
            assert_eq!(
                events[0],
                ViewerEvent::DragStarted {
                    kind: ViewerDragKind::Scrollbar,
                    press_point: thumb_centre,
                }
            );
        }
        assert!(
            state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "press active after thumb press"
        );

        // Drag down: the offset follows the pure legacy
        // grab maths and no second start fires.
        let move_to = point(thumb_centre.x, viewport.origin.y + px(120.0));
        vcx.simulate_mouse_move(move_to, MouseButton::Left, Modifiers::default());
        let expected = scrollbar_offset_for_pointer(
            move_to.y,
            geometry.track,
            geometry.thumb,
            scrollbar_grab_offset(thumb_centre.y, geometry.thumb),
            content_height,
            viewport.size.height,
        );
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert!(
            (f32::from(offset) - f32::from(expected)).abs() <= 0.01,
            "drag scrolls to the grab-maths offset: {offset:?} vs {expected:?}"
        );
        assert!(offset != px(0.0), "drag moved the offset from the top");
        assert_eq!(seen_events.borrow().len(), 1, "no second drag-start during the drag");

        // Release away from the thumb: DragEnded once;
        // a repeated release re-emits nothing.
        let release_at = point(viewport.origin.x + px(5.0), viewport.origin.y + px(5.0));
        vcx.simulate_mouse_up(release_at, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 2, "drag-end fires on release: {events:?}");
            assert_eq!(
                events[1],
                ViewerEvent::DragEnded {
                    kind: ViewerDragKind::Scrollbar,
                    press_point: thumb_centre,
                }
            );
        }
        assert!(
            !state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "press cleared on release"
        );
        vcx.simulate_mouse_up(release_at, MouseButton::Left, Modifiers::default());
        assert_eq!(seen_events.borrow().len(), 2, "repeated release emits nothing");

        // Click side: hovering a page tile records the
        // tile region; press+release emits no drag events
        // and leaves no stuck press.
        let tile_point = point(viewport.origin.x + px(20.0), viewport.origin.y + px(20.0));
        vcx.simulate_mouse_move(
            tile_point,
            Option::<MouseButton>::None,
            Modifiers::default(),
        );
        let hover = state.read_with(vcx, |state, _cx| state.pointer().hover());
        assert!(
            matches!(hover, Some(HitRegion::Tile { .. })),
            "tile hover recorded: {hover:?}"
        );
        vcx.simulate_mouse_down(tile_point, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(tile_point, MouseButton::Left, Modifiers::default());
        assert_eq!(seen_events.borrow().len(), 2, "tile click emits no drag events");
        assert!(
            !state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "tile click leaves no stuck press"
        );
    }
}