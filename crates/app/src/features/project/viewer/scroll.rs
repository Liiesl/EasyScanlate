//! Pure viewer scroll maths (issue #137, plan 7.2): the
//! normalised centre anchor, reveal centring, offset
//! clamping, and scrollbar geometry ported from the legacy
//! Iced viewer (ui/src/main_area/viewer/scroll.rs, plus the
//! reveal maths in hit_test.rs). Every function here is a
//! free function over Pixels or f32 with no GPUI context,
//! entity, or window, so the anchor contract can be tested
//! without a window and reused by the pointer-input issue
//! (#138) and the editor-rect computation (plan 7.4)
//! without either owning a second copy of the maths.
//!
//! Coordinate convention (guide geometry.md): offsets and
//! heights are content-space Pixels. The scroll offset is
//! the content y shown at the viewport top edge (positive,
//! growing downwards), unlike the negative offset GPUI
//! virtual lists use internally; converting at a future
//! ScrollbarHandle seam, if one is added, belongs there,
//! not in this maths.

use gpui_kit::{Bounds, Pixels, point, px, size};

/// Scrollbar track width in px (legacy SCROLLBAR_WIDTH).
/// Physical chrome, not rem-scaled, as in the legacy viewer.
pub const SCROLLBAR_WIDTH: f32 = 8.0;
/// Inset between the viewport edge and the scrollbar track
/// on every side (legacy SCROLLBAR_MARGIN).
pub const SCROLLBAR_MARGIN: f32 = 2.0;
/// Smallest thumb height in px (legacy MIN_THUMB_HEIGHT):
/// keeps the thumb grabbable on very long projects.
pub const SCROLLBAR_MIN_THUMB_HEIGHT: f32 = 20.0;
/// Content must exceed the viewport by more than this for
/// the scrollbar to appear. Mirrors the legacy draw gate
/// (content_height > viewport + 1.0), so a one-pixel
/// rounding overflow does not flash a scrollbar.
pub const SCROLLBAR_VISIBILITY_SLACK: f32 = 1.0;

/// f32 view of a Pixels value, with non-finite inputs
/// reading as zero so a NaN geometry frame can never poison
/// the retained offset.
fn finite(value: Pixels) -> f32 {
    let raw = f32::from(value);
    if raw.is_finite() { raw } else { 0.0 }
}

/// Largest legal scroll offset: zero when the content fits
/// the viewport, otherwise content minus viewport.
pub fn max_offset(content_height: Pixels, viewport_height: Pixels) -> Pixels {
    px((finite(content_height) - finite(viewport_height)).max(0.0))
}

/// Clamp an offset into the legal range for the given
/// geometry. Non-finite offsets read as zero.
pub fn clamp_offset(offset: Pixels, content_height: Pixels, viewport_height: Pixels) -> Pixels {
    let max = f32::from(max_offset(content_height, viewport_height));
    px(finite(offset).clamp(0.0, max))
}

/// Normalised centre anchor (legacy anchor_from_state):
/// the fraction of content_height sitting at the viewport
/// centre; 0.0 is the top, 1.0 the bottom. Degenerate
/// geometry (no content, or content that fits) has no
/// meaningful anchor and reads as 0.0; callers that must
/// preserve a position across degenerate frames keep their
/// last valid anchor instead (see ViewerState).
pub fn normalized_center_anchor(
    offset: Pixels,
    content_height: Pixels,
    viewport_height: Pixels,
) -> f32 {
    let content = finite(content_height);
    let viewport = finite(viewport_height);
    if content <= f32::EPSILON || content <= viewport {
        return 0.0;
    }
    ((finite(offset) + viewport * 0.5) / content).clamp(0.0, 1.0)
}

