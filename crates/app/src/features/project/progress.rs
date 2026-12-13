//! Pipeline progress weighting (issue #154, plan sections 4.2
//! and 6.1): the legacy `pipeline_progress_for_tab`
//! (`src/app/state.rs`) ported as a pure function over run
//! snapshots.
//!
//! Stage weights are the legacy ones, unchanged: OCR x5, SFX
//! segment x2, style classify x1, auto-inpaint x3, normalized
//! over the enabled stages. Export has no legacy weight (the
//! legacy pipeline ended at inpaint) and stays out of the
//! divisor; while only the export stage runs, the fraction
//! therefore reads as the completed weighted stages (1.0 once
//! they finish).
//!
//! The snapshot is pipeline-scoped by construction: the
//! pipeline entity (pipeline.rs) fills it only from its own
//! tracked stage runs, so a manual translate/inpaint/style
//! run on the same editor never moves the Start button -
//! the legacy exclusion of manual work, kept. Feature gates
//! are applied by the caller when it derives the enabled
//! flags (segment/styling/inpaint feature-off stages are
//! disabled here exactly as legacy forced them off), which
//! keeps this module cfg-free and testable as plain data.

/// Legacy stage weights (`src/app/state.rs`).
const OCR_W: f32 = 5.0;
const SEG_W: f32 = 2.0;
const STYLE_W: f32 = 1.0;
const INPAINT_W: f32 = 3.0;

/// One pipeline progress reading, as plain counters. Field
/// comments name the legacy `Tab` counter each one replaces.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PipelineProgressSnapshot {
    /// Legacy `pipeline_active`: the chain is in flight.
    /// Keeps the reading alive between stages.
    pub(crate) active: bool,
    /// OCR stage is enabled (legacy `ocr_runs > 0 || running`,
    /// feature-gated by the caller).
    pub(crate) ocr_enabled: bool,
    /// A tracked OCR run is in flight (legacy `running`).
    pub(crate) ocr_running: bool,
    /// Total canvas runs (legacy `ocr_runs`).
    pub(crate) ocr_runs: usize,
    /// Runs not yet arrived (legacy `pending`).
    pub(crate) ocr_pending: usize,
    /// SFX stage enabled: `auto_sfx_filter` on and the segment
    /// feature built in (caller-derived).
    pub(crate) seg_enabled: bool,
    /// Segment run in flight (legacy `segment_filtering`).
    pub(crate) seg_filtering: bool,
    /// Total segment grids (legacy `segment_total`).
    pub(crate) seg_total: usize,
    /// Grids not yet finished (legacy `segment_pending`).
    pub(crate) seg_pending: usize,
    /// Segment stage finished this pipeline (legacy
    /// `pipeline_seg_done`).
    pub(crate) seg_done: bool,
    /// Style stage enabled: `auto_style_detect` on and a
    /// classifier supplied (caller-derived).
    pub(crate) style_enabled: bool,
    /// Classifications not yet settled (legacy
    /// `pipeline_style_pending`).
    pub(crate) style_pending: usize,
    /// Classifications settled (legacy
    /// `pipeline_style_results.len()`).
    pub(crate) style_results: usize,
    /// The styling engine is building (legacy
    /// `engines.is_styling_building()`; the GPUI producer
    /// builds lazily inside its job, so the pipeline reports
    /// false and counts the stage through pending/results).
    pub(crate) style_building: bool,
    /// The style stage feeds auto-inpaint (legacy deferred
    /// classification: `auto_inpaint` on with styling and
    /// inpaint both built in). Incremental while deferred,
    /// a 0/1 step otherwise.
    pub(crate) style_deferred: bool,
    /// Auto-inpaint stage enabled (caller-derived).
    pub(crate) inpaint_enabled: bool,
    /// Inpaint units not yet settled (legacy
    /// `auto_inpaint_pending`).
    pub(crate) inpaint_pending: usize,
    /// Total inpaint units (legacy `auto_inpaint_total`).
    pub(crate) inpaint_total: usize,
    /// Units queued per backend, not yet launched (legacy
    /// `pending_auto_*_jobs.is_some()`).
    pub(crate) inpaint_queued: bool,
}

