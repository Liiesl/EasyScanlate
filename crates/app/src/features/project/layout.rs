//! Pure three-pane Dock arrangement for the project editor
//! (issue #120, ADR-0001 D4, plan sections 2.6 and 4.2).
//!
//! The legacy Iced editor used three nested pane_grid splits
//! with launch ratios in ui/src/layout.rs:
//!
//! - EDITOR_LEFT_DEFAULT_RATIO 0.30 - the left column
//!   (Translation/Results over Layers) vs everything right of it;
//! - RESULTS_TOP_RATIO 0.70 - Results vs Layers inside the
//!   left column;
//! - MAIN_AREA_DEFAULT_RATIO 0.55 - the page viewer (main area)
//!   vs Styling inside the right side.
//!
//! D4 replaces the fixed splits with gpui-component dock,
//! but the default arrangement keeps those shares. The Dock
//! layout is therefore three columns: a left column stacking
//! Results over Layers, the Viewer in the middle, and Styling
//! on the right. Slot sizes in a DockLayout are pixels along
//! the split axis, so the shares are resolved to pixels against
//! the Dock's available space in the constructed window (the
//! viewport minus the editor chrome: the rail lane on the left
//! and the actions row on top, ED-01; the reference window for
//! the acceptance ratios is 1024x600); the Dock then rescales
//! slots proportionally on window resize and writes resolved
//! pixels into the serialized state.
//!
//! This module is pure arrangement math plus the DockLayout
//! builder fed with already-created panel handles. It owns no
//! entities and no panel identity - the panels and their stable
//! persisted names live in editor_view.rs.

use std::sync::Arc;

use gpui_kit::component::dock::{BasePanelView, DockLayout};
use gpui_kit::{App, Pixels, px};

/// Legacy left-column share (EDITOR_LEFT_DEFAULT_RATIO):
/// Results/Layers column vs the rest of the editor width.
pub(crate) const EDITOR_LEFT_RATIO: f32 = 0.30;

/// Legacy Results share inside the left column
/// (RESULTS_TOP_RATIO): Results over Layers.
pub(crate) const RESULTS_TOP_RATIO: f32 = 0.70;

/// Legacy viewer share inside the right side
/// (MAIN_AREA_DEFAULT_RATIO): Viewer vs Styling.
pub(crate) const MAIN_AREA_RATIO: f32 = 0.55;

/// Reference window width the default ratios are checked at
/// (issue #120 acceptance: 1024x600).
pub(crate) const REFERENCE_WIDTH: f32 = 1024.0;

/// Reference window height the default ratios are checked at.
pub(crate) const REFERENCE_HEIGHT: f32 = 600.0;

/// The default pixel sizes of every Dock slot after applying
/// the legacy ratios to one viewport. The unconstrained slots
/// (Layers height, Styling width) are written out too so tests
/// and callers can reason about the full arrangement; the
/// builder only pins the constrained ones and lets the Dock
/// fill the rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DefaultLayoutSizes {
    /// Left column width (EDITOR_LEFT_RATIO of the width).
    pub(crate) left_width: f32,
    /// Results height inside the left column
    /// (RESULTS_TOP_RATIO of the height).
    pub(crate) results_height: f32,
    /// Styling width (the remainder of the right side).
    pub(crate) styling_width: f32,
    /// Viewer width (MAIN_AREA_RATIO of the right side).
    pub(crate) viewer_width: f32,
    /// Layers height (the remainder of the left column).
    pub(crate) layers_height: f32,
}

impl DefaultLayoutSizes {
    /// Resolve the legacy ratios against width x height.
    /// A non-positive viewport (a DockArea that has never been
    /// laid out) falls back to the 1024x600 reference so the
    /// first installed layout is still the default arrangement.
    pub(crate) fn at(width: f32, height: f32) -> Self {
        let width = if width > 0.0 { width } else { REFERENCE_WIDTH };
        let height = if height > 0.0 {
            height
        } else {
            REFERENCE_HEIGHT
        };
        let left_width = width * EDITOR_LEFT_RATIO;
        let right_width = width - left_width;
        let viewer_width = right_width * MAIN_AREA_RATIO;
        let results_height = height * RESULTS_TOP_RATIO;
        Self {
            left_width,
            results_height,
            viewer_width,
            styling_width: right_width - viewer_width,
            layers_height: height - results_height,
        }
    }

    /// The acceptance-reference arrangement at 1024x600.
    /// Test-only.
    #[cfg(test)]
    pub(crate) fn at_reference() -> Self {
        Self::at(REFERENCE_WIDTH, REFERENCE_HEIGHT)
    }

