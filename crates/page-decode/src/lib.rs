//! Pure page decoding and tier-scheduler policy for EasyScanlate.
//!
//! Every page is decoded once at a small size and retained forever: that
//! keeps rapid scrolling smooth (thumbs are always ready) at a memory cost
//! of ~`THUMB_DECODE_EDGE`² × 4 bytes per page. Full-resolution pages are
//! decoded on demand for the settled viewport neighborhood and freed again
//! when the viewport moves far away.
//!
//! This crate is deliberately toolkit-free: it depends only on `image`,
//! `easyscanlate-model` (for [`LoadedImage::image_id`]) and `std`. Decode
//! functions return owned RGBA pixel data ([`DecodedPage`]),
//! so callers can run them on any background executor (a blocking pool,
//! a plain thread, ...) and hand the result to whatever toolkit image
//! type they render with. The [`Scheduler`] is likewise pure range
//! policy: it never spawns tasks, timers, or decodes itself.
//!
//! # Scheduler flow (caller-driven)
//!
//! 1. The visible range changes: call [`Scheduler::schedule`], which
//!    records the pending range and returns a generation number.
//! 2. After [`SETTLE_DEBOUNCE`] of quiet (the caller's timer/task), call
//!    [`Scheduler::accept_elapsed`] with that generation; stale
//!    generations are rejected.
//! 3. Call [`Scheduler::settle`] to promote the pending range to settled.
//! 4. Ask [`Scheduler::decode_order`] for the full-window page indices
//!    (visible pages first, then preload padding outward) and decode
//!    those with [`decode_page`] at [`MAX_DECODE_EDGE`] in the background.
//! 5. Evict full tiers outside [`Scheduler::keep_range`] (or test single
//!    pages with [`Scheduler::keep_full`]); thumbs are never evicted.
//!
//! New projects decode their thumbs up front with
//! `decode_page(path, THUMB_DECODE_EDGE)`; fixed-size previews use
//! [`decode_cover`].
//!
//! Consumers: the project editor's page cache and Home thumbnails. There
//! is intentionally no cache entity in this crate — ownership of the
//! per-page [`PageDecode`] tiers stays with the caller.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use easyscanlate_model::ImageId;

/// Longest edge a decoded (full-tier) page may have, regardless of source
/// resolution. Keeps decode fast and uploads within one atlas layer.
pub const MAX_DECODE_EDGE: u32 = 2048;

/// Longest edge of the retained low-resolution tier. Small enough that a
/// whole chapter stays in memory, large enough to read page composition
/// while scrolling.
pub const THUMB_DECODE_EDGE: u32 = 128;

/// How many pages beyond the visible range a settled viewport backs with
/// full-res decodes.
pub const DECODE_PRELOAD: usize = 2;

/// How long the viewport must stop scrolling before the full-resolution
/// decode of its neighborhood kicks in.
pub const SETTLE_DEBOUNCE: Duration = Duration::from_millis(150);

/// How many pages beyond the full-backed window a full decode survives a
/// settle before it is evicted.
pub const FULL_KEEP_MARGIN: usize = 4;

/// A page decoded at display resolution: owned RGBA8 pixels plus their
/// dimensions, ready for GPU upload by the caller.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DecodedPage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl DecodedPage {
    /// Builds a page from raw RGBA8 pixels. Fails when `rgba` does not
    /// hold exactly `width * height * 4` bytes.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| format!("invalid page dimensions {width}x{height}"))?;
        if rgba.len() != expected {
            return Err(format!(
                "RGBA buffer for {width}x{height} page has {} bytes, expected {expected}",
                rgba.len()
            ));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Page width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Page height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Row-major RGBA8 pixels, `width * height * 4` bytes long.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Consumes the page, returning the owned RGBA8 pixels.
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }
}

/// One decode tier of a page.
#[derive(Debug, Clone, Default)]
pub enum Tier {
    /// No decode has been requested yet.
    #[default]
    Absent,
    /// A decode task is in flight.
    Decoding,
    /// Decoded; the buffer survives as long as this tier keeps it.
    Ready(Arc<DecodedPage>),
    /// The decode failed; the page can never be shown at this tier.
    Failed,
}

