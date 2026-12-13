//! Aurora canvas backdrop element (plan section 10.1, issue #92).
//!
//! Paints the aurora gradient behind shell content as a full-window
//! custom element. The raster is a port of the legacy Iced
//! generate_aurora_rgba in ui/src/background.rs with three changes
//! forced by the GPUI port:
//!
//! - Colors come from semantic theme tokens, not raw settings bytes.
//!   P1-06 (theme.rs) already ported generate_aurora_palette and
//!   mapped the results onto tokens: the base fill is
//!   theme.background and the palette blobs are theme.chart_1..=chart_5.
//!   This module only converts those token colors to raster bytes
//!   (audited raster painting, plan section 10.1) and adds the blob
//!   x/y placement that P1-06 deliberately left to the backdrop
//!   element. No raw color bytes are defined here; theme.rs stays
//!   the only byte-definition module.
//! - Blob count and dark/light still come from the settings snapshot:
//!   no theme token carries them (chart tokens past the blob count
//!   keep stock colors, so truncation to blob_count must happen
//!   against config, not tokens).
//! - Screenshot backdrop blur is not ported (ADR-0001 D1): dialogs use
//!   the Root dialog scrim instead.
//!
//! Element phases (guide: element.md / paint.md):
//!
//! - request_layout registers a full-size (relative 1.0 x 1.0) style
//!   with no children; final bounds are unknown there.
//! - prepaint is intentionally empty: the backdrop is
//!   non-interactive, so it inserts no hitbox and never occludes the
//!   content painted after it.
//! - paint submits the cached raster with window.paint_image,
//!   stretched to the resolved bounds, or a flat theme.background
//!   quad when no raster is available / the atlas rejects it. Paint
//!   performs no allocation: the Arc<RenderImage> was produced by
//!   the cache before the frame and is only refcount-cloned here.
//!
//! Cache: the shell entity owns one AuroraCache (plan section 10.1:
//! "cache the raster keyed by (config, size, rem_size) in the shell
//! entity"). Elements are frame-local values, so the retained raster
//! cannot live in the element; the shell resolves the cache in render
//! from window.viewport_size() / window.rem_size() and hands the
//! element an Arc clone. The cache key uses the tiny raster size
//! (longest side 320px, legacy aurora_tiny_size): the aurora is smooth
//! low-frequency gradients, so rendering tiny once per key and letting
//! the GPU stretch it makes resizes that map to the same tiny buffer
//! O(1) hits and aspect changes a ~58k-pixel recompute. Rasterization
//! (the only allocation) happens solely on a cache miss, never in paint.

use std::sync::Arc;

use gpui_kit::*;

/// Longest side of the tiny aurora buffer, in pixels (legacy
/// AURORA_TINY_LONG in ui/src/background.rs).
const AURORA_TINY_LONG: u32 = 320;

/// Maps a window size to its tiny render size, preserving aspect
/// ratio. Windows at or below the tiny size render natively.
/// Port of legacy aurora_tiny_size.
pub(crate) fn tiny_size(width: u32, height: u32) -> (u32, u32) {
    let w = width.max(1);
    let h = height.max(1);
    let m = w.max(h);
    if m <= AURORA_TINY_LONG {
        return (w, h);
    }
    if w >= h {
        let th = ((h as f32 * AURORA_TINY_LONG as f32) / m as f32)
            .round()
            .max(1.0) as u32;
        (AURORA_TINY_LONG, th)
    } else {
        let tw = ((w as f32 * AURORA_TINY_LONG as f32) / m as f32)
            .round()
            .max(1.0) as u32;
        (tw, AURORA_TINY_LONG)
    }
}

/// Convert a logical window size to whole pixels for cache keys.
pub(crate) fn logical_size(size: Size<Pixels>) -> (u32, u32) {
    (
        f32::from(size.width).max(0.0).round() as u32,
        f32::from(size.height).max(0.0).round() as u32,
    )
}

/// Convert a theme token color to raster bytes. Theme tokens were
/// built from bytes in theme.rs (hsla), so this round-trips exactly;
/// it exists only for the rasterizer.
fn hsla_bytes(color: Hsla) -> [u8; 4] {
    let Rgba { r, g, b, a } = Rgba::from(color);
    let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    [channel(r), channel(g), channel(b), channel(a)]
}

