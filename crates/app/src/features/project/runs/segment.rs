//! SegmentRun: the owned SFX-filter run entity (issue #150,
//! plan sections 4.2 and 6.1).
//!
//! One segment run at a time per editor. A dispatch snapshots
//! everything the work needs from the project (per-page path,
//! native dims, and visible OCR boxes, mirroring the legacy
//! snapshot in src/app/segment.rs) plus the submit-time
//! settings snapshot (ADR-0001 D7), mints a run id, registers
//! with the EngineDispatch service as a JobKind::Segment owner
//! (weight 4, legacy queue parity), and submits a threaded job.
//! The producer thread reuses the pool-cached segment engine
//! (building and caching it on a miss, like legacy
//! handle_engine_ready), runs one grid at a time through
//! engine_pool::run_segment_grid - the unchanged pool body -
//! and streams each grid outcome back over the bridge. Grid
//! payloads ride the run-owned inbox the producer and the
//! dispatch sink share: the producer pushes a grid result
//! before sending its UnitFinished wake, so delivery order is
//! the producer order and the sink pops exactly one result per
//! wake. EngineOutcome itself stays the pool's payload-free
//! envelope (issue #148).
//!
//! Per-unit commit is the legacy handle_stream_run logic:
//! a finished grid soft-deletes its entries through
//! ProjectModel::delete_entry in one coherent model update
//! (page indexes outside the snapshotted page count are
//! skipped for the delete but still counted, exactly as
//! legacy counted them), one grid's failure increments the
//! failed counter and never drops its siblings, and the run
//! finishes at zero pending with the legacy final status
//! strings. A fatal stream failure counts every remaining
//! grid as failed and finishes once (legacy
//! handle_stream_failed). The dispatch service reports a
//! producer that returns or panics before the last grid as
//! EngineOutcome::StreamClosed, so a closed channel with
//! grids still pending takes this path instead of leaving the
//! run Running forever. Cancel drops the dispatch guard and
//! registration: the producer flag stops the loop between
//! grids, queued/running weight is freed by the dispatch
//! service, and any late outcome is stale-rejected by run id.
//!
//! Skip rules are legacy start_segment_filter parity: a busy
//! run, an empty page list, auto_sfx_filter off (read from
//! the submit snapshot), or an empty grid plan starts
//! nothing and touches no status. Without the segment
//! feature the build has no engine at all and start is a
//! no-op, matching legacy's Task::none feature-off path.
//! Pipeline chaining after finish is issue #154's job; this
//! entity knows nothing about it. Legacy Iced untouched.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[cfg(feature = "segment")]
use easyscanlate_engine_pool::segment::Engine as SegmentEngine;
#[cfg(feature = "segment")]
use easyscanlate_engine_pool::segment::grid::plan_grids;
#[cfg(feature = "segment")]
use easyscanlate_engine_pool::{BuiltEngine, run_segment_grid};
use easyscanlate_engine_pool::{EngineOutcome, JobKind, OwnerId};
use easyscanlate_model::EntryId;
use gpui_kit::{Context, Entity, EventEmitter};

use super::super::model::ProjectModel;
use crate::services::engine_dispatch::{EngineDispatch, JobGuard, OwnerRegistration};
use crate::settings_state::SettingsSnapshot;

/// One page's dispatch snapshot, captured on the foreground
/// from the project exactly like legacy start_segment_filter:
/// the image path, its native dims, and its visible OCR
/// entries as (page-space bounds, EntryId) pairs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SegmentPageInput {
    pub(crate) path: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) ocr_boxes: Vec<([f32; 4], EntryId)>,
}

/// One finished grid, as the pool body returns it:
/// (grid index, this grid's (page index, EntryId) deletions).
/// A grid failure is Err per unit (legacy SegmentStreamItem).
pub(crate) type SegmentGridOutcome = Result<(usize, Vec<(usize, EntryId)>), String>;

type SegmentInbox = Arc<Mutex<VecDeque<SegmentGridOutcome>>>;