/// Inverse of normalized_center_anchor (legacy
/// offset_from_anchor): the offset that puts the anchor at
/// the viewport centre for the given geometry, clamped to
/// the legal range. A non-finite anchor reads as 0.0.
pub fn offset_from_normalized_anchor(
    anchor: f32,
    content_height: Pixels,
    viewport_height: Pixels,
) -> Pixels {
    let content = finite(content_height);
    let viewport = finite(viewport_height);
    if content <= viewport || content <= f32::EPSILON {
        return px(0.0);
    }
    let clamped = if anchor.is_finite() {
        anchor.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let max = (content - viewport).max(0.0);
    px((clamped * content - viewport * 0.5).clamp(0.0, max))
}

/// Offset after a relative scroll delta, clamped to the
/// legal range (legacy scroll_by).
pub fn scrolled_offset_by(
    current_offset: Pixels,
    delta: Pixels,
    content_height: Pixels,
    viewport_height: Pixels,
) -> Pixels {
    clamp_offset(
        px(finite(current_offset) + finite(delta)),
        content_height,
        viewport_height,
    )
}

/// Offset that centres a content-space rect in the viewport
/// (legacy reveal_offset / inpaint_reveal_offset maths):
/// the target's top is placed so the rect centre lands on
/// the viewport centre, clamped to the legal range.
/// Returns None when the rect is already fully visible, the
/// viewport has no height, or centring would not move the
/// offset, so callers apply the result only when Some.
pub fn reveal_offset(
    current_offset: Pixels,
    target_top: Pixels,
    target_height: Pixels,
    content_height: Pixels,
    viewport_height: Pixels,
) -> Option<Pixels> {
    let viewport = finite(viewport_height);
    if viewport <= 0.0 {
        return None;
    }
    let offset = finite(current_offset).max(0.0);
    let top = finite(target_top).max(0.0);
    let height = finite(target_height).max(0.0);
    let bottom = top + height;
    if top >= offset && bottom <= offset + viewport {
        return None;
    }
    let max = f32::from(max_offset(content_height, viewport_height));
    let target = (top - (viewport - height) * 0.5).clamp(0.0, max);
    if (target - offset).abs() <= f32::EPSILON {
        None
    } else {
        Some(px(target))
    }
}

/// Whether the scrollbar should be drawn for this geometry.
pub fn scrollbar_visible(content_height: Pixels, viewport_height: Pixels) -> bool {
    finite(content_height) > finite(viewport_height) + SCROLLBAR_VISIBILITY_SLACK
}

/// Scrollbar track rect in window coordinates for a
/// viewport (legacy track_rect): a narrow strip inset by
/// SCROLLBAR_MARGIN from the right and top/bottom edges.
pub fn scrollbar_track(viewport_bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let width = f32::from(viewport_bounds.size.width);
    let height = f32::from(viewport_bounds.size.height);
    Bounds {
        origin: point(
            viewport_bounds.origin.x + px(width - SCROLLBAR_WIDTH - SCROLLBAR_MARGIN),
            viewport_bounds.origin.y + px(SCROLLBAR_MARGIN),
        ),
        size: size(
            px(SCROLLBAR_WIDTH),
            px((height - 2.0 * SCROLLBAR_MARGIN).max(0.0)),
        ),
    }
}

/// Scrollbar thumb rect (legacy thumb_rect): height is the
/// track height squared over the content height (the
/// visible fraction of the track), clamped to
/// SCROLLBAR_MIN_THUMB_HEIGHT and to the track; the thumb
/// travels the remaining track span in proportion to
/// offset / max_offset.
pub fn scrollbar_thumb(
    viewport_bounds: Bounds<Pixels>,
    scroll_offset_y: Pixels,
    content_height: Pixels,
) -> Bounds<Pixels> {
    let track = scrollbar_track(viewport_bounds);
    let track_height = f32::from(track.size.height);
    if track_height <= 0.0 {
        return Bounds {
            origin: track.origin,
            size: size(track.size.width, px(0.0)),
        };
    }
    let content = finite(content_height);
    let max = f32::from(max_offset(content_height, viewport_bounds.size.height));
    let thumb_height = (track_height * track_height / content.max(1.0))
        .max(SCROLLBAR_MIN_THUMB_HEIGHT)
        .min(track_height);
    let distance = (track_height - thumb_height).max(1.0);
    let ratio = if max > 0.0 {
        (finite(scroll_offset_y).max(0.0) / max).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Bounds {
        origin: point(track.origin.x, track.origin.y + px(ratio * distance)),
        size: size(track.size.width, px(thumb_height)),
    }
}

/// Resolved scrollbar geometry for one frame: track and
/// thumb in window coordinates. None when the content fits
/// the viewport (with slack) or the track has no room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarGeometry {
    pub track: Bounds<Pixels>,
    pub thumb: Bounds<Pixels>,
}

/// Track plus thumb for the current scroll position, or
/// None when no scrollbar should be drawn.
pub fn scrollbar_geometry(
    viewport_bounds: Bounds<Pixels>,
    scroll_offset_y: Pixels,
    content_height: Pixels,
) -> Option<ScrollbarGeometry> {
    if !scrollbar_visible(content_height, viewport_bounds.size.height) {
        return None;
    }
    let track = scrollbar_track(viewport_bounds);
    if f32::from(track.size.width) <= 0.0 || f32::from(track.size.height) <= 0.0 {
        return None;
    }
    let thumb = scrollbar_thumb(viewport_bounds, scroll_offset_y, content_height);
    Some(ScrollbarGeometry { track, thumb })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::{
        SCROLLBAR_MARGIN, SCROLLBAR_MIN_THUMB_HEIGHT, SCROLLBAR_WIDTH, ScrollbarGeometry,
        clamp_offset, max_offset, normalized_center_anchor, offset_from_normalized_anchor,
        reveal_offset, scrollbar_geometry, scrollbar_thumb, scrollbar_track, scrollbar_visible,
        scrolled_offset_by,
    };

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    fn viewport(origin_x: f32, origin_y: f32, width: f32, height: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(origin_x), px(origin_y)),
            size: size(px(width), px(height)),
        }
    }

    /// Acceptance: the normalised centre anchor survives a
    /// width change (View to Compare halves the content
    /// height at the same viewport) without jumping: the
    /// round trip through offset_from_normalized_anchor
    /// restores an offset with the same anchor fraction.
    #[test]
    fn centre_anchor_survives_content_height_change() {
        // View mode: content 1200, viewport 200, offset 400
        // puts the anchor at (400 + 100) / 1200 = 5/12.
        let anchor = normalized_center_anchor(px(400.0), px(1200.0), px(200.0));
        assert!(approx(anchor, 5.0 / 12.0), "anchor {anchor}");

        // Compare mode halves every page height: content
        // 600 at the same viewport. Restoring the anchor
        // centres the same content fraction.
        let restored = offset_from_normalized_anchor(anchor, px(600.0), px(200.0));
        assert!(approx(f32::from(restored), 150.0), "restored {restored:?}");
        let restored_anchor = normalized_center_anchor(restored, px(600.0), px(200.0));
        assert!(
            approx(restored_anchor, anchor),
            "anchor preserved: {restored_anchor} vs {anchor}"
        );

        // Zooming back out (content restored) returns to
        // the original offset.
        let back = offset_from_normalized_anchor(anchor, px(1200.0), px(200.0));
        assert!(approx(f32::from(back), 400.0), "back {back:?}");
    }

    #[test]
    fn anchor_and_offset_clamp_degenerate_geometry() {
        // Content that fits (or is absent) has no anchor
        // and no legal offset beyond zero.
        assert_eq!(normalized_center_anchor(px(0.0), px(100.0), px(200.0)), 0.0);
        assert_eq!(normalized_center_anchor(px(0.0), px(0.0), px(200.0)), 0.0);
        assert_eq!(
            offset_from_normalized_anchor(0.5, px(100.0), px(200.0)),
            px(0.0)
        );
        assert_eq!(
            offset_from_normalized_anchor(0.5, px(0.0), px(200.0)),
            px(0.0)
        );
        assert_eq!(max_offset(px(100.0), px(200.0)), px(0.0));

        // Out-of-range anchors clamp instead of scrolling
        // past either end.
        assert_eq!(
            offset_from_normalized_anchor(2.0, px(1200.0), px(200.0)),
            px(1000.0)
        );
        assert_eq!(
            offset_from_normalized_anchor(-1.0, px(1200.0), px(200.0)),
            px(0.0)
        );
        assert_eq!(
            offset_from_normalized_anchor(f32::NAN, px(1200.0), px(200.0)),
            px(0.0)
        );

        // Offset clamping mirrors the same range.
        assert_eq!(clamp_offset(px(-50.0), px(1200.0), px(200.0)), px(0.0));
        assert_eq!(clamp_offset(px(99999.0), px(1200.0), px(200.0)), px(1000.0));
        assert_eq!(
            clamp_offset(px(f32::INFINITY), px(1200.0), px(200.0)),
            px(0.0)
        );
    }

    #[test]
    fn scroll_by_clamps_at_both_ends() {
        assert_eq!(
            scrolled_offset_by(px(0.0), px(300.0), px(1200.0), px(200.0)),
            px(300.0)
        );
        assert_eq!(
            scrolled_offset_by(px(900.0), px(300.0), px(1200.0), px(200.0)),
            px(1000.0)
        );
        assert_eq!(
            scrolled_offset_by(px(100.0), px(-300.0), px(1200.0), px(200.0)),
            px(0.0)
        );
    }

    /// Acceptance: reveal centres the target rect. A rect
    /// at content top 1000 with height 100 in a 200px
    /// viewport centres on offset 950, clamps at the
    /// bottom end, and is a no-op when already visible.
    #[test]
    fn reveal_centres_target_and_skips_visible_rects() {
        let centred = reveal_offset(px(0.0), px(1000.0), px(100.0), px(2000.0), px(200.0));
        assert_eq!(centred, Some(px(950.0)));

        // Already fully inside the viewport: no move.
        let visible = reveal_offset(px(950.0), px(1000.0), px(100.0), px(2000.0), px(200.0));
        assert_eq!(visible, None);
        let at_top = reveal_offset(px(0.0), px(0.0), px(100.0), px(2000.0), px(200.0));
        assert_eq!(at_top, None);

        // Target near the end clamps to max_offset (1800),
        // so the rect still lands inside the viewport.
        let clamped = reveal_offset(px(0.0), px(1950.0), px(50.0), px(2000.0), px(200.0));
        assert_eq!(clamped, Some(px(1800.0)));

        // Partially below the viewport centres as well.
        let partial = reveal_offset(px(0.0), px(150.0), px(100.0), px(2000.0), px(200.0));
        assert_eq!(partial, Some(px(100.0)));

        // No viewport height: nothing to centre in.
        assert_eq!(
            reveal_offset(px(0.0), px(1000.0), px(100.0), px(2000.0), px(0.0)),
            None
        );
    }

    /// Acceptance: scrollbar geometry reflects content and
    /// viewport. The track is inset from the right edge;
    /// the thumb height is the visible fraction of the
    /// track and its position tracks offset / max_offset.
    #[test]
    fn scrollbar_reflects_content_and_viewport() {
        let bounds = viewport(100.0, 60.0, 400.0, 200.0);
        let track = scrollbar_track(bounds);
        assert_eq!(
            track.origin.x,
            px(100.0 + 400.0 - SCROLLBAR_WIDTH - SCROLLBAR_MARGIN)
        );
        assert_eq!(track.origin.y, px(60.0 + SCROLLBAR_MARGIN));
        assert_eq!(track.size.width, px(SCROLLBAR_WIDTH));
        assert_eq!(track.size.height, px(200.0 - 2.0 * SCROLLBAR_MARGIN));

        // Content 1200 in a 200 viewport at offset 0: the
        // thumb sits at the track top.
        let at_top = scrollbar_geometry(bounds, px(0.0), px(1200.0))
            .expect("scrollbar visible when content overflows");
        assert_eq!(at_top.track, track);
        assert_eq!(at_top.thumb.origin.y, track.origin.y);
        assert_eq!(at_top.thumb.origin.x, track.origin.x);
        assert_eq!(at_top.thumb.size.width, px(SCROLLBAR_WIDTH));
        // thumb height = 196^2 / 1200 = 32.0133...
        assert!(approx(f32::from(at_top.thumb.size.height), 32.01));

        // At max offset the thumb bottom aligns with the
        // track bottom.
        let at_bottom = scrollbar_thumb(bounds, px(1000.0), px(1200.0));
        assert!(approx(
            f32::from(at_bottom.origin.y + at_bottom.size.height),
            f32::from(track.origin.y + track.size.height)
        ));

        // Halfway (offset 500 of max 1000) centres the
        // thumb on the track midpoint.
        let midway = scrollbar_thumb(bounds, px(500.0), px(1200.0));
        assert!(approx(
            f32::from(midway.origin.y + midway.size.height * 0.5),
            f32::from(track.origin.y + track.size.height * 0.5)
        ));
    }

    #[test]
    fn scrollbar_visibility_and_minimum_thumb() {
        let bounds = viewport(0.0, 0.0, 400.0, 200.0);
        // Fits, or overflows by at most the slack: hidden.
        assert!(!scrollbar_visible(px(200.0), px(200.0)));
        assert!(!scrollbar_visible(px(200.5), px(200.0)));
        assert!(scrollbar_visible(px(202.0), px(200.0)));
        assert_eq!(scrollbar_geometry(bounds, px(0.0), px(150.0)), None);

        // Very long content: the thumb height floors at
        // SCROLLBAR_MIN_THUMB_HEIGHT instead of vanishing.
        let geometry: ScrollbarGeometry =
            scrollbar_geometry(bounds, px(0.0), px(1_000_000.0)).expect("visible");
        assert_eq!(geometry.thumb.size.height, px(SCROLLBAR_MIN_THUMB_HEIGHT));
    }
}
