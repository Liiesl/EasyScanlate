//! OcrRun: the owned OCR-run entity (issue #149, plan sections
//! 4.2 and 6.1).
//!
//! One run at a time per editor. A dispatch snapshots the
//! canvas plans, page dims, image ids, and page paths into an
//! owned OcrRunPlan, mints a run id, and streams per-unit
//! results in over a bridge channel: a producer thread (the
//! real ParallelEngine pump once the engine-pool ocr feature
//! is enabled by its integration owner, a fake in tests)
//! sends one OcrRunItem per finished canvas run, and a
//! foreground consumer task owned by this entity applies each
//! item as it arrives. Dropping the task handle cancels the
//! consumer; dropping the dispatch JobGuard (dispatched path)
//! also sets the producer cancel flag and frees the queue
//! weight. A result carrying a run id that is no longer
//! current (cancelled or superseded) is rejected instead of
//! overwriting newer state.
//!
//! Ordering and dedup are the legacy app-owned rules ported
//! verbatim from src/app/ocr.rs (ocr_staged inbox,
//! ocr_next_commit cursor, dedup_and_commit_current) and
//! src/app/ocr_canvas.rs (plan_runs, distribute,
//! dedup_with_previous, dedup_target_for): a finished unit is
//! staged in a BTreeMap inbox, and the unit at the commit
//! cursor is deduped against committed model state and
//! committed only once the next unit has also arrived (or at
//! stream end), so a late current unit never dedups against
//! incomplete state. Each unit commits as it drains - one
//! unit failure never drops the rest. The one deliberate
//! deviation from the legacy handlers: a failed unit stages a
//! failure tombstone instead of aborting the drain, because
//! the legacy engine pump aborted its whole stream on the
//! first step error while GPUI producers report per-unit
//! failures as items; the tombstone advances the cursor past
//! the gap so later successes still commit in order.
//!
//! Dispatch (issue #148): start_dispatched submits the OCR
//! job through the shell EngineDispatch (weight 4,
//! JobKind::Ocr(Auto)) and registers this entity as owner.
//! Per-unit payloads cannot travel in EngineOutcome (it
//! carries only job ids and engine-ready results), so the
//! producer closure additionally receives the entity-owned
//! unit channel and streams OcrRunItems over it; the dispatch
//! outcome sink is intentionally a no-op and the registration
//! exists so dropping the run cancels its queued/running job
//! (closed-tab parity). The submit-time SettingsSnapshot is
//! handed to the producer by the dispatch service (ADR-0001
//! D7): background work never receives an entity, the
//! settings store, or a GPUI context.
//!
//! Feature boundary: this file is engine-feature agnostic.
//! The crates/app package does not enable the engine-pool
//! ocr feature yet (that wiring is owned by the pipeline
//! integration, issue #154), so the real ParallelEngine
//! producer - canvas building via the ocr_canvas builder,
//! RunSession pumping, OcrLine conversion into OcrLineData -
//! is supplied by the caller as the producer closure. The
//! entity never names easyscanlate-ocr types; conversions at
//! that boundary map text into OcrLineData.text, score into
//! OcrLineData.score, and the detector quad points into
//! OcrLineData.bbox.
//!
//! This entity never touches the legacy tree and knows
//! nothing about pipeline chaining (issue #154): it emits
//! Started/UnitCommitted/UnitFailed/Finished events with
//! counters the pipeline progress weighting reads as a
//! snapshot.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use easyscanlate_engine_pool::{JobKind, OwnerId, QueuedJob};
use easyscanlate_model::{EntryId, EntrySource, ImageId, NewEntry, Quad};
use gpui_kit::{Context, Entity, EventEmitter, Task};

use super::super::model::ProjectModel;
#[cfg(test)]
use crate::services::bridge::spawn_thread_with_cancel;
use crate::services::bridge::{BridgeReceiver, BridgeSender, channel};
use crate::services::engine_dispatch::{EngineDispatch, JobGuard, OwnerRegistration};
use crate::settings_state::SettingsSnapshot;

/// Cover margin added around every auto-OCR quad, in image px
/// per side. Mirrors easyscanlate_ocr::OCR_QUAD_PAD (the
/// engine crate is not a dependency of this package yet; the
/// value must stay in sync when feature wiring lands).
pub(crate) const OCR_QUAD_PAD: f32 = 3.0;

/// Fraction of an OCR run body height stitched above and below
/// (legacy STITCH_MARGIN_RATIO). Recorded on the plan builder
/// side; kept here so plan snapshots carry the same constants
/// the canvas builder will consume.
pub(crate) const STITCH_MARGIN_RATIO: f32 = 0.2;

/// Runs whose height/width ratio is below this are stitched
/// with the next pages until the combined ratio reaches it
/// (vertical 2:1). Legacy MIN_ASPECT_RATIO.
pub(crate) const MIN_ASPECT_RATIO: f32 = 2.0;

/// Runs whose height/width ratio is above this are split into
/// equal chunks of at most this ratio (vertical 6:1). Legacy
/// MAX_ASPECT_RATIO.
pub(crate) const MAX_ASPECT_RATIO: f32 = 6.0;

/// One merged OCR line in canvas pixel space: the owned,
/// engine-free mirror of the detector output type. The
/// producer maps the engine line onto this shape by value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OcrLineData {
    pub(crate) text: String,
    pub(crate) score: f32,
    /// Detector quad corners, canvas pixels.
    pub(crate) bbox: [[f32; 2]; 4],
}

impl OcrLineData {
    pub(crate) fn new(text: impl Into<String>, score: f32, bbox: [[f32; 2]; 4]) -> Self {
        Self {
            text: text.into(),
            score,
            bbox,
        }
    }

    /// Axis-aligned bounds [min_x, min_y, max_x, max_y].
    pub(crate) fn bounds(&self) -> [f32; 4] {
        points_bounds(&self.bbox)
    }
}

/// One finished canvas run as streamed by the producer: the
/// merged lines plus the canvas metrics assembly needs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OcrUnit {
    pub(crate) index: usize,
    pub(crate) width: u32,
    pub(crate) margin_top: u32,
    pub(crate) lines: Vec<OcrLineData>,
}

/// One item on the producer-to-entity stream. A failure is
/// per-unit: it stages a tombstone for its index and never
/// discards sibling successes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OcrRunItem {
    Canvas(OcrUnit),
    Failed { index: usize, message: String },
}

/// One OCR canvas plan: a contiguous span of page content
/// (legacy ocr_canvas::RunPlan, ported verbatim).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OcrCanvasPlan {
    /// First page index covered (inclusive).
    pub(crate) page_start: usize,
    /// Last page index covered (inclusive).
    pub(crate) page_end: usize,
    /// Fraction [0, 1] of the stacked body this run covers.
    pub(crate) band: (f32, f32),
    /// Page whose content sits directly above the band, and
    /// that band as fractions of the page height.
    pub(crate) above: Option<(usize, (f32, f32))>,
    /// Same for the content directly below the band.
    pub(crate) below: Option<(usize, (f32, f32))>,
}

