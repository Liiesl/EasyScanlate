//! Pure viewer hit-testing (issue #138, plan 7.2/7.4):
//! free functions over resolved Pixels geometry with no
//! GPUI context, entity, or window, ported from the
//! legacy Iced hit-test (ui/src/main_area/viewer/
//! hit_test.rs + motion.rs handle/toolbar geometry).
//! The pointer state machine in input.rs resolves every
//! hover/press through these functions, and the element
//! prepaint feeds them the same rects it inserts as
//! hitboxes, so the tested maths and the routed input
//! cannot drift apart.
//!
//! Coordinate spaces (guide geometry.md): every rect and
//! point here is window space unless a name says content
//! or image space. Tile rects come from the element
//! prepaint (window space, scroll applied); entry quads
//! are resolved from image space by resolve_entry_region
//! the same way, so a zoom (different tile width) or a
//! scroll re-derives every region instead of reusing a
//! stale pixel rect.
//!
//! Entry/handle/toolbar/overlay regions have no painted
//! representation in the GPUI viewer yet (painting tiers
//! #139, transformed entry text #140, move/resize model
//! updates #141): the pure functions and the input.rs
//! resolver land here so those issues wire prepaint
//! hitboxes straight into tested maths. Regions that do
//! exist today (viewport, page tiles, scrollbar) are
//! resolved and routed end to end.

use easyscanlate_model::{EntryId, Quad};
use gpui_kit::{Bounds, CursorStyle, Point, Pixels, point, px, size};

use super::scroll;

/// Resize-handle hit-square side in px (legacy
/// HANDLE_SIZE). Physical chrome, not rem-scaled, as in
/// the legacy viewer (there scaled by the UI factor;
/// GPUI Pixels are already logical/DPI-folded).
pub(crate) const HANDLE_SIZE: f32 = 8.0;
/// Selection-toolbar height in px (legacy
/// TOOLBAR_HEIGHT).
pub(crate) const TOOLBAR_HEIGHT: f32 = 22.0;
/// Gap between the selected entry and its toolbar
/// (legacy TOOLBAR_GAP).
pub(crate) const TOOLBAR_GAP: f32 = 5.0;
/// Width of one icon-only toolbar button: the legacy
/// fixed square (toolbar height plus 6px padding).
pub(crate) const TOOLBAR_BUTTON_WIDTH: f32 = TOOLBAR_HEIGHT + 6.0;
/// Number of selection-toolbar buttons (legacy Rename
/// and Delete). The pure hit-test returns a button
/// index; mapping indices to actions belongs to the
/// editor that owns the toolbar (#141 and later).
pub(crate) const TOOLBAR_BUTTON_COUNT: usize = 2;
/// Diameter of the circular quick-action overlay
/// buttons (legacy OVERLAY_CIRCLE_DIAMETER).
pub(crate) const OVERLAY_CIRCLE_DIAMETER: f32 = 36.0;
/// Size of the rectangular overlay Save button
/// (legacy OVERLAY_SAVE_WIDTH/HEIGHT).
pub(crate) const OVERLAY_SAVE_WIDTH: f32 = 84.0;
pub(crate) const OVERLAY_SAVE_HEIGHT: f32 = 32.0;
/// Gap between stacked overlay buttons and their
/// inset from the viewport corner (legacy
/// OVERLAY_BTN_GAP/MARGIN).
pub(crate) const OVERLAY_BTN_GAP: f32 = 8.0;
pub(crate) const OVERLAY_BTN_MARGIN: f32 = 12.0;

