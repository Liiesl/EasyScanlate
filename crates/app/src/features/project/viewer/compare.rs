//! Compare mode layout, variants, and pane painting
//! (issue #144, plan 7.1/7.3): the GPUI port of the
//! legacy main-area Compare mode
//! (ui/src/main_area/view.rs + mode.rs + tiles.rs).
//!
//! Legacy semantics kept exactly:
//!
//! - View is one full-width pane; Compare is two panes
//!   side by side in a row with the legacy 2px spacing
//!   (view.rs row spacing), each pane half the width
//!   (minus the gap).
//! - The left (original) pane is a pure raster: no
//!   inpaint layers, no overlay (translated) text, no
//!   scrollbar, no overlay buttons (tiles.rs strips
//!   overlays and inpaint for the original pane; view.rs
//!   sets show_inpaint/show_overlay_text/show_scrollbar
//!   false on the left TileView).
//! - The right (current) pane paints the editor's
//!   current layer toggles: inpaint when
//!   show_inpaint_layer is on, translated overlay text
//!   when show_overlay_text is on, and it owns the one
//!   scrollbar (the left pane had none).
//! - A persistent manual mode forces View (legacy
//!   effective_mode in view.rs) and replaces the mode
//!   pill with the manual banner (the banner itself is
//!   the marquee issue, #143; this module only decides
//!   the effective mode and the pill hides its tabs,
//!   see mode_pill.rs).
//!
//! Synchronized scroll is structural, not a second
//! offset to keep in step: both panes are laid out from
//! the same page list at the same pane width, so their
//! content heights are identical, and the element
//! resolves the one retained ViewerState centre anchor
//! (#137) against that shared geometry. Both panes
//! therefore always sit at the same offset, through
//! resize and zoom (the anchor restoration in state.rs
//! is what survives the View-to-Compare width halving,
//! exactly as the legacy normalized-anchor publish
//! did). pane_scroll_offset is that shared resolution
//! named once, so the sync contract is testable apart
//! from the element.
//!
//! Painting consumes the layers paint_pages (#139)
//! already paints per tile -- resolved tier image plus
//! inpaint patches -- filtered per pane by PaneLayers.
//! Transformed overlay text is sibling #140:
//! show_translated_overlay is carried on every pane from
//! here so the text layer can consume it per pane
//! without revisiting the compare split; no text
//! shaping lives in this module.
//!
//! Variant toggles are a fresh value per render on the
//! element (like the page snapshot): prepaint derives
//! each pane's layers from the current CompareConfig
//! every frame and paint filters the snapshot's inpaint
//! handles through them, so flipping a toggle repaints
//! the next frame with no stale cached layer set.

use std::sync::Arc;

use gpui_kit::{Bounds, Hsla, Pixels, RenderImage, Window, point, px, size};

use super::super::commands::EditorViewMode;
use super::super::page_cache::PageInpaintLayer;
use super::paint_pages;
use super::scroll;

/// Gap between the two Compare panes, in px: the legacy
/// row spacing in view.rs (2, unscaled).
pub(crate) const COMPARE_PANE_GAP: f32 = 2.0;

/// Which side of the split a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneKind {
    /// Left pane in Compare: the page raster only.
    Original,
    /// The full-width pane in View, the right pane in
    /// Compare: page raster plus the current toggles.
    Current,
}

/// The painted layers one pane carries. The original
/// pane strips every layer; the current pane follows
/// the editor toggles. show_translated_overlay is the
/// overlay-text flag the #140 text layer consumes; it is
/// read here at the paint seam so the split stays the
/// single place that decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaneLayers {
    /// Translated overlay text over the page (#140 seam).
    pub(crate) show_translated_overlay: bool,
    /// Applied inpaint patches over the page (#139).
    pub(crate) show_inpaint: bool,
    /// The pane scrollbar (legacy: right pane only).
    pub(crate) show_scrollbar: bool,
}

/// One pane of the effective layout: its kind, its
/// layers, and its window-space bounds (the paint mask
/// and tile column for everything painted into it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaneLayout {
    pub(crate) kind: PaneKind,
    pub(crate) layers: PaneLayers,
    pub(crate) bounds: Bounds<Pixels>,
}