/// Splits a book into OCR runs by aspect ratio
/// (height/width). Ported verbatim from
/// ocr_canvas::plan_runs.
pub(crate) fn plan_runs(dims: &[(u32, u32)]) -> Vec<OcrCanvasPlan> {
    let ratio = |i: usize| dims[i].1 as f32 / dims[i].0.max(1) as f32;
    let combined = |i: usize, j: usize| {
        let width = dims[i].0.max(1) as f32;
        dims[i..=j]
            .iter()
            .map(|&(w, h)| h as f32 * width / w.max(1) as f32)
            .sum::<f32>()
            / width
    };

    let mut runs = Vec::new();
    let mut i = 0;
    while i < dims.len() {
        if ratio(i) > MAX_ASPECT_RATIO {
            let chunks = (ratio(i) / MAX_ASPECT_RATIO).ceil() as u32;
            for chunk in 0..chunks {
                let band = (
                    chunk as f32 / chunks as f32,
                    (chunk + 1) as f32 / chunks as f32,
                );
                let above = if chunk > 0 {
                    Some((i, ((chunk - 1) as f32 / chunks as f32, band.0)))
                } else {
                    i.checked_sub(1).map(|p| (p, (0.0, 1.0)))
                };
                let below = if chunk + 1 < chunks {
                    Some((i, (band.1, (chunk + 2) as f32 / chunks as f32)))
                } else {
                    (i + 1 < dims.len()).then(|| (i + 1, (0.0, 1.0)))
                };
                runs.push(OcrCanvasPlan {
                    page_start: i,
                    page_end: i,
                    band,
                    above,
                    below,
                });
            }
            i += 1;
        } else {
            let mut j = i;
            while j + 1 < dims.len()
                && ratio(j + 1) <= MAX_ASPECT_RATIO
                && combined(i, j) < MIN_ASPECT_RATIO
                && combined(i, j + 1) <= MAX_ASPECT_RATIO
            {
                j += 1;
            }
            runs.push(OcrCanvasPlan {
                page_start: i,
                page_end: j,
                band: (0.0, 1.0),
                above: i.checked_sub(1).map(|p| (p, (0.0, 1.0))),
                below: (j + 1 < dims.len()).then(|| (j + 1, (0.0, 1.0))),
            });
            i = j + 1;
        }
    }
    runs
}

/// One page input for building an OcrRunPlan snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OcrPageInput {
    pub(crate) image_id: ImageId,
    pub(crate) path: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The owned dispatch snapshot for one OCR run: canvas plans,
/// native page dims, and the per-page image ids and paths
/// (page index aligned). The producer captures its own clone
/// for canvas building; the entity keeps one for dedup and
/// commit routing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OcrRunPlan {
    pub(crate) plans: Vec<OcrCanvasPlan>,
    pub(crate) dims: Vec<(u32, u32)>,
    pub(crate) image_ids: Vec<ImageId>,
    pub(crate) page_paths: Vec<String>,
}

impl OcrRunPlan {
    /// Build the snapshot (plans included) from the ordered
    /// page inputs, the same collection order the legacy
    /// handle_start_ocr used for dims and paths.
    pub(crate) fn for_pages(pages: &[OcrPageInput]) -> Self {
        let dims: Vec<(u32, u32)> = pages.iter().map(|p| (p.width, p.height)).collect();
        let plans = plan_runs(&dims);
        Self {
            plans,
            dims,
            image_ids: pages.iter().map(|p| p.image_id).collect(),
            page_paths: pages.iter().map(|p| p.path.clone()).collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn total_runs(&self) -> usize {
        self.plans.len()
    }
}

/// One unit failure, retained after the run so the editor can
/// surface it per page. Test-only: production reports failures
/// through `OcrRunEvent::UnitFailed`.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OcrUnitFailure {
    pub(crate) index: usize,
    pub(crate) message: String,
}

/// Counter snapshot of the current/last run. The pipeline
/// progress weighting (issue #154) reads this shape.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OcrRunSummary {
    pub(crate) run_id: u64,
    pub(crate) total: usize,
    pub(crate) arrived: usize,
    pub(crate) next_commit: usize,
    pub(crate) committed_runs: usize,
    pub(crate) committed_entries: usize,
    pub(crate) failed_runs: usize,
    pub(crate) staged: usize,
}