impl Tier {
    /// The decoded page, when this tier is ready.
    pub fn page(&self) -> Option<&Arc<DecodedPage>> {
        match self {
            Tier::Ready(page) => Some(page),
            _ => None,
        }
    }

    /// Whether no decode has been requested yet.
    pub fn is_absent(&self) -> bool {
        matches!(self, Tier::Absent)
    }

    /// Whether a decode is in flight.
    pub fn is_decoding(&self) -> bool {
        matches!(self, Tier::Decoding)
    }

    /// Whether a decoded page is available.
    pub fn is_ready(&self) -> bool {
        matches!(self, Tier::Ready(_))
    }

    /// Whether the decode failed.
    pub fn is_failed(&self) -> bool {
        matches!(self, Tier::Failed)
    }
}

/// Per-page decode state. The thumb tier is decoded once and never freed;
/// the full tier is decoded near the settled viewport and evicted when it
/// scrolls far away (see [`Scheduler`]).
#[derive(Debug, Clone, Default)]
pub struct PageDecode {
    thumb: Tier,
    full: Tier,
}

impl PageDecode {
    /// The retained thumb tier.
    pub fn thumb(&self) -> &Tier {
        &self.thumb
    }

    /// The on-demand full-resolution tier.
    pub fn full(&self) -> &Tier {
        &self.full
    }

    /// Replaces the thumb tier (decode requested/started/finished/failed).
    pub fn set_thumb(&mut self, tier: Tier) {
        self.thumb = tier;
    }

    /// Replaces the full tier (decode requested/started/finished/failed,
    /// or eviction back to [`Tier::Absent`]).
    pub fn set_full(&mut self, tier: Tier) {
        self.full = tier;
    }

    /// The best page currently available for drawing: the full tier when
    /// ready, otherwise the thumb tier.
    pub fn image(&self) -> Option<&Arc<DecodedPage>> {
        self.full.page().or_else(|| self.thumb.page())
    }

    /// Whether the retained tier failed to load; the page is broken and no
    /// full decode will ever be requested for it either.
    pub fn thumb_failed(&self) -> bool {
        self.thumb.is_failed()
    }
}

/// One loaded page: its decode tiers plus caller-owned inpaint layers.
///
/// The pure cache entry shared by both binaries. `Inpaint` is the
/// caller's layer type — the legacy Iced UI instantiates it with its
/// `InpaintLayer` (the `easyscanlate_ui::LoadedImage` alias), and the
/// future GPUI project feature will use its own render-image-backed
/// layers — so this crate stays toolkit-free while both sides share one
/// entry shape. Geometry (`width`/`height`/`path`) stays in the
/// chapter-wide `Project`, reached via `image_id`.
#[derive(Debug, Clone)]
pub struct LoadedImage<Inpaint> {
    pub image_id: ImageId,
    pub decode: PageDecode,
    /// Inpaint layers drawn over the original image, oldest first.
    pub inpaint: Vec<Inpaint>,
}

impl<Inpaint> LoadedImage<Inpaint> {
    pub fn new(image_id: ImageId, decode: PageDecode, inpaint: Vec<Inpaint>) -> Self {
        Self {
            image_id,
            decode,
            inpaint,
        }
    }
}

/// Decodes `path`, downscaling so the longest edge is at most `max_edge`.
/// Never upscales: smaller sources keep their native size.
pub fn decode_page(path: &Path, max_edge: u32) -> Result<DecodedPage, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?
        .decode()
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?;
    let (source_width, source_height) = (img.width(), img.height());
    let longest = source_width.max(source_height);
    let (width, height) = if longest > max_edge {
        let scale = max_edge as f64 / longest as f64;
        (
            ((source_width as f64 * scale).round() as u32).max(1),
            ((source_height as f64 * scale).round() as u32).max(1),
        )
    } else {
        (source_width, source_height)
    };
    let rgba = img.thumbnail(width, height).into_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    DecodedPage::from_rgba(w, h, rgba.into_raw())
}