    /// Left column slot size in pixels.
    pub(crate) fn left_px(self) -> Pixels {
        px(self.left_width)
    }

    /// Results slot height in pixels.
    pub(crate) fn results_px(self) -> Pixels {
        px(self.results_height)
    }

    /// Viewer slot width in pixels.
    pub(crate) fn viewer_px(self) -> Pixels {
        px(self.viewer_width)
    }
}

/// Build the default three-pane DockLayout from panel handles
/// the caller already created (wrapped with panel_handle so
/// the component skin recovers their presentation).
///
/// Columns, left to right: the left column (Results over
/// Layers, pinned to the left share and the Results share),
/// the Viewer (pinned to its share of the right side), and
/// Styling (unconstrained, filling what remains). Every panel
/// sits alone in its own tab group, so each can be dragged,
/// re-docked, zoomed or closed independently from the first
/// frame.
pub(crate) fn default_layout(
    results: Arc<dyn BasePanelView>,
    layers: Arc<dyn BasePanelView>,
    viewer: Arc<dyn BasePanelView>,
    styling: Arc<dyn BasePanelView>,
    sizes: DefaultLayoutSizes,
    cx: &App,
) -> DockLayout {
    DockLayout::h_split()
        .child(
            DockLayout::v_split()
                .child(
                    DockLayout::tabs().panel_view(results, cx),
                    Some(sizes.results_px()),
                )
                .child(DockLayout::tabs().panel_view(layers, cx), None),
            Some(sizes.left_px()),
        )
        .child(
            DockLayout::tabs().panel_view(viewer, cx),
            Some(sizes.viewer_px()),
        )
        .child(DockLayout::tabs().panel_view(styling, cx), None)
}

#[cfg(test)]
mod tests {
    use super::{
        DefaultLayoutSizes, EDITOR_LEFT_RATIO, MAIN_AREA_RATIO, REFERENCE_HEIGHT, REFERENCE_WIDTH,
        RESULTS_TOP_RATIO,
    };

    fn close(actual: f32, expected: f32, label: &str) {
        assert!(
            (actual - expected).abs() < 0.01,
            "{label}: expected {expected}, got {actual}"
        );
    }

    /// The default arrangement reproduces the legacy launch
    /// ratios at the 1024x600 acceptance size (issue #120):
    /// left column 30% of the width, Results 70% of the left
    /// column height, Viewer 55% of the right side (38.5% of
    /// the total width), Styling the remainder.
    #[test]
    fn default_sizes_match_legacy_ratios_at_reference() {
        let sizes = DefaultLayoutSizes::at_reference();
        close(
            sizes.left_width,
            REFERENCE_WIDTH * EDITOR_LEFT_RATIO,
            "left",
        );
        close(sizes.left_width, 307.2, "left px");
        close(
            sizes.results_height,
            REFERENCE_HEIGHT * RESULTS_TOP_RATIO,
            "results",
        );
        close(sizes.results_height, 420.0, "results px");
        close(sizes.layers_height, 180.0, "layers px");
        let right = REFERENCE_WIDTH - sizes.left_width;
        close(sizes.viewer_width, right * MAIN_AREA_RATIO, "viewer");
        close(sizes.viewer_width, 394.24, "viewer px");
        close(sizes.styling_width, 322.56, "styling px");
        close(
            sizes.left_width + sizes.viewer_width + sizes.styling_width,
            REFERENCE_WIDTH,
            "widths sum to the window",
        );
        close(
            sizes.results_height + sizes.layers_height,
            REFERENCE_HEIGHT,
            "heights sum to the window",
        );
    }

    /// Ratios scale with the viewport instead of staying pinned
    /// to reference pixels, and a degenerate viewport falls
    /// back to the reference arrangement rather than zero-size
    /// slots.
    #[test]
    fn sizes_scale_with_viewport_and_fall_back_at_zero() {
        let doubled = DefaultLayoutSizes::at(2048.0, 1200.0);
        close(doubled.left_width, 614.4, "scaled left");
        close(doubled.results_height, 840.0, "scaled results");
        close(doubled.viewer_width, 788.48, "scaled viewer");
        close(doubled.styling_width, 645.12, "scaled styling");

        let fallback = DefaultLayoutSizes::at(0.0, 0.0);
        assert_eq!(fallback, DefaultLayoutSizes::at_reference());
        let negative = DefaultLayoutSizes::at(-10.0, -1.0);
        assert_eq!(negative, fallback);
    }
}