/// Window-space pointer position relative to a bounds
/// origin (legacy local_point): the conversion every
/// viewport-local legacy test needed, kept explicit so
/// window and local points are never compared directly.
pub(crate) fn local_point(
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Point<Pixels> {
    position.relative_to(&bounds.origin)
}

fn finite(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// Whether a point lies inside a convex quad, by the
/// legacy sign walk (hit_test.rs point_in_quad): every
/// edge cross product must share a sign, with collinear
/// edges skipped so boundary points count as inside.
/// Non-finite coordinates never hit (the legacy walk
/// would read NaN signums inconsistently).
pub(crate) fn point_in_quad(point: Point<Pixels>, quad: [Point<Pixels>; 4]) -> bool {
    let p = [f32::from(point.x), f32::from(point.y)];
    if p.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let mut sign = 0.0f32;
    for i in 0..4 {
        let a = [f32::from(quad[i].x), f32::from(quad[i].y)];
        let b = [
            f32::from(quad[(i + 1) % 4].x),
            f32::from(quad[(i + 1) % 4].y),
        ];
        if a.iter().chain(b.iter()).any(|v| !v.is_finite()) {
            return false;
        }
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        let side = cross.signum();
        if side == 0.0 {
            continue;
        }
        if sign == 0.0 {
            sign = side;
        } else if side != sign {
            return false;
        }
    }
    true
}

/// One stacked page span in content coordinates (the
/// element layout_tiles output, mirrored so the pure
/// hit-test owns no element types).
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)] // content-space parity seam; see hit_tile
pub(crate) struct TileHitSpan {
    pub(crate) top: Pixels,
    pub(crate) height: Pixels,
}

/// Page index under a content-space y (legacy hit_tile):
/// the first span with top <= y < top + height. Padding
/// and inter-page spacing belong to no tile.
#[allow(dead_code)] // span-based parity with legacy hit_tile; the resolver's primary tile test is the window-space rect (hitbox-exact)
pub(crate) fn hit_tile(spans: &[TileHitSpan], content_y: Pixels) -> Option<usize> {
    let y = f32::from(content_y);
    if !y.is_finite() {
        return None;
    }
    spans.iter().position(|span| {
        let top = f32::from(span.top);
        y >= top && y < top + f32::from(span.height)
    })
}

/// One entry resolved to window space for hit-testing:
/// its axis-aligned bounds (the cheap pre-check) and its
/// ordered quad (the exact test), both derived from the
/// image-space model quad at the current tile rect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EntryHitRegion {
    pub(crate) page_index: usize,
    pub(crate) id: EntryId,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) quad: [Point<Pixels>; 4],
}

/// Resolve an image-space model quad into a window-space
/// hit region for one tile rect (legacy hit_entry /
/// entry_rect scaling): uniform scale from the tile
/// width over the source width, tile origin added. The
/// quad ordering delegates to Quad::ordered, the model
/// choke point the legacy viewer also used. Returns None
/// for an unusable source width or tile.
#[allow(dead_code)] // prepaint seam for #140: entries do not paint in the viewer yet
pub(crate) fn resolve_entry_region(
    page_index: usize,
    id: EntryId,
    quad: Quad,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
) -> Option<EntryHitRegion> {
    let tile_width = f32::from(tile_bounds.size.width);
    if !source_width.is_finite() || source_width <= 0.0 || tile_width <= 0.0 {
        return None;
    }
    let scale = tile_width / source_width;
    let place = |p: [f32; 2]| -> Point<Pixels> {
        point(
            tile_bounds.origin.x + px(finite(p[0]) * scale),
            tile_bounds.origin.y + px(finite(p[1]) * scale),
        )
    };
    let [min_x, min_y, max_x, max_y] = quad.bounds();
    let bounds = Bounds {
        origin: place([min_x, min_y]),
        size: size(
            px((finite(max_x) - finite(min_x)).abs() * scale),
            px((finite(max_y) - finite(min_y)).abs() * scale),
        ),
    };
    let ordered = quad.ordered().map(place);
    Some(EntryHitRegion {
        page_index,
        id,
        bounds,
        quad: ordered,
    })
}

