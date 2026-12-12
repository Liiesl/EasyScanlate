//! Marquee span maths (issue #143, plan 7.2/7.4): pure
//! conversions between window-space drags, stacked-tile
//! content coordinates, and per-page image-space rects,
//! ported from the legacy viewer release path
//! (ui/src/main_area/viewer/mod.rs marquee arms +
//! motion::adjust_selection_points + draw marquee clamp).
//!
//! Coordinate spaces (guide geometry.md):
//! - window space: GPUI pointer positions and tile
//!   bounds (scroll applied).
//! - content space: the stacked page column, x measured
//!   from the tile left edge (padding excluded), y from
//!   the content top with the rem padding included - the
//!   same frame element::layout_tiles stacks spans in.
//! - image space: source pixels of one page; the rect a
//!   ManualSpan carries, so a zoom re-derives the display
//!   rect instead of reusing stale window pixels.

use gpui_kit::{Bounds, Point, Pixels, point, px, size};

/// Smallest accepted marquee edge in image pixels
/// (legacy MIN_INPAINT_EDGE / MIN_OCR_EDGE, both 4.0;
/// app/manual.rs re-checks the same bound on intake).
pub(crate) const MIN_MARQUEE_EDGE: f32 = 4.0;

/// One selected rect in a page's image (source) pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PageRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PageRect {
    /// Whether either edge is below the accepted minimum
    /// (legacy handle_selection intake check).
    pub(crate) fn is_too_small(&self) -> bool {
        self.width < MIN_MARQUEE_EDGE || self.height < MIN_MARQUEE_EDGE
    }
}

/// One page's share of a completed marquee drag: the
/// image-space rect of the drag inside that page. A drag
/// crossing a page seam yields one span per intersected
/// page, sorted by page index (legacy span parity).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ManualSpan {
    pub page_index: usize,
    pub rect: PageRect,
}

/// One stacked page as the span conversion needs it:
/// content-space top and display height plus the source
/// width the display scale derives from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MarqueeTile {
    pub page_index: usize,
    /// Content-space y of the tile top (padding included).
    pub top: Pixels,
    /// Display height in window px at the current zoom.
    pub height: Pixels,
    /// Source image width in image px (0 = unusable tile).
    pub source_width: f32,
}

/// Legacy adjust_selection_points port (motion.rs):
/// Shift makes the drag square (side = larger axis
/// travel, direction signs preserved); Alt makes it
/// centred on the start point (with Shift the larger
/// axis wins both ways). Applied in any translated
/// space unchanged, so the element feeds window points.
pub(crate) fn adjust_points(
    start: Point<Pixels>,
    current: Point<Pixels>,
    square: bool,
    centered: bool,
) -> (Point<Pixels>, Point<Pixels>) {
    let sx = f32::from(start.x);
    let sy = f32::from(start.y);
    let dx = f32::from(current.x) - sx;
    let dy = f32::from(current.y) - sy;
    let make = |x: f32, y: f32| point(px(x), px(y));
    if centered {
        if square {
            let h = dx.abs().max(dy.abs());
            return (make(sx - h, sy - h), make(sx + h, sy + h));
        }
        return (make(sx - dx.abs(), sy - dy.abs()), make(sx + dx.abs(), sy + dy.abs()));
    }
    if square {
        let side = dx.abs().max(dy.abs());
        let sign_x = if dx < 0.0 { -1.0 } else { 1.0 };
        let sign_y = if dy < 0.0 { -1.0 } else { 1.0 };
        return (start, make(sx + side * sign_x, sy + side * sign_y));
    }
    (start, current)
}

/// Axis-aligned bounds between two points, regardless of
/// drag direction (the painted rubber band).
pub(crate) fn normalized_bounds(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    let left = f32::from(a.x).min(f32::from(b.x));
    let top = f32::from(a.y).min(f32::from(b.y));
    let right = f32::from(a.x).max(f32::from(b.x));
    let bottom = f32::from(a.y).max(f32::from(b.y));
    Bounds {
        origin: point(px(left), px(top)),
        size: size(px(right - left), px(bottom - top)),
    }
}

