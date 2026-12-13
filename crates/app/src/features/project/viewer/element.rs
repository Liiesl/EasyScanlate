//! The custom viewer Element (issue #136, plan 7.2):
//! three GPUI phases over a fresh per-render snapshot.
//!
//! - request_layout registers a full-size style with no
//!   children (the element owns its viewport; there is no
//!   nested scroll region) and captures the scroll offset
//!   from the retained ViewerState into ViewerLayout,
//!   which flows to both later phases (element.md).
//! - prepaint is the first phase with resolved bounds, so
//!   it computes the content width (scrollbar gutter
//!   reserved), the stacked tile rects, and the visible
//!   range, and keeps only the visible tiles for painting.
//!   Before the
//!   range it resolves the scroll offset for this frame
//!   geometry through ViewerState (#137: centre-anchor
//!   preservation across resize/zoom, pending anchor and
//!   reveal requests, rem invalidation revision), so the
//!   tiles already use the corrected offset. It publishes
//!   that measurement (bounds, range, content height) into
//!   ViewerState and performs no business operation: it
//!   never touches the PageCache (the host panel forwards
//!   the published range from its observer path).
//! - paint delegates each visible tile to
//!   paint_pages::paint_tile (#139): the resolved tier
//!   image (full when ready, else thumb, in place at the
//!   same rect so the swap never blanks), an opaque
//!   placeholder tile with its legacy centered label
//!   before any tier lands, then inpaint patches in
//!   layer order clipped to tile intersect viewport;
//!   transformed overlay text (#140) paints atop each
//!   tile under the same mask (text.rs placements shaped
//!   in prepaint, cached in ViewerState); manual
//!   marquee rects (#143) paint next, then the scrollbar
//!   track and thumb quads follow (#137).
//!   Prepaint also inserts hitboxes for the viewport, the
//!   clipped visible tiles, and the scrollbar strip
//!   (#138), and paint registers the pointer listeners
//!   those hitboxes gate: pure input::resolve_hit decides
//!   the region, the input.rs state machine transitions
//!   it, and scrollbar drags drive the #137 scroll seams.
//!   The same paint pass registers a capture-phase wheel
//!   listener (#257): over the viewport it converts
//!   ScrollEvent line/pixel deltas through
//!   input::wheel_scroll_delta and scrolls the retained
//!   offset with ViewerState::scroll_by, so the wheel,
//!   the scrollbar drag, and reveal all share the one
//!   clamp/anchor seam and publish the same range.
//!   Manual marquee input (#143) routes tile presses to
//!   the manual drag machine while a manual mode snapshot
//!   is active: release converts once through marquee.rs
//!   and emits one ManualEvent; completed editor
//!   selections and the rubber band paint under the
//!   scrollbar.
//!   Entry regions resolve in prepaint through the
//!   #138 seam (resolve_entry_region) from the #140
//!   placements and feed the same resolver; handle
//!   hitboxes and painting join from the #141
//!   SelectedHit (selection.rs), and entry/handle
//!   presses route to the move/resize machine
//!   (interaction/move_resize.rs) instead of the
//!   pointer machine. The entry toolbar (#146) is a
//!   hosted overlay of real buttons (viewer/toolbar.rs)
//!   positioned from the published selected bounds;
//!   its painted hit region resolves ahead of entries
//!   here only for hover/context targeting.
//!
//! Geometry mirrors the legacy tile maths
//! (ui/src/main_area/viewer/layout.rs + scroll.rs):
//! tile height = content width * source height / source
//! width, stacked in order, and a tile is visible when
//! its span intersects the scrolled viewport with strict
//! inequalities (y + height > top && y < bottom). Pages
//! stack flush at x=0 with no inter-page gap; the only
//! reserved band is the 10px scrollbar gutter on the
//! trailing edge, matching the legacy content_width.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{EntryId, ImageId};
use gpui_kit::component::Theme;
use gpui_kit::{
    App, Bounds, CursorStyle, Element, ElementId, Entity, GlobalElementId, Hitbox, HitboxBehavior,
    Hsla, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, RenderImage, ScrollEvent, Style, Window, fill, point, px, relative, size,
};

use super::super::page_cache::{PageEntry, PageInpaintLayer};
use super::super::toolbar::ManualToolMode;
use super::ViewerState;
use super::align::{AxisLockGuide, DragGuides};
use super::compare::{CompareConfig, PaneLayers};
use super::handles::{
    GradientHandleSource, ResolvedGradientHandles, RotateHandle, gradient_hit_rect,
    hit_rotate_handle, paint_gradient_handles, paint_rotate_handle, resolve_gradient_handles,
    rotate_handle,
};
use super::hit_test::{
    EntryHitRegion, ResizeHandle, handle_anchors, handle_rect, resolve_entry_region,
};
use super::input::{
    HitContext, HitRegion, ScrollDragGeometry, SelectedHit, ViewerEvent, cursor_for_region,
    resolve_hit, wheel_scroll_delta,
};
use super::interaction::manual::ManualEvent;
use super::interaction::move_resize::{MoveResizeOutcome, MoveResizeSeed};
use super::interaction::transform::{HandleTransform, TransformSeed, handle_transform};
use super::marquee::{ManualSpan, MarqueeTile};
use super::paint_pages;
use super::scroll::{SCROLLBAR_MARGIN, SCROLLBAR_WIDTH, ScrollbarGeometry, scrollbar_geometry};
use super::selection;
use super::text::{self, EntryPlacement, EntryTextData};
use crate::shell::theme::{handle_fill, ocr_marquee};

/// One page as the viewer needs it for one frame: stable
/// identity, source geometry for the tile rect, and the
/// best retained tier image handle from the PageCache.
/// Cloning a PageView clones the Arc only; page pixels are
/// never allocated per frame.
#[derive(Clone)]
pub struct PageView {
    pub image_id: ImageId,
    pub width: f32,
    pub height: f32,
    /// Best decoded tier (full when ready, else thumb),
    /// kept for snapshot consumers (#136/#138 seams).
    /// Painting itself resolves thumb/full through
    /// paint_pages so the swap rule lives in one place.
    pub image: Option<Arc<RenderImage>>,
    /// Decoded thumb tier handle, when ready (#139).
    pub thumb: Option<Arc<RenderImage>>,
    /// Decoded full tier handle, when ready (#139).
    pub full: Option<Arc<RenderImage>>,
    /// Whether the thumb decode failed (#139 placeholder
    /// tone; a failed thumb also blocks the full tier).
    pub thumb_failed: bool,
    /// Inpaint layers over this page, oldest first,
    /// cloned handles only (#139 paint order).
    pub inpaint_layers: Vec<PageInpaintLayer>,
    /// Overlay text entries on this page (#140), in
    /// model order (later entries paint on top, the
    /// legacy draw_entries order). Filled by the host
    /// snapshot (editor_view.rs) from the ProjectModel;
    /// from_entry leaves it empty (cache tiers only).
    pub entries: Vec<EntryTextData>,
}

impl PageView {
    /// Snapshot one cache entry for this frame (best tier:
    /// full when decoded, thumb otherwise, via
    /// PageEntry::image).
    pub fn from_entry(entry: &PageEntry) -> Self {
        Self {
            image_id: entry.image_id(),
            width: entry.width(),
            height: entry.height(),
            image: entry.image().cloned(),
            thumb: entry.thumb().cloned(),
            full: entry.full().cloned(),
            thumb_failed: entry.thumb_failed(),
            inpaint_layers: entry.inpaint_layers().to_vec(),
            entries: Vec::new(),
        }
    }
}

/// Carried from request_layout into prepaint and paint: the
/// scroll offset the layout pass read from ViewerState.
pub struct ViewerLayout {
    scroll_offset_y: Pixels,
}

/// One visible page prepared by prepaint: its rect in
/// window coordinates (unclipped; paint masks to its
/// pane bounds, #144), its source width, tier handles, and
/// inpaint layers for paint_pages (#139). In Compare
/// mode the same page appears once per pane, at the
/// pane's rect and with the pane's layers.
struct ViewerTile {
    /// Page index in the snapshot (the pane rects in
    /// paint would otherwise zip against the range and
    /// misalign the second pane).
    index: usize,
    bounds: Bounds<Pixels>,
    /// This tile's pane bounds, the paint content mask
    /// (#144): a tile or patch straddling the pane edge
    /// clips at the pane, never into the neighbouring
    /// pane. In View this is the element bounds.
    pane_bounds: Bounds<Pixels>,
    /// The pane's painted layers (#144): paint filters
    /// the inpaint handles through this every frame, so
    /// a variant toggle takes effect next frame.
    layers: PaneLayers,
    /// Source image width for the inpaint scale (#139).
    source_width: f32,
    thumb: Option<Arc<RenderImage>>,
    full: Option<Arc<RenderImage>>,
    thumb_failed: bool,
    inpaint_layers: Vec<PageInpaintLayer>,
    /// Transformed text placements resolved in
    /// prepaint (#140), in entry order; paint draws
    /// them atop the page/inpaint layers.
    text: Vec<EntryPlacement>,
}

/// Scrollbar hitboxes inserted in prepaint (front-most,
/// #138): the track strip and the thumb itself, carrying
/// the paint-phase cursor style and gating nothing by
/// themselves (the pure resolver assigns precedence).
struct ScrollbarHitboxes {
    track: Hitbox,
    thumb: Hitbox,
}

/// Carried from prepaint into paint: only the visible
/// tiles, the scrollbar geometry when the content
/// overflows the viewport, the frame hitboxes (#138),
/// and the visible frame range for paint and tests.
pub struct ViewerPrepaint {
    tiles: Vec<ViewerTile>,
    visible_range: Range<usize>,
    scrollbar: Option<ScrollbarGeometry>,
    viewport_hitbox: Hitbox,
    /// Tile hitboxes carrying the tile cursor (#305:
    /// crosshair in manual modes, arrow otherwise).
    tile_hitboxes: Vec<(usize, Hitbox)>,
    scrollbar_hitboxes: Option<ScrollbarHitboxes>,
    /// All-page stacked spans plus the column width
    /// (#143): the marquee release conversion intersects
    /// every tile, including seam slices that land off the
    /// visible range.
    tile_spans: Rc<Vec<TileSpan>>,
    content_width: Pixels,
    /// Window-space entry hit regions for the visible
    /// tiles (#138 resolver input, fed from the #140
    /// prepaint placements' quads).
    entry_regions: Vec<EntryHitRegion>,
    /// Selected entry hit context for this frame
    /// (#141, selection.rs): drives handle painting,
    /// handle hitboxes, and the resolver's
    /// toolbar/handle precedence.
    selected_hit: Option<SelectedHit>,
    /// Whether the selected-entry decorations paint this
    /// frame (#141, VW-06): false in manual modes, while
    /// the inline editor hides the entry, and while a
    /// started drag owns it. The selection outline is a
    /// text-layer paint and is not gated here.
    selection_chrome: bool,
    /// Canvas snap / Shift axis-lock guides for a started
    /// move drag (P8 VW-07), in tile-local view
    /// coordinates plus the dragged pane column and page.
    /// Paint draws the legacy pink 1px segments.
    drag_guides: Option<DragGuides>,
    /// Resize-handle hitboxes (#141), one per handle
    /// in handle_anchors order, carrying the resize
    /// cursors in paint.
    handle_hitboxes: Vec<(ResizeHandle, Hitbox)>,
    /// Rotate-knob geometry and hitbox (#142,
    /// handles.rs) for the selected entry, when it
    /// paints (never in manual modes).
    rotate_handle: Option<RotateHandle>,
    rotate_hitbox: Option<Hitbox>,
    /// Gradient stop handles resolved for the selected
    /// entry (#142) while its picker-gated source is present
    /// (VW-12), or during its held drag after the picker
    /// closed.
    gradient_handles: Option<ResolvedGradientHandles>,
    /// Padded stop-square hitboxes in endpoint order,
    /// carrying the grabbing cursor in paint.
    gradient_hitboxes: Vec<(usize, Hitbox)>,
}

/// Whether the selected-entry decorations (the eight
/// resize handles, the rotate knob, and the gradient stop
/// squares) paint this frame. Legacy
/// draw_selection_decorations returns in manual modes,
/// while the entry's text is hidden for the inline editor,
/// and while one of its drags has started; the selection
/// outline is painted with the entry text and is not part
/// of this gate (VW-06).
fn selection_chrome_visible(
    manual_mode: ManualToolMode,
    hide_text: bool,
    interacting: bool,
) -> bool {
    manual_mode == ManualToolMode::None && !hide_text && !interacting
}

/// The selected entry whose chrome paints this frame.
/// Entering a manual mode clears the selection in legacy
/// (src/app/manual.rs handle_enter) and the mode owns the
/// canvas, so the outline, handles and hosted toolbar never
/// reappear while OCR/inpaint selection is active (VW-09);
/// gating here keeps even a stale snapshot from painting or
/// publishing chrome.
fn selection_visible(manual_mode: ManualToolMode, selected: Option<EntryId>) -> Option<EntryId> {
    (manual_mode == ManualToolMode::None)
        .then_some(selected)
        .flatten()
}

/// The page a left press starts a manual marquee on. Legacy
/// manual mode runs before entry/handle/toolbar hit-testing
/// and asks hit_tile first, so a press over an entry or a
/// handle belongs to the page's marquee, never to move/resize
/// or selection (VW-09). The scrollbar and overlay buttons
/// stay outside.
fn manual_press_page(region: Option<HitRegion>) -> Option<usize> {
    match region {
        Some(
            HitRegion::Tile { page_index }
            | HitRegion::Entry { page_index, .. }
            | HitRegion::ResizeHandle { page_index, .. },
        ) => Some(page_index),
        _ => None,
    }
}

/// Width available to page tiles inside the viewport:
/// the viewport minus the scrollbar gutter (an 8px track
/// plus its 2px margin, legacy content_width), clamped at
/// zero. Pages stack flush from the viewport leading edge,
/// so this is the whole inset.
fn content_width(viewport_width: Pixels) -> Pixels {
    px((f32::from(viewport_width) - SCROLLBAR_WIDTH - SCROLLBAR_MARGIN).max(0.0))
}