/// Explicit run state. The previous outcome stays readable
/// after completion or failure; a new dispatch replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OcrRunStatus {
    Idle,
    Running {
        run_id: u64,
        total: usize,
        arrived: usize,
        committed_entries: usize,
        failed_runs: usize,
    },
    Completed {
        run_id: u64,
        committed_entries: usize,
        committed_runs: usize,
        failed_runs: usize,
        total: usize,
    },
    Failed {
        run_id: u64,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

impl Default for OcrRunStatus {
    fn default() -> Self {
        Self::Idle
    }
}

/// Semantic facts emitted by the run for owners that react
/// beyond redraws (status line, pipeline stages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OcrRunEvent {
    Started {
        run_id: u64,
        total: usize,
    },
    UnitCommitted {
        run_id: u64,
        index: usize,
        entries: usize,
    },
    UnitFailed {
        run_id: u64,
        index: usize,
        message: String,
    },
    Finished {
        run_id: u64,
        committed_entries: usize,
        committed_runs: usize,
        failed_runs: usize,
        total: usize,
    },
    Failed {
        run_id: u64,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

/// One staged inbox entry: a finished unit awaiting its
/// commit turn, or a failure tombstone advancing the cursor
/// past a gap (see module docs).
#[derive(Debug, Clone)]
enum StagedUnit {
    Canvas {
        width: u32,
        margin_top: u32,
        lines: Vec<OcrLineData>,
    },
    Failed(String),
}

/// The OCR-run entity owned by the project editor. Data-only
/// (no Render): the editor observes it for command policy and
/// reads its status/counters through the editor handle.
pub(crate) struct OcrRun {
    run_id: u64,
    status: OcrRunStatus,
    plan: Option<OcrRunPlan>,
    #[cfg(test)]
    failures: Vec<OcrUnitFailure>,
    /// Legacy ocr_staged: out-of-order arrivals waiting for
    /// their commit turn.
    staged: BTreeMap<usize, StagedUnit>,
    /// Legacy ocr_next_commit: the next run index to commit.
    next_commit: usize,
    arrived: usize,
    committed_runs: usize,
    committed_entries: usize,
    failed_runs: usize,
    /// Foreground consumer task handle. Dropping it cancels
    /// the consumer and drops the unit receiver.
    task: Option<Task<()>>,
    /// Producer cancel flag for the direct bridge path (the
    /// dispatched path shares the JobGuard flag instead).
    cancel_flag: Option<Arc<AtomicBool>>,
    /// Dispatch custody (dispatched path only): dropping
    /// either handle cancels the job in the dispatch service.
    job_guard: Option<JobGuard>,
    owner_registration: Option<OwnerRegistration>,
}

impl Default for OcrRun {
    fn default() -> Self {
        Self::new()
    }
}

impl OcrRun {
    pub(crate) fn new() -> Self {
        Self {
            run_id: 0,
            status: OcrRunStatus::Idle,
            plan: None,
            #[cfg(test)]
            failures: Vec::new(),
            staged: BTreeMap::new(),
            next_commit: 0,
            arrived: 0,
            committed_runs: 0,
            committed_entries: 0,
            failed_runs: 0,
            task: None,
            cancel_flag: None,
            job_guard: None,
            owner_registration: None,
        }
    }

    /// The current (or last) run id. Zero before the first
    /// dispatch; a result is current only while the run is
    /// Running under this id. Test-only reader.
    #[cfg(test)]
    pub(crate) fn run_id(&self) -> u64 {
        self.run_id
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> &OcrRunStatus {
        &self.status
    }

    /// Per-unit failures of the current/last dispatch.
    /// Test-only: production reports each failure as an event.
    #[cfg(test)]
    pub(crate) fn failures(&self) -> &[OcrUnitFailure] {
        &self.failures
    }

    /// Counter snapshot for progress weighting and status.
    pub(crate) fn counters(&self) -> OcrRunSummary {
        OcrRunSummary {
            run_id: self.run_id,
            total: self.plan.as_ref().map_or(0, |p| p.plans.len()),
            arrived: self.arrived,
            next_commit: self.next_commit,
            committed_runs: self.committed_runs,
            committed_entries: self.committed_entries,
            failed_runs: self.failed_runs,
            staged: self.staged.len(),
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, OcrRunStatus::Running { .. })
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    fn is_current(&self, run_id: u64) -> bool {
        matches!(self.status, OcrRunStatus::Running{run_id: current, ..} if current == run_id)
    }

    fn total_runs(&self) -> usize {
        self.plan.as_ref().map_or(0, |p| p.plans.len())
    }

    /// Reset run state for a new dispatch and mint its id.
    /// Returns None when a run is already in flight (the
    /// caller reports the busy state) or the plan covers no
    /// runs (recorded as a Failed status, mirroring the
    /// legacy "Open images first" refusal).
    fn begin(&mut self, plan: OcrRunPlan, cx: &mut Context<Self>) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        // Drop custody of any previous (terminal) run first:
        // dropping a stale JobGuard/registration is a no-op in
        // the dispatch service once its job finished.
        self.task = None;
        self.job_guard = None;
        self.owner_registration = None;
        self.cancel_flag = None;
        if plan.plans.is_empty() {
            let run_id = self.run_id;
            let message = "No pages to OCR.".to_string();
            self.plan = Some(plan);
            #[cfg(test)]
            self.failures.clear();
            self.staged.clear();
            self.next_commit = 0;
            self.arrived = 0;
            self.committed_runs = 0;
            self.committed_entries = 0;
            self.failed_runs = 0;
            self.status = OcrRunStatus::Failed {
                run_id,
                message: message.clone(),
            };
            cx.notify();
            cx.emit(OcrRunEvent::Failed { run_id, message });
            return None;
        }
        let run_id = self.mint_run_id();
        let total = plan.plans.len();
        self.plan = Some(plan);
        #[cfg(test)]
        self.failures.clear();
        self.staged.clear();
        self.next_commit = 0;
        self.arrived = 0;
        self.committed_runs = 0;
        self.committed_entries = 0;
        self.failed_runs = 0;
        self.status = OcrRunStatus::Running {
            run_id,
            total,
            arrived: 0,
            committed_entries: 0,
            failed_runs: 0,
        };
        cx.notify();
        cx.emit(OcrRunEvent::Started { run_id, total });
        Some(run_id)
    }

    /// Begin a run driven by a dedicated producer thread
    /// feeding the entity over a bridge channel. The producer
    /// owns the sender and the cancel flag: it should stop
    /// sending when the flag is set (cancel) and its sends
    /// fail once the consumer is dropped. Returns the new run
    /// id, or None when busy or the plan is empty. Test-only
    /// direct-bridge path; production uses `start_dispatched`.
    #[cfg(test)]
    pub(crate) fn start(
        &mut self,
        plan: OcrRunPlan,
        producer: impl FnOnce(BridgeSender<OcrRunItem>, Arc<AtomicBool>) + Send + 'static,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let run_id = self.begin(plan, cx)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let rx = spawn_thread_with_cancel(move |tx, flag| producer(tx, flag), cancel.clone());
        self.cancel_flag = Some(cancel);
        self.spawn_consumer(run_id, rx, model, cx);
        Some(run_id)
    }

    /// Begin a run submitted through the shell EngineDispatch
    /// (issue #148): the job takes queue weight/priority from
    /// the shared EngineQueue, the producer factory receives
    /// the popped job, the submit-time snapshot, the entity
    /// unit channel, and the dispatch cancel flag, and runs
    /// the blocking engine loop on a bridge thread. Returns
    /// the new run id, or None when busy or the plan is empty
    /// (in which case nothing is submitted).
    pub(crate) fn start_dispatched(
        &mut self,
        plan: OcrRunPlan,
        dispatch: &EngineDispatch,
        owner: OwnerId,
        snapshot: SettingsSnapshot,
        producer: impl FnOnce(QueuedJob, SettingsSnapshot, BridgeSender<OcrRunItem>, Arc<AtomicBool>)
        + Send
        + 'static,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let run_id = self.begin(plan, cx)?;
        let (unit_tx, unit_rx) = channel::<OcrRunItem>();
        // Owner sink intentionally ignores EngineOutcomes: the
        // threaded payload travels the unit channel above and
        // EngineOutcome carries no per-unit data. The
        // registration is held so dropping this run cancels
        // its queued/running job in the dispatch service.
        let registration =
            dispatch.register_owner(owner, cx.weak_entity(), |_run, _outcome, _cx| {});
        let (_job, guard) = dispatch.submit_threaded(
            cx,
            owner,
            JobKind::ocr_auto(),
            snapshot,
            move |job, snap, _outcome_tx, cancel| {
                producer(job, snap, unit_tx, cancel);
            },
        );
        self.cancel_flag = Some(guard.cancel_flag().clone());
        self.job_guard = Some(guard);
        self.owner_registration = Some(registration);
        self.spawn_consumer(run_id, unit_rx, model, cx);
        Some(run_id)
    }

    /// Spawn the foreground consumer draining one run stream.
    /// The loop ends when the producer channel closes, when a
    /// result is stale (this run was cancelled/superseded or
    /// already finalized), or when the entity is gone; channel
    /// close finalizes the run through on_stream_closed.
    fn spawn_consumer(
        &mut self,
        run_id: u64,
        mut rx: BridgeReceiver<OcrRunItem>,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) {
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Some(item) = rx.recv().await else {
                    break;
                };
                match this.update(cx, |run, cx| run.on_item(run_id, item, &model, cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
            let _ = this.update(cx, |run, cx| {
                run.on_stream_closed(run_id, &model, cx);
            });
        }));
    }

    /// Cancel the in-flight run, if any: set the producer
    /// flag, drop the consumer task and any dispatch custody
    /// (which cancels the queued/running job), and clear the
    /// staged inbox so any late result is stale.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(guard) = &self.job_guard {
            guard.cancel_flag().store(true, Ordering::SeqCst);
        }
        self.task = None;
        self.job_guard = None;
        self.owner_registration = None;
        self.cancel_flag = None;
        if let OcrRunStatus::Running { run_id, .. } = self.status {
            self.staged.clear();
            self.status = OcrRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(OcrRunEvent::Cancelled { run_id });
        }
    }

    fn sync_running_status(&mut self) {
        if let OcrRunStatus::Running {
            arrived,
            committed_entries,
            failed_runs,
            ..
        } = &mut self.status
        {
            *arrived = self.arrived;
            *committed_entries = self.committed_entries;
            *failed_runs = self.failed_runs;
        }
    }

    /// Apply one streamed item iff it belongs to the current
    /// run. Returns false for stale items (cancelled,
    /// superseded, or already finalized): nothing is touched.
    /// Accepted items stage, drain in order, and finalize the
    /// run once every unit has arrived.
    pub(crate) fn on_item(
        &mut self,
        run_id: u64,
        item: OcrRunItem,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_current(run_id) {
            return false;
        }
        let total = self.total_runs();
        match item {
            OcrRunItem::Canvas(unit) => {
                let index = unit.index;
                if index >= total {
                    // Out-of-range arrival: counted failed,
                    // never staged (legacy verbatim).
                    self.failed_runs += 1;
                    let message = format!("out-of-range run {index} (total {total})");
                    #[cfg(test)]
                    self.failures.push(OcrUnitFailure {
                        index,
                        message: message.clone(),
                    });
                    cx.emit(OcrRunEvent::UnitFailed {
                        run_id,
                        index,
                        message,
                    });
                    self.sync_running_status();
                    cx.notify();
                    return true;
                }
                if index < self.next_commit {
                    // Late duplicate of an already-committed
                    // unit: must not re-commit.
                    return true;
                }
                if !self.staged.contains_key(&index) {
                    self.arrived += 1;
                }
                // Duplicate arrival replaces the staged copy
                // (legacy verbatim) without double-counting.
                self.staged.insert(
                    index,
                    StagedUnit::Canvas {
                        width: unit.width,
                        margin_top: unit.margin_top,
                        lines: unit.lines,
                    },
                );
            }
            OcrRunItem::Failed { index, message } => {
                if index >= total {
                    self.failed_runs += 1;
                    #[cfg(test)]
                    self.failures.push(OcrUnitFailure {
                        index,
                        message: message.clone(),
                    });
                    cx.emit(OcrRunEvent::UnitFailed {
                        run_id,
                        index,
                        message,
                    });
                    self.sync_running_status();
                    cx.notify();
                    return true;
                }
                if index < self.next_commit {
                    return true;
                }
                if !self.staged.contains_key(&index) {
                    self.arrived += 1;
                }
                self.staged.insert(index, StagedUnit::Failed(message));
            }
        }
        self.drain_inbox(model, cx, false);
        if self.arrived >= total {
            // Stream complete: commit whatever is still staged
            // in order (the tail has no next unit, so it
            // dedups against committed state as-is).
            self.drain_inbox(model, cx, true);
            self.finalize(run_id, cx);
        } else {
            self.sync_running_status();
            cx.notify();
        }
        true
    }

    /// Finalize on producer channel close. Units that never
    /// arrived become failure tombstones so staged successes
    /// after the gap still commit in order. A no-op (false)
    /// when the run is no longer current.
    pub(crate) fn on_stream_closed(
        &mut self,
        run_id: u64,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_current(run_id) {
            return false;
        }
        let total = self.total_runs();
        if self.arrived < total {
            for index in 0..total {
                if index >= self.next_commit && !self.staged.contains_key(&index) {
                    self.staged.insert(
                        index,
                        StagedUnit::Failed("OCR stream ended before this run arrived".to_string()),
                    );
                }
            }
            self.arrived = total;
        }
        self.drain_inbox(model, cx, true);
        self.finalize(run_id, cx);
        true
    }

    fn finalize(&mut self, run_id: u64, cx: &mut Context<Self>) {
        if !self.is_current(run_id) {
            return;
        }
        // Dispatch custody is intentionally kept: the job
        // completes itself when its producer channel closes,
        // and dropping a finished guard is a no-op. Custody
        // drops on the next begin or cancel.
        self.staged.clear();
        self.sync_running_status();
        let total = self.total_runs();
        self.status = OcrRunStatus::Completed {
            run_id,
            committed_entries: self.committed_entries,
            committed_runs: self.committed_runs,
            failed_runs: self.failed_runs,
            total,
        };
        cx.notify();
        cx.emit(OcrRunEvent::Finished {
            run_id,
            committed_entries: self.committed_entries,
            committed_runs: self.committed_runs,
            failed_runs: self.failed_runs,
            total,
        });
    }

    /// Drain the staged inbox (legacy drain_ocr_inbox): commit
    /// the cursor unit only once the next unit has arrived,
    /// unless flush (stream end). Failure tombstones advance
    /// the cursor without committing.
    fn drain_inbox(&mut self, model: &Entity<ProjectModel>, cx: &mut Context<Self>, flush: bool) {
        loop {
            let total = self.total_runs();
            let next = self.next_commit;
            if next >= total {
                break;
            }
            if !self.staged.contains_key(&next) {
                break;
            }
            let is_last = next + 1 >= total;
            if !flush && !is_last && !self.staged.contains_key(&(next + 1)) {
                // Next unit has not arrived yet: hold current.
                break;
            }
            let Some(unit) = self.staged.remove(&next) else {
                break;
            };
            self.next_commit = next + 1;
            let run_id = self.run_id;
            match unit {
                StagedUnit::Failed(message) => {
                    self.failed_runs += 1;
                    #[cfg(test)]
                    self.failures.push(OcrUnitFailure {
                        index: next,
                        message: message.clone(),
                    });
                    cx.emit(OcrRunEvent::UnitFailed {
                        run_id,
                        index: next,
                        message,
                    });
                }
                StagedUnit::Canvas {
                    width,
                    margin_top,
                    lines,
                } => match self.dedup_and_commit_current(next, width, margin_top, lines, model, cx)
                {
                    Ok(entries) => {
                        self.committed_runs += 1;
                        self.committed_entries += entries;
                        cx.emit(OcrRunEvent::UnitCommitted {
                            run_id,
                            index: next,
                            entries,
                        });
                    }
                    Err(reason) => {
                        self.failed_runs += 1;
                        #[cfg(test)]
                        self.failures.push(OcrUnitFailure {
                            index: next,
                            message: reason.clone(),
                        });
                        cx.emit(OcrRunEvent::UnitFailed {
                            run_id,
                            index: next,
                            message: reason,
                        });
                    }
                },
            }
        }
    }

    /// Dedup and commit one canvas unit (legacy
    /// dedup_and_commit_current): dedup the unit lines against
    /// the committed entries of the page above, delete the
    /// committed copies a fuller re-detection evicted, then
    /// distribute and append per page in one model update.
    /// Returns the number of entries committed.
    fn dedup_and_commit_current(
        &mut self,
        index: usize,
        width: u32,
        margin_top: u32,
        lines: Vec<OcrLineData>,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let (plans, dims, image_ids) = {
            let plan = self.plan.as_ref().expect("running run has a plan");
            (
                plan.plans.clone(),
                plan.dims.clone(),
                plan.image_ids.clone(),
            )
        };
        let Some(run) = plans.get(index).copied() else {
            return Err(format!("no canvas plan for run {index}"));
        };
        let run_dims: Vec<(usize, u32, u32)> = (run.page_start..=run.page_end)
            .filter_map(|i| dims.get(i).map(|&(w, h)| (i, w, h)))
            .collect();
        if run_dims.is_empty() {
            return Err(format!("run {index} covers no known pages"));
        }
        // App-owned dedup against committed entries of the page
        // above: overlaps resolve fuller-wins.
        let outcome = match dedup_target_for(index, &plans, &dims) {
            Some((page, offset)) => match image_ids.get(page) {
                Some(&image_id) => {
                    let (prev, prev_width) = {
                        let model_ref = model.read(cx);
                        let project = model_ref.project();
                        let prev: Vec<(EntryId, String, Quad)> = project
                            .all_for(image_id)
                            .map(|entry| (entry.id, entry.text.clone(), entry.quad))
                            .collect();
                        let prev_width =
                            project.image(image_id).map(|m| m.width as u32).unwrap_or(0);
                        (prev, prev_width)
                    };
                    dedup_with_previous(lines, &prev, prev_width, offset, width, margin_top)
                }
                None => DedupOutcome {
                    kept: lines,
                    drop_prev: Vec::new(),
                },
            },
            None => DedupOutcome {
                kept: lines,
                drop_prev: Vec::new(),
            },
        };
        let per_page = distribute(outcome.kept, &run_dims, run.band, margin_top);
        let drop_prev = outcome.drop_prev;
        let committed = model.update(cx, |model, cx| {
            let mut committed = 0;
            for id in &drop_prev {
                model.delete_entry(*id, cx);
            }
            for (page, entries) in per_page {
                let Some(&image_id) = image_ids.get(page) else {
                    continue;
                };
                if let Some(ids) = model.append_ocr_for_image(image_id, entries, cx) {
                    committed += ids.len();
                }
            }
            committed
        });
        Ok(committed)
    }
}

