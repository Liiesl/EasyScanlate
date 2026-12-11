//! Basic PageCache for the GPUI editor (issue #132, plan
//! section 4.2): a retained, ImageId-keyed cache of decoded
//! page tiers feeding the static page list.
//!
//! This is the basic seam only. The tiered decode scheduler,
//! settle windows, preload/eviction policy, and staleness
//! generations of the full cache entity belong to issue #135
//! (P5-01), which turns this plain cache into the PageCache
//! entity the plan describes; the pure policy it consumes
//! already lives in the easyscanlate-page-decode crate
//! (Scheduler, Tier). Nothing here spawns tasks: the owning
//! view (page_list.rs) runs decodes on background_spawn, one
//! planned job at a time, and applies results back through
//! the generation guard below.
//!
//! Identity contract: entries are keyed by stable ImageId,
//! never by position. PageCache::sync is the reconciliation
//! point with the model: it rebuilds the entry order from
//! the model's image list while carrying each surviving
//! entry (and its decoded tiers) over by id, so a reorder or
//! a delete of another page never loses or misassigns a
//! page's pixels (legacy Vec<LoadedImage> positional
//! coupling, plan section 4.2).
//!
//! Memory contract: thumb tiers are retained for every page
//! (the page-decode crate's contract: a whole chapter's
//! thumbs cost THUMB_DECODE_EDGE squared x 4 bytes per
//! page). Full tiers are bounded in aggregate by
//! max_full_bytes: applying a full tier evicts the oldest
//! applied full tiers (they fall back to their thumb) until
//! the bound holds again. A single page whose full tier
//! alone exceeds the bound is still kept - evicting every
//! other page first - because a page must remain
//! displayable at full tier; the bound governs the
//! aggregate across pages. Issue #135 replaces this FIFO
//! bound with the scheduler's settled-window keep policy.
//!
//! Cancellation contract: PageCache::begin_generation mints
//! the generation a decode batch applies under; apply_*
//! rejects results from any other generation. Dropping the
//! owner's decode task plus minting a new generation is
//! cancellation (guide task.md): a worker that finishes late
//! cannot overwrite newer state.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use easyscanlate_model::{ImageId, ImageMeta};
use easyscanlate_page_decode::{DecodedPage, MAX_DECODE_EDGE, THUMB_DECODE_EDGE, decode_page};
use gpui_kit::RenderImage;

/// Default aggregate bound for retained full tiers: 64 MiB,
/// roughly four to five full-resolution pages. Thumbs are not
/// counted against it (see the module memory contract).
pub(crate) const DEFAULT_MAX_FULL_BYTES: u64 = 64 * 1024 * 1024;

/// One planned decode of a single tier of a single page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecodeTier {
    /// Low-resolution retained tier (THUMB_DECODE_EDGE).
    Thumb,
    /// Display-resolution tier (MAX_DECODE_EDGE), decoded
    /// only after the page's thumb succeeded.
    Full,
}

/// A single page's planned decode: which tier of which page,
/// from which source path. Produced by PageCache::decode_plan
/// in execution order.
#[derive(Debug, Clone)]
pub(crate) struct DecodeJob {
    /// Stable identity of the page being decoded.
    pub image_id: ImageId,
    /// Which tier to decode.
    pub tier: DecodeTier,
    /// Source image path (snapshot taken at plan time).
    pub path: PathBuf,
}

/// One cached page: stable identity and source geometry from
/// the model, plus its decoded tiers. The best available
/// tier for drawing is the full tier when ready, otherwise
/// the thumb (mirrors PageDecode::image in page-decode).
pub(crate) struct PageEntry {
    image_id: ImageId,
    path: PathBuf,
    width: f32,
    height: f32,
    thumb: Option<Arc<RenderImage>>,
    thumb_failed: bool,
    thumb_bytes: u64,
    full: Option<Arc<RenderImage>>,
    full_failed: bool,
    full_bytes: u64,
    /// Application order of the full tier (0 when absent);
    /// the FIFO eviction order for the full-tier bound.
    full_seq: u64,
}