/// Intersection of two window-space rects, clamped to
/// a non-negative size (empty when disjoint). Tile
/// hitboxes use it so a tile straddling the viewport
/// edge is hoverable only where it is actually painted
/// and clipped, never in the region below/above the
/// viewport that its unclipped rect extends into.
fn intersect_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Bounds<Pixels> {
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

/// Paint one marquee rect (legacy draw_inpaint_marquee /
/// draw_ocr_marquee): translucent fill with a 1px stroke
/// as four edge quads (paint_quad fills rects only; the
/// guide reserves paint_path for freeform shapes). The
/// caller passes a theme token (two opacities) and has
/// already clipped the rect to tile and viewport.
fn paint_marquee_rect(window: &mut Window, rect: Bounds<Pixels>, color: Hsla) {
    window.paint_quad(fill(rect, color.opacity(0.16)));
    let edge = px(1.0);
    let top = Bounds {
        origin: rect.origin,
        size: size(rect.size.width, edge),
    };
    let bottom = Bounds {
        origin: point(rect.origin.x, rect.origin.y + rect.size.height - edge),
        size: size(rect.size.width, edge),
    };
    let left = Bounds {
        origin: rect.origin,
        size: size(edge, rect.size.height),
    };
    let right = Bounds {
        origin: point(rect.origin.x + rect.size.width - edge, rect.origin.y),
        size: size(edge, rect.size.height),
    };
    for quad in [top, bottom, left, right] {
        window.paint_quad(fill(quad, color));
    }
}

/// Paint one 1px vertical smart-guide segment (P8 VW-07,
/// legacy draw_align_guide), clipped to `visible`: an x
/// outside the visible span draws nothing.
fn paint_vertical_guide(window: &mut Window, x: Pixels, visible: Bounds<Pixels>, color: Hsla) {
    let left = f32::from(visible.origin.x);
    let right = left + f32::from(visible.size.width);
    let x = f32::from(x);
    if !x.is_finite() || x < left || x > right {
        return;
    }
    window.paint_quad(fill(
        Bounds {
            origin: point(px(x), visible.origin.y),
            size: size(px(1.0), visible.size.height),
        },
        color,
    ));
}

/// Paint one 1px horizontal smart-guide segment (P8 VW-07,
/// legacy draw_axis_h_guide), clipped to `visible`: a y
/// outside the visible span draws nothing.
fn paint_horizontal_guide(window: &mut Window, y: Pixels, visible: Bounds<Pixels>, color: Hsla) {
    let top = f32::from(visible.origin.y);
    let bottom = top + f32::from(visible.size.height);
    let y = f32::from(y);
    if !y.is_finite() || y < top || y > bottom {
        return;
    }
    window.paint_quad(fill(
        Bounds {
            origin: point(visible.origin.x, px(y)),
            size: size(visible.size.width, px(1.0)),
        },
        color,
    ));
}

/// One page's span in stacked content coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileSpan {
    pub y: Pixels,
    pub height: Pixels,
}

/// Stack the pages at the given viewport width and
/// return the spans, the total content height (0 for an
/// empty project), and the content width the heights were
/// derived from. The first page sits at y=0 and each
/// following page starts exactly where the previous one
/// ends (legacy tile_layout: flush at x=0 with no gap). A
/// page with no usable source width lays out at height 0,
/// as in the legacy tile_layout.
pub fn layout_tiles(pages: &[PageView], viewport_width: Pixels) -> (Vec<TileSpan>, Pixels, Pixels) {
    let width = content_width(viewport_width);
    let mut spans = Vec::with_capacity(pages.len());
    let mut y = px(0.0);
    for page in pages {
        let height = if f32::from(width) > 0.0 && page.width > 0.0 {
            px(f32::from(width) * page.height / page.width)
        } else {
            px(0.0)
        };
        spans.push(TileSpan { y, height });
        y = y + height;
    }
    (spans, y, width)
}

/// Pages intersecting the scrolled viewport, with the
/// legacy strict-intersection semantics. When nothing
/// intersects (empty project, zero-height viewport, or
/// scrolled past the end) the range is empty at the end
/// of the list, which the PageCache clamps on intake.
fn visible_range(
    spans: &[TileSpan],
    scroll_offset_y: Pixels,
    viewport_height: Pixels,
) -> Range<usize> {
    let page_count = spans.len();
    let top = f32::from(scroll_offset_y);
    let bottom = top + f32::from(viewport_height);
    let mut first: Option<usize> = None;
    let mut last: Option<usize> = None;
    for (index, span) in spans.iter().enumerate() {
        let y = f32::from(span.y);
        if y + f32::from(span.height) > top && y < bottom {
            if first.is_none() {
                first = Some(index);
            }
            last = Some(index);
        }
    }
    match (first, last) {
        (Some(first), Some(last)) => first..last + 1,
        _ => page_count..page_count,
    }
}

/// The viewer element: a fresh value per render (plan
/// 7.2), built by the hosting panel from a PageCache
/// snapshot and the retained ViewerState handle.
pub struct ViewerElement {
    pages: Rc<Vec<PageView>>,
    viewer_state: Entity<ViewerState>,
    /// Editor-owned exclusive manual mode snapshot for
    /// this frame (#143): prepaint syncs it into the
    /// retained manual drag machine (a change drops any
    /// in-flight drag), paint routes tile presses by it.
    /// ProjectEditor remains the single owner of the mode.
    manual_mode: ManualToolMode,
    /// Completed manual selections snapshot for painting
    /// (#143): Rc snapshot of ProjectEditor's selection
    /// list, rebuilt only when that list changes (the
    /// PageView snapshot pattern). The element never
    /// stores its own copy in ViewerState.
    manual_selections: Rc<Vec<ManualSpan>>,
    /// Compare presentation for this frame (#144): a
    /// fresh value per render like the page snapshot,
    /// so mode and variant toggles apply next frame.
    compare: CompareConfig,
    /// Selected entry snapshot for this frame (#141):
    /// the editor-owned selection (EntryId only, page
    /// resolved from the prepaint regions) forwarded
    /// by the hosting panel. Prepaint derives the
    /// SelectedHit the resolver, handle painting, and
    /// handle hitboxes share.
    selected_entry: Option<EntryId>,
    /// Picker-gated gradient handle source for this frame
    /// (VW-12): the Styling panel's open picker field with
    /// its working angle and stops, forwarded by the
    /// hosting panel. None while no picker is open, so no
    /// resting gradient pair paints for a gradient-styled
    /// entry (legacy `gradient_handle_spec`).
    gradient_handle_source: Option<GradientHandleSource>,
    /// Whether a selected inpaint patch hides the OCR
    /// overlay text this frame (LY-02, legacy tiles.rs
    /// hide_ocr): text shaping and the entry hit regions
    /// are suppressed while a patch is selected, and the
    /// editor-owned toggle itself is untouched, so
    /// deselecting restores whatever the user chose.
    overlay_text_hidden: bool,
}

impl ViewerElement {
    pub fn new(
        pages: Rc<Vec<PageView>>,
        state: Entity<ViewerState>,
        manual_mode: ManualToolMode,
        manual_selections: Rc<Vec<ManualSpan>>,
    ) -> Self {
        Self {
            pages,
            viewer_state: state,
            manual_mode,
            manual_selections,
            compare: CompareConfig::default(),
            selected_entry: None,
            gradient_handle_source: None,
            overlay_text_hidden: false,
        }
    }

    /// Set this frame's selected-entry snapshot (#141):
    /// the hosting panel forwards the editor-owned
    /// selection each render (the with_compare_config
    /// pattern); the element never mirrors it into
    /// ViewerState. Handles paint and route from it.
    pub fn with_selected_entry(mut self, selected: Option<EntryId>) -> Self {
        self.selected_entry = selected;
        self
    }

    /// Set this frame's picker-gated gradient handle source
    /// (VW-12): the Styling panel's open picker field and
    /// working angle/stops, forwarded by the hosting panel.
    /// The element paints a pair only for that field, from
    /// this snapshot (legacy `gradient_handle_spec` read the
    /// working copy while the picker was open).
    pub(crate) fn with_gradient_handle_source(
        mut self,
        source: Option<GradientHandleSource>,
    ) -> Self {
        self.gradient_handle_source = source;
        self
    }

    /// Set this frame's compare presentation (#144):
    /// stored mode, the overlay-text and inpaint
    /// toggles, and the manual-forces-View flag. The
    /// hosting panel builds it from the editor each
    /// render; the element derives panes and per-pane
    /// layers from it in prepaint.
    pub fn with_compare_config(mut self, config: CompareConfig) -> Self {
        self.compare = config;
        self
    }

    /// Hide the OCR overlay text this frame (LY-02): while a
    /// patch is selected the legacy viewer drops the overlay
    /// list for the current pane, so both the shaped text and
    /// its hit regions disappear without changing the
    /// editor-owned overlay toggle. The hosting panel forwards
    /// the patch-selection snapshot through this flag.
    pub fn with_overlay_text_hidden(mut self, hidden: bool) -> Self {
        self.overlay_text_hidden = hidden;
        self
    }
}

// No manual IntoElement impl: gpui-pre provides the
// blanket impl for Element types (aurora.rs precedent),
// and a manual one conflicts with it (E0119, CI run
// 48934599083).

