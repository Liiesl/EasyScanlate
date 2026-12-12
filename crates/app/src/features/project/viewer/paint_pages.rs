//! Page painting for the viewer element (issue #139,
//! plan 7.2/7.3): tier selection, tile/viewport clipping,
//! and inpaint patch compositing for the visible tiles
//! prepaint resolved. This module owns the paint-phase
//! decisions only; geometry (tile rects, visible range,
//! scroll resolution) stays in element.rs/state.rs, cache
//! policy stays in page_cache.rs, and pointer hit testing
//! stays with #138. The element calls paint_tile once per
//! visible tile, in tile order.
//!
//! Tier swap (flicker-free): each frame paints exactly
//! one tier image into the tile rect -- the full tier
//! when decoded, otherwise the thumb tier. The PageCache
//! retains thumbs for the life of an entry and applies a
//! full tier by swapping a single Option (page_cache.rs
//! apply_decode), so once a thumb has painted, every
//! later frame paints thumb-or-full at the same rect:
//! the swap frame replaces pixels in place, never
//! blanking the tile for a frame, never painting both
//! tiers, and an evicted full tier falls back to the
//! retained thumb instead of to empty. Before either
//! tier is decoded the tile paints a theme-derived
//! placeholder quad -- stronger when the thumb decode
//! failed (legacy draw_placeholder parity:
//! "Loading..." vs "Failed to load" backgrounds in
//! ui/src/main_area/viewer/draw.rs; the label text itself
//! joins with the text layer, #140).
//!
//! Inpaint layers: painted over the tier image, clipped
//! to the tile rect intersected with the viewport, in
//! the retained layer order (oldest first, the order the
//! legacy viewer and the cache both keep). Each layer
//! lands at its AABB bounds scaled from source-image
//! pixels by tile_width / source_width -- the legacy
//! scale in viewer/mod.rs -- which is also the legacy
//! choice for rotated patches: the patch image covers
//! its AABB with transparent pixels outside the quad
//! (ui/src/loaded.rs InpaintLayer), so painting the AABB
//! rect is equivalent to clipping to the quad, and the
//! scaled quad is still carried on the placement for
//! the selection/decor seams (#138/#140). Clipping to
//! the tile rect (not just the viewport) is what stops a
//! patch at a viewport-straddling tile from bleeding
//! into the neighbouring tile below it.
//!
//! No overlay text and no transformed-entry painting
//! here: those are #140. Colours derive from theme
//! tokens passed in by the element (muted foreground at
//! different opacities, the scrollbar precedent in
//! element.rs); plan 7.3 moves the legacy raw colour
//! constants to theme tokens rather than literal ports.

use std::sync::Arc;

use gpui_kit::{
    Bounds, Corners, Hsla, Pixels, Point, RenderImage, Window, fill, point, px, size,
};

use super::super::page_cache::PageInpaintLayer;

/// Which decoded tier a tile paints this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaintTier {
    /// Display-resolution tier (ready in the cache).
    Full,
    /// Low-resolution retained tier (thumb-only frame).
    Thumb,
}

/// The tier a tile paints: full when ready, otherwise
/// the thumb. The pure form of PageEntry::image over
/// separately held tier handles, so the swap rule is
/// testable without a cache or a window.
pub(crate) fn resolve_tier(
    thumb: Option<&Arc<RenderImage>>,
    full: Option<&Arc<RenderImage>>,
) -> Option<PaintTier> {
    if full.is_some() {
        Some(PaintTier::Full)
    } else if thumb.is_some() {
        Some(PaintTier::Thumb)
    } else {
        None
    }
}

/// The image handle for resolve_tier, when a tier is
/// ready: the full handle if present, else the thumb.
pub(crate) fn resolve_tier_image<'a>(
    thumb: &'a Option<Arc<RenderImage>>,
    full: &'a Option<Arc<RenderImage>>,
) -> Option<&'a Arc<RenderImage>> {
    full.as_ref().or_else(|| thumb.as_ref())
}