/// Entry under a window-space point (legacy hit_entry):
/// bounds pre-check first, then the exact quad test (a
/// rotated entry does not claim its bounding-box
/// corners). Iterating in order with the last hit
/// winning mirrors the legacy overwrite loop, so later
/// regions (painted on top) claim overlapping points.
pub(crate) fn hit_entry(
    regions: &[EntryHitRegion],
    position: Point<Pixels>,
) -> Option<(usize, EntryId)> {
    let mut hit = None;
    for region in regions {
        if !region.bounds.contains(&position) {
            continue;
        }
        if point_in_quad(position, region.quad) {
            hit = Some((region.page_index, region.id));
        }
    }
    hit
}

/// The eight transform handles of a selected entry
/// (legacy ResizeHandle flags, as an enum): four corners
/// and four edge midpoints of the ordered quad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeHandle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl ResizeHandle {
    // corner()/edge() are editor seams for #141 move/resize maths; kept with their legacy indices.
    #[allow(dead_code)]
    /// Corner index in TL/TR/BR/BL order (legacy
    /// corner()), for corner handles only.
    pub(crate) fn corner(self) -> Option<usize> {
        match self {
            Self::NW => Some(0),
            Self::NE => Some(1),
            Self::SE => Some(2),
            Self::SW => Some(3),
            Self::N | Self::E | Self::S | Self::W => None,
        }
    }

    /// Edge index (legacy edge(): N=0, E=1, S=2, W=3),
    /// for side handles only.
    pub(crate) fn edge(self) -> Option<usize> {
        match self {
            Self::N => Some(0),
            Self::E => Some(1),
            Self::S => Some(2),
            Self::W => Some(3),
            Self::NW | Self::NE | Self::SE | Self::SW => None,
        }
    }

    /// Hover cursor per handle orientation (legacy
    /// ResizeHandle::cursor): diagonals run NW-SE or
    /// NE-SW, pure sides run vertical/horizontal.
    pub(crate) fn cursor(self) -> CursorStyle {
        match self {
            Self::NW | Self::SE => CursorStyle::ResizeUpLeftDownRight,
            Self::NE | Self::SW => CursorStyle::ResizeUpRightDownLeft,
            Self::N | Self::S => CursorStyle::ResizeUpDown,
            Self::E | Self::W => CursorStyle::ResizeLeftRight,
        }
    }
}

/// Handle anchor points for an ordered window-space quad
/// (legacy handle_anchors): corners in TL/TR/BR/BL order,
/// edge midpoints between consecutive corners. The
/// caller passes Quad::ordered points, as the legacy
/// selected_quad_view + handle_anchors chain did.
pub(crate) fn handle_anchors(
    quad: [Point<Pixels>; 4],
) -> [(ResizeHandle, Point<Pixels>); 8] {
    let midpoint = |a: Point<Pixels>, b: Point<Pixels>| {
        point(
            px((f32::from(a.x) + f32::from(b.x)) / 2.0),
            px((f32::from(a.y) + f32::from(b.y)) / 2.0),
        )
    };
    [
        (ResizeHandle::NW, quad[0]),
        (ResizeHandle::N, midpoint(quad[0], quad[1])),
        (ResizeHandle::NE, quad[1]),
        (ResizeHandle::E, midpoint(quad[1], quad[2])),
        (ResizeHandle::SE, quad[2]),
        (ResizeHandle::S, midpoint(quad[2], quad[3])),
        (ResizeHandle::SW, quad[3]),
        (ResizeHandle::W, midpoint(quad[3], quad[0])),
    ]
}

/// Hit square centred on a handle anchor (legacy
/// handle_rect): HANDLE_SIZE on a side, anchor at the
/// centre. Bounds::contains semantics apply (top/left
/// inclusive, bottom/right exclusive).
pub(crate) fn handle_rect(anchor: Point<Pixels>) -> Bounds<Pixels> {
    let half = HANDLE_SIZE / 2.0;
    Bounds {
        origin: point(anchor.x - px(half), anchor.y - px(half)),
        size: size(px(HANDLE_SIZE), px(HANDLE_SIZE)),
    }
}

