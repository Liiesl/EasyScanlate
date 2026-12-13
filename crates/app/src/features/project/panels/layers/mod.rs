//! LayersPanel: the retained entity behind the Layers Dock
//! panel (issue #129, plan section 8.1; ADR-0001 D4).
//!
//! This replaces the #120 placeholder body in place: same
//! entity role and same stable persisted panel name
//! (LAYERS_PANEL_NAME, "LayersPanel"), so layouts saved by
//! the skeleton restore into this real panel. Panel-local
//! state stays here (plan section 4.2 anti-god-entity
//! guardrail): the ProjectModel handle, the virtual-list
//! scroll handle, the row snapshot, the selection, the
//! show/hide toggle, and the item-size cache. The editor
//! keeps only its cross-cutting handles and learns about
//! this panel through its events.
//!
//! InpaintId stability rules (issue #129 acceptance, guide:
//! Stable identity):
//! - The single source of patches is
//!   Project::inpaint_patches (chapter-wide, stable InpaintId
//!   per patch; the legacy (image_idx, patch_idx) pairs are
//!   gone). Every row's element id, debug selector, delete
//!   button id, and the panel selection key on the InpaintId
//!   alone - never on a list index, a per-image ordinal, or
//!   the title text.
//! - The snapshot keeps model order (insertion order of the
//!   pure list). The pure model has no patch reorder mutator;
//!   the reorder-like edits that do occur - deleting a
//!   sibling shifts later patches' indices, appending adds at
//!   the end - therefore renumber display ordinals while ids,
//!   selectors, and the selection stay put. Tests pin exactly
//!   that.
//! - Deleting the selected patch clears the selection (legacy
//!   parity: ui/src/panel/inpaint.rs selected delete ->
//!   None, unlike the Results panel's advance-to-successor),
//!   and reports SelectionChanged(None) once. Deleting any
//!   other patch leaves the selection on its id. A press on
//!   the already-selected row likewise clears the selection
//!   (legacy InpaintClicked(None), inpaint.rs:264-271).
//!
//! Observation (coding-guides: retained panel entity):
//! - observe(ProjectModel) redraws on every notification and
//!   rebuilds the snapshot when it drifted from the model
//!   (a wholesale load swaps the inner project with no
//!   ModelEvent - io::replace_loaded_project - so event-only
//!   rebuilds would show stale patches after open).
//! - subscribe(ProjectModel, ModelEvent) rebuilds the row
//!   snapshot from committed model state on every model
//!   event, in delivery order, so InpaintAdded /
//!   InpaintRemoved land in the same coherent snapshot.
//! Subscriptions are retained on the panel for its lifetime;
//! dropping the panel unsubscribes.
//!
//! Virtualization (gpui-guide/base/virtual-list.md): a
//! v_virtual_list with content-driven row heights and its own
//! VirtualListScrollHandle, held on the entity. The size
//! table is rebuilt only when the row count, the window rem
//! size, the measured list width, or the selection changes
//! (the coding-guides invalidation key for cached layout:
//! wrapped row heights include rem and width), never per
//! frame. Rows wrap their title/subtitle at the width the
//! action column leaves, so the table measures the wrapped
//! line counts (LY-08, #405); a Dock resize publishes its
//! real width from prepaint, exactly like the Results list.
//! Only the visible range is rendered; row elements are
//! RenderOnce values keyed by ("layer-row", InpaintId) - no
//! index-based ids and no per-row entities. There is no
//! custom scroll-measurement operation: scrolling to a patch
//! goes through the scroll handle's scroll_to_item, whose
//! offsets come from the size table. Rows are page-grouped:
//! pages in tab (insertion) order, each page's patches in
//! model order under one per-image header - the legacy
//! iteration over the loaded images
//! (ui/src/panel/inpaint.rs:293-347). A patch added
//! out of page order therefore files under its own page
//! instead of opening a second header or pushing later pages
//! up (LY-03). A patch whose page is unknown (unreachable:
//! images are append-only) would follow in model order so no
//! row is ever lost from the snapshot. Slots keep the legacy
//! 6px column rhythm (LY-04): every header/row is followed by
//! the same gap the Iced `column.spacing(scale::s(6.0))` added,
//! and none trails the last slot, so the coloured rows read as
//! separate cards rather than one flush block.
//!
//! Empty states draw that same card (LY-05): the two legacy copy
//! lines sit inside the INNER_BG inset the list uses, the muted
//! footer hint stays under it, and the images-without-patches
//! state adds Iced's third "Tip: click a layer…" line. The
//! primary line is the 11px section size, not the 12px body size
//! (`ui/src/panel/inpaint.rs:349-379,428-433`).//!
//! Visibility: the legacy toggle is one panel-global
//! show/hide (the old tab's show_inpaint, default shown),
//! not a per-patch flag - the pure model carries no
//! visibility field and this issue must not invent one
//! there. The editor is the single owner (issue #255; plan
//! section 4.2 cross-cutting owner): the header eye button
//! renders the value the editor mirrors in through
//! sync_show_inpaint, and a change only emits
//! VisibilityChanged as a request. The editor applies it
//! through set_show_inpaint_layer, which also drives the
//! toolbar twin #130 and the viewer compare config, so the
//! panel and rail switches can never disagree. Rows dim
//! while hidden (legacy eye-off parity) but stay listed.
//!
//! Row actions: Delete and Repaint, the legacy selected-row
//! pair (delete first). Delete stays panel-owned (the editor
//! drops the cache layer and retained save file); Repaint
//! reports intent through RepaintRequested because execution
//! needs the editor's EngineDispatch and run entity. The
//! panel mirrors the editor's bulk-busy predicate
//! (set_bulk_busy, a one-way render-time push) and disables
//! Repaint while any bulk run owns the project, the legacy
//! enabled state (issue #293).
//!
//! Thumbnails (LY-01): the editor attaches the viewer's
//! PageCache after building/restoring the panels. The panel
//! observes that cache and resolves each row's runtime crop
//! per frame by (ImageId, patch bounds) - the cache's own
//! layer association. A patch with no retained layer keeps
//! the legacy model-only placeholder. The panel never owns
//! pixels; it paints the viewer-owned handles.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{ImageId, InpaintId, InpaintPatch, ModelEvent, Project};
use gpui_kit::RenderImage;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::*;

use super::{EDITOR_CARD_MARGIN, EDITOR_CARD_RADIUS, PANEL_LABEL_SIZE, PANEL_SMALL_SIZE};
use crate::features::project::model::ProjectModel;
use crate::features::project::page_cache::PageCache;
use crate::shell::theme::design_rems;

mod row;

use row::{LayerDeleteHandler, LayerMouseDownHandler, LayerRepaintHandler, row_height};
#[allow(unused_imports)]
pub(crate) use row::{
    LayerRow, LayerRowData, layer_delete_chip_selector, layer_delete_selector,
    layer_ellipsis_selector, layer_repaint_selector, layer_row_selector, layer_subtitle_selector,
    layer_thumb_image_selector, layer_thumb_placeholder_selector, layer_title_selector,
};

/// Stable persisted name of the Layers panel. Once chosen,
/// never change it: saved Dock layouts key on it (owned by
/// the panel now; editor_view re-exports it for its seam).
pub(crate) const LAYERS_PANEL_NAME: &str = "LayersPanel";
/// Debug selector for the Layers panel body.
pub(crate) const LAYERS_PANEL_SELECTOR: &str = "project-editor-layers-panel";
/// Debug selector for the header visibility button wrapper.
pub(crate) const LAYERS_VISIBILITY_SELECTOR: &str = "layers-show-toggle";
/// Debug selector for the header's neutral show/hide icon button.
const LAYERS_VISIBILITY_BUTTON_SELECTOR: &str = "layers-show-inpaint-button";
/// Stable id of the virtualized patch list element.
const LAYERS_LIST_ID: &str = "layers-patches";
/// Stable id of the header show/hide icon button.
const SHOW_INPAINT_BUTTON_ID: &str = "layers-show-inpaint";
/// Debug selector for the header's LAYERS overline: the 11px
/// section-size reference the empty copy shares (LY-05).
const LAYERS_HEADER_LABEL_SELECTOR: &str = "layers-header-label";
/// Debug selector for the INNER_BG list inset, drawn around the
/// list and around the empty state (the Iced layer card).
const LAYERS_INSET_SELECTOR: &str = "layers-list-inset";
/// Debug selector for the empty-state copy block.
const LAYERS_EMPTY_SELECTOR: &str = "layers-empty-state";
/// Debug selector for the empty-state primary line.
const LAYERS_EMPTY_PRIMARY_SELECTOR: &str = "layers-empty-primary";
/// Debug selector for the third no-patches tip line (Iced
/// renders it only when pages exist without patches).
const LAYERS_EMPTY_TIP_SELECTOR: &str = "layers-empty-tip";
/// Debug selector for the muted footer hint under the inset.
const LAYERS_FOOTER_SELECTOR: &str = "layers-footer";

/// Gap between virtual-list slots in rem: Iced spaces the layer
/// column by `scale::s(6.0)` (ui/src/panel/inpaint.rs:387), i.e.
/// 6 design px = 0.5 rem. Header-to-row, row-to-row and
/// row-to-header gaps are all the same; like a column's spacing
/// there is none after the last slot.
const LIST_GAP_REM: f32 = 0.5;

/// The slot gap at the given rem size (Iced `scale::s(6.0)`).
fn list_gap(rem: Pixels) -> Pixels {
    px(f32::from(rem) * LIST_GAP_REM)
}

/// Width assumed for the list until the first prepaint reports
/// the Dock's real width (20 rem, the panel's design width).
/// The first frame wraps at this width; the prepaint then
/// publishes the measured width and the next frame re-measures
/// the row heights (LY-08).
fn nominal_list_width(rem: Pixels) -> Pixels {
    px(f32::from(rem) * 20.0)
}

/// One virtual-list slot: the per-image section header or one patch
/// row. Iced interleaves one header per non-empty page in tab order
/// (`ui/src/panel/inpaint.rs:328-330`), so the flat patch list alone
/// would lose the grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LayerItem {
    Header {
        image_id: ImageId,
        name: SharedString,
        count: usize,
    },
    Row(usize),
}
/// Empty-list copy when the project has no images (legacy).
const EMPTY_NO_IMAGES: (&str, &str) = (
    "No images loaded.",
    "Open images to see inpaint layers here.",
);
/// Empty-list copy when images exist but no patches (legacy).
const EMPTY_NO_PATCHES: (&str, &str) = (
    "No inpaint layers yet.",
    "Drag on the image in Inpaint mode to create a patch.",
);
/// Third empty-state line when images exist but no patches
/// (legacy `ui/src/panel/inpaint.rs:370-376`).
const EMPTY_NO_PATCHES_TIP: &str =
    "Tip: click a layer to highlight its box on the image. Delete / Repaint appear when selected.";