/// Placeholder tone for a tile with no decoded tier:
/// faint while the thumb decode is pending, stronger
/// once it has failed, so a broken page does not read
/// as still loading. Both derive from the one theme
/// token the element passes in (no raw colour literals,
/// plan 7.3).
pub(crate) fn placeholder_color(muted_foreground: Hsla, thumb_failed: bool) -> Hsla {
    if thumb_failed {
        muted_foreground.opacity(0.28)
    } else {
        muted_foreground.opacity(0.12)
    }
}

/// Intersection of two window-space rects, clamped to a
/// non-negative size (empty when disjoint or touching).
/// The clipping primitive for tile/viewport masks; a
/// zero-area result carries no paint.
pub(crate) fn intersect_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Bounds<Pixels> {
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

/// Whether a rect can paint anything.
fn has_area(bounds: Bounds<Pixels>) -> bool {
    f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0
}

/// One inpaint layer placed on a tile: the window-space
/// AABB rect the patch image paints into (unclipped;
/// paint masks to tile intersect viewport), the scaled
/// quad when the layer carries one, and the image.
#[derive(Debug, Clone)]
pub(crate) struct InpaintPlacement {
    /// Index of the layer in the page's retained order
    /// (skipped degenerate layers keep their index gap,
    /// so a placement always names its source layer).
    pub(crate) layer_index: usize,
    /// Window-space AABB rect, before clipping.
    pub(crate) bounds: Bounds<Pixels>,
    /// The layer quad scaled into window coordinates,
    /// when known and finite.
    pub(crate) quad: Option<[Point<Pixels>; 4]>,
    /// The reconstructed patch pixels.
    pub(crate) image: Arc<RenderImage>,
}

/// Place a page's inpaint layers on its tile, in retained
/// layer order. Scale is tile_width / source_width (the
/// legacy viewer scale, with the source width floored at
/// 1px there; here a non-positive or non-finite source
/// width or tile width places nothing, since no honest
/// scale exists). Layers with non-finite or empty bounds
/// are skipped; a non-finite quad degrades to no quad
/// (the AABB rect and its transparent outside-quad
/// pixels still paint correctly).
pub(crate) fn inpaint_placements(
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    layers: &[PageInpaintLayer],
) -> Vec<InpaintPlacement> {
    let tile_width = f32::from(tile_bounds.size.width);
    if !source_width.is_finite() || source_width <= 0.0 || tile_width <= 0.0 {
        return Vec::new();
    }
    let scale = tile_width / source_width;
    let mut placements = Vec::with_capacity(layers.len());
    for (layer_index, layer) in layers.iter().enumerate() {
        let [x, y, w, h] = layer.bounds();
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite())
            || w <= 0.0
            || h <= 0.0
        {
            continue;
        }
        let quad = layer.quad().and_then(|quad| {
            let mut points = [point(px(0.0), px(0.0)); 4];
            for (slot, [qx, qy]) in points.iter_mut().zip(quad.points.iter()) {
                if !(qx.is_finite() && qy.is_finite()) {
                    return None;
                }
                *slot = point(
                    tile_bounds.origin.x + px(qx * scale),
                    tile_bounds.origin.y + px(qy * scale),
                );
            }
            Some(points)
        });
        placements.push(InpaintPlacement {
            layer_index,
            bounds: Bounds {
                origin: point(
                    tile_bounds.origin.x + px(x * scale),
                    tile_bounds.origin.y + px(y * scale),
                ),
                size: size(px(w * scale), px(h * scale)),
            },
            quad,
            image: Arc::clone(layer.image()),
        });
    }
    placements
}

/// The content mask an inpaint placement paints under:
/// its rect intersected with tile intersect viewport, or
/// None when nothing of the placement lands inside both
/// (fully past a viewport edge, or wholly outside its
/// tile -- the bleed into the next tile this clip
/// exists to prevent).
pub(crate) fn placement_mask(
    placement_bounds: Bounds<Pixels>,
    tile_bounds: Bounds<Pixels>,
    viewport_bounds: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let mask = intersect_bounds(
        intersect_bounds(tile_bounds, viewport_bounds),
        placement_bounds,
    );
    has_area(mask).then_some(mask)
}