/// Transform handle under a window-space point (legacy
/// hit_handle over the selected entry quad): anchors in
/// NW,N,NE,E,SE,S,SW,W order, first hit square wins.
pub(crate) fn hit_handle(
    position: Point<Pixels>,
    ordered_quad: [Point<Pixels>; 4],
) -> Option<ResizeHandle> {
    handle_anchors(ordered_quad)
        .into_iter()
        .find_map(|(handle, anchor)| handle_rect(anchor).contains(&position).then_some(handle))
}

/// Selection toolbar rect for a selected entry (legacy
/// toolbar_rect): centred on the entry horizontally
/// (clamped inside the viewport), below the entry when
/// it fits there, above it otherwise. Computed in
/// viewport-local space and offset back to window space,
/// matching the legacy local-space call chain.
pub(crate) fn toolbar_rect(
    entry_bounds: Bounds<Pixels>,
    viewport_bounds: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let local = local_point(entry_bounds.origin, viewport_bounds);
    let entry_local = Bounds {
        origin: local,
        size: entry_bounds.size,
    };
    let toolbar_width = TOOLBAR_BUTTON_WIDTH * TOOLBAR_BUTTON_COUNT as f32;
    let viewport_width = f32::from(viewport_bounds.size.width);
    let viewport_height = f32::from(viewport_bounds.size.height);
    let x = (f32::from(entry_local.origin.x) + f32::from(entry_local.size.width) / 2.0
        - toolbar_width / 2.0)
        .clamp(0.0, (viewport_width - toolbar_width).max(0.0));
    let below = f32::from(entry_local.origin.y) + f32::from(entry_local.size.height) + TOOLBAR_GAP;
    let y = if below + TOOLBAR_HEIGHT <= viewport_height {
        below
    } else {
        (f32::from(entry_local.origin.y) - TOOLBAR_HEIGHT - TOOLBAR_GAP).max(0.0)
    };
    Bounds {
        origin: point(
            viewport_bounds.origin.x + px(x),
            viewport_bounds.origin.y + px(y),
        ),
        size: size(px(toolbar_width), px(TOOLBAR_HEIGHT)),
    }
}

/// Toolbar button index under a point (legacy
/// hit_toolbar_button sequencing over equal-width icon
/// buttons): walks the fixed-width buttons left to
/// right. None outside the toolbar or past its last
/// button.
pub(crate) fn hit_toolbar_button(
    toolbar: Bounds<Pixels>,
    position: Point<Pixels>,
) -> Option<usize> {
    if !toolbar.contains(&position) {
        return None;
    }
    let mut x = f32::from(toolbar.origin.x);
    for index in 0..TOOLBAR_BUTTON_COUNT {
        if f32::from(position.x) < x + TOOLBAR_BUTTON_WIDTH {
            return Some(index);
        }
        x += TOOLBAR_BUTTON_WIDTH;
    }
    None
}

/// Quick-action overlay buttons pinned to the viewport
/// bottom-left (legacy overlay_button_rects): GoTop
/// circle, Save rectangle, GoBottom circle, in that
/// column order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayButton {
    GoTop,
    Save,
    GoBottom,
}