/// Decodes `path`, resizes to fill `out_w` x `out_h`, then center-crops to
/// exactly `out_w` x `out_h`. Used for fixed-size previews (New Project
/// strip) where the widget expects exact pixels, not aspect-preserved
/// pages.
pub fn decode_cover(path: &Path, out_w: u32, out_h: u32) -> Result<DecodedPage, String> {
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?
        .decode()
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?;
    let (sw, sh) = (img.width().max(1), img.height().max(1));
    let scale = (out_w as f32 / sw as f32).max(out_h as f32 / sh as f32);
    let iw = ((sw as f32 * scale).ceil() as u32).max(out_w).max(1);
    let ih = ((sh as f32 * scale).ceil() as u32).max(out_h).max(1);
    let resized = img
        .resize_exact(iw, ih, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (rw, rh) = (resized.width(), resized.height());
    if rw < out_w || rh < out_h {
        return Err(format!(
            "Failed to decode {}: resize produced {rw}x{rh}",
            path.display()
        ));
    }
    let x = (rw - out_w) / 2;
    let y = (rh - out_h) / 2;
    let cropped = image::imageops::crop_imm(&resized, x, y, out_w, out_h).to_image();
    DecodedPage::from_rgba(out_w, out_h, cropped.into_raw())
}

/// The settled-viewport decode scheduler: pure debounce/settle policy over
/// page indices. The caller owns the timer and the background decodes; see
/// the crate-level scheduler flow.
#[derive(Debug, Default)]
pub struct Scheduler {
    settle_seq: u64,
    pending_settle: Option<(u64, Range<usize>)>,
    settled: Option<Range<usize>>,
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// The pages a settled visible range gets backed with full decodes:
    /// the range itself plus [`DECODE_PRELOAD`] pages on each side.
    ///
    /// ```
    /// use easyscanlate_page_decode::Scheduler;
    ///
    /// assert_eq!(Scheduler::full_window(10, &(3..4)), 1..6);
    /// ```
    pub fn full_window(len: usize, range: &Range<usize>) -> Range<usize> {
        range.start.saturating_sub(DECODE_PRELOAD)
            ..range.end.saturating_add(DECODE_PRELOAD).min(len)
    }

    /// The pages whose full decodes survive a settle on `range`: the
    /// full-backed window plus [`FULL_KEEP_MARGIN`] extra pages on each
    /// side. Full tiers outside this range are evicted.
    pub fn keep_range(len: usize, range: &Range<usize>) -> Range<usize> {
        range
            .start
            .saturating_sub(DECODE_PRELOAD + FULL_KEEP_MARGIN)
            ..range
                .end
                .saturating_add(DECODE_PRELOAD + FULL_KEEP_MARGIN)
                .min(len)
    }

    /// Full-window page indices in decode priority order: closest to the
    /// visible range's centre first, so the pages under the viewport swap
    /// to full-res before the preload padding.
    pub fn decode_order(len: usize, range: &Range<usize>) -> Vec<usize> {
        let mut indices: Vec<usize> = Self::full_window(len, range).collect();
        let center = (range.start + range.end) as f64 / 2.0;
        indices.sort_by_key(|index| {
            let distance = (*index as f64 - center).abs();
            (distance * 1000.0) as u64
        });
        indices
    }

    /// Records `range` as the pending settle and returns its generation.
    /// The caller sleeps [`SETTLE_DEBOUNCE`], then presents the generation
    /// to [`Scheduler::accept_elapsed`]; a newer `schedule` supersedes it.
    pub fn schedule(&mut self, range: Range<usize>) -> u64 {
        self.settle_seq += 1;
        let seq = self.settle_seq;
        self.pending_settle = Some((seq, range));
        seq
    }

    /// True when `seq` is the pending generation (stale debounces no-op).
    pub fn accept_elapsed(&self, seq: u64) -> bool {
        self.pending_settle
            .as_ref()
            .is_some_and(|(pending_seq, _)| *pending_seq == seq)
    }

    /// Promotes the pending range to settled and returns it. `None` (a
    /// no-op, settled range unchanged) when no settle is pending.
    pub fn settle(&mut self) -> Option<Range<usize>> {
        let (_, range) = self.pending_settle.take()?;
        self.settled = Some(range.clone());
        Some(range)
    }

    /// The settled range, if any.
    pub fn settled(&self) -> Option<&Range<usize>> {
        self.settled.as_ref()
    }

    /// The pending visible range, if any.
    pub fn pending_range(&self) -> Option<&Range<usize>> {
        self.pending_settle.as_ref().map(|(_, r)| r)
    }

    /// Whether `index` lies outside the settled window (needs a settle).
    pub fn needs_settle(&self, index: usize, _len: usize) -> bool {
        self.settled
            .as_ref()
            .is_none_or(|range| !range.contains(&index))
    }

    /// Whether a full decode for `index` should be kept (inside the settled
    /// window + preload).
    pub fn keep_full(&self, len: usize, index: usize) -> bool {
        self.settled
            .as_ref()
            .is_some_and(|range| Self::full_window(len, range).contains(&index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn decoded(width: u32, height: u32) -> Arc<DecodedPage> {
        let len = (width * height * 4) as usize;
        Arc::new(DecodedPage::from_rgba(width, height, vec![0; len]).unwrap())
    }

    fn write_test_png(tag: &str, width: u32, height: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "easyscanlate-page-decode-test-{}-{tag}.png",
            std::process::id()
        ));
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([10, 20, 30, 255]),
        ))
        .save(&path)
        .unwrap();
        path
    }

    #[test]
    fn full_window_expands_and_clamps_at_both_ends() {
        assert_eq!(Scheduler::full_window(10, &(3..4)), 1..6);
        assert_eq!(Scheduler::full_window(10, &(0..2)), 0..4);
        assert_eq!(Scheduler::full_window(10, &(8..10)), 6..10);
        assert_eq!(Scheduler::full_window(3, &(0..3)), 0..3);
    }

    #[test]
    fn needs_settle_checks_the_settled_window() {
        let mut scheduler = Scheduler::new();
        assert!(scheduler.needs_settle(3, 10));
        scheduler.settled = Some(2..5);
        assert!(!scheduler.needs_settle(3, 10));
        assert!(!scheduler.needs_settle(2, 10));
        assert!(scheduler.needs_settle(1, 10));
        assert!(scheduler.needs_settle(5, 10));
    }

    #[test]
    fn keep_full_holds_the_settled_window_plus_preload() {
        let mut scheduler = Scheduler::new();
        scheduler.settled = Some(3..6);
        assert!(scheduler.keep_full(10, 4));
        assert!(scheduler.keep_full(10, 1));
        assert!(scheduler.keep_full(10, 7));
        assert!(!scheduler.keep_full(10, 0));
        assert!(!scheduler.keep_full(10, 8));
        let none = Scheduler::new();
        assert!(!none.keep_full(10, 4));
    }

    #[test]
    fn accept_elapsed_accepts_only_the_pending_generation() {
        let mut scheduler = Scheduler::new();
        assert!(!scheduler.accept_elapsed(0));
        scheduler.pending_settle = Some((5, 2..4));
        assert!(!scheduler.accept_elapsed(4));
        assert!(scheduler.accept_elapsed(5));
    }

    #[test]
    fn schedule_supersedes_older_generations() {
        let mut scheduler = Scheduler::new();
        let stale = scheduler.schedule(0..2);
        let current = scheduler.schedule(3..5);
        assert!(!scheduler.accept_elapsed(stale));
        assert!(scheduler.accept_elapsed(current));
        assert_eq!(scheduler.pending_range(), Some(&(3..5)));
    }

    #[test]
    fn settle_takes_the_pending_range_and_records_it() {
        let mut scheduler = Scheduler::new();
        let seq = scheduler.schedule(2..4);
        assert!(scheduler.accept_elapsed(seq));
        assert_eq!(scheduler.settle(), Some(2..4));
        assert_eq!(scheduler.settled(), Some(&(2..4)));
        assert!(scheduler.pending_range().is_none());
        // No pending settle left: a second settle is a no-op.
        assert_eq!(scheduler.settle(), None);
        assert_eq!(scheduler.settled(), Some(&(2..4)));
    }

    #[test]
    fn keep_range_adds_preload_and_margin_and_clamps() {
        assert_eq!(Scheduler::keep_range(30, &(10..13)), 4..19);
        assert_eq!(Scheduler::keep_range(10, &(0..2)), 0..8);
        assert_eq!(Scheduler::keep_range(10, &(8..10)), 2..10);
    }

    #[test]
    fn decode_order_puts_visible_pages_first() {
        // Window 1..6, centre 3.5: 3 and 4 first, then nearest padding.
        assert_eq!(Scheduler::decode_order(10, &(3..4)), vec![3, 4, 2, 5, 1]);
        let all = Scheduler::decode_order(3, &(0..3));
        assert_eq!(all.len(), 3);
        assert!(all.contains(&0) && all.contains(&1) && all.contains(&2));
    }

    #[test]
    fn page_decode_prefers_full_then_thumb() {
        let mut page = PageDecode::default();
        assert!(page.image().is_none());
        assert!(!page.thumb_failed());

        let thumb = decoded(2, 2);
        page.set_thumb(Tier::Ready(thumb.clone()));
        assert!(Arc::ptr_eq(page.image().unwrap(), &thumb));

        let full = decoded(4, 4);
        page.set_full(Tier::Ready(full.clone()));
        assert!(Arc::ptr_eq(page.image().unwrap(), &full));

        page.set_thumb(Tier::Failed);
        assert!(page.thumb_failed());
        assert!(page.full().is_ready());
        assert!(Arc::ptr_eq(page.image().unwrap(), &full));
    }

    #[test]
    fn tier_helpers_report_state() {
        assert!(Tier::Absent.is_absent());
        assert!(Tier::Decoding.is_decoding());
        assert!(Tier::Failed.is_failed());
        let ready = Tier::Ready(decoded(1, 1));
        assert!(ready.is_ready());
        assert!(ready.page().is_some());
        assert!(Tier::Absent.page().is_none());
        assert!(matches!(Tier::default(), Tier::Absent));
    }

    #[test]
    fn loaded_image_carries_decode_tiers_and_layers() {
        let mut loaded = LoadedImage::new(
            ImageId(7),
            PageDecode::default(),
            vec!["layer".to_string()],
        );
        assert_eq!(loaded.image_id.0, 7);
        assert!(loaded.decode.image().is_none());
        assert_eq!(loaded.inpaint.len(), 1);
        loaded.decode.set_thumb(Tier::Failed);
        assert!(loaded.decode.thumb_failed());
        // Struct-literal construction (the form the Iced alias uses).
        let literal = LoadedImage {
            image_id: ImageId(8),
            decode: PageDecode::default(),
            inpaint: Vec::<u8>::new(),
        };
        assert_eq!(literal.image_id.0, 8);
    }

    #[test]
    fn from_rgba_validates_buffer_length() {
        assert!(DecodedPage::from_rgba(2, 2, vec![0; 15]).is_err());
        let page = DecodedPage::from_rgba(2, 2, vec![7; 16]).unwrap();
        assert_eq!(page.width(), 2);
        assert_eq!(page.height(), 2);
        assert_eq!(page.rgba(), [7u8; 16].as_slice());
        assert_eq!(page.into_rgba(), vec![7u8; 16]);
    }

    #[test]
    fn decode_page_downscales_to_max_edge() {
        let path = write_test_png("downscale", 8, 4);
        let page = decode_page(&path, 4).unwrap();
        assert_eq!((page.width(), page.height()), (4, 2));
        assert_eq!(page.rgba().len(), 4 * 2 * 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decode_page_keeps_small_images_untouched() {
        let path = write_test_png("small", 6, 3);
        let page = decode_page(&path, MAX_DECODE_EDGE).unwrap();
        assert_eq!((page.width(), page.height()), (6, 3));
        assert_eq!(page.rgba().len(), 6 * 3 * 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decode_cover_produces_exact_size() {
        let path = write_test_png("cover", 8, 4);
        let page = decode_cover(&path, 4, 4).unwrap();
        assert_eq!((page.width(), page.height()), (4, 4));
        assert_eq!(page.rgba().len(), 4 * 4 * 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decode_missing_file_is_an_error() {
        let missing = std::env::temp_dir().join("easyscanlate-page-decode-missing.png");
        assert!(decode_page(&missing, THUMB_DECODE_EDGE).is_err());
        assert!(decode_cover(&missing, 96, 128).is_err());
    }
}