/// Semantic events the panel reports to its owner (the
/// editor). Selection and deletion are reported by stable
/// InpaintId, never by index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LayersPanelEvent {
    /// The selected patch changed (None when the selection
    /// cleared because its patch left the model).
    SelectionChanged(Option<InpaintId>),
    /// The header eye button requested a visibility change.
    /// The editor owns the value; it applies the request and
    /// mirrors the result back through sync_show_inpaint.
    VisibilityChanged(bool),
    /// A patch was deleted through the panel (the model also
    /// emitted its own InpaintRemoved for observers). Carries
    /// the owning page and pixel bounds captured before the
    /// removal so the editor can drop the PageCache layer and
    /// the retained save file without re-reading the model.
    PatchDeleted {
        id: InpaintId,
        image_id: ImageId,
        bounds: [f32; 4],
    },
    /// The selected row's Repaint action requested a fresh
    /// inpaint over that patch's bounds. The editor owns the
    /// engine wiring and run entity; the patch is replaced only
    /// when the fresh unit commits. Addressed by stable id plus
    /// the owning page and per-page ordinal the run consumes.
    RepaintRequested {
        id: InpaintId,
        image_id: ImageId,
        ordinal: usize,
    },
}

/// File name of an image path, the legacy subtitle source.
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Stable debug selector for a page's group header, derived
/// from the page's ImageId (one header per non-empty page).
pub(crate) fn layer_image_header_selector(image_id: ImageId) -> String {
    format!("layer-image-header-{}", image_id.0)
}

/// Cached VirtualList table and its invalidation key: (row
/// count, rem size, measured list width, selection, slot
/// sizes). The width and selection belong to the key because
/// row text wraps at the width the action column leaves
/// (LY-08).
type LayerSizeCache = (
    usize,
    Pixels,
    Pixels,
    Option<InpaintId>,
    Rc<Vec<Size<Pixels>>>,
);

/// The Layers panel entity: retained list state over the
/// shared ProjectModel.
pub(crate) struct LayersPanel {
    model: Entity<ProjectModel>,
    focus_handle: FocusHandle,
    scroll_handle: VirtualListScrollHandle,
    /// Patch snapshot in page (tab) order, rebuilt on model
    /// events and on observed snapshot drift. The virtual
    /// list indexes into this.
    rows: Vec<LayerRowData>,
    /// The viewer's PageCache (attached by the editor), the
    /// owner of the runtime patch pixels the rows paint.
    /// None in standalone tests and before the editor wires
    /// the panels; rows then keep the model-only placeholder.
    page_cache: Option<Entity<PageCache>>,
    /// Cache notification subscription: a committed, removed
    /// or restored inpaint layer repaints the rows.
    _cache_observation: Option<Subscription>,
    /// Virtual-list slots: image headers interleaved with row indices.
    items: Vec<LayerItem>,
    /// Whether the project has any image (empty-state copy).
    has_images: bool,
    /// Selected patch by stable id (never an index).
    selected: Option<InpaintId>,
    /// Layer visibility mirror (legacy tab default: shown).
    /// The editor owns the value (issue #255); this field only
    /// renders it for the header eye button and rows, written
    /// solely by sync_show_inpaint.
    show_inpaint: bool,
    /// Bulk-run gate mirror (legacy bulk_busy): Repaint is
    /// disabled while any editor run owns the project. Written
    /// solely by set_bulk_busy at render time.
    bulk_busy: bool,
    /// Cached VirtualList size table keyed by (row count,
    /// rem size, measured list width, selection): rebuilt only
    /// when one of them changes. The width and selection are
    /// part of the key because row text wraps at the width the
    /// action column leaves (LY-08).
    cached_sizes: Option<LayerSizeCache>,
    /// Width of the list viewport from the last prepaint
    /// (the Results panel pattern). The size table measures
    /// each row's wrapped text at this width; None measures at
    /// the nominal 20 rem design width until the first
    /// prepaint reports the real one.
    measured_width: Option<Pixels>,
    _subscriptions: Vec<Subscription>,
}

