//! StyleRun: the owned automatic style-classification run
//! entity (issue #151, plan sections 4.2 and 6.1).
//!
//! One classification run at a time per editor. A start
//! snapshots the jobs (image id, entry id, image path, view
//! quad) from the project model, mints a run id, and submits
//! one JobKind::Styling job to the shell EngineDispatch
//! (#148: weight 2 queue gate, submit-time SettingsSnapshot).
//! The job's producer runs on a bridge thread, classifies
//! each job with the injected classifier, stages the result,
//! and streams one UnitFinished outcome per unit. The run
//! entity drains the staged inbox on each outcome and commits
//! per unit: a classified style lands through
//! ProjectModel::set_entry_style (one EntryStyleUpdated
//! event, legacy handle_style_detected parity), a failed
//! unit is retained in failures() and never drops its
//! siblings (legacy per-unit recoverable errors).
//!
//! Skip rules ported from the legacy styling tracker
//! (engine-pool/styling tracker.rs) and collect_jobs:
//! entries already classified (the done set) are skipped by
//! a bulk run, deleted entries never appear (visible_for),
//! and a manual single-entry run reopens its entry so it
//! classifies again. The done set is keyed by stable
//! (ImageId, EntryId) instead of the legacy positional index
//! (plan section 4.2 stable identity).
//!
//! Cancellation and staleness (plan section 6.1): dropping
//! the JobGuard cancels the dispatch job (producer flag set,
//! consumer dropped, queue weight freed); the run clears its
//! pending plan and staged inbox, so any late result -
//! streamed, staged, or delivered - is rejected by the
//! run-id check and never touches the model. Replacing the
//! owner registration makes the previous sink inert.
//!
//! The classifier is injected because the GPUI binary links
//! the engine pool with default-features = false (#148): no
//! ONNX styling Engine type is available here yet. The
//! caller (editor/pipeline wiring, #154) supplies a closure
//! wrapping easyscanlate_styling::Engine::classify_entry
//! when that feature lands; tests supply fakes. The legacy
//! queue-while-building PendingSingle stash is superseded by
//! the dispatch queue: the job payload is snapshotted at
//! submit and runs when the queue pops it. Pipeline deferred
//! classification (classify_entry_with_prediction for
//! bg-aware inpaint) stays with #154; this run commits plain
//! EntryStyle results.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use easyscanlate_engine_pool::{EngineOutcome, JobKind, OwnerId};
use easyscanlate_model::{EntryId, EntryStyle, ImageId, Project, Quad};
use gpui_kit::{Context, Entity, EventEmitter};

use crate::services::engine_dispatch::{EngineDispatch, JobGuard, OwnerRegistration};
use crate::settings_state::SettingsSnapshot;

use super::super::model::ProjectModel;

/// One entry to classify, snapshotted from the project at
/// dispatch: stable ids, the image file path the classifier
/// decodes, and the entry's view quad (legacy collect_jobs
/// tuples, with ImageId replacing the positional index).
#[derive(Debug, Clone)]
pub(crate) struct StyleJob {
    pub(crate) image_id: ImageId,
    pub(crate) entry_id: EntryId,
    pub(crate) path: String,
    pub(crate) quad: Quad,
}

/// Blocking classifier for one job: the production closure
/// wraps the styling engine's classify_entry; tests use
/// fakes. Runs on the dispatch producer thread, never on the
/// foreground executor.
pub(crate) type StyleClassifier =
    Arc<dyn Fn(&StyleJob) -> Result<EntryStyle, String> + Send + Sync + 'static>;

/// One staged unit result travelling from the producer
/// thread to the foreground commit.
#[derive(Debug, Clone)]
struct StyleUnitResult {
    image_id: ImageId,
    entry_id: EntryId,
    result: Result<EntryStyle, String>,
}

/// One entry's classification failure, retained after a run
/// so the editor can surface it and retry exactly that entry.
/// Test-only: production reports failures as events.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StyleFailure {
    pub(crate) image_id: ImageId,
    pub(crate) entry_id: EntryId,
    pub(crate) reason: String,
}