/// Overlay button rects in window space (legacy
/// overlay_button_rects in viewport-local space, offset
/// by the viewport origin).
pub(crate) fn overlay_button_rects(
    viewport_bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
) -> [Bounds<Pixels>; 3] {
    let height = f32::from(viewport_bounds.size.height);
    let circle = OVERLAY_CIRCLE_DIAMETER;
    let total = circle * 2.0 + OVERLAY_SAVE_HEIGHT + OVERLAY_BTN_GAP * 2.0;
    let top = (height - OVERLAY_BTN_MARGIN - total).max(0.0);
    let place = |y: f32, width: f32, height: f32| Bounds {
        origin: point(
            origin.x + px(OVERLAY_BTN_MARGIN),
            origin.y + px(y),
        ),
        size: size(px(width), px(height)),
    };
    [
        place(top, circle, circle),
        place(
            top + circle + OVERLAY_BTN_GAP,
            OVERLAY_SAVE_WIDTH,
            OVERLAY_SAVE_HEIGHT,
        ),
        place(
            top + circle + OVERLAY_BTN_GAP + OVERLAY_SAVE_HEIGHT + OVERLAY_BTN_GAP,
            circle,
            circle,
        ),
    ]
}

/// Overlay button under a point (legacy
/// hit_overlay_button): circles test by centre distance,
/// the Save rect by containment.
pub(crate) fn hit_overlay_button(
    viewport_bounds: Bounds<Pixels>,
    position: Point<Pixels>,
) -> Option<OverlayButton> {
    let local = local_point(position, viewport_bounds);
    let rects = overlay_button_rects(viewport_bounds, viewport_bounds.origin);
    let buttons = [
        OverlayButton::GoTop,
        OverlayButton::Save,
        OverlayButton::GoBottom,
    ];
    rects.into_iter().zip(buttons).find_map(|(rect, button)| {
        let inside = match button {
            OverlayButton::GoTop | OverlayButton::GoBottom => {
                let center = point(
                    rect.origin.x + rect.size.width / 2.0,
                    rect.origin.y + rect.size.height / 2.0,
                );
                let local_center = local_point(center, viewport_bounds);
                let r = f32::from(rect.size.width.min(rect.size.height)) / 2.0;
                let dx = f32::from(local.x) - f32::from(local_center.x);
                let dy = f32::from(local.y) - f32::from(local_center.y);
                dx * dx + dy * dy <= r * r
            }
            OverlayButton::Save => rect.contains(&position),
        };
        inside.then_some(button)
    })
}

/// Grab offset inside the scrollbar thumb at press time
/// (legacy ScrollerGrabbed::grab_offset): pointer y
/// minus thumb top, so a press below the thumb centre
/// does not jump the thumb to the pointer.
pub(crate) fn scrollbar_grab_offset(
    pointer_y: Pixels,
    thumb: Bounds<Pixels>,
) -> Pixels {
    px(finite(f32::from(pointer_y)) - finite(f32::from(thumb.origin.y)))
}