impl PageEntry {
    fn new(meta: &ImageMeta) -> Self {
        Self {
            image_id: meta.id,
            path: PathBuf::from(&meta.path),
            width: meta.width,
            height: meta.height,
            thumb: None,
            thumb_failed: false,
            thumb_bytes: 0,
            full: None,
            full_failed: false,
            full_bytes: 0,
            full_seq: 0,
        }
    }

    /// Forget decoded tiers (the source path changed, so the
    /// retained pixels no longer describe this entry).
    fn reset_decode(&mut self) {
        self.thumb = None;
        self.thumb_failed = false;
        self.thumb_bytes = 0;
        self.full = None;
        self.full_failed = false;
        self.full_bytes = 0;
        self.full_seq = 0;
    }

    /// Stable identity of this page.
    pub(crate) fn image_id(&self) -> ImageId {
        self.image_id
    }

    /// Source image path the decodes read from.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Page width in model (source image) coordinates.
    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    /// Page height in model (source image) coordinates.
    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    /// Decoded thumb tier, when ready.
    pub(crate) fn thumb(&self) -> Option<&Arc<RenderImage>> {
        self.thumb.as_ref()
    }

    /// Decoded full tier, when ready.
    pub(crate) fn full(&self) -> Option<&Arc<RenderImage>> {
        self.full.as_ref()
    }

    /// Whether the thumb decode failed. A failed thumb also
    /// blocks the full tier (legacy parity: the page is
    /// broken, no full decode is requested for it).
    pub(crate) fn thumb_failed(&self) -> bool {
        self.thumb_failed
    }

    /// Whether the full decode failed.
    pub(crate) fn full_failed(&self) -> bool {
        self.full_failed
    }

    /// Bytes held by the thumb tier (0 when absent/failed).
    pub(crate) fn thumb_bytes(&self) -> u64 {
        self.thumb_bytes
    }

    /// Bytes held by the full tier (0 when absent/failed).
    pub(crate) fn full_bytes(&self) -> u64 {
        self.full_bytes
    }

    /// The best tier currently available for drawing: full
    /// when ready, otherwise the thumb.
    pub(crate) fn image(&self) -> Option<&Arc<RenderImage>> {
        self.full().or_else(|| self.thumb())
    }
}