impl Element for ViewerElement {
    type RequestLayoutState = ViewerLayout;
    type PrepaintState = ViewerPrepaint;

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
        // No children and no nested scroll: the element
        // fills the bounds its parent offers and owns the
        // viewport inside them (aurora.rs precedent).
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        let layout = ViewerLayout {
            scroll_offset_y: self.viewer_state.read(cx).scroll_offset_y(),
        };
        (window.request_layout(style, None, cx), layout)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Rem size is read here, in the first phase with a
        // resolved window: the state layout revision keys on
        // it, so an application zoom re-derives the cached
        // text layout instead of painting the old zoom.
        let rem_size = window.rem_size();
        // Compare panes (#144): one in View, original and
        // current side by side in Compare. Both panes
        // share the page list and the pane width, so one
        // layout pass serves both and their content
        // heights (and therefore scroll offsets) match
        // by construction. The current pane is the
        // measurement/scrollbar pane (legacy: the left
        // pane had no scrollbar).
        let panes = self.compare.panes(bounds);
        let pane_width = panes
            .first()
            .map(|pane| pane.bounds.size.width)
            .unwrap_or(bounds.size.width);
        let measure_bounds = panes.last().map(|pane| pane.bounds).unwrap_or(bounds);
        let (spans, content_height, width) = layout_tiles(&self.pages, pane_width);
        // Scroll resolution (#137): the offset captured at
        // request_layout is resolved against this frame
        // geometry (anchor preservation, pending anchor /
        // reveal, clamping, rem revision) before the range
        // and tiles are computed, so they use the corrected
        // offset in this same frame. Measurement resolution
        // only: no cache calls, no notify from prepaint.
        let effective_offset = self.viewer_state.update(cx, |state, _cx| {
            state.resolve_offset_for_measurement(
                layout.scroll_offset_y,
                measure_bounds,
                content_height,
                rem_size,
            )
        });
        let range = visible_range(&spans, effective_offset, bounds.size.height);
        let mut tiles = Vec::with_capacity(panes.len() * (range.end - range.start));
        for pane in &panes {
            for index in range.clone() {
                let span = &spans[index];
                tiles.push(ViewerTile {
                    index,
                    bounds: Bounds {
                        origin: point(
                            pane.bounds.origin.x,
                            pane.bounds.origin.y + span.y - effective_offset,
                        ),
                        size: size(width, span.height),
                    },
                    pane_bounds: pane.bounds,
                    layers: pane.layers,
                    source_width: self.pages[index].width,
                    thumb: self.pages[index].thumb.clone(),
                    full: self.pages[index].full.clone(),
                    thumb_failed: self.pages[index].thumb_failed,
                    inpaint_layers: self.pages[index].inpaint_layers.clone(),
                    text: Vec::new(),
                });
            }
        }
        // Publication only (plan 7.2): record the range this
        // frame resolved so the host panel (which forwards
        // it to the PageCache from its observer path) and
        // later phases (the editor inline-edit rect) can
        // read current geometry without re-deriving it.
        let scrollbar = scrollbar_geometry(measure_bounds, effective_offset, content_height);
        // Hitboxes (#138, element.md: prepaint owns
        // hit testing). Insertion order is paint order:
        // viewport first, clipped tiles next, scrollbar
        // strip front-most. All Normal behaviour: they
        // do not occlude each other; input::resolve_hit
        // assigns precedence in the listeners.
        let viewport_hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut tile_hitboxes = Vec::with_capacity(tiles.len());
        for tile in tiles.iter() {
            let clipped = intersect_bounds(tile.bounds, tile.pane_bounds);
            if f32::from(clipped.size.width) > 0.0 && f32::from(clipped.size.height) > 0.0 {
                tile_hitboxes.push((
                    tile.index,
                    window.insert_hitbox(clipped, HitboxBehavior::Normal),
                ));
            }
        }
        let scrollbar_hitboxes = scrollbar.map(|geometry| ScrollbarHitboxes {
            track: window.insert_hitbox(geometry.track, HitboxBehavior::Normal),
            thumb: window.insert_hitbox(geometry.thumb, HitboxBehavior::Normal),
        });
        // Transformed text (#140): resolve each visible
        // tile's entries through the #138 hit-region
        // seam (ordered quad + bounds, one choke point),
        // shape through the retained TextCache, and keep
        // the placements on their tiles for paint. The
        // cache is taken out of ViewerState for this
        // synchronous pass (shaping needs &mut Window,
        // which cannot be captured into the update
        // closure) and restored before paint. Regions
        // feed the #138 resolver in the listeners below
        // even when an entry paints nothing (hidden or
        // empty text), matching the legacy overlay list.
        let mut entry_regions: Vec<EntryHitRegion> = Vec::new();
        // Move/resize preview (#141): an in-flight drag's
        // live quad substitutes for the snapshot quad
        // below, so regions, handles, and text follow the
        // pointer mid-drag. The model still holds the
        // press quad; commit happens once at release.
        let transform_active = self.viewer_state.read(cx).transform().active();
        let move_resize_active = self.viewer_state.read(cx).move_resize().active();
        let drag_preview = move_resize_active
            .map(|active| (active.id(), active.current_quad()))
            .or_else(|| transform_active.and_then(|active| active.quad_preview()));
        let gradient_preview = transform_active.and_then(|active| active.gradient_preview());
        // Canvas snap / axis-lock guides (P8 VW-07):
        // resolve the started move drag's tile-local
        // lines once here, with the pane column and page
        // paint filters on. An unstarted press and a
        // resize carry none.
        let drag_guides = move_resize_active
            .filter(|active| active.is_started())
            .and_then(|active| {
                let align_x = active.align_guide();
                let axis_lock = active.axis_lock_guide();
                (align_x.is_some() || axis_lock.is_some()).then_some(DragGuides {
                    page_index: active.page_index(),
                    pane_origin_x: active.tile_bounds().origin.x,
                    align_x,
                    axis_lock,
                })
            });
        {
            let mut cache = self
                .viewer_state
                .update(cx, |state, _cx| std::mem::take(state.text_cache_mut()));
            for tile in tiles.iter_mut() {
                // Pane tiles repeat each page once per
                // pane (#144): the tile's own page index
                // is authoritative, not the range offset.
                let page_index = tile.index;
                // Original-compare panes strip overlay
                // text (legacy tiles.rs): neither shapes
                // placements nor feeds hit regions. In
                // View the single pane carries the
                // show_overlay_text toggle (#144 seam).
                // A selected inpaint patch hides the
                // overlay list too (LY-02, legacy
                // tiles.rs hide_ocr), including its hit
                // regions, without touching the toggle.
                if self.overlay_text_hidden || !tile.layers.show_translated_overlay {
                    continue;
                }
                let scale = if tile.source_width > 0.0 {
                    f32::from(tile.bounds.size.width) / tile.source_width
                } else {
                    0.0
                };
                let entries = self.pages[page_index].entries.clone();
                for entry in &entries {
                    // Gradient-angle preview (#142): the
                    // in-flight angle substitutes into the
                    // style snapshot so the painted gradient
                    // follows the drag; the model style still
                    // holds the press angle until release.
                    let preview_entry = match gradient_preview {
                        Some((preview_id, field, angle)) if preview_id == entry.id => {
                            let mut preview = entry.clone();
                            field.set_angle(&mut preview.style, angle);
                            Some(preview)
                        }
                        _ => None,
                    };
                    let entry = preview_entry.as_ref().unwrap_or(entry);
                    let quad = match drag_preview {
                        Some((drag_id, preview)) if drag_id == entry.id => preview,
                        _ => entry.quad,
                    };
                    if let Some(region) = resolve_entry_region(
                        page_index,
                        entry.id,
                        quad,
                        tile.bounds,
                        tile.source_width,
                    ) {
                        if let Some(placement) = text::build_placement(
                            entry, &region, scale, rem_size, &mut cache, window,
                        ) {
                            tile.text.push(placement);
                        }
                        entry_regions.push(region);
                    }
                }
            }
            let _ = self.viewer_state.update(cx, |state, _cx| {
                *state.text_cache_mut() = cache;
            });
        }
        // A changed range schedules one deferred notify
        // instead of notifying from prepaint: the effect
        // flush runs it after this draw, the hosting panel's
        // observer forwards the range to the PageCache
        // (#258), and the cache re-plans its settle/full
        // window for the new range on the following frame -
        // the one-frame measurement lag plan 7.4 accepts.
        // An unchanged range schedules nothing, so the
        // publish cannot loop.
        let range_changed = self
            .viewer_state
            .update(cx, |state, _cx| state.publish_visible_range(range.clone()));
        if range_changed {
            let viewer_state = self.viewer_state.clone();
            cx.defer(move |cx| {
                viewer_state.update(cx, |_state, cx| cx.notify());
            });
        }
        // Manual mode sync (#143): the editor-owned
        // exclusive mode arrives as this frame's snapshot;
        // set_mode drops any in-flight drag when it changed
        // (clean switch/cancel). Interaction resolution,
        // not a business operation, like the publish above.
        let _ = self.viewer_state.update(cx, |state, _cx| {
            state.manual_mut().set_mode(self.manual_mode);
        });
        // Selected entry context (#141): one resolver/
        // painting/hitbox source for the handles,
        // derived from this frame's regions (preview
        // quad included while dragging). Hitboxes are
        // inserted front-most, after tiles and text.
        let selected_hit = selection::selected_hit(
            &entry_regions,
            selection_visible(self.manual_mode, self.selected_entry),
        );
        // Selection decorations (#141, VW-06): legacy
        // draw_selection_decorations returns while the entry
        // is edited inline (hide_text) or while a started drag
        // owns it, so the eight handles and the rotate knob
        // never trail the committed quad mid-gesture. The
        // gradient squares stay for the gradient drag feedback
        // (legacy evaluates that branch first), and the outline
        // belongs to the text layer, under the glyphs.
        let selected_data = selected_hit.and_then(|hit| {
            self.pages
                .get(hit.page_index)
                .and_then(|page| page.entries.iter().find(|entry| entry.id == hit.id))
        });
        let selected_interacting = selected_hit.is_some_and(|hit| {
            move_resize_active.is_some_and(|active| active.id() == hit.id && active.is_started())
                || transform_active
                    .is_some_and(|active| active.id() == hit.id && active.is_started())
        });
        let selected_hidden = selected_data.is_some_and(|entry| entry.hide_text);
        // Gradient squares are the one exception to the drag
        // gate: legacy evaluates the gradient branch before its
        // `interacting_with_selected` return, so the grabbed
        // square keeps following the cursor.
        let selection_decorations =
            selection_chrome_visible(self.manual_mode, selected_hidden, false);
        let selection_chrome =
            selection_chrome_visible(self.manual_mode, selected_hidden, selected_interacting);
        let mut handle_hitboxes = Vec::new();
        if selection_chrome && let Some(hit) = selected_hit {
            for (handle, anchor) in handle_anchors(hit.quad) {
                let hitbox = window.insert_hitbox(handle_rect(anchor), HitboxBehavior::Normal);
                handle_hitboxes.push((handle, hitbox));
            }
        }
        // Transform handles (#142, handles.rs): the
        // rotate knob and gradient stop squares for the
        // selected entry, suppressed in manual modes and
        // while the inline editor hides the entry text; the
        // rotate knob also hides once a started drag owns the
        // entry (legacy draw/hit gating, VW-06). Geometry is
        // the prepaint SelectedHit, so painting and
        // hit-testing agree while the chrome shows.
        let mut rotate_geom = None;
        let mut rotate_hitbox = None;
        let mut gradient_handles = None;
        let mut gradient_hitboxes = Vec::new();
        if selection_decorations
            && let Some(hit) = selected_hit
            && let Some(selected_data) = selected_data
        {
            // Resize handles and the rotate knob hide once a
            // started drag owns the entry; the gradient squares
            // below stay for the gradient drag feedback.
            if selection_chrome {
                let geom = rotate_handle(hit.quad, hit.bounds, bounds);
                let hitbox = window.insert_hitbox(handle_rect(geom.anchor), HitboxBehavior::Normal);
                rotate_geom = Some(geom);
                rotate_hitbox = Some(hitbox);
            }
            // VW-12: only the field whose styling picker is
            // open on its Gradient tab paints a pair. The kit
            // popover dismisses on the canvas press that starts
            // a held drag, so once the gradient machine owns
            // the entry its field keeps painting until release.
            let source = self
                .gradient_handle_source
                .filter(|source| source.id == hit.id)
                .or_else(|| {
                    let active = transform_active?;
                    let (preview_id, field, _) = active.gradient_preview()?;
                    if preview_id != hit.id {
                        return None;
                    }
                    Some(GradientHandleSource::for_style(
                        hit.id,
                        field,
                        &selected_data.style,
                    ))
                });
            let spec = source.and_then(|source| source.spec_for(hit.page_index, hit.id));
            if let Some(mut spec) = spec {
                if let Some((preview_id, _field, angle)) = gradient_preview
                    && preview_id == hit.id
                {
                    spec.angle = angle;
                }
                let factor = self.viewer_state.read(cx).transform().gradient_rest_factor(
                    spec.page_index,
                    spec.id,
                    spec.field,
                );
                let drag = match transform_active {
                    Some(active) if active.id() == hit.id => active.gradient_drag_paint(),
                    _ => None,
                };
                let resolved = resolve_gradient_handles(spec, hit.bounds, factor, drag);
                for (endpoint, square) in resolved.squares.iter().enumerate() {
                    let hitbox =
                        window.insert_hitbox(gradient_hit_rect(*square), HitboxBehavior::Normal);
                    gradient_hitboxes.push((endpoint, hitbox));
                }
                gradient_handles = Some(resolved);
            }
        }
        // Selected-entry bounds publish (#146):
        // panel-relative (element origin removed) so
        // the hosting panel can position the entry
        // toolbar overlay from last frame's rect (the
        // plan 7.4 lag). Measurement only; prepaint
        // never notifies.
        let published_bounds = selected_hit.map(|hit| Bounds {
            origin: point(
                hit.bounds.origin.x - bounds.origin.x,
                hit.bounds.origin.y - bounds.origin.y,
            ),
            size: hit.bounds.size,
        });
        let _ = self.viewer_state.update(cx, |state, _cx| {
            state.publish_selected_entry_bounds(published_bounds)
        });
        ViewerPrepaint {
            tiles,
            tile_spans: Rc::new(spans),
            content_width: width,
            visible_range: range,
            scrollbar,
            viewport_hitbox,
            tile_hitboxes,
            scrollbar_hitboxes,
            entry_regions,
            selected_hit,
            selection_chrome,
            drag_guides,
            handle_hitboxes,
            rotate_handle: rotate_geom,
            rotate_hitbox,
            gradient_handles,
            gradient_hitboxes,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Only visible tiles are in the prepaint state, so
        // a 100-page project paints its on-screen pages
        // and nothing else. Per tile, compare (#144)
        // paints the pane's layers through paint_pages
        // (#139): the resolved tier (or placeholder) at
        // the tile rect under the pane mask, then the
        // pane's active inpaint patches in layer order
        // under the tile-intersect-pane mask. In View the
        // single pane is the element bounds, so this is
        // the pre-#144 paint exactly.
        let theme = Theme::global(cx);
        let accent = theme.primary;
        let muted = theme.muted_foreground;
        let placeholders = paint_pages::PlaceholderTokens {
            background: theme.background,
            muted: theme.muted,
            muted_foreground: theme.muted_foreground,
            danger: theme.danger,
            danger_foreground: theme.danger_foreground,
        };
        for tile in &prepaint.tiles {
            super::compare::paint_pane_tile(
                window,
                cx,
                tile.pane_bounds,
                tile.bounds,
                tile.source_width,
                &tile.thumb,
                &tile.full,
                tile.thumb_failed,
                &tile.inpaint_layers,
                tile.layers,
                placeholders,
            );
            // Transformed overlay text (#140) atop the
            // page and inpaint layers (legacy order),
            // under the same tile-intersect-viewport
            // mask, so text clips at the tile edge and
            // never bleeds into the next tile.
            if !tile.text.is_empty() {
                let mask = paint_pages::intersect_bounds(tile.bounds, tile.pane_bounds);
                for placement in &tile.text {
                    // Selected-entry outline (VW-06): the text
                    // layer strokes the background path under the
                    // glyphs, the legacy draw_entries order.
                    let selection = selection_visible(self.manual_mode, self.selected_entry)
                        .is_some_and(|selected| selected == placement.entry_id)
                        .then_some(accent);
                    text::paint_placement(window, placement, mask, selection);
                }
            }
        }
        // Manual marquee painting (#143, legacy
        // draw_inpaint_marquee/draw_ocr_marquee): completed
        // editor selections (the snapshot handed to this
        // element; ProjectEditor owns the list) and the
        // in-flight rubber band, each clipped to its tile
        // and the viewport, under the scrollbar (front-most,
        // as in legacy). Colours keep the legacy mode coding:
        // inpaint follows the aurora brand accent (`primary`,
        // the legacy accent()/accent_translucent(0.16)), OCR
        // keeps its fixed green. Neither reads `accent`, which
        // this theme defines as the 8% row-hover wash (VW-03).
        {
            let theme = Theme::global(cx);
            let marquee_color = match self.manual_mode {
                ManualToolMode::Inpaint => theme.primary,
                ManualToolMode::Ocr => ocr_marquee(),
                ManualToolMode::None => theme.muted_foreground,
            };
            for span in self.manual_selections.iter() {
                let Some(offset_in_range) =
                    span.page_index.checked_sub(prepaint.visible_range.start)
                else {
                    continue;
                };
                let Some(tile) = prepaint.tiles.get(offset_in_range) else {
                    continue;
                };
                let Some(page) = self.pages.get(span.page_index) else {
                    continue;
                };
                let Some(rect) =
                    super::marquee::window_rect_for_span(span, tile.bounds, page.width)
                else {
                    continue;
                };
                let clipped = intersect_bounds(intersect_bounds(rect, tile.bounds), bounds);
                if f32::from(clipped.size.width) > 0.0 && f32::from(clipped.size.height) > 0.0 {
                    paint_marquee_rect(window, clipped, marquee_color);
                }
            }
            let manual = *self.viewer_state.read(cx).manual();
            if let Some(active) = manual.active() {
                let rect = active.adjusted_bounds(manual.modifiers());
                let clipped = intersect_bounds(rect, bounds);
                if f32::from(clipped.size.width) > 0.0 && f32::from(clipped.size.height) > 0.0 {
                    paint_marquee_rect(window, clipped, marquee_color);
                }
            }
        }

        // Selection handles (#141, legacy draw order:
        // over the text, under the scrollbar): the eight
        // handle squares (white centre, brand-accent frame,
        // the legacy HANDLE_FILL/handle_border pair) at the
        // #138 anchors. The outline is no longer painted here:
        // it strokes the entry's background path under its
        // text in the text layer (VW-06).
        // Geometry is the prepaint SelectedHit and the
        // decorations hide while the entry is edited inline or
        // a started drag owns it (prepaint selection_chrome).
        // The selection toolbar's painted chrome and button
        // actions are #146; its hit region already resolves.
        if prepaint.selection_chrome
            && let Some(selected) = prepaint.selected_hit
        {
            let theme = Theme::global(cx);
            for (_handle, anchor) in handle_anchors(selected.quad) {
                let rect = handle_rect(anchor);
                window.paint_quad(fill(rect, theme.primary));
                let inset = Bounds {
                    origin: point(rect.origin.x + px(1.0), rect.origin.y + px(1.0)),
                    size: size(rect.size.width - px(2.0), rect.size.height - px(2.0)),
                };
                window.paint_quad(fill(inset, handle_fill()));
            }
        }

        // Transform handles (#142, handles.rs): the
        // rotate stem and knob plus the gradient stop
        // line and squares, over the entry text and
        // resize handles, under the scrollbar (the
        // legacy decor paint order). Geometry is the
        // prepaint resolution, so the grabbed gradient
        // square sticks to the cursor mid-drag.
        if let Some(rotate) = prepaint.rotate_handle {
            let theme = Theme::global(cx);
            paint_rotate_handle(window, rotate, theme.primary, handle_fill());
        }
        if let Some(gradient) = &prepaint.gradient_handles {
            let theme = Theme::global(cx);
            paint_gradient_handles(window, gradient, theme.primary);
        }

        // Canvas snap / Shift axis-lock guides (P8 VW-07,
        // legacy draw_align_guide / draw_axis_h_guide): the
        // fixed pink 1px line at the snapped canvas line or
        // the locked axis, over the page/text/marquee/handle
        // layers and under the scrollbar. The vertical guide
        // repeats per visible tile of the dragged pane, so
        // it reads continuous down the strip; the
        // horizontal lock paints only the dragged page's
        // tile (it marks one content Y).
        if let Some(guides) = prepaint.drag_guides {
            let color = crate::shell::theme::align_guide();
            for tile in &prepaint.tiles {
                if tile.bounds.origin.x != guides.pane_origin_x {
                    continue;
                }
                let visible =
                    intersect_bounds(intersect_bounds(tile.bounds, tile.pane_bounds), bounds);
                if f32::from(visible.size.width) <= 0.0 || f32::from(visible.size.height) <= 0.0 {
                    continue;
                }
                if let Some(align_x) = guides.align_x {
                    paint_vertical_guide(window, tile.bounds.origin.x + align_x, visible, color);
                }
                match guides.axis_lock {
                    Some(AxisLockGuide::Vertical(x)) => {
                        paint_vertical_guide(window, tile.bounds.origin.x + x, visible, color);
                    }
                    Some(AxisLockGuide::Horizontal(y)) if tile.index == guides.page_index => {
                        paint_horizontal_guide(window, tile.bounds.origin.y + y, visible, color);
                    }
                    _ => {}
                }
            }
        }

        // Scrollbar (#137): theme-derived track and thumb
        // quads over the painted pages. Geometry comes from
        // the pure scroll maths resolved in prepaint. No raw
        // color literals: both tones derive from the
        // semantic muted-foreground token at different
        // opacities.
        if let Some(scrollbar) = &prepaint.scrollbar {
            window.paint_quad(fill(scrollbar.track, muted.opacity(0.12)));
            window.paint_quad(fill(scrollbar.thumb, muted.opacity(0.38)));
        }

        // Pointer input (#138): hover/press positions are
        // gated on the prepaint hitboxes (element.md
        // pattern); region resolution itself is the pure
        // input::resolve_hit over the same rects, so
        // routed input matches the tested maths. The
        // listeners are frame-local (cleared next frame,
        // re-registered by the next paint). Entry/handle
        // presses route to the #141 move/resize machine
        // below (the toolbar region still resolves ahead
        // of them for #146); the scrollbar drag drives
        // the #137 scroll seams.
        //
        // Per-region cursors (#305): every prepaint
        // hitbox requests its style from the one
        // input::cursor_for_region mapping. Tiles come
        // first so the specific scrollbar/handle hitboxes
        // below win GPUI's reverse-order fold.
        let manual_tiles = self.manual_mode != ManualToolMode::None;
        for (page_index, hitbox) in &prepaint.tile_hitboxes {
            window.set_cursor_style(
                cursor_for_region(
                    Some(HitRegion::Tile {
                        page_index: *page_index,
                    }),
                    manual_tiles,
                ),
                hitbox,
            );
        }
        if let Some(scrollbar_hitboxes) = &prepaint.scrollbar_hitboxes {
            window.set_cursor_style(
                cursor_for_region(Some(HitRegion::ScrollbarTrack), manual_tiles),
                &scrollbar_hitboxes.track,
            );
            window.set_cursor_style(
                cursor_for_region(Some(HitRegion::ScrollbarThumb), manual_tiles),
                &scrollbar_hitboxes.thumb,
            );
        }
        // Resize-handle hover cursors (#141): the eight
        // prepaint hitboxes carry their legacy resize
        // cursor per orientation, exactly as hit-tested.
        if let Some(selected) = prepaint.selected_hit {
            for (handle, hitbox) in &prepaint.handle_hitboxes {
                window.set_cursor_style(
                    cursor_for_region(
                        Some(HitRegion::ResizeHandle {
                            page_index: selected.page_index,
                            id: selected.id,
                            handle: *handle,
                        }),
                        manual_tiles,
                    ),
                    hitbox,
                );
            }
        }
        // Transform-handle hover cursors (#142, legacy
        // mouse_interaction Grabbing, the closed hand
        // in GPUI) over the rotate knob and the
        // gradient stop squares.
        if let Some(hitbox) = &prepaint.rotate_hitbox {
            window.set_cursor_style(CursorStyle::ClosedHand, hitbox);
        }
        for (_endpoint, hitbox) in &prepaint.gradient_hitboxes {
            window.set_cursor_style(CursorStyle::ClosedHand, hitbox);
        }
        // An active press grabs everywhere (legacy: every
        // non-None interaction), including past the
        // viewport edge; the window style takes precedence
        // over hitbox styles.
        let viewer_snapshot = self.viewer_state.read(cx);
        if viewer_snapshot.pointer().is_press_active()
            || viewer_snapshot.manual().active().is_some()
            || viewer_snapshot.move_resize().active().is_some()
            || viewer_snapshot.transform().active().is_some()
        {
            window.set_window_cursor_style(CursorStyle::ClosedHand);
        }

        // Tile rects carry their page index from
        // prepaint (#144): in Compare the same page
        // appears once per pane, and the resolver picks
        // the pane the point is actually over.
        let tile_rects: Rc<Vec<(usize, Bounds<Pixels>)>> = Rc::new(
            prepaint
                .tiles
                .iter()
                .map(|tile| (tile.index, tile.bounds))
                .collect(),
        );
        let scrollbar_snapshot = prepaint.scrollbar;
        let viewport_bounds = bounds;
        // Entry hit regions resolved in prepaint (#140
        // placements' quads through the #138 seam): the
        // pure resolver now sees entries, not just tiles.
        let entry_regions: Rc<Vec<EntryHitRegion>> = Rc::new(prepaint.entry_regions.clone());
        // Move/resize press seeds (#141): each resolved
        // region paired with its snapshot image quad and
        // tile frame - the fixed reference the drag
        // converts window points through. Regions exist
        // only on overlay-carrying (editable) panes, and
        // the current pane is last per page (#144), so
        // the reverse tile find keeps the editable pane.
        let drag_seeds: Rc<Vec<MoveResizeSeed>> = Rc::new(
            prepaint
                .entry_regions
                .iter()
                .filter_map(|region| {
                    let quad = self
                        .pages
                        .get(region.page_index)?
                        .entries
                        .iter()
                        .find(|entry| entry.id == region.id)
                        .map(|entry| entry.quad)?;
                    let tile = prepaint.tiles.iter().rev().find(|tile| {
                        tile.index == region.page_index && tile.layers.show_translated_overlay
                    })?;
                    Some(MoveResizeSeed {
                        page_index: region.page_index,
                        id: region.id,
                        quad,
                        tile_bounds: tile.bounds,
                        source_width: tile.source_width,
                    })
                })
                .collect(),
        );
        let selected_snapshot = prepaint.selected_hit;
        // Manual marquee (#143): per-page conversion tiles
        // for the release path plus this frame's mode
        // snapshot. Tiles derive from the prepaint spans
        // (all pages, so seam-crossing drags convert even
        // where a slice lands off the visible range).
        let marquee_tiles: Rc<Vec<MarqueeTile>> = Rc::new(
            prepaint
                .tile_spans
                .iter()
                .enumerate()
                .map(|(index, span)| MarqueeTile {
                    page_index: index,
                    top: span.y,
                    height: span.height,
                    source_width: self.pages[index].width,
                })
                .collect(),
        );
        let manual_mode_snapshot = self.manual_mode;
        let content_width_snapshot = prepaint.content_width;

        let down_state = self.viewer_state.clone();
        let down_rects = tile_rects.clone();
        let down_regions = entry_regions.clone();
        let down_seeds = drag_seeds.clone();
        let down_selected = selected_snapshot;
        let down_rotate = prepaint.rotate_handle;
        let down_gradient = prepaint.gradient_handles.clone();
        let down_viewport_hitbox = prepaint.viewport_hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            // Right press (#146): record the hovered
            // region so the panel's context-menu
            // builder resolves its target at the
            // pointer (focus::context_target). The
            // kit ContextMenuExt trigger owns opening
            // the menu itself; this only refreshes
            // hover, and only while no gesture owns
            // the pointer.
            if event.button == MouseButton::Right {
                if down_viewport_hitbox.is_hovered_at(event.position, window) {
                    let ctx = HitContext {
                        viewport: viewport_bounds,
                        tiles: &down_rects,
                        entries: &down_regions,
                        selected: down_selected.as_ref(),
                        scrollbar: scrollbar_snapshot,
                        show_overlay_buttons: false,
                    };
                    let region = resolve_hit(&ctx, event.position);
                    let position = event.position;
                    let modifiers = event.modifiers;
                    let _ = down_state.update(cx, |state, _cx| {
                        if !state.pointer().is_press_active()
                            && state.manual().active().is_none()
                            && state.move_resize().active().is_none()
                        {
                            state
                                .pointer_mut()
                                .on_move(region, position, modifiers, None);
                        }
                    });
                }
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            if !down_viewport_hitbox.is_hovered_at(event.position, window) {
                return;
            }
            let ctx = HitContext {
                viewport: viewport_bounds,
                tiles: &down_rects,
                entries: &down_regions,
                selected: down_selected.as_ref(),
                scrollbar: scrollbar_snapshot,
                show_overlay_buttons: false,
            };
            let region = resolve_hit(&ctx, event.position);
            let _ = down_state.update(cx, |state, cx| {
                // Manual marquee (#143, VW-09): in an active
                // manual mode any press over a page starts the
                // drag here, even over an entry or handle
                // (legacy hit_tile runs before every entry
                // affordance), instead of move/resize,
                // transform or selection. The resolver already
                // claimed the scrollbar first, so scrollbar
                // drags still scroll in manual mode, as in
                // legacy; every other region is swallowed.
                if manual_mode_snapshot != ManualToolMode::None {
                    if let Some(page_index) = manual_press_page(region) {
                        if state
                            .manual_mut()
                            .begin(page_index, event.position, event.modifiers)
                        {
                            cx.notify();
                        }
                        return;
                    }
                    if !matches!(
                        region,
                        Some(HitRegion::ScrollbarThumb | HitRegion::ScrollbarTrack)
                    ) {
                        return;
                    }
                }
                // Gradient-angle press (#142): the stop
                // squares claim the press ahead of the
                // toolbar and handles (legacy precedence).
                if let Some(gradient) = &down_gradient
                    && let Some(endpoint) = gradient.hit(event.position)
                    && let Some(seed) = down_seeds.iter().find(|seed| {
                        seed.page_index == gradient.spec.page_index && seed.id == gradient.spec.id
                    })
                {
                    let mut transform_seed = TransformSeed::from_move_resize_seed(seed);
                    transform_seed.gradient_box = Some(gradient.box_bounds);
                    if state.transform_mut().begin_gradient(
                        transform_seed,
                        gradient.spec.field,
                        gradient.spec.angle,
                        endpoint,
                        event.position,
                    ) {
                        return;
                    }
                }
                // Rotate-knob press (#142): ahead of entry
                // and handle presses, behind the toolbar
                // region (#146 keeps its precedence).
                if !matches!(region, Some(HitRegion::ToolbarButton { .. }))
                    && let Some(rotate) = down_rotate
                    && hit_rotate_handle(rotate, event.position)
                    && let Some(selected) = down_selected
                    && let Some(seed) = down_seeds.iter().find(|seed| {
                        seed.page_index == selected.page_index && seed.id == selected.id
                    })
                {
                    let transform_seed = TransformSeed::from_move_resize_seed(seed);
                    if state
                        .transform_mut()
                        .begin_rotate(transform_seed, event.position)
                    {
                        return;
                    }
                }
                // Entry/handle presses (#141): the
                // move/resize machine owns the gesture -
                // pending until the drag threshold, one
                // commit at release - so the pointer
                // machine never sees them and no
                // DragStarted/EntryClicked double-fires.
                // An unseeded region (no resolved frame
                // this paint) falls through to it.
                let pressed = match region {
                    Some(HitRegion::Entry { page_index, id }) => Some((page_index, id, None)),
                    Some(HitRegion::ResizeHandle {
                        page_index,
                        id,
                        handle,
                    }) => Some((page_index, id, Some(handle))),
                    _ => None,
                };
                if let Some((page_index, id, handle)) = pressed
                    && let Some(seed) = down_seeds
                        .iter()
                        .find(|seed| seed.page_index == page_index && seed.id == id)
                {
                    let seed = *seed;
                    // Command + handle (#142): distort a
                    // corner or skew an edge through the
                    // transform machine instead of resizing
                    // (legacy modifier routing).
                    let mut begun = false;
                    if let Some(handle) = handle
                        && let Some(transform) = handle_transform(handle, event.modifiers)
                    {
                        let transform_seed = TransformSeed::from_move_resize_seed(&seed);
                        begun =
                            match transform {
                                HandleTransform::Distort { corner } => state
                                    .transform_mut()
                                    .begin_distort(transform_seed, corner, event.position),
                                HandleTransform::Skew { handle } => state
                                    .transform_mut()
                                    .begin_skew(transform_seed, handle, event.position),
                            };
                    }
                    let begun = begun
                        || match handle {
                            Some(handle) => {
                                state
                                    .move_resize_mut()
                                    .begin_resize(seed, handle, event.position)
                            }
                            None => state.move_resize_mut().begin_move(
                                seed,
                                event.position,
                                event.click_count,
                            ),
                        };
                    if begun {
                        return;
                    }
                }
                // Entry toolbar (#146): the panel's
                // hosted overlay buttons own toolbar
                // clicks. The painted hit region keeps
                // resolver precedence (hover cursor,
                // context-menu target) but must not
                // start a pointer press underneath the
                // overlay.
                if matches!(region, Some(HitRegion::ToolbarButton { .. })) {
                    return;
                }
                let outcome = state.pointer_mut().on_down(
                    region,
                    event.position,
                    event.modifiers,
                    event.click_count,
                    scrollbar_snapshot,
                );
                if let Some(offset) = outcome.scroll_to {
                    state.set_scroll_offset_y(offset, cx);
                }
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });

        let move_state = self.viewer_state.clone();
        let move_rects = tile_rects.clone();
        let move_regions = entry_regions.clone();
        let move_selected = selected_snapshot;
        let move_viewport_hitbox = prepaint.viewport_hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let _ = move_state.update(cx, |state, cx| {
                let press_active = state.pointer().is_press_active();
                // A manual drag captures moves past the
                // viewport edge like a pointer press does.
                if state.manual().active().is_some() {
                    if state.manual_mut().update(event.position, event.modifiers) {
                        cx.notify();
                    }
                    return;
                }
                // Move/resize drag (#141): captures moves
                // past the viewport edge like a press;
                // notify only while the preview changes
                // (the machine owns threshold + maths).
                if state.move_resize().active().is_some() {
                    if state
                        .move_resize_mut()
                        .update(event.position, event.modifiers)
                    {
                        cx.notify();
                    }
                    return;
                }
                // Transform drag (#142): captures moves
                // past the viewport edge like the other
                // drag machines; notify only while the
                // preview changes (the machine owns
                // threshold + maths).
                if state.transform().active().is_some() {
                    if state
                        .transform_mut()
                        .update(event.position, event.modifiers)
                    {
                        cx.notify();
                    }
                    return;
                }
                if !press_active && !move_viewport_hitbox.is_hovered_at(event.position, window) {
                    return;
                }
                let hover_region = if press_active {
                    None
                } else {
                    let ctx = HitContext {
                        viewport: viewport_bounds,
                        tiles: &move_rects,
                        entries: &move_regions,
                        selected: move_selected.as_ref(),
                        scrollbar: scrollbar_snapshot,
                        show_overlay_buttons: false,
                    };
                    resolve_hit(&ctx, event.position)
                };
                // Live scrollbar geometry at the current
                // offset, rebuilt per move (as legacy
                // rebuilt thumb_rect); the grab offset
                // stored in the press does the rest.
                let drag_geometry = state.scrollbar().map(|geometry| ScrollDragGeometry {
                    track: geometry.track,
                    thumb: geometry.thumb,
                    content_height: state.content_height(),
                    viewport_height: state
                        .viewport_bounds()
                        .map(|measured| measured.size.height)
                        .unwrap_or_else(|| px(0.0)),
                });
                let outcome = state.pointer_mut().on_move(
                    hover_region,
                    event.position,
                    event.modifiers,
                    drag_geometry,
                );
                if let Some(offset) = outcome.scroll_to {
                    state.set_scroll_offset_y(offset, cx);
                }
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });

        let up_state = self.viewer_state.clone();
        let up_tiles = marquee_tiles.clone();
        let up_content_width = content_width_snapshot;
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            let _ = up_state.update(cx, |state, cx| {
                // Manual marquee release (#143): convert the
                // finished drag once (adjusted with the
                // release modifiers, legacy parity) and emit
                // exactly one SelectionCompleted with the
                // accepted spans; an empty conversion (click,
                // sub-minimum drag) emits nothing but still
                // repaints to clear the rubber band.
                if let Some((mode, drag)) = state.manual_mut().finish() {
                    let window_rect = drag.adjusted_bounds(event.modifiers);
                    let content_rect = super::marquee::content_bounds(
                        window_rect,
                        viewport_bounds.origin,
                        state.scroll_offset_y(),
                    );
                    let spans = super::marquee::spans_for_content_bounds(
                        &up_tiles,
                        up_content_width,
                        content_rect,
                    );
                    if !spans.is_empty() {
                        cx.emit(ManualEvent::SelectionCompleted { mode, spans });
                    }
                    cx.notify();
                    return;
                }
                // Transform release (#142): finish
                // recomputes at the release point and hands
                // the outcome out once; its event is the
                // editor one model commit for the drag (or
                // the one gradient-angle style commit).
                if let Some(outcome) = state
                    .transform_mut()
                    .finish(event.position, event.modifiers)
                {
                    cx.emit(outcome.event());
                    cx.notify();
                    return;
                }
                // Move/resize release (#141): finish hands
                // the outcome out once; its event is the
                // editor's one model commit for the drag
                // (or the click-side selection). This
                // press never reached the pointer machine,
                // so there is no second release to consume.
                if let Some(outcome) = state.move_resize_mut().finish() {
                    cx.emit(outcome.event());
                    // VW-08: entry presses bypass the pointer
                    // machine, so forward the click it would
                    // have emitted. The count lets the editor's
                    // inline-edit subscriber open the overlay on
                    // the second press of a real double-click.
                    if let MoveResizeOutcome::Click {
                        page_index,
                        id,
                        click_count,
                    } = outcome
                        && click_count >= 2
                    {
                        cx.emit(ViewerEvent::EntryClicked {
                            page_index,
                            id,
                            click_count,
                        });
                    }
                    cx.notify();
                    return;
                }
                let outcome = state.pointer_mut().on_up(event.modifiers);
                if let Some(event) = outcome.event {
                    cx.emit(event);
                }
                if outcome.notify {
                    cx.notify();
                }
            });
        });

