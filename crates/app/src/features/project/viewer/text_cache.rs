//! Shaped-line cache for viewer overlay text (issue #140,
//! plan 7.5): the retained store behind the "no per-frame
//! shaping for unchanged entries" acceptance rule.
//!
//! Shaping (fit search + wrap + one GPUI shape per visual
//! line) is the expensive part of painting overlay text and
//! is resolution-dependent: the binary-search fit runs in
//! image pixels, then lines are shaped once at the display
//! size for the current tile scale. The cache therefore
//! keys on exactly the inputs shaping depends on:
//!
//! - EntryId (stable identity; dictionary order never
//!   matters),
//! - a style revision fingerprint (text after the caps
//!   transform, font family/weight/style, auto/fixed size,
//!   line height, letter spacing, alignment, the image-px
//!   layout box, and the tile scale — see
//!   text::style_fingerprint),
//! - the rem size seen at shaping time (issue #140 key:
//!   an application zoom must never reuse a layout shaped
//!   at the previous rem size, even when the tile scale
//!   happens to round to the same value).
//!
//! Paint-only style fields (fill/stroke/shadow/gradient
//! colours) are deliberately NOT in the key: they do not
//! change glyph positions, and painting reads them from
//! the current style every frame, so restyling a colour
//! never reshapes text.
//!
//! The cache lives in the retained ViewerState entity
//! (state.rs text_cache field, the #138 pointer-state
//! precedent) and is taken out only for the synchronous
//! prepaint shaping pass in element.rs. Eviction is FIFO
//! at MAX_CACHED_TEXTS, the legacy fit-cache bound
//! (ui overlay cache FIT_CACHE_CAP): visible entries are
//! reinserted on every miss, so the bound evicts the
//! stalest first and can never lose a visible entry for
//! more than one frame.
//!
//! Hit/miss counters exist for the acceptance test (a
//! second frame at the same style/rem/scale must shape
//! nothing) and for diagnosing accidental per-frame
//! shaping.

use std::collections::{HashMap, VecDeque};

use easyscanlate_model::EntryId;
use gpui_kit::{Pixels, ShapedLine, px};

/// Upper bound on cached shaped entries (the legacy
/// overlay fit-cache cap, ui/src/main_area/overlay/cache.rs
/// FIT_CACHE_CAP).
pub const MAX_CACHED_TEXTS: usize = 2048;

/// Cache key for one entry's shaped text: (EntryId, style
/// revision, rem size) per issue #140, where the style
/// revision is the shaping-input fingerprint computed by
/// text::style_fingerprint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextCacheKey {
    pub entry_id: EntryId,
    /// Fingerprint of every shaping input (see module
    /// docs). Any change here is a re-shape.
    pub style_rev: u64,
    /// Rem size at shaping time; a zoom invalidates.
    pub rem_size: Pixels,
}

/// One visual line of shaped text, positioned relative to
/// the text block top in display pixels. The ShapedLine
/// carries the glyph runs (font ids, glyph ids, positions)
/// the paint phase walks; positions are line-local, the
/// block/quad mapping is applied per frame in text.rs.
#[derive(Debug, Clone)]
pub struct CachedLine {
    /// The shaped line (no newline bytes).
    pub line: ShapedLine,
    /// Effective line width in display px, including the
    /// between-glyph letter-spacing correction the legacy
    /// spaced_buffer applied (GPUI shaping has no tracking,
    /// so width = shaped advance + spacing * (glyphs - 1)).
    pub width: Pixels,
    /// Y offset of this line from the text block top, in
    /// display px (line index * font size * line height for
    /// block text; the circle chord row offset for
    /// circular bubble text).
    pub y: Pixels,
    /// Ellipse chord width for circular alignment, in
    /// display px; None for block alignment. Kept for the
    /// paint/placement maths that documents the chord the
    /// line was fitted against.
    pub chord_width: Option<Pixels>,
}

/// One entry's fully shaped text at one scale/box: every
/// visual line plus the metrics painting needs. Cloning a
/// CachedText clones ShapedLine handles (Arc layouts), so
/// taking it out of the cache per frame is cheap.
#[derive(Debug, Clone)]
pub struct CachedText {
    pub lines: Vec<CachedLine>,
    /// Display font size the lines were shaped at.
    pub font_size: Pixels,
    /// Line height in display px (font size * the clamped
    /// relative line-height multiplier).
    pub line_height: Pixels,
    /// Total height of the shaped block in display px.
    pub total_height: Pixels,
}

impl CachedText {
    /// No shaped ink, but the entry still owns a box: empty
    /// or whitespace-only text paints its background before
    /// the legacy overlay shapes any glyphs (VW-18).
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            font_size: px(0.0),
            line_height: px(0.0),
            total_height: px(0.0),
        }
    }
}