/// Paint one visible tile: placeholder quad or the
/// resolved tier image first, then every inpaint layer
/// in retained order under the tile/viewport mask.
/// muted_foreground is the theme token placeholder and
/// failed tones derive from. Empty tiles paint nothing.
pub(crate) fn paint_tile(
    window: &mut Window,
    viewport_bounds: Bounds<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    thumb: &Option<Arc<RenderImage>>,
    full: &Option<Arc<RenderImage>>,
    thumb_failed: bool,
    inpaint_layers: &[PageInpaintLayer],
    muted_foreground: Hsla,
) {
    if !has_area(tile_bounds) {
        return;
    }
    // Page image: the destination rect is the tile rect
    // itself (clipping to tile bounds by construction);
    // the viewport is the content mask, so a tile
    // straddling the viewport edge paints only inside.
    match resolve_tier_image(thumb, full) {
        Some(image) => {
            let visible = intersect_bounds(tile_bounds, viewport_bounds);
            if has_area(visible) {
                let _ = window.paint_image(
                    visible,
                    tile_bounds,
                    Corners::default(),
                    Arc::clone(image),
                    0,
                    false,
                );
            }
        }
        None => {
            let placeholder = intersect_bounds(tile_bounds, viewport_bounds);
            if has_area(placeholder) {
                window.paint_quad(fill(
                    placeholder,
                    placeholder_color(muted_foreground, thumb_failed),
                ));
            }
        }
    }
    // Inpaint patches over the page (legacy order:
    // after the page raster, below any overlay text).
    // The tile mask is computed once; each placement is
    // additionally skipped unless it lands inside it.
    let tile_mask = intersect_bounds(tile_bounds, viewport_bounds);
    if !has_area(tile_mask) {
        return;
    }
    for placement in inpaint_placements(tile_bounds, source_width, inpaint_layers) {
        let Some(visible) =
            placement_mask(placement.bounds, tile_bounds, viewport_bounds)
        else {
            continue;
        };
        let _ = window.paint_image(
            visible,
            placement.bounds,
            Corners::default(),
            Arc::clone(&placement.image),
            0,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use easyscanlate_model::Quad;
    use gpui_kit::{Bounds, Hsla, RenderImage, point, px, size};

    use super::{
        PaintTier, inpaint_placements, intersect_bounds, placement_mask, placeholder_color,
        resolve_tier, resolve_tier_image,
    };
    use crate::features::project::page_cache::PageInpaintLayer;

    fn image(red: u8) -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([red, 30, 90, 255])),
        )]))
    }

    fn layer(bounds: [f32; 4], quad: Option<Quad>, red: u8) -> PageInpaintLayer {
        PageInpaintLayer::new(bounds, quad, image(red), 4, 4)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    /// Acceptance: tier swap picks the full tier the
    /// frame it lands, the thumb until then, and nothing
    /// before either decodes.
    #[test]
    fn tier_resolution_prefers_full_then_thumb() {
        let thumb = image(10);
        let full = image(200);
        assert_eq!(resolve_tier(None, None), None);
        assert_eq!(resolve_tier(Some(&thumb), None), Some(PaintTier::Thumb));
        assert_eq!(resolve_tier(None, Some(&full)), Some(PaintTier::Full));
        assert_eq!(
            resolve_tier(Some(&thumb), Some(&full)),
            Some(PaintTier::Full),
            "full replaces thumb in the frame it arrives"
        );
        assert!(Arc::ptr_eq(
            resolve_tier_image(&Some(thumb.clone()), &Some(full.clone())).unwrap(),
            &full
        ));
        assert!(Arc::ptr_eq(
            resolve_tier_image(&Some(thumb.clone()), &None).unwrap(),
            &thumb
        ));
        assert!(resolve_tier_image(&None, &None).is_none());
    }

    /// Acceptance: the swap is flicker-free. Across the
    /// frame sequence a page actually lives through --
    /// undecided, thumb landed, full landed, full evicted
    /// by the cache bound -- every frame after the thumb
    /// paints an image at the same tile: thumb, then
    /// full, then thumb again. Never a blank frame, never
    /// a placeholder once a tier exists.
    #[test]
    fn tier_swap_sequence_never_blanks_after_thumb() {
        let thumb = image(10);
        let full = image(200);
        // (thumb, full) held by the snapshot per frame.
        let frames: [(Option<Arc<RenderImage>>, Option<Arc<RenderImage>>); 5] = [
            (None, None),
            (Some(thumb.clone()), None),
            (Some(thumb.clone()), Some(full.clone())),
            (Some(thumb.clone()), Some(full.clone())),
            // Bound eviction drops the full tier only.
            (Some(thumb.clone()), None),
        ];
        let resolved: Vec<Option<PaintTier>> = frames
            .iter()
            .map(|(thumb, full)| resolve_tier(thumb.as_ref(), full.as_ref()))
            .collect();
        assert_eq!(
            resolved,
            vec![
                None,
                Some(PaintTier::Thumb),
                Some(PaintTier::Full),
                Some(PaintTier::Full),
                Some(PaintTier::Thumb),
            ]
        );
        assert!(
            resolved[1..].iter().all(Option::is_some),
            "no blank frame once the thumb has painted"
        );
    }

    /// Placeholder tones: loading is fainter than failed,
    /// both from the one theme token.
    #[test]
    fn placeholder_tone_distinguishes_failed_from_loading() {
        let muted = Hsla { h: 0.0, s: 0.0, l: 0.5, a: 1.0 };
        let loading = placeholder_color(muted, false);
        let failed = placeholder_color(muted, true);
        assert!(loading.a < failed.a, "{loading:?} vs {failed:?}");
        assert_eq!(loading.h, muted.h);
        assert_eq!(failed.h, muted.h);
    }

    /// Acceptance: patches land in correct page
    /// coordinates. Tile 250px wide over a 1000px source
    /// scales by 0.25; bounds [100, 200, 400, 800] land
    /// 25/50px into the tile at 100x200px.
    #[test]
    fn inpaint_placements_scale_bounds_into_tile() {
        let tile = rect(10.0, 20.0, 250.0, 500.0);
        let layers = vec![layer([100.0, 200.0, 400.0, 800.0], None, 42)];
        let placements = inpaint_placements(tile, 1000.0, &layers);
        assert_eq!(placements.len(), 1);
        let placement = &placements[0];
        assert_eq!(placement.layer_index, 0);
        assert_eq!(placement.bounds, rect(35.0, 70.0, 100.0, 200.0));
        assert!(placement.quad.is_none());
    }

    /// Acceptance: patch order is the retained layer
    /// order, oldest first, and a skipped degenerate
    /// layer does not renumber the survivors.
    #[test]
    fn inpaint_placements_preserve_layer_order() {
        let tile = rect(0.0, 0.0, 500.0, 500.0);
        let layers = vec![
            layer([0.0, 0.0, 100.0, 100.0], None, 10),
            layer([0.0, 0.0, 0.0, 50.0], None, 20), // empty width: skipped
            layer([200.0, 200.0, 100.0, 100.0], None, 30),
            layer([400.0, 0.0, 100.0, 100.0], None, 40),
        ];
        let placements = inpaint_placements(tile, 1000.0, &layers);
        let indices: Vec<usize> = placements.iter().map(|p| p.layer_index).collect();
        assert_eq!(indices, vec![0, 2, 3], "layer order preserved, gap kept");
        assert_eq!(placements[0].bounds, rect(0.0, 0.0, 50.0, 50.0));
        assert_eq!(placements[1].bounds, rect(100.0, 100.0, 50.0, 50.0));
        assert_eq!(placements[2].bounds, rect(200.0, 0.0, 50.0, 50.0));
    }

    /// The quad scales with the bounds (the decor seam),
    /// and a non-finite quad corner drops the quad but
    /// keeps the AABB placement.
    #[test]
    fn inpaint_placement_scales_quad_when_finite() {
        let tile = rect(10.0, 20.0, 250.0, 500.0);
        let upright = Quad::from_xyxy(100.0, 200.0, 500.0, 1000.0);
        let layers = vec![
            layer([100.0, 200.0, 400.0, 800.0], Some(upright), 42),
            layer(
                [0.0, 0.0, 10.0, 10.0],
                Some(Quad {
                    points: [[f32::NAN, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                }),
                43,
            ),
        ];
        let placements = inpaint_placements(tile, 1000.0, &layers);
        assert_eq!(placements.len(), 2);
        assert_eq!(
            placements[0].quad,
            Some([
                point(px(35.0), px(70.0)),
                point(px(135.0), px(70.0)),
                point(px(135.0), px(270.0)),
                point(px(35.0), px(270.0)),
            ])
        );
        assert!(placements[1].quad.is_none(), "NaN quad drops to AABB only");
    }

    /// Degenerate geometry places nothing: no honest
    /// scale without a positive finite source width, and
    /// non-finite layer bounds never paint.
    #[test]
    fn inpaint_placements_skip_degenerate_geometry() {
        let tile = rect(0.0, 0.0, 250.0, 500.0);
        let layers = vec![layer([0.0, 0.0, 100.0, 100.0], None, 42)];
        assert!(inpaint_placements(tile, 0.0, &layers).is_empty());
        assert!(inpaint_placements(tile, f32::NAN, &layers).is_empty());
        assert!(inpaint_placements(rect(0.0, 0.0, 0.0, 500.0), 1000.0, &layers).is_empty());

        let bad = vec![
            layer([f32::NAN, 0.0, 100.0, 100.0], None, 1),
            layer([0.0, 0.0, -10.0, 100.0], None, 2),
            layer([0.0, 0.0, 100.0, 0.0], None, 3),
        ];
        assert!(inpaint_placements(tile, 1000.0, &bad).is_empty());
    }

    /// Acceptance: clipping at the tile and viewport
    /// edges. The mask is placement intersect tile
    /// intersect viewport -- a patch hanging past the
    /// tile's bottom edge (into the next tile's span) or
    /// past the viewport's bottom is cut at both, and a
    /// patch wholly outside either paints nothing.
    #[test]
    fn placement_mask_clips_to_tile_and_viewport() {
        // Tile straddles the viewport bottom: tile runs
        // y 100..600, viewport ends at y 300.
        let tile = rect(0.0, 100.0, 200.0, 500.0);
        let viewport = rect(0.0, 0.0, 200.0, 300.0);

        // Fully inside both: mask is the placement itself.
        assert_eq!(
            placement_mask(rect(10.0, 110.0, 50.0, 50.0), tile, viewport),
            Some(rect(10.0, 110.0, 50.0, 50.0))
        );
        // Hanging past the tile bottom and the viewport
        // bottom: cut at the viewport edge (300), which
        // is inside the tile here.
        assert_eq!(
            placement_mask(rect(10.0, 250.0, 50.0, 200.0), tile, viewport),
            Some(rect(10.0, 250.0, 50.0, 50.0))
        );
        // Inside the viewport but wholly below the tile:
        // clipped away, never bleeding over the next tile.
        assert_eq!(
            placement_mask(rect(10.0, 610.0, 50.0, 50.0), tile, rect(0.0, 0.0, 200.0, 900.0)),
            None
        );
        // Inside the tile span but wholly below the
        // viewport: nothing paints.
        assert_eq!(
            placement_mask(rect(10.0, 400.0, 50.0, 50.0), tile, viewport),
            None
        );
        // Hanging past the tile right edge: cut to it.
        assert_eq!(
            placement_mask(rect(150.0, 110.0, 200.0, 50.0), tile, viewport),
            Some(rect(150.0, 110.0, 50.0, 50.0))
        );
    }

    /// Intersection clamps disjoint rects to empty and
    /// never goes negative in size.
    #[test]
    fn intersect_bounds_is_clamped_and_empty_when_disjoint() {
        assert_eq!(
            intersect_bounds(rect(0.0, 0.0, 100.0, 100.0), rect(50.0, 50.0, 100.0, 100.0)),
            rect(50.0, 50.0, 50.0, 50.0)
        );
        let disjoint = intersect_bounds(rect(0.0, 0.0, 10.0, 10.0), rect(20.0, 20.0, 10.0, 10.0));
        assert_eq!(f32::from(disjoint.size.width), 0.0);
        assert_eq!(f32::from(disjoint.size.height), 0.0);
    }
}