/// The compare-relevant editor state for one frame: the
/// stored presentation mode, the two layer toggles, and
/// whether a manual mode is active. A fresh value per
/// render (built by the hosting panel from the editor,
/// forwarded through ViewerPanel), never retained
/// layout state -- the retained scroll anchor stays in
/// ViewerState (#137).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompareConfig {
    /// Stored mode (legacy view_mode).
    pub mode: EditorViewMode,
    /// Translated overlay text toggle (right/current
    /// pane; the original pane never shows it).
    pub show_overlay_text: bool,
    /// Applied-inpaint toggle (right/current pane; the
    /// original pane never shows it).
    pub show_inpaint_layer: bool,
    /// A persistent manual mode forces View.
    pub manual_active: bool,
}

impl Default for CompareConfig {
    /// Legacy/editor defaults: View, both layers shown,
    /// no manual mode (the ProjectEditor field defaults).
    fn default() -> Self {
        Self {
            mode: EditorViewMode::View,
            show_overlay_text: true,
            show_inpaint_layer: true,
            manual_active: false,
        }
    }
}

impl CompareConfig {
    /// The mode this frame actually lays out: manual
    /// modes force View (legacy effective_mode), whatever
    /// the stored mode is -- exiting manual restores the
    /// stored mode, which this never overwrites.
    pub(crate) fn effective_mode(self) -> EditorViewMode {
        if self.manual_active {
            EditorViewMode::View
        } else {
            self.mode
        }
    }

    /// Layers for one pane kind under this config: the
    /// original pane is a pure raster (legacy tiles.rs
    /// original stripping), the current pane follows
    /// the editor toggles and owns the scrollbar.
    pub(crate) fn layers_for(self, kind: PaneKind) -> PaneLayers {
        match kind {
            PaneKind::Original => PaneLayers {
                show_translated_overlay: false,
                show_inpaint: false,
                show_scrollbar: false,
            },
            PaneKind::Current => PaneLayers {
                show_translated_overlay: self.show_overlay_text,
                show_inpaint: self.show_inpaint_layer,
                show_scrollbar: true,
            },
        }
    }

    /// The effective panes for a viewport: one pane in
    /// View, original|current side by side in Compare,
    /// each with its layers. Pane bounds are the element
    /// bounds split by the legacy 2px gap.
    pub(crate) fn panes(self, viewport: Bounds<Pixels>) -> Vec<PaneLayout> {
        split_viewport(viewport, self.effective_mode())
            .into_iter()
            .map(|(kind, bounds)| PaneLayout {
                kind,
                layers: self.layers_for(kind),
                bounds,
            })
            .collect()
    }
}

/// Split a viewport into pane bounds: the whole
/// viewport in View; in Compare, two equal halves
/// separated by COMPARE_PANE_GAP (the right pane takes
/// the odd remainder pixel so the parts sum exactly to
/// the viewport). Degenerate widths (at most the gap)
/// yield zero-width panes at the edges, which paint
/// nothing instead of going negative.
pub(crate) fn split_viewport(
    viewport: Bounds<Pixels>,
    mode: EditorViewMode,
) -> Vec<(PaneKind, Bounds<Pixels>)> {
    match mode {
        EditorViewMode::View => vec![(PaneKind::Current, viewport)],
        EditorViewMode::Compare => {
            let available = (f32::from(viewport.size.width) - COMPARE_PANE_GAP).max(0.0);
            let left_width = available / 2.0;
            let right_width = available - left_width;
            vec![
                (
                    PaneKind::Original,
                    Bounds {
                        origin: viewport.origin,
                        size: size(px(left_width), viewport.size.height),
                    },
                ),
                (
                    PaneKind::Current,
                    Bounds {
                        origin: point(
                            viewport.origin.x + px(left_width) + px(COMPARE_PANE_GAP),
                            viewport.origin.y,
                        ),
                        size: size(px(right_width), viewport.size.height),
                    },
                ),
            ]
        }
    }
}

/// The inpaint layers a pane actually paints: all of
/// the page's layers on a pane whose toggle is on, none
/// otherwise. The pure form of the paint filter, so a
/// toggle change is a same-frame filter decision over
/// the fresh snapshot, never a cached layer set.
pub(crate) fn active_inpaint_layers<'a>(
    layers: PaneLayers,
    all: &'a [PageInpaintLayer],
) -> &'a [PageInpaintLayer] {
    if layers.show_inpaint { all } else { &[] }
}

