//! Tiered decode scheduler for the GPUI PageCache entity
//! (issue #135, plan sections 4.2, 6 and 7.3): the GPUI-side
//! adapter over the pure `easyscanlate-page-decode` Scheduler
//! policy, mirroring the legacy Iced `IcedScheduler` wrapper
//! (ui/src/main_area/decode.rs) with GPUI tasks in place of
//! iced Tasks.
//!
//! The pure Scheduler speaks in page *indices*: a pending or
//! settled visible range is a Range<usize> into the entry
//! list. Indices are exactly the positional coupling the
//! PageCache entity exists to remove (plan section 4.2): a
//! reorder or delete between scheduling a settle and letting
//! it elapse would silently retarget the range at whichever
//! pages now occupy those slots. This adapter therefore
//! snapshots the visible pages as stable ImageIds at schedule
//! time (the caller guarantees they are the entries at the
//! handed range) and promotes that snapshot, by id, at
//! settle time. PageCache resolves ids back to current
//! positions only when planning decodes or evicting, so a
//! rapid scroll across a reorder can never decode or keep
//! the wrong page.
//!
//! Ownership split, mirroring the pure crate's flow: this
//! type is policy state only (no tasks, no timers, no tier
//! storage). PageCache owns the GPUI Task handles: a settle
//! timer task that awaits SETTLE_DEBOUNCE of quiet and then
//! presents its generation here, and the background decode
//! loop that executes the resulting plan. All range maths
//! (full window, keep range, decode priority order) stays in
//! the pure crate and is delegated to below.

use std::ops::Range;

use easyscanlate_model::ImageId;
use easyscanlate_page_decode::Scheduler;

/// Settle-window state for one PageCache: the pure index
/// Scheduler plus the ImageId snapshots that make its ranges
/// identity-stable. See the module docs.
#[derive(Debug, Default)]
pub(crate) struct DecodeScheduler {
    inner: Scheduler,
    /// Visible page ids snapshotted at schedule time; the
    /// pending settle covers exactly these pages, wherever
    /// they sit when it elapses.
    pending_ids: Option<Vec<ImageId>>,
    /// Visible page ids snapshotted when the last settle
    /// promoted. Surviving ids stay authoritative across
    /// reorders; deleted ids are filtered at plan time.
    settled_ids: Option<Vec<ImageId>>,
    /// Generation of the pending settle, mirrored so the
    /// owner can tell a re-report of the already-timing
    /// window from a fresh schedule.
    pending_seq: Option<u64>,
}

impl DecodeScheduler {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records the visible range as the pending settle and
    /// returns its generation. visible_ids must be the ids of
    /// the cache entries at range right now (PageCache
    /// translates the consumer's scroll range to ids before
    /// calling); the snapshot, not the range, is what a later
    /// settle promotes. A newer schedule supersedes any older
    /// pending generation.
    pub(crate) fn schedule(&mut self, range: Range<usize>, visible_ids: &[ImageId]) -> u64 {
        let seq = self.inner.schedule(range);
        self.pending_ids = Some(visible_ids.to_vec());
        self.pending_seq = Some(seq);
        seq
    }

    /// True when seq is the pending generation (stale
    /// debounce timers from superseded scrolls no-op).
    pub(crate) fn accept_elapsed(&self, seq: u64) -> bool {
        self.inner.accept_elapsed(seq)
    }

    /// Promotes the pending snapshot to settled. Returns
    /// false (settled state unchanged) when nothing is
    /// pending.
    pub(crate) fn settle(&mut self) -> bool {
        if self.inner.settle().is_none() {
            return false;
        }
        self.pending_seq = None;
        self.settled_ids = self.pending_ids.take();
        true
    }

    /// Drops the pending settle (its timer task is cancelled
    /// by the owner) while keeping the settled window: the
    /// pages already settled stay the decode/evict authority
    /// until the next settle replaces them.
    pub(crate) fn invalidate_pending(&mut self) {
        self.pending_ids = None;
        self.pending_seq = None;
        // The inner Scheduler has no clear-pending API, and
        // its settled range is a stale-position snapshot
        // anyway (the id snapshot above is the
        // authority). Rebuild it settled on the same range so
        // its generation plumbing stays consistent.
        let settled_range = self.inner.settled().cloned();
        let settled_ids = self.settled_ids.take();
        self.inner = Scheduler::new();
        if let Some(range) = settled_range {
            self.inner.schedule(range);
            let _ = self.inner.settle();
        }
        self.settled_ids = settled_ids;
    }

