//! Horizontal-only canvas auto-align and Shift axis-lock
//! guides for entry move drags (P8 visual VW-07): the GPUI
//! port of the legacy viewer maths
//! (ui/src/main_area/viewer/align.rs) and guide paint
//! (ui/src/main_area/viewer/draw.rs draw_align_guide /
//! draw_axis_h_guide).
//!
//! The long page strip is one canvas whose width is the
//! tile column (the element's content width). While a move
//! drag is in flight the entry's left / centre / right edge
//! (in view px) snaps to the canvas left / centre / right
//! within [`ALIGN_SNAP_THRESHOLD`] view px, and paint draws
//! the Figma-style pink vertical guide. Shift keeps its
//! axis lock and additionally reports the locked axis so
//! paint draws the same pink guide (vertical for a frozen
//! X, horizontal for a frozen Y). Alt disables the snap, as
//! legacy.

use easyscanlate_model::Quad;
use gpui_kit::{Pixels, px};

/// Snap radius in view px (legacy ALIGN_SNAP_THRESHOLD):
/// six physical pixels, as the legacy viewer scaled it by
/// the UI factor while GPUI Pixels are already logical and
/// DPI-folded (the MIN_BOX_EDGE precedent in move_resize).
pub const ALIGN_SNAP_THRESHOLD: f32 = 6.0;

/// The axis locked by a Shift move, in tile-local view
/// coordinates. `Vertical` is a frozen X (movement runs
/// vertically) drawn as a vertical line at that x;
/// `Horizontal` is a frozen Y drawn across the dragged
/// entry's tile only (a content Y, one segment).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisLockGuide {
    Vertical(Pixels),
    Horizontal(Pixels),
}

/// Resolved guides for the started move drag paint draws:
/// the dragged page and pane column, plus the tile-local
/// guide positions. The pane leading X keeps Compare's
/// original pane free of a current-pane guide; the page
/// index keeps the horizontal axis lock on the dragged
/// tile instead of every visible tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragGuides {
    pub page_index: usize,
    /// Window-space leading X of the dragged pane's tile
    /// column: vertical segments paint in that pane only.
    pub pane_origin_x: Pixels,
    /// Snapped canvas line (tile-local view x).
    pub align_x: Option<Pixels>,
    /// Shift axis lock (tile-local view).
    pub axis_lock: Option<AxisLockGuide>,
}

/// Left / centre / right of an image-space box converted
/// to view px (legacy image_box_view_xs).
pub fn image_box_view_xs(min_x: f32, width: f32, scale: f32) -> [f32; 3] {
    let left = min_x * scale;
    let right = (min_x + width) * scale;
    [left, (left + right) * 0.5, right]
}

/// Canvas snap lines in view px: left edge, horizontal
/// centre, right edge (legacy canvas_xs).
pub fn canvas_xs(content_w: f32) -> [f32; 3] {
    [0.0, content_w * 0.5, content_w]
}

/// Best canvas snap for already view-space dragged lines
/// (legacy best_canvas_snap). Returns
/// `(delta_view, guide_x_view)` where
/// `delta_view = dragged_line - guide_x` (subtract to
/// snap). None for unusable geometry or no line within the
/// threshold; ties keep the first (left/centre/right order,
/// as legacy).
pub fn best_canvas_snap(dragged: [f32; 3], content_w: f32, threshold: f32) -> Option<(f32, f32)> {
    if !content_w.is_finite() || content_w <= 0.0 {
        return None;
    }
    if !threshold.is_finite() || threshold < 0.0 {
        return None;
    }
    let targets = canvas_xs(content_w);
    let mut best: Option<(f32, f32)> = None;
    for d in dragged {
        if !d.is_finite() {
            continue;
        }
        for t in targets {
            if !t.is_finite() {
                continue;
            }
            let delta = d - t;
            if delta.abs() <= threshold {
                match best {
                    None => best = Some((delta, t)),
                    Some((bd, _)) if delta.abs() < bd.abs() => best = Some((delta, t)),
                    _ => {}
                }
            }
        }
    }
    best
}

/// Snap an image-space `min_x` (box width `width`) to the
/// canvas (legacy snap_image_min_x). Returns
/// `(new_min_x, guide_x_view)`; X only, Y is never
/// touched, and the guide is Some whenever a line lands
/// within the threshold (even for a zero delta).
pub fn snap_image_min_x(
    min_x: f32,
    width: f32,
    scale: f32,
    content_w: f32,
    snap_enabled: bool,
) -> (f32, Option<f32>) {
    if !snap_enabled {
        return (min_x, None);
    }
    if !min_x.is_finite() || !width.is_finite() || width <= 0.0 {
        return (min_x, None);
    }
    if !scale.is_finite() || scale <= 0.0 {
        return (min_x, None);
    }
    if !content_w.is_finite() || content_w <= 0.0 {
        return (min_x, None);
    }
    let dragged = image_box_view_xs(min_x, width, scale);
    match best_canvas_snap(dragged, content_w, ALIGN_SNAP_THRESHOLD) {
        Some((delta, guide)) => (min_x - delta / scale, Some(guide)),
        None => (min_x, None),
    }
}