        // Wheel and trackpad scrolling (#257): the viewer
        // owns its viewport, so a wheel over it scrolls the
        // same retained offset the scrollbar drag drives
        // (#137), with the same clamp and anchor path, and
        // the next prepaint publishes the new visible range.
        // Capture phase with should_handle_scroll follows
        // the custom-Element wheel pattern (element.md,
        // CarouselScrollMask): the viewer claims scrolling
        // under a surface that blocks ordinary pointer
        // input, and stopping propagation after a real move
        // keeps any outer scroll owner from scrolling too.
        let wheel_state = self.viewer_state.clone();
        let wheel_viewport_hitbox = prepaint.viewport_hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if !phase.capture() || !wheel_viewport_hitbox.should_handle_scroll(window) {
                return;
            }
            let delta = wheel_scroll_delta(event.delta, window.line_height());
            if f32::from(delta) == 0.0 {
                return;
            }
            let changed = wheel_state.update(cx, |state, cx| state.scroll_by(delta, cx));
            if changed {
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use easyscanlate_model::ImageId;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, RenderImage,
        Styled as _, TestAppContext, Window, div, px,
    };

    use super::{
        CompareConfig, HitRegion, PageView, ViewerElement, content_width, layout_tiles,
        manual_press_page, selection_chrome_visible, selection_visible, visible_range,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::toolbar::ManualToolMode;
    use crate::features::project::viewer::ViewerState;
    use crate::features::project::viewer::interaction::manual::ManualEvent;
    use crate::features::project::viewer::marquee::{ManualSpan, PageRect};

    /// Acceptance (VW-06 visibility): the selected-entry
    /// decorations show only when nothing else owns the entry.
    /// A manual mode, the inline editor's hidden text, and a
    /// started drag each hide them (legacy
    /// draw_selection_decorations early returns); an idle
    /// selection shows them. A sub-threshold press leaves the
    /// drag unstarted, so the caller's is_started() gate keeps
    /// the chrome visible until the pointer crosses it.
    #[test]
    fn selection_decorations_hide_in_manual_edit_and_drag() {
        assert!(selection_chrome_visible(ManualToolMode::None, false, false));
        assert!(!selection_chrome_visible(
            ManualToolMode::Inpaint,
            false,
            false
        ));
        assert!(!selection_chrome_visible(ManualToolMode::Ocr, false, false));
        assert!(!selection_chrome_visible(ManualToolMode::None, true, false));
        assert!(!selection_chrome_visible(ManualToolMode::None, false, true));
        assert!(!selection_chrome_visible(ManualToolMode::Ocr, true, true));
    }

    /// Acceptance (VW-09): a manual mode owns the canvas, so
    /// even a stale selected-entry snapshot paints no outline,
    /// handles or toolbar; outside a mode the snapshot passes
    /// through.
    #[test]
    fn manual_mode_hides_the_selection_snapshot() {
        let id = easyscanlate_model::EntryId(1);
        assert_eq!(selection_visible(ManualToolMode::None, Some(id)), Some(id));
        assert_eq!(selection_visible(ManualToolMode::Inpaint, Some(id)), None);
        assert_eq!(selection_visible(ManualToolMode::Ocr, Some(id)), None);
        assert_eq!(selection_visible(ManualToolMode::None, None), None);
    }

    /// Acceptance (VW-09): in a manual mode a press over a
    /// page starts the marquee even when the resolver reports
    /// an entry or a resize handle there; the scrollbar,
    /// toolbar and bare viewport never start one.
    #[test]
    fn manual_press_maps_page_regions_to_the_marquee() {
        let id = easyscanlate_model::EntryId(1);
        assert_eq!(
            manual_press_page(Some(HitRegion::Tile { page_index: 2 })),
            Some(2)
        );
        assert_eq!(
            manual_press_page(Some(HitRegion::Entry { page_index: 2, id })),
            Some(2)
        );
        assert_eq!(
            manual_press_page(Some(HitRegion::ResizeHandle {
                page_index: 1,
                id,
                handle: super::super::hit_test::ResizeHandle::SE
            })),
            Some(1)
        );
        assert_eq!(manual_press_page(Some(HitRegion::ScrollbarThumb)), None);
        assert_eq!(manual_press_page(Some(HitRegion::ScrollbarTrack)), None);
        assert_eq!(
            manual_press_page(Some(HitRegion::ToolbarButton {
                page_index: 0,
                id,
                button: 0
            })),
            None
        );
        assert_eq!(manual_press_page(Some(HitRegion::Viewport)), None);
        assert_eq!(manual_press_page(None), None);
    }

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

    fn hundred_pages() -> Vec<PageView> {
        (0..100).map(|id| page(id, 100.0, 100.0)).collect()
    }

    /// Acceptance (VW-02): pages stack flush at the
    /// leading edge with no inter-page gap, and the only
    /// reserved band is the legacy scrollbar gutter (an 8px
    /// track plus its 2px margin). The gutter is physical
    /// chrome in the legacy viewer, so zoom never changes
    /// it.
    #[test]
    fn content_width_reserves_scrollbar_gutter_and_stacks_flush() {
        assert_eq!(content_width(px(412.0)), px(402.0));
        assert_eq!(content_width(px(124.0)), px(114.0));
        assert_eq!(content_width(px(10.0)), px(0.0));
        assert_eq!(content_width(px(4.0)), px(0.0));

        let pages = vec![
            page(0, 100.0, 100.0),
            page(1, 100.0, 50.0),
            page(2, 50.0, 100.0),
        ];
        let (spans, content_height, width) = layout_tiles(&pages, px(124.0));
        assert_eq!(width, px(114.0));
        assert_eq!(spans[0].y, px(0.0));
        assert_eq!(spans[0].height, px(114.0));
        // Flush: the next page starts exactly where the
        // previous one ended.
        assert_eq!(spans[1].y, px(114.0));
        assert_eq!(spans[1].height, px(57.0));
        assert_eq!(spans[2].y, px(171.0));
        assert_eq!(spans[2].height, px(228.0));
        assert_eq!(content_height, px(399.0));
    }

    /// Acceptance: a 100-page fixture resolves to only
    /// the visible pages at the top, and to the final
    /// page when scrolled to the bottom.
    #[test]
    fn visible_range_covers_first_and_last_of_100_pages() {
        let pages = hundred_pages();
        let (spans, content_height, _width) = layout_tiles(&pages, px(124.0));
        assert_eq!(content_height, px(11400.0));

        let at_top = visible_range(&spans, px(0.0), px(224.0));
        assert_eq!(at_top, 0..2, "only the pages on screen are visible");

        let bottom_scroll = px(f32::from(content_height) - 224.0);
        let at_bottom = visible_range(&spans, bottom_scroll, px(224.0));
        assert_eq!(at_bottom, 98..100);
        assert!(
            at_bottom.contains(&99),
            "last page is visible at the bottom"
        );

        // Strict legacy intersection: a tile ending
        // exactly at the scroll top is not visible.
        let at_edge = visible_range(&spans, px(114.0), px(224.0));
        assert_eq!(at_edge, 1..3);
    }

    /// Empty project and scrolled-past-the-end both yield
    /// an empty range instead of a bogus page.
    #[test]
    fn visible_range_is_empty_without_pages_or_past_the_end() {
        let (empty_spans, empty_height, _w) = layout_tiles(&[], px(124.0));
        assert_eq!(empty_height, px(0.0));
        assert_eq!(visible_range(&empty_spans, px(0.0), px(224.0)), 0..0);

        let pages = hundred_pages();
        let (spans, _h, _w) = layout_tiles(&pages, px(124.0));
        assert_eq!(visible_range(&spans, px(99999.0), px(224.0)), 100..100);
    }

    struct ViewerHost {
        pages: Rc<Vec<PageView>>,
        state: Entity<ViewerState>,
        manual_mode: ManualToolMode,
        manual_selections: Rc<Vec<ManualSpan>>,
    }

    impl Render for ViewerHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(124.0)).h(px(224.0)).child(ViewerElement::new(
                self.pages.clone(),
                self.state.clone(),
                self.manual_mode,
                self.manual_selections.clone(),
            ))
        }
    }

    /// Acceptance (visual): the mounted element paints
    /// from the 100-page fixture, prepaint publishes the
    /// first pages' range at scroll 0, and after jumping
    /// the retained scroll offset to the bottom the same
    /// surface publishes a range ending at the last page.
    #[gpui_kit::test]
    fn viewer_element_paints_100_page_fixture_first_and_last(cx: &mut TestAppContext) {
        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let pages: Rc<Vec<PageView>> = Rc::new(
            (0..100)
                .map(|id| PageView {
                    image_id: ImageId(id),
                    width: 100.0,
                    height: 100.0,
                    image: Some(Arc::clone(&image)),
                    thumb: Some(Arc::clone(&image)),
                    full: None,
                    thumb_failed: false,
                    inpaint_layers: Vec::new(),
                    entries: Vec::new(),
                })
                .collect(),
        );
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, cx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
            manual_mode: ManualToolMode::None,
            manual_selections: Rc::new(Vec::new()),
        });
        cx.update(|window, cx| window.render_frame(cx));

        let at_top = state.read_with(cx, |state, _cx| state.visible_range());
        assert_eq!(at_top, Some(0..2), "first pages visible at scroll 0");
        let bounds = state.read_with(cx, |state, _cx| state.viewport_bounds());
        let bounds = bounds.expect("prepaint publishes viewport bounds");
        assert_eq!(f32::from(bounds.size.width), 124.0);
        assert_eq!(f32::from(bounds.size.height), 224.0);

        // Flush stacking (#137/VW-02): 100 square pages
        // fill the 124px viewport minus the 10px scrollbar
        // gutter, with no vertical padding or gaps.
        let rem = f32::from(cx.update(|window, _cx| window.rem_size()));
        let page_height = 124.0 - 10.0;
        let expected_content = 100.0 * page_height;
        let content_height = state.read_with(cx, |state, _cx| state.content_height());
        assert!(
            (f32::from(content_height) - expected_content).abs() <= 0.01,
            "100 pages stack to the rem-derived height: {content_height:?} vs {expected_content}"
        );
        let rem_seen = state.read_with(cx, |state, _cx| state.last_rem_size());
        assert_eq!(
            rem_seen,
            Some(px(rem)),
            "prepaint records the frame rem size"
        );

        // At scroll 0 the scrollbar thumb sits at the
        // track top (#137 geometry published on the state).
        let scrollbar = state.read_with(cx, |state, _cx| state.scrollbar());
        let scrollbar = scrollbar.expect("scrollbar published while content overflows");
        assert_eq!(scrollbar.thumb.origin.y, scrollbar.track.origin.y);

        // Scroll to the very bottom through the retained
        // state (the #137 seam), then repaint.
        let bottom = px(f32::from(content_height) - 224.0);
        cx.update(|_window, cx| {
            state.update(cx, |state, cx| {
                state.set_scroll_offset_y(bottom, cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));

        let at_bottom = state.read_with(cx, |state, _cx| state.visible_range());
        let at_bottom = at_bottom.expect("range published at the bottom");
        assert_eq!(
            at_bottom.end, 100,
            "range ends at the last page at the bottom"
        );
        assert!(
            at_bottom.contains(&99),
            "last page is visible at the bottom"
        );

        // At max offset the thumb bottom reaches the track
        // bottom: the scrollbar reflects the bottom.
        let scrollbar = state.read_with(cx, |state, _cx| state.scrollbar());
        let scrollbar = scrollbar.expect("scrollbar still published at the bottom");
        let thumb_bottom = f32::from(scrollbar.thumb.origin.y + scrollbar.thumb.size.height);
        let track_bottom = f32::from(scrollbar.track.origin.y + scrollbar.track.size.height);
        assert!(
            (thumb_bottom - track_bottom).abs() <= 0.01,
            "thumb reaches track bottom at max offset: {thumb_bottom} vs {track_bottom}"
        );
    }

    /// Acceptance (#257): a wheel event over the mounted
    /// viewer scrolls the retained offset through the same
    /// seam the scrollbar drives, prepaint republishes the
    /// moved visible range, and both line and pixel deltas
    /// clamp at the content ends.
    #[gpui_kit::test]
    fn viewer_wheel_scrolls_offset_and_visible_range(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, ScrollEvent, point};

        cx.update(init_app);
        let pages: Rc<Vec<PageView>> = Rc::new(hundred_pages());
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
            manual_mode: ManualToolMode::None,
            manual_selections: Rc::new(Vec::new()),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let cursor = point(viewport.origin.x + px(20.0), viewport.origin.y + px(20.0));
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert_eq!(offset, px(0.0));
        let range_at_top = state.read_with(vcx, |state, _cx| state.visible_range());
        let line_height = vcx.update(|window, _cx| f32::from(window.line_height()));

        // Wheel down eight lines: GPUI reports content
        // motion, so down is a negative delta; the viewer
        // flips it into a positive content offset.
        vcx.simulate_event(ScrollEvent {
            position: cursor,
            delta: ScrollDelta::Lines(point(0.0, -8.0)),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert!(
            (f32::from(offset) - 8.0 * line_height).abs() <= 0.01,
            "line delta scales by the line height: {offset:?} vs {line_height}"
        );
        let range = state.read_with(vcx, |state, _cx| state.visible_range());
        assert_ne!(range, range_at_top, "the visible range follows the wheel");

        // Trackpad pixels apply 1:1 through the same seam.
        vcx.simulate_event(ScrollEvent {
            position: cursor,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert!(
            (f32::from(offset) - (8.0 * line_height + 40.0)).abs() <= 0.01,
            "pixel delta applies 1:1: {offset:?}"
        );

        // A huge downward delta clamps at the content end
        // and the range reaches the last page, exactly as a
        // scrollbar drag to the bottom does.
        let content_height = state.read_with(vcx, |state, _cx| state.content_height());
        vcx.simulate_event(ScrollEvent {
            position: cursor,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-1_000_000.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        let max = f32::from(content_height) - f32::from(viewport.size.height);
        assert!(
            (f32::from(offset) - max).abs() <= 0.01,
            "wheel clamps at max offset: {offset:?} vs {max}"
        );
        let range = state.read_with(vcx, |state, _cx| state.visible_range());
        let range = range.expect("range published at the bottom");
        assert_eq!(range.end, 100);
        assert!(range.contains(&99));

        // A huge upward delta clamps at zero.
        vcx.simulate_event(ScrollEvent {
            position: cursor,
            delta: ScrollDelta::Pixels(point(px(0.0), px(1_000_000.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert_eq!(offset, px(0.0), "wheel clamps at the content start");
    }

    /// Acceptance (#138): VisualTestContext covers click
    /// and drag over the mounted element. Hovering the
    /// scrollbar thumb records the hover region (and its
    /// pointing-hand cursor mapping); pressing it, moving,
    /// and releasing scrolls through the #137 seam to the
    /// pure drag-maths offset and emits DragStarted /
    /// DragEnded exactly once (a repeated release emits
    /// nothing); a tile press/release is a click-side
    /// gesture with no drag events and no stuck press.
    #[gpui_kit::test]
    fn viewer_scrollbar_drag_scrolls_and_emits_once(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::{CursorStyle, Modifiers, MouseButton, point};

        use crate::features::project::viewer::hit_test::{
            scrollbar_grab_offset, scrollbar_offset_for_pointer,
        };
        use crate::features::project::viewer::input::{
            HitRegion, ViewerDragKind, ViewerEvent, cursor_for_region,
        };

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let pages: Rc<Vec<PageView>> = Rc::new(
            (0..100)
                .map(|id| PageView {
                    image_id: ImageId(id),
                    width: 100.0,
                    height: 100.0,
                    image: Some(Arc::clone(&image)),
                    thumb: Some(Arc::clone(&image)),
                    full: None,
                    thumb_failed: false,
                    inpaint_layers: Vec::new(),
                    entries: Vec::new(),
                })
                .collect(),
        );
        let state = cx.new(|_| ViewerState::new());

        // Record every ViewerEvent delivered after this
        // subscription (the home_view test pattern).
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event: &ViewerEvent, _app| {
                seen.borrow_mut().push(*event);
            })
        });

        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
            manual_mode: ManualToolMode::None,
            manual_selections: Rc::new(Vec::new()),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let geometry = state
            .read_with(vcx, |state, _cx| state.scrollbar())
            .expect("scrollbar published while content overflows");
        let content_height = state.read_with(vcx, |state, _cx| state.content_height());
        let thumb_centre = point(
            geometry.thumb.origin.x + geometry.thumb.size.width / 2.0,
            geometry.thumb.origin.y + geometry.thumb.size.height / 2.0,
        );

        // Hover over the thumb: region recorded, cursor
        // mapping is the pointing hand.
        vcx.simulate_mouse_move(
            thumb_centre,
            Option::<MouseButton>::None,
            Modifiers::default(),
        );
        let hover = state.read_with(vcx, |state, _cx| state.pointer().hover());
        assert_eq!(
            hover,
            Some(HitRegion::ScrollbarThumb),
            "thumb hover recorded"
        );
        assert_eq!(cursor_for_region(hover, false), CursorStyle::PointingHand);

        // Press: DragStarted once, no scroll yet.
        vcx.simulate_mouse_down(thumb_centre, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 1, "one drag-start on press: {events:?}");
            assert_eq!(
                events[0],
                ViewerEvent::DragStarted {
                    kind: ViewerDragKind::Scrollbar,
                    press_point: thumb_centre,
                }
            );
        }
        assert!(
            state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "press active after thumb press"
        );

        // Drag down: the offset follows the pure legacy
        // grab maths and no second start fires.
        let move_to = point(thumb_centre.x, viewport.origin.y + px(120.0));
        vcx.simulate_mouse_move(move_to, MouseButton::Left, Modifiers::default());
        let expected = scrollbar_offset_for_pointer(
            move_to.y,
            geometry.track,
            geometry.thumb,
            scrollbar_grab_offset(thumb_centre.y, geometry.thumb),
            content_height,
            viewport.size.height,
        );
        let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
        assert!(
            (f32::from(offset) - f32::from(expected)).abs() <= 0.01,
            "drag scrolls to the grab-maths offset: {offset:?} vs {expected:?}"
        );
        assert!(offset != px(0.0), "drag moved the offset from the top");
        assert_eq!(
            seen_events.borrow().len(),
            1,
            "no second drag-start during the drag"
        );

        // Release away from the thumb: DragEnded once;
        // a repeated release re-emits nothing.
        let release_at = point(viewport.origin.x + px(5.0), viewport.origin.y + px(5.0));
        vcx.simulate_mouse_up(release_at, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 2, "drag-end fires on release: {events:?}");
            assert_eq!(
                events[1],
                ViewerEvent::DragEnded {
                    kind: ViewerDragKind::Scrollbar,
                    press_point: thumb_centre,
                }
            );
        }
        assert!(
            !state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "press cleared on release"
        );
        vcx.simulate_mouse_up(release_at, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "repeated release emits nothing"
        );

        // Click side: hovering a page tile records the
        // tile region; press+release emits no drag events
        // and leaves no stuck press.
        let tile_point = point(viewport.origin.x + px(20.0), viewport.origin.y + px(20.0));
        vcx.simulate_mouse_move(
            tile_point,
            Option::<MouseButton>::None,
            Modifiers::default(),
        );
        let hover = state.read_with(vcx, |state, _cx| state.pointer().hover());
        assert!(
            matches!(hover, Some(HitRegion::Tile { .. })),
            "tile hover recorded: {hover:?}"
        );
        vcx.simulate_mouse_down(tile_point, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(tile_point, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "tile click emits no drag events"
        );
        assert!(
            !state.read_with(vcx, |state, _cx| state.pointer().is_press_active()),
            "tile click leaves no stuck press"
        );
    }

    /// Acceptance (visual, mounted): tiered tiles paint
    /// through the element -- a thumb-only page carrying an
    /// inpaint layer, a full-tier page, and a failed page
    /// on the placeholder path -- at the top range and,
    /// after scrolling to the bottom, at the last page.
    /// The pure placement/clipping/tier maths is pinned in
    /// paint_pages::tests; this mounts the paint phase over
    /// the same 124x224 host so the wiring itself is covered.
    #[gpui_kit::test]
    fn viewer_paints_tiered_pages_with_inpaint_and_placeholder(cx: &mut TestAppContext) {
        use crate::features::project::page_cache::PageInpaintLayer;

        cx.update(init_app);
        let thumb: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let full: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba([30, 200, 90, 255])),
        )]));
        let patch: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([30, 90, 200, 255])),
        )]));
        let pages: Rc<Vec<PageView>> = Rc::new(vec![
            // Thumb tier now, full later; one inpaint patch.
            PageView {
                image_id: ImageId(0),
                width: 100.0,
                height: 100.0,
                image: Some(Arc::clone(&thumb)),
                thumb: Some(Arc::clone(&thumb)),
                full: None,
                thumb_failed: false,
                inpaint_layers: vec![PageInpaintLayer::new(
                    [10.0, 10.0, 20.0, 20.0],
                    None,
                    patch,
                    2,
                    2,
                )],
                entries: Vec::new(),
            },
            // Full tier ready: paints full over any thumb.
            PageView {
                image_id: ImageId(1),
                width: 100.0,
                height: 100.0,
                image: Some(Arc::clone(&full)),
                thumb: Some(Arc::clone(&thumb)),
                full: Some(full),
                thumb_failed: false,
                inpaint_layers: Vec::new(),
                entries: Vec::new(),
            },
            // Failed decode: placeholder path, no image.
            PageView {
                image_id: ImageId(2),
                width: 100.0,
                height: 100.0,
                image: None,
                thumb: None,
                full: None,
                thumb_failed: true,
                inpaint_layers: Vec::new(),
                entries: Vec::new(),
            },
        ]);
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, cx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
            manual_mode: ManualToolMode::None,
            manual_selections: Rc::new(Vec::new()),
        });
        cx.update(|window, cx| window.render_frame(cx));

        let at_top = state.read_with(cx, |state, _cx| state.visible_range());
        let at_top = at_top.expect("range published with tiered pages");
        assert_eq!(at_top.start, 0);
        assert!(
            at_top.contains(&0) && at_top.contains(&1),
            "tiered pages visible"
        );

        // Scroll to the bottom so the placeholder page
        // paints, then repaint without a panic.
        let content_height = state.read_with(cx, |state, _cx| state.content_height());
        let bottom = px(f32::from(content_height) - 224.0);
        cx.update(|_window, cx| {
            state.update(cx, |state, cx| {
                state.set_scroll_offset_y(bottom, cx);
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        let at_bottom = state.read_with(cx, |state, _cx| state.visible_range());
        let at_bottom = at_bottom.expect("range published at the bottom");
        assert_eq!(at_bottom.end, 3, "placeholder page reached at the bottom");
        assert!(at_bottom.contains(&2));
    }
    /// Host for the compare test: like ViewerHost but
    /// the element takes a switchable CompareConfig, so
    /// one mounted surface can flip View to Compare and
    /// back exactly as the panel re-renders it.
    struct CompareHost {
        pages: Rc<Vec<PageView>>,
        state: Entity<ViewerState>,
        config: CompareConfig,
    }

    impl Render for CompareHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(260.0)).h(px(224.0)).child(
                ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    crate::features::project::toolbar::ManualToolMode::None,
                    Rc::new(Vec::new()),
                )
                .with_compare_config(self.config),
            )
        }
    }

    /// Acceptance (visual, #144): mounting in View,
    /// scrolling mid-document, then flipping the same
    /// surface to Compare keeps the shared centre
    /// anchor (both panes sit at the same row), halves
    /// the content height at the halved pane width, and
    /// publishes the current pane as the measurement --
    /// the synchronized-scroll contract through the
    /// mode switch. The pure pane/variant maths is
    /// pinned in compare::tests.
    #[gpui_kit::test]
    fn viewer_compare_switch_preserves_anchor_and_halves_content(cx: &mut TestAppContext) {
        use crate::features::project::commands::EditorViewMode;

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let pages: Rc<Vec<PageView>> = Rc::new(
            (0..100)
                .map(|id| PageView {
                    image_id: ImageId(id),
                    width: 100.0,
                    height: 100.0,
                    image: Some(Arc::clone(&image)),
                    thumb: Some(Arc::clone(&image)),
                    full: None,
                    thumb_failed: false,
                    inpaint_layers: Vec::new(),
                    entries: Vec::new(),
                })
                .collect(),
        );
        let state = cx.new(|_| ViewerState::new());
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (host, vcx) = cx.add_window_view(move |_window, _cx| CompareHost {
            pages: host_pages,
            state: host_state,
            config: CompareConfig::default(),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let view_content = state.read_with(vcx, |state, _cx| state.content_height());
        let view_bounds = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("View measurement published");
        assert_eq!(f32::from(view_bounds.size.width), 260.0);

        // Scroll to 40 percent of the View content and
        // record the centre anchor both panes must keep.
        let mid = px(f32::from(view_content) * 0.4);
        vcx.update(|_window, cx| {
            state.update(cx, |state, cx| {
                state.set_scroll_offset_y(mid, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let anchor_before = state.read_with(vcx, |state, _cx| state.anchor());
        assert!(
            anchor_before > 0.3 && anchor_before < 0.5,
            "anchor {anchor_before}"
        );

        // Flip the same mounted surface to Compare.
        vcx.update(|_window, cx| {
            host.update(cx, |host, cx| {
                host.config = CompareConfig {
                    mode: EditorViewMode::Compare,
                    ..CompareConfig::default()
                };
                cx.notify();
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let compare_content = state.read_with(vcx, |state, _cx| state.content_height());
        let compare_bounds = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("Compare measurement published");
        // The measurement pane is the current (right)
        // pane: (260 - 2px gap) / 2 = 129 wide.
        assert_eq!(f32::from(compare_bounds.size.width), 129.0);
        assert!(
            f32::from(compare_content) < f32::from(view_content) * 0.6,
            "pane content halved: {compare_content:?} vs view {view_content:?}"
        );
        let anchor_after = state.read_with(vcx, |state, _cx| state.anchor());
        assert!(
            (anchor_after - anchor_before).abs() <= 0.01,
            "anchor preserved through View to Compare: {anchor_before} -> {anchor_after}"
        );
        let range = state
            .read_with(vcx, |state, _cx| state.visible_range())
            .expect("range published in Compare");
        assert!(
            range.start < range.end,
            "pages visible in both panes: {range:?}"
        );
    }

    /// Acceptance (#143): VisualTestContext covers the
    /// marquee drag and the mode switch over the mounted
    /// element. In manual OCR a tile drag emits exactly
    /// one SelectionCompleted with the expected image
    /// span; switching the snapshot to inpaint re-routes
    /// the next drag under that mode, switching to None
    /// mid-drag cancels cleanly (no event), and with no
    /// mode active a tile drag emits nothing.
    #[gpui_kit::test]
    fn viewer_marquee_drags_and_mode_switches_cleanly(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, point};

        cx.update(init_app);
        let pages: Rc<Vec<PageView>> = Rc::new(
            (0..3)
                .map(|id| PageView {
                    image_id: ImageId(id),
                    width: 100.0,
                    height: 100.0,
                    image: None,
                    thumb: None,
                    full: None,
                    thumb_failed: false,
                    inpaint_layers: Vec::new(),
                    entries: Vec::new(),
                })
                .collect(),
        );
        let state = cx.new(|_| ViewerState::new());

        // Record every ManualEvent delivered after this
        // subscription.
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event: &ManualEvent, _app| {
                seen.borrow_mut().push(event.clone());
            })
        });

        let host_pages = pages.clone();
        let host_state = state.clone();
        let (host, mut vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
            pages: host_pages,
            state: host_state,
            manual_mode: ManualToolMode::Ocr,
            manual_selections: Rc::new(Vec::new()),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        // Page 0 tile geometry: the page starts flush at
        // the viewport origin (VW-02), content width is
        // the 124px viewport minus the 10px scrollbar
        // gutter.
        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let scale = (124.0 - 10.0) / 100.0;
        assert!(scale > 0.0, "content width positive");
        let press = point(viewport.origin.x + px(10.0), viewport.origin.y + px(10.0));
        let release = point(viewport.origin.x + px(40.0), viewport.origin.y + px(35.0));
        let expected = ManualSpan {
            page_index: 0,
            rect: PageRect {
                x: 10.0 / scale,
                y: 10.0 / scale,
                width: 30.0 / scale,
                height: 25.0 / scale,
            },
        };
        let close = |a: f32, b: f32| (a - b).abs() <= 0.01;
        let assert_span = |event: &ManualEvent, mode: ManualToolMode| {
            let ManualEvent::SelectionCompleted {
                mode: got_mode,
                spans,
            } = event
            else {
                panic!("expected a completed selection, got {event:?}");
            };
            assert_eq!(*got_mode, mode);
            assert_eq!(spans.len(), 1, "single-page drag, one span: {spans:?}");
            let got = spans[0];
            assert_eq!(got.page_index, expected.page_index);
            assert!(
                close(got.rect.x, expected.rect.x)
                    && close(got.rect.y, expected.rect.y)
                    && close(got.rect.width, expected.rect.width)
                    && close(got.rect.height, expected.rect.height),
                "span {got:?} vs expected {expected:?}"
            );
        };
        let set_mode = |vcx: &mut VisualTestContext, mode: ManualToolMode| {
            let host = host.clone();
            vcx.update(|_window, cx| {
                host.update(cx, |host, cx| {
                    host.manual_mode = mode;
                    cx.notify();
                });
            });
            vcx.update(|window, cx| window.render_frame(cx));
        };

        // OCR drag: press starts the machine, release
        // emits exactly one completion with the span.
        vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
        assert!(
            state.read_with(vcx, |state, _cx| state.manual().active().is_some()),
            "OCR press starts the marquee drag"
        );
        vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
        vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 1, "one completion per drag: {events:?}");
            assert_span(&events[0], ManualToolMode::Ocr);
        }
        assert!(
            state.read_with(vcx, |state, _cx| state.manual().active().is_none()),
            "drag cleared on release"
        );
        vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            1,
            "repeated release emits nothing"
        );

        // Switch to inpaint: prepaint syncs the mode and
        // the next identical drag completes under it.
        set_mode(&mut vcx, ManualToolMode::Inpaint);
        assert_eq!(
            state.read_with(vcx, |state, _cx| state.manual().mode()),
            ManualToolMode::Inpaint,
            "prepaint synced the mode switch"
        );
        vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
        vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 2, "inpaint drag completes once: {events:?}");
            assert_span(&events[1], ManualToolMode::Inpaint);
        }

        // Switch to None mid-drag: the in-flight drag is
        // cancelled by the sync, release emits nothing.
        vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
        assert!(
            state.read_with(vcx, |state, _cx| state.manual().active().is_some()),
            "drag in flight before the switch"
        );
        set_mode(&mut vcx, ManualToolMode::None);
        assert!(
            state.read_with(vcx, |state, _cx| state.manual().active().is_none()),
            "mid-drag switch cancels cleanly"
        );
        vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
        vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "cancelled drag emits nothing"
        );

        // No mode: a tile drag is a plain pointer click
        // with no marquee event.
        vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
        vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
        assert_eq!(seen_events.borrow().len(), 2, "no mode, no marquee event");
        assert!(
            !state.read_with(vcx, |state, _cx| state.manual().active().is_some()),
            "no drag left behind"
        );
    }

    /// Host for the move/resize test: like ViewerHost
    /// but the element takes the #141 selected-entry
    /// snapshot, so handles paint and route.
    struct SelectionHost {
        pages: Rc<Vec<PageView>>,
        state: Entity<ViewerState>,
        selected: Option<easyscanlate_model::EntryId>,
        /// Styling-picker-gated gradient source (VW-12).
        gradient_source: Option<super::super::handles::GradientHandleSource>,
    }

    impl Render for SelectionHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(124.0)).h(px(224.0)).child(
                ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    ManualToolMode::None,
                    Rc::new(Vec::new()),
                )
                .with_selected_entry(self.selected)
                .with_gradient_handle_source(self.gradient_source),
            )
        }
    }

    /// Acceptance (#141, visual): VisualTestContext
    /// covers click-select, drag-move, and SE resize
    /// over the mounted element. A click emits one
    /// EntryClicked; a move drag previews the quad in
    /// ViewerState with no event until release, then
    /// emits exactly one EntryMoved at the image-space
    /// delta; an SE handle drag emits exactly one
    /// EntryResized. Repeated releases emit nothing.
    #[gpui_kit::test]
    fn viewer_click_move_and_resize_commit_once_at_release(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use easyscanlate_model::{EntryId, Quad};
        use gpui_kit::{Modifiers, MouseButton, point};

        use super::super::hit_test::ResizeHandle;
        use super::super::interaction::move_resize::MoveResizeEvent;
        use super::super::text::EntryTextData;

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let entry_quad = Quad::from_xyxy(100.0, 100.0, 300.0, 200.0);
        let pages: Rc<Vec<PageView>> = Rc::new(vec![PageView {
            image_id: ImageId(0),
            width: 1000.0,
            height: 1000.0,
            image: Some(Arc::clone(&image)),
            thumb: Some(Arc::clone(&image)),
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries: vec![EntryTextData {
                id: EntryId(7),
                text: "hello".to_string(),
                quad: entry_quad,
                style: easyscanlate_model::EntryStyle::default(),
                hide_text: false,
            }],
        }]);
        let state = cx.new(|_| ViewerState::new());
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
                seen.borrow_mut().push(*event);
            })
        });
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| SelectionHost {
            pages: host_pages,
            state: host_state,
            selected: Some(EntryId(7)),
            gradient_source: None,
        });
        vcx.update(|window, cx| window.render_frame(cx));

        // Tile geometry from the published measurement:
        // flush page origin and the scrollbar gutter,
        // uniform scale over the 1000px source (the
        // move_resize.rs conversion).
        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let tile_width = 124.0 - 10.0;
        let scale = tile_width / 1000.0;
        let at_image = |x: f32, y: f32| {
            point(
                viewport.origin.x + px(x * scale),
                viewport.origin.y + px(y * scale),
            )
        };
        let centre = at_image(200.0, 150.0);

        // Click: one EntryClicked, no quad event.
        vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(
                *events,
                vec![MoveResizeEvent::EntryClicked {
                    page_index: 0,
                    id: EntryId(7)
                }],
                "click selects once: {events:?}"
            );
        }

        // Move drag: preview lives in the retained
        // state mid-drag (no event yet), one
        // EntryMoved at release with the image delta.
        let drag_to = point(centre.x + px(12.0), centre.y + px(10.0));
        vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(
            point(centre.x + px(10.0), centre.y + px(5.0)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        vcx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
        let preview = state
            .read_with(vcx, |state, _cx| {
                state
                    .move_resize()
                    .active()
                    .map(|active| active.current_quad())
            })
            .expect("drag in flight previews");
        let expected = [
            100.0 + 12.0 / scale,
            100.0 + 10.0 / scale,
            300.0 + 12.0 / scale,
            200.0 + 10.0 / scale,
        ];
        for (actual, want) in preview.bounds().iter().zip(expected) {
            assert!(
                (actual - want).abs() <= 0.05,
                "preview bounds {actual} vs {want}"
            );
        }
        assert_eq!(seen_events.borrow().len(), 1, "no commit before release");
        vcx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 2, "one move commit at release: {events:?}");
            match events[1] {
                MoveResizeEvent::EntryMoved {
                    page_index,
                    id,
                    quad,
                } => {
                    assert_eq!((page_index, id), (0, EntryId(7)));
                    for (actual, want) in quad.bounds().iter().zip(expected) {
                        assert!(
                            (actual - want).abs() <= 0.05,
                            "moved bounds {actual} vs {want}"
                        );
                    }
                }
                other => panic!("expected EntryMoved, got {other:?}"),
            }
        }
        vcx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "repeated release emits nothing"
        );

        // SE resize: press on the painted SE anchor,
        // drag out by (10,10) window px, release once.
        let se_anchor = at_image(300.0, 200.0);
        let grow_to = point(se_anchor.x + px(10.0), se_anchor.y + px(10.0));
        vcx.simulate_mouse_down(se_anchor, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(grow_to, Some(MouseButton::Left), Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "no resize commit before release"
        );
        vcx.simulate_mouse_up(grow_to, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 3, "one resize commit at release: {events:?}");
            match events[2] {
                MoveResizeEvent::EntryResized {
                    page_index,
                    id,
                    handle,
                    quad,
                } => {
                    assert_eq!((page_index, id, handle), (0, EntryId(7), ResizeHandle::SE));
                    let want = [100.0, 100.0, 300.0 + 10.0 / scale, 200.0 + 10.0 / scale];
                    for (actual, w) in quad.bounds().iter().zip(want) {
                        assert!((actual - w).abs() <= 0.05, "resized bounds {actual} vs {w}");
                    }
                }
                other => panic!("expected EntryResized, got {other:?}"),
            }
        }
        assert!(
            state.read_with(vcx, |state, _cx| state.move_resize().active().is_none()),
            "drag machine idle after release"
        );
    }

    /// Acceptance (#142, visual): VisualTestContext
    /// covers rotate, distort, skew, and gradient-angle
    /// drags over the mounted element. Each previews in
    /// the retained transform machine with no event
    /// until release, then emits exactly one
    /// TransformEvent: EntryTransformed for the three
    /// quad gestures (rotate preserves the centroid and
    /// edge lengths, distort moves only its corner,
    /// skew only its edge pair) and GradientAngleChanged
    /// for the gradient drag. Repeated releases emit
    /// nothing.
    #[gpui_kit::test]
    fn viewer_transform_handles_commit_once_at_release(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use easyscanlate_model::{EntryId, Quad};
        use gpui_kit::{Modifiers, MouseButton, point};

        use super::super::handles::{GradientField, GradientHandleSource};
        use super::super::interaction::transform::TransformEvent;
        use super::super::text::EntryTextData;

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let entry_quad = Quad::from_xyxy(100.0, 300.0, 500.0, 500.0);
        let mut style = easyscanlate_model::EntryStyle::default();
        style.text_gradient = true;
        style.gradient_angle = 180.0;
        // The styling picker is open on the Fill tab, so
        // the pair paints (VW-12).
        let gradient_source =
            GradientHandleSource::from_style(EntryId(7), GradientField::Fill, &style)
                .expect("fill gradient source");
        let pages: Rc<Vec<PageView>> = Rc::new(vec![PageView {
            image_id: ImageId(0),
            width: 1000.0,
            height: 1000.0,
            image: Some(Arc::clone(&image)),
            thumb: Some(Arc::clone(&image)),
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries: vec![EntryTextData {
                id: EntryId(7),
                text: "hello".to_string(),
                quad: entry_quad,
                style,
                hide_text: false,
            }],
        }]);
        let state = cx.new(|_| ViewerState::new());
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event: &TransformEvent, _app| {
                seen.borrow_mut().push(*event);
            })
        });
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (_host, vcx) = cx.add_window_view(move |_window, _cx| SelectionHost {
            pages: host_pages,
            state: host_state,
            selected: Some(EntryId(7)),
            gradient_source: Some(gradient_source),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let tile_width = 124.0 - 10.0;
        let scale = tile_width / 1000.0;
        let at_image = |x: f32, y: f32| {
            point(
                viewport.origin.x + px(x * scale),
                viewport.origin.y + px(y * scale),
            )
        };
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };

        // Rotate: press the knob 16px above the top-edge
        // midpoint, swing to the right-edge midpoint.
        // A quarter turn about the centroid; preview
        // only until release, one commit.
        let knob = point(
            at_image(300.0, 300.0).x,
            at_image(300.0, 300.0).y - px(16.0),
        );
        let swing_to = at_image(500.0, 400.0);
        vcx.simulate_mouse_down(knob, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(swing_to, Some(MouseButton::Left), Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            0,
            "no rotate commit before release"
        );
        let preview = state
            .read_with(vcx, |state, _cx| {
                state.transform().active().and_then(|a| a.quad_preview())
            })
            .expect("rotate previews mid-drag");
        assert_eq!(preview.0, EntryId(7));
        // TL corner (100,300) about centre (300,400) by
        // +90 degrees lands at (400,200).
        assert!(
            (preview.1.points[0][0] - 400.0).abs() <= 0.1,
            "rotated TL x {}",
            preview.1.points[0][0]
        );
        assert!(
            (preview.1.points[0][1] - 200.0).abs() <= 0.1,
            "rotated TL y {}",
            preview.1.points[0][1]
        );
        for i in 0..4 {
            let [x0, y0] = entry_quad.points[i];
            let [x1, y1] = entry_quad.points[(i + 1) % 4];
            let [rx0, ry0] = preview.1.points[i];
            let [rx1, ry1] = preview.1.points[(i + 1) % 4];
            let before = (x1 - x0).hypot(y1 - y0);
            let after = (rx1 - rx0).hypot(ry1 - ry0);
            assert!(
                (after - before).abs() <= 0.05,
                "edge {i} length preserved by rotation"
            );
        }
        vcx.simulate_mouse_up(swing_to, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 1, "one rotate commit at release: {events:?}");
            match events[0] {
                TransformEvent::EntryTransformed {
                    page_index,
                    id,
                    quad,
                } => {
                    assert_eq!((page_index, id), (0, EntryId(7)));
                    assert_eq!(quad, preview.1, "commit carries the preview quad");
                }
                other => panic!("expected EntryTransformed, got {other:?}"),
            }
        }
        vcx.simulate_mouse_up(swing_to, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            1,
            "repeated release emits nothing"
        );

        // Distort: Ctrl + NW corner drags only that
        // corner, by the window delta in image space.
        let nw = at_image(100.0, 300.0);
        let distort_to = point(nw.x - px(10.0), nw.y - px(10.0));
        vcx.simulate_mouse_down(nw, MouseButton::Left, control);
        vcx.simulate_mouse_move(distort_to, Some(MouseButton::Left), control);
        assert_eq!(
            seen_events.borrow().len(),
            1,
            "no distort commit before release"
        );
        vcx.simulate_mouse_up(distort_to, MouseButton::Left, control);
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 2, "one distort commit at release: {events:?}");
            match events[1] {
                TransformEvent::EntryTransformed { id, quad, .. } => {
                    assert_eq!(id, EntryId(7));
                    let want = [100.0 - 10.0 / scale, 300.0 - 10.0 / scale];
                    assert!(
                        (quad.points[0][0] - want[0]).abs() <= 0.05
                            && (quad.points[0][1] - want[1]).abs() <= 0.05,
                        "distorted corner {:?} vs {want:?}",
                        quad.points[0]
                    );
                    assert_eq!(quad.points[1], entry_quad.points[1]);
                    assert_eq!(quad.points[2], entry_quad.points[2]);
                    assert_eq!(quad.points[3], entry_quad.points[3]);
                }
                other => panic!("expected EntryTransformed, got {other:?}"),
            }
        }

        // Skew: Ctrl + E edge translates only the right
        // edge pair by the window delta in image space.
        let e_mid = at_image(500.0, 400.0);
        let skew_to = point(e_mid.x + px(10.0), e_mid.y);
        vcx.simulate_mouse_down(e_mid, MouseButton::Left, control);
        vcx.simulate_mouse_move(skew_to, Some(MouseButton::Left), control);
        assert_eq!(
            seen_events.borrow().len(),
            2,
            "no skew commit before release"
        );
        vcx.simulate_mouse_up(skew_to, MouseButton::Left, control);
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 3, "one skew commit at release: {events:?}");
            match events[2] {
                TransformEvent::EntryTransformed { id, quad, .. } => {
                    assert_eq!(id, EntryId(7));
                    let dx = 10.0 / scale;
                    assert!(
                        (quad.points[1][0] - (500.0 + dx)).abs() <= 0.05,
                        "TR x {}",
                        quad.points[1][0]
                    );
                    assert!(
                        (quad.points[2][0] - (500.0 + dx)).abs() <= 0.05,
                        "BR x {}",
                        quad.points[2][0]
                    );
                    assert_eq!(quad.points[0], entry_quad.points[0]);
                    assert_eq!(quad.points[3], entry_quad.points[3]);
                }
                other => panic!("expected EntryTransformed, got {other:?}"),
            }
        }

        // Gradient angle: press the end stop at the
        // bottom-edge midpoint (angle 180), swing to the
        // right of the centre. The relative pointer
        // delta is -90 degrees, so the commit is 90.
        let end_stop = at_image(300.0, 500.0);
        let gradient_to = at_image(500.0, 400.0);
        vcx.simulate_mouse_down(end_stop, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(gradient_to, Some(MouseButton::Left), Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            3,
            "no gradient commit before release"
        );
        let preview = state
            .read_with(vcx, |state, _cx| {
                state
                    .transform()
                    .active()
                    .and_then(|a| a.gradient_preview())
            })
            .expect("gradient previews mid-drag");
        assert_eq!(preview.1, GradientField::Fill);
        assert!(
            (preview.2 - 90.0).abs() <= 0.01,
            "gradient preview angle {}",
            preview.2
        );
        vcx.simulate_mouse_up(gradient_to, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(
                events.len(),
                4,
                "one gradient commit at release: {events:?}"
            );
            match events[3] {
                TransformEvent::GradientAngleChanged {
                    page_index,
                    id,
                    field,
                    angle,
                } => {
                    assert_eq!(
                        (page_index, id, field),
                        (0, EntryId(7), GradientField::Fill)
                    );
                    assert!((angle - 90.0).abs() <= 0.01, "committed angle {angle}");
                }
                other => panic!("expected GradientAngleChanged, got {other:?}"),
            }
        }
        vcx.simulate_mouse_up(gradient_to, MouseButton::Left, Modifiers::default());
        assert_eq!(
            seen_events.borrow().len(),
            4,
            "repeated release emits nothing"
        );
        assert!(
            state.read_with(vcx, |state, _cx| state.transform().active().is_none()),
            "transform machine idle after release"
        );
    }

    /// Acceptance (VW-12, visual/interaction): the canvas
    /// pair follows the Styling picker's open field, not the
    /// first gradient field. Fill (90°) and Stroke (180°) are
    /// both gradients, but only the Stroke source is
    /// forwarded: the bottom stop (Stroke 180) starts and
    /// commits a Stroke drag, while a press on Fill's right
    /// stop (90) never starts a gradient transform. Clearing
    /// the source (picker closed) hides both.
    #[gpui_kit::test]
    fn viewer_gradient_handles_follow_the_open_picker_field(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        use easyscanlate_model::{EntryId, Quad};
        use gpui_kit::{Modifiers, MouseButton, point};

        use super::super::handles::{GradientField, GradientHandleSource};
        use super::super::interaction::transform::TransformEvent;
        use super::super::text::EntryTextData;

        cx.update(init_app);
        let image: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255])),
        )]));
        let entry_quad = Quad::from_xyxy(100.0, 300.0, 500.0, 500.0);
        let mut style = easyscanlate_model::EntryStyle::default();
        style.text_gradient = true;
        style.gradient_angle = 90.0;
        style.stroke_gradient = true;
        style.stroke_gradient_angle = 180.0;
        let source = GradientHandleSource::from_style(EntryId(7), GradientField::Stroke, &style)
            .expect("stroke gradient source");
        let pages: Rc<Vec<PageView>> = Rc::new(vec![PageView {
            image_id: ImageId(0),
            width: 1000.0,
            height: 1000.0,
            image: Some(Arc::clone(&image)),
            thumb: Some(Arc::clone(&image)),
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries: vec![EntryTextData {
                id: EntryId(7),
                text: "hello".to_string(),
                quad: entry_quad,
                style,
                hide_text: false,
            }],
        }]);
        let state = cx.new(|_| ViewerState::new());
        let seen_events = Rc::new(RefCell::new(Vec::new()));
        let seen = seen_events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&state, move |_entity, event: &TransformEvent, _app| {
                seen.borrow_mut().push(*event);
            })
        });
        let host_pages = pages.clone();
        let host_state = state.clone();
        let (host, vcx) = cx.add_window_view(move |_window, _cx| SelectionHost {
            pages: host_pages,
            state: host_state,
            selected: Some(EntryId(7)),
            gradient_source: Some(source),
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let viewport = state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint publishes viewport bounds");
        let tile_width = 124.0 - 10.0;
        let scale = tile_width / 1000.0;
        let at_image = |x: f32, y: f32| {
            point(
                viewport.origin.x + px(x * scale),
                viewport.origin.y + px(y * scale),
            )
        };

        // Fill's 90° end stop sits on the right-edge
        // midpoint; with only the Stroke source gated, that
        // press is the E resize handle, never a gradient
        // transform.
        let fill_stop = at_image(500.0, 400.0);
        vcx.simulate_mouse_down(fill_stop, MouseButton::Left, Modifiers::default());
        assert!(
            state.read_with(vcx, |state, _cx| state.transform().active().is_none()),
            "a gradient the open picker does not edit paints no handle"
        );
        vcx.simulate_mouse_up(fill_stop, MouseButton::Left, Modifiers::default());

        // Stroke's 180° end stop sits on the bottom-edge
        // midpoint; the held drag commits Stroke, not Fill.
        let stroke_stop = at_image(300.0, 500.0);
        let swing_to = at_image(500.0, 400.0);
        vcx.simulate_mouse_down(stroke_stop, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_move(swing_to, Some(MouseButton::Left), Modifiers::default());
        let preview = state
            .read_with(vcx, |state, _cx| {
                state
                    .transform()
                    .active()
                    .and_then(|a| a.gradient_preview())
            })
            .expect("the open Stroke picker gates its drag");
        assert_eq!(preview.1, GradientField::Stroke);
        assert!(
            (preview.2 - 90.0).abs() <= 0.01,
            "stroke preview angle {}",
            preview.2
        );
        vcx.simulate_mouse_up(swing_to, MouseButton::Left, Modifiers::default());
        {
            let events = seen_events.borrow();
            assert_eq!(events.len(), 1, "one stroke commit: {events:?}");
            match events[0] {
                TransformEvent::GradientAngleChanged {
                    id, field, angle, ..
                } => {
                    assert_eq!((id, field), (EntryId(7), GradientField::Stroke));
                    assert!(
                        (angle - 90.0).abs() <= 0.01,
                        "committed stroke angle {angle}"
                    );
                }
                other => panic!("expected GradientAngleChanged, got {other:?}"),
            }
        }

        // Closing the picker clears the source: the bottom
        // midpoint is a plain edge-resize press again.
        vcx.update(|_window, cx| {
            host.update(cx, |host, cx| {
                host.gradient_source = None;
                cx.notify();
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.simulate_mouse_down(stroke_stop, MouseButton::Left, Modifiers::default());
        assert!(
            state.read_with(vcx, |state, _cx| state.transform().active().is_none()),
            "no resting pair once the picker closes"
        );
        vcx.simulate_mouse_up(stroke_stop, MouseButton::Left, Modifiers::default());
    }
}