impl EventEmitter<OcrRunEvent> for OcrRun {}

/// AABBs of raw quad points as [min_x, min_y, max_x, max_y].
fn points_bounds(points: &[[f32; 2]; 4]) -> [f32; 4] {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for point in points {
        min_x = min_x.min(point[0]);
        min_y = min_y.min(point[1]);
        max_x = max_x.max(point[0]);
        max_y = max_y.max(point[1]);
    }
    [min_x, min_y, max_x, max_y]
}

/// Area of an AABB (zero for degenerate boxes).
fn area(bounds: [f32; 4]) -> f32 {
    (bounds[2] - bounds[0]).max(0.0) * (bounds[3] - bounds[1]).max(0.0)
}

/// The more complete of two captures of the same bubble.
fn merge_texts(winner: &str, loser: &str) -> String {
    if winner.contains(loser) && !loser.is_empty() {
        winner.to_string()
    } else if loser.contains(winner) && !winner.is_empty() {
        loser.to_string()
    } else {
        winner.to_string()
    }
}

/// App-side dedup target for one run (legacy
/// dedup_target_for): chunk splits of one tall page dedup
/// against the same page at the band top edge; whole-page
/// runs dedup against the previous page full height. None
/// for the very first run.
pub(crate) fn dedup_target_for(
    index: usize,
    plans: &[OcrCanvasPlan],
    dims: &[(u32, u32)],
) -> Option<(usize, u32)> {
    let run = *plans.get(index)?;
    if run.band.0 > 0.0 {
        let h = dims.get(run.page_start)?.1;
        Some((run.page_start, (run.band.0 * h as f32).round() as u32))
    } else {
        let p = run.page_start.checked_sub(1)?;
        Some((p, dims.get(p)?.1))
    }
}