/// Explicit run state. The previous outcome stays readable
/// after completion or failure; a new dispatch replaces it.
/// Per-unit failures do not flip the run to Failed: the run
/// completes with counters and the retained failure list
/// (legacy recoverable per-unit semantics).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum StyleRunStatus {
    #[default]
    Idle,
    Running {
        run_id: u64,
        total: usize,
    },
    Completed {
        run_id: u64,
        applied: usize,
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
/// beyond redraws (status line, command policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StyleRunEvent {
    Started {
        run_id: u64,
        total: usize,
    },
    Finished {
        run_id: u64,
        applied: usize,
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

/// The pending (in-flight) plan: the snapshotted jobs plus
/// the producer inbox both sides share for this run only.
/// A fresh inbox per run means a cancelled run's producer
/// can never contaminate the next run's staging.
struct PendingRun {
    jobs: Vec<StyleJob>,
    staged: Arc<Mutex<Vec<StyleUnitResult>>>,
}

/// Collect the bulk-classification jobs from a project
/// snapshot, legacy collect_jobs parity: images in order,
/// visible entries per image, entries already in the done
/// set skipped, image path and view quad snapshotted.
pub(crate) fn collect_style_jobs(
    project: &Project,
    done: &HashSet<(ImageId, EntryId)>,
) -> Vec<StyleJob> {
    let mut jobs = Vec::new();
    for image in project.images() {
        let image_id = image.id;
        let path = image.path.clone();
        for entry in project.visible_for(image_id).collect::<Vec<_>>() {
            if done.contains(&(image_id, entry.id)) {
                continue;
            }
            jobs.push(StyleJob {
                image_id,
                entry_id: entry.id,
                path: path.clone(),
                quad: project.view_quad(entry),
            });
        }
    }
    jobs
}

/// The single-entry job for (image_id, entry_id): None when
/// the entry is missing, deleted, or belongs to another
/// image (legacy handle_auto_detect validates the same way).
pub(crate) fn plan_style_job(
    project: &Project,
    image_id: ImageId,
    entry_id: EntryId,
) -> Option<StyleJob> {
    let image = project.image(image_id)?;
    let entry = project
        .visible_for(image_id)
        .find(|entry| entry.id == entry_id)?;
    Some(StyleJob {
        image_id,
        entry_id,
        path: image.path.clone(),
        quad: project.view_quad(entry),
    })
}

/// The automatic style-classification run entity owned by
/// the project editor. Data-only (no Render): the editor
/// observes it for the command policy and status, and reads
/// its counters/failures through the editor handle.
pub(crate) struct StyleRun {
    run_id: u64,
    status: StyleRunStatus,
    applied: usize,
    failed: usize,
    #[cfg(test)]
    failures: Vec<StyleFailure>,
    /// Entries already classified (legacy JobTracker done
    /// set, stable-id keyed): bulk runs skip these, manual
    /// single runs reopen before classifying.
    done: HashSet<(ImageId, EntryId)>,
    pending: Option<PendingRun>,
    job_id: Option<u64>,
    /// The dispatch job handle: dropping it cancels the job
    /// (plan section 6.1 task-handle rule, #148 JobGuard).
    guard: Option<JobGuard>,
    /// Owner registration: dropping it unregisters the sink
    /// and cancels the owner's dispatch jobs.
    registration: Option<OwnerRegistration>,
}

impl Default for StyleRun {
    fn default() -> Self {
        Self::new()
    }
}

impl StyleRun {
    pub(crate) fn new() -> Self {
        Self {
            run_id: 0,
            status: StyleRunStatus::Idle,
            applied: 0,
            failed: 0,
            #[cfg(test)]
            failures: Vec::new(),
            done: HashSet::new(),
            pending: None,
            job_id: None,
            guard: None,
            registration: None,
        }
    }

    /// The current (or last) run id. Zero before the first
    /// dispatch; a completion is current only while the run
    /// is Running under this id. Test-only reader.
    #[cfg(test)]
    pub(crate) fn run_id(&self) -> u64 {
        self.run_id
    }

    pub(crate) fn status(&self) -> &StyleRunStatus {
        &self.status
    }

    /// Units classified and committed by the current/last run.
    pub(crate) fn applied(&self) -> usize {
        self.applied
    }

    /// Units that failed in the current/last run.
    pub(crate) fn failed(&self) -> usize {
        self.failed
    }

    /// Per-unit failures of the current/last dispatch.
    /// Test-only: production reports failures as events.
    #[cfg(test)]
    pub(crate) fn failures(&self) -> &[StyleFailure] {
        &self.failures
    }

    #[cfg(test)]
    pub(crate) fn is_done(&self, image_id: ImageId, entry_id: EntryId) -> bool {
        self.done.contains(&(image_id, entry_id))
    }

    #[cfg(test)]
    pub(crate) fn done_count(&self) -> usize {
        self.done.len()
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, StyleRunStatus::Running { .. })
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    fn running_run_id(&self) -> Option<u64> {
        match self.status {
            StyleRunStatus::Running { run_id, .. } => Some(run_id),
            _ => None,
        }
    }

    /// Begin a bulk classification run over every visible,
    /// not-yet-classified entry (legacy classify/start_jobs).
    /// Returns the new run id, or None when a run is already
    /// in flight or there is nothing to classify (the caller
    /// reports the busy/empty state; this run keeps owning
    /// the model).
    pub(crate) fn start_all(
        &mut self,
        owner: OwnerId,
        dispatch: &EngineDispatch,
        snapshot: SettingsSnapshot,
        classifier: StyleClassifier,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let done = self.done.clone();
        let jobs = model.update(cx, |model, _cx| {
            collect_style_jobs(model.project(), &done)
        });
        if jobs.is_empty() {
            return None;
        }
        self.start_run(jobs, owner, dispatch, snapshot, classifier, model, cx)
    }

    /// Begin a manual single-entry classification run
    /// (legacy handle_auto_detect): the entry is reopened
    /// first so an already-classified entry classifies
    /// again. Returns None when busy or the entry does not
    /// exist (missing, deleted, or another image's entry).
    pub(crate) fn start_single(
        &mut self,
        image_id: ImageId,
        entry_id: EntryId,
        owner: OwnerId,
        dispatch: &EngineDispatch,
        snapshot: SettingsSnapshot,
        classifier: StyleClassifier,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let job =
            model.update(cx, |model, _cx| plan_style_job(model.project(), image_id, entry_id))?;
        // Legacy reopen: a manual re-detect reruns even a
        // previously classified entry.
        self.done.remove(&(image_id, entry_id));
        self.start_run(vec![job], owner, dispatch, snapshot, classifier, model, cx)
    }

    /// Shared dispatch tail for bulk and single runs: mint
    /// the run id, snapshot the plan and a fresh staged
    /// inbox, register as the dispatch owner, and submit
    /// the threaded producer job.
    fn start_run(
        &mut self,
        jobs: Vec<StyleJob>,
        owner: OwnerId,
        dispatch: &EngineDispatch,
        snapshot: SettingsSnapshot,
        classifier: StyleClassifier,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let run_id = self.mint_run_id();
        let total = jobs.len();
        let staged = Arc::new(Mutex::new(Vec::with_capacity(total)));
        self.applied = 0;
        self.failed = 0;
        #[cfg(test)]
        self.failures.clear();
        self.pending = Some(PendingRun {
            jobs: jobs.clone(),
            staged: staged.clone(),
        });
        self.status = StyleRunStatus::Running { run_id, total };
        cx.notify();
        cx.emit(StyleRunEvent::Started { run_id, total });

        // Outcomes deliver to this entity weakly through the
        // dispatch sink; the model handle rides along so the
        // sink can commit without an editor round-trip.
        let model_for_sink = model.clone();
        let registration = dispatch.register_owner(owner, cx.weak_entity(), move |run, outcome, cx| {
            run.on_outcome(outcome, &model_for_sink, cx);
        });
        self.registration = Some(registration);

        let staged_producer = staged.clone();
        let (queued, guard) = dispatch.submit_threaded(
            cx,
            owner,
            JobKind::Styling,
            snapshot,
            move |job, _snap, sender, cancel| {
                for unit in &jobs {
                    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let result = classifier(unit);
                    staged_producer
                        .lock()
                        .expect("style staged inbox poisoned")
                        .push(StyleUnitResult {
                            image_id: unit.image_id,
                            entry_id: unit.entry_id,
                            result,
                        });
                    let outcome = EngineOutcome::UnitFinished {
                        job_id: job.id,
                        owner: job.owner,
                        kind: JobKind::Styling,
                    };
                    if sender.send(outcome).is_err() {
                        break;
                    }
                }
            },
        );
        self.job_id = Some(queued.id);
        self.guard = Some(guard);
        Some(run_id)
    }

    /// Cancel the in-flight run, if any: dropping the guard
    /// and registration cancels the dispatch job (producer
    /// flag set, consumer dropped, queue weight freed) and
    /// clearing the pending plan plus staged inbox makes any
    /// late result stale. A no-op status-wise when idle or
    /// completed.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.guard = None;
        self.registration = None;
        self.pending = None;
        self.job_id = None;
        if let StyleRunStatus::Running { run_id, .. } = self.status {
            self.status = StyleRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(StyleRunEvent::Cancelled { run_id });
        }
    }

    /// Record a dispatch that never started (classifier
    /// unavailable in this build, stale selection). While a
    /// run is in flight this changes nothing: the running
    /// dispatch owns the state and the caller reports busy
    /// separately.
    pub(crate) fn record_start_failure(&mut self, message: String, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let run_id = self.run_id;
        #[cfg(test)]
        self.failures.clear();
        self.status = StyleRunStatus::Failed {
            run_id,
            message: message.clone(),
        };
        cx.notify();
        cx.emit(StyleRunEvent::Failed { run_id, message });
    }

    /// Dispatch sink entry point: accept an outcome only for
    /// this run's job while Running, then commit whatever
    /// the producer has staged so far (per-unit streaming).
    /// Stale outcomes (wrong job, cancelled/finished run)
    /// touch nothing.
    fn on_outcome(
        &mut self,
        outcome: EngineOutcome,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) {
        if outcome.kind() != JobKind::Styling {
            return;
        }
        if Some(outcome.job_id()) != self.job_id {
            return;
        }
        let Some(run_id) = self.running_run_id() else {
            return;
        };
        self.apply_staged(run_id, model, cx);
    }

    /// Drain the staged inbox and commit each unit iff this
    /// is still the current run. Returns false (touching
    /// nothing) for stale, cancelled, or finished runs.
    /// Finishes the run once every unit has settled.
    pub(crate) fn apply_staged(
        &mut self,
        run_id: u64,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.running_run_id() != Some(run_id) {
            return false;
        }
        let Some(pending) = self.pending.as_ref() else {
            return false;
        };
        let staged: Vec<StyleUnitResult> = std::mem::take(
            &mut *pending
                .staged
                .lock()
                .expect("style staged inbox poisoned"),
        );
        for unit in staged {
            self.commit_unit(unit, model, cx);
        }
        self.finish_if_settled(model, cx);
        true
    }

    /// Commit one classified unit. Success lands the style
    /// in the model (legacy handle_style_detected) and marks
    /// the entry done; a missing entry or a classifier error
    /// becomes a retained per-unit failure. Siblings are
    /// never affected.
    fn commit_unit(
        &mut self,
        unit: StyleUnitResult,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) {
        match unit.result {
            Ok(style) => {
                let exists = model.update(cx, |model, cx| {
                    if model.project().entry(unit.entry_id).is_none() {
                        return false;
                    }
                    model.set_entry_style(unit.entry_id, style, cx);
                    true
                });
                if exists {
                    self.done.insert((unit.image_id, unit.entry_id));
                    self.applied += 1;
                } else {
                    self.failed += 1;
                    #[cfg(test)]
                    self.failures.push(StyleFailure {
                        image_id: unit.image_id,
                        entry_id: unit.entry_id,
                        reason: "entry no longer exists".to_string(),
                    });
                }
            }
            Err(_reason) => {
                self.failed += 1;
                #[cfg(test)]
                self.failures.push(StyleFailure {
                    image_id: unit.image_id,
                    entry_id: unit.entry_id,
                    reason: _reason,
                });
            }
        }
        cx.notify();
    }

    /// Complete the run once applied + failed reaches the
    /// planned total: status, event, and one model status
    /// line (legacy "Applied auto-detected text style." on a
    /// clean run). The guard and registration stay in place
    /// until the next start or cancel: dispatch frees the
    /// slot itself when the producer channel closes, and
    /// dropping the guard from inside the delivering
    /// consumer would cancel that very delivery.
    fn finish_if_settled(&mut self, model: &Entity<ProjectModel>, cx: &mut Context<Self>) {
        let StyleRunStatus::Running { run_id, total } = self.status else {
            return;
        };
        if self.applied + self.failed < total {
            return;
        }
        self.pending = None;
        self.status = StyleRunStatus::Completed {
            run_id,
            applied: self.applied,
            total,
        };
        let status = if self.failed == 0 {
            "Applied auto-detected text style.".to_string()
        } else {
            format!(
                "Style detection finished: {} applied, {} failed.",
                self.applied, self.failed
            )
        };
        model.update(cx, |model, cx| model.set_status(status, cx));
        cx.notify();
        cx.emit(StyleRunEvent::Finished {
            run_id,
            applied: self.applied,
            failed: self.failed,
            total,
        });
    }
}

impl EventEmitter<StyleRunEvent> for StyleRun {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use easyscanlate_engine_pool::OwnerId;
    use easyscanlate_model::{EntrySource, NewEntry, Project, Quad};
    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::features::project::model::ProjectModel;
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::settings_state::SettingsSnapshot;
    use crate::shell::services::EngineHandle;

    fn quad() -> Quad {
        Quad {
            points: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        }
    }

    fn entry(text: &str) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: quad(),
        }
    }

    fn bold_style() -> EntryStyle {
        EntryStyle {
            bold: true,
            ..EntryStyle::default()
        }
    }

    fn italic_style() -> EntryStyle {
        EntryStyle {
            italic: true,
            ..EntryStyle::default()
        }
    }

    /// Two images: page1 with entries one/two, page2 with
    /// entry three. Returns the model, the run entity, and
    /// (image, entry) ids in order.
    fn setup(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectModel>,
        Entity<StyleRun>,
        Vec<(ImageId, EntryId)>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let page1 = model.update(cx, |model, cx| model.add_image("page1.png", 100.0, 200.0, cx));
        let page2 = model.update(cx, |model, cx| model.add_image("page2.png", 100.0, 200.0, cx));
        let ids1 = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(page1, vec![entry("one"), entry("two")], cx)
            })
            .expect("page1 entries appended");
        let ids2 = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(page2, vec![entry("three")], cx)
            })
            .expect("page2 entries appended");
        let all = vec![
            (page1, ids1[0]),
            (page1, ids1[1]),
            (page2, ids2[0]),
        ];
        let run = cx.new(|_| StyleRun::new());
        (model, run, all)
    }

    fn snapshot() -> SettingsSnapshot {
        SettingsSnapshot::new(easyscanlate_settings::Settings::default())
    }

    fn dispatch() -> EngineDispatch {
        EngineDispatch::new(EngineHandle::new())
    }

    /// Fake classifier: records every call, returns the
    /// mapped style per entry, Err("boom") for denied ids.
    fn fake_classifier(
        styles: HashMap<EntryId, EntryStyle>,
        denied: &[EntryId],
        calls: Arc<Mutex<Vec<EntryId>>>,
    ) -> StyleClassifier {
        let denied: Vec<EntryId> = denied.to_vec();
        Arc::new(move |job: &StyleJob| {
            calls
                .lock()
                .expect("calls poisoned")
                .push(job.entry_id);
            if denied.contains(&job.entry_id) {
                return Err("boom".to_string());
            }
            Ok(styles
                .get(&job.entry_id)
                .cloned()
                .unwrap_or_else(EntryStyle::default))
        })
    }

    /// Wait (off the GPUI scheduler, so no cross-thread wake
    /// is ever registered) until the producer thread has
    /// classified n units. Bounded like the bridge tests.
    fn wait_for_calls(calls: &Arc<Mutex<Vec<EntryId>>>, n: usize) {
        for _ in 0..500 {
            if calls.lock().expect("calls poisoned").len() >= n {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("producer classified fewer than {n} units");
    }

    fn entry_style(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        entry_id: EntryId,
    ) -> EntryStyle {
        model.update(cx, |model, _cx| model.project().entry_style(entry_id))
    }

    #[gpui_kit::test]
    fn collect_skips_done_and_deleted(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let deleted = all[1].1;
        model.update(cx, |model, cx| {
            model.delete_entry(deleted, cx);
        });
        let done: HashSet<(ImageId, EntryId)> = HashSet::from([all[0]]);
        let jobs = model.update(cx, |model, _cx| {
            collect_style_jobs(model.project(), &done)
        });
        // Only page2's entry remains: done and deleted skip.
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].image_id, all[2].0);
        assert_eq!(jobs[0].entry_id, all[2].1);
        assert_eq!(jobs[0].path, "page2.png");
        assert_eq!(jobs[0].quad, quad());
        assert!(run.read_with(cx, |run, _cx| !run.is_done(all[0].0, all[0].1)));
    }

    #[gpui_kit::test]
    fn bulk_run_applies_per_unit_and_marks_done(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut styles = HashMap::new();
        styles.insert(all[0].1, bold_style());
        styles.insert(all[1].1, italic_style());
        styles.insert(all[2].1, bold_style());
        let classifier = fake_classifier(styles, &[], calls.clone());
        let dispatch = dispatch();

        let run_id = run
            .update(cx, |run, cx| {
                run.start_all(
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    classifier,
                    &model,
                    cx,
                )
            })
            .expect("run started");
        assert_eq!(run_id, 1);
        assert!(run.update(cx, |run, _cx| run.is_running()));

        wait_for_calls(&calls, 3);
        let accepted = run.update(cx, |run, cx| run.apply_staged(run_id, &model, cx));
        assert!(accepted);

        assert_eq!(entry_style(cx, &model, all[0].1), bold_style());
        assert_eq!(entry_style(cx, &model, all[1].1), italic_style());
        assert_eq!(entry_style(cx, &model, all[2].1), bold_style());
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Completed {
                run_id,
                applied: 3,
                total: 3
            }
        );
        assert_eq!(run.update(cx, |run, _cx| run.applied()), 3);
        assert_eq!(run.update(cx, |run, _cx| run.failed()), 0);
        assert_eq!(run.update(cx, |run, _cx| run.done_count()), 3);
        assert!(run.update(cx, |run, _cx| run.failures().is_empty()));
        for &(image_id, entry_id) in &all {
            assert!(run.update(cx, |run, _cx| run.is_done(image_id, entry_id)));
        }
        // A second bulk run has nothing left to classify.
        let again = run.update(cx, |run, cx| {
            run.start_all(
                OwnerId(1),
                &dispatch,
                snapshot(),
                fake_classifier(HashMap::new(), &[], calls.clone()),
                &model,
                cx,
            )
        });
        assert_eq!(again, None, "all entries done: nothing to start");
    }

    #[gpui_kit::test]
    fn per_unit_failure_keeps_siblings_and_is_retained(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut styles = HashMap::new();
        styles.insert(all[0].1, bold_style());
        styles.insert(all[2].1, bold_style());
        let classifier = fake_classifier(styles, &[all[1].1], calls.clone());
        let dispatch = dispatch();

        let run_id = run
            .update(cx, |run, cx| {
                run.start_all(
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    classifier,
                    &model,
                    cx,
                )
            })
            .expect("run started");
        wait_for_calls(&calls, 3);
        assert!(run.update(cx, |run, cx| run.apply_staged(run_id, &model, cx)));

        assert_eq!(entry_style(cx, &model, all[0].1), bold_style());
        assert_eq!(
            entry_style(cx, &model, all[1].1),
            EntryStyle::default(),
            "the failed unit wrote nothing"
        );
        assert_eq!(entry_style(cx, &model, all[2].1), bold_style());
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].entry_id, all[1].1);
        assert_eq!(failures[0].image_id, all[1].0);
        assert_eq!(failures[0].reason, "boom");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Completed {
                run_id,
                applied: 2,
                total: 3
            }
        );
        assert_eq!(run.update(cx, |run, _cx| run.failed()), 1);
        assert_eq!(run.update(cx, |run, _cx| run.done_count()), 2);
        assert!(!run.update(cx, |run, _cx| run.is_done(all[1].0, all[1].1)));
        let status =
            model.update(cx, |model, _cx| model.status().to_string());
        assert!(status.contains("2 applied, 1 failed"), "status: {status}");
    }

    #[gpui_kit::test]
    fn cancel_ignores_late_results(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        // Gate-blocked classifier: the producer thread parks
        // inside the first unit until the test releases it.
        let entered = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let gate = Arc::new((
            Mutex::new(false),
            std::sync::Condvar::new(),
        ));
        let classifier: StyleClassifier = {
            let entered = entered.clone();
            let gate = gate.clone();
            let released = released.clone();
            Arc::new(move |_job: &StyleJob| {
                entered.store(true, Ordering::SeqCst);
                let (lock, cvar) = &*gate;
                let mut open = lock.lock().expect("gate poisoned");
                while !*open {
                    open = cvar.wait(open).expect("gate poisoned");
                }
                released.store(true, Ordering::SeqCst);
                Ok(bold_style())
            })
        };
        let dispatch = dispatch();

        let run_id = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    classifier,
                    &model,
                    cx,
                )
            })
            .expect("single run started");
        assert!(run.update(cx, |run, _cx| run.is_running()));

        // Wait until the producer has actually entered the
        // gated classifier. Cancelling first lets the producer
        // observe the cancel flag in its loop and skip the unit
        // entirely, so the late-result path would never be
        // exercised; the new bound then times out on a loaded
        // runner (the pre-existing 500->10_000 widening cannot
        // absorb that race).
        for _ in 0..10_000 {
            if entered.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(entered.load(Ordering::SeqCst), "producer entered the unit");

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Cancelled { run_id }
        );

        // Release the producer; its late result lands in the
        // cancelled run's abandoned inbox only.
        {
            let (lock, cvar) = &*gate;
            *lock.lock().expect("gate poisoned") = true;
            cvar.notify_all();
        }
        for _ in 0..10_000 {
            if released.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(released.load(Ordering::SeqCst), "producer finished its unit");

        let accepted = run.update(cx, |run, cx| run.apply_staged(run_id, &model, cx));
        assert!(!accepted, "stale run applies nothing");
        assert_eq!(
            entry_style(cx, &model, all[0].1),
            EntryStyle::default(),
            "cancelled run wrote no style"
        );
        assert_eq!(run.update(cx, |run, _cx| run.applied()), 0);
        assert_eq!(run.update(cx, |run, _cx| run.done_count()), 0);
    }


    #[gpui_kit::test]
    fn stale_run_is_rejected_after_restart(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut styles = HashMap::new();
        styles.insert(all[0].1, bold_style());
        let dispatch = dispatch();

        let first = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    fake_classifier(styles.clone(), &[], calls.clone()),
                    &model,
                    cx,
                )
            })
            .expect("first run started");
        wait_for_calls(&calls, 1);
        // Cancel without applying, then restart: the first
        // run's staged result must never commit under the new id.
        run.update(cx, |run, cx| run.cancel(cx));
        let second = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    fake_classifier(styles, &[], calls.clone()),
                    &model,
                    cx,
                )
            })
            .expect("second run started");
        assert_eq!(second, first + 1);
        wait_for_calls(&calls, 2);

        assert!(
            !run.update(cx, |run, cx| run.apply_staged(first, &model, cx)),
            "the cancelled run's id is stale"
        );
        assert_eq!(entry_style(cx, &model, all[0].1), EntryStyle::default());
        assert!(run.update(cx, |run, cx| run.apply_staged(second, &model, cx)));
        assert_eq!(entry_style(cx, &model, all[0].1), bold_style());
    }

    #[gpui_kit::test]
    fn single_reopens_a_done_entry(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut styles = HashMap::new();
        styles.insert(all[0].1, bold_style());
        let dispatch = dispatch();

        let first = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    fake_classifier(styles.clone(), &[], calls.clone()),
                    &model,
                    cx,
                )
            })
            .expect("first run started");
        wait_for_calls(&calls, 1);
        assert!(run.update(cx, |run, cx| run.apply_staged(first, &model, cx)));
        assert!(run.update(cx, |run, _cx| run.is_done(all[0].0, all[0].1)));

        // Manual re-detect reopens: a different style lands.
        let mut styles2 = HashMap::new();
        styles2.insert(all[0].1, italic_style());
        let second = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    fake_classifier(styles2, &[], calls.clone()),
                    &model,
                    cx,
                )
            })
            .expect("reopened run started");
        assert_eq!(second, first + 1);
        wait_for_calls(&calls, 2);
        assert!(run.update(cx, |run, cx| run.apply_staged(second, &model, cx)));
        assert_eq!(entry_style(cx, &model, all[0].1), italic_style());
        assert_eq!(run.update(cx, |run, _cx| run.done_count()), 1);
    }

    #[gpui_kit::test]
    fn outcome_for_another_job_is_ignored(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut styles = HashMap::new();
        styles.insert(all[0].1, bold_style());
        let dispatch = dispatch();
        let run_id = run
            .update(cx, |run, cx| {
                run.start_single(
                    all[0].0,
                    all[0].1,
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    fake_classifier(styles, &[], calls.clone()),
                    &model,
                    cx,
                )
            })
            .expect("run started");
        wait_for_calls(&calls, 1);
        // Deliver a UnitFinished for a job this run never
        // submitted: the staged result must stay uncommitted.
        run.update(cx, |run, cx| {
            run.on_outcome(
                EngineOutcome::UnitFinished {
                    job_id: 999_999,
                    owner: OwnerId(1),
                    kind: JobKind::Styling,
                },
                &model,
                cx,
            );
        });
        assert_eq!(entry_style(cx, &model, all[0].1), EntryStyle::default());
        assert!(run.update(cx, |run, _cx| run.is_running()));
        // The real run id still applies cleanly afterwards.
        assert!(run.update(cx, |run, cx| run.apply_staged(run_id, &model, cx)));
        assert_eq!(entry_style(cx, &model, all[0].1), bold_style());
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn start_single_rejects_missing_or_deleted_entry(cx: &mut TestAppContext) {
        let (model, run, all) = setup(cx);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let classifier = fake_classifier(HashMap::new(), &[], calls.clone());
        let dispatch = dispatch();
        model.update(cx, |model, cx| {
            model.delete_entry(all[1].1, cx);
        });
        let deleted = run.update(cx, |run, cx| {
            run.start_single(
                all[1].0,
                all[1].1,
                OwnerId(1),
                &dispatch,
                snapshot(),
                classifier.clone(),
                &model,
                cx,
            )
        });
        assert_eq!(deleted, None, "deleted entries never classify");
        let wrong_image = run.update(cx, |run, cx| {
            run.start_single(
                all[2].0,
                all[0].1,
                OwnerId(1),
                &dispatch,
                snapshot(),
                classifier,
                &model,
                cx,
            )
        });
        assert_eq!(wrong_image, None, "the entry belongs to another image");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Idle
        );
        assert!(calls.lock().expect("calls poisoned").is_empty());
    }
}