/// Explicit run state. Counters stay readable after completion
/// or failure; a new dispatch resets them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum SegmentRunStatus {
    #[default]
    Idle,
    Running {
        run_id: u64,
        total: usize,
    },
    Completed {
        run_id: u64,
        removed: usize,
        failed: usize,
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

/// Semantic facts emitted by the run for owners that react
/// beyond redraws (status line, pipeline chaining in #154).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SegmentRunEvent {
    Started {
        run_id: u64,
        total: usize,
    },
    GridFinished {
        run_id: u64,
        done: usize,
        total: usize,
        removed: usize,
        failed: usize,
    },
    Finished {
        run_id: u64,
        removed: usize,
        failed: usize,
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

/// Legacy intermediate status line (handle_stream_run).
fn intermediate_status(
    done: usize,
    total: usize,
    removed: usize,
    failed: usize,
    current_error: Option<&str>,
) -> String {
    match (failed > 0, current_error) {
        (true, Some(e)) => format!(
            "Filtering SFX: {done} of {total} grid(s) done, {removed} removed, {failed} failed (last: {e})."
        ),
        (true, None) => format!(
            "Filtering SFX: {done} of {total} grid(s) done, {removed} removed, {failed} failed."
        ),
        (false, _) => {
            format!("Filtering SFX: {done} of {total} grid(s) done, {removed} removed.")
        }
    }
}

/// Legacy final status line (handle_stream_run at pending 0).
fn final_status(
    removed: usize,
    failed: usize,
    total: usize,
    current_error: Option<&str>,
) -> String {
    if failed > 0 {
        match current_error {
            Some(e) => format!(
                "SFX filter: {removed} removed, {failed} of {total} grid(s) failed (last: {e})."
            ),
            None => {
                format!("SFX filter: {removed} removed, {failed} of {total} grid(s) failed.")
            }
        }
    } else if removed > 0 {
        format!("SFX filter removed {removed} entry(s).")
    } else {
        "SFX filter: no entries removed.".to_string()
    }
}

/// The SFX-filter run entity owned by the project editor.
/// Data-only (no Render): the editor observes it for the
/// filtering flag and status, and the pipeline (#154) reads
/// its counters through the editor handle.
pub(crate) struct SegmentRun {
    run_id: u64,
    status: SegmentRunStatus,
    page_count: usize,
    total: usize,
    pending: usize,
    removed: usize,
    failed: usize,
    last_error: Option<String>,
    model: Option<Entity<ProjectModel>>,
    inbox: Option<SegmentInbox>,
    job_id: Option<u64>,
    registration: Option<OwnerRegistration>,
    job_guard: Option<JobGuard>,
}

impl Default for SegmentRun {
    fn default() -> Self {
        Self::new()
    }
}

impl SegmentRun {
    pub(crate) fn new() -> Self {
        Self {
            run_id: 0,
            status: SegmentRunStatus::Idle,
            page_count: 0,
            total: 0,
            pending: 0,
            removed: 0,
            failed: 0,
            last_error: None,
            model: None,
            inbox: None,
            job_id: None,
            registration: None,
            job_guard: None,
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
    pub(crate) fn status(&self) -> &SegmentRunStatus {
        &self.status
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, SegmentRunStatus::Running { .. })
    }

    /// Legacy segment_filtering flag: true exactly while a run
    /// is in flight (queued behind the pool counts too, as
    /// legacy set it on enqueue).
    pub(crate) fn is_filtering(&self) -> bool {
        self.is_running()
    }

    pub(crate) fn total(&self) -> usize {
        self.total
    }

    pub(crate) fn pending(&self) -> usize {
        self.pending
    }

    #[cfg(test)]
    pub(crate) fn removed(&self) -> usize {
        self.removed
    }

    #[cfg(test)]
    pub(crate) fn failed(&self) -> usize {
        self.failed
    }

    /// The most recent grid error of the current/last run.
    /// Test-only reader; production puts it in the status line.
    #[cfg(test)]
    pub(crate) fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    /// Open the Running state for a fresh run: mint the id,
    /// reset the legacy counters (a fresh run resets when
    /// nothing is pending, and begin only runs when idle),
    /// retain the model and a fresh inbox for the sink.
    fn begin(
        &mut self,
        page_count: usize,
        total: usize,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let run_id = self.mint_run_id();
        self.page_count = page_count;
        self.total = total;
        self.pending = total;
        self.removed = 0;
        self.failed = 0;
        self.last_error = None;
        self.model = Some(model);
        self.inbox = Some(Arc::new(Mutex::new(VecDeque::new())));
        self.job_id = None;
        self.status = SegmentRunStatus::Running { run_id, total };
        cx.notify();
        cx.emit(SegmentRunEvent::Started { run_id, total });
        run_id
    }

    /// Begin an SFX-filter run over the snapshotted pages.
    /// Returns the new run id, or None when nothing starts:
    /// a run is already in flight, there are no pages,
    /// auto_sfx_filter is off in the submit snapshot, the
    /// grid plan is empty, or this build has no segment
    /// feature (all legacy parity, no status touched).
    pub(crate) fn start(
        &mut self,
        pages: Vec<SegmentPageInput>,
        dispatch: &EngineDispatch,
        owner: OwnerId,
        snapshot: SettingsSnapshot,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        // Legacy feature-off path: no engine, Task::none.
        #[cfg(not(feature = "segment"))]
        {
            let _ = (pages, dispatch, owner, snapshot, model);
            return None;
        }
        #[cfg(feature = "segment")]
        {
            if pages.is_empty() || !snapshot.settings().auto_sfx_filter {
                return None;
            }
            let dims: Vec<(u32, u32)> = pages.iter().map(|p| (p.width, p.height)).collect();
            let grids = plan_grids(&dims);
            if grids.is_empty() {
                return None;
            }
            let total = grids.len();
            let page_count = pages.len();
            let paths: Vec<String> = pages.iter().map(|p| p.path.clone()).collect();
            let ocr_boxes: Vec<Vec<([f32; 4], EntryId)>> =
                pages.iter().map(|p| p.ocr_boxes.clone()).collect();

            // Retire the previous run's registration/guard
            // before registering fresh: dropping them cancels
            // only the finished run's job slot (a no-op).
            self.registration.take();
            self.job_guard.take();

            let run_id = self.begin(page_count, total, model, cx);
            let inbox = self.inbox.clone().expect("begin installs the inbox");
            let registration =
                dispatch.register_owner(owner, cx.weak_entity(), |run, outcome, cx| {
                    run.on_outcome(outcome, cx);
                });
            self.registration = Some(registration);

            let engines = dispatch.engines().clone();
            let producer_inbox = inbox.clone();
            let (job, guard) = dispatch.submit_threaded(
                cx,
                owner,
                JobKind::Segment,
                snapshot,
                move |job, _snapshot, tx, cancel| {
                    // Pool-cached engine first (legacy cached
                    // app.engines.segment); build + cache on a
                    // miss, reporting EngineReady either way on
                    // the build path only.
                    let cached = engines.lock().segment.clone();
                    let engine = match cached {
                        Some(engine) => engine,
                        None => match SegmentEngine::build() {
                            Ok(built) => {
                                engines.lock().segment = Some(built.clone());
                                let _ = tx.send(EngineOutcome::EngineReady {
                                    job_id: job.id,
                                    owner: job.owner,
                                    kind: job.kind,
                                    result: Ok(BuiltEngine::Segment(built.clone())),
                                });
                                built
                            }
                            Err(e) => {
                                let _ = tx.send(EngineOutcome::EngineReady {
                                    job_id: job.id,
                                    owner: job.owner,
                                    kind: job.kind,
                                    result: Err(e),
                                });
                                return;
                            }
                        },
                    };
                    for (grid_idx, grid) in grids.into_iter().enumerate() {
                        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                            break;
                        }
                        let outcome = run_segment_grid(&engine, &grid, &dims, &paths, &ocr_boxes)
                            .map(|deletes| (grid_idx, deletes));
                        producer_inbox
                            .lock()
                            .expect("segment inbox poisoned")
                            .push_back(outcome);
                        if tx
                            .send(EngineOutcome::UnitFinished {
                                job_id: job.id,
                                owner: job.owner,
                                kind: job.kind,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                },
            );
            self.job_id = Some(job.id);
            self.job_guard = Some(guard);
            Some(run_id)
        }
    }

    /// Cancel the in-flight run, if any: dropping the
    /// registration and guard cancels the dispatch job (the
    /// producer flag stops the loop between grids, queue
    /// weight is freed) and the Cancelled status makes any
    /// late result stale. Counters stay as historical record.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.registration.take();
        self.job_guard.take();
        self.job_id = None;
        if let SegmentRunStatus::Running { run_id, .. } = self.status {
            self.status = SegmentRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(SegmentRunEvent::Cancelled { run_id });
        }
    }

    /// Dispatch sink: one outcome from the segment job.
    /// EngineReady Err is the engine build failing before any
    /// grid ran (legacy handle_engine_ready Err); UnitFinished
    /// pops exactly one queued grid result; StreamClosed is the
    /// producer's channel closing (every threaded job ends with
    /// it) and fails the run while grids are still pending.
    /// Outcomes for a job other than the current guard's, or
    /// while the run is not Running, are stale and dropped.
    pub(crate) fn on_outcome(&mut self, outcome: EngineOutcome, cx: &mut Context<Self>) -> bool {
        if let Some(expected) = self.job_id
            && expected != outcome.job_id()
        {
            return false;
        }
        match outcome {
            EngineOutcome::EngineReady { result: Err(e), .. } => self.fail_start(e, cx),
            EngineOutcome::EngineReady { result: Ok(_), .. } => true,
            EngineOutcome::UnitFinished { .. } => {
                let Some(inbox) = self.inbox.clone() else {
                    return false;
                };
                let Some(grid_outcome) = inbox.lock().expect("segment inbox poisoned").pop_front()
                else {
                    return false;
                };
                let (run_id, Some(model)) = (self.run_id, self.model.clone()) else {
                    return false;
                };
                self.apply_grid_result(run_id, grid_outcome, &model, cx)
            }
            // The producer's channel closed: normal completion
            // if nothing is pending, otherwise the grids it
            // never reported are the fatal stream failure
            // (legacy handle_stream_failed).
            EngineOutcome::StreamClosed { .. } => {
                let Some(model) = self.model.clone() else {
                    return false;
                };
                self.fail_stream(self.run_id, "segment stream closed".to_string(), &model, cx)
            }
        }
    }

    /// The engine never built: the run fails before any grid,
    /// the model status is the build error (legacy parity).
    fn fail_start(&mut self, message: String, cx: &mut Context<Self>) -> bool {
        let SegmentRunStatus::Running { run_id, .. } = self.status else {
            return false;
        };
        self.pending = 0;
        self.last_error = Some(message.clone());
        self.status = SegmentRunStatus::Failed {
            run_id,
            message: message.clone(),
        };
        if let Some(model) = self.model.clone() {
            model.update(cx, |model, cx| model.set_status(message.clone(), cx));
        }
        cx.notify();
        cx.emit(SegmentRunEvent::Failed { run_id, message });
        true
    }

    /// Apply one finished grid iff it belongs to the current
    /// run. Stale results return false and touch nothing.
    /// Ok deletes commit in one coherent model update with
    /// the status line; Err counts one failed grid and the
    /// run continues to its remaining grids (per-unit errors).
    pub(crate) fn apply_grid_result(
        &mut self,
        run_id: u64,
        result: SegmentGridOutcome,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.status, SegmentRunStatus::Running{run_id: current, ..} if current == run_id)
        {
            return false;
        }
        self.pending = self.pending.saturating_sub(1);
        let pending = self.pending;
        let page_count = self.page_count;
        let current_error: Option<String> = match &result {
            Ok((_grid_idx, deletes)) => {
                // Legacy counted every reported deletion even
                // when its page index fell outside the images;
                // the delete itself stays guarded.
                self.removed += deletes.len();
                None
            }
            Err(e) => {
                self.failed += 1;
                self.last_error = Some(e.clone());
                Some(e.clone())
            }
        };
        let (removed, failed, total) = (self.removed, self.failed, self.total);
        let done = total.saturating_sub(pending);
        let finished = pending == 0;
        let status_text = if finished {
            final_status(removed, failed, total, current_error.as_deref())
        } else {
            intermediate_status(done, total, removed, failed, current_error.as_deref())
        };
        let deletes = match &result {
            Ok((_grid_idx, deletes)) => deletes.clone(),
            Err(_) => Vec::new(),
        };
        model.update(cx, |model, cx| {
            for (page_idx, entry_id) in &deletes {
                if *page_idx < page_count {
                    model.delete_entry(*entry_id, cx);
                }
            }
            model.set_status(status_text.clone(), cx);
        });
        if finished {
            self.status = SegmentRunStatus::Completed {
                run_id,
                removed,
                failed,
                total,
            };
            cx.notify();
            cx.emit(SegmentRunEvent::Finished {
                run_id,
                removed,
                failed,
                total,
            });
        } else {
            cx.notify();
            cx.emit(SegmentRunEvent::GridFinished {
                run_id,
                done,
                total,
                removed,
                failed,
            });
        }
        true
    }

    /// Fatal stream failure between grids (legacy
    /// handle_stream_failed): every remaining grid counts as
    /// failed, the run finishes once with the running totals,
    /// and already-committed deletions stay committed. The
    /// dispatch sink routes a closed producer channel here
    /// when the run still has pending grids.
    pub(crate) fn fail_stream(
        &mut self,
        run_id: u64,
        message: String,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.status, SegmentRunStatus::Running{run_id: current, ..} if current == run_id)
        {
            return false;
        }
        if self.pending == 0 {
            return false;
        }
        self.failed += self.pending;
        self.pending = 0;
        self.last_error = Some(message.clone());
        let (removed, failed, total) = (self.removed, self.failed, self.total);
        let status_text = format!(
            "SFX filter stream failed ({message}): {removed} removed, {failed} of {total} grid(s) failed."
        );
        model.update(cx, |model, cx| model.set_status(status_text, cx));
        self.status = SegmentRunStatus::Completed {
            run_id,
            removed,
            failed,
            total,
        };
        cx.notify();
        cx.emit(SegmentRunEvent::Finished {
            run_id,
            removed,
            failed,
            total,
        });
        true
    }
}

impl EventEmitter<SegmentRunEvent> for SegmentRun {}

#[cfg(test)]
mod tests {
    use easyscanlate_engine_pool::{EngineOutcome, JobKind, OwnerId};
    use easyscanlate_model::{EntryId, EntrySource, ImageId, NewEntry, Project, Quad};
    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::shell::services::EngineHandle;

    fn quad_for(bbox: [f32; 4]) -> Quad {
        Quad {
            points: [
                [bbox[0], bbox[1]],
                [bbox[2], bbox[1]],
                [bbox[2], bbox[3]],
                [bbox[0], bbox[3]],
            ],
        }
    }

    fn entry(bbox: [f32; 4], text: &str) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: quad_for(bbox),
        }
    }

    /// One image, the four fixture entries, and a run entity.
    fn setup(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectModel>,
        Entity<SegmentRun>,
        ImageId,
        Vec<EntryId>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 600.0, 600.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    image_id,
                    vec![
                        entry([10.0, 10.0, 90.0, 90.0], "dialogue"),
                        entry([210.0, 210.0, 250.0, 230.0], "sfx"),
                        entry([300.0, 300.0, 350.0, 320.0], "bg"),
                        entry([410.0, 410.0, 490.0, 490.0], "sfx2"),
                    ],
                    cx,
                )
            })
            .expect("entries appended");
        let run = cx.new(|_| SegmentRun::new());
        (model, run, image_id, ids)
    }

    fn visible_ids(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        image_id: ImageId,
    ) -> Vec<EntryId> {
        model.update(cx, |model, _cx| {
            model
                .project()
                .visible_for(image_id)
                .map(|e| e.id)
                .collect()
        })
    }

    fn model_status(cx: &mut TestAppContext, model: &Entity<ProjectModel>) -> String {
        model.update(cx, |model, _cx| model.status().to_string())
    }

    fn begin_run(
        cx: &mut TestAppContext,
        run: &Entity<SegmentRun>,
        model: &Entity<ProjectModel>,
        total: usize,
    ) -> u64 {
        run.update(cx, |run, cx| run.begin(1, total, model.clone(), cx))
    }

    #[cfg(feature = "segment")]
    #[gpui_kit::test]
    fn parity_fixture_deletions_match_the_pool_filter(cx: &mut TestAppContext) {
        use easyscanlate_engine_pool::segment::filter::{DetBox, sfx_filter_indexes};

        let (model, run, image_id, ids) = setup(cx);
        // The filter.rs combined fixture: a balloon, an SFX
        // hallucinated inside it, and two true outside SFX boxes.
        let balloons = vec![DetBox::from_xyxy(0.0, 0.0, 100.0, 100.0, 0.9)];
        let sfx_raw = vec![
            DetBox::from_xyxy(10.0, 10.0, 30.0, 30.0, 0.9),
            DetBox::from_xyxy(200.0, 200.0, 260.0, 240.0, 0.9),
            DetBox::from_xyxy(400.0, 400.0, 500.0, 500.0, 0.9),
        ];
        let bboxes: Vec<[f32; 4]> = vec![
            [10.0, 10.0, 90.0, 90.0],
            [210.0, 210.0, 250.0, 230.0],
            [300.0, 300.0, 350.0, 320.0],
            [410.0, 410.0, 490.0, 490.0],
        ];
        // Same mapping engine_pool::run_segment_grid applies
        // per page: filter indexes become (page, EntryId) deletes.
        let deletes: Vec<(usize, EntryId)> = sfx_filter_indexes(&bboxes, &balloons, &sfx_raw)
            .into_iter()
            .map(|ix| (0, ids[ix]))
            .collect();
        assert_eq!(deletes, vec![(0, ids[1]), (0, ids[3])]);

        let run_id = begin_run(cx, &run, &model, 1);
        let accepted = run.update(cx, |run, cx| {
            run.apply_grid_result(run_id, Ok((0, deletes)), &model, cx)
        });
        assert!(accepted);
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[2]],
            "balloon-internal and nowhere entries survive, exactly the pool filter output"
        );
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed {
                run_id,
                removed: 2,
                failed: 0,
                total: 1,
            }
        );
        assert_eq!(model_status(cx, &model), "SFX filter removed 2 entry(s).");
    }

    #[gpui_kit::test]
    fn grid_error_is_per_unit_and_sibling_success_still_commits(cx: &mut TestAppContext) {
        let (model, run, image_id, ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 2);

        let accepted = run.update(cx, |run, cx| {
            run.apply_grid_result(
                run_id,
                Err("segment detect failed: boom".to_string()),
                &model,
                cx,
            )
        });
        assert!(accepted);
        assert!(run.update(cx, |run, _cx| run.is_running()));
        assert_eq!(run.update(cx, |run, _cx| run.failed()), 1);
        assert_eq!(
            run.update(cx, |run, _cx| run.last_error().map(str::to_string)),
            Some("segment detect failed: boom".to_string())
        );
        assert_eq!(
            model_status(cx, &model),
            "Filtering SFX: 1 of 2 grid(s) done, 0 removed, 1 failed (last: segment detect failed: boom)."
        );

        let accepted = run.update(cx, |run, cx| {
            run.apply_grid_result(run_id, Ok((1, vec![(0, ids[1])])), &model, cx)
        });
        assert!(accepted);
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[2], ids[3]]
        );
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed {
                run_id,
                removed: 1,
                failed: 1,
                total: 2,
            }
        );
        assert_eq!(
            model_status(cx, &model),
            "SFX filter: 1 removed, 1 of 2 grid(s) failed."
        );
    }

    #[gpui_kit::test]
    fn cancel_ignores_late_results_and_restart_rejects_the_stale_run(cx: &mut TestAppContext) {
        let (model, run, image_id, ids) = setup(cx);
        let first = begin_run(cx, &run, &model, 1);
        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Cancelled { run_id: first }
        );

        let late = run.update(cx, |run, cx| {
            run.apply_grid_result(first, Ok((0, vec![(0, ids[1])])), &model, cx)
        });
        assert!(!late, "a late result after cancel touches nothing");
        assert_eq!(visible_ids(cx, &model, image_id).len(), 4);

        let second = begin_run(cx, &run, &model, 1);
        assert_ne!(first, second);
        let stale = run.update(cx, |run, cx| {
            run.apply_grid_result(first, Ok((0, vec![(0, ids[1])])), &model, cx)
        });
        assert!(!stale, "the cancelled run's grid is stale after restart");
        assert_eq!(visible_ids(cx, &model, image_id).len(), 4);
        assert!(run.update(cx, |run, _cx| run.is_running()));

        let current = run.update(cx, |run, cx| {
            run.apply_grid_result(second, Ok((0, vec![(0, ids[1])])), &model, cx)
        });
        assert!(current);
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[2], ids[3]]
        );
    }

    #[gpui_kit::test]
    fn out_of_range_page_delete_is_counted_but_not_applied(cx: &mut TestAppContext) {
        let (model, run, image_id, ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 1);
        // Legacy parity: pidx >= images.len() skips the delete
        // but segment_removed still counts the reported entry.
        let accepted = run.update(cx, |run, cx| {
            run.apply_grid_result(run_id, Ok((0, vec![(99, ids[1])])), &model, cx)
        });
        assert!(accepted);
        assert_eq!(run.update(cx, |run, _cx| run.removed()), 1);
        assert_eq!(visible_ids(cx, &model, image_id).len(), 4);
        assert_eq!(model_status(cx, &model), "SFX filter removed 1 entry(s).");
    }

    #[gpui_kit::test]
    fn stream_failure_counts_remaining_grids_and_finishes_once(cx: &mut TestAppContext) {
        let (model, run, image_id, ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 3);
        run.update(cx, |run, cx| {
            run.apply_grid_result(run_id, Ok((0, vec![(0, ids[1])])), &model, cx)
        });
        let accepted = run.update(cx, |run, cx| {
            run.fail_stream(run_id, "channel closed".to_string(), &model, cx)
        });
        assert!(accepted);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed {
                run_id,
                removed: 1,
                failed: 2,
                total: 3,
            }
        );
        assert_eq!(
            model_status(cx, &model),
            "SFX filter stream failed (channel closed): 1 removed, 2 of 3 grid(s) failed."
        );
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[2], ids[3]]
        );
        // A second fatal report after finish is stale.
        let again = run.update(cx, |run, cx| {
            run.fail_stream(run_id, "again".to_string(), &model, cx)
        });
        assert!(!again);
    }

    /// Acceptance for #294: the producer returns before its last
    /// grid, the bridge channel closes, and the run fails with
    /// the legacy stream-failure status instead of hanging at
    /// pending > 0 forever.
    #[gpui_kit::test]
    fn producer_exit_before_the_last_grid_fails_the_run(cx: &mut TestAppContext) {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let (model, run, image_id, ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 2);
        let dispatch = EngineDispatch::new(EngineHandle::new());
        let owner = OwnerId(1);
        let _registration = dispatch.register_owner(owner, run.downgrade(), |run, outcome, cx| {
            run.on_outcome(outcome, cx);
        });
        let inbox = run.update(cx, |run, _cx| {
            run.inbox.clone().expect("begin installs the inbox")
        });
        let deleted = ids[1];
        let done = Arc::new(AtomicBool::new(false));
        let done_in_producer = done.clone();
        let (job, guard) = cx.update(|cx| {
            dispatch.submit_threaded(
                cx,
                owner,
                JobKind::Segment,
                SettingsSnapshot::new(easyscanlate_settings::Settings::default()),
                move |job, _snapshot, tx, _cancel| {
                    inbox
                        .lock()
                        .expect("segment inbox poisoned")
                        .push_back(Ok((0, vec![(0, deleted)])));
                    let _ = tx.send(EngineOutcome::UnitFinished {
                        job_id: job.id,
                        owner: job.owner,
                        kind: job.kind,
                    });
                    // Grid one finished; grid two never will:
                    // close the channel before signaling so the
                    // consumer never parks on an open channel.
                    drop(tx);
                    done_in_producer.store(true, Ordering::SeqCst);
                },
            )
        });
        run.update(cx, |run, _cx| {
            run.job_id = Some(job.id);
            run.job_guard = Some(guard);
        });
        for _ in 0..5_000 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(done.load(Ordering::SeqCst), "producer returned");

        cx.run_until_parked();

        assert!(
            !run.update(cx, |run, _cx| run.is_running()),
            "a closed producer channel must not leave the run Running"
        );
        assert!(!run.update(cx, |run, _cx| run.is_filtering()));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed {
                run_id,
                removed: 1,
                failed: 1,
                total: 2,
            }
        );
        assert_eq!(
            model_status(cx, &model),
            "SFX filter stream failed (segment stream closed): 1 removed, 1 of 2 grid(s) failed."
        );
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[2], ids[3]]
        );
    }

    #[gpui_kit::test]
    fn no_removal_final_status_matches_legacy(cx: &mut TestAppContext) {
        let (model, run, _image_id, _ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 1);
        run.update(cx, |run, cx| {
            run.apply_grid_result(run_id, Ok((0, Vec::new())), &model, cx)
        });
        assert_eq!(model_status(cx, &model), "SFX filter: no entries removed.");
    }

    #[gpui_kit::test]
    fn engine_build_failure_fails_the_run_before_any_grid(cx: &mut TestAppContext) {
        let (model, run, image_id, _ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 2);
        let accepted = run.update(cx, |run, cx| {
            run.on_outcome(
                EngineOutcome::EngineReady {
                    job_id: 7,
                    owner: OwnerId(1),
                    kind: JobKind::Segment,
                    result: Err("segmentation model not found".to_string()),
                },
                cx,
            )
        });
        assert!(accepted);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Failed {
                run_id,
                message: "segmentation model not found".to_string(),
            }
        );
        assert_eq!(model_status(cx, &model), "segmentation model not found");
        assert_eq!(run.update(cx, |run, _cx| run.pending()), 0);
        assert_eq!(visible_ids(cx, &model, image_id).len(), 4);
    }

    #[gpui_kit::test]
    fn unit_finished_pops_the_queued_grid_result(cx: &mut TestAppContext) {
        let (model, run, image_id, ids) = setup(cx);
        let run_id = begin_run(cx, &run, &model, 1);
        // The producer queue, as the real thread fills it before
        // sending UnitFinished.
        run.update(cx, |run, _cx| {
            run.inbox
                .clone()
                .expect("inbox installed")
                .lock()
                .expect("inbox poisoned")
                .push_back(Ok((0, vec![(0, ids[3])])));
        });
        let accepted = run.update(cx, |run, cx| {
            run.on_outcome(
                EngineOutcome::UnitFinished {
                    job_id: 3,
                    owner: OwnerId(1),
                    kind: JobKind::Segment,
                },
                cx,
            )
        });
        assert!(accepted);
        assert_eq!(
            visible_ids(cx, &model, image_id),
            vec![ids[0], ids[1], ids[2]]
        );
        assert_eq!(run.update(cx, |run, _cx| run.removed()), 1);
        let _ = run_id;
    }

    #[gpui_kit::test]
    fn start_skip_rules_start_nothing(cx: &mut TestAppContext) {
        let (model, run, _image_id, _ids) = setup(cx);
        let dispatch = EngineDispatch::new(EngineHandle::new());
        let page = SegmentPageInput {
            path: "page1.png".to_string(),
            width: 600,
            height: 600,
            ocr_boxes: Vec::new(),
        };
        let auto_off = SettingsSnapshot::new(easyscanlate_settings::Settings {
            auto_sfx_filter: false,
            ..easyscanlate_settings::Settings::default()
        });
        // auto_sfx_filter off in the submit snapshot: skip.
        let started = run.update(cx, |run, cx| {
            run.start(
                vec![page.clone()],
                &dispatch,
                OwnerId(1),
                auto_off,
                model.clone(),
                cx,
            )
        });
        assert_eq!(started, None);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Idle
        );

        // No pages: skip.
        let auto_on = SettingsSnapshot::new(easyscanlate_settings::Settings::default());
        let started = run.update(cx, |run, cx| {
            run.start(
                Vec::new(),
                &dispatch,
                OwnerId(1),
                auto_on.clone(),
                model.clone(),
                cx,
            )
        });
        assert_eq!(started, None);

        // Busy: a second start while running starts nothing.
        begin_run(cx, &run, &model, 1);
        let started = run.update(cx, |run, cx| {
            run.start(
                vec![page],
                &dispatch,
                OwnerId(1),
                auto_on,
                model.clone(),
                cx,
            )
        });
        assert_eq!(started, None);
    }
}