/// Outcome of dedup_with_previous (legacy).
pub(crate) struct DedupOutcome {
    /// Lines that survived dedup.
    pub(crate) kept: Vec<OcrLineData>,
    /// Committed entries a fuller re-detection evicted.
    pub(crate) drop_prev: Vec<EntryId>,
}

/// Deduplicates one run lines against the committed entries
/// of the content directly above the run (legacy
/// dedup_with_previous, ported verbatim onto OcrLineData):
/// each overlapping line is compared by captured area, the
/// fuller capture wins, ties within 10 percent favor the
/// committed copy.
pub(crate) fn dedup_with_previous(
    lines: Vec<OcrLineData>,
    prev: &[(EntryId, String, Quad)],
    prev_width: u32,
    prev_offset: u32,
    cur_width: u32,
    margin_top: u32,
) -> DedupOutcome {
    if prev.is_empty() || prev_width == 0 || cur_width == 0 {
        return DedupOutcome {
            kept: lines,
            drop_prev: Vec::new(),
        };
    }
    let scale = cur_width as f32 / prev_width as f32;
    let mapped: Vec<(EntryId, &str, [f32; 4])> = prev
        .iter()
        .map(|(id, text, quad)| {
            let [min_x, min_y, max_x, max_y] = quad.bounds();
            (
                *id,
                text.as_str(),
                [
                    min_x * scale,
                    (min_y - prev_offset as f32) * scale + margin_top as f32,
                    max_x * scale,
                    (max_y - prev_offset as f32) * scale + margin_top as f32,
                ],
            )
        })
        .collect();
    let mut kept = Vec::with_capacity(lines.len());
    let mut drop_prev = Vec::new();
    for mut line in lines {
        let bounds = line.bounds();
        // A couple of pixels of slack absorbs OCR jitter.
        let padded = [
            bounds[0] - 2.0,
            bounds[1] - 2.0,
            bounds[2] + 2.0,
            bounds[3] + 2.0,
        ];
        let hits: Vec<usize> = mapped
            .iter()
            .enumerate()
            .filter(|(_, (_, _, p))| {
                !(p[2] < padded[0] || p[0] > padded[2] || p[3] < padded[1] || p[1] > padded[3])
            })
            .map(|(i, _)| i)
            .collect();
        if hits.is_empty() {
            kept.push(line);
            continue;
        }
        let line_area = area(bounds);
        let wins = hits.iter().all(|&h| {
            let prev_area = area(mapped[h].2);
            line_area > prev_area && line_area - prev_area > 0.1 * line_area
        });
        if wins {
            for &h in &hits {
                line.text = merge_texts(&line.text, mapped[h].1);
                drop_prev.push(mapped[h].0);
            }
            kept.push(line);
        }
        // Otherwise the committed copy stands: drop the line.
    }
    drop_prev.sort();
    drop_prev.dedup();
    DedupOutcome { kept, drop_prev }
}