/// The shared scroll offset both panes sit at: the
/// retained centre anchor resolved against one pane's
/// geometry. Both panes have identical geometry (same
/// pages, same pane width), so resolving the anchor
/// for either pane yields this same offset -- the
/// synchronization contract, and the reason a pane
/// width change (View-to-Compare, resize, zoom) keeps
/// the same row centred in both panes at once.
pub(crate) fn pane_scroll_offset(
    anchor: f32,
    content_height: Pixels,
    viewport_height: Pixels,
) -> Pixels {
    scroll::offset_from_normalized_anchor(anchor, content_height, viewport_height)
}

/// Paint one tile into one pane: the #139 tier image
/// (or placeholder) at the tile rect under the pane
/// mask, then the pane's active inpaint layers. The
/// pane bounds are the content mask, so a patch on a
/// tile straddling the pane edge clips at the pane, not
/// at the far pane or the neighbouring page.
///
/// The translated-overlay flag is consumed at this seam
/// for the #140 text layer: when it lands, overlay text
/// paints here between the tier image/inpaint and the
/// pane edge, gated on layers.show_translated_overlay
/// (false on the original pane, the editor toggle on
/// the current pane). No text is shaped in this module.
pub(crate) fn paint_pane_tile(
    window: &mut Window,
    pane_bounds: Bounds<Pixels>,
    tile_bounds: Bounds<Pixels>,
    source_width: f32,
    thumb: &Option<Arc<RenderImage>>,
    full: &Option<Arc<RenderImage>>,
    thumb_failed: bool,
    inpaint_layers: &[PageInpaintLayer],
    layers: PaneLayers,
    muted_foreground: Hsla,
) {
    // #140 seam: overlay text consumes
    // layers.show_translated_overlay here. Reading it
    // now keeps the per-pane decision in the one place
    // the text layer will paint from.
    let _translated_overlay = layers.show_translated_overlay;
    paint_pages::paint_tile(
        window,
        pane_bounds,
        tile_bounds,
        source_width,
        thumb,
        full,
        thumb_failed,
        active_inpaint_layers(layers, inpaint_layers),
        muted_foreground,
    );
}

#[cfg(test)]
mod tests {
    use super::{
        COMPARE_PANE_GAP, CompareConfig, PaneKind, PaneLayers, active_inpaint_layers,
        pane_scroll_offset, split_viewport,
    };
    use crate::features::project::commands::EditorViewMode;
    use crate::features::project::page_cache::PageInpaintLayer;
    use gpui_kit::{Bounds, Pixels, RenderImage, point, px, size};
    use std::sync::Arc;