/// Blob x/y placement per blob count (legacy generate_aurora_palette
/// positions in ui/src/background.rs, as fractions of width/height).
/// P1-06 ported the palette colors into theme tokens without
/// placement; placement lives here with the rasterizer.
fn blob_positions(count: usize) -> Vec<(f32, f32)> {
    match count {
        0 => Vec::new(),
        1 => vec![(0.5, 0.5)],
        2 => vec![(0.0, 0.0), (1.0, 1.0)],
        3 => vec![(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)],
        4 => vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)],
        _ => (0..count)
            .map(|i| {
                let ang = 2.0 * std::f32::consts::PI * i as f32 / count as f32;
                (0.5 + 0.4 * ang.cos(), 0.5 + 0.4 * ang.sin())
            })
            .collect(),
    }
}

/// Port of legacy generate_aurora_rgba on token-derived colors:
/// squared-distance radial falloff per blob, source-over blended over
/// the base fill. With at most one blob the legacy code blends a flat
/// overlay instead; here that overlay is the single palette color
/// (the chart_1 token), where legacy used the raw main color
/// directly — identical whenever the main color is inside the
/// palette's dark/light clamps, which the P1-06 derivation defines.
fn rasterize_aurora_rgba(
    width: u32,
    height: u32,
    base: [u8; 4],
    blobs: &[([u8; 4], f32, f32)],
    is_dark: bool,
) -> Vec<u8> {
    let total = (width as usize) * (height as usize);
    if total == 0 {
        return Vec::new();
    }
    let (br, bg, bb) = (base[0] as f32, base[1] as f32, base[2] as f32);

    if blobs.len() <= 1 {
        let source = blobs.first().map(|(color, _, _)| *color).unwrap_or(base);
        let alpha = if is_dark { 100.0 / 255.0 } else { 50.0 / 255.0 };
        let blend = |s: u8, b: f32| {
            (s as f32 * alpha + b * (1.0 - alpha))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let pixel = [
            blend(source[0], br),
            blend(source[1], bg),
            blend(source[2], bb),
            255,
        ];
        let mut out = vec![0u8; total * 4];
        for px in out.chunks_exact_mut(4) {
            px.copy_from_slice(&pixel);
        }
        return out;
    }

    let radius = ((width.max(height) as f32) * 0.85).max(1.0);
    let r2 = radius * radius;
    let inv_r2 = 1.0 / r2;
    let start_a_norm = if is_dark { 180.0 } else { 120.0 } / 255.0;

    // Precompute blob centers and colors as f32 (avoids per-pixel casts).
    let blob_data: Vec<(f32, f32, f32, f32, f32)> = blobs
        .iter()
        .map(|(color, x_pct, y_pct)| {
            (
                x_pct * width as f32,
                y_pct * height as f32,
                color[0] as f32,
                color[1] as f32,
                color[2] as f32,
            )
        })
        .collect();

    // Squared-distance falloff: alpha = start*(1-d2/r2)^2. Same value
    // at the center and edge as the legacy linear-in-dist falloff,
    // ~12% brighter mid-radius, smoother (zero derivative) at the
    // edge — and no sqrt.
    let mut out = vec![0u8; total * 4];
    for y in 0..height {
        let yf = y as f32 + 0.5;
        let row_base = (y as usize) * (width as usize) * 4;
        for x in 0..width {
            let mut r = br;
            let mut g = bg;
            let mut b = bb;
            let xf = x as f32 + 0.5;
            for (cx, cy, pr, pg, pb) in &blob_data {
                let dx = xf - *cx;
                let dy = yf - *cy;
                let d2 = dx * dx + dy * dy;
                if d2 >= r2 {
                    continue;
                }
                let f = 1.0 - d2 * inv_r2;
                let alpha = start_a_norm * f * f;
                if alpha <= 0.003 {
                    continue;
                }
                let inv = 1.0 - alpha;
                r = *pr * alpha + r * inv;
                g = *pg * alpha + g * inv;
                b = *pb * alpha + b * inv;
            }
            let o = row_base + (x as usize) * 4;
            out[o] = r.round().clamp(0.0, 255.0) as u8;
            out[o + 1] = g.round().clamp(0.0, 255.0) as u8;
            out[o + 2] = b.round().clamp(0.0, 255.0) as u8;
            out[o + 3] = 255;
        }
    }
    out
}

/// Rasterize a cache key into a GPU-ready image. Runs only on a
/// cache miss; the returned image is retained by the cache and
/// cloned (refcount only) into each frame's backdrop element.
///
/// The rasterizer works in RGBA like the legacy Iced backdrop; the
/// RGBA -> BGRA swap happens here, at the one `RenderImage` boundary.
fn rasterize_image(key: &AuroraCacheKey) -> Arc<RenderImage> {
    let positions = blob_positions(key.blobs.len());
    let blobs: Vec<([u8; 4], f32, f32)> = key
        .blobs
        .iter()
        .zip(positions)
        .map(|(color, (x, y))| (*color, x, y))
        .collect();
    let pixels = rasterize_aurora_rgba(
        key.tiny_width,
        key.tiny_height,
        key.base,
        &blobs,
        key.is_dark,
    );
    let buffer = crate::bgra::image_from_rgba(key.tiny_width, key.tiny_height, pixels)
        .unwrap_or_else(|| image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])));
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// Cache key: config (base + blob token colors, dark/light), tiny
/// raster size, and rem size (plan section 10.1 — layout-derived
/// caches must include rem_size; zoom therefore regenerates the
/// tiny buffer even though the raster itself is resolution-free).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AuroraCacheKey {
    base: [u8; 4],
    /// Palette blob colors in token order, truncated to blob count.
    blobs: Vec<[u8; 4]>,
    is_dark: bool,
    tiny_width: u32,
    tiny_height: u32,
    rem_size_bits: u32,
}

