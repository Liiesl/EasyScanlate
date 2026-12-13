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
//! tier is decoded the tile paints an opaque muted
//! surface with the legacy centered 16px label
//! ("Loading..." / "Failed to load"); a failed thumb
//! decode tints that surface with the semantic danger
//! role, the legacy dark-red FAILED_BG, so a broken page
//! never reads as still loading (draw_placeholder parity,
//! ui/src/main_area/viewer/draw.rs).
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
//! rect already clips rotated patches to their quad and
//! no quad geometry is carried here (#306). Clipping to
//! the tile rect (not just the viewport) is what stops a
//! patch at a viewport-straddling tile from bleeding
//! into the neighbouring tile below it.
//!
//! No overlay text and no transformed-entry painting
//! here: those are #140. Placeholder colours derive
//! from the theme tokens the element passes in (the
//! muted surface/label and the danger tint/label, never
//! raw colour literals); plan 7.3 moves the legacy
//! constants to theme tokens rather than literal ports.

use std::sync::Arc;

use gpui_kit::{
    App, Bounds, ContentMask, Corners, Hsla, Pixels, RenderImage, SharedString, TextAlign, TextRun,
    Window, fill, point, px, size,
};

use super::super::page_cache::PageInpaintLayer;

/// The image handle a tile paints this frame: the full
/// handle if present, else the thumb. PageCache owns the
/// tier-swap rule; this only picks the winning handle.
pub(crate) fn resolve_tier_image<'a>(
    thumb: &'a Option<Arc<RenderImage>>,
    full: &'a Option<Arc<RenderImage>>,
) -> Option<&'a Arc<RenderImage>> {
    full.as_ref().or_else(|| thumb.as_ref())
}

/// Legacy placeholder label size (Iced draw_placeholder
/// shapes `Pixels(16.0)`), in logical pixels.
pub(crate) const PLACEHOLDER_FONT_SIZE: f32 = 16.0;

/// Share of the semantic danger colour mixed into the
/// placeholder surface when the thumb decode failed:
/// the legacy FAILED_BG is a dark-red tint of the
/// loading tile, not the saturated danger fill.
pub(crate) const FAILED_TILE_TINT: f32 = 0.18;

/// Theme tokens the placeholder surface derives from.
#[derive(Debug, Clone, Copy)]
pub struct PlaceholderTokens {
    /// Viewer background: the base the loading surface
    /// composites over, so the tile is always opaque.
    pub(crate) background: Hsla,
    /// Muted surface token for a page still loading.
    pub(crate) muted: Hsla,
    /// Muted text token for the "Loading..." label.
    pub(crate) muted_foreground: Hsla,
    /// Semantic failure surface for a failed decode.
    pub(crate) danger: Hsla,
    /// Semantic failure text for the "Failed to load" label.
    pub(crate) danger_foreground: Hsla,
}

/// What a placeholder tile paints: opaque surface,
/// centered label, and label colour (legacy
/// draw_placeholder: 16px text on an opaque tile).
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlaceholderStyle {
    pub(crate) background: Hsla,
    pub(crate) foreground: Hsla,
    pub(crate) label: &'static str,
}

/// Placeholder surface + label for a tile with no decoded
/// tier. Loading: the opaque muted surface with
/// "Loading...". Failed: that surface tinted with the
/// danger role (the legacy dark-red FAILED_BG) and
/// "Failed to load", so the two states cannot read alike.
pub(crate) fn placeholder_style(tokens: PlaceholderTokens, thumb_failed: bool) -> PlaceholderStyle {
    let surface = tokens.background.blend(tokens.muted);
    if thumb_failed {
        PlaceholderStyle {
            background: surface.blend(tokens.danger.opacity(FAILED_TILE_TINT)),
            foreground: tokens.danger_foreground,
            label: "Failed to load",
        }
    } else {
        PlaceholderStyle {
            background: surface,
            foreground: tokens.muted_foreground,
            label: "Loading...",
        }
    }
}

