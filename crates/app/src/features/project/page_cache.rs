//! PageCache entity for the GPUI editor (issue #135/P5-01,
//! plan sections 4.2, 6 and 7.3): the retained,
//! ImageId-keyed cache of decoded page tiers the viewer
//! paints from. This upgrades the basic #132 seam into the
//! tiered entity: PageEntry carries thumb/full tiers plus
//! inpaint layers per page, a DecodeScheduler (see
//! decode_scheduler.rs) owns settle windows/preload over
//! the pure page-decode Scheduler policy, decodes run on
//! background_spawn from this entity's own task handles,
//! and a generation counter plus per-entry source revision
//! reject every stale result. Painting a viewer from these
//! entries is #136; this file owns cache state and decode
//! scheduling only.
//!
//! Identity contract: entries are keyed by stable ImageId,
//! never by position. sync() is the reconciliation point
//! with the model: entries follow the model's image order
//! while each surviving entry keeps its tiers and inpaint
//! layers by id, so a reorder or a delete of another page
//! never loses or misassigns a page's pixels (the legacy
//! Vec<LoadedImage> positional coupling). Decodes apply by
//! id under a job snapshot (path + revision taken at plan
//! time), so a result that lands after its page moved slots
//! still paints its own page, and a result for a superseded
//! source path lands nowhere.
//!
//! Tier/scheduling contract: thumbs are retained for every
//! page (the page-decode contract: a whole chapter costs
//! THUMB_DECODE_EDGE squared x 4 bytes per page) and are
//! planned up front. Full tiers are planned only for the
//! settled visible window plus DECODE_PRELOAD padding, in
//! the pure Scheduler's decode priority order (visible
//! first, padding outward); a page's full tier is requested
//! only after its thumb landed. Settling a new window
//! evicts full tiers outside the pure keep range.
//!
//! Memory contract: full tiers are bounded in aggregate by
//! max_full_bytes. Applying a full tier evicts other fulls
//! farthest from the settled centre first (oldest first
//! when nothing is settled) until the bound holds; a single
//! oversized page is still kept. A bound-evicted page is
//! suppressed from replanning until the settled window
//! changes, so the decode loop terminates instead of
//! re-decoding evicted pages forever. Inpaint layers ride
//! along per entry (same identity lifetime as the tiers);
//! they are not counted against the full-tier bound - the
//! inpaint feature that produces them owns their policy.
//!
//! Cancellation/staleness contract: begin_generation mints
//! the generation decodes apply under; sync changes,
//! cancellation, and loop restarts mint fresh generations,
//! orphaning in-flight results. The decode loop re-reads
//! (generation, job) from the cache before every job, so a
//! superseded in-flight result is dropped and the loop
//! replans under the new generation instead of applying
//! stale pixels. Dropping the task handles (cancel_decode)
//! cancels the settle timer and the loop; a background
//! worker already running one decode may finish, but its
//! result is rejected on arrival.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use easyscanlate_model::{ImageId, ImageMeta, Quad};
use easyscanlate_page_decode::{
    DecodedPage, MAX_DECODE_EDGE, SETTLE_DEBOUNCE, THUMB_DECODE_EDGE, decode_page,
};
use gpui_kit::{AppContext as _, Context, RenderImage, Task};

use super::decode_scheduler::DecodeScheduler;

/// Default aggregate bound for retained full tiers: 64 MiB,
/// roughly a handful of full-resolution pages. Thumbs are
/// not counted against it (see the module memory contract).
pub const DEFAULT_MAX_FULL_BYTES: u64 = 64 * 1024 * 1024;

/// One planned decode of a single tier of a single page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeTier {
    /// Low-resolution retained tier (THUMB_DECODE_EDGE).
    Thumb,
    /// Display-resolution tier (MAX_DECODE_EDGE), decoded
    /// only after the page's thumb succeeded.
    Full,
}

/// A single page's planned decode: which tier of which page,
/// from which source path, at which source revision.
/// Produced by PageCache::decode_plan in execution order;
/// apply_decode rejects a job whose path or revision no
/// longer matches the entry it would land on.
#[derive(Debug, Clone)]
pub struct DecodeJob {
    /// Stable identity of the page being decoded.
    pub image_id: ImageId,
    /// Which tier to decode.
    pub tier: DecodeTier,
    /// Source image path (snapshot taken at plan time).
    pub path: PathBuf,
    /// Entry source revision at plan time (bumped whenever
    /// the source path changes under the same ImageId).
    pub revision: u64,
}

/// One inpaint result layered over a page: the GPUI analogue
/// of the legacy ui::InpaintLayer (bounds + optional quad +
/// reconstructed pixels), with an Arc<RenderImage> handle in
/// place of the Iced image Handle. Layers are produced by
/// the inpaint feature (Phase 6 runs) and retained here per
/// page, keyed by the page's ImageId like the tiers.
#[derive(Debug, Clone)]
pub struct PageInpaintLayer {
    /// The covered range [x, y, w, h] in image pixels.
    bounds: [f32; 4],
    /// The actual quad in image pixels, when known.
    quad: Option<Quad>,
    /// The reconstructed patch pixels.
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

impl PageInpaintLayer {
    pub fn new(
        bounds: [f32; 4],
        quad: Option<Quad>,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            bounds,
            quad,
            image,
            width,
            height,
        }
    }

    /// The covered range [x, y, w, h] in image pixels.
    pub fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    /// The actual quad in image pixels, when known.
    pub fn quad(&self) -> Option<&Quad> {
        self.quad.as_ref()
    }

    /// The reconstructed patch pixels.
    pub fn image(&self) -> &Arc<RenderImage> {
        &self.image
    }

    /// Patch width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Patch height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Copy the patch pixels out as RGBA bytes (the GPU frame
    /// stores BGRA; persistence payloads are RGBA).
    pub fn to_rgba(&self) -> Option<Vec<u8>> {
        self.image.as_bytes(0).map(crate::bgra::bgra_to_rgba)
    }

    /// Build a layer from owned RGBA pixels (the autosave
    /// recovery seam); the one channel swap into GPUI's BGRA
    /// frame format happens here, like the run commit path.
    pub fn from_rgba(
        bounds: [f32; 4],
        quad: Option<Quad>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let buffer = crate::bgra::image_from_rgba(width, height, rgba)
            .unwrap_or_else(|| image::RgbaImage::new(width.max(1), height.max(1)));
        Self::new(
            bounds,
            quad,
            Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
            width,
            height,
        )
    }
}