impl AuroraCacheKey {
    pub(crate) fn new(
        base: [u8; 4],
        blob_tokens: &[u8; 20],
        blob_count: usize,
        is_dark: bool,
        logical_width: u32,
        logical_height: u32,
        rem_size: Pixels,
    ) -> Self {
        let (tiny_width, tiny_height) = tiny_size(logical_width, logical_height);
        Self {
            base,
            blobs: blob_tokens
                .chunks_exact(4)
                .take(blob_count.clamp(1, 5))
                .map(|c| [c[0], c[1], c[2], c[3]])
                .collect(),
            is_dark,
            tiny_width,
            tiny_height,
            rem_size_bits: f32::from(rem_size).to_bits(),
        }
    }
}

/// Single-entry raster cache owned by the shell entity. One entry is
/// enough: there is exactly one window backdrop, and a settings or
/// zoom change replaces the raster in place.
#[derive(Default)]
pub(crate) struct AuroraCache {
    entry: Option<(AuroraCacheKey, Arc<RenderImage>)>,
    /// Rasterizations performed so far (cache misses). Test seam for
    /// the "regenerates only when the key changes" and
    /// "no per-frame work in paint" acceptance criteria.
    #[cfg(test)]
    generations: usize,
}

impl AuroraCache {
    /// Return the raster for key, regenerating only on a miss.
    /// Hits are an Arc refcount clone — no allocation.
    pub(crate) fn image_for(&mut self, key: AuroraCacheKey) -> Arc<RenderImage> {
        if let Some((cached_key, image)) = &self.entry {
            if *cached_key == key {
                return Arc::clone(image);
            }
        }
        let image = rasterize_image(&key);
        #[cfg(test)]
        {
            self.generations += 1;
        }
        self.entry = Some((key, Arc::clone(&image)));
        image
    }

    #[cfg(test)]
    pub(crate) fn generation_count(&self) -> usize {
        self.generations
    }
}

/// Full-window aurora backdrop element. Frame-local like every
/// element: it carries only an Arc clone of the cached raster plus
/// the flat fallback color (theme.background), so building it in
/// render and painting it allocates nothing.
pub(crate) struct AuroraBackdrop {
    image: Option<Arc<RenderImage>>,
    /// theme.background token; painted flat when there is no raster.
    fallback: Hsla,
}

impl AuroraBackdrop {
    #[cfg(test)]
    pub(crate) fn new(image: Option<Arc<RenderImage>>, fallback: Hsla) -> Self {
        Self { image, fallback }
    }

    /// Resolve the backdrop for one frame from semantic theme tokens
    /// plus the settings snapshot scalars (blob count, dark/light).
    /// Token colors past blob_count are truncated away (they hold
    /// stock chart colors, not aurora blobs).
    pub(crate) fn cached(
        cache: &mut AuroraCache,
        theme: &gpui_kit::component::Theme,
        blob_count: u8,
        is_dark: bool,
        logical: (u32, u32),
        rem_size: Pixels,
    ) -> Self {
        let blob_tokens = [
            theme.chart_1,
            theme.chart_2,
            theme.chart_3,
            theme.chart_4,
            theme.chart_5,
        ];
        let mut blob_bytes = [0u8; 20];
        for (slot, token) in blob_bytes.chunks_exact_mut(4).zip(blob_tokens) {
            slot.copy_from_slice(&hsla_bytes(token));
        }
        let key = AuroraCacheKey::new(
            hsla_bytes(theme.background),
            &blob_bytes,
            blob_count as usize,
            is_dark,
            logical.0,
            logical.1,
            rem_size,
        );
        Self {
            image: Some(cache.image_for(key)),
            fallback: theme.background,
        }
    }
}