/// Window-space drag bounds to content space: x loses
/// the viewport origin and the left page padding, y
/// loses the viewport origin and regains the scroll
/// offset, so the result is independent of where the
/// viewport sits in the window and how far it scrolled.
pub(crate) fn content_bounds(
    window_rect: Bounds<Pixels>,
    viewport_origin: Point<Pixels>,
    padding: Pixels,
    scroll_offset_y: Pixels,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            window_rect.origin.x - viewport_origin.x - padding,
            window_rect.origin.y - viewport_origin.y + scroll_offset_y,
        ),
        size: window_rect.size,
    }
}

fn finite(value: f32) -> bool {
    value.is_finite()
}

/// Per-page image-space spans for one content-space drag
/// rect (legacy release conversion): x clamps to the
/// tile column, the y range intersects every tile it
/// crosses (seam spans), each slice scales by
/// content_width / source_width, and slices below
/// MIN_MARQUEE_EDGE in image px drop. A zero-width drag
/// selects nothing, as in legacy. Non-finite inputs and
/// unusable tiles (no source width, non-positive scale)
/// yield no span for that tile.
pub(crate) fn spans_for_content_bounds(
    tiles: &[MarqueeTile],
    content_width: Pixels,
    rect: Bounds<Pixels>,
) -> Vec<ManualSpan> {
    let column = f32::from(content_width);
    let x0 = f32::from(rect.origin.x);
    let x1 = x0 + f32::from(rect.size.width);
    let y0 = f32::from(rect.origin.y);
    let y1 = y0 + f32::from(rect.size.height);
    if ![column, x0, x1, y0, y1].iter().all(|v| finite(*v)) || column <= 0.0 {
        return Vec::new();
    }
    let x0 = x0.clamp(0.0, column);
    let x1 = x1.clamp(0.0, column);
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let mut spans = Vec::new();
    for tile in tiles {
        let top = f32::from(tile.top);
        let bottom = top + f32::from(tile.height);
        if !finite(top) || !finite(bottom) || f32::from(tile.height) <= 0.0 {
            continue;
        }
        let iy0 = y0.max(top);
        let iy1 = y1.min(bottom);
        if iy1 <= iy0 {
            continue;
        }
        if !finite(tile.source_width) || tile.source_width <= 0.0 {
            continue;
        }
        let scale = column / tile.source_width;
        if !finite(scale) || scale <= 0.0 {
            continue;
        }
        let rect = PageRect {
            x: x0 / scale,
            y: (iy0 - top) / scale,
            width: (x1 - x0) / scale,
            height: (iy1 - iy0) / scale,
        };
        if !rect.is_too_small() {
            spans.push(ManualSpan {
                page_index: tile.page_index,
                rect,
            });
        }
    }
    spans.sort_by_key(|span| span.page_index);
    spans
}

/// Window-space display rect for one completed span on
/// its painted tile (the inverse of the release
/// conversion): image offsets scale by
/// tile_width / source_width from the tile origin. None
/// for an unusable tile or non-finite geometry; the
/// caller intersects with tile and viewport bounds.
pub(crate) fn window_rect_for_span(
    span: &ManualSpan,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
) -> Option<Bounds<Pixels>> {
    if !finite(source_width) || source_width <= 0.0 {
        return None;
    }
    let tile_width = f32::from(tile_bounds.size.width);
    let scale = tile_width / source_width;
    let rect = span.rect;
    if !finite(scale) || scale <= 0.0 || tile_width <= 0.0 {
        return None;
    }
    if ![rect.x, rect.y, rect.width, rect.height].iter().all(|v| finite(*v)) {
        return None;
    }
    Some(Bounds {
        origin: point(
            tile_bounds.origin.x + px(rect.x * scale),
            tile_bounds.origin.y + px(rect.y * scale),
        ),
        size: size(px(rect.width * scale), px(rect.height * scale)),
    })
}