/// One retained inpaint layer copied out of the cache as owned
/// RGBA pixels, ready for the save/autosave payload. Fields are
/// private like `PageInpaintLayer`; readers name the stable
/// ImageId and the patch association explicitly.
#[derive(Debug, Clone, PartialEq)]
pub struct InpaintLayerPixels {
    image_id: ImageId,
    bounds: [f32; 4],
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl InpaintLayerPixels {
    /// The page this layer belongs to (stable ImageId).
    pub fn image_id(&self) -> ImageId {
        self.image_id
    }

    /// The covered range [x, y, w, h] in image pixels.
    pub fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    /// Patch width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Patch height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Patch pixels as RGBA bytes (width * height * 4).
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// One cached page: stable identity and source geometry from
/// the model, plus its decoded tiers and inpaint layers.
/// The best available tier for drawing is the full tier when
/// ready, otherwise the thumb (mirrors PageDecode::image in
/// page-decode).
pub struct PageEntry {
    image_id: ImageId,
    path: PathBuf,
    width: f32,
    height: f32,
    /// Source revision: minted when the entry is created and
    /// bumped when its source path changes. Decode jobs
    /// snapshot it; applies must match it exactly.
    revision: u64,
    thumb: Option<Arc<RenderImage>>,
    thumb_failed: bool,
    thumb_bytes: u64,
    full: Option<Arc<RenderImage>>,
    full_failed: bool,
    full_bytes: u64,
    /// Application order of the full tier (0 when absent);
    /// the tie-break (after settled-centre distance) for
    /// bound eviction.
    full_seq: u64,
    /// This full tier was dropped by the aggregate bound (not
    /// by a window change): suppressed from replanning until
    /// the settled window changes. See the memory contract.
    bound_evicted: bool,
    /// Inpaint layers over this page, oldest first.
    inpaint_layers: Vec<PageInpaintLayer>,
}

impl PageEntry {
    fn new(meta: &ImageMeta, revision: u64) -> Self {
        Self {
            image_id: meta.id,
            path: PathBuf::from(&meta.path),
            width: meta.width,
            height: meta.height,
            revision,
            thumb: None,
            thumb_failed: false,
            thumb_bytes: 0,
            full: None,
            full_failed: false,
            full_bytes: 0,
            full_seq: 0,
            bound_evicted: false,
            inpaint_layers: Vec::new(),
        }
    }

    /// Forget decoded tiers and inpaint layers (the source
    /// path changed, so retained pixels no longer describe
    /// this entry) and adopt the new source revision.
    fn reset_decode(&mut self, revision: u64) {
        self.revision = revision;
        self.thumb = None;
        self.thumb_failed = false;
        self.thumb_bytes = 0;
        self.full = None;
        self.full_failed = false;
        self.full_bytes = 0;
        self.full_seq = 0;
        self.bound_evicted = false;
        self.inpaint_layers.clear();
    }

    /// Stable identity of this page.
    pub fn image_id(&self) -> ImageId {
        self.image_id
    }

    /// Source image path the decodes read from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Page width in model (source image) coordinates.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Page height in model (source image) coordinates.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Source revision of this entry (see the field docs).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Decoded thumb tier, when ready.
    pub fn thumb(&self) -> Option<&Arc<RenderImage>> {
        self.thumb.as_ref()
    }

    /// Decoded full tier, when ready.
    pub fn full(&self) -> Option<&Arc<RenderImage>> {
        self.full.as_ref()
    }

    /// Whether the thumb decode failed. A failed thumb also
    /// blocks the full tier (legacy parity: the page is
    /// broken, no full decode is requested for it).
    pub fn thumb_failed(&self) -> bool {
        self.thumb_failed
    }

    /// Whether the full decode failed.
    pub fn full_failed(&self) -> bool {
        self.full_failed
    }

    /// Bytes held by the thumb tier (0 when absent/failed).
    pub fn thumb_bytes(&self) -> u64 {
        self.thumb_bytes
    }

    /// Bytes held by the full tier (0 when absent/failed).
    pub fn full_bytes(&self) -> u64 {
        self.full_bytes
    }

    /// Inpaint layers retained over this page.
    pub fn inpaint_layers(&self) -> &[PageInpaintLayer] {
        &self.inpaint_layers
    }

    /// The best tier currently available for drawing: full
    /// when ready, otherwise the thumb.
    pub fn image(&self) -> Option<&Arc<RenderImage>> {
        self.full().or_else(|| self.thumb())
    }
}

/// Retained decoded pages, keyed by ImageId, plus the tiered
/// decode scheduler state. PageCache is a data-only GPUI
/// entity (no Render): consumers create it with cx.new,
/// drive it through sync / set_visible_range / ensure_decoded
/// / cancel_decode, and read entries with read. The decode
/// loop and settle timer run as this entity's own Task
/// handles, so dropping the last strong handle cancels all
/// decode work with the entity.
pub struct PageCache {
    entries: Vec<PageEntry>,
    max_full_bytes: u64,
    generation: u64,
    full_clock: u64,
    revision_clock: u64,
    scheduler: DecodeScheduler,
    /// The running decode loop; replacing or dropping it
    /// cancels the loop (the entity also mints a generation
    /// so late background results are rejected).
    decode_task: Option<Task<()>>,
    /// Loop identity of decode_task, so a finishing loop
    /// clears only its own handle.
    active_loop: u64,
    loop_clock: u64,
    /// The running settle-debounce timer, when a settle is
    /// armed; settle_task_seq is the generation it serves.
    settle_task: Option<Task<()>>,
    settle_task_seq: u64,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PageCache {
    /// An empty cache with the DEFAULT_MAX_FULL_BYTES
    /// full-tier bound.
    pub fn new() -> Self {
        Self::with_max_full_bytes(DEFAULT_MAX_FULL_BYTES)
    }

    /// An empty cache with a custom aggregate full-tier bound.
    pub fn with_max_full_bytes(max_full_bytes: u64) -> Self {
        Self {
            entries: Vec::new(),
            max_full_bytes,
            generation: 0,
            full_clock: 0,
            revision_clock: 0,
            scheduler: DecodeScheduler::new(),
            decode_task: None,
            active_loop: 0,
            loop_clock: 0,
            settle_task: None,
            settle_task_seq: 0,
        }
    }

    /// Entries in display (model) order.
    pub fn entries(&self) -> &[PageEntry] {
        &self.entries
    }

    /// Whether the cache holds no pages.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry for image_id, wherever it currently sits in
    /// display order.
    pub fn get(&self, image_id: ImageId) -> Option<&PageEntry> {
        self.entries.iter().find(|e| e.image_id() == image_id)
    }

    fn get_mut(&mut self, image_id: ImageId) -> Option<&mut PageEntry> {
        self.entries.iter_mut().find(|e| e.image_id() == image_id)
    }

    /// Append one inpaint layer to a page (the Phase 6 run
    /// commit path, issue #152): layers stay oldest-first, the
    /// same order the model's patch list grows in, so per-page
    /// ordinals line up between the two. Notifies once when a
    /// layer landed; a missing page is a silent no-op (the
    /// page was deleted while the run was in flight).
    pub fn append_inpaint_layer(
        &mut self,
        image_id: ImageId,
        layer: PageInpaintLayer,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = self.get_mut(image_id) else {
            return false;
        };
        entry.inpaint_layers.push(layer);
        cx.notify();
        true
    }

    /// Remove the first layer covering exactly bounds (the
    /// repaint-replace path, issue #152: the run commits the
    /// fresh patch, then drops the superseded layer by the
    /// bounds it captured at dispatch). Notifies once when
    /// removed.
    pub fn remove_inpaint_layer_by_bounds(
        &mut self,
        image_id: ImageId,
        bounds: [f32; 4],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = self.get_mut(image_id) else {
            return false;
        };
        let Some(pos) = entry
            .inpaint_layers
            .iter()
            .position(|layer| layer.bounds() == bounds)
        else {
            return false;
        };
        entry.inpaint_layers.remove(pos);
        cx.notify();
        true
    }

    /// Replace one page's retained inpaint layers (the autosave
    /// recovery seam: the recovered project's layers are the
    /// truth, so the cache adopts exactly that set). Notifies
    /// once; a missing page is a no-op like the other layer
    /// operations.
    pub fn set_inpaint_layers(
        &mut self,
        image_id: ImageId,
        layers: Vec<PageInpaintLayer>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = self.get_mut(image_id) else {
            return false;
        };
        entry.inpaint_layers = layers;
        cx.notify();
        true
    }

    /// Snapshot every retained inpaint layer as owned RGBA
    /// pixels, in page order and then per-page commit order
    /// (the order the model's patch list grows in). The copy is
    /// taken on the foreground so the blocking save/autosave
    /// write can move it off-thread.
    pub fn inpaint_pixels(&self) -> Vec<InpaintLayerPixels> {
        let mut out = Vec::new();
        for entry in &self.entries {
            for layer in &entry.inpaint_layers {
                let Some(rgba) = layer.to_rgba() else {
                    continue;
                };
                out.push(InpaintLayerPixels {
                    image_id: entry.image_id,
                    bounds: layer.bounds,
                    width: layer.width,
                    height: layer.height,
                    rgba,
                });
            }
        }
        out
    }

    /// The current decode generation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Mint a fresh decode generation. Every previously
    /// minted generation becomes stale: its late results are
    /// rejected by apply_decode. Returns the new generation.
    pub fn begin_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn mint_revision(&mut self) -> u64 {
        self.revision_clock = self.revision_clock.wrapping_add(1);
        self.revision_clock
    }

    /// The visible page ids of the settled window, when any
    /// settle has landed (identity snapshot, not positions).
    pub fn settled_page_ids(&self) -> Option<&[ImageId]> {
        self.scheduler.settled_ids()
    }

    /// Reconcile the cache with the model's image list:
    /// entries follow the given order, surviving pages keep
    /// their decoded tiers and inpaint layers by ImageId,
    /// deleted pages are dropped, new pages start undecoded,
    /// and a page whose source path changed forgets its
    /// tiers and layers under a fresh source revision.
    /// Returns whether any entry was added, reset, or
    /// deleted (i.e. whether decode-relevant state changed);
    /// a pure reorder returns false but still reorders.
    /// A change also mints a new generation, orphaning any
    /// in-flight decode results for the old membership.
    pub fn sync(&mut self, images: &[ImageMeta]) -> bool {
        let mut old: Vec<Option<PageEntry>> = self.entries.drain(..).map(Some).collect();
        let mut changed = false;
        let mut next: Vec<PageEntry> = Vec::with_capacity(images.len());
        for meta in images {
            let ix = old
                .iter()
                .position(|e| e.as_ref().is_some_and(|e| e.image_id() == meta.id));
            match ix {
                Some(ix) => {
                    let mut entry = old[ix].take().expect("position was just found");
                    entry.width = meta.width;
                    entry.height = meta.height;
                    let path = PathBuf::from(&meta.path);
                    if entry.path() != path.as_path() {
                        entry.path = path;
                        let revision = self.mint_revision();
                        entry.reset_decode(revision);
                        changed = true;
                    }
                    next.push(entry);
                }
                None => {
                    let revision = self.mint_revision();
                    next.push(PageEntry::new(meta, revision));
                    changed = true;
                }
            }
        }
        // Entries left in old belong to deleted pages.
        changed |= old.iter().any(Option::is_some);
        self.entries = next;
        if changed {
            self.begin_generation();
        }
        changed
    }

    /// Bytes held by all thumb tiers.
    pub fn thumb_bytes(&self) -> u64 {
        self.entries.iter().map(PageEntry::thumb_bytes).sum()
    }

    /// Bytes held by all full tiers (the bounded quantity).
    pub fn full_bytes(&self) -> u64 {
        self.entries.iter().map(PageEntry::full_bytes).sum()
    }

    /// Total decoded tier bytes retained (thumbs + fulls;
    /// inpaint layers are not counted, see the module docs).
    pub fn total_bytes(&self) -> u64 {
        self.thumb_bytes() + self.full_bytes()
    }

    /// The ids whose thumbs and fulls take planning priority:
    /// the settled window while one stands, otherwise the
    /// pending window being scrolled to.
    fn priority_ids(&self) -> Option<&[ImageId]> {
        self.scheduler
            .settled_ids()
            .or_else(|| self.scheduler.pending_ids())
    }

    /// Current positions of the given ids, skipping ids the
    /// cache no longer holds (deleted since the snapshot).
    fn positions_of(&self, ids: &[ImageId]) -> Vec<usize> {
        ids.iter()
            .filter_map(|id| self.entries.iter().position(|e| e.image_id() == *id))
            .collect()
    }

    /// Positions backed with full decodes: the priority
    /// window's pages plus preload padding around each
    /// (union of the pure full windows, so a settled set
    /// scattered by a reorder keeps exactly its neighbourhoods).
    fn priority_positions(&self) -> BTreeSet<usize> {
        let mut set = BTreeSet::new();
        if let Some(ids) = self.priority_ids() {
            let ids = ids.to_vec();
            for pos in self.positions_of(&ids) {
                set.extend(DecodeScheduler::full_window(
                    self.entries.len(),
                    &(pos..pos + 1),
                ));
            }
        }
        set
    }

    /// Centre (as a fractional position) of the priority
    /// window, for decode priority and eviction distance.
    fn visible_centre(&self) -> Option<f64> {
        let positions = self.priority_positions();
        let first = positions.first()?;
        let last = positions.last()?;
        Some((*first + *last + 1) as f64 / 2.0)
    }

    /// The planned decodes in execution order: thumbs for the
    /// priority window first (pure decode order: visible
    /// centre outward), then full tiers for window pages
    /// whose thumb is ready, then thumbs for every remaining
    /// page in page order. Full tiers are planned only inside
    /// the priority window, never for bound-evicted pages
    /// (see the memory contract), and a page whose thumb
    /// failed never gets a full job. The decode loop takes
    /// one job at a time and replans after each apply, so a
    /// full tier is only ever requested after its thumb
    /// landed.
    pub fn decode_plan(&self) -> Vec<DecodeJob> {
        let len = self.entries.len();
        let priority = self.priority_positions();
        let ordered: Vec<usize> = match (priority.first(), priority.last()) {
            (Some(first), Some(last)) => DecodeScheduler::decode_order(len, &(*first..*last + 1))
                .into_iter()
                .filter(|pos| priority.contains(pos))
                .collect(),
            _ => Vec::new(),
        };
        let job = |entries: &[PageEntry], pos: usize, tier: DecodeTier| DecodeJob {
            image_id: entries[pos].image_id(),
            tier,
            path: entries[pos].path().to_path_buf(),
            revision: entries[pos].revision(),
        };
        let mut plan = Vec::new();
        let mut planned_thumbs = BTreeSet::new();
        for &pos in &ordered {
            let entry = &self.entries[pos];
            if entry.thumb().is_none() && !entry.thumb_failed() {
                planned_thumbs.insert(pos);
                plan.push(job(&self.entries, pos, DecodeTier::Thumb));
            }
        }
        for &pos in &ordered {
            let entry = &self.entries[pos];
            if entry.thumb().is_some()
                && !entry.thumb_failed()
                && entry.full().is_none()
                && !entry.full_failed()
                && !entry.bound_evicted
            {
                plan.push(job(&self.entries, pos, DecodeTier::Full));
            }
        }
        for (pos, entry) in self.entries.iter().enumerate() {
            if !planned_thumbs.contains(&pos) && entry.thumb().is_none() && !entry.thumb_failed() {
                plan.push(job(&self.entries, pos, DecodeTier::Thumb));
            }
        }
        plan
    }

    /// The next (generation, job) pair for the decode loop:
    /// the head of the current plan under the current
    /// generation, read atomically so a loop iteration never
    /// acts on a superseded generation.
    fn next_decode_job(&self) -> Option<(u64, DecodeJob)> {
        self.decode_plan()
            .into_iter()
            .next()
            .map(|job| (self.generation, job))
    }

    /// Apply one finished decode job. page is None for a
    /// failed decode. Returns false (no change) for a stale
    /// generation, an unknown or deleted page, a job whose
    /// path/revision no longer matches the entry (the source
    /// changed under it), or a full tier whose thumb is not
    /// ready. Applying a full tier enforces the aggregate
    /// bound (see the module memory contract).
    pub fn apply_decode(
        &mut self,
        generation: u64,
        job: &DecodeJob,
        page: Option<DecodedPage>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let thumb_ready = match self.get(job.image_id) {
            Some(entry) => {
                if entry.path() != job.path.as_path() || entry.revision() != job.revision {
                    return false;
                }
                entry.thumb().is_some() && !entry.thumb_failed()
            }
            None => return false,
        };
        if job.tier == DecodeTier::Full && !thumb_ready {
            return false;
        }
        // Mint the eviction order before borrowing the entry
        // mutably; failed applies simply leave a gap.
        self.full_clock = self.full_clock.wrapping_add(1);
        let seq = self.full_clock;
        let entry = self.get_mut(job.image_id).expect("entry was just found");
        match page.and_then(|page| {
            let bytes = decoded_bytes(&page);
            to_render_image(page).map(|image| (image, bytes))
        }) {
            Some((image, bytes)) => match job.tier {
                DecodeTier::Thumb => {
                    entry.thumb = Some(image);
                    entry.thumb_failed = false;
                    entry.thumb_bytes = bytes;
                }
                DecodeTier::Full => {
                    entry.full = Some(image);
                    entry.full_failed = false;
                    entry.full_bytes = bytes;
                    entry.full_seq = seq;
                    entry.bound_evicted = false;
                }
            },
            None => match job.tier {
                DecodeTier::Thumb => {
                    entry.thumb = None;
                    entry.thumb_failed = true;
                    entry.thumb_bytes = 0;
                }
                DecodeTier::Full => {
                    entry.full = None;
                    entry.full_failed = true;
                    entry.full_bytes = 0;
                    entry.full_seq = 0;
                }
            },
        }
        if job.tier == DecodeTier::Full {
            self.evict_fulls_over_bound(job.image_id);
        }
        true
    }

    /// Evict full tiers (never `keep`; theirs fall back to
    /// thumbs) while the aggregate full bytes exceed the
    /// bound: farthest from the priority window centre
    /// first, oldest applied first on ties (and for every
    /// page when no window is settled yet). Bound victims
    /// are marked bound_evicted so the plan does not
    /// immediately re-decode them.
    fn evict_fulls_over_bound(&mut self, keep: ImageId) {
        while self.full_bytes() > self.max_full_bytes {
            let centre = self.visible_centre();
            let victim = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.image_id() != keep && e.full().is_some())
                .max_by_key(|(pos, e)| {
                    let distance = centre
                        .map(|c| ((*pos as f64 - c).abs() * 1000.0) as u64)
                        .unwrap_or(0);
                    (distance, std::cmp::Reverse(e.full_seq))
                })
                .map(|(_, e)| e.image_id());
            let Some(victim_id) = victim else {
                break;
            };
            let entry = self.get_mut(victim_id).expect("victim was just found");
            entry.full = None;
            entry.full_bytes = 0;
            entry.full_seq = 0;
            entry.bound_evicted = true;
        }
    }

    /// Evict every full tier outside the settled keep range
    /// (window plus preload plus margin, by current position
    /// of each settled page). Thumbs are never evicted.
    /// Returns how many full tiers were dropped.
    fn evict_fulls_outside_keep_range(&mut self) -> usize {
        let Some(settled) = self.scheduler.settled_ids().map(|s| s.to_vec()) else {
            return 0;
        };
        let len = self.entries.len();
        let mut keep = BTreeSet::new();
        for pos in self.positions_of(&settled) {
            keep.extend(DecodeScheduler::keep_range(len, &(pos..pos + 1)));
        }
        let mut evicted = 0;
        for (pos, entry) in self.entries.iter_mut().enumerate() {
            if entry.full.is_some() && !keep.contains(&pos) {
                entry.full = None;
                entry.full_bytes = 0;
                entry.full_seq = 0;
                evicted += 1;
            }
        }
        evicted
    }

    /// Record a new visible range (positions in current
    /// display order) with the scheduler and return the
    /// settle generation to present after SETTLE_DEBOUNCE of
    /// quiet, or None when this exact window is already
    /// settled and nothing is pending. The range is clamped
    /// to the entry list and translated to an ImageId
    /// snapshot immediately, so later reorders cannot
    /// retarget it.
    pub fn note_visible_range(&mut self, range: Range<usize>) -> Option<u64> {
        let len = self.entries.len();
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        let ids: Vec<ImageId> = self.entries[start..end]
            .iter()
            .map(PageEntry::image_id)
            .collect();
        if self.scheduler.settled_ids() == Some(ids.as_slice())
            && self.scheduler.pending_ids().is_none()
        {
            return None;
        }
        if self.scheduler.pending_ids() == Some(ids.as_slice())
            && let Some(seq) = self.scheduler.pending_seq()
        {
            // The same window is already timing its settle;
            // keep the running debounce instead of restarting
            // it on every re-report.
            return Some(seq);
        }
        Some(self.scheduler.schedule(start..end, &ids))
    }

    /// The settle half of the scheduler flow, without a
    /// timer: presents `seq` after the debounce quiet period.
    /// A stale seq (superseded scroll, cancelled settle) is a
    /// no-op returning false. On promotion, a changed settled
    /// window clears bound-eviction suppression and evicts
    /// full tiers outside the new keep range.
    pub fn accept_elapsed(&mut self, seq: u64) -> bool {
        if !self.scheduler.accept_elapsed(seq) {
            return false;
        }
        let previous = self.scheduler.settled_ids().map(|s| s.to_vec());
        if !self.scheduler.settle() {
            return false;
        }
        if self.scheduler.settled_ids().map(|s| s.to_vec()) != previous {
            for entry in &mut self.entries {
                entry.bound_evicted = false;
            }
        }
        self.evict_fulls_outside_keep_range();
        true
    }

    /// Report the consumer's visible range (scroll position
    /// in current display order; the static page list passes
    /// the whole list, the Phase 5 viewer its real range):
    /// arms the settle debounce when the window changed and
    /// starts or keeps the decode loop, which plans the new
    /// window's thumbs immediately and its fulls once the
    /// settle lands.
    pub fn set_visible_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        if let Some(seq) = self.note_visible_range(range)
            && self.settle_task_seq != seq
        {
            self.spawn_settle_timer(seq, cx);
        }
        self.ensure_decoded(cx);
    }

    /// Spawn the settle debounce timer for `seq`: after
    /// SETTLE_DEBOUNCE of quiet it presents the generation
    /// (superseded timers are dropped with their Task handle
    /// here, and would no-op in accept_elapsed anyway).
    fn spawn_settle_timer(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.settle_task_seq = seq;
        self.settle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE_DEBOUNCE).await;
            let _ = this.update(cx, |cache, cx| cache.on_settle_elapsed(seq, cx));
        }));
    }

    /// Settle-timer completion: promote the pending window
    /// when its generation is still current, then make sure
    /// the decode loop is running so the window's full tiers
    /// get planned.
    fn on_settle_elapsed(&mut self, seq: u64, cx: &mut Context<Self>) {
        if self.accept_elapsed(seq) {
            cx.notify();
        }
        self.ensure_decoded(cx);
    }

    /// Start the decode loop when it is not already running.
    /// The loop takes one planned job at a time, decodes it
    /// on background_spawn, applies it back on the foreground
    /// thread under the generation read with the job, and
    /// replans - so thumbs land before fulls and a result
    /// superseded mid-flight is dropped while the loop
    /// continues under the new generation. A running loop
    /// picks up sync/settle changes by itself; this only
    /// (re)starts it.
    pub fn ensure_decoded(&mut self, cx: &mut Context<Self>) {
        if self.decode_task.is_some() || self.decode_plan().is_empty() {
            return;
        }
        self.loop_clock = self.loop_clock.wrapping_add(1);
        let loop_id = self.loop_clock;
        self.active_loop = loop_id;
        self.decode_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = match this.update(cx, |cache, _cx| cache.next_decode_job()) {
                    Ok(next) => next,
                    Err(_) => break,
                };
                let Some((generation, job)) = next else {
                    break;
                };
                let tier = job.tier;
                let path = job.path.clone();
                let decoded = cx
                    .background_spawn(async move {
                        match tier {
                            DecodeTier::Thumb => decode_thumb(&path),
                            DecodeTier::Full => decode_full(&path),
                        }
                    })
                    .await;
                let outcome = this.update(cx, |cache, cx| {
                    let applied = cache.apply_decode(generation, &job, decoded);
                    if applied {
                        cx.notify();
                    }
                    (applied, cache.generation())
                });
                match outcome {
                    Ok((true, _)) => continue,
                    // Superseded while decoding: drop the stale
                    // result and replan under the new generation
                    // instead of dying with the old loop.
                    Ok((false, current)) if current != generation => continue,
                    _ => break,
                }
            }
            let _ = this.update(cx, |cache, _cx| {
                if cache.active_loop == loop_id {
                    cache.decode_task = None;
                }
            });
        }));
    }

    /// Orphan in-flight work without touching task handles:
    /// mint a generation and invalidate the pending settle.
    /// The cx-taking cancel_decode below is the entity-level
    /// operation consumers call.
    fn orphan_inflight(&mut self) {
        self.begin_generation();
        self.scheduler.invalidate_pending();
    }

    /// Cancel the settle timer and the decode loop and orphan
    /// their generations: in-flight results are rejected on
    /// arrival and the pages keep their current tiers (or
    /// placeholders). The settled window survives, so a later
    /// ensure_decoded / set_visible_range resumes decoding
    /// the same neighbourhood.
    pub fn cancel_decode(&mut self, cx: &mut Context<Self>) {
        self.decode_task = None;
        self.settle_task = None;
        self.settle_task_seq = 0;
        self.orphan_inflight();
        cx.notify();
    }
}