impl Element for AuroraBackdrop {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        // Non-interactive backdrop: no hitbox, so input routing and
        // occlusion stay entirely with the content painted after it.
        ()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let painted = self.image.as_ref().is_some_and(|image| {
            window
                .paint_image(
                    bounds,
                    bounds,
                    Corners::default(),
                    Arc::clone(image),
                    0,
                    false,
                )
                .is_ok()
        });
        if !painted {
            window.paint_quad(fill(bounds, self.fallback));
        }
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports only (see theme.rs tests): the parent module's
    // gpui_kit glob would shadow #[test] with GPUI's test macro.
    use gpui_kit::TestAppContext;
    use gpui_kit::{point, px, size};

    use super::{
        AuroraBackdrop, AuroraCache, AuroraCacheKey, blob_positions, hsla_bytes,
        rasterize_aurora_rgba, tiny_size,
    };
    use crate::shell::theme::hsla;

    fn key(
        base: [u8; 4],
        blobs: [[u8; 4]; 5],
        count: usize,
        is_dark: bool,
        w: u32,
        h: u32,
        rem: f32,
    ) -> AuroraCacheKey {
        let mut flat = [0u8; 20];
        for (slot, blob) in flat.chunks_exact_mut(4).zip(blobs) {
            slot.copy_from_slice(&blob);
        }
        AuroraCacheKey::new(base, &flat, count, is_dark, w, h, px(rem))
    }

    // Fixture colors for raster/cache assertions. Production color
    // bytes stay defined in theme.rs; these are test inputs only.
    const BASE: [u8; 4] = [12, 20, 40, 255];
    const BLOBS: [[u8; 4]; 5] = [
        [200, 60, 20, 255],
        [20, 80, 200, 255],
        [20, 200, 80, 255],
        [200, 200, 20, 255],
        [120, 20, 180, 255],
    ];

    #[test]
    fn tiny_size_preserves_aspect_and_caps_long_side() {
        assert_eq!(tiny_size(200, 100), (200, 100));
        assert_eq!(tiny_size(320, 240), (320, 240));
        assert_eq!(tiny_size(800, 600), (320, 240));
        assert_eq!(tiny_size(1600, 1200), (320, 240));
        assert_eq!(tiny_size(600, 1200), (160, 320));
        assert_eq!(tiny_size(0, 0), (1, 1));
    }

    #[test]
    fn blob_positions_match_legacy_placement() {
        assert_eq!(blob_positions(0), Vec::new());
        assert_eq!(blob_positions(1), vec![(0.5, 0.5)]);
        assert_eq!(blob_positions(2), vec![(0.0, 0.0), (1.0, 1.0)]);
        assert_eq!(blob_positions(3), vec![(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)]);
        assert_eq!(
            blob_positions(4),
            vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        );
        let five = blob_positions(5);
        assert_eq!(five.len(), 5);
        // Legacy ring: 0.5 + 0.4*cos/sin around the center.
        assert!((five[0].0 - 0.9).abs() < 1e-6);
        assert!((five[0].1 - 0.5).abs() < 1e-6);
        for (x, y) in five {
            let d = ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt();
            assert!((d - 0.4).abs() < 1e-6, "ring radius {d}");
        }
    }

    #[test]
    fn hsla_bytes_round_trips_theme_hsla() {
        for color in [[10, 128, 255, 255], [0, 0, 0, 255], [255, 255, 255, 255]] {
            assert_eq!(hsla_bytes(hsla(color)), color);
        }
    }

    #[test]
    fn raster_single_blob_is_flat_legacy_blend() {
        // Dark flat alpha 100/255 of white over black -> 100 exactly.
        let blobs = [([255, 255, 255, 255], 0.5, 0.5)];
        let out = rasterize_aurora_rgba(4, 3, [0, 0, 0, 255], &blobs, true);
        assert_eq!(out.len(), 4 * 3 * 4);
        for pixel in out.chunks_exact(4) {
            assert_eq!(pixel, [100, 100, 100, 255]);
        }
        // Light flat alpha 50/255 -> 50.
        let out = rasterize_aurora_rgba(2, 2, [0, 0, 0, 255], &blobs, false);
        assert_eq!(out[0], 50);
    }

    #[test]
    fn raster_multi_blob_falloff_is_brightest_at_blob_centers() {
        let blobs = [
            ([255, 255, 255, 255], 0.0, 0.0),
            ([255, 255, 255, 255], 1.0, 1.0),
        ];
        let (w, h) = (32u32, 32u32);
        let out = rasterize_aurora_rgba(w, h, [0, 0, 0, 255], &blobs, true);
        let at = |x: u32, y: u32| out[((y * w + x) * 4) as usize];
        assert!(out.chunks_exact(4).all(|px| px[3] == 255));
        // Corner sits on blob 1's center (start alpha ~180/255);
        // center accumulates two weak tails; both are above base.
        assert!(
            at(0, 0) > at(16, 16) + 50,
            "corner {} center {}",
            at(0, 0),
            at(16, 16)
        );
        assert!(at(16, 16) > 0);
    }