    fn viewport(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn config(mode: EditorViewMode) -> CompareConfig {
        CompareConfig {
            mode,
            show_overlay_text: true,
            show_inpaint_layer: true,
            manual_active: false,
        }
    }

    fn layer() -> PageInpaintLayer {
        PageInpaintLayer::new(
            [0.0, 0.0, 4.0, 4.0],
            None,
            Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255])),
            )])),
            4,
            4,
        )
    }

    /// Acceptance: Compare matches the legacy layout --
    /// two equal panes with the 2px row spacing, original
    /// left, current right; View is the full viewport.
    #[test]
    fn split_matches_legacy_pane_layout() {
        let view = split_viewport(viewport(10.0, 20.0, 400.0, 300.0), EditorViewMode::View);
        assert_eq!(view, vec![(PaneKind::Current, viewport(10.0, 20.0, 400.0, 300.0))]);

        let compare =
            split_viewport(viewport(10.0, 20.0, 400.0, 300.0), EditorViewMode::Compare);
        assert_eq!(compare.len(), 2);
        assert_eq!(compare[0].0, PaneKind::Original);
        assert_eq!(compare[0].1, viewport(10.0, 20.0, 199.0, 300.0));
        assert_eq!(compare[1].0, PaneKind::Current);
        assert_eq!(compare[1].1, viewport(211.0, 20.0, 199.0, 300.0));
        let gap = f32::from(compare[1].1.origin.x)
            - (f32::from(compare[0].1.origin.x) + f32::from(compare[0].1.size.width));
        assert_eq!(gap, COMPARE_PANE_GAP);

        // Odd widths: the right pane takes the remainder
        // half-pixel so the split sums to the viewport.
        let odd = split_viewport(viewport(0.0, 0.0, 401.0, 100.0), EditorViewMode::Compare);
        let total = f32::from(odd[0].1.size.width) + f32::from(odd[1].1.size.width);
        assert_eq!(total, 401.0 - COMPARE_PANE_GAP);

        // Degenerate widths never go negative.
        let tiny = split_viewport(viewport(0.0, 0.0, 1.0, 100.0), EditorViewMode::Compare);
        assert!(tiny.iter().all(|(_, b)| f32::from(b.size.width) >= 0.0));
        assert!(tiny.iter().all(|(_, b)| f32::from(b.size.height) == 100.0));
    }

    /// Acceptance: variant layers match legacy -- the
    /// original pane strips overlay text and inpaint and
    /// has no scrollbar; the current pane follows the
    /// editor toggles and owns the scrollbar. Manual
    /// mode forces the single View pane.
    #[test]
    fn pane_layers_match_legacy_variants() {
        let panes = config(EditorViewMode::Compare).panes(viewport(0.0, 0.0, 402.0, 300.0));
        assert_eq!(panes.len(), 2);
        assert_eq!(
            panes[0].layers,
            PaneLayers {
                show_translated_overlay: false,
                show_inpaint: false,
                show_scrollbar: false,
            },
            "original pane is a pure raster"
        );
        assert_eq!(
            panes[1].layers,
            PaneLayers {
                show_translated_overlay: true,
                show_inpaint: true,
                show_scrollbar: true,
            },
            "current pane follows the toggles and owns the scrollbar"
        );

        // Toggles off: the current pane drops both
        // layers; the original pane is unchanged.
        let toggled = CompareConfig {
            show_overlay_text: false,
            show_inpaint_layer: false,
            ..config(EditorViewMode::Compare)
        };
        let panes = toggled.panes(viewport(0.0, 0.0, 402.0, 300.0));
        assert!(!panes[1].layers.show_translated_overlay);
        assert!(!panes[1].layers.show_inpaint);
        assert!(panes[1].layers.show_scrollbar, "scrollbar is not a layer toggle");

        // Manual forces View: one current pane over the
        // full viewport, stored mode untouched.
        let manual = CompareConfig {
            manual_active: true,
            ..config(EditorViewMode::Compare)
        };
        assert_eq!(manual.effective_mode(), EditorViewMode::View);
        let panes = manual.panes(viewport(0.0, 0.0, 402.0, 300.0));
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].kind, PaneKind::Current);
        assert_eq!(panes[0].bounds.size.width, px(402.0));
    }

    /// Acceptance: variant toggles filter the fresh
    /// snapshot's layers per pane -- original never,
    /// current only while its toggle is on -- so a
    /// toggle flip changes the next frame's paint set
    /// with no stale cache.
    #[test]
    fn inpaint_filter_follows_pane_and_toggle() {
        let all = vec![layer()];
        let original = config(EditorViewMode::Compare).layers_for(PaneKind::Original);
        assert!(active_inpaint_layers(original, &all).is_empty());

        let shown = config(EditorViewMode::Compare).layers_for(PaneKind::Current);
        assert_eq!(active_inpaint_layers(shown, &all).len(), 1);

        let hidden = CompareConfig {
            show_inpaint_layer: false,
            ..config(EditorViewMode::Compare)
        }
        .layers_for(PaneKind::Current);
        assert!(active_inpaint_layers(hidden, &all).is_empty());
    }

    /// Acceptance: scroll stays synchronized -- both
    /// panes share one geometry (same pages at the same
    /// pane width), so the shared centre anchor resolves
    /// to the same offset for either pane, and the same
    /// anchor survives a View-to-Compare halving (content
    /// 1200 to 600 at the same viewport keeps the row
    /// centred, the #137 contract the mode switch rides).
    #[test]
    fn shared_anchor_resolves_identically_for_both_panes() {
        // View geometry from #137: offset 400 of content
        // 1200 in a 200px viewport centres at 5/12.
        let anchor = 5.0 / 12.0;
        let view_offset = pane_scroll_offset(anchor, px(1200.0), px(200.0));
        // Compare halves every page height: content 600.
        // Both panes resolve the anchor against the same
        // halved geometry, so both land at offset 150.
        let left = pane_scroll_offset(anchor, px(600.0), px(200.0));
        let right = pane_scroll_offset(anchor, px(600.0), px(200.0));
        assert_eq!(left, right, "panes cannot drift apart");
        assert!((f32::from(left) - 150.0).abs() <= 0.01, "offset {left:?}");
        assert!((f32::from(view_offset) - 400.0).abs() <= 0.01);

        // Defaults are the editor defaults.
        assert_eq!(CompareConfig::default(), config(EditorViewMode::View));
    }
}