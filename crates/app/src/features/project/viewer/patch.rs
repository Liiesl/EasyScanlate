//! Canvas feedback for the selected inpaint patch (LY-02,
//! #400): the selection snapshot the editor forwards, the
//! panel-relative bbox rect the hosting ViewerPanel paints
//! the highlight at, and the clipping used before placing
//! the floating Delete/Repaint toolbar.
//!
//! Legacy evidence: `ui/src/main_area/viewer/draw.rs`
//! (draw_inpaint_decorations strokes the selected patch bbox
//! and anchors the floating toolbar below it), and
//! `src/app/inpaint.rs` handle_inpaint_clicked owns the
//! selection, the OCR-overlay hide, and the status line.
//!
//! The selection itself stays editor-owned: the Layers panel
//! reports the stable InpaintId, the editor resolves the
//! patch and forwards this snapshot one-way (the
//! ViewerPanel::set_selected_snapshot pattern), and the
//! viewer never mirrors it into retained state.
//!
//! display_rect is render-current measurement, like
//! `inline_editor::editing_rect`: the page snapshot, the last
//! measured viewport, and the retained scroll offset, so the
//! highlight follows scroll and zoom without a retained rect.

use easyscanlate_model::{ImageId, InpaintId};
use gpui_kit::{Bounds, Pixels, Size, point, px, size};

use super::compare::{CompareConfig, PaneKind};
use super::element::{PageView, layout_tiles};

/// Debug selector for the painted patch-bbox highlight.
pub(crate) const PATCH_HIGHLIGHT_SELECTOR: &str = "viewer-patch-highlight";

/// The patch the editor has selected, as the viewer needs it
/// for one frame: stable identity (for the toolbar actions)
/// and the owning page plus pixel bounds (for the highlight
/// rect). A fresh value per change, never retained in
/// ViewerState.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectedPatch {
    pub id: InpaintId,
    pub image_id: ImageId,
    pub bounds: [f32; 4],
}

/// Resolve the selected patch's panel-relative AABB in the
/// current pane: the legacy tile layout plus the source-pixel
/// scale the page and its inpaint layers paint at. Returns
/// None before the first measurement, for a page that is not
/// in this frame's snapshot, or for degenerate geometry.
pub fn display_rect(
    pages: &[PageView],
    viewport_bounds: Option<Bounds<Pixels>>,
    scroll_offset_y: Pixels,
    compare: CompareConfig,
    image_id: ImageId,
    bounds: [f32; 4],
) -> Option<Bounds<Pixels>> {
    let viewport = viewport_bounds?;
    if f32::from(viewport.size.width) <= 0.0 {
        return None;
    }
    let [x, y, w, h] = bounds;
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let page_index = pages.iter().position(|page| page.image_id == image_id)?;
    let page = &pages[page_index];
    if page.width <= 0.0 {
        return None;
    }
    let current = compare
        .panes(viewport)
        .into_iter()
        .find(|pane| pane.kind == PaneKind::Current)?;
    let (spans, _content_height, width) = layout_tiles(pages, current.bounds.size.width);
    if f32::from(width) <= 0.0 {
        return None;
    }
    let scale = f32::from(width) / page.width;
    let span = &spans[page_index];
    Some(Bounds {
        origin: point(
            current.bounds.origin.x + px(x * scale),
            current.bounds.origin.y + span.y - scroll_offset_y + px(y * scale),
        ),
        size: size(px(w * scale), px(h * scale)),
    })
}