impl LayersPanel {
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let (rows, has_images) = Self::build_rows(&model, cx);
        let items = Self::build_items(&rows);
        let observed = cx.observe(&model, |this, _model, cx| {
            this.rebuild_if_stale(cx);
            cx.notify();
        });
        let subscribed = cx.subscribe(&model, |this, _model, _event: &ModelEvent, cx| {
            this.rebuild(cx);
            cx.notify();
        });
        Self {
            model,
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle: VirtualListScrollHandle::new(),
            rows,
            page_cache: None,
            _cache_observation: None,
            items,
            has_images,
            selected: None,
            show_inpaint: true,
            bulk_busy: false,
            cached_sizes: None,
            measured_width: None,
            _subscriptions: vec![observed, subscribed],
        }
    }

    /// The shared project model this panel renders from.
    #[cfg(test)]
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The retained patch snapshot, in model order.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> &[LayerRowData] {
        &self.rows
    }

    /// Number of patches in the snapshot.
    #[cfg(test)]
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The selected patch, by stable id. None until the user
    /// (or a caller on the user's behalf) selects one, or
    /// when the selected patch left the model.
    pub(crate) fn selected_patch(&self) -> Option<InpaintId> {
        self.selected
            .filter(|id| self.rows.iter().any(|row| row.id == *id))
    }

    /// Whether the panel-global inpaint layer is shown.
    #[cfg(test)]
    pub(crate) fn show_inpaint(&self) -> bool {
        self.show_inpaint
    }

    /// Whether the editor's bulk-busy predicate currently gates
    /// row actions.
    pub(crate) fn bulk_busy(&self) -> bool {
        self.bulk_busy
    }

    /// Mirror the editor-owned bulk-busy predicate into the
    /// panel. One-way render-time push (the StylingPanel
    /// set_inpaint_state pattern): no event, no second source of
    /// truth, and no notify because the editor is already
    /// building this frame.
    pub(crate) fn set_bulk_busy(&mut self, busy: bool) {
        self.bulk_busy = busy;
    }

    /// Attach the viewer-owned PageCache whose inpaint layers
    /// carry the runtime patch pixels (LY-01). The editor calls
    /// this after building or restoring the panels; the panel
    /// observes the cache so a layer commit, removal, or
    /// autosave restore repaints the rows without a model
    /// event. Re-attaching the same cache is a no-op; a new
    /// cache replaces the old observation.
    pub(crate) fn attach_page_cache(&mut self, cache: Entity<PageCache>, cx: &mut Context<Self>) {
        let same = self
            .page_cache
            .as_ref()
            .is_some_and(|current| current.entity_id() == cache.entity_id());
        if same {
            return;
        }
        self._cache_observation = Some(cx.observe(&cache, |_this, _cache, cx| {
            // Runtime pixels changed; rows stay model-backed, so
            // repaint and let each visible row re-resolve its
            // crop handle.
            cx.notify();
        }));
        self.page_cache = Some(cache);
        cx.notify();
    }

    /// Whether a patch's Repaint action can start: the patch
    /// must be the selection and no bulk run may be in flight
    /// (legacy: selected row only, bulk_busy disables).
    pub(crate) fn can_repaint(&self, id: InpaintId) -> bool {
        self.selected == Some(id) && self.row_ix(id).is_some() && !self.bulk_busy
    }

    /// Report the selected row's Repaint intent. The panel does
    /// not run inpaint itself: the editor owns the engine wiring
    /// and InpaintRun, and the job replaces the patch only when
    /// the fresh unit commits. Emits RepaintRequested with the
    /// stable id, owning page, and the per-page ordinal the run
    /// addresses; refuses without the selection or while busy.
    pub(crate) fn request_repaint(&mut self, id: InpaintId, cx: &mut Context<Self>) -> bool {
        if !self.can_repaint(id) {
            return false;
        }
        let Some(row_ix) = self.row_ix(id) else {
            return false;
        };
        let image_id = self.rows[row_ix].image_id;
        let ordinal = self.rows[..row_ix]
            .iter()
            .filter(|row| row.image_id == image_id)
            .count();
        cx.emit(LayersPanelEvent::RepaintRequested {
            id,
            image_id,
            ordinal,
        });
        true
    }

    /// Snapshot position of a patch, if present. Positions
    /// are display coordinates only; identity is the
    /// InpaintId.
    fn row_ix(&self, id: InpaintId) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    /// The runtime crop for one row: the PageCache layer on the
    /// row's page whose bounds match the model patch (the cache
    /// associates layers with patches by bounds, and patch
    /// bounds are immutable in the model). Clones the retained
    /// Arc handle only; no pixel copy.
    fn thumbnail_for(&self, row_ix: usize, cx: &App) -> Option<Arc<RenderImage>> {
        let row = self.rows.get(row_ix)?;
        let cache = self.page_cache.as_ref()?.read(cx);
        cache
            .get(row.image_id)?
            .inpaint_layers()
            .iter()
            .find(|layer| layer.bounds() == row.bounds)
            .map(|layer| layer.image().clone())
    }

    /// Virtual-list slot of a flat row index (headers precede each
    /// run of rows).
    fn item_ix(&self, row_ix: usize) -> Option<usize> {
        self.items
            .iter()
            .position(|item| matches!(item, LayerItem::Row(ix) if *ix == row_ix))
    }

    /// Patches in display order: pages in tab (insertion) order,
    /// each page's patches in model order. This is the legacy
    /// iteration over the loaded images - one group per page,
    /// `ui/src/panel/inpaint.rs:293-347` - not the model's flat
    /// insertion order: a patch added to an earlier page after a
    /// later page's patch must still file under that page (LY-03).
    /// A patch whose page is unknown would follow in model order:
    /// images are append-only so that is unreachable, but the row
    /// list must stay a faithful view of every patch.
    fn patches_in_page_order(project: &Project) -> Vec<&InpaintPatch> {
        let mut ordered = Vec::with_capacity(project.inpaint_patches().len());
        for image in project.images() {
            ordered.extend(project.inpaint_for(image.id));
        }
        if ordered.len() < project.inpaint_patches().len() {
            ordered.extend(
                project
                    .inpaint_patches()
                    .iter()
                    .filter(|patch| project.image(patch.image_id).is_none()),
            );
        }
        ordered
    }

    /// Snapshot rows from committed model state: every patch in
    /// page order (patches_in_page_order), titled by its per-page
    /// ordinal and subtitled with its image file name and bounds.
    fn build_rows(model: &Entity<ProjectModel>, cx: &App) -> (Vec<LayerRowData>, bool) {
        let model = model.read(cx);
        let project = model.project();
        let mut ordinals: HashMap<ImageId, usize> = HashMap::new();
        let rows = Self::patches_in_page_order(project)
            .into_iter()
            .map(|patch| {
                let ordinal = {
                    let count = ordinals.entry(patch.image_id).or_insert(0);
                    *count += 1;
                    *count
                };
                let image_name = project
                    .image(patch.image_id)
                    .map(|meta| file_name(&meta.path).to_string())
                    .unwrap_or_default();
                LayerRowData::with_image(
                    patch.id,
                    ordinal,
                    patch.image_id,
                    image_name,
                    patch.bounds,
                )
            })
            .collect();
        (rows, project.image_count() > 0)
    }

    /// Interleave one header per page into the page-ordered rows
    /// (build_rows already walks the pages in tab order, so each
    /// consecutive run of one image is exactly that page's group;
    /// Iced emits one header per non-empty page, never twice,
    /// `ui/src/panel/inpaint.rs:328-330`).
    fn build_items(rows: &[LayerRowData]) -> Vec<LayerItem> {
        let mut items = Vec::with_capacity(rows.len() + 1);
        let mut start = 0;
        while start < rows.len() {
            let image_id = rows[start].image_id;
            let mut end = start + 1;
            while end < rows.len() && rows[end].image_id == image_id {
                end += 1;
            }
            items.push(LayerItem::Header {
                image_id,
                name: rows[start].image_name.clone(),
                count: end - start,
            });
            for ix in start..end {
                items.push(LayerItem::Row(ix));
            }
            start = end;
        }
        items
    }

    /// Whether the snapshot drifted from the model without a
    /// model event (a wholesale load likewise carries no
    /// InpaintAdded/InpaintRemoved). Compared by the page-ordered
    /// patch id sequence and image presence only (the order the
    /// snapshot keeps): bounds are immutable through ProjectModel
    /// (there is no patch-edit mutator), so ids + count fully
    /// determine the snapshot.
    fn snapshot_stale(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        let project = model.project();
        let ordered = Self::patches_in_page_order(project);
        (project.image_count() > 0) != self.has_images
            || ordered.len() != self.rows.len()
            || ordered
                .iter()
                .zip(self.rows.iter())
                .any(|(patch, row)| patch.id != row.id)
    }

    /// Rebuild only when the observed model drifted from the
    /// snapshot (the load-swap path above).
    fn rebuild_if_stale(&mut self, cx: &mut Context<Self>) {
        if self.snapshot_stale(cx) {
            self.rebuild(cx);
        }
    }

    /// Rebuild the snapshot from the model and reconcile the
    /// selection: a surviving selected id keeps the selection
    /// wherever it moved (stable across index shifts); a
    /// selected id that left the model clears the selection
    /// and reports SelectionChanged(None) once (legacy
    /// delete-selected parity).
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (new_rows, has_images) = Self::build_rows(&self.model, cx);
        if let Some(selected) = self.selected {
            if !new_rows.iter().any(|row| row.id == selected) {
                self.selected = None;
                cx.emit(LayersPanelEvent::SelectionChanged(None));
            }
        }
        self.items = Self::build_items(&new_rows);
        self.rows = new_rows;
        self.has_images = has_images;
        self.cached_sizes = None;
    }

    /// The VirtualList size table for the current snapshot,
    /// cached behind Rc and keyed by (row count, rem size,
    /// measured list width, selection) so ordinary frames clone
    /// the handle only. Row height is content-driven now
    /// (row.rs, LY-08): the title/subtitle wrap at the real
    /// list width, so a Dock resize or selection (the action
    /// column changes width) re-measures; a changed rem size
    /// (application zoom) likewise. Every slot but the last
    /// includes the Iced 6px column gap after its content
    /// (LIST_GAP_REM), so the cards themselves keep their
    /// heights and the coloured rows read as separate blocks
    /// (LY-04).
    fn item_sizes(&mut self, window: &mut Window) -> Rc<Vec<Size<Pixels>>> {
        let rem = window.rem_size();
        let width = self
            .measured_width
            .unwrap_or_else(|| nominal_list_width(rem));
        let selected = self.selected;
        if let Some((count, cached_rem, cached_width, cached_selected, sizes)) = &self.cached_sizes
        {
            if *count == self.items.len()
                && *cached_rem == rem
                && *cached_width == width
                && *cached_selected == selected
            {
                return sizes.clone();
            }
        }
        let header_height = px(f32::from(rem) * 1.75);
        let gap = list_gap(rem);
        let last = self.items.len().saturating_sub(1);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            self.items
                .iter()
                .enumerate()
                .map(|(ix, item)| {
                    let content = match item {
                        LayerItem::Header { .. } => header_height,
                        LayerItem::Row(row_ix) => {
                            let row = &self.rows[*row_ix];
                            row_height(window, row, width, selected == Some(row.id))
                        }
                    };
                    // Iced's column spacing inserts the gap
                    // between slots, never after the last one.
                    let height = if ix == last { content } else { content + gap };
                    size(width, height)
                })
                .collect(),
        );
        self.cached_sizes = Some((self.items.len(), rem, width, selected, sizes.clone()));
        sizes
    }

    /// Select a patch by stable id, emitting
    /// SelectionChanged when the selection actually changes.
    /// Ids outside the snapshot are ignored: the selection
    /// can never point at a patch that is not rendered.
    pub(crate) fn select_patch(&mut self, id: InpaintId, cx: &mut Context<Self>) {
        if self.row_ix(id).is_none() {
            return;
        }
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.emit(LayersPanelEvent::SelectionChanged(Some(id)));
            cx.notify();
        }
    }

    /// Clear the selection, emitting SelectionChanged(None)
    /// when one was set.
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            self.selected = None;
            cx.emit(LayersPanelEvent::SelectionChanged(None));
            cx.notify();
        }
    }

    /// Ask the owner to change the panel-global inpaint
    /// visibility (the header eye button's click). The panel does
    /// not apply the request itself: the editor owns the value
    /// (issue #255) and mirrors the result back through
    /// sync_show_inpaint, so the rail and panel switches read
    /// and write one state. Emits VisibilityChanged only when
    /// the request differs from the currently rendered value.
    pub(crate) fn request_show_inpaint(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_inpaint != show {
            cx.emit(LayersPanelEvent::VisibilityChanged(show));
        }
    }

    /// Mirror the editor-owned inpaint visibility into the
    /// panel's render state. One-way owner push (the
    /// ViewerPanel::set_compare_config pattern): no event, no
    /// second source of truth; notifies only on an actual
    /// change so an unchanged sync schedules no frame.
    pub(crate) fn sync_show_inpaint(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_inpaint != show {
            self.show_inpaint = show;
            cx.notify();
        }
    }

    /// Delete a patch by stable id through the model,
    /// emitting PatchDeleted (and SelectionChanged(None)
    /// first when the deleted patch was selected). Unknown
    /// ids are silent no-ops: false, no event, no model
    /// change. The snapshot itself rebuilds from the model's
    /// InpaintRemoved delivery like every other mutation.
    pub(crate) fn delete_patch(&mut self, id: InpaintId, cx: &mut Context<Self>) -> bool {
        // Capture the page and bounds before the removal: the
        // editor needs them to drop the PageCache layer and the
        // retained save file, and the model no longer carries
        // the patch after this call.
        let target = {
            let model = self.model.read(cx);
            model
                .project()
                .inpaint_patches()
                .iter()
                .find(|patch| patch.id == id)
                .map(|patch| (patch.image_id, patch.bounds))
        };
        let Some((image_id, bounds)) = target else {
            return false;
        };
        let removed = self
            .model
            .update(cx, |model, cx| model.remove_inpaint_patch(id, cx));
        if !removed {
            return false;
        }
        if self.selected == Some(id) {
            self.selected = None;
            cx.emit(LayersPanelEvent::SelectionChanged(None));
        }
        cx.emit(LayersPanelEvent::PatchDeleted {
            id,
            image_id,
            bounds,
        });
        cx.notify();
        true
    }

    /// Scroll a patch into the viewport through the scroll
    /// handle (offsets come from the size table; no custom
    /// measurement). Unknown ids are silent no-ops.
    #[cfg(test)]
    pub(crate) fn scroll_to_patch(&self, id: InpaintId) {
        if let Some(ix) = self.row_ix(id).and_then(|row| self.item_ix(row)) {
            self.scroll_handle.scroll_to_item(ix, ScrollStrategy::Top);
        }
    }

    /// Row press reported by LayerRow: left press selects,
    /// and a press on the already-selected row clears the
    /// selection (legacy row toggle, ui/src/panel/inpaint.rs:
    /// 264-271; Iced sends InpaintClicked(None) for the
    /// selected row).
    fn handle_row_mouse_down(&mut self, id: InpaintId, cx: &mut Context<Self>) {
        if self.selected == Some(id) {
            self.clear_selection(cx);
        } else {
            self.select_patch(id, cx);
            self.reveal_wrapped_row(id);
        }
    }

    /// A wrapped row can be taller than the Layers viewport; its
    /// vertically centered actions would then sit below the
    /// visible content mask, out of reach of the press that
    /// selected it. Center such a row so Delete/Repaint stay
    /// reachable (LY-08). Short rows and rows already within
    /// the viewport keep their scroll position.
    fn reveal_wrapped_row(&self, id: InpaintId) {
        let Some(row_ix) = self.row_ix(id) else {
            return;
        };
        let Some(item_ix) = self.item_ix(row_ix) else {
            return;
        };
        let Some((_, _, _, _, sizes)) = &self.cached_sizes else {
            return;
        };
        let Some(slot) = sizes.get(item_ix) else {
            return;
        };
        let viewport = self.scroll_handle.bounds().size.height;
        if viewport <= px(0.0) || slot.height <= viewport {
            return;
        }
        self.scroll_handle
            .scroll_to_item(item_ix, ScrollStrategy::Center);
    }

    /// Select the snapshot row at `ix` (clamped) and scroll
    /// it to the top of the viewport.
    fn select_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let id = row.id;
        self.select_patch(id, cx);
        if let Some(item_ix) = self.item_ix(ix) {
            self.scroll_handle
                .scroll_to_item(item_ix, ScrollStrategy::Top);
        }
    }

    /// Move the selection by `delta` rows (clamped at both
    /// ends; with no selection, forward starts at the first
    /// row and backward at the last).
    fn move_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected_patch().and_then(|id| self.row_ix(id));
        let next = match current {
            Some(ix) => (ix as i32 + delta).clamp(0, self.rows.len() as i32 - 1) as usize,
            None if delta < 0 => self.rows.len() - 1,
            None => 0,
        };
        self.select_ix(next, cx);
    }

    /// Keyboard contract for the focused panel: arrows and
    /// Home/End/Page keys move the selection (scrolling with
    /// it), Delete/Backspace deletes the selected patch.
    /// The panel is a Tab stop; rows themselves are not
    /// focus targets.
    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(1, cx),
            "up" => self.move_selection(-1, cx),
            "page-down" => self.move_selection(10, cx),
            "page-up" => self.move_selection(-10, cx),
            "home" => self.select_ix(0, cx),
            "end" => self.select_ix(self.rows.len().saturating_sub(1), cx),
            "delete" | "backspace" => {
                if let Some(id) = self.selected_patch() {
                    self.delete_patch(id, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<LayersPanelEvent> for LayersPanel {}

impl EventEmitter<PanelEvent> for LayersPanel {}

impl Focusable for LayersPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for LayersPanel {
    fn panel_name(&self) -> &'static str {
        LAYERS_PANEL_NAME
    }
}

impl Panel for LayersPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Layers"))
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Layers")
    }

    /// Iced card chrome: the thin LAYERS header is part of the card
    /// body, so the dock title row stays out of the way.
    fn title_bar(&self, _cx: &App) -> bool {
        false
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for LayersPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // Iced header: LAYERS + count pill, with the show/hide eye
        // as a neutral icon button at the trailing edge
        // (ui/src/panel/inpaint.rs:58-90). LY-06: the port used a
        // checked kit Toggle, which painted the accent chip of a
        // pressed control; Iced's eye is chrome-neutral and the
        // icon plus the Hide/Show tooltip carry the state.
        let visibility_label = if self.show_inpaint {
            "Hide inpaint layer"
        } else {
            "Show inpaint layer"
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .debug_selector(|| LAYERS_HEADER_LABEL_SELECTOR.to_string())
                    .text_size(PANEL_LABEL_SIZE)
                    .text_color(muted)
                    .child("LAYERS"),
            )
            .child(
                div()
                    .rounded(px(10.0))
                    .bg(cx.theme().muted.opacity(0.35))
                    .px(px(6.0))
                    .py(px(1.0))
                    .text_size(PANEL_SMALL_SIZE)
                    .child(SharedString::from(format!("{}", self.rows.len()))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .debug_selector(|| LAYERS_VISIBILITY_SELECTOR.to_string())
                    .child(
                        div()
                            .debug_selector(|| LAYERS_VISIBILITY_BUTTON_SELECTOR.to_string())
                            .child(
                                Button::new(SHOW_INPAINT_BUTTON_ID)
                                    .ghost()
                                    .small()
                                    .icon(if self.show_inpaint {
                                        IconName::Image
                                    } else {
                                        IconName::ImageOff
                                    })
                                    .tooltip(visibility_label)
                                    .accessibility_label(visibility_label)
                                    .toggled(self.show_inpaint)
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.request_show_inpaint(!this.show_inpaint, cx);
                                    })),
                            ),
                    ),
            );
        let root = div()
            .id(LAYERS_PANEL_SELECTOR)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event, _window, cx| {
                this.on_key_down(event, cx);
            }))
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .p(px(EDITOR_CARD_MARGIN));
        let mut card = div()
            .debug_selector(|| LAYERS_PANEL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(EDITOR_CARD_RADIUS))
            .bg(crate::shell::theme::panel_bg())
            .child(header);
        // Iced always draws the layer card's INNER_BG inset, empty
        // list or not, with the muted footer hint under it
        // (`ui/src/panel/inpaint.rs:349-433`); only the list branch
        // adds the scrollbar. LY-05 restores that card for both
        // empty states.
        let mut inset = div()
            .debug_selector(|| LAYERS_INSET_SELECTOR.to_string())
            .relative()
            .flex_1()
            .min_h_0()
            .rounded(px(6.0))
            .bg(crate::shell::theme::layer_inner_bg())
            .border_1()
            .border_color(cx.theme().border.opacity(0.35))
            .p(px(4.0));
        let footer = div()
            .debug_selector(|| LAYERS_FOOTER_SELECTOR.to_string())
            .text_size(design_rems(9.0))
            .text_color(muted)
            .child("Inpaint • Notes (layers)");
        if self.rows.is_empty() {
            // Inset empty copy, not a bare card body: the no-images
            // column spaces at 4px; the no-patches column spaces at
            // 6px and adds the third Tip line in a 6px vertical pad.
            // The primary line is the 11px section size, not the
            // 12px body size the port used (LY-05).
            let (primary, secondary) = if self.has_images {
                EMPTY_NO_PATCHES
            } else {
                EMPTY_NO_IMAGES
            };
            let gap = if self.has_images { px(6.0) } else { px(4.0) };
            let mut empty = div()
                .debug_selector(|| LAYERS_EMPTY_SELECTOR.to_string())
                .flex()
                .flex_col()
                .gap(gap)
                .child(
                    div()
                        .debug_selector(|| LAYERS_EMPTY_PRIMARY_SELECTOR.to_string())
                        .text_size(PANEL_LABEL_SIZE)
                        .child(primary),
                )
                .child(
                    div()
                        .text_size(PANEL_SMALL_SIZE)
                        .text_color(muted)
                        .child(secondary),
                );
            if self.has_images {
                empty = empty.child(
                    div()
                        .debug_selector(|| LAYERS_EMPTY_TIP_SELECTOR.to_string())
                        .py(px(6.0))
                        .text_size(PANEL_SMALL_SIZE)
                        .text_color(muted)
                        .child(EMPTY_NO_PATCHES_TIP),
                );
            }
            return root.child(card.child(inset.child(empty)).child(footer));
        }
        let sizes = self.item_sizes(window);
        let panel = cx.entity();
        let list_panel = panel.clone();
        let list = v_virtual_list(
            panel,
            LAYERS_LIST_ID,
            sizes,
            move |this, range, window, cx| {
                // Each slot carries Iced's 6px column gap below its
                // content (LY-04): the painted card keeps its own
                // height, so the gap shows the inner inset between
                // the coloured rows instead of joining them.
                range
                    .map(|ix| {
                        let item = this.items[ix].clone();
                        return match item {
                            LayerItem::Header {
                                image_id,
                                name,
                                count,
                            } => {
                                let header_height = px(f32::from(window.rem_size()) * 1.75);
                                let selector = layer_image_header_selector(image_id);
                                div()
                                    .debug_selector(move || selector.clone())
                                    .h(header_height)
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(4.0))
                                    .child(
                                        div()
                                            .text_size(PANEL_LABEL_SIZE)
                                            .text_color(cx.theme().muted_foreground)
                                            .child(name),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .text_size(PANEL_SMALL_SIZE)
                                            .text_color(cx.theme().muted_foreground)
                                            .child(SharedString::from(format!(
                                                "{count} patch{}",
                                                if count == 1 { "" } else { "es" }
                                            ))),
                                    )
                                    .into_any_element()
                            }
                            LayerItem::Row(row_ix) => {
                                let data = this.rows[row_ix].clone();
                                let selected = this.selected == Some(data.id);
                                let visible = this.show_inpaint;
                                let busy = this.bulk_busy();
                                let thumbnail = this.thumbnail_for(row_ix, cx);
                                let list_width = this
                                    .measured_width
                                    .unwrap_or_else(|| nominal_list_width(window.rem_size()));
                                let height = row_height(window, &data, list_width, selected);
                                let entity = list_panel.clone();
                                let id = data.id;
                                let handler: LayerMouseDownHandler =
                                    Rc::new(move |_event: &MouseDownEvent, _window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.handle_row_mouse_down(id, cx);
                                        });
                                    });
                                let entity = list_panel.clone();
                                let on_delete: LayerDeleteHandler =
                                    Rc::new(move |_event: &ClickEvent, _window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.delete_patch(id, cx);
                                        });
                                    });
                                let entity = list_panel.clone();
                                let on_repaint: LayerRepaintHandler =
                                    Rc::new(move |_event: &ClickEvent, _window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.request_repaint(id, cx);
                                        });
                                    });
                                LayerRow::new(
                                    data, selected, visible, thumbnail, height, handler, on_delete,
                                    on_repaint,
                                )
                                .bulk_busy(busy)
                                .into_any_element()
                            }
                        };
                    })
                    .collect()
            },
        )
        .track_scroll(&self.scroll_handle)
        .size_full();
        // Publish the list's real width to the size table (the
        // Results panel pattern): the first frame measures at the
        // nominal 20 rem, this prepaint reports the Dock width,
        // and the next frame re-wraps/re-measures the rows
        // (LY-08). The scrollbar is an overlay sibling, so the
        // first child is the list itself.
        let width_panel = cx.entity();
        inset = inset
            .on_children_prepainted(move |children, _window, cx| {
                let Some(list_bounds) = children.first() else {
                    return;
                };
                let width = list_bounds.size.width;
                if width <= px(0.0) {
                    return;
                }
                width_panel.update(cx, |this, cx| {
                    if this.measured_width != Some(width) {
                        this.measured_width = Some(width);
                        this.cached_sizes = None;
                        cx.notify();
                    }
                });
            })
            .child(list)
            .child(Scrollbar::vertical(&self.scroll_handle));
        root.child(card.child(inset).child(footer))
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{ImageId, InpaintId, Project};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, SharedString, TestAppContext,
        VisualTestContext, px, size,
    };

    use super::{
        LAYERS_EMPTY_PRIMARY_SELECTOR, LAYERS_EMPTY_SELECTOR, LAYERS_EMPTY_TIP_SELECTOR,
        LAYERS_FOOTER_SELECTOR, LAYERS_HEADER_LABEL_SELECTOR, LAYERS_INSET_SELECTOR,
        LAYERS_PANEL_SELECTOR, LAYERS_VISIBILITY_BUTTON_SELECTOR, LAYERS_VISIBILITY_SELECTOR,
        LayerItem, LayersPanel, LayersPanelEvent, layer_delete_chip_selector,
        layer_delete_selector, layer_ellipsis_selector, layer_image_header_selector,
        layer_repaint_selector, layer_row_selector, layer_subtitle_selector,
        layer_thumb_image_selector, layer_thumb_placeholder_selector, layer_title_selector,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::page_cache::{PageCache, PageInpaintLayer};
    use crate::shell::theme::layer_inner_bg;

    /// Test observer for the panel's semantic events.
    struct Recorder {
        events: Vec<LayersPanelEvent>,
        _subscriptions: Vec<gpui_kit::Subscription>,
    }

    impl Recorder {
        fn new(panel: &Entity<LayersPanel>, cx: &mut gpui_kit::Context<Self>) -> Self {
            let subscribed = cx.subscribe(panel, |this, _panel, event: &LayersPanelEvent, _cx| {
                this.events.push(*event);
            });
            Self {
                events: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    /// A model with two images holding three patches: p1/p2 on
    /// the first image, p3 on the second. Subpaths in the
    /// image paths exercise the legacy file-name subtitle.
    fn model_with_patches(
        cx: &mut TestAppContext,
    ) -> (Entity<ProjectModel>, ImageId, ImageId, Vec<InpaintId>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image1 = model.update(cx, |model, cx| {
            model.add_image("pages/page-01.png", 900.0, 1200.0, cx)
        });
        let image2 = model.update(cx, |model, cx| {
            model.add_image("pages/page-02.png", 900.0, 1200.0, cx)
        });
        let p1 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image1, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let p2 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image1, [50.0, 60.0, 70.0, 80.0], cx)
        });
        let p3 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image2, [100.0, 110.0, 120.0, 130.0], cx)
        });
        (model, image1, image2, vec![p1, p2, p3])
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<LayersPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|_window, cx| LayersPanel::new(model, cx));
        (panel, vcx.clone())
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    fn recorder_on(cx: &mut TestAppContext, panel: &Entity<LayersPanel>) -> Entity<Recorder> {
        let panel = panel.clone();
        cx.new(move |cx| Recorder::new(&panel, cx))
    }

    fn events(cx: &mut TestAppContext, recorder: &Entity<Recorder>) -> Vec<LayersPanelEvent> {
        recorder.update(cx, |recorder, _cx| recorder.events.clone())
    }

    fn row_ids(cx: &mut TestAppContext, panel: &Entity<LayersPanel>) -> Vec<InpaintId> {
        panel.update(cx, |panel, _cx| {
            panel.rows().iter().map(|row| row.id).collect()
        })
    }

    fn model_patch_ids(cx: &mut TestAppContext, model: &Entity<ProjectModel>) -> Vec<InpaintId> {
        model.update(cx, |model, _cx| {
            model
                .project()
                .inpaint_patches()
                .iter()
                .map(|patch| patch.id)
                .collect()
        })
    }

    /// `debug_bounds` requires a `'static` selector; row,
    /// delete, and repaint selectors are runtime strings, so
    /// tests leak one per row assertion (test-only, bounded by
    /// the row count each test creates; the ResultsPanel
    /// precedent).
    fn row_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_row_selector(id).into_boxed_str())
    }

    fn title_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_title_selector(id).into_boxed_str())
    }

    fn subtitle_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_subtitle_selector(id).into_boxed_str())
    }

    fn ellipsis_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_ellipsis_selector(id).into_boxed_str())
    }

    fn delete_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_delete_selector(id).into_boxed_str())
    }

    fn delete_chip_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_delete_chip_selector(id).into_boxed_str())
    }

    fn repaint_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_repaint_selector(id).into_boxed_str())
    }

    fn thumb_image_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_thumb_image_selector(id).into_boxed_str())
    }

    fn thumb_placeholder_selector_static(id: InpaintId) -> &'static str {
        Box::leak(layer_thumb_placeholder_selector(id).into_boxed_str())
    }

    fn header_selector_static(image_id: ImageId) -> &'static str {
        Box::leak(layer_image_header_selector(image_id).into_boxed_str())
    }

    /// Top edge of the drawn element under `selector` (panics
    /// when it is not painted).
    fn top_of(vcx: &mut VisualTestContext, selector: &'static str) -> f32 {
        let bounds = vcx.debug_bounds(selector).expect("element is drawn");
        f32::from(bounds.origin.y)
    }

    /// Top edge and height of the drawn element under `selector`
    /// (panics when it is not painted).
    fn bounds_of(vcx: &mut VisualTestContext, selector: &'static str) -> (f32, f32) {
        let bounds = vcx.debug_bounds(selector).expect("element is drawn");
        (f32::from(bounds.origin.y), f32::from(bounds.size.height))
    }

    fn row_drawn(vcx: &mut VisualTestContext, id: InpaintId) -> bool {
        vcx.debug_bounds(row_selector_static(id)).is_some()
    }

    /// Origin and size of the drawn element under `selector`, in px.
    fn rect_of(vcx: &mut VisualTestContext, selector: &'static str) -> (f32, f32, f32, f32) {
        let bounds = vcx.debug_bounds(selector).expect("element is drawn");
        (
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        )
    }

    /// The topmost non-transparent fill painted at a debug target's
    /// bounds (the Home DL-02 test's read): proves the visible surface
    /// of the inset without rasterizing the frame.
    fn painted_fill(vcx: &mut VisualTestContext, selector: &'static str) -> gpui_kit::Background {
        let bounds = vcx.debug_bounds(selector).expect("fill target is drawn");
        vcx.update(|window, _cx| {
            let scaled = bounds.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .map(|quad| quad.background)
                .unwrap_or_else(|| panic!("a fill is painted at {selector}"))
        })
    }
    /// The fills painted exactly at a debug target's bounds (the
    /// `painted_fill` read without asserting one exists): empty for
    /// a chrome-neutral control at rest.
    fn fills_at(vcx: &mut VisualTestContext, selector: &'static str) -> Vec<gpui_kit::Background> {
        let bounds = vcx.debug_bounds(selector).expect("fill target is drawn");
        vcx.update(|window, _cx| {
            let scaled = bounds.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .map(|quad| quad.background)
                .collect()
        })
    }

    /// Label and native toggled state of the header eye button, read
    /// from the accessibility snapshots inside its drawn bounds.
    fn visibility_button(vcx: &mut VisualTestContext) -> (Option<String>, Option<bool>) {
        let bounds = vcx
            .debug_bounds(LAYERS_VISIBILITY_BUTTON_SELECTOR)
            .expect("header eye is drawn");
        vcx.update(|window, _cx| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|node| node.role() == Some(gpui_kit::Role::Button))
                .find(|node| bounds.contains(&node.bounds().center()))
                .map(|node| (node.label().map(str::to_owned), node.checked()))
                .expect("the header eye is an accessible button")
        })
    }

    fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
        let bounds = vcx.debug_bounds(selector).expect("selector is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    fn click_row(vcx: &mut VisualTestContext, id: InpaintId) {
        click_selector(vcx, row_selector_static(id));
    }

    /// Acceptance: rows render from ProjectModel and update
    /// on model events (InpaintAdded appends, InpaintRemoved
    /// drops; titles renumber by per-image ordinal while the
    /// surviving patches keep their ids and selectors).
    #[gpui_kit::test]
    fn rows_render_from_model_and_update_on_model_events(cx: &mut TestAppContext) {
        let (model, _image1, image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        assert!(vcx.debug_bounds(LAYERS_PANEL_SELECTOR).is_some());
        assert!(row_drawn(&mut vcx, ids[0]));
        panel.update(cx, |panel, _cx| {
            let rows = panel.rows();
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[0].title.as_str(), "Inpaint  1");
            assert_eq!(
                rows[0].subtitle.as_str(),
                "page-01.png  \u{2022}  30\u{d7}40  @ 10,20"
            );
            assert_eq!(rows[1].title.as_str(), "Inpaint  2");
            assert_eq!(rows[2].title.as_str(), "Inpaint  1");
            assert_eq!(
                rows[2].subtitle.as_str(),
                "page-02.png  \u{2022}  120\u{d7}130  @ 100,110"
            );
            assert!(panel.has_images);
        });

        // InpaintAdded through the model lands in the snapshot.
        let p4 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image2, [1.0, 2.0, 3.0, 4.0], cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![ids[0], ids[1], ids[2], p4]);
        assert!(row_drawn(&mut vcx, p4), "appended row drawn");
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.rows()[3].title.as_str(), "Inpaint  2");
        });

        // InpaintRemoved through the model drops the row; the
        // survivor's title renumbers (display only) while its
        // selector - the stable key - is unchanged.
        let p2_selector_before = layer_row_selector(ids[1]);
        model.update(cx, |model, cx| {
            model.remove_inpaint_patch(ids[0], cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![ids[1], ids[2], p4]);
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.rows()[0].title.as_str(), "Inpaint  1");
            assert_eq!(panel.rows()[0].id, ids[1]);
        });
        assert_eq!(layer_row_selector(ids[1]), p2_selector_before);
        assert!(row_drawn(&mut vcx, ids[1]));
    }

    /// Acceptance (LY-03): grouping follows the page (tab) order, not
    /// consecutive runs of the flat patch list. A patch added to the
    /// first page after one on the second must not open a second
    /// first-page header or move the first page's rows below the
    /// second: Iced iterates the loaded images in tab order with one
    /// header per page (ui/src/panel/inpaint.rs:293-347).
    #[gpui_kit::test]
    fn rows_group_by_page_order_not_patch_insertion_order(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image1 = model.update(cx, |model, cx| {
            model.add_image("pages/page-01.png", 900.0, 1200.0, cx)
        });
        let image2 = model.update(cx, |model, cx| {
            model.add_image("pages/page-02.png", 900.0, 1200.0, cx)
        });
        let p1 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image1, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let p2 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image2, [50.0, 60.0, 70.0, 80.0], cx)
        });
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![p1, p2]);

        // Out of page order: a later patch on the first page. Iced
        // files it under the first page, not after the second page.
        let p3 = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image1, [90.0, 100.0, 110.0, 120.0], cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);

        // Page order with one run per page: [p1, p3] under page 1 and
        // [p2] under page 2 - not the insertion order [p1, p2, p3].
        assert_eq!(row_ids(cx, &panel), vec![p1, p3, p2]);
        panel.update(cx, |panel, _cx| {
            assert_eq!(
                panel.items,
                vec![
                    LayerItem::Header {
                        image_id: image1,
                        name: SharedString::from("page-01.png"),
                        count: 2,
                    },
                    LayerItem::Row(0),
                    LayerItem::Row(1),
                    LayerItem::Header {
                        image_id: image2,
                        name: SharedString::from("page-02.png"),
                        count: 1,
                    },
                    LayerItem::Row(2),
                ],
                "one header per page, pages in tab order"
            );
            assert_eq!(panel.rows()[0].title.as_str(), "Inpaint  1");
            assert_eq!(panel.rows()[1].title.as_str(), "Inpaint  2");
            assert_eq!(panel.rows()[2].title.as_str(), "Inpaint  1");
        });

        // The painted stack agrees: page 1's header and both rows sit
        // above page 2's header and row.
        let header1 = top_of(&mut vcx, header_selector_static(image1));
        let row1 = top_of(&mut vcx, row_selector_static(p1));
        let row3 = top_of(&mut vcx, row_selector_static(p3));
        let header2 = top_of(&mut vcx, header_selector_static(image2));
        let row2 = top_of(&mut vcx, row_selector_static(p2));
        assert!(
            header1 < row1 && row1 < row3 && row3 < header2 && header2 < row2,
            "page 1 group stacks above page 2 (LY-03): {header1} {row1} {row3} {header2} {row2}"
        );

        // The per-page ordinal Repaint addresses follows the page, not
        // the flat patch list position.
        let recorder = recorder_on(cx, &panel);
        panel.update(cx, |panel, cx| panel.select_patch(p3, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(panel.update(cx, |panel, cx| panel.request_repaint(p3, cx)));
        cx.run_until_parked();
        assert_eq!(
            events(cx, &recorder).last(),
            Some(&LayersPanelEvent::RepaintRequested {
                id: p3,
                image_id: image1,
                ordinal: 1,
            })
        );
    }

    /// Acceptance (LY-04): the slots keep the legacy column
    /// rhythm. Iced stacks the sections in a `column` with
    /// `spacing(scale::s(6.0))` (ui/src/panel/inpaint.rs:387), so
    /// 0.5 rem of inner inset shows between every header/row card
    /// - header to first row, row to row, row to next header - and
    /// nothing trails the last slot. The cards themselves keep
    /// their measured heights (1.75 rem header, content-driven
    /// rows at least 3.5 rem tall), so coloured rows read as
    /// separate blocks instead of one flush stack.
    #[gpui_kit::test]
    fn list_slots_keep_the_iced_six_px_column_rhythm(cx: &mut TestAppContext) {
        let (model, image1, image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        // The first frame measures the list width in prepaint;
        // the second sizes rows at it (the VirtualList's
        // content-driven heights are width-keyed, LY-08).
        draw(&mut vcx);
        draw(&mut vcx);

        let rem_px = vcx.update(|window, _cx| window.rem_size());
        let rem = f32::from(rem_px);
        let gap = rem * 0.5;
        let header_h = rem * 1.75;
        let close = |a: f32, b: f32| (a - b).abs() < 0.01;

        // The size table driving the scrollbar: content-driven
        // rows are at least the 3.5 rem card rhythm (they may grow
        // past it when GPUI's line boxes need more), and only the
        // last slot omits the trailing column gap.
        let table: Vec<f32> = vcx.update(|window, cx| {
            panel.update(cx, |panel, _cx| {
                panel
                    .item_sizes(window)
                    .iter()
                    .map(|size| f32::from(size.height))
                    .collect()
            })
        });
        let row_h = table[1] - gap;
        assert!(
            row_h >= rem * 3.5 - 0.01,
            "rows keep at least the 3.5 rem rhythm: {row_h}"
        );

        // Painted bounds: each card keeps its own height; the
        // distance to the next card's top is that height + gap.
        let (header1_top, header1_h) = bounds_of(&mut vcx, header_selector_static(image1));
        let (row1_top, row1_h) = bounds_of(&mut vcx, row_selector_static(ids[0]));
        let (row2_top, row2_h) = bounds_of(&mut vcx, row_selector_static(ids[1]));
        let (header2_top, header2_h) = bounds_of(&mut vcx, header_selector_static(image2));
        let (row3_top, row3_h) = bounds_of(&mut vcx, row_selector_static(ids[2]));

        assert!(
            close(header1_h, header_h) && close(header2_h, header_h),
            "header cards stay {header_h}px tall: {header1_h} {header2_h}"
        );
        for (id, h) in [(ids[0], row1_h), (ids[1], row2_h), (ids[2], row3_h)] {
            assert!(
                close(h, row_h),
                "row {} card stays {row_h}px tall, got {h}",
                id.0
            );
        }
        let gaps = [
            ("header1 -> row1", row1_top - (header1_top + header1_h)),
            ("row1 -> row2", row2_top - (row1_top + row1_h)),
            ("row2 -> header2", header2_top - (row2_top + row2_h)),
            ("header2 -> row3", row3_top - (header2_top + header2_h)),
        ];
        for (edge, actual) in gaps {
            assert!(
                close(actual, gap),
                "{edge} keeps the 6px rhythm: gap {actual}px vs {gap}px"
            );
        }

        let expected = [
            header_h + gap,
            row_h + gap,
            row_h + gap,
            header_h + gap,
            row_h,
        ];
        assert_eq!(table.len(), expected.len(), "one slot per header and row");
        for (ix, (actual, want)) in table.iter().zip(expected).enumerate() {
            assert!(
                close(*actual, want),
                "slot {ix} height {actual}px vs {want}px"
            );
        }
    }

    /// Acceptance (LY-08, #405): the title/subtitle wrap at the
    /// real list width instead of truncating inside a fixed row,
    /// and an unselected row keeps Iced's muted ellipsis
    /// affordance. The painted row and the VirtualList size
    /// table agree on the wrapped height, so the scrollbar and
    /// the following slot keep the column rhythm.
    #[gpui_kit::test]
    fn wrapped_row_text_grows_the_slot_and_keeps_the_unselected_ellipsis(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image = model.update(cx, |model, cx| {
            model.add_image("pages/a fairly long page name 01.png", 900.0, 1200.0, cx)
        });
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image, [10.0, 20.0, 30.0, 40.0], cx)
        });
        let (panel, mut vcx) = panel_on(cx, model);
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        vcx.simulate_resize(size(px(320.0), px(600.0)));
        // The first frame measures the list width in prepaint;
        // the second wraps the rows at it.
        draw(&mut vcx);
        draw(&mut vcx);

        let (row_top, row_h) = bounds_of(&mut vcx, row_selector_static(patch));
        assert!(
            row_h > 42.0 + 0.5,
            "wrapped text grows the 3.5 rem row: {row_h}"
        );
        let (subtitle_top, subtitle_h) = bounds_of(&mut vcx, subtitle_selector_static(patch));
        assert!(
            subtitle_h > 20.0,
            "the subtitle wraps to multiple lines instead of truncating: {subtitle_h}px"
        );
        assert!(
            subtitle_top + subtitle_h <= row_top + row_h + 0.5,
            "the wrapped subtitle stays inside the row: {} vs {}",
            subtitle_top + subtitle_h,
            row_top + row_h
        );
        assert!(
            vcx.debug_bounds(ellipsis_selector_static(patch)).is_some(),
            "an unselected row ends with the legacy ellipsis"
        );
        assert!(
            vcx.debug_bounds(delete_selector_static(patch)).is_none(),
            "actions stay selected-only"
        );

        // The size table that drives the scrollbar carries the
        // painted wrapped height (this is the only slot, so no
        // trailing column gap).
        let slot_h = vcx.update(|window, cx| {
            panel.update(cx, |panel, _cx| {
                f32::from(panel.item_sizes(window)[1].height)
            })
        });
        assert!(
            (slot_h - row_h).abs() < 0.5,
            "the size table matches the painted row: {slot_h} vs {row_h}"
        );

        // Selecting swaps the ellipsis for Delete/Repaint.
        panel.update(cx, |panel, cx| panel.select_patch(patch, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(ellipsis_selector_static(patch)).is_none(),
            "the selected row shows actions, not the ellipsis"
        );
        assert!(vcx.debug_bounds(delete_selector_static(patch)).is_some());
        assert!(vcx.debug_bounds(repaint_selector_static(patch)).is_some());
    }

    /// Acceptance (LY-07): the row's type scales with the rem
    /// base exactly like the row card and thumbnail, so a large
    /// `ui_font_size` never leaves fixed-px text in the growing
    /// card. TH-01 converted the row's literal px roles to
    /// design rems; this pins the painted Layers row itself: at
    /// a 24px base font the title/subtitle line boxes, the row
    /// height and the thumbnail all double.
    #[gpui_kit::test]
    fn layer_row_type_and_chrome_double_with_the_rem_base(cx: &mut TestAppContext) {
        let (model, _image1, _image2, ids) = model_with_patches(cx);
        let (_panel, mut vcx) = panel_on(cx, model);
        let measure = |vcx: &mut VisualTestContext, rem: f32| -> (f32, f32, f32, f32) {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            // Re-measure the wrapped rows at the real list
            // width after the prepaint publishes it.
            draw(vcx);
            draw(vcx);
            let title = vcx
                .debug_bounds(title_selector_static(ids[0]))
                .expect("the row title is drawn")
                .size
                .height;
            let subtitle = vcx
                .debug_bounds(subtitle_selector_static(ids[0]))
                .expect("the row subtitle is drawn")
                .size
                .height;
            let (_, row_h) = bounds_of(vcx, row_selector_static(ids[0]));
            let (_, thumb_h) = bounds_of(vcx, thumb_placeholder_selector_static(ids[0]));
            (f32::from(title), f32::from(subtitle), row_h, thumb_h)
        };
        let base = measure(&mut vcx, 12.0);
        let zoomed = measure(&mut vcx, 24.0);
        for (role, at_base, at_zoom) in [
            ("title", base.0, zoomed.0),
            ("subtitle", base.1, zoomed.1),
            ("row card", base.2, zoomed.2),
            ("thumbnail", base.3, zoomed.3),
        ] {
            assert!(at_base > 0.0, "{role} has a painted box: {at_base}");
            // Line boxes can round to whole px; the 10% band still
            // rejects the fixed-px regression (a 1.0 ratio).
            assert!(
                (at_zoom / at_base - 2.0).abs() < 0.1,
                "24px base should double the {role}: {at_zoom} vs {at_base}"
            );
        }
    }

    /// Acceptance: rows keep identity across reorder-like
    /// edits. The pure model has no patch reorder mutator, so
    /// the index-shifting edits are sibling deletes/appends:
    /// the selection (an InpaintId) follows its patch through
    /// them, and deleting the selected patch clears it
    /// (legacy parity) with one SelectionChanged(None).
    #[gpui_kit::test]
    fn selection_and_identity_are_stable_across_sibling_deletes(cx: &mut TestAppContext) {
        let (model, _image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = recorder_on(cx, &panel);
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.select_patch(ids[1], cx));
        cx.run_until_parked();
        let selected = panel.update(cx, |panel, _cx| panel.selected_patch());
        assert_eq!(selected, Some(ids[1]));

        // Delete the sibling before the selection: its index
        // shifts 1 -> 0, the id and selection do not move.
        model.update(cx, |model, cx| {
            model.remove_inpaint_patch(ids[0], cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![ids[1], ids[2]]);
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.rows()[0].id, ids[1], "selection sits at index 0 now");
            assert_eq!(panel.selected_patch(), Some(ids[1]));
        });
        assert_eq!(
            events(cx, &recorder),
            vec![LayersPanelEvent::SelectionChanged(Some(ids[1]))],
            "sibling delete does not touch the selection"
        );

        // Delete the selected patch itself (externally): the
        // selection clears and reports once.
        model.update(cx, |model, cx| {
            model.remove_inpaint_patch(ids[1], cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![ids[2]]);
        let selected = panel.update(cx, |panel, _cx| panel.selected_patch());
        assert_eq!(selected, None, "deleted selection clears (legacy parity)");
        assert_eq!(
            events(cx, &recorder).last(),
            Some(&LayersPanelEvent::SelectionChanged(None))
        );
        // The survivor kept its identity throughout.
        assert!(row_drawn(&mut vcx, ids[2]));
        assert_eq!(
            layer_row_selector(ids[2]),
            format!("layer-row-{}", ids[2].0)
        );
    }

    /// Acceptance: toggle/delete update the model correctly.
    /// A row press selects (SelectionChanged once); the
    /// selected row's Delete button removes that patch from
    /// the model by InpaintId, clears the selection, and
    /// emits PatchDeleted. Unknown ids are no-ops.
    #[gpui_kit::test]
    fn click_selects_and_delete_button_updates_the_model(cx: &mut TestAppContext) {
        let (model, image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = recorder_on(cx, &panel);
        draw(&mut vcx);

        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);
        let selected = panel.update(cx, |panel, _cx| panel.selected_patch());
        assert_eq!(selected, Some(ids[1]));
        assert_eq!(
            events(cx, &recorder),
            vec![LayersPanelEvent::SelectionChanged(Some(ids[1]))]
        );

        // The Delete button exists only on the selected row.
        assert!(
            vcx.debug_bounds(delete_selector_static(ids[1])).is_some(),
            "delete drawn on the selected row"
        );
        click_selector(&mut vcx, delete_selector_static(ids[1]));
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            model_patch_ids(cx, &model),
            vec![ids[0], ids[2]],
            "model lost exactly the deleted patch"
        );
        assert_eq!(row_ids(cx, &panel), vec![ids[0], ids[2]]);
        let selected = panel.update(cx, |panel, _cx| panel.selected_patch());
        assert_eq!(selected, None);
        assert_eq!(
            events(cx, &recorder),
            vec![
                LayersPanelEvent::SelectionChanged(Some(ids[1])),
                LayersPanelEvent::SelectionChanged(None),
                LayersPanelEvent::PatchDeleted {
                    id: ids[1],
                    image_id: image1,
                    bounds: [50.0, 60.0, 70.0, 80.0],
                },
            ]
        );

        // Unknown id: false, no event, model untouched.
        let removed = panel.update(cx, |panel, cx| panel.delete_patch(InpaintId(999), cx));
        assert!(!removed);
        cx.run_until_parked();
        assert_eq!(model_patch_ids(cx, &model), vec![ids[0], ids[2]]);
        assert_eq!(events(cx, &recorder).len(), 3);
    }

    /// Acceptance (#295): clicking the already-selected row
    /// deselects it (legacy row toggle, ui/src/panel/inpaint.rs:
    /// 264-271), and the painted selection affordance - the
    /// Delete action the row draws only while selected - agrees
    /// with the retained selection in both directions.
    #[gpui_kit::test]
    fn clicking_the_selected_row_deselects_it(cx: &mut TestAppContext) {
        let (model, _image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = recorder_on(cx, &panel);
        draw(&mut vcx);

        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_patch()),
            Some(ids[1])
        );
        assert!(
            vcx.debug_bounds(delete_selector_static(ids[1])).is_some(),
            "selected row paints the Delete action"
        );

        // A second press on the same row deselects; the painted
        // affordance disappears with the selection.
        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_patch()),
            None,
            "second press clears the selection"
        );
        assert!(
            vcx.debug_bounds(delete_selector_static(ids[1])).is_none(),
            "deselected row paints no Delete action"
        );
        assert_eq!(
            events(cx, &recorder),
            vec![
                LayersPanelEvent::SelectionChanged(Some(ids[1])),
                LayersPanelEvent::SelectionChanged(None),
            ]
        );

        // The row stays listed and a later press selects again.
        assert!(row_drawn(&mut vcx, ids[1]));
        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_patch()),
            Some(ids[1])
        );
        assert_eq!(events(cx, &recorder).len(), 3);
    }

    /// Acceptance (#293): Repaint is a selected-row action gated
    /// by the editor's bulk-busy mirror. Without a selection the
    /// control is absent and the request refuses; selecting shows
    /// it and a click reports RepaintRequested with the stable
    /// id, owning page, and per-page ordinal. While busy the
    /// button stays drawn but disabled, and the direct seam
    /// refuses as well.
    #[gpui_kit::test]
    fn repaint_requires_the_selection_and_the_bulk_idle_state(cx: &mut TestAppContext) {
        let (model, image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = recorder_on(cx, &panel);
        draw(&mut vcx);

        // No selection: no Repaint control, no request.
        assert!(
            vcx.debug_bounds(repaint_selector_static(ids[0])).is_none(),
            "unselected rows offer Delete only"
        );
        assert!(!panel.update(cx, |panel, cx| panel.request_repaint(ids[0], cx)));
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty());

        // Selected row: the control appears in the idle state.
        panel.update(cx, |panel, cx| panel.select_patch(ids[1], cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(vcx.debug_bounds(repaint_selector_static(ids[1])).is_some());
        assert!(
            vcx.debug_bounds(repaint_selector_static(ids[0])).is_none(),
            "sibling rows stay Delete-only"
        );
        assert!(panel.update(cx, |panel, _cx| panel.can_repaint(ids[1])));
        click_selector(&mut vcx, repaint_selector_static(ids[1]));
        cx.run_until_parked();
        assert_eq!(
            events(cx, &recorder),
            vec![
                LayersPanelEvent::SelectionChanged(Some(ids[1])),
                LayersPanelEvent::RepaintRequested {
                    id: ids[1],
                    image_id: image1,
                    ordinal: 1,
                },
            ]
        );

        // Busy: the control stays drawn but disabled; a click
        // emits nothing and the direct seam refuses.
        panel.update(cx, |panel, _cx| panel.set_bulk_busy(true));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(panel.update(cx, |panel, _cx| panel.bulk_busy()));
        assert!(!panel.update(cx, |panel, _cx| panel.can_repaint(ids[1])));
        assert!(vcx.debug_bounds(repaint_selector_static(ids[1])).is_some());
        click_selector(&mut vcx, repaint_selector_static(ids[1]));
        cx.run_until_parked();
        assert_eq!(
            events(cx, &recorder).len(),
            2,
            "disabled click emits nothing"
        );
        assert!(!panel.update(cx, |panel, cx| panel.request_repaint(ids[1], cx)));
        cx.run_until_parked();
        assert_eq!(events(cx, &recorder).len(), 2);

        // Idle again: the same action reports once more.
        panel.update(cx, |panel, _cx| panel.set_bulk_busy(false));
        cx.run_until_parked();
        draw(&mut vcx);
        click_selector(&mut vcx, repaint_selector_static(ids[1]));
        cx.run_until_parked();
        assert_eq!(
            events(cx, &recorder).last(),
            Some(&LayersPanelEvent::RepaintRequested {
                id: ids[1],
                image_id: image1,
                ordinal: 1,
            })
        );
        assert_eq!(events(cx, &recorder).len(), 3);
    }

    /// The header visibility toggle is controlled by its
    /// owner (issue #255): default shown (legacy), a request
    /// emits VisibilityChanged once without mutating the
    /// panel, the owner's sync_show_inpaint is the only write
    /// path, redundant requests/syncs stay silent, and hiding
    /// dims but never unlists the rows.
    #[gpui_kit::test]
    fn visibility_toggle_requests_and_mirrors_the_owner(cx: &mut TestAppContext) {
        let (model, _image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = recorder_on(cx, &panel);
        draw(&mut vcx);

        assert!(
            panel.update(cx, |panel, _cx| panel.show_inpaint()),
            "legacy default: inpaint layer shown"
        );

        // A request reports intent and does not own the value.
        panel.update(cx, |panel, cx| panel.request_show_inpaint(false, cx));
        cx.run_until_parked();
        assert!(
            panel.update(cx, |panel, _cx| panel.show_inpaint()),
            "request alone leaves the rendered value with the owner"
        );
        assert_eq!(
            events(cx, &recorder),
            vec![LayersPanelEvent::VisibilityChanged(false)]
        );

        // The owner's mirror is the one write path; it emits
        // nothing (no feedback loop).
        panel.update(cx, |panel, cx| panel.sync_show_inpaint(false, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(!panel.update(cx, |panel, _cx| panel.show_inpaint()));
        assert_eq!(events(cx, &recorder).len(), 1);
        assert!(row_drawn(&mut vcx, ids[0]), "hidden rows stay listed");

        // Redundant request and sync: no second event/frame.
        panel.update(cx, |panel, cx| panel.request_show_inpaint(false, cx));
        panel.update(cx, |panel, cx| panel.sync_show_inpaint(false, cx));
        cx.run_until_parked();
        assert_eq!(events(cx, &recorder).len(), 1);

        // The header eye button is the same request path: it asks
        // for the opposite value, and the owner mirrors it back.
        click_selector(&mut vcx, LAYERS_VISIBILITY_SELECTOR);
        cx.run_until_parked();
        assert!(
            !panel.update(cx, |panel, _cx| panel.show_inpaint()),
            "button click only requests until the owner syncs"
        );
        assert_eq!(
            events(cx, &recorder).last(),
            Some(&LayersPanelEvent::VisibilityChanged(true))
        );
        panel.update(cx, |panel, cx| panel.sync_show_inpaint(true, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(panel.update(cx, |panel, _cx| panel.show_inpaint()));
        assert!(row_drawn(&mut vcx, ids[0]));
    }

    /// LY-06 visual gate: Iced draws the header eye as a neutral icon
    /// button with a Hide/Show tooltip (`ui/src/panel/inpaint.rs:58-90`).
    /// The port used a checked kit Toggle, whose pressed state filled
    /// the control with the accent token as a solid chip, so the eye
    /// read as a selected control instead of a plain icon button.
    #[gpui_kit::test]
    fn header_eye_is_a_neutral_icon_button_with_hide_show_affordance(cx: &mut TestAppContext) {
        let (model, _image1, _image2, _ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        let accent: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.accent).into();
        assert!(
            !fills_at(&mut vcx, LAYERS_VISIBILITY_BUTTON_SELECTOR).contains(&accent),
            "the shown header eye must not paint a checked accent chip"
        );
        let (label, checked) = visibility_button(&mut vcx);
        assert_eq!(label.as_deref(), Some("Hide inpaint layer"));
        assert_eq!(
            checked,
            Some(true),
            "the shown state stays exposed to assistive tech"
        );

        // Hiding swaps the affordance: the icon and the tooltip both
        // describe the action the next click performs, like Iced.
        panel.update(cx, |panel, cx| panel.sync_show_inpaint(false, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(
            !fills_at(&mut vcx, LAYERS_VISIBILITY_BUTTON_SELECTOR).contains(&accent),
            "the hidden header eye must not paint a checked accent chip"
        );
        let (label, checked) = visibility_button(&mut vcx);
        assert_eq!(label.as_deref(), Some("Show inpaint layer"));
        assert_eq!(checked, Some(false));
    }

    /// LY-09 visual gate: Iced paints the selected row's Delete
    /// action with the shared neutral panel-button chip
    /// (`ui/src/panel/mod.rs::button_style`, used at
    /// `ui/src/panel/inpaint.rs:179-203`), not a red danger
    /// button. The selected title/subtitle half of the finding is
    /// already pinned by TH-06
    /// (`row.rs::selected_rows_keep_the_iced_label_roles`).
    #[gpui_kit::test]
    fn delete_is_a_neutral_panel_chip_not_a_danger_button(cx: &mut TestAppContext) {
        let (model, _image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        click_row(&mut vcx, ids[0]);
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_patch()),
            Some(ids[0])
        );

        let neutral_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button.into());
        let danger_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button_danger.into());
        assert_ne!(
            neutral_fill, danger_fill,
            "the neutral and danger fills are distinct"
        );
        assert_eq!(
            painted_fill(&mut vcx, delete_chip_selector_static(ids[0])),
            neutral_fill,
            "Delete keeps Iced's neutral panel chip, not the danger fill"
        );
    }

    /// Acceptance (LY-01): a row whose page has a runtime
    /// inpaint layer paints that crop instead of the generic
    /// placeholder; a model-only sibling keeps the placeholder.
    /// The cache the editor attaches is observed, so committing
    /// or removing a layer repaints the row without a model
    /// event, and hiding the panel-global layer keeps the crop
    /// listed (dimmed by the pinned 0.45 opacity).
    #[gpui_kit::test]
    fn thumbnails_paint_runtime_patch_layers(cx: &mut TestAppContext) {
        let (model, image1, _image2, ids) = model_with_patches(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        // No cache attached: every row keeps the legacy
        // model-only placeholder (an empty tile, not an icon).
        assert!(
            vcx.debug_bounds(thumb_placeholder_selector_static(ids[0]))
                .is_some(),
            "model-only patch paints the placeholder"
        );
        assert!(
            vcx.debug_bounds(thumb_image_selector_static(ids[0]))
                .is_none(),
            "no runtime pixels, no crop"
        );

        // The viewer cache holds p1's runtime pixels: the row
        // resolves them by (image, bounds) and paints the crop.
        let cache = cx.new(|_| PageCache::new());
        let metas = model.read_with(cx, |model, _cx| model.project().images().to_vec());
        cache.update(cx, |cache, cx| {
            assert!(cache.sync(&metas));
            assert!(cache.append_inpaint_layer(
                image1,
                PageInpaintLayer::from_rgba(
                    [10.0, 20.0, 30.0, 40.0],
                    None,
                    2,
                    2,
                    vec![
                        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
                    ],
                ),
                cx,
            ));
        });
        panel.update(cx, |panel, cx| panel.attach_page_cache(cache.clone(), cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(thumb_image_selector_static(ids[0]))
                .is_some(),
            "runtime crop painted in place of the placeholder"
        );
        assert!(
            vcx.debug_bounds(thumb_placeholder_selector_static(ids[0]))
                .is_none(),
            "the placeholder yields to the crop"
        );
        assert!(
            vcx.debug_bounds(thumb_placeholder_selector_static(ids[1]))
                .is_some(),
            "a sibling without runtime pixels keeps the placeholder"
        );
        assert!(
            vcx.debug_bounds(thumb_image_selector_static(ids[1]))
                .is_none()
        );

        // Hidden layer: the crop stays listed (Iced dims it to
        // 0.45 rather than swapping the tile).
        panel.update(cx, |panel, cx| panel.sync_show_inpaint(false, cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(thumb_image_selector_static(ids[0]))
                .is_some(),
            "hidden layer keeps the crop"
        );

        // Removing the retained layer repaints through the cache
        // observation and falls back to the placeholder.
        cache.update(cx, |cache, cx| {
            assert!(cache.remove_inpaint_layer_by_bounds(image1, [10.0, 20.0, 30.0, 40.0], cx,));
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(thumb_image_selector_static(ids[0]))
                .is_none(),
            "removed runtime pixels drop the crop"
        );
        assert!(
            vcx.debug_bounds(thumb_placeholder_selector_static(ids[0]))
                .is_some(),
            "removed runtime pixels restore the placeholder"
        );
    }

    /// Empty states follow the legacy copy split: no images
    /// vs images without patches (asserted through the
    /// snapshot's image presence; the texts are the legacy
    /// constants rendered by the empty branch).
    #[gpui_kit::test]
    fn empty_states_track_image_presence(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        assert!(vcx.debug_bounds(LAYERS_PANEL_SELECTOR).is_some());
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.row_count(), 0);
            assert!(!panel.has_images, "no-images empty copy");
        });

        let image = model.update(cx, |model, cx| {
            model.add_image("page.png", 100.0, 100.0, cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.row_count(), 0);
            assert!(panel.has_images, "no-patches empty copy");
        });

        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image, [0.0, 0.0, 10.0, 10.0], cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(row_ids(cx, &panel), vec![patch]);
        assert!(row_drawn(&mut vcx, patch));
    }

    /// LY-05 visual gate: Iced keeps the empty copy inside the layer
    /// card's INNER_BG inset with the footer hint under it, and the
    /// no-patches state carries the third "Tip: click a layer…" line
    /// (`ui/src/panel/inpaint.rs:349-433`). The port dropped both
    /// surfaces for a bare two-line card and set the primary line at
    /// the 12px body size instead of the 11px section size.
    #[gpui_kit::test]
    fn empty_state_keeps_the_inset_card_footer_and_tip(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (_panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        // No images: the legacy two-line copy sits inside the same
        // inset the list draws on, with the footer hint under it.
        let (inset_x, inset_y, _inset_w, inset_h) = rect_of(&mut vcx, LAYERS_INSET_SELECTOR);
        let (empty_x, empty_y, _empty_w, _empty_h) = rect_of(&mut vcx, LAYERS_EMPTY_SELECTOR);
        let (footer_x, footer_y, _footer_w, _footer_h) = rect_of(&mut vcx, LAYERS_FOOTER_SELECTOR);
        assert_eq!(
            painted_fill(&mut vcx, LAYERS_INSET_SELECTOR),
            layer_inner_bg().into(),
            "the empty state sits on the Iced INNER_BG inset"
        );
        // The inset's 4px padding sits inside its 1px hairline.
        assert_eq!(empty_x, inset_x + 5.0, "the inset's 4px padding");
        assert_eq!(empty_y, inset_y + 5.0, "the inset's 4px padding");
        assert_eq!(footer_x, inset_x, "the footer starts at the inset edge");
        assert!(
            footer_y >= inset_y + inset_h,
            "the footer hint sits under the inset: {footer_y} vs {}",
            inset_y + inset_h
        );
        assert!(
            vcx.debug_bounds(LAYERS_EMPTY_TIP_SELECTOR).is_none(),
            "no pages: Iced shows the tip line only in the no-patches copy"
        );

        // The primary line is the 11px section size: it shares the
        // painted line height of the header's LAYERS overline instead
        // of the 12px body line the port used.
        let (_px, _py, _pw, primary_h) = rect_of(&mut vcx, LAYERS_EMPTY_PRIMARY_SELECTOR);
        let (_hx, _hy, _hw, label_h) = rect_of(&mut vcx, LAYERS_HEADER_LABEL_SELECTOR);
        assert_eq!(
            primary_h, label_h,
            "empty primary text is the 11px section size"
        );

        // A page without patches: the third Tip line joins the copy
        // column, under the two legacy lines.
        let image = model.update(cx, |model, cx| {
            model.add_image("page.png", 100.0, 100.0, cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);
        let (tip_x, tip_y, _tip_w, _tip_h) = rect_of(&mut vcx, LAYERS_EMPTY_TIP_SELECTOR);
        let (_ex, empty_y, _ew, empty_h) = rect_of(&mut vcx, LAYERS_EMPTY_SELECTOR);
        assert_eq!(tip_x, empty_x, "the tip shares the copy column");
        assert!(tip_y >= empty_y, "the tip renders last in the copy");
        assert!(
            empty_h > primary_h,
            "the no-patches copy grew by the tip line"
        );
        assert_eq!(
            painted_fill(&mut vcx, LAYERS_INSET_SELECTOR),
            layer_inner_bg().into(),
            "the no-patches state keeps the inset"
        );
        let (_fx, footer_y, _fw, _fh) = rect_of(&mut vcx, LAYERS_FOOTER_SELECTOR);
        let (_ix, inset_y, _iw, inset_h) = rect_of(&mut vcx, LAYERS_INSET_SELECTOR);
        assert!(
            footer_y >= inset_y + inset_h,
            "the footer stays under the inset"
        );

        // The first patch hands the inset to the list: the copy and
        // tip leave while the footer stays (one card, both states).
        let patch = model.update(cx, |model, cx| {
            model.add_inpaint_patch(image, [0.0, 0.0, 10.0, 10.0], cx)
        });
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(row_drawn(&mut vcx, patch));
        assert!(vcx.debug_bounds(LAYERS_EMPTY_SELECTOR).is_none());
        assert!(vcx.debug_bounds(LAYERS_EMPTY_TIP_SELECTOR).is_none());
        assert_eq!(
            painted_fill(&mut vcx, LAYERS_INSET_SELECTOR),
            layer_inner_bg().into(),
            "the list keeps the same inset surface"
        );
        assert!(vcx.debug_bounds(LAYERS_FOOTER_SELECTOR).is_some());
    }

    /// Acceptance: 1,000 patches stay virtualized - only the
    /// visible range draws - and scroll_to_patch reaches a
    /// never-rendered row through the size table.
    #[gpui_kit::test]
    fn thousand_rows_virtualize_and_scroll(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let mut ids = Vec::new();
        for i in 0..1000 {
            let y = i as f32 * 10.0;
            ids.push(model.update(cx, |model, cx| {
                model.add_inpaint_patch(image, [0.0, y, 10.0, 10.0], cx)
            }));
        }
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        let count = panel.update(cx, |panel, _cx| panel.row_count());
        assert_eq!(count, 1000);
        assert!(row_drawn(&mut vcx, ids[0]), "first row drawn");
        assert!(
            !row_drawn(&mut vcx, ids[999]),
            "last row not drawn before scrolling (virtualized)"
        );

        panel.update(cx, |panel, _cx| panel.scroll_to_patch(ids[999]));
        for _ in 0..4 {
            draw(&mut vcx);
        }
        assert!(
            row_drawn(&mut vcx, ids[999]),
            "last row drawn after scroll_to_patch"
        );
    }
}