/// Retained shaped-text store. One instance lives in
/// ViewerState; see the module docs for ownership.
#[derive(Debug, Default)]
pub struct TextCache {
    entries: HashMap<EntryId, (TextCacheKey, CachedText)>,
    /// FIFO eviction order (oldest first), the legacy fit
    /// cache discipline.
    order: VecDeque<EntryId>,
    hits: u64,
    misses: u64,
}

impl TextCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up a shaped entry. A stored entry whose key no
    /// longer matches (style/rem change) is a miss and is
    /// left for insert to replace, so the caller always
    /// re-shapes on any shaping-input change.
    pub fn get(&mut self, key: &TextCacheKey) -> Option<&CachedText> {
        match self.entries.get(&key.entry_id) {
            Some((stored, value)) if stored == key => {
                self.hits += 1;
                Some(value)
            }
            _ => {
                self.misses += 1;
                None
            }
        }
    }

    /// Store a freshly shaped entry, evicting the oldest
    /// entries past MAX_CACHED_TEXTS. Replacing an entry
    /// keeps its queue position slot (no duplicate).
    pub fn insert(&mut self, key: TextCacheKey, value: CachedText) {
        let id = key.entry_id;
        if !self.entries.contains_key(&id) {
            if self.entries.len() >= MAX_CACHED_TEXTS
                && let Some(evicted) = self.order.pop_front()
            {
                self.entries.remove(&evicted);
            }
            self.order.push_back(id);
        }
        self.entries.insert(id, (key, value));
    }

    /// Drop one entry (entry deleted/hidden upstream).
    /// #145/#141 seams; the key-mismatch path already
    /// covers edits.
    pub fn remove(&mut self, entry_id: EntryId) {
        self.entries.remove(&entry_id);
        self.order.retain(|queued| *queued != entry_id);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Cache hits since construction (acceptance
    /// diagnostics: unchanged entries must hit).
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Cache misses since construction (each miss is one
    /// shaping pass).
    pub fn misses(&self) -> u64 {
        self.misses
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::EntryId;
    use gpui_kit::px;

    use super::{CachedText, TextCache, TextCacheKey, MAX_CACHED_TEXTS};

    fn key(id: u64, rev: u64, rem: f32) -> TextCacheKey {
        TextCacheKey {
            entry_id: EntryId(id),
            style_rev: rev,
            rem_size: px(rem),
        }
    }

    fn value() -> CachedText {
        CachedText {
            lines: Vec::new(),
            font_size: px(14.0),
            line_height: px(16.8),
            total_height: px(0.0),
        }
    }

    fn line_count(cache: &TextCache) -> usize {
        cache.len()
    }

    /// Acceptance: a lookup with the shaping key hits;
    /// a rem change or a style-revision change misses, so
    /// the caller re-shapes. Unrelated entries never
    /// satisfy another entry's key.
    #[test]
    fn cache_hits_only_on_exact_key() {
        let mut cache = TextCache::new();
        let at = key(7, 42, 16.0);
        assert!(cache.get(&at).is_none(), "cold cache misses");
        cache.insert(at, value());
        assert!(cache.get(&at).is_some(), "same key hits");
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);

        // Rem zoom (application base-font change) must
        // invalidate even at the same style revision.
        assert!(
            cache.get(&key(7, 42, 24.0)).is_none(),
            "rem change invalidates"
        );
        // Any shaping-input change (new fingerprint)
        // invalidates.
        assert!(
            cache.get(&key(7, 43, 16.0)).is_none(),
            "style revision change invalidates"
        );
        assert!(
            cache.get(&key(8, 42, 16.0)).is_none(),
            "entry identity is part of the key"
        );

        // Replacing under a new key makes the new key hit
        // and the old key miss.
        let restyled = key(7, 43, 16.0);
        cache.insert(restyled, value());
        assert!(cache.get(&restyled).is_some());
        assert!(cache.get(&at).is_none(), "superseded key no longer hits");
        assert_eq!(line_count(&cache), 1, "replace keeps one slot per entry");
    }

    /// Acceptance: the bound evicts oldest-first and
    /// never grows past MAX_CACHED_TEXTS; the newest
    /// entries always survive.
    #[test]
    fn cache_evicts_oldest_past_the_cap() {
        let mut cache = TextCache::new();
        for id in 0..(MAX_CACHED_TEXTS as u64 + 2) {
            cache.insert(key(id, 1, 16.0), value());
        }
        assert_eq!(cache.len(), MAX_CACHED_TEXTS);
        assert!(
            cache.get(&key(0, 1, 16.0)).is_none(),
            "oldest entry evicted"
        );
        assert!(
            cache.get(&key(1, 1, 16.0)).is_none(),
            "second-oldest evicted"
        );
        let newest = MAX_CACHED_TEXTS as u64 + 1;
        assert!(
            cache.get(&key(newest, 1, 16.0)).is_some(),
            "newest entry retained"
        );
    }
}