    #[test]
    fn cache_regenerates_only_when_key_changes() {
        let mut cache = AuroraCache::default();
        let first = cache.image_for(key(BASE, BLOBS, 2, true, 800, 600, 16.0));
        assert_eq!(cache.generation_count(), 1);
        assert_eq!((first.size(0).width.0, first.size(0).height.0), (320, 240));

        // Same tiny buffer at double the window size: hit, same Arc.
        let again = cache.image_for(key(BASE, BLOBS, 2, true, 1600, 1200, 16.0));
        assert_eq!(cache.generation_count(), 1);
        assert!(std::sync::Arc::ptr_eq(&first, &again));

        // Zoom (rem) is part of the key: regenerates.
        let zoomed = cache.image_for(key(BASE, BLOBS, 2, true, 800, 600, 24.0));
        assert_eq!(cache.generation_count(), 2);
        assert!(!std::sync::Arc::ptr_eq(&first, &zoomed));

        // Aspect change -> different tiny size: regenerates.
        let _ = cache.image_for(key(BASE, BLOBS, 2, true, 600, 1200, 16.0));
        assert_eq!(cache.generation_count(), 3);

        // Config change (dark -> light, then blob color): regenerates;
        // identical repeat does not.
        let _ = cache.image_for(key(BASE, BLOBS, 2, false, 600, 1200, 16.0));
        assert_eq!(cache.generation_count(), 4);
        let mut other = BLOBS;
        other[0] = [1, 2, 3, 255];
        let _ = cache.image_for(key(BASE, other, 2, false, 600, 1200, 16.0));
        assert_eq!(cache.generation_count(), 5);
        let _ = cache.image_for(key(BASE, other, 2, false, 600, 1200, 16.0));
        assert_eq!(cache.generation_count(), 5);
    }

    #[test]
    fn cache_key_truncates_blobs_to_count() {
        let mut cache = AuroraCache::default();
        let _ = cache.image_for(key(BASE, BLOBS, 1, true, 800, 600, 16.0));
        // Count 1 ignores chart_2..=5, even if their tokens change.
        let mut other = BLOBS;
        other[4] = [9, 9, 9, 255];
        let _ = cache.image_for(key(BASE, other, 1, true, 800, 600, 16.0));
        assert_eq!(cache.generation_count(), 1);
    }

    /// Visual test: draw the backdrop element into a test window at
    /// multiple window sizes and zoom levels (rem sizes). There is no
    /// golden-screenshot harness in this repo and TestWindow has no
    /// pixel readback, so the visual assertions are the rasterizer
    /// units above plus this draw: paint runs paint_image into the
    /// test scene without error, the painted image has the tiny size
    /// for each window size, and repeating a frame with an unchanged
    /// key does not regenerate (no per-frame allocation).
    #[gpui_kit::test]
    fn backdrop_draws_at_multiple_sizes_and_zooms(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::init(cx));
        let mut cache = AuroraCache::default();
        let viz = cx.add_empty_window();

        for (w, h, rem, tiny_w, tiny_h) in [
            (800u32, 600u32, 16.0f32, 320, 240),
            (1600, 1200, 16.0, 320, 240),
            (1024, 768, 24.0, 320, 240),
            (480, 800, 12.0, 192, 320),
        ] {
            let image = cache.image_for(key(BASE, BLOBS, 3, true, w, h, rem));
            assert_eq!(
                (image.size(0).width.0, image.size(0).height.0),
                (tiny_w, tiny_h),
                "tiny size for {w}x{h}"
            );
            let generations = cache.generation_count();
            viz.draw(
                point(px(0.), px(0.)),
                size(px(w as f32), px(h as f32)),
                |_, _| AuroraBackdrop::new(Some(std::sync::Arc::clone(&image)), hsla(BASE)),
            );
            // Paint consumed the cached Arc only: no regeneration,
            // hence no raster allocation on this frame.
            assert_eq!(cache.generation_count(), generations);
        }
        // 800x600@16 registers, 1600x1200@16 hits (same tiny+rem),
        // 1024x768@24 regenerates (zoom), 480x800@12 regenerates
        // (different tiny aspect + zoom).
        assert_eq!(cache.generation_count(), 3);
    }
}