/// Clamp a panel-relative rect to the viewer viewport. The
/// highlight and toolbar only cover the visible part of a
/// partially scrolled-out patch; a fully off-screen rect
/// yields None so no stale chrome floats over the page column.
pub(crate) fn clip_to_viewport(
    rect: Bounds<Pixels>,
    viewport_size: Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    let left = f32::from(rect.origin.x).max(0.0);
    let top = f32::from(rect.origin.y).max(0.0);
    let right = f32::from(rect.origin.x + rect.size.width).min(f32::from(viewport_size.width));
    let bottom = f32::from(rect.origin.y + rect.size.height).min(f32::from(viewport_size.height));
    let width = right - left;
    let height = bottom - top;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(Bounds {
        origin: point(px(left), px(top)),
        size: size(px(width), px(height)),
    })
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::ImageId;
    use gpui_kit::{Bounds, Pixels, point, px, size};

    use super::{clip_to_viewport, display_rect};
    use crate::features::project::commands::EditorViewMode;
    use crate::features::project::viewer::compare::CompareConfig;
    use crate::features::project::viewer::element::PageView;

    fn page(id: u64, width: f32, height: f32) -> PageView {
        PageView {
            image_id: ImageId(id),
            width,
            height,
            image: None,
            thumb: None,
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    /// Acceptance (visual, geometry): the patch rect lands on
    /// the same flush tile the page paints at and scales from
    /// source pixels by the tile width; scrolling moves it by
    /// exactly the retained offset.
    #[test]
    fn display_rect_tracks_the_tile_column_and_scroll() {
        let pages = vec![page(0, 100.0, 200.0), page(1, 100.0, 300.0)];
        let viewport = bounds(0.0, 0.0, 124.0, 224.0);
        // VW-02 flush layout: column width 114 (124 minus
        // the 10px gutter), scale 1.14; page 2 starts at
        // 114 * 200 / 100 = 228.
        let rect = display_rect(
            &pages,
            Some(viewport),
            px(0.0),
            CompareConfig::default(),
            ImageId(1),
            [10.0, 20.0, 30.0, 40.0],
        )
        .expect("patch page is in the snapshot");
        let close = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() <= 0.05;
        let expected = bounds(11.4, 250.8, 34.2, 45.6);
        assert!(close(rect.origin.x, expected.origin.x), "{rect:?}");
        assert!(close(rect.origin.y, expected.origin.y), "{rect:?}");
        assert!(close(rect.size.width, expected.size.width), "{rect:?}");
        assert!(close(rect.size.height, expected.size.height), "{rect:?}");

        let scrolled = display_rect(
            &pages,
            Some(viewport),
            px(200.0),
            CompareConfig::default(),
            ImageId(1),
            [10.0, 20.0, 30.0, 40.0],
        )
        .expect("scrolled patch still resolves");
        assert!(close(scrolled.origin.x, expected.origin.x), "{scrolled:?}");
        assert!(close(scrolled.origin.y, px(50.8)), "{scrolled:?}");
        assert!(
            close(scrolled.size.width, expected.size.width),
            "{scrolled:?}"
        );
        assert!(
            close(scrolled.size.height, expected.size.height),
            "{scrolled:?}"
        );
    }

    /// Compare mode resolves against the current (right) pane,
    /// where inpaint layers and overlays paint.
    #[test]
    fn display_rect_uses_the_current_compare_pane() {
        let pages = vec![page(0, 100.0, 200.0), page(1, 100.0, 300.0)];
        let viewport = bounds(0.0, 0.0, 124.0, 224.0);
        let compare = CompareConfig {
            mode: EditorViewMode::Compare,
            ..CompareConfig::default()
        };
        // VW-02: pane width 61, column width 51, scale 0.51;
        // page 2 starts at 51 * 200 / 100 = 102 in the right
        // pane (origin x 63).
        let rect = display_rect(
            &pages,
            Some(viewport),
            px(0.0),
            compare,
            ImageId(1),
            [10.0, 20.0, 30.0, 40.0],
        )
        .expect("current pane resolves the patch");
        let expected = bounds(68.1, 112.2, 15.3, 20.4);
        let close = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() <= 0.05;
        assert!(close(rect.origin.x, expected.origin.x), "{rect:?}");
        assert!(close(rect.origin.y, expected.origin.y), "{rect:?}");
        assert!(close(rect.size.width, expected.size.width), "{rect:?}");
        assert!(close(rect.size.height, expected.size.height), "{rect:?}");
    }

    #[test]
    fn display_rect_rejects_missing_and_degenerate_targets() {
        let pages = vec![page(0, 100.0, 200.0)];
        let viewport = bounds(0.0, 0.0, 124.0, 224.0);
        // Unknown page.
        assert_eq!(
            display_rect(
                &pages,
                Some(viewport),
                px(0.0),
                CompareConfig::default(),
                ImageId(9),
                [1.0, 2.0, 3.0, 4.0],
            ),
            None
        );
        // No measurement yet.
        assert_eq!(
            display_rect(
                &pages,
                None,
                px(0.0),
                CompareConfig::default(),
                ImageId(0),
                [1.0, 2.0, 3.0, 4.0],
            ),
            None
        );
        // Empty bounds and non-finite bounds.
        for bad in [
            [1.0, 2.0, 0.0, 4.0],
            [1.0, 2.0, 3.0, 0.0],
            [f32::NAN, 2.0, 3.0, 4.0],
        ] {
            assert_eq!(
                display_rect(
                    &pages,
                    Some(viewport),
                    px(0.0),
                    CompareConfig::default(),
                    ImageId(0),
                    bad,
                ),
                None
            );
        }
    }

    #[test]
    fn clip_to_viewport_keeps_the_visible_part_and_drops_the_rest() {
        let viewport = size(px(100.0), px(80.0));
        assert_eq!(
            clip_to_viewport(bounds(-10.0, -5.0, 50.0, 30.0), viewport),
            Some(bounds(0.0, 0.0, 40.0, 25.0))
        );
        assert_eq!(
            clip_to_viewport(bounds(90.0, 70.0, 30.0, 30.0), viewport),
            Some(bounds(90.0, 70.0, 10.0, 10.0))
        );
        assert_eq!(
            clip_to_viewport(bounds(-50.0, 0.0, 40.0, 20.0), viewport),
            None
        );
        assert_eq!(
            clip_to_viewport(bounds(0.0, 90.0, 20.0, 20.0), viewport),
            None
        );
    }
}