/// Paint the placeholder label centered on the tile at
/// the legacy 16px size, clipped to the visible tile
/// slice so a half-scrolled tile cannot bleed its label
/// into a neighbour.
fn paint_placeholder_label(
    window: &mut Window,
    cx: &mut App,
    tile_bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    style: PlaceholderStyle,
) {
    let label = style.label;
    let run = TextRun {
        len: label.len(),
        font: window.text_style().font(),
        color: style.foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(label),
        px(PLACEHOLDER_FONT_SIZE),
        &[run],
        None,
    );
    let line_height = line.ascent + line.descent;
    let origin = point(
        tile_bounds.origin.x + (tile_bounds.size.width - line.width()) / 2.0,
        tile_bounds.origin.y + (tile_bounds.size.height - line_height) / 2.0,
    );
    window.with_content_mask(Some(ContentMask { bounds: visible }), |window| {
        let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
    });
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
/// paint masks to tile intersect viewport) and the image.
#[derive(Debug, Clone)]
pub(crate) struct InpaintPlacement {
    /// Index of the layer in the page's retained order
    /// (skipped degenerate layers keep their index gap,
    /// so a placement always names its source layer).
    pub(crate) layer_index: usize,
    /// Window-space AABB rect, before clipping.
    pub(crate) bounds: Bounds<Pixels>,
    /// The reconstructed patch pixels.
    pub(crate) image: Arc<RenderImage>,
}

/// Place a page's inpaint layers on its tile, in retained
/// layer order. Scale is tile_width / source_width (the
/// legacy viewer scale, with the source width floored at
/// 1px there; here a non-positive or non-finite source
/// width or tile width places nothing, since no honest
/// scale exists). Layers with non-finite or empty bounds
/// are skipped. Rotated patches paint at their AABB: the
/// patch pixels outside the quad are transparent, so the
/// rect lands exactly where the quad would.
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
        placements.push(InpaintPlacement {
            layer_index,
            bounds: Bounds {
                origin: point(
                    tile_bounds.origin.x + px(x * scale),
                    tile_bounds.origin.y + px(y * scale),
                ),
                size: size(px(w * scale), px(h * scale)),
            },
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

/// Paint one visible tile: placeholder tile or the
/// resolved tier image first, then every inpaint layer
/// in retained order under the tile/viewport mask.
/// Placeholder colours and labels derive from the theme
/// tokens the element passes in. Empty tiles paint
/// nothing.
pub(crate) fn paint_tile(
    window: &mut Window,
    cx: &mut App,
    viewport_bounds: Bounds<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    thumb: &Option<Arc<RenderImage>>,
    full: &Option<Arc<RenderImage>>,
    thumb_failed: bool,
    inpaint_layers: &[PageInpaintLayer],
    placeholders: PlaceholderTokens,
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
            let visible = intersect_bounds(tile_bounds, viewport_bounds);
            if has_area(visible) {
                let style = placeholder_style(placeholders, thumb_failed);
                window.paint_quad(fill(visible, style.background));
                paint_placeholder_label(window, cx, tile_bounds, visible, style);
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
        let Some(visible) = placement_mask(placement.bounds, tile_bounds, viewport_bounds) else {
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
    use gpui_kit::{Bounds, Hsla, RenderImage, Rgba, point, px, size};

    use super::{
        FAILED_TILE_TINT, PLACEHOLDER_FONT_SIZE, PlaceholderTokens, inpaint_placements,
        intersect_bounds, placeholder_style, placement_mask, resolve_tier_image,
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

    fn rgba(r: u8, g: u8, b: u8) -> Hsla {
        Rgba {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: 1.0,
        }
        .into()
    }

    fn tokens() -> PlaceholderTokens {
        PlaceholderTokens {
            background: rgba(30, 30, 30),
            muted: rgba(45, 47, 60),
            muted_foreground: rgba(140, 145, 160),
            danger: rgba(239, 68, 68),
            danger_foreground: rgba(250, 250, 250),
        }
    }

    /// Acceptance: tier selection picks the full handle
    /// the frame it lands, the thumb until then, and
    /// nothing before either decodes.
    #[test]
    fn tier_image_prefers_full_then_thumb() {
        let thumb = image(10);
        let full = image(200);
        assert!(resolve_tier_image(&None, &None).is_none());
        assert!(Arc::ptr_eq(
            resolve_tier_image(&Some(thumb.clone()), &None).unwrap(),
            &thumb
        ));
        assert!(Arc::ptr_eq(
            resolve_tier_image(&None, &Some(full.clone())).unwrap(),
            &full
        ));
        assert!(
            Arc::ptr_eq(
                resolve_tier_image(&Some(thumb.clone()), &Some(full.clone())).unwrap(),
                &full
            ),
            "full replaces thumb in the frame it arrives"
        );
    }

    /// Acceptance: the swap is flicker-free. Across the
    /// frame sequence a page actually lives through --
    /// undecided, thumb landed, full landed, full evicted
    /// by the cache bound -- every frame after the thumb
    /// yields an image handle at the same tile: thumb, then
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
        let resolved: Vec<bool> = frames
            .iter()
            .map(|(thumb, full)| resolve_tier_image(thumb, full).is_some())
            .collect();
        assert_eq!(resolved, vec![false, true, true, true, true]);
    }

    /// Acceptance (VW-04): the placeholder is an opaque
    /// muted tile carrying the legacy 16px label; a failed
    /// thumb decode swaps to the danger-tinted dark red
    /// and "Failed to load", so failure never reads as a
    /// slightly darker loading tile.
    #[test]
    fn placeholder_style_labels_and_failed_tint() {
        assert_eq!(PLACEHOLDER_FONT_SIZE, 16.0, "legacy draw_placeholder size");

        let tokens = tokens();
        let loading = placeholder_style(tokens, false);
        assert_eq!(loading.label, "Loading...");
        assert_eq!(loading.background.a, 1.0, "loading tile is opaque");
        assert_eq!(loading.background.h, tokens.muted.h);
        assert_eq!(loading.background.s, tokens.muted.s);
        assert_eq!(loading.background.l, tokens.muted.l);
        assert_eq!(loading.foreground.l, tokens.muted_foreground.l);

        let failed = placeholder_style(tokens, true);
        assert_eq!(failed.label, "Failed to load");
        assert_eq!(failed.background.a, 1.0, "failed tile is opaque");
        assert_eq!(failed.foreground.l, tokens.danger_foreground.l);
        let failed_rgba = Rgba::from(failed.background);
        let loading_rgba = Rgba::from(loading.background);
        assert!(
            failed_rgba.r > failed_rgba.g && failed_rgba.r > failed_rgba.b,
            "failed tile is red-tinted: {failed_rgba:?}"
        );
        assert!(
            (failed_rgba.r - loading_rgba.r).abs() > 0.04,
            "failure changes the tile tone: {failed_rgba:?} vs {loading_rgba:?}"
        );
        assert!(
            FAILED_TILE_TINT > 0.0 && FAILED_TILE_TINT < 0.5,
            "a tint, not a saturated danger fill"
        );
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
        assert!(Arc::ptr_eq(&placement.image, layers[0].image()));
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

    /// A rotated patch places at its AABB, not at its
    /// quad (#306): the patch pixels outside the quad are
    /// transparent (ui/src/loaded.rs InpaintLayer), so the
    /// rect clips the layer to the quad while painting and
    /// the placement carries no quad geometry of its own.
    #[test]
    fn inpaint_placements_place_a_rotated_layer_at_its_aabb() {
        let tile = rect(10.0, 20.0, 250.0, 500.0);
        let rotated = Quad {
            points: [
                [300.0, 500.0],
                [500.0, 300.0],
                [300.0, 100.0],
                [100.0, 300.0],
            ],
        };
        let layers = vec![layer([100.0, 100.0, 400.0, 400.0], Some(rotated), 42)];
        let placements = inpaint_placements(tile, 1000.0, &layers);
        assert_eq!(placements.len(), 1);
        assert_eq!(
            placements[0].bounds,
            rect(35.0, 45.0, 100.0, 100.0),
            "the diamond patch paints its scaled AABB"
        );
        assert!(Arc::ptr_eq(&placements[0].image, layers[0].image()));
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
            placement_mask(
                rect(10.0, 610.0, 50.0, 50.0),
                tile,
                rect(0.0, 0.0, 200.0, 900.0)
            ),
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