/// Retained decoded pages, keyed by ImageId. See the module
/// docs for the identity, memory, and cancellation contracts.
/// Plain data: the owning view holds it and spawns the
/// decode tasks.
pub(crate) struct PageCache {
    entries: Vec<PageEntry>,
    max_full_bytes: u64,
    generation: u64,
    full_clock: u64,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PageCache {
    /// An empty cache with the DEFAULT_MAX_FULL_BYTES
    /// full-tier bound.
    pub(crate) fn new() -> Self {
        Self::with_max_full_bytes(DEFAULT_MAX_FULL_BYTES)
    }

    /// An empty cache with a custom aggregate full-tier bound.
    pub(crate) fn with_max_full_bytes(max_full_bytes: u64) -> Self {
        Self {
            entries: Vec::new(),
            max_full_bytes,
            generation: 0,
            full_clock: 0,
        }
    }

    /// Entries in display (model) order.
    pub(crate) fn entries(&self) -> &[PageEntry] {
        &self.entries
    }

    /// Whether the cache holds no pages.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry for image_id, wherever it currently sits in
    /// display order.
    pub(crate) fn get(&self, image_id: ImageId) -> Option<&PageEntry> {
        self.entries.iter().find(|e| e.image_id() == image_id)
    }

    fn get_mut(&mut self, image_id: ImageId) -> Option<&mut PageEntry> {
        self.entries
            .iter_mut()
            .find(|e| e.image_id() == image_id)
    }

    /// The current decode generation.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Mint a fresh decode generation. Every previously
    /// minted generation becomes stale: its late results are
    /// rejected by apply_*. Returns the new generation.
    pub(crate) fn begin_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Cancel in-flight decode work: minting a new generation
    /// orphans every result still in flight (the owner also
    /// drops its decode Task handle, which cancels the
    /// foreground loop; a background worker already running a
    /// single decode may finish, but its result is rejected).
    pub(crate) fn cancel_decode(&mut self) {
        self.begin_generation();
    }

    /// Reconcile the cache with the model's image list:
    /// entries follow the given order, surviving pages keep
    /// their decoded tiers by ImageId, deleted pages are
    /// dropped, new pages start undecoded, and a page whose
    /// source path changed forgets its tiers. Returns whether
    /// any entry was added or reset (i.e. whether a decode
    /// pass should follow); a pure reorder returns false.
    pub(crate) fn sync(&mut self, images: &[ImageMeta]) -> bool {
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
                        entry.reset_decode();
                        changed = true;
                    }
                    next.push(entry);
                }
                None => {
                    next.push(PageEntry::new(meta));
                    changed = true;
                }
            }
        }
        // Entries left in old belong to deleted pages.
        changed |= old.iter().any(Option::is_some);
        self.entries = next;
        changed
    }

    /// Bytes held by all thumb tiers.
    pub(crate) fn thumb_bytes(&self) -> u64 {
        self.entries.iter().map(PageEntry::thumb_bytes).sum()
    }

    /// Bytes held by all full tiers (the bounded quantity).
    pub(crate) fn full_bytes(&self) -> u64 {
        self.entries.iter().map(PageEntry::full_bytes).sum()
    }

    /// Total decoded bytes retained (thumbs + fulls).
    pub(crate) fn total_bytes(&self) -> u64 {
        self.thumb_bytes() + self.full_bytes()
    }

    /// The planned decodes in execution order: every missing
    /// thumb first (page order), then every missing full tier
    /// for pages whose thumb is ready (page order). Failed
    /// tiers are never replanned, and a page whose thumb
    /// failed never gets a full job. The owner executes this
    /// plan one job at a time, replanning after each apply,
    /// so a page's full tier is only ever requested after its
    /// thumb landed.
    pub(crate) fn decode_plan(&self) -> Vec<DecodeJob> {
        let mut plan = Vec::new();
        for entry in &self.entries {
            if entry.thumb().is_none() && !entry.thumb_failed() {
                plan.push(DecodeJob {
                    image_id: entry.image_id(),
                    tier: DecodeTier::Thumb,
                    path: entry.path().to_path_buf(),
                });
            }
        }
        for entry in &self.entries {
            if entry.thumb().is_some()
                && !entry.thumb_failed()
                && entry.full().is_none()
                && !entry.full_failed()
            {
                plan.push(DecodeJob {
                    image_id: entry.image_id(),
                    tier: DecodeTier::Full,
                    path: entry.path().to_path_buf(),
                });
            }
        }
        plan
    }

    /// Apply one finished thumb decode. page is None for a
    /// failed decode. Returns false (no change) for a stale
    /// generation or an unknown page.
    pub(crate) fn apply_thumb(
        &mut self,
        generation: u64,
        image_id: ImageId,
        page: Option<DecodedPage>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(entry) = self.get_mut(image_id) else {
            return false;
        };
        match page.and_then(|page| {
            let bytes = decoded_bytes(&page);
            to_render_image(page).map(|image| (image, bytes))
        }) {
            Some((image, bytes)) => {
                entry.thumb = Some(image);
                entry.thumb_failed = false;
                entry.thumb_bytes = bytes;
            }
            None => {
                entry.thumb = None;
                entry.thumb_failed = true;
                entry.thumb_bytes = 0;
            }
        }
        true
    }

    /// Apply one finished full decode, then evict the oldest
    /// applied full tiers until the aggregate bound holds
    /// (the just-applied page is kept even when it alone
    /// exceeds the bound; see the module memory contract).
    /// Returns false (no change) for a stale generation, an
    /// unknown page, or a page whose thumb failed.
    pub(crate) fn apply_full(
        &mut self,
        generation: u64,
        image_id: ImageId,
        page: Option<DecodedPage>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let thumb_failed = match self.get(image_id) {
            Some(entry) => entry.thumb_failed(),
            None => return false,
        };
        if thumb_failed {
            return false;
        }
        // Mint the eviction order before borrowing the entry
        // mutably; failed applies simply leave a gap.
        self.full_clock = self.full_clock.wrapping_add(1);
        let seq = self.full_clock;
        let entry = self.get_mut(image_id).expect("entry was just found");
        match page.and_then(|page| {
            let bytes = decoded_bytes(&page);
            to_render_image(page).map(|image| (image, bytes))
        }) {
            Some((image, bytes)) => {
                entry.full = Some(image);
                entry.full_failed = false;
                entry.full_bytes = bytes;
                entry.full_seq = seq;
            }
            None => {
                entry.full = None;
                entry.full_failed = true;
                entry.full_bytes = 0;
                entry.full_seq = 0;
            }
        }
        self.evict_fulls_over_bound(image_id);
        true
    }

    /// Evict oldest-applied full tiers (never keep; its tiers
    /// fall back to thumbs while the aggregate full bytes
    /// exceed the bound and an evictable tier remains).
    fn evict_fulls_over_bound(&mut self, keep: ImageId) {
        while self.full_bytes() > self.max_full_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|e| e.image_id() != keep && e.full().is_some())
                .min_by_key(|e| e.full_seq);
            let Some(victim) = victim else {
                break;
            };
            let victim_id = victim.image_id();
            let entry = self.get_mut(victim_id).expect("victim was just found");
            entry.full = None;
            entry.full_bytes = 0;
            entry.full_seq = 0;
        }
    }
}