/// Scroll offset for a scrollbar drag move (legacy
/// CursorMoved ScrollerGrabbed arm): the thumb-top ratio
/// along the track, with the press grab offset removed,
/// scaled by the maximum legal offset. The track and
/// thumb come from the pure scroll geometry at the
/// current offset, so the inverse mapping round-trips
/// scroll::scrollbar_thumb.
pub(crate) fn scrollbar_offset_for_pointer(
    pointer_y: Pixels,
    track: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    grab_offset: Pixels,
    content_height: Pixels,
    viewport_height: Pixels,
) -> Pixels {
    let distance = (f32::from(track.size.height) - f32::from(thumb.size.height)).max(1.0);
    let ratio = ((finite(f32::from(pointer_y)) - finite(f32::from(track.origin.y))
        - finite(f32::from(grab_offset)))
        / distance)
        .clamp(0.0, 1.0);
    let max_offset = f32::from(scroll::max_offset(content_height, viewport_height));
    px(ratio * max_offset)
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, Quad};
    use gpui_kit::{Bounds, Point, point, px, size};

    use super::{
        EntryHitRegion, OverlayButton, ResizeHandle, TileHitSpan, hit_entry, hit_handle,
        hit_overlay_button, hit_tile, hit_toolbar_button, local_point, point_in_quad,
        resolve_entry_region, scrollbar_grab_offset, scrollbar_offset_for_pointer,
        toolbar_rect,
    };
    use crate::features::project::viewer::scroll::{scrollbar_geometry, scrollbar_thumb};

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    #[test]
    fn local_point_subtracts_the_bounds_origin() {
        let viewport = bounds(100.0, 60.0, 400.0, 200.0);
        assert_eq!(
            local_point(point(px(135.0), px(115.0)), viewport),
            point(px(35.0), px(55.0))
        );
    }

    #[test]
    fn point_in_quad_accepts_interior_and_boundary_rejects_exterior() {
        // Diamond (a rotated square) in window space.
        let diamond = [
            point(px(50.0), px(0.0)),
            point(px(100.0), px(50.0)),
            point(px(50.0), px(100.0)),
            point(px(0.0), px(50.0)),
        ];
        assert!(point_in_quad(point(px(50.0), px(50.0)), diamond));
        assert!(point_in_quad(point(px(50.0), px(0.0)), diamond), "vertex counts");
        assert!(
            !point_in_quad(point(px(5.0), px(5.0)), diamond),
            "bounding-box corner outside a rotated quad misses"
        );
        // Non-finite input never hits.
        assert!(!point_in_quad(point(px(f32::NAN), px(50.0)), diamond));
    }

    /// Acceptance: a tile span claims its content range
    /// and nothing else (padding/spacing gaps miss).
    #[test]
    fn hit_tile_uses_content_span_boundaries() {
        let spans = [
            TileHitSpan { top: px(12.0), height: px(100.0) },
            TileHitSpan { top: px(124.0), height: px(50.0) },
        ];
        assert_eq!(hit_tile(&spans, px(12.0)), Some(0));
        assert_eq!(hit_tile(&spans, px(111.9)), Some(0));
        assert_eq!(hit_tile(&spans, px(112.0)), None, "bottom edge exclusive");
        assert_eq!(hit_tile(&spans, px(118.0)), None, "spacing gap misses");
        assert_eq!(hit_tile(&spans, px(174.0)), None);
        assert_eq!(hit_tile(&spans, px(f32::NAN)), None);
    }

    /// Acceptance: every region hit-tests at two zoom
    /// levels. The same image-space entry quad resolved
    /// into tile rects at two widths (two rem zooms /
    /// window widths in the element) hits at its centre
    /// and misses at a rotated-quad corner at both
    /// scales; a point fixed in image space tracks the
    /// scale. Entry quad: a diamond in the source image.
    #[test]
    fn entry_hit_at_two_zoom_levels() {
        let quad = Quad {
            points: [[500.0, 0.0], [1000.0, 500.0], [500.0, 1000.0], [0.0, 500.0]],
        };
        for tile_width in [100.0f32, 400.0] {
            let scale = tile_width / 1000.0;
            let tile = bounds(10.0, 20.0, tile_width, tile_width);
            let region = resolve_entry_region(3, EntryId(7), quad, tile, 1000.0)
                .expect("usable source resolves");
            // Centre of the diamond (image 500,500) hits.
            let centre = point(px(10.0 + 500.0 * scale), px(20.0 + 500.0 * scale));
            assert_eq!(
                hit_entry(std::slice::from_ref(&region), centre),
                Some((3, EntryId(7))),
                "centre hits at tile width {tile_width}"
            );
            // Image-space (60,60) is inside the bounds but
            // outside the rotated quad at both zooms.
            let corner = point(px(10.0 + 60.0 * scale), px(20.0 + 60.0 * scale));
            assert_eq!(
                hit_entry(std::slice::from_ref(&region), corner),
                None,
                "rotated corner misses at tile width {tile_width}"
            );
            // Fully outside the tile misses.
            let outside = point(px(10.0 + tile_width + 5.0), px(20.0));
            assert_eq!(hit_entry(std::slice::from_ref(&region), outside), None);
        }
        // Unusable source width resolves to nothing.
        let tile = bounds(0.0, 0.0, 100.0, 100.0);
        assert!(resolve_entry_region(0, EntryId(1), quad, tile, 0.0).is_none());
    }

    /// Later regions win overlaps (legacy overwrite
    /// semantics: regions are given in paint order).
    #[test]
    fn entry_hit_last_region_wins() {
        let quad = Quad::from_xyxy(0.0, 0.0, 100.0, 100.0);
        let tile = bounds(0.0, 0.0, 200.0, 200.0);
        let first = resolve_entry_region(0, EntryId(1), quad, tile, 100.0).unwrap();
        let second = resolve_entry_region(0, EntryId(2), quad, tile, 100.0).unwrap();
        let regions: Vec<EntryHitRegion> = vec![first, second];
        assert_eq!(
            hit_entry(&regions, point(px(50.0), px(50.0))),
            Some((0, EntryId(2)))
        );
    }

    /// Handles hit at corners and edge midpoints at two
    /// zoom scales (image quad scaled about the tile
    /// origin at 0.5x and 2x); cursor + corner/edge
    /// indices keep the legacy mapping.
    #[test]
    fn handles_hit_at_two_zoom_levels() {
        let quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let ordered = quad.ordered();
        // (scale, handle, expected window point): NW
        // corner image (100,100), E midpoint image
        // (300,150), S midpoint image (200,200), tile
        // origin (10,10).
        let cases: [(f32, ResizeHandle, Point<gpui_kit::Pixels>); 4] = [
            (0.5, ResizeHandle::NW, point(px(60.0), px(60.0))),
            (2.0, ResizeHandle::NW, point(px(210.0), px(210.0))),
            (0.5, ResizeHandle::E, point(px(160.0), px(85.0))),
            (2.0, ResizeHandle::S, point(px(410.0), px(410.0))),
        ];
        for (scale, expected_handle, at) in cases {
            let zoomed: [Point<gpui_kit::Pixels>; 4] = ordered.map(|p| {
                point(
                    px(10.0 + p[0] * scale),
                    px(10.0 + p[1] * scale),
                )
            });
            assert_eq!(
                hit_handle(at, zoomed),
                Some(expected_handle),
                "handle {expected_handle:?} at scale {scale}"
            );
        }
        // Legacy cursor/orientation mapping.
        assert_eq!(ResizeHandle::NW.cursor(), gpui_kit::CursorStyle::ResizeUpLeftDownRight);
        assert_eq!(ResizeHandle::NE.cursor(), gpui_kit::CursorStyle::ResizeUpRightDownLeft);
        assert_eq!(ResizeHandle::N.cursor(), gpui_kit::CursorStyle::ResizeUpDown);
        assert_eq!(ResizeHandle::W.cursor(), gpui_kit::CursorStyle::ResizeLeftRight);
        assert_eq!(ResizeHandle::SE.corner(), Some(2));
        assert_eq!(ResizeHandle::W.edge(), Some(3));
        assert_eq!(ResizeHandle::N.corner(), None);
        assert_eq!(ResizeHandle::E.edge(), Some(1));
    }

    /// Toolbar sits below the entry when it fits and
    /// above when it would overflow the viewport bottom;
    /// buttons sequence left to right at both placements.
    #[test]
    fn toolbar_placement_and_button_sequence() {
        let viewport = bounds(0.0, 0.0, 400.0, 200.0);
        let mid = bounds(100.0, 50.0, 200.0, 40.0);
        let below = toolbar_rect(mid, viewport);
        assert_eq!(below.origin.y, px(50.0 + 40.0 + 5.0));
        assert_eq!(below.size.height, px(22.0));
        assert_eq!(below.size.width, px(56.0));
        let first = point(px(f32::from(below.origin.x) + 5.0), px(f32::from(below.origin.y) + 5.0));
        let second = point(px(f32::from(below.origin.x) + 28.0 + 5.0), px(f32::from(below.origin.y) + 5.0));
        assert_eq!(hit_toolbar_button(below, first), Some(0));
        assert_eq!(hit_toolbar_button(below, second), Some(1));
        assert_eq!(hit_toolbar_button(below, point(px(0.0), px(0.0))), None);

        // Entry near the viewport bottom: toolbar flips
        // above the entry.
        let low = bounds(100.0, 170.0, 200.0, 20.0);
        let above = toolbar_rect(low, viewport);
        assert_eq!(above.origin.y, px(170.0 - 22.0 - 5.0));
    }

    #[test]
    fn overlay_buttons_hit_circles_and_save() {
        let viewport = bounds(100.0, 60.0, 400.0, 300.0);
        // Column: top circle centre y local = 300-12-(36*2+32+16)=168;
        // +18 radius centre -> local (30, 186) for GoTop centre.
        let go_top_centre = point(px(100.0 + 30.0), px(60.0 + 186.0));
        assert_eq!(hit_overlay_button(viewport, go_top_centre), Some(OverlayButton::GoTop));
        let save_centre = point(px(100.0 + 12.0 + 42.0), px(60.0 + 168.0 + 36.0 + 8.0 + 16.0));
        assert_eq!(hit_overlay_button(viewport, save_centre), Some(OverlayButton::Save));
        assert_eq!(hit_overlay_button(viewport, point(px(200.0), px(100.0))), None);
    }

    /// Scrollbar drag maths inverts the thumb geometry:
    /// pressing at the thumb centre and moving the
    /// pointer to a track position yields the offset
    /// whose thumb sits there.
    #[test]
    fn scrollbar_drag_inverts_thumb_geometry() {
        let viewport = bounds(0.0, 0.0, 400.0, 200.0);
        let content = px(1200.0);
        let geometry = scrollbar_geometry(viewport, px(0.0), content).expect("visible");
        let grab = scrollbar_grab_offset(
            geometry.thumb.origin.y + geometry.thumb.size.height / 2.0,
            geometry.thumb,
        );
        // Drag to the track bottom: offset reaches max.
        let bottom_y = geometry.track.origin.y + geometry.track.size.height;
        let offset = scrollbar_offset_for_pointer(
            bottom_y + grab,
            geometry.track,
            geometry.thumb,
            grab,
            content,
            viewport.size.height,
        );
        assert_eq!(offset, px(1000.0));
        let thumb_at_bottom = scrollbar_thumb(viewport, offset, content);
        assert!(approx(
            f32::from(thumb_at_bottom.origin.y + thumb_at_bottom.size.height),
            f32::from(geometry.track.origin.y + geometry.track.size.height)
        ));
        // Pointer at the track midpoint (plus the grab
        // offset): the thumb centre follows the pointer
        // exactly, which is the legacy grab behaviour.
        let mid_y = geometry.track.origin.y + geometry.track.size.height / 2.0 + grab;
        let mid_offset = scrollbar_offset_for_pointer(
            mid_y,
            geometry.track,
            geometry.thumb,
            grab,
            content,
            viewport.size.height,
        );
        let mid_thumb = scrollbar_thumb(viewport, mid_offset, content);
        assert!(
            approx(
                f32::from(mid_thumb.origin.y + mid_thumb.size.height * 0.5),
                f32::from(mid_y)
            ),
            "thumb centre tracks the pointer: offset {mid_offset:?}"
        );
        // Pressing at the thumb top (grab 0) and moving
        // the pointer halfway along the thumb travel
        // span puts the offset at half its maximum.
        let distance = geometry.track.size.height - geometry.thumb.size.height;
        let top_offset = scrollbar_offset_for_pointer(
            geometry.track.origin.y + distance / 2.0,
            geometry.track,
            geometry.thumb,
            px(0.0),
            content,
            viewport.size.height,
        );
        assert!(approx(f32::from(top_offset), 500.0), "offset {top_offset:?}");
    }
}