/// Sort spans by (page, y, x) and drop exact duplicates
/// (legacy handle_selection normalisation, so re-drags
/// of the same area do not accumulate copies).
pub(crate) fn normalize_spans(spans: &mut Vec<ManualSpan>) {
    spans.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then(a.rect.y.total_cmp(&b.rect.y))
            .then(a.rect.x.total_cmp(&b.rect.x))
    });
    spans.dedup_by(|a, b| a.page_index == b.page_index && a.rect == b.rect);
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Point, Pixels, point, px, size};

    use super::{
        ManualSpan, MarqueeTile, PageRect, adjust_points, content_bounds, normalized_bounds,
        normalize_spans, spans_for_content_bounds, window_rect_for_span,
    };

    fn tile(page_index: usize, top: f32, height: f32, source_width: f32) -> MarqueeTile {
        MarqueeTile {
            page_index,
            top: px(top),
            height: px(height),
            source_width,
        }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn span(page_index: usize, x: f32, y: f32, w: f32, h: f32) -> ManualSpan {
        ManualSpan {
            page_index,
            rect: PageRect {
                x,
                y,
                width: w,
                height: h,
            },
        }
    }

    /// Acceptance: the expected image-space span at two
    /// zoom levels. The same source area (10,10,50,50 of
    /// a 100px page) dragged at content width 100 (scale
    /// 1) and at 200 (scale 2) resolves to the same
    /// image rect: zoom changes display px, not selection.
    #[test]
    fn spans_match_image_rect_at_two_zooms() {
        // Zoom 1: display 100 wide, page top at content
        // y 12 (padding), drag content (10..60, 22..72).
        let zoom1 = spans_for_content_bounds(
            &[tile(0, 12.0, 100.0, 100.0)],
            px(100.0),
            rect(10.0, 22.0, 50.0, 50.0),
        );
        assert_eq!(zoom1, vec![span(0, 10.0, 10.0, 50.0, 50.0)]);

        // Zoom 2: display 200 wide (scale 2), the same
        // source area is content (20..120, 32..132).
        let zoom2 = spans_for_content_bounds(
            &[tile(0, 12.0, 200.0, 100.0)],
            px(200.0),
            rect(20.0, 32.0, 100.0, 100.0),
        );
        assert_eq!(zoom2, vec![span(0, 10.0, 10.0, 50.0, 50.0)]);

        // The inverse (painting) rect round-trips at zoom
        // 2: tile at window (12,12) sized 200x200.
        let painted = window_rect_for_span(
            &span(0, 10.0, 10.0, 50.0, 50.0),
            rect(12.0, 12.0, 200.0, 200.0),
            100.0,
        );
        assert_eq!(painted, Some(rect(32.0, 32.0, 100.0, 100.0)));
    }

    /// A drag crossing a page seam yields one span per
    /// page: the part below page 0's bottom lands at the
    /// top of page 1 (legacy span behaviour).
    #[test]
    fn drag_crossing_seam_splits_per_page() {
        // Pages stack at content y 12 and 124 (12px
        // spacing), each 100 display px tall at scale 1.
        let tiles = [tile(0, 12.0, 100.0, 100.0), tile(1, 124.0, 100.0, 100.0)];
        let spans = spans_for_content_bounds(&tiles, px(100.0), rect(10.0, 62.0, 50.0, 112.0));
        assert_eq!(
            spans,
            vec![
                span(0, 10.0, 50.0, 50.0, 50.0),
                span(1, 10.0, 0.0, 50.0, 50.0),
            ]
        );
    }

    /// Slices below the 4px image minimum drop (a 3px
    /// sliver on the next page, a 3px-wide drag), and a
    /// zero-width drag selects nothing.
    #[test]
    fn undersized_slices_drop() {
        let tiles = [tile(0, 12.0, 100.0, 100.0), tile(1, 124.0, 100.0, 100.0)];
        // 3px into page 1: filtered there, kept on page 0.
        let spans = spans_for_content_bounds(&tiles, px(100.0), rect(10.0, 62.0, 50.0, 65.0));
        assert_eq!(spans, vec![span(0, 10.0, 50.0, 50.0, 50.0)]);

        // 3px wide everywhere: nothing accepted.
        let narrow = spans_for_content_bounds(&tiles, px(100.0), rect(10.0, 22.0, 3.0, 50.0));
        assert!(narrow.is_empty(), "sub-minimum width selects nothing");

        // Zero width (a click): nothing.
        let click = spans_for_content_bounds(&tiles, px(100.0), rect(10.0, 22.0, 0.0, 50.0));
        assert!(click.is_empty());

        // Unusable tile (no source width) never spans.
        let dead = spans_for_content_bounds(
            &[tile(0, 12.0, 100.0, 0.0)],
            px(100.0),
            rect(10.0, 22.0, 50.0, 50.0),
        );
        assert!(dead.is_empty());
    }

    /// Legacy adjust parity: Shift squares from the
    /// start corner, Alt centres on the start, both
    /// combine to the larger axis centred.
    #[test]
    fn adjust_points_matches_legacy() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let start = at(10.0, 10.0);
        let current = at(50.0, 20.0);
        assert_eq!(adjust_points(start, current, false, false), (start, current));
        assert_eq!(
            adjust_points(start, current, true, false),
            (start, at(50.0, 50.0)),
            "shift squares to the larger travel axis"
        );
        assert_eq!(
            adjust_points(at(50.0, 50.0), at(70.0, 60.0), false, true),
            (at(30.0, 40.0), at(70.0, 60.0)),
            "alt centres on the start"
        );
        assert_eq!(
            adjust_points(at(50.0, 50.0), at(70.0, 60.0), true, true),
            (at(30.0, 30.0), at(70.0, 70.0)),
            "shift+alt centres the square"
        );
        // Negative drag direction keeps signs under shift.
        assert_eq!(
            adjust_points(at(50.0, 50.0), at(10.0, 30.0), true, false),
            (at(50.0, 50.0), at(10.0, 10.0))
        );
    }

    /// Window-to-content conversion removes viewport
    /// origin, padding, and scroll, and back: normalized
    /// rects ignore drag direction.
    #[test]
    fn content_bounds_and_normalization() {
        let a: Point<Pixels> = point(px(100.0), px(200.0));
        let b: Point<Pixels> = point(px(60.0), px(120.0));
        assert_eq!(normalized_bounds(a, b), rect(60.0, 120.0, 40.0, 80.0));

        // Drag window (60,120)-(100,200) in a viewport at
        // (50,100) with 12px padding scrolled 300:
        // content x 60-50-12=-2 (clamp happens in spans),
        // content y 120-100+300=320.
        let content = content_bounds(
            rect(60.0, 120.0, 40.0, 80.0),
            point(px(50.0), px(100.0)),
            px(12.0),
            px(300.0),
        );
        assert_eq!(content, rect(-2.0, 320.0, 40.0, 80.0));
    }

    /// Normalisation sorts by (page, y, x) and drops
    /// exact duplicates (legacy intake).
    #[test]
    fn normalize_sorts_and_dedups() {
        let mut spans = vec![
            span(1, 10.0, 0.0, 50.0, 50.0),
            span(0, 30.0, 40.0, 20.0, 20.0),
            span(0, 10.0, 50.0, 50.0, 50.0),
            span(0, 10.0, 50.0, 50.0, 50.0),
        ];
        normalize_spans(&mut spans);
        assert_eq!(
            spans,
            vec![
                span(0, 30.0, 40.0, 20.0, 20.0),
                span(0, 10.0, 50.0, 50.0, 50.0),
                span(1, 10.0, 0.0, 50.0, 50.0),
            ]
        );
    }
}