/// The unified pipeline fraction in 0.0..=1.0, or None when no
/// pipeline work is in flight (the Start button stays plain).
/// Byte-for-byte the legacy `pipeline_progress_for_tab`
/// arithmetic over the snapshot counters.
pub(crate) fn pipeline_progress(snapshot: &PipelineProgressSnapshot) -> Option<f32> {
    // Pipeline-originated busy only (exclude manual
    // translate/inpaint and manual single style detect so
    // the Start button stays plain for those): the snapshot
    // is pipeline-scoped, and a styling build counts only
    // inside the chain.
    let ocr_busy = snapshot.ocr_running;
    let chain_busy = snapshot.active;
    let seg_busy = snapshot.seg_filtering;
    let style_pending_busy = snapshot.style_pending > 0 || snapshot.style_results > 0;
    let style_busy = style_pending_busy
        || (snapshot.style_building && (ocr_busy || chain_busy || style_pending_busy));
    let inpaint_busy = snapshot.inpaint_pending > 0 || snapshot.inpaint_queued;

    if !(ocr_busy || chain_busy || seg_busy || style_busy || inpaint_busy) {
        return None;
    }

    let mut weighted = 0.0f32;
    let mut divisor = 0.0f32;

    // OCR fraction from run counts.
    let ocr_frac = if snapshot.ocr_runs == 0 {
        0.0
    } else {
        let done = snapshot.ocr_runs.saturating_sub(snapshot.ocr_pending) as f32;
        (done / snapshot.ocr_runs as f32).clamp(0.0, 1.0)
    };
    if snapshot.ocr_enabled {
        weighted += OCR_W * ocr_frac;
        divisor += OCR_W;
    }

    // SFX segment: granular while streaming (done/total
    // grids), else the 0/1 step.
    if snapshot.seg_enabled {
        let frac = if snapshot.seg_total > 0 {
            let done = snapshot.seg_total.saturating_sub(snapshot.seg_pending) as f32;
            (done / snapshot.seg_total as f32).clamp(0.0, 1.0)
        } else if snapshot.seg_filtering || ocr_frac < 1.0 {
            0.0
        } else if snapshot.seg_done {
            1.0
        } else {
            0.0
        };
        weighted += SEG_W * frac;
        divisor += SEG_W;
    }

    // Style classify: incremental while deferred, else the
    // 0/1 step.
    if snapshot.style_enabled {
        let deferred_active = snapshot.style_deferred && style_pending_busy;
        let frac = if deferred_active {
            let total = snapshot.style_pending + snapshot.style_results;
            if total == 0 {
                1.0
            } else {
                snapshot.style_results as f32 / total as f32
            }
        } else if snapshot.style_building || ocr_frac < 1.0 {
            0.0
        } else {
            1.0
        };
        weighted += STYLE_W * frac.clamp(0.0, 1.0);
        divisor += STYLE_W;
    }

    // Auto-inpaint: incremental from total vs remaining.
    if snapshot.inpaint_enabled {
        let frac = if snapshot.inpaint_pending > 0
            || snapshot.inpaint_total > 0
            || snapshot.inpaint_queued
        {
            if snapshot.inpaint_total == 0 {
                0.0
            } else {
                let done = snapshot
                    .inpaint_total
                    .saturating_sub(snapshot.inpaint_pending) as f32;
                (done / snapshot.inpaint_total as f32).clamp(0.0, 1.0)
            }
        } else if ocr_frac < 1.0 {
            0.0
        } else {
            1.0
        };
        weighted += INPAINT_W * frac;
        divisor += INPAINT_W;
    }

    if divisor <= 0.0 {
        return None;
    }
    Some((weighted / divisor).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::{PipelineProgressSnapshot, pipeline_progress};

    fn approx(got: Option<f32>, expected: f32) {
        let got = got.expect("progress reading present");
        assert!(
            (got - expected).abs() < 1e-6,
            "progress {got} != expected {expected}"
        );
    }

    /// Every weighted stage enabled (the legacy full setup:
    /// OCR + SFX + style + inpaint, divisor 5+2+1+3 = 11).
    fn full() -> PipelineProgressSnapshot {
        PipelineProgressSnapshot {
            ocr_enabled: true,
            seg_enabled: true,
            style_enabled: true,
            inpaint_enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn idle_reads_no_progress() {
        assert_eq!(
            pipeline_progress(&PipelineProgressSnapshot::default()),
            None
        );
        // Counters without a live stage do not resurrect it:
        // a finished run's retained totals are not busy.
        let finished = PipelineProgressSnapshot {
            ocr_enabled: true,
            ocr_runs: 4,
            ..Default::default()
        };
        assert_eq!(pipeline_progress(&finished), None);
    }

    #[test]
    fn ocr_only_normalizes_over_its_weight() {
        // Legacy setup with only OCR enabled: divisor is 5.
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_running: true,
            ocr_runs: 4,
            ocr_pending: 1,
            ..Default::default()
        };
        approx(pipeline_progress(&snap), 3.0 / 4.0);
    }

    #[test]
    fn mid_ocr_all_later_stages_read_zero() {
        // Half the canvas runs arrived; segment/style/inpaint
        // have not started (their step fractions read 0 while
        // ocr_frac < 1).
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_running: true,
            ocr_runs: 2,
            ocr_pending: 1,
            ..full()
        };
        approx(pipeline_progress(&snap), (5.0 * 0.5) / 11.0);
    }

    #[test]
    fn segment_is_granular_while_streaming() {
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 2,
            seg_enabled: true,
            seg_filtering: true,
            seg_total: 4,
            seg_pending: 1,
            ..Default::default()
        };
        // (5*1 + 2*0.75) / 7
        approx(pipeline_progress(&snap), 6.5 / 7.0);
    }

    #[test]
    fn segment_without_grids_is_a_step() {
        let base = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 2,
            seg_enabled: true,
            ..Default::default()
        };
        // OCR done, segment not marked done: step reads 0.
        approx(pipeline_progress(&base), 5.0 / 7.0);
        // Marked done: step reads 1.
        let done = PipelineProgressSnapshot {
            seg_done: true,
            ..base
        };
        approx(pipeline_progress(&done), 1.0);
        // Still filtering: step reads 0 even if marked done
        // cannot happen in legacy (done flips at finalize);
        // filtering dominates the step.
        let filtering = PipelineProgressSnapshot {
            seg_filtering: true,
            seg_done: true,
            ..base
        };
        approx(pipeline_progress(&filtering), 5.0 / 7.0);
    }

    #[test]
    fn style_deferred_is_incremental() {
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 2,
            style_enabled: true,
            style_deferred: true,
            style_pending: 2,
            style_results: 2,
            ..Default::default()
        };
        // (5 + 1*0.5) / 6
        approx(pipeline_progress(&snap), 5.5 / 6.0);
    }

    #[test]
    fn style_step_waits_for_ocr_then_reads_done() {
        let during_ocr = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_running: true,
            ocr_runs: 2,
            ocr_pending: 1,
            style_enabled: true,
            ..Default::default()
        };
        approx(pipeline_progress(&during_ocr), 2.5 / 6.0);
        let after_ocr = PipelineProgressSnapshot {
            ocr_pending: 0,
            ..during_ocr
        };
        approx(pipeline_progress(&after_ocr), 1.0);
    }

    #[test]
    fn styling_build_counts_only_inside_the_chain() {
        // A lone build (manual single detect) is not pipeline
        // progress: the Start button stays plain.
        let manual = PipelineProgressSnapshot {
            style_enabled: true,
            style_building: true,
            ..Default::default()
        };
        assert_eq!(pipeline_progress(&manual), None);
        // Inside a live chain the build holds the style step
        // at 0 while OCR is done.
        let chained = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 1,
            style_enabled: true,
            style_building: true,
            ..Default::default()
        };
        approx(pipeline_progress(&chained), 5.0 / 6.0);
    }

    #[test]
    fn inpaint_is_incremental_from_total_vs_pending() {
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 1,
            inpaint_enabled: true,
            inpaint_total: 10,
            inpaint_pending: 4,
            ..Default::default()
        };
        // (5 + 3*0.6) / 8
        approx(pipeline_progress(&snap), 6.8 / 8.0);
    }

    #[test]
    fn inpaint_queued_without_total_reads_zero_until_units_land() {
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 1,
            inpaint_enabled: true,
            inpaint_queued: true,
            ..Default::default()
        };
        approx(pipeline_progress(&snap), 5.0 / 8.0);
    }

    #[test]
    fn inpaint_step_waits_for_ocr_then_reads_done() {
        let during_ocr = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_running: true,
            ocr_runs: 2,
            ocr_pending: 2,
            inpaint_enabled: true,
            ..Default::default()
        };
        approx(pipeline_progress(&during_ocr), 0.0);
        let after_ocr = PipelineProgressSnapshot {
            ocr_pending: 0,
            ..during_ocr
        };
        approx(pipeline_progress(&after_ocr), 1.0);
    }

    #[test]
    fn disabled_stages_leave_the_divisor() {
        // SFX and inpaint off (legacy settings): divisor
        // 5 + 1, segment counters ignored entirely.
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 2,
            ocr_pending: 1,
            seg_total: 4,
            seg_pending: 4,
            seg_done: true,
            style_enabled: true,
            style_deferred: true,
            style_pending: 1,
            style_results: 1,
            ..Default::default()
        };
        // (5*0.5 + 1*0.5) / 6
        approx(pipeline_progress(&snap), 3.0 / 6.0);
    }

    #[test]
    fn full_completion_reads_one() {
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_runs: 3,
            seg_enabled: true,
            seg_done: true,
            style_enabled: true,
            inpaint_enabled: true,
            ..Default::default()
        };
        approx(pipeline_progress(&snap), 1.0);
    }

    #[test]
    fn busy_chain_without_enabled_stages_reads_none() {
        // Legacy divisor guard: busy but every stage disabled
        // (e.g. an export-only tail in a feature-lean build)
        // still reports no weighted progress.
        let snap = PipelineProgressSnapshot {
            active: true,
            ..Default::default()
        };
        assert_eq!(pipeline_progress(&snap), None);
    }

    #[test]
    fn pending_overflow_clamps() {
        // Defensive clamp parity: pending beyond the total
        // saturates the fraction at 0, never negative.
        let snap = PipelineProgressSnapshot {
            active: true,
            ocr_enabled: true,
            ocr_running: true,
            ocr_runs: 2,
            ocr_pending: 9,
            ..Default::default()
        };
        approx(pipeline_progress(&snap), 0.0);
    }
}