/// Shift axis-lock guide for an already moved image-space
/// `Quad` (legacy axis_lock_guide_for_quad): the entry
/// centre converted to tile-local view coordinates.
/// `vertical` is the dominant-axis decision (true = X
/// frozen, movement runs vertically).
pub fn axis_lock_guide(quad: &Quad, scale: f32, vertical: bool) -> Option<AxisLockGuide> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let b = quad.bounds();
    if !b.iter().all(|v| v.is_finite()) {
        return None;
    }
    let cx_img = (b[0] + b[2]) * 0.5;
    let cy_img = (b[1] + b[3]) * 0.5;
    if vertical {
        let x = cx_img * scale;
        x.is_finite().then(|| AxisLockGuide::Vertical(px(x)))
    } else {
        let y = cy_img * scale;
        y.is_finite().then(|| AxisLockGuide::Horizontal(px(y)))
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::Quad;
    use gpui_kit::px;

    use super::{
        ALIGN_SNAP_THRESHOLD, AxisLockGuide, axis_lock_guide, best_canvas_snap, image_box_view_xs,
        snap_image_min_x,
    };

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    /// Acceptance (VW-07): the left, centre, and right
    /// entry edges each snap to the matching canvas line
    /// within the legacy 6px threshold and report the guide.
    #[test]
    fn snaps_each_box_edge_to_its_canvas_line() {
        assert_eq!(image_box_view_xs(395.0, 100.0, 1.0), [395.0, 445.0, 495.0]);

        // Right edge 5px short of the centre: snaps to 500.
        let (min_x, guide) = snap_image_min_x(395.0, 100.0, 1.0, 1000.0, true);
        assert!(approx(min_x, 400.0), "right edge lands on 500: {min_x}");
        assert_eq!(guide, Some(500.0));

        // Centre edge 3px short of the centre: snaps over.
        let (min_x, guide) = snap_image_min_x(447.0, 100.0, 1.0, 1000.0, true);
        assert!(approx(min_x, 450.0), "centre lands on 500: {min_x}");
        assert_eq!(guide, Some(500.0));

        // Left edge 3px inside the canvas left: snaps to 0.
        let (min_x, guide) = snap_image_min_x(3.0, 100.0, 1.0, 1000.0, true);
        assert!(approx(min_x, 0.0), "left edge lands on 0: {min_x}");
        assert_eq!(guide, Some(0.0));

        // Far from every line: untouched, no guide.
        let (min_x, guide) = snap_image_min_x(300.0, 100.0, 1.0, 1000.0, true);
        assert_eq!(min_x, 300.0);
        assert_eq!(guide, None);
    }

    /// The threshold is inclusive at exactly 6px and the
    /// nearest line wins when several are in range.
    #[test]
    fn threshold_is_six_px_and_the_nearest_line_wins() {
        assert_eq!(
            best_canvas_snap([494.0, 450.0, 500.0], 1000.0, ALIGN_SNAP_THRESHOLD),
            Some((0.0, 500.0)),
            "the right line hitting the centre is the exact winner"
        );
        assert_eq!(
            best_canvas_snap([6.0, 100.0, 200.0], 1000.0, ALIGN_SNAP_THRESHOLD),
            Some((6.0, 0.0)),
            "exactly 6px still snaps"
        );
        assert_eq!(
            best_canvas_snap([6.01, 100.0, 200.0], 1000.0, ALIGN_SNAP_THRESHOLD),
            None,
            "past 6px never snaps"
        );
        assert_eq!(
            best_canvas_snap([4.5, 5.5, 6.5], 10.0, ALIGN_SNAP_THRESHOLD),
            Some((-0.5, 5.0)),
            "the centre is nearer than the left edge"
        );
    }

    /// Disabled, degenerate, and non-finite inputs leave the
    /// box untouched with no guide (the legacy guards).
    #[test]
    fn disabled_and_unusable_inputs_never_snap() {
        assert_eq!(
            snap_image_min_x(395.0, 100.0, 1.0, 1000.0, false),
            (395.0, None)
        );
        assert_eq!(
            snap_image_min_x(395.0, 0.0, 1.0, 1000.0, true),
            (395.0, None)
        );
        assert_eq!(
            snap_image_min_x(395.0, 100.0, 0.0, 1000.0, true),
            (395.0, None)
        );
        assert_eq!(
            snap_image_min_x(395.0, 100.0, 1.0, 0.0, true),
            (395.0, None)
        );
        assert_eq!(snap_image_min_x(f32::NAN, 100.0, 1.0, 1000.0, true).1, None);
        assert_eq!(best_canvas_snap([f32::NAN; 3], 1000.0, 6.0), None);
        assert_eq!(best_canvas_snap([1.0; 3], 1000.0, f32::NAN), None);
    }

    /// Zoom invariance: the same image-space snap pulls the
    /// box the same image distance at 0.5x and 2x; the
    /// guide is the canvas line in each zoom's view px.
    #[test]
    fn snap_is_zoom_invariant() {
        // A 100px-wide box whose right edge sits 3 view
        // px short of the canvas right edge at each zoom.
        for scale in [0.5_f32, 2.0] {
            let content_w = 500.0 * scale;
            let min_x = 400.0 - 3.0 / scale;
            let (snapped, guide) = snap_image_min_x(min_x, 100.0, scale, content_w, true);
            assert!(
                approx(snapped, 400.0),
                "scale {scale} snaps to 400: {snapped}"
            );
            assert_eq!(guide, Some(content_w), "right canvas line at scale {scale}");
        }
    }

    /// Shift reports the frozen axis in tile-local view
    /// coordinates, centred on the quad, at any zoom.
    #[test]
    fn axis_lock_guide_centres_on_the_quad() {
        let quad = Quad::from_xyxy(100.0, 100.0, 200.0, 200.0);
        assert_eq!(
            axis_lock_guide(&quad, 0.5, true),
            Some(AxisLockGuide::Vertical(px(75.0)))
        );
        assert_eq!(
            axis_lock_guide(&quad, 0.5, false),
            Some(AxisLockGuide::Horizontal(px(75.0)))
        );
        assert_eq!(axis_lock_guide(&quad, 0.0, true), None);
        assert_eq!(
            axis_lock_guide(
                &Quad::from_xyxy(f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::INFINITY),
                1.0,
                true
            ),
            None
        );
    }
}