/// RGBA bytes held by one decoded page (width * height * 4).
fn decoded_bytes(page: &DecodedPage) -> u64 {
    u64::from(page.width()) * u64::from(page.height()) * 4
}

/// Convert a decoded page into a GPU-ready render image
/// (ownership transfer of the RGBA buffer, no pixel copy;
/// the New Project thumbnails precedent).
fn to_render_image(page: DecodedPage) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(page.width(), page.height(), page.into_rgba())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// Decode the retained thumb tier of path (blocking; call on
/// the background executor). None on any failure.
pub(crate) fn decode_thumb(path: &Path) -> Option<DecodedPage> {
    decode_page(path, THUMB_DECODE_EDGE).ok()
}

/// Decode the full tier of path (blocking; call on the
/// background executor). None on any failure.
pub(crate) fn decode_full(path: &Path) -> Option<DecodedPage> {
    decode_page(path, MAX_DECODE_EDGE).ok()
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn sync_preserves_tiers_by_id_across_reorder_and_delete() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png"), meta(3, "c.png")]));
        let generation = cache.begin_generation();
        assert!(cache.apply_thumb(generation, ImageId(1), Some(decoded(4, 6))));
        let thumb_ptr = Arc::as_ptr(cache.get(ImageId(1)).unwrap().thumb().unwrap());

        // Pure reorder: order follows the model, tiers follow
        // the id, and no decode-relevant change is reported.
        assert!(!cache.sync(&[meta(3, "c.png"), meta(1, "a.png"), meta(2, "b.png")]));
        assert_eq!(ids(&cache), vec![3, 1, 2]);
        assert_eq!(
            Arc::as_ptr(cache.get(ImageId(1)).unwrap().thumb().unwrap()),
            thumb_ptr,
            "the same decoded thumb survives the reorder"
        );

        // Delete of another page leaves the survivors intact.
        assert!(cache.sync(&[meta(3, "c.png"), meta(1, "a.png")]));
        assert_eq!(ids(&cache), vec![3, 1]);
        assert!(cache.get(ImageId(2)).is_none());
        assert_eq!(
            Arc::as_ptr(cache.get(ImageId(1)).unwrap().thumb().unwrap()),
            thumb_ptr
        );

        // A newly appearing page starts undecoded, in place.
        assert!(cache.sync(&[meta(3, "c.png"), meta(4, "d.png"), meta(1, "a.png")]));
        assert_eq!(ids(&cache), vec![3, 4, 1]);
        let added = cache.get(ImageId(4)).unwrap();
        assert!(added.thumb().is_none() && !added.thumb_failed());
    }

    #[test]
    fn sync_resets_tiers_when_the_source_path_changes() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));
        let generation = cache.begin_generation();
        assert!(cache.apply_thumb(generation, ImageId(1), Some(decoded(4, 6))));
        assert!(cache.get(ImageId(1)).unwrap().thumb().is_some());

        assert!(cache.sync(&[meta(1, "moved.png")]));
        let entry = cache.get(ImageId(1)).unwrap();
        assert_eq!(entry.path(), Path::new("moved.png"));
        assert!(entry.thumb().is_none() && !entry.thumb_failed());
    }

    #[test]
    fn decode_plan_orders_thumbs_before_fulls_and_skips_finished_or_failed() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png"), meta(3, "c.png")]));
        let plan_ids = |cache: &PageCache| -> Vec<(u64, DecodeTier)> {
            cache
                .decode_plan()
                .iter()
                .map(|job| (job.image_id.0, job.tier))
                .collect()
        };
        assert_eq!(
            plan_ids(&cache),
            vec![
                (1, DecodeTier::Thumb),
                (2, DecodeTier::Thumb),
                (3, DecodeTier::Thumb),
            ],
            "no full job is planned before its thumb exists"
        );

        let generation = cache.begin_generation();
        assert!(cache.apply_thumb(generation, ImageId(1), Some(decoded(4, 6))));
        assert!(cache.apply_thumb(generation, ImageId(2), None));
        assert_eq!(
            plan_ids(&cache),
            vec![(3, DecodeTier::Thumb), (1, DecodeTier::Full)],
            "thumb jobs first, then fulls for thumb-ready pages only; the failed page 2 drops out entirely"
        );

        assert!(cache.apply_full(generation, ImageId(1), Some(decoded(40, 60))));
        assert_eq!(plan_ids(&cache), vec![(3, DecodeTier::Thumb)]);
    }

    #[test]
    fn stale_generations_and_cancellation_reject_late_results() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));

        let stale = cache.begin_generation();
        let current = cache.begin_generation();
        assert!(current > stale);
        assert!(
            !cache.apply_thumb(stale, ImageId(1), Some(decoded(4, 6))),
            "a result from a superseded batch must not land"
        );
        assert!(cache.get(ImageId(1)).unwrap().thumb().is_none());
        assert!(cache.apply_thumb(current, ImageId(1), Some(decoded(4, 6))));

        cache.cancel_decode();
        assert_ne!(cache.generation(), current);
        assert!(
            !cache.apply_full(current, ImageId(1), Some(decoded(40, 60))),
            "cancellation orphans the in-flight batch"
        );
        assert!(cache.get(ImageId(1)).unwrap().full().is_none());

        let generation = cache.begin_generation();
        assert!(!cache.apply_thumb(generation, ImageId(99), Some(decoded(4, 6))));
    }

    #[test]
    fn failed_thumb_blocks_the_full_tier() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));
        let generation = cache.begin_generation();
        assert!(cache.apply_thumb(generation, ImageId(1), None));
        let entry = cache.get(ImageId(1)).unwrap();
        assert!(entry.thumb_failed() && entry.image().is_none());

        assert!(
            !cache.apply_full(generation, ImageId(1), Some(decoded(40, 60))),
            "no full tier is ever applied over a failed thumb"
        );
        assert!(cache.decode_plan().is_empty());
    }

    #[test]
    fn full_tier_prefers_over_thumb_for_drawing() {
        let mut cache = PageCache::new();
        assert!(cache.sync(&[meta(1, "a.png")]));
        let generation = cache.begin_generation();
        assert!(cache.apply_thumb(generation, ImageId(1), Some(decoded(4, 6))));
        let thumb_ptr = Arc::as_ptr(cache.get(ImageId(1)).unwrap().image().unwrap());
        assert!(cache.apply_full(generation, ImageId(1), Some(decoded(40, 60))));
        assert_ne!(
            Arc::as_ptr(cache.get(ImageId(1)).unwrap().image().unwrap()),
            thumb_ptr,
            "once the full tier lands it is the tier drawn"
        );
        assert_eq!(cache.get(ImageId(1)).unwrap().full_bytes(), 40 * 60 * 4);
    }

    #[test]
    fn full_bytes_stay_within_bound_on_a_100_page_fixture() {
        // 100 pages: 16x16 thumbs (1 KiB each, retained) and
        // 200x200 fulls (160_000 bytes each). The 8 MB bound
        // can hold 50 fulls, so applying all 100 must evict
        // the oldest 50 while every thumb survives.
        let images: Vec<ImageMeta> = (1..=100)
            .map(|id| meta(id, &format!("pages/{id}.png")))
            .collect();
        let mut cache = PageCache::with_max_full_bytes(8_000_000);
        assert!(cache.sync(&images));
        let generation = cache.begin_generation();
        for id in 1..=100 {
            assert!(cache.apply_thumb(generation, ImageId(id), Some(decoded(16, 16))));
        }
        for id in 1..=100 {
            assert!(cache.apply_full(generation, ImageId(id), Some(decoded(200, 200))));
        }

        assert!(
            cache.full_bytes() <= 8_000_000,
            "bound holds: {}",
            cache.full_bytes()
        );
        assert_eq!(cache.thumb_bytes(), 100 * 16 * 16 * 4);
        assert_eq!(cache.total_bytes(), cache.thumb_bytes() + cache.full_bytes());
        assert_eq!(ids(&cache), (1..=100).collect::<Vec<u64>>(), "order untouched");
        assert!(
            cache.entries().iter().all(|e| e.thumb().is_some()),
            "eviction never drops a thumb"
        );
        let evicted = cache.entries().iter().filter(|e| e.full().is_none()).count();
        assert_eq!(evicted, 50, "exactly the oldest 50 fulls were evicted");
        assert!(cache.get(ImageId(1)).unwrap().full().is_none());
        assert!(
            cache.get(ImageId(100)).unwrap().full().is_some(),
            "newest full kept"
        );
        // Evicted pages replan a full decode; kept pages do not.
        let replanned = cache.decode_plan();
        assert_eq!(replanned.len(), 50);
        assert!(replanned.iter().all(|job| job.tier == DecodeTier::Full));
    }

    #[test]
    fn a_single_oversized_full_tier_is_kept_and_evicts_every_other() {
        let mut cache = PageCache::with_max_full_bytes(1_000);
        assert!(cache.sync(&[meta(1, "a.png"), meta(2, "b.png")]));
        let generation = cache.begin_generation();
        for id in [1, 2] {
            assert!(cache.apply_thumb(generation, ImageId(id), Some(decoded(4, 6))));
        }
        assert!(cache.apply_full(generation, ImageId(1), Some(decoded(10, 10)))); // 400 B
        // Page 2's 160_000 B full alone exceeds the bound: it
        // is kept (a page must stay displayable) and page 1's
        // full tier is the one evicted.
        assert!(cache.apply_full(generation, ImageId(2), Some(decoded(200, 200))));
        assert!(cache.get(ImageId(2)).unwrap().full().is_some());
        assert!(cache.get(ImageId(1)).unwrap().full().is_none());
        assert_eq!(cache.full_bytes(), 200 * 200 * 4);
    }
}