/// RGBA bytes held by one decoded page (width * height * 4).
fn decoded_bytes(page: &DecodedPage) -> u64 {
    u64::from(page.width()) * u64::from(page.height()) * 4
}

/// Convert a decoded page into a GPU-ready render image
/// (ownership transfer of the RGBA buffer; the one channel swap into
/// GPUI's BGRA frame format happens in `bgra::image_from_rgba`).
fn to_render_image(page: DecodedPage) -> Option<Arc<RenderImage>> {
    let buffer = crate::bgra::image_from_rgba(page.width(), page.height(), page.into_rgba())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// Decode the retained thumb tier of path (blocking; call on
/// the background executor). None on any failure.
pub fn decode_thumb(path: &Path) -> Option<DecodedPage> {
    decode_page(path, THUMB_DECODE_EDGE).ok()
}

/// Decode the full tier of path (blocking; call on the
/// background executor). None on any failure.
pub fn decode_full(path: &Path) -> Option<DecodedPage> {
    decode_page(path, MAX_DECODE_EDGE).ok()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::*;

    fn meta(id: u64, path: &str) -> ImageMeta {
        ImageMeta {
            id: ImageId(id),
            path: path.to_string(),
            width: 100.0,
            height: 140.0,
        }
    }

    fn decoded(width: u32, height: u32) -> DecodedPage {
        DecodedPage::from_rgba(width, height, vec![7; (width * height * 4) as usize]).unwrap()
    }

    fn ids(cache: &PageCache) -> Vec<u64> {
        cache.entries().iter().map(|e| e.image_id().0).collect()
    }

    /// The job the plan would issue for this page/tier right
    /// now (path + revision snapshot from the live entry).
    fn job_for(cache: &PageCache, id: u64, tier: DecodeTier) -> DecodeJob {
        let entry = cache.get(ImageId(id)).expect("page exists");
        DecodeJob {
            image_id: ImageId(id),
            tier,
            path: entry.path().to_path_buf(),
            revision: entry.revision(),
        }
    }

    /// Apply a decode of tier for page id under the cache's
    /// current generation, building the job from live state.
    fn apply(cache: &mut PageCache, id: u64, tier: DecodeTier, page: Option<DecodedPage>) -> bool {
        let generation = cache.generation();
        let job = job_for(cache, id, tier);
        cache.apply_decode(generation, &job, page)
    }

    fn plan_ids(cache: &PageCache) -> Vec<(u64, DecodeTier)> {
        cache
            .decode_plan()
            .iter()
            .map(|job| (job.image_id.0, job.tier))
            .collect()
    }

    /// Note range as the visible window and settle it
    /// immediately (the pure stand-in for the debounce timer).
    fn settle_range(cache: &mut PageCache, range: Range<usize>) -> bool {
        match cache.note_visible_range(range) {
            Some(seq) => cache.accept_elapsed(seq),
            None => true,
        }
    }

    fn layer() -> PageInpaintLayer {
        let page = decoded(3, 2);
        let image = to_render_image(page).expect("layer pixels convert");
        PageInpaintLayer::new([1.0, 2.0, 3.0, 4.0], None, image, 3, 2)
    }

    /// The save snapshot crosses the BGRA frame boundary back
    /// to RGBA and keeps the page's stable ImageId + bounds.
    #[test]
    fn inpaint_pixels_snapshot_returns_rgba_and_stable_identity() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png")]));
        let rgba = vec![200, 30, 90, 255, 10, 20, 30, 255];
        let bounds = [4.0, 5.0, 2.0, 1.0];
        let layer = PageInpaintLayer::from_rgba(bounds, None, 2, 1, rgba.clone());
        cache
            .get_mut(ImageId(2))
            .expect("page 2 exists")
            .inpaint_layers
            .push(layer);

        let snapshot = cache.inpaint_pixels();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].image_id(), ImageId(2));
        assert_eq!(snapshot[0].bounds(), bounds);
        assert_eq!(snapshot[0].width(), 2);
        assert_eq!(snapshot[0].height(), 1);
        assert_eq!(snapshot[0].rgba(), rgba.as_slice());
    }

    #[test]
    fn sync_preserves_tiers_and_layers_by_id_across_reorder_and_delete() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png"), meta(3, "c.png")]));
        let generation = cache.begin_generation();
        let thumb_job = job_for(&cache, 1, DecodeTier::Thumb);
        assert!(cache.apply_decode(generation, &thumb_job, Some(decoded(4, 6))));
        cache
            .get_mut(ImageId(1))
            .expect("page 1 exists")
            .inpaint_layers
            .push(layer());
        let thumb_ptr = Arc::as_ptr(cache.get(ImageId(1)).unwrap().thumb().unwrap());
        let revision = cache.get(ImageId(1)).unwrap().revision();

        // Pure reorder: order follows the model, tiers and
        // layers follow the id, the source revision is
        // untouched, and no decode-relevant change is reported.
        assert!(!cache.sync(&[meta(3, "c.png"), meta(1, "a.png"), meta(2, "b.png")]));
        assert_eq!(ids(&cache), vec![3, 1, 2]);
        let entry = cache.get(ImageId(1)).unwrap();
        assert_eq!(Arc::as_ptr(entry.thumb().unwrap()), thumb_ptr);
        assert_eq!(entry.revision(), revision);
        assert_eq!(entry.inpaint_layers().len(), 1);
        assert_eq!(entry.inpaint_layers()[0].bounds(), [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(entry.inpaint_layers()[0].width(), 3);
        assert_eq!(entry.inpaint_layers()[0].height(), 2);
        assert!(entry.inpaint_layers()[0].quad().is_none());
        let _ = entry.inpaint_layers()[0].image();

        // Delete of another page leaves the survivors intact.
        assert!(cache.sync(&[meta(3, "c.png"), meta(1, "a.png")]));
        assert_eq!(ids(&cache), vec![3, 1]);
        assert!(cache.get(ImageId(2)).is_none());
        assert_eq!(
            Arc::as_ptr(cache.get(ImageId(1)).unwrap().thumb().unwrap()),
            thumb_ptr
        );
        assert_eq!(cache.get(ImageId(1)).unwrap().inpaint_layers().len(), 1);

        // A newly appearing page starts undecoded, in place.
        assert!(cache.sync(&[meta(3, "c.png"), meta(4, "d.png"), meta(1, "a.png")]));
        assert_eq!(ids(&cache), vec![3, 4, 1]);
        let added = cache.get(ImageId(4)).unwrap();
        assert!(added.thumb().is_none() && !added.thumb_failed());
        assert!(added.inpaint_layers().is_empty());
    }

    #[test]
    fn sync_resets_tiers_and_layers_when_the_source_path_changes() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));
        assert!(apply(&mut cache, 1, DecodeTier::Thumb, Some(decoded(4, 6))));
        cache
            .get_mut(ImageId(1))
            .expect("page 1 exists")
            .inpaint_layers
            .push(layer());
        let stale_job = job_for(&cache, 1, DecodeTier::Thumb);
        let stale_generation = cache.generation();

        assert!(cache.sync(&[meta(1, "moved.png")]));
        let entry = cache.get(ImageId(1)).unwrap();
        assert_eq!(entry.path(), Path::new("moved.png"));
        assert!(entry.thumb().is_none() && !entry.thumb_failed());
        assert!(entry.inpaint_layers().is_empty());
        assert_ne!(entry.revision(), stale_job.revision);

        // The pre-move job is rejected under its own (now
        // superseded) generation, and under the current
        // generation too (path/revision mismatch): pixels
        // decoded from the old source never land on the new one.
        assert!(!cache.apply_decode(stale_generation, &stale_job, Some(decoded(4, 6))));
        let current = cache.generation();
        assert!(!cache.apply_decode(current, &stale_job, Some(decoded(4, 6))));
        assert!(cache.get(ImageId(1)).unwrap().thumb().is_none());
    }

    #[test]
    fn decode_plan_prioritises_the_settled_window_then_remaining_thumbs() {
        // 10 pages, settled visible range 4..6 (positions):
        // priority window is positions 2..8 (preload 2 each
        // side), decode order centre-out is 5,4,6,3,7,2.
        let images: Vec<ImageMeta> = (1..=10).map(|id| meta(id, &format!("p{id}.png"))).collect();
        let mut cache = PageCache::new();
        assert!(cache.sync(&images));
        assert!(settle_range(&mut cache, 4..6));
        assert_eq!(
            plan_ids(&cache),
            vec![
                (6, DecodeTier::Thumb),
                (5, DecodeTier::Thumb),
                (7, DecodeTier::Thumb),
                (4, DecodeTier::Thumb),
                (8, DecodeTier::Thumb),
                (3, DecodeTier::Thumb),
                (1, DecodeTier::Thumb),
                (2, DecodeTier::Thumb),
                (9, DecodeTier::Thumb),
                (10, DecodeTier::Thumb),
            ],
            "window thumbs (centre-out), then the rest in page order; no fulls before thumbs"
        );

        for id in [3, 4, 5, 6, 7, 8] {
            assert!(apply(
                &mut cache,
                id,
                DecodeTier::Thumb,
                Some(decoded(4, 6))
            ));
        }
        assert_eq!(
            plan_ids(&cache),
            vec![
                (6, DecodeTier::Full),
                (5, DecodeTier::Full),
                (7, DecodeTier::Full),
                (4, DecodeTier::Full),
                (8, DecodeTier::Full),
                (3, DecodeTier::Full),
                (1, DecodeTier::Thumb),
                (2, DecodeTier::Thumb),
                (9, DecodeTier::Thumb),
                (10, DecodeTier::Thumb),
            ],
            "window fulls next (same centre-out order), remaining thumbs last"
        );
    }

    #[test]
    fn decode_plan_without_a_settled_window_decodes_only_thumbs() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png")]));
        assert_eq!(
            plan_ids(&cache),
            vec![(1, DecodeTier::Thumb), (2, DecodeTier::Thumb)],
            "fulls wait for a settled window"
        );
        assert!(apply(&mut cache, 1, DecodeTier::Thumb, Some(decoded(4, 6))));
        assert_eq!(
            plan_ids(&cache),
            vec![(2, DecodeTier::Thumb)],
            "ready thumbs do not unlock fulls without a window"
        );
    }

    #[test]
    fn superseded_settle_never_moves_the_settled_window() {
        let images: Vec<ImageMeta> = (1..=6).map(|id| meta(id, &format!("p{id}.png"))).collect();
        let mut cache = PageCache::new();
        assert!(cache.sync(&images));
        assert!(settle_range(&mut cache, 0..2));
        assert_eq!(
            cache.settled_page_ids(),
            Some([ImageId(1), ImageId(2)].as_slice())
        );

        // Rapid scroll: two ranges noted back to back; the
        // first settle's generation is stale by the time it
        // elapses.
        let stale = cache
            .note_visible_range(2..4)
            .expect("first scroll arms a settle");
        let current = cache
            .note_visible_range(4..6)
            .expect("second scroll supersedes it");
        assert!(!cache.accept_elapsed(stale));
        assert_eq!(
            cache.settled_page_ids(),
            Some([ImageId(1), ImageId(2)].as_slice()),
            "the superseded settle leaves the old window settled"
        );
        assert!(cache.accept_elapsed(current));
        assert_eq!(
            cache.settled_page_ids(),
            Some([ImageId(5), ImageId(6)].as_slice())
        );
    }

    #[test]
    fn a_result_landing_after_a_reorder_applies_to_its_own_page() {
        // Acceptance: rapid scroll/reorder never shows a stale
        // page in the wrong slot. A thumb decoded for page 1
        // lands after page 1 moved from slot 0 to slot 1: it
        // applies to page 1 (by id), not to the slot.
        let mut cache = PageCache::new();
        assert!(cache.sync(&[
            meta(1, "a.png"),
            meta(2, "b.png"),
            meta(3, "c.png"),
            meta(4, "d.png"),
        ]));
        let generation = cache.generation();
        let job_page1 = job_for(&cache, 1, DecodeTier::Thumb);
        let settle = cache
            .note_visible_range(2..3)
            .expect("scrolling to page 3 arms a settle");

        // Reorder while the settle is pending and the decode
        // is in flight: pure reorder, same generation.
        assert!(!cache.sync(&[
            meta(3, "c.png"),
            meta(1, "a.png"),
            meta(2, "b.png"),
            meta(4, "d.png"),
        ]));
        assert!(cache.apply_decode(generation, &job_page1, Some(decoded(4, 6))));
        assert_eq!(
            cache.entries()[0].image_id(),
            ImageId(3),
            "slot 0 now holds page 3"
        );
        assert!(
            cache.entries()[0].thumb().is_none(),
            "page 1's pixels did not land in page 3's slot"
        );
        assert!(
            cache.get(ImageId(1)).unwrap().thumb().is_some(),
            "they landed on page 1 at its new slot"
        );

        // The pending settle snapshotted page 3 by id, so it
        // still settles on page 3 after the reorder.
        assert!(cache.accept_elapsed(settle));
        assert_eq!(cache.settled_page_ids(), Some([ImageId(3)].as_slice()));
    }

    #[test]
    fn stale_generations_and_cancellation_reject_late_results() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));

        let stale = cache.begin_generation();
        let current = cache.begin_generation();
        assert!(current > stale);
        let job = job_for(&cache, 1, DecodeTier::Thumb);
        assert!(
            !cache.apply_decode(stale, &job, Some(decoded(4, 6))),
            "a result from a superseded batch must not land"
        );
        assert!(cache.get(ImageId(1)).unwrap().thumb().is_none());
        assert!(cache.apply_decode(current, &job, Some(decoded(4, 6))));

        cache.orphan_inflight();
        assert_ne!(cache.generation(), current);
        let full_job = job_for(&cache, 1, DecodeTier::Full);
        assert!(
            !cache.apply_decode(current, &full_job, Some(decoded(40, 60))),
            "cancellation orphans the in-flight batch"
        );
        assert!(cache.get(ImageId(1)).unwrap().full().is_none());

        let generation = cache.begin_generation();
        let unknown = DecodeJob {
            image_id: ImageId(99),
            tier: DecodeTier::Thumb,
            path: PathBuf::from("nope.png"),
            revision: 0,
        };
        assert!(!cache.apply_decode(generation, &unknown, Some(decoded(4, 6))));
    }

    #[test]
    fn failed_thumb_blocks_the_full_tier() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png")]));
        assert!(settle_range(&mut cache, 0..2));
        assert!(apply(&mut cache, 1, DecodeTier::Thumb, None));
        let entry = cache.get(ImageId(1)).unwrap();
        assert!(entry.thumb_failed() && entry.image().is_none());

        assert!(
            !apply(&mut cache, 1, DecodeTier::Full, Some(decoded(40, 60))),
            "no full tier is ever applied over a failed thumb"
        );
        assert!(
            plan_ids(&cache).iter().all(|(id, _)| *id != 1),
            "the failed page drops out of planning entirely"
        );
        // And a full arriving before any thumb is rejected too.
        assert!(!apply(
            &mut cache,
            2,
            DecodeTier::Full,
            Some(decoded(40, 60))
        ));
        assert!(cache.get(ImageId(2)).unwrap().full().is_none());
    }

    #[test]
    fn full_tier_prefers_over_thumb_for_drawing() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));
        assert!(apply(&mut cache, 1, DecodeTier::Thumb, Some(decoded(4, 6))));
        let thumb_ptr = Arc::as_ptr(cache.get(ImageId(1)).unwrap().image().unwrap());
        assert!(apply(
            &mut cache,
            1,
            DecodeTier::Full,
            Some(decoded(40, 60))
        ));
        assert_ne!(
            Arc::as_ptr(cache.get(ImageId(1)).unwrap().image().unwrap()),
            thumb_ptr,
            "once the full tier lands it is the tier drawn"
        );
        assert_eq!(cache.get(ImageId(1)).unwrap().full_bytes(), 40 * 60 * 4);
    }

    #[test]
    fn settling_a_new_window_evicts_fulls_outside_the_keep_range() {
        let images: Vec<ImageMeta> = (1..=30).map(|id| meta(id, &format!("p{id}.png"))).collect();
        let mut cache = PageCache::new();
        assert!(cache.sync(&images));
        assert!(settle_range(&mut cache, 0..2));
        assert!(apply(&mut cache, 1, DecodeTier::Thumb, Some(decoded(4, 6))));
        assert!(apply(
            &mut cache,
            1,
            DecodeTier::Full,
            Some(decoded(40, 60))
        ));
        assert!(cache.get(ImageId(1)).unwrap().full().is_some());

        // Jump to the far end: keep range is positions
        // 14..29, so page 1's full tier is evicted on settle
        // (its thumb is retained, as thumbs always are).
        assert!(settle_range(&mut cache, 20..23));
        let entry = cache.get(ImageId(1)).unwrap();
        assert!(
            entry.full().is_none(),
            "far-away full tier evicted by the settle"
        );
        assert!(entry.thumb().is_some(), "thumbs are never evicted");
    }

    #[test]
    fn full_bytes_stay_within_bound_on_a_100_page_fixture() {
        // 100 pages: 16x16 thumbs (1 KiB each, retained) and
        // 200x200 fulls (160_000 bytes each). The 8 MB bound
        // holds exactly 50 fulls; the whole chapter is the
        // settled window, so bound eviction (farthest from
        // the centre first) decides what survives.
        let images: Vec<ImageMeta> = (1..=100)
            .map(|id| meta(id, &format!("pages/{id}.png")))
            .collect();
        let mut cache = PageCache::with_max_full_bytes(8_000_000);
        assert!(cache.sync(&images));
        assert!(settle_range(&mut cache, 0..100));
        for id in 1..=100 {
            assert!(apply(
                &mut cache,
                id,
                DecodeTier::Thumb,
                Some(decoded(16, 16))
            ));
        }
        for id in 1..=100 {
            assert!(apply(
                &mut cache,
                id,
                DecodeTier::Full,
                Some(decoded(200, 200))
            ));
        }

        assert!(
            cache.full_bytes() <= 8_000_000,
            "bound holds: {}",
            cache.full_bytes()
        );
        assert_eq!(cache.thumb_bytes(), 100 * 16 * 16 * 4);
        assert_eq!(
            cache.total_bytes(),
            cache.thumb_bytes() + cache.full_bytes()
        );
        assert_eq!(
            ids(&cache),
            (1..=100).collect::<Vec<u64>>(),
            "order untouched"
        );
        assert!(
            cache.entries().iter().all(|e| e.thumb().is_some()),
            "eviction never drops a thumb"
        );
        let kept = cache
            .entries()
            .iter()
            .filter(|e| e.full().is_some())
            .count();
        assert_eq!(kept, 50, "exactly the bound's worth of fulls survives");
        assert!(
            cache.get(ImageId(51)).unwrap().full().is_some(),
            "the page at the settled centre survives"
        );
        assert!(
            cache.get(ImageId(1)).unwrap().full().is_none(),
            "the farthest page was evicted first"
        );
        // Bound-evicted pages are suppressed: the plan must
        // terminate instead of re-decoding them forever.
        assert!(
            plan_ids(&cache)
                .iter()
                .all(|(_, tier)| *tier != DecodeTier::Full),
            "no evicted full is replanned while the window stands: {:?}",
            plan_ids(&cache)
        );

        // Settling a new window (page 1 visible) lifts the
        // suppression for the pages it covers.
        assert!(settle_range(&mut cache, 0..1));
        assert!(
            plan_ids(&cache).contains(&(1, DecodeTier::Full)),
            "page 1's full is planned again in its own window"
        );
    }

    #[test]
    fn a_single_oversized_full_tier_is_kept_and_evicts_every_other() {
        let mut cache = PageCache::with_max_full_bytes(1_000);
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png")]));
        assert!(settle_range(&mut cache, 0..2));
        for id in [1, 2] {
            assert!(apply(
                &mut cache,
                id,
                DecodeTier::Thumb,
                Some(decoded(4, 6))
            ));
        }
        assert!(apply(
            &mut cache,
            1,
            DecodeTier::Full,
            Some(decoded(10, 10))
        )); // 400 B
        // Page 2's 160_000 B full alone exceeds the bound: it
        // is kept (a page must stay displayable) and page 1's
        // full tier is the one evicted.
        assert!(apply(
            &mut cache,
            2,
            DecodeTier::Full,
            Some(decoded(200, 200))
        ));
        assert!(cache.get(ImageId(2)).unwrap().full().is_some());
        assert!(cache.get(ImageId(1)).unwrap().full().is_none());
        assert_eq!(cache.full_bytes(), 200 * 200 * 4);
    }

    fn write_test_png(tag: &str, width: u32, height: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "easyscanlate-page-cache-test-{}-{tag}.png",
            std::process::id()
        ));
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([200, 30, 90, 255]),
        ))
        .save(&path)
        .unwrap();
        path
    }

    /// Entity wiring: rapid visible-range changes before any
    /// settle elapses settle only the final window - its
    /// pages get full tiers, the first window's far page
    /// keeps only its thumb, and every thumb lands.
    #[gpui_kit::test]
    fn entity_rapid_scroll_settles_only_the_final_window(cx: &mut TestAppContext) {
        let paths: Vec<PathBuf> = (0..6)
            .map(|i| write_test_png(&format!("rapid{i}"), 8, 12))
            .collect();
        let images: Vec<ImageMeta> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| meta((i + 1) as u64, &p.to_string_lossy()))
            .collect();
        let cache_entity = cx.new(|_| PageCache::new());
        cache_entity.update(cx, |cache, cx| {
            assert!(cache.sync(&images));
            cache.set_visible_range(0..2, cx);
            cache.set_visible_range(3..5, cx);
        });
        cx.run_until_parked();
        // Parked alone does not fire timers in GPUI tests:
        // advance the executor clock past the debounce so
        // the settle timer elapses (guide test.md).
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();

        cache_entity.read_with(cx, |cache, _cx| {
            assert_eq!(
                cache.settled_page_ids(),
                Some([ImageId(4), ImageId(5)].as_slice())
            );
            for entry in cache.entries() {
                assert!(
                    entry.thumb().is_some(),
                    "thumb decoded for page {}",
                    entry.image_id().0
                );
            }
            // Final window (positions 3..5) plus preload:
            // fulls for positions 1..6, none for position 0 -
            // the first window never settled.
            for pos in 1..6 {
                assert!(
                    cache.entries()[pos].full().is_some(),
                    "full tier decoded at position {pos}"
                );
            }
            assert!(cache.entries()[0].full().is_none());
            assert!(
                cache.full_bytes() <= DEFAULT_MAX_FULL_BYTES,
                "aggregate bound holds"
            );
        });
    }

    /// Entity cancellation: cancelling between arm and
    /// completion orphans the generation and the settle;
    /// reporting the range again restarts cleanly.
    #[gpui_kit::test]
    fn entity_cancel_orphans_in_flight_work_and_restart_recovers(cx: &mut TestAppContext) {
        let path = write_test_png("cancel", 8, 12);
        let cache_entity = cx.new(|_| PageCache::new());
        cache_entity.update(cx, |cache, cx| {
            assert!(cache.sync(&[meta(1, &path.to_string_lossy())]));
            cache.set_visible_range(0..1, cx);
        });
        let generation_at_arm = cache_entity.read_with(cx, |cache, _cx| cache.generation());

        cache_entity.update(cx, |cache, cx| cache.cancel_decode(cx));
        let generation_after_cancel = cache_entity.read_with(cx, |cache, _cx| cache.generation());
        assert_ne!(generation_after_cancel, generation_at_arm);

        cx.run_until_parked();
        cache_entity.update(cx, |cache, cx| cache.set_visible_range(0..1, cx));
        cx.run_until_parked();

        cache_entity.read_with(cx, |cache, _cx| {
            let entry = &cache.entries()[0];
            assert!(entry.thumb().is_some(), "restart decodes the thumb");
            assert!(
                entry.full().is_some(),
                "restart settles and decodes the full tier"
            );
        });
    }
}