    /// Generation of the pending settle, when one is armed.
    pub(crate) fn pending_seq(&self) -> Option<u64> {
        self.pending_seq
    }

    /// The pending visible page ids, when a settle is armed.
    pub(crate) fn pending_ids(&self) -> Option<&[ImageId]> {
        self.pending_ids.as_deref()
    }

    /// The settled visible page ids, once any settle landed.
    pub(crate) fn settled_ids(&self) -> Option<&[ImageId]> {
        self.settled_ids.as_deref()
    }

    /// The pages a settled visible range gets backed with
    /// full decodes: the range plus preload padding (pure
    /// Scheduler policy).
    pub(crate) fn full_window(len: usize, range: &Range<usize>) -> Range<usize> {
        Scheduler::full_window(len, range)
    }

    /// The pages whose full decodes survive a settle on
    /// range: the full window plus keep margin (pure policy).
    pub(crate) fn keep_range(len: usize, range: &Range<usize>) -> Range<usize> {
        Scheduler::keep_range(len, range)
    }

    /// Full-window indices in decode priority order: closest
    /// to the visible centre first (pure policy).
    pub(crate) fn decode_order(len: usize, range: &Range<usize>) -> Vec<usize> {
        Scheduler::decode_order(len, range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[u64]) -> Vec<ImageId> {
        list.iter().copied().map(ImageId).collect()
    }

    #[test]
    fn schedule_then_settle_promotes_the_id_snapshot() {
        let mut scheduler = DecodeScheduler::new();
        assert_eq!(scheduler.settled_ids(), None);
        assert!(!scheduler.settle(), "no pending settle to promote");

        let seq = scheduler.schedule(2..4, &ids(&[20, 30]));
        assert!(scheduler.accept_elapsed(seq));
        assert_eq!(scheduler.pending_ids(), Some(ids(&[20, 30]).as_slice()));

        assert!(scheduler.settle());
        assert_eq!(scheduler.settled_ids(), Some(ids(&[20, 30]).as_slice()));
        assert_eq!(scheduler.pending_ids(), None);
        assert!(
            !scheduler.accept_elapsed(seq),
            "the elapsed generation is spent"
        );
        assert!(!scheduler.settle(), "a second settle is a no-op");
        assert_eq!(scheduler.settled_ids(), Some(ids(&[20, 30]).as_slice()));
    }

    #[test]
    fn a_newer_schedule_supersedes_the_older_generation() {
        let mut scheduler = DecodeScheduler::new();
        let stale = scheduler.schedule(0..2, &ids(&[1, 2]));
        let current = scheduler.schedule(3..5, &ids(&[4, 5]));
        assert!(
            !scheduler.accept_elapsed(stale),
            "rapid scroll orphans the first settle"
        );
        assert!(scheduler.accept_elapsed(current));

        assert!(scheduler.settle());
        assert_eq!(
            scheduler.settled_ids(),
            Some(ids(&[4, 5]).as_slice()),
            "only the latest visible range settles"
        );
    }

    #[test]
    fn invalidate_pending_keeps_the_settled_snapshot() {
        let mut scheduler = DecodeScheduler::new();
        let seq = scheduler.schedule(1..3, &ids(&[2, 3]));
        assert!(scheduler.accept_elapsed(seq));
        assert!(scheduler.settle());

        let pending = scheduler.schedule(5..7, &ids(&[6, 7]));
        scheduler.invalidate_pending();
        assert_eq!(scheduler.pending_ids(), None);
        assert!(
            !scheduler.accept_elapsed(pending),
            "the cancelled settle cannot land late"
        );
        assert_eq!(
            scheduler.settled_ids(),
            Some(ids(&[2, 3]).as_slice()),
            "the previously settled window survives cancellation"
        );
        assert!(!scheduler.settle());
    }

    #[test]
    fn statics_delegate_to_the_pure_policy() {
        assert_eq!(DecodeScheduler::full_window(10, &(3..4)), 1..6);
        assert_eq!(DecodeScheduler::keep_range(30, &(10..13)), 4..19);
        assert_eq!(
            DecodeScheduler::decode_order(10, &(3..4)),
            vec![3, 4, 2, 5, 1]
        );
    }
}