/// Maps merged OCR lines over the stitched canvas back to
/// per-page entries in each page native pixel space (legacy
/// ocr_canvas::distribute, ported verbatim onto
/// OcrLineData). Entries above the body belong to the band
/// above; entries past the run bottom edge are dropped for
/// the next run to own.
pub(crate) fn distribute(
    lines: Vec<OcrLineData>,
    pages: &[(usize, u32, u32)],
    band: (f32, f32),
    margin_top: u32,
) -> Vec<(usize, Vec<NewEntry>)> {
    if pages.is_empty() {
        return Vec::new();
    }
    let width = pages[0].1.max(1) as f32;
    let scaled: Vec<(f32, f32)> = pages
        .iter()
        .map(|(_, w, h)| {
            let scale = *w as f32 / width;
            (scale, *h as f32 * scale)
        })
        .collect();
    let offset = |t: usize| scaled[..t].iter().map(|(_, h)| h).sum::<f32>();
    let total: f32 = scaled.iter().map(|(_, h)| h).sum();
    let band_top = band.0 * total;
    let band_bottom = band.1 * total;
    let boundary = margin_top as f32 + (band_bottom - band_top).round();
    let page_at = |y: f32| -> usize {
        scaled
            .iter()
            .enumerate()
            .position(|(t, (_, h))| y >= offset(t) && y < offset(t) + h)
            .unwrap_or(pages.len() - 1)
    };

    let mut per_page: Vec<Vec<NewEntry>> = vec![Vec::new(); pages.len()];
    for line in lines {
        let bounds = line.bounds();
        if bounds[3] > boundary {
            // Past the run bottom edge: the next run owns it.
            continue;
        }
        let (target, dy) = if bounds[1] < margin_top as f32 {
            let t = page_at(band_top);
            (t, (band_top - offset(t) - margin_top as f32) * scaled[t].0)
        } else {
            let t = page_at(bounds[1] - margin_top as f32);
            (
                t,
                ((band_top - offset(t)).max(0.0) - margin_top as f32 - offset(t)) * scaled[t].0,
            )
        };
        let scale = scaled[target].0;
        per_page[target].push(NewEntry {
            source: EntrySource::AutoOcr,
            text: line.text,
            score: line.score,
            quad: Quad {
                points: line.bbox.map(|[x, y]| [x * scale, y * scale + dy]),
            }
            .snap_if_near_upright()
            .inflate(OCR_QUAD_PAD),
        });
    }

    per_page
        .into_iter()
        .enumerate()
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(t, entries)| (pages[t].0, entries))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use easyscanlate_engine_pool::OwnerId;
    use easyscanlate_model::{EntrySource, NewEntry, Project, Quad};
    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::features::project::model::ProjectModel;
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::settings_state::SettingsSnapshot;
    use crate::shell::services::EngineHandle;

    fn line(text: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> OcrLineData {
        OcrLineData::new(text, 0.9, [[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
    }

    fn unit(index: usize, width: u32, margin_top: u32, lines: Vec<OcrLineData>) -> OcrRunItem {
        OcrRunItem::Canvas(OcrUnit {
            index,
            width,
            margin_top,
            lines,
        })
    }

    /// Model with one image per (width, height); returns the
    /// model, the run entity, image ids, and plan inputs.
    fn setup(
        cx: &mut TestAppContext,
        dims: &[(u32, u32)],
    ) -> (
        Entity<ProjectModel>,
        Entity<OcrRun>,
        Vec<ImageId>,
        Vec<OcrPageInput>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let mut image_ids = Vec::new();
        let mut pages = Vec::new();
        for (i, &(w, h)) in dims.iter().enumerate() {
            let path = format!("page{i}.png");
            let image_id = model.update(cx, |model, cx| {
                model.add_image(path.clone(), w as f32, h as f32, cx)
            });
            image_ids.push(image_id);
            pages.push(OcrPageInput {
                image_id,
                path,
                width: w,
                height: h,
            });
        }
        let run = cx.new(|_| OcrRun::new());
        (model, run, image_ids, pages)
    }

    fn begin(cx: &mut TestAppContext, run: &Entity<OcrRun>, plan: OcrRunPlan) -> u64 {
        run.update(cx, |run, cx| run.begin(plan, cx))
            .expect("run began")
    }

    fn feed(
        cx: &mut TestAppContext,
        run: &Entity<OcrRun>,
        run_id: u64,
        item: OcrRunItem,
        model: &Entity<ProjectModel>,
    ) -> bool {
        run.update(cx, |run, cx| run.on_item(run_id, item, model, cx))
    }

    fn texts(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        image_id: ImageId,
    ) -> Vec<String> {
        model.update(cx, |model, _cx| {
            model
                .project()
                .visible_for(image_id)
                .map(|e| e.text.clone())
                .collect()
        })
    }

    fn status(cx: &mut TestAppContext, run: &Entity<OcrRun>) -> OcrRunStatus {
        run.update(cx, |run, _cx| run.status().clone())
    }

    #[gpui_kit::test]
    fn ordering_holds_current_until_next_arrives_then_commits_in_order(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        assert_eq!(plan.total_runs(), 2);
        let run_id = begin(cx, &run, plan);

        // Next unit arrives first: it stages, nothing commits.
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(1, 100, 0, vec![line("second page", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[0]), Vec::<String>::new());
        assert_eq!(texts(cx, &model, images[1]), Vec::<String>::new());
        let counters = run.update(cx, |run, _cx| run.counters());
        assert_eq!(counters.arrived, 1);
        assert_eq!(counters.committed_runs, 0);
        assert_eq!(counters.staged, 1);

        // Current arrives: both drain in order (0 commits
        // because next is present; 1 is last).
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("first page", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[0]), vec!["first page".to_string()]);
        assert_eq!(
            texts(cx, &model, images[1]),
            vec!["second page".to_string()]
        );
        assert_eq!(
            status(cx, &run),
            OcrRunStatus::Completed {
                run_id,
                committed_entries: 2,
                committed_runs: 2,
                failed_runs: 0,
                total: 2,
            }
        );
        // Late duplicate after finalize is stale: rejected,
        // never re-committed.
        assert!(!feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("again", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[0]), vec!["first page".to_string()]);
    }

    #[gpui_kit::test]
    fn ordering_holds_first_unit_when_only_it_arrived(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let run_id = begin(cx, &run, OcrRunPlan::for_pages(&pages));
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("held", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        // Wait-for-next rule: not committed yet.
        assert_eq!(texts(cx, &model, images[0]), Vec::<String>::new());
        assert!(matches!(status(cx, &run), OcrRunStatus::Running { .. }));

        // Stream close flushes the staged tail.
        let closed = run.update(cx, |run, cx| run.on_stream_closed(run_id, &model, cx));
        assert!(closed);
        assert_eq!(texts(cx, &model, images[0]), vec!["held".to_string()]);
        // The never-arrived second unit is a recorded failure.
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].index, 1);
        assert!(matches!(
            status(cx, &run),
            OcrRunStatus::Completed { failed_runs: 1, .. }
        ));
    }

    #[gpui_kit::test]
    fn duplicate_arrival_replaces_staged_copy(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let run_id = begin(cx, &run, OcrRunPlan::for_pages(&pages));
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("stale copy", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("replacement", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        let counters = run.update(cx, |run, _cx| run.counters());
        assert_eq!(counters.arrived, 1, "duplicate does not double-count");
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(1, 100, 0, vec![line("tail", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(
            texts(cx, &model, images[0]),
            vec!["replacement".to_string()]
        );
        assert_eq!(texts(cx, &model, images[1]), vec!["tail".to_string()]);
    }

    /// One tall page split into two chunk runs, with a
    /// committed entry straddling the band boundary.
    fn chunk_setup(
        cx: &mut TestAppContext,
    ) -> (Entity<ProjectModel>, Entity<OcrRun>, ImageId, OcrRunPlan) {
        let (model, run, images, pages) = setup(cx, &[(100, 800)]);
        let plan = OcrRunPlan::for_pages(&pages);
        assert_eq!(plan.total_runs(), 2, "tall page splits into chunks");
        let existing = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    images[0],
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "old bubble".to_string(),
                        score: 0.8,
                        quad: Quad::from_xyxy(10.0, 380.0, 60.0, 420.0),
                    }],
                    cx,
                )
            })
            .expect("existing entry appended");
        assert_eq!(existing.len(), 1);
        (model, run, images[0], plan)
    }

    #[gpui_kit::test]
    fn dedup_fuller_redetection_evicts_committed_copy(cx: &mut TestAppContext) {
        let (model, run, image, plan) = chunk_setup(cx);
        let run_id = begin(cx, &run, plan);
        // Chunk 0 (no dedup target content of its own), then
        // chunk 1 whose top margin re-detects the boundary
        // bubble bigger: mapped previous quad is y 80..120 at
        // margin_top 100, the line y 70..130 wins by area.
        assert!(feed(cx, &run, run_id, unit(0, 100, 0, vec![]), &model));
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(
                1,
                100,
                100,
                vec![line("old bubble fuller", 10.0, 70.0, 60.0, 130.0)],
            ),
            &model,
        ));
        assert_eq!(
            texts(cx, &model, image),
            vec!["old bubble fuller".to_string()],
            "fuller capture evicts the committed copy exactly once"
        );
        let counters = run.update(cx, |run, _cx| run.counters());
        assert_eq!(counters.failed_runs, 0);
        assert_eq!(counters.committed_runs, 2);
    }

    #[gpui_kit::test]
    fn dedup_tie_keeps_committed_copy(cx: &mut TestAppContext) {
        let (model, run, image, plan) = chunk_setup(cx);
        let run_id = begin(cx, &run, plan);
        assert!(feed(cx, &run, run_id, unit(0, 100, 0, vec![]), &model));
        // Smaller re-detection (y 85..115 vs committed mapped
        // y 80..120): dropped, committed copy stands.
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(
                1,
                100,
                100,
                vec![line("old bubble", 10.0, 85.0, 60.0, 115.0)],
            ),
            &model,
        ));
        assert_eq!(texts(cx, &model, image), vec!["old bubble".to_string()]);
        let counters = run.update(cx, |run, _cx| run.counters());
        assert_eq!(counters.committed_runs, 2);
        assert_eq!(counters.committed_entries, 0);
        assert_eq!(counters.failed_runs, 0);
    }

    #[gpui_kit::test]
    fn unit_failure_does_not_discard_successes(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        assert_eq!(plan.total_runs(), 3);
        let run_id = begin(cx, &run, plan);
        assert!(feed(
            cx,
            &run,
            run_id,
            OcrRunItem::Failed {
                index: 1,
                message: "boom".to_string(),
            },
            &model,
        ));
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(0, 100, 0, vec![line("page zero", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        // Cursor advanced past the tombstone once unit 1 is
        // known-failed and unit 0 drained behind it.
        assert_eq!(texts(cx, &model, images[0]), vec!["page zero".to_string()]);
        assert!(feed(
            cx,
            &run,
            run_id,
            unit(2, 100, 0, vec![line("page two", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[1]), Vec::<String>::new());
        assert_eq!(texts(cx, &model, images[2]), vec!["page two".to_string()]);
        assert_eq!(
            status(cx, &run),
            OcrRunStatus::Completed {
                run_id,
                committed_entries: 2,
                committed_runs: 2,
                failed_runs: 1,
                total: 3,
            }
        );
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].index, 1);
        assert_eq!(failures[0].message, "boom");
    }

    #[gpui_kit::test]
    fn cancel_ignores_late_results_and_restart_rejects_stale_run(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let first_plan = OcrRunPlan::for_pages(&pages);
        let first = begin(cx, &run, first_plan.clone());
        assert!(feed(
            cx,
            &run,
            first,
            unit(0, 100, 0, vec![line("held", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(status(cx, &run), OcrRunStatus::Cancelled { run_id: first });
        let counters = run.update(cx, |run, _cx| run.counters());
        assert_eq!(counters.staged, 0, "cancel clears the inbox");

        // Late results for the cancelled run touch nothing.
        assert!(!feed(
            cx,
            &run,
            first,
            unit(1, 100, 0, vec![line("late", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert!(!feed(
            cx,
            &run,
            first,
            unit(0, 100, 0, vec![line("late", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[0]), Vec::<String>::new());
        assert_eq!(texts(cx, &model, images[1]), Vec::<String>::new());

        // A fresh run mints a new id; the old run stays stale.
        let second = begin(cx, &run, first_plan);
        assert_ne!(first, second);
        assert!(!feed(
            cx,
            &run,
            first,
            unit(0, 100, 0, vec![line("stale", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert!(feed(
            cx,
            &run,
            second,
            unit(0, 100, 0, vec![line("fresh zero", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert!(feed(
            cx,
            &run,
            second,
            unit(1, 100, 0, vec![line("fresh one", 10.0, 10.0, 60.0, 30.0)]),
            &model,
        ));
        assert_eq!(texts(cx, &model, images[0]), vec!["fresh zero".to_string()]);
        assert_eq!(texts(cx, &model, images[1]), vec!["fresh one".to_string()]);
    }

    #[gpui_kit::test]
    fn busy_run_rejects_second_begin_and_empty_plan_fails(cx: &mut TestAppContext) {
        let (model, run, _images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        let run_id = begin(cx, &run, plan.clone());
        let second = run.update(cx, |run, cx| run.begin(plan.clone(), cx));
        assert_eq!(second, None);
        assert_eq!(run.update(cx, |run, _cx| run.run_id()), run_id);
        run.update(cx, |run, cx| run.cancel(cx));

        let empty = OcrRunPlan {
            plans: Vec::new(),
            dims: Vec::new(),
            image_ids: Vec::new(),
            page_paths: Vec::new(),
        };
        let refused = run.update(cx, |run, cx| run.begin(empty, cx));
        assert_eq!(refused, None);
        assert!(matches!(status(cx, &run), OcrRunStatus::Failed { .. }));
        let _ = model;
    }

    #[gpui_kit::test]
    fn threaded_fake_engine_streams_out_of_order_units(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let started = run.update(cx, |run, cx| {
            run.start(
                plan,
                move |tx, cancel| {
                    // Fake engine: units finish out of order.
                    for item in [
                        unit(1, 100, 0, vec![line("thread two", 10.0, 10.0, 60.0, 30.0)]),
                        unit(0, 100, 0, vec![line("thread one", 10.0, 10.0, 60.0, 30.0)]),
                    ] {
                        if cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        let _ = tx.send(item);
                    }
                    // Deterministic test-scheduler handoff
                    // (issue #148 pattern): drop the sender and
                    // signal completion before the consumer is
                    // ever polled, so no cross-thread wake is
                    // registered.
                    drop(tx);
                    let _ = done_tx.send(());
                },
                model.clone(),
                cx,
            )
        });
        let run_id = started.expect("streamed run started");
        done_rx.recv().expect("producer finished");
        cx.run_until_parked();
        assert_eq!(texts(cx, &model, images[0]), vec!["thread one".to_string()]);
        assert_eq!(texts(cx, &model, images[1]), vec!["thread two".to_string()]);
        assert_eq!(
            status(cx, &run),
            OcrRunStatus::Completed {
                run_id,
                committed_entries: 2,
                committed_runs: 2,
                failed_runs: 0,
                total: 2,
            }
        );
    }

    #[gpui_kit::test]
    fn threaded_cancel_stops_producer_and_ignores_late(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        let (sent_tx, sent_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let started = run.update(cx, |run, cx| {
            run.start(
                plan,
                move |tx, cancel| {
                    let _ = tx.send(unit(
                        0,
                        100,
                        0,
                        vec![line("held by cancel", 10.0, 10.0, 60.0, 30.0)],
                    ));
                    let _ = sent_tx.send(());
                    // Park until the entity cancels us: the
                    // flag is the producer loop cue.
                    while !cancel.load(Ordering::SeqCst) {
                        std::thread::park_timeout(Duration::from_millis(1));
                    }
                    drop(tx);
                    let _ = done_tx.send(());
                },
                model.clone(),
                cx,
            )
        });
        let run_id = started.expect("run started");
        sent_rx.recv().expect("producer sent its unit");
        cx.run_until_parked();
        // Held by the wait-for-next rule.
        assert_eq!(texts(cx, &model, images[0]), Vec::<String>::new());

        run.update(cx, |run, cx| run.cancel(cx));
        done_rx.recv().expect("producer observed cancel");
        cx.run_until_parked();
        assert_eq!(status(cx, &run), OcrRunStatus::Cancelled { run_id });
        assert_eq!(texts(cx, &model, images[0]), Vec::<String>::new());
        assert_eq!(texts(cx, &model, images[1]), Vec::<String>::new());
    }

    #[gpui_kit::test]
    fn dispatched_fake_engine_commits_and_frees_the_pool_slot(cx: &mut TestAppContext) {
        let (model, run, images, pages) = setup(cx, &[(100, 200), (100, 200)]);
        let plan = OcrRunPlan::for_pages(&pages);
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let snapshot = SettingsSnapshot::new(easyscanlate_settings::Settings::default());
        let (sent_tx, sent_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished_in_producer = finished.clone();
        let started = run.update(cx, |run, cx| {
            run.start_dispatched(
                plan,
                &dispatch,
                OwnerId(9),
                snapshot,
                move |_job, _snap, tx, _cancel| {
                    for item in [
                        unit(
                            0,
                            100,
                            0,
                            vec![line("dispatched zero", 10.0, 10.0, 60.0, 30.0)],
                        ),
                        unit(
                            1,
                            100,
                            0,
                            vec![line("dispatched one", 10.0, 10.0, 60.0, 30.0)],
                        ),
                    ] {
                        let _ = tx.send(item);
                    }
                    let _ = sent_tx.send(());
                    // Hold the sender open until the test
                    // releases us: the test executor must never
                    // poll either consumer while the producer
                    // thread can still drop a sender (the GPUI
                    // test scheduler panics on cross-thread
                    // wakes, issue #148 pattern).
                    let _ = release_rx.recv();
                    finished_in_producer.store(true, Ordering::SeqCst);
                },
                model.clone(),
                cx,
            )
        });
        let run_id = started.expect("dispatched run started");
        sent_rx.recv().expect("producer sent its units");
        release_tx.send(()).expect("release producer");
        for _ in 0..5_000 {
            if finished.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(finished.load(Ordering::SeqCst), "producer returned");
        // Let the producer thread drop its senders and exit
        // before the first executor poll: both consumers then
        // drain ready items and the closed outcome channel,
        // with no parked-then-woken task.
        std::thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(
            texts(cx, &model, images[0]),
            vec!["dispatched zero".to_string()]
        );
        assert_eq!(
            texts(cx, &model, images[1]),
            vec!["dispatched one".to_string()]
        );
        assert_eq!(
            status(cx, &run),
            OcrRunStatus::Completed {
                run_id,
                committed_entries: 2,
                committed_runs: 2,
                failed_runs: 0,
                total: 2,
            }
        );
        // The dispatch slot completed when the producer
        // channel closed: no weight leaks.
        let pool = handle.lock();
        assert_eq!(pool.queue.used_weight(), 0);
        assert_eq!(pool.queue.pending_len(), 0);
    }
    #[test]
    fn plan_runs_port_matches_legacy_shapes() {
        // In-range pages stay alone.
        let runs = plan_runs(&[(800, 3000), (800, 2400), (800, 4800)]);
        assert_eq!(runs.len(), 3);
        assert_eq!((runs[0].page_start, runs[0].page_end), (0, 0));
        // Short pages stitch until the minimum ratio.
        let runs = plan_runs(&[(800, 1200), (800, 1400), (800, 3200)]);
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].page_start, runs[0].page_end), (0, 1));
        // Tall page splits into equal chunks.
        let runs = plan_runs(&[(800, 8000)]);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].band, (0.0, 0.5));
        assert_eq!(runs[1].band, (0.5, 1.0));
    }

    #[test]
    fn distribute_drops_lines_past_the_bottom_edge() {
        let out = distribute(
            vec![
                line("inside", 10.0, 10.0, 60.0, 30.0),
                line("below", 10.0, 190.0, 60.0, 220.0),
            ],
            &[(0, 100, 200)],
            (0.0, 1.0),
            0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 0);
        assert_eq!(out[0].1.len(), 1);
        assert_eq!(out[0].1[0].text, "inside");
    }
}
