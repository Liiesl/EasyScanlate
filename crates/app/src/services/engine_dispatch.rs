//! EngineQueue dispatch service (issue #148, plan section 6.1):
//! the shell-owned replacement for the legacy
//! src/app/queue.rs dispatch_pending.
//!
//! Ownership: one EngineDispatch lives in the ShellServices
//! bundle (shell/services.rs) next to the EngineHandle it shares
//! the pool with. Run entities (#149-#153) never touch the queue
//! directly: they register as an owner, submit jobs with their
//! work closures, and keep the returned JobGuard in the run's
//! task field. Dropping the guard (or the owner registration)
//! cancels the job: producer flag set, consumer Task dropped,
//! queue weight freed.
//!
//! Dispatch semantics are the legacy ones, unchanged:
//! EngineQueue::try_pop_dispatchable applies the weight cap
//! (POOL_CAPACITY 5), priority scan, and FIFO tie-break (the
//! engine-pool queue tests pin those numbers; this service adds
//! no second ordering rule). After a job finishes, its slot is
//! completed and dispatch_pending runs again to backfill the
//! next dispatchable job - the legacy complete-then-dispatch
//! tail, minus the Iced Task batching. No polling: completion
//! of a consumer task drives the next dispatch directly.
//!
//! Execution: a submitted job runs either on background_spawn
//! (a future built by the caller's factory from the popped
//! QueuedJob and the submit-time SettingsSnapshot) or on a
//! dedicated bridge thread (a producer closure feeding
//! EngineOutcomes over the bridge channel while the dispatch
//! consumer delivers them). Blocking engine work therefore
//! never runs on the foreground executor: the factory itself
//! only captures payloads and builds the future; the future
//! body is polled on the background executor.
//!
//! Snapshots (ADR-0001 D7): submit takes a SettingsSnapshot by
//! value and stores it with the job. The snapshot is taken on
//! the foreground at submit time and handed to the background
//! work by clone; background jobs never receive an entity, the
//! settings store, or any GPUI context. A job that waits in the
//! queue runs against its submit-time snapshot, not whatever
//! settings became current while it waited.
//!
//! Delivery: outcomes go to the owning run entity through the
//! WeakEntity captured at register_owner time. If the entity is
//! gone (tab closed mid-run), the outcome is dropped and the
//! queue slot still completes - weight is never leaked by a
//! dead owner. A threaded producer's channel close is itself
//! delivered as the terminal `EngineOutcome::StreamClosed`
//! before the slot completes, so a run whose producer exits
//! early fails instead of waiting for units that never come.
//! Delivery happens before the slot completes, so
//! a handler may submit follow-up pipeline jobs into the freed
//! capacity pattern legacy handlers used (complete-then-next
//! dispatch runs after delivery returns).
//!
//! Cancellation edges: cancelling a running job frees its
//! weight synchronously (guard drop needs no App context).
//! Cancelling a still-queued job removes its work slot; the
//! queue entry itself is skipped lazily at dispatch time
//! (complete_by_id, no weight was ever reserved for it) - the
//! legacy closed-tab pattern. Redispatch after a guard-drop
//! cancellation waits for the next submit, completion, or
//! explicit dispatch_pending call that has an App context.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::{App, AppContext as _, AsyncApp, Context, Task, WeakEntity};

use easyscanlate_engine_pool::{EngineOutcome, JobKind, OwnerId, QueuedJob};

use crate::services::bridge::{BridgeSender, spawn_thread_with_cancel};
use crate::settings_state::SettingsSnapshot;
use crate::shell::services::EngineHandle;

/// Type-erased owner sink: delivers one outcome to its run
/// entity, returning false when the entity is already gone.
type OwnerSink =
    Arc<Mutex<Box<dyn FnMut(EngineOutcome, &mut AsyncApp) -> bool + Send + 'static>>>;

/// Caller work factory for the background_spawn path: given the
/// popped job and the submit-time snapshot, build the future to
/// run off-foreground. The factory runs on the foreground at
/// dispatch time and must only capture payloads / build the
/// future - blocking work belongs in the future body.
type WorkFactory = Box<
    dyn FnOnce(QueuedJob, SettingsSnapshot) -> Pin<Box<dyn Future<Output = EngineOutcome> + Send>>
        + Send
        + 'static,
>;

/// Caller producer for the bridge-thread path: runs wholly on a
/// dedicated std thread, sending outcomes over the bridge. It
/// receives the popped job and submit-time snapshot clones plus
/// the cancel flag it should poll between blocking steps.
type ThreadProducer = Box<
    dyn FnOnce(QueuedJob, SettingsSnapshot, BridgeSender<EngineOutcome>, Arc<AtomicBool>)
        + Send
        + 'static,
>;

enum PendingWork {
    Future(WorkFactory),
    Threaded(ThreadProducer),
}

/// One popped job ready to run: a future for the background
/// executor, or the receiver of its bridge-thread producer.
enum Launch {
    Future {
        job_id: u64,
        future: Pin<Box<dyn Future<Output = EngineOutcome> + Send>>,
    },
    Threaded {
        job_id: u64,
        owner: OwnerId,
        kind: JobKind,
        rx: crate::services::bridge::BridgeReceiver<EngineOutcome>,
    },
}

impl Launch {
    fn job_id(&self) -> u64 {
        match self {
            Launch::Future { job_id, .. } => *job_id,
            Launch::Threaded { job_id, .. } => *job_id,
        }
    }
}

struct JobSlot {
    owner: OwnerId,
    snapshot: SettingsSnapshot,
    work: Option<PendingWork>,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
}

struct OwnerEntry {
    token: u64,
    sink: OwnerSink,
}

#[derive(Default)]
struct DispatchInner {
    owners: HashMap<OwnerId, OwnerEntry>,
    jobs: HashMap<u64, JobSlot>,
    next_token: u64,
}

/// Shell-owned engine dispatch service. Cloneable like the
/// EngineHandle beside it in ShellServices: clones share the one
/// pool (through the handle) and the one owner/job registry
/// (through the Arc inner).
#[derive(Clone)]
pub(crate) struct EngineDispatch {
    engines: EngineHandle,
    inner: Arc<Mutex<DispatchInner>>,
}

impl EngineDispatch {
    /// Build the service over the shell's one engine handle.
    pub(crate) fn new(engines: EngineHandle) -> Self {
        Self {
            engines,
            inner: Arc::new(Mutex::new(DispatchInner::default())),
        }
    }

    /// The shared engine pool handle this service dispatches on.
    pub(crate) fn engines(&self) -> &EngineHandle {
        &self.engines
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, DispatchInner> {
        self.inner.lock().expect("engine dispatch mutex poisoned")
    }

    /// Register the run entity receiving outcomes for owner.
    ///
    /// The entity is captured weakly: registration never keeps a
    /// run (or tab) alive. Re-registering an owner replaces its
    /// sink; the previous registration guard becomes inert (its
    /// token no longer matches). Keep the returned guard in the
    /// run owner for the run's lifetime: dropping it unregisters
    /// the sink and cancels the owner's queued and running jobs.
    pub(crate) fn register_owner<E>(
        &self,
        owner: OwnerId,
        entity: WeakEntity<E>,
        mut on_outcome: impl FnMut(&mut E, EngineOutcome, &mut Context<E>) + Send + 'static,
    ) -> OwnerRegistration
    where
        E: 'static,
    {
        let sink: OwnerSink = Arc::new(Mutex::new(Box::new(
            move |outcome: EngineOutcome, cx: &mut AsyncApp| {
                entity
                    .update(cx, |this, ctx| on_outcome(this, outcome, ctx))
                    .is_ok()
            },
        )));
        let mut inner = self.lock_inner();
        inner.next_token = inner.next_token.wrapping_add(1);
        let token = inner.next_token;
        inner.owners.insert(owner, OwnerEntry { token, sink });
        OwnerRegistration {
            dispatch: self.clone(),
            owner,
            token,
        }
    }

    /// Remove an owner's sink without cancelling its jobs (the
    /// queued/running jobs then complete with outcomes dropped).
    /// Dropping the OwnerRegistration instead also cancels them.
    pub(crate) fn unregister_owner(&self, owner: OwnerId) {
        self.lock_inner().owners.remove(&owner);
    }

    fn unregister_owner_token(&self, owner: OwnerId, token: u64) {
        let mut inner = self.lock_inner();
        let current = inner.owners.get(&owner).map(|entry| entry.token);
        if current == Some(token) {
            inner.owners.remove(&owner);
        }
    }

    /// Enqueue a job for owner and dispatch what fits.
    ///
    /// The factory is stored with the job until the queue pops
    /// it; the snapshot travels with the slot, so queued jobs
    /// run against submit-time settings (see module docs).
    /// Returns the queued job (its id correlates every delivered
    /// outcome) and the guard the run keeps in its task field.
    pub(crate) fn submit<Fut>(
        &self,
        cx: &mut App,
        owner: OwnerId,
        kind: JobKind,
        snapshot: SettingsSnapshot,
        work: impl FnOnce(QueuedJob, SettingsSnapshot) -> Fut + Send + 'static,
    ) -> (QueuedJob, JobGuard)
    where
        Fut: Future<Output = EngineOutcome> + Send + 'static,
    {
        let factory: WorkFactory =
            Box::new(move |job, snap| Box::pin(work(job, snap)) as Pin<Box<dyn Future<Output = EngineOutcome> + Send>>);
        self.submit_work(cx, owner, kind, snapshot, PendingWork::Future(factory))
    }

    /// Enqueue a job whose work runs on a dedicated bridge
    /// thread: the producer streams EngineOutcomes over the
    /// bridge channel and the job completes when the channel
    /// closes (producer returned or every sender dropped).
    /// Streaming engines (OCR recv loop parity) use this path;
    /// one-shot builds use submit.
    pub(crate) fn submit_threaded(
        &self,
        cx: &mut App,
        owner: OwnerId,
        kind: JobKind,
        snapshot: SettingsSnapshot,
        producer: impl FnOnce(
            QueuedJob,
            SettingsSnapshot,
            BridgeSender<EngineOutcome>,
            Arc<AtomicBool>,
        ) + Send
        + 'static,
    ) -> (QueuedJob, JobGuard) {
        let boxed: ThreadProducer = Box::new(producer);
        self.submit_work(cx, owner, kind, snapshot, PendingWork::Threaded(boxed))
    }

    fn submit_work(
        &self,
        cx: &mut App,
        owner: OwnerId,
        kind: JobKind,
        snapshot: SettingsSnapshot,
        work: PendingWork,
    ) -> (QueuedJob, JobGuard) {
        let job = self.engines.lock().queue.enqueue(owner, kind);
        let cancel = Arc::new(AtomicBool::new(false));
        self.lock_inner().jobs.insert(
            job.id,
            JobSlot {
                owner,
                snapshot,
                work: Some(work),
                cancel: cancel.clone(),
                task: None,
            },
        );
        self.dispatch_pending(cx);
        let guard = JobGuard {
            dispatch: self.clone(),
            job_id: job.id,
            cancel,
        };
        (job, guard)
    }

    /// Pop every dispatchable job the queue weights allow and
    /// start its work off-foreground. Called after submit and
    /// after each completion (the legacy dispatch_pending tail);
    /// safe to call any time - it is a no-op when no pending job
    /// fits the remaining weight or no work slot exists (a
    /// cancelled queued job is completed and skipped here).
    pub(crate) fn dispatch_pending(&self, cx: &mut App) {
        while let Some(launch) = self.launch_next() {
            let job_id = launch.job_id();
            let this = self.clone();
            let task = match launch {
                Launch::Future { future, .. } => {
                    cx.spawn(async move |cx| {
                        let outcome = cx.background_spawn(future).await;
                        this.finish_job(cx, job_id, Some(outcome));
                    })
                }
                Launch::Threaded { owner, kind, mut rx, .. } => {
                    cx.spawn(async move |cx| {
                        while let Some(outcome) = rx.recv().await {
                            this.deliver(cx, owner, outcome);
                        }
                        // The producer returned (or panicked):
                        // the channel close is this job's
                        // terminal outcome, so a run still
                        // waiting on units fails instead of
                        // hanging at pending > 0.
                        this.finish_job(
                            cx,
                            job_id,
                            Some(EngineOutcome::StreamClosed { job_id, owner, kind }),
                        );
                    })
                }
            };
            self.store_task(job_id, task);
        }
    }

    /// dispatch_pending from a consumer task context (the
    /// completion tail runs inside the finishing job's own
    /// foreground task, whose context is AsyncApp, not App).
    /// Same loop as dispatch_pending over the async context.
    fn dispatch_pending_async(&self, cx: &mut AsyncApp) {
        while let Some(launch) = self.launch_next() {
            let job_id = launch.job_id();
            let this = self.clone();
            let task = match launch {
                Launch::Future { future, .. } => {
                    cx.spawn(async move |cx| {
                        let outcome = cx.background_spawn(future).await;
                        this.finish_job(cx, job_id, Some(outcome));
                    })
                }
                Launch::Threaded { owner, kind, mut rx, .. } => {
                    cx.spawn(async move |cx| {
                        while let Some(outcome) = rx.recv().await {
                            this.deliver(cx, owner, outcome);
                        }
                        // The producer returned (or panicked):
                        // the channel close is this job's
                        // terminal outcome, so a run still
                        // waiting on units fails instead of
                        // hanging at pending > 0.
                        this.finish_job(
                            cx,
                            job_id,
                            Some(EngineOutcome::StreamClosed { job_id, owner, kind }),
                        );
                    })
                }
            };
            self.store_task(job_id, task);
        }
    }

    /// Pop the next dispatchable job and prepare its launch:
    /// the work future ready for background_spawn, or the
    /// bridge receiver for a threaded producer (spawned here).
    /// Returns None when no pending job fits the remaining
    /// weight; cancelled queued jobs are completed and skipped.
    fn launch_next(&self) -> Option<Launch> {
        loop {
            let job = self.engines.lock().queue.try_pop_dispatchable()?;
            let taken = {
                let mut inner = self.lock_inner();
                match inner.jobs.get_mut(&job.id) {
                    Some(slot) => slot.work.take().map(|work| {
                        (
                            work,
                            slot.snapshot.clone(),
                            slot.owner,
                            slot.cancel.clone(),
                        )
                    }),
                    None => None,
                }
            };
            let Some((work, snapshot, owner, cancel)) = taken else {
                // Cancelled while queued (or never submitted
                // through this service): free the reserved
                // weight and keep scanning, legacy parity.
                self.engines.lock().queue.complete_by_id(job.id);
                continue;
            };
            let job_id = job.id;
            return Some(match work {
                PendingWork::Future(factory) => {
                    let future = factory(job.clone(), snapshot);
                    Launch::Future { job_id, future }
                }
                PendingWork::Threaded(producer) => {
                    let kind = job.kind;
                    let rx = spawn_thread_with_cancel(
                        move |tx, flag| producer(job.clone(), snapshot, tx, flag),
                        cancel,
                    );
                    Launch::Threaded { job_id, owner, kind, rx }
                }
            });
        }
    }

    fn store_task(&self, job_id: u64, task: Task<()>) {
        let mut inner = self.lock_inner();
        match inner.jobs.get_mut(&job_id) {
            Some(slot) => slot.task = Some(task),
            None => drop(task),
        }
    }

    /// Deliver one outcome to its owner sink, if registered.
    /// A dead entity makes the weak update fail inside the sink;
    /// the outcome is then dropped (returns false signal ignored
    /// here - slot accounting belongs to finish_job).
    fn deliver(&self, cx: &mut AsyncApp, owner: OwnerId, outcome: EngineOutcome) {
        let sink = {
            let inner = self.lock_inner();
            inner.owners.get(&owner).map(|entry| entry.sink.clone())
        };
        if let Some(sink) = sink {
            let mut sink = sink.lock().expect("engine owner sink poisoned");
            let _ = (*sink)(outcome, cx);
        }
    }

    /// Completion tail for one job: deliver its final outcome
    /// (future path), detach its own consumer task handle,
    /// complete the queue slot, and backfill dispatch.
    fn finish_job(&self, cx: &mut AsyncApp, job_id: u64, outcome: Option<EngineOutcome>) {
        let owner = {
            let inner = self.lock_inner();
            inner.jobs.get(&job_id).map(|slot| slot.owner)
        };
        if let (Some(outcome), Some(owner)) = (outcome, owner) {
            self.deliver(cx, owner, outcome);
        }
        let slot = self.lock_inner().jobs.remove(&job_id);
        if let Some(mut slot) = slot {
            if let Some(task) = slot.task.take() {
                // The finishing task detaches its own handle:
                // dropping it here would cancel the very poll
                // that is completing the job.
                task.detach();
            }
        }
        self.engines.lock().queue.complete_by_id(job_id);
        self.dispatch_pending_async(cx);
    }

    /// Cancel one job by id (guard-drop path): set its producer
    /// flag, drop its consumer task (cancelling the foreground
    /// consumer and, for threaded jobs, the bridge receiver),
    /// remove its work slot, and free queue weight if running.
    /// Idempotent: a finished or unknown id is a no-op apart
    /// from a harmless complete_by_id miss.
    pub(crate) fn cancel_job(&self, job_id: u64) {
        let slot = self.lock_inner().jobs.remove(&job_id);
        if let Some(slot) = slot {
            slot.cancel.store(true, Ordering::SeqCst);
            // Dropping the stored Task cancels the consumer;
            // dropping the slot drops the bridge receiver for
            // threaded jobs, so producer sends start failing.
            drop(slot.task);
        }
        self.engines.lock().queue.complete_by_id(job_id);
    }

    /// Cancel every queued and running job for owner and remove
    /// its sink (OwnerRegistration drop path).
    pub(crate) fn cancel_owner(&self, owner: OwnerId) {
        self.lock_inner().owners.remove(&owner);
        let pending = self.engines.lock().queue.cancel_pending_for_owner(owner);
        for job in &pending {
            let slot = self.lock_inner().jobs.remove(&job.id);
            if let Some(slot) = slot {
                slot.cancel.store(true, Ordering::SeqCst);
                drop(slot.task);
            }
        }
        let running: Vec<u64> = {
            let inner = self.lock_inner();
            inner
                .jobs
                .iter()
                .filter(|(_id, slot)| slot.owner == owner)
                .map(|(id, _slot)| *id)
                .collect()
        };
        for job_id in running {
            self.cancel_job(job_id);
        }
    }
}

/// Registration handle: while it lives, owner outcomes deliver
/// to the registered entity. Dropping it unregisters the sink
/// and cancels the owner's jobs (thread close parity: a closed
/// tab must not leave queued weight behind).
pub(crate) struct OwnerRegistration {
    dispatch: EngineDispatch,
    owner: OwnerId,
    token: u64,
}

impl OwnerRegistration {
    /// Unregister without cancelling jobs (outcomes then drop).
    pub(crate) fn unregister(self) {
        self.dispatch.unregister_owner_token(self.owner, self.token);
        std::mem::forget(self);
    }
}

impl Drop for OwnerRegistration {
    fn drop(&mut self) {
        let token_matches = {
            let inner = self.dispatch.lock_inner();
            inner
                .owners
                .get(&self.owner)
                .map(|entry| entry.token == self.token)
                .unwrap_or(false)
        };
        if token_matches {
            self.dispatch.cancel_owner(self.owner);
        } else {
            // Replaced by a newer registration for this owner:
            // dropping the stale guard must not unregister or
            // cancel the current owner's jobs.
            self.dispatch.unregister_owner_token(self.owner, self.token);
        }
    }
}

/// Handle to one submitted job, stored by the run entity in its
/// task field. Dropping it cancels the job (see cancel_job);
/// dropping it after the job already finished is a no-op.
pub(crate) struct JobGuard {
    dispatch: EngineDispatch,
    job_id: u64,
    cancel: Arc<AtomicBool>,
}

impl JobGuard {
    /// The queue job id correlating this run's outcomes.
    pub(crate) fn job_id(&self) -> u64 {
        self.job_id
    }

    /// The job's cancel flag (shared with its producer thread
    /// on the threaded path; also set by any cancel path).
    pub(crate) fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        self.dispatch.cancel_job(self.job_id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use gpui_kit::{AppContext as _, TestAppContext};

    use easyscanlate_engine_pool::{EngineOutcome, JobKind, OcrMode, OwnerId};
    use easyscanlate_settings::InpaintBackend;

    use crate::services::engine_dispatch::EngineDispatch;
    use crate::settings_state::{SettingsSnapshot, SettingsState};
    use crate::shell::services::EngineHandle;

    struct Probe {
        delivered: Vec<u64>,
    }

    fn font_snapshot(font_size: u32) -> SettingsSnapshot {
        SettingsSnapshot::new(easyscanlate_settings::Settings {
            ui_font_size: font_size,
            ..easyscanlate_settings::Settings::default()
        })
    }

    fn unit_outcome(job: &easyscanlate_engine_pool::QueuedJob) -> EngineOutcome {
        EngineOutcome::UnitFinished {
            job_id: job.id,
            owner: job.owner,
            kind: job.kind,
        }
    }

    fn register_probe(
        cx: &mut TestAppContext,
        dispatch: &EngineDispatch,
        owner: OwnerId,
    ) -> (gpui_kit::Entity<Probe>, crate::services::engine_dispatch::OwnerRegistration) {
        let probe = cx.new(|_| Probe { delivered: Vec::new() });
        let weak = probe.downgrade();
        let registration = dispatch.register_owner(owner, weak, |probe, outcome, _cx| {
            probe.delivered.push(outcome.job_id());
        });
        (probe, registration)
    }

    #[gpui_kit::test]
    fn dispatch_respects_queue_priority_and_weight(cx: &mut TestAppContext) {
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let owner = OwnerId(1);
        let (probe, _registration) = register_probe(cx, &dispatch, owner);

        // A blocker job (OCR w4, never finishes) fills capacity
        // so the remaining jobs are genuinely pending and the
        // queue priority scan decides between them.
        let (_blocker, blocker_guard) = cx.update(|cx| {
            dispatch.submit(cx, owner, JobKind::Ocr(OcrMode::Auto), font_snapshot(18),
                |_job, _snap| async move {
                    std::future::pending::<EngineOutcome>().await
                })
        });
        let lama = cx.update(|cx| {
            let (job, guard) = dispatch.submit(
                cx,
                owner,
                JobKind::Inpaint(InpaintBackend::Lama),
                font_snapshot(18),
                |job, _snap| async move { unit_outcome(&job) },
            );
            (job, guard)
        });
        let telea = cx.update(|cx| {
            let (job, guard) = dispatch.submit(
                cx,
                owner,
                JobKind::Inpaint(InpaintBackend::Telea),
                font_snapshot(18),
                |job, _snap| async move { unit_outcome(&job) },
            );
            (job, guard)
        });
        let styling = cx.update(|cx| {
            let (job, guard) = dispatch.submit(
                cx,
                owner,
                JobKind::Styling,
                font_snapshot(18),
                |job, _snap| async move { unit_outcome(&job) },
            );
            (job, guard)
        });
        let _guards = (lama.1, telea.1, styling.1);
        let lama = lama.0;
        let telea = telea.0;
        let styling = styling.0;

        // Synchronous submit-time state: blocker (w4) + backfilled
        // Telea (w1, prio 0 despite Lama enqueued before it) fill
        // the pool; Lama (w4) and Styling (w2) stay pending.
        {
            let pool = handle.lock();
            assert_eq!(pool.queue.used_weight(), 5);
            assert_eq!(pool.queue.pending_len(), 2);
            let pending_ids: Vec<u64> =
                pool.queue.pending_jobs().iter().map(|j| j.id).collect();
            assert_eq!(pending_ids, vec![lama.id, styling.id]);
        }

        // Freeing the blocker backfills by priority, not FIFO:
        // Styling (prio 1) runs before the older Lama (prio 5).
        drop(blocker_guard);
        cx.update(|cx| dispatch.dispatch_pending(cx));
        {
            let pool = handle.lock();
            assert_eq!(pool.queue.pending_len(), 1);
            assert_eq!(pool.queue.pending_jobs()[0].id, lama.id);
            assert_eq!(pool.queue.used_weight(), 3, "telea w1 + styling w2");
        }

        cx.run_until_parked();

        // Lama, enqueued first among the three, delivers last:
        // Telea backfilled ahead of it and Styling outranked it.
        let delivered = probe.read_with(cx, |p, _cx| p.delivered.clone());
        assert_eq!(delivered.len(), 3);
        assert_eq!(delivered[2], lama.id, "lowest priority job delivers last");
        let mut first_two = delivered[..2].to_vec();
        first_two.sort_unstable();
        let mut expected = vec![telea.id, styling.id];
        expected.sort_unstable();
        assert_eq!(first_two, expected);
        let pool = handle.lock();
        assert_eq!(pool.queue.used_weight(), 0);
        assert_eq!(pool.queue.pending_len(), 0);
    }

    #[gpui_kit::test]
    fn dispatch_passes_the_submit_time_settings_snapshot(cx: &mut TestAppContext) {
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let owner = OwnerId(2);
        let (probe, _registration) = register_probe(cx, &dispatch, owner);

        // Snapshot taken at font 20 from the settings entity,
        // then the live settings move on to 30 before submit.
        let settings_entity = cx.new(|_| {
            SettingsState::new(easyscanlate_settings::Settings {
                ui_font_size: 20,
                ..easyscanlate_settings::Settings::default()
            })
        });
        let snapshot = settings_entity.read_with(cx, |state, _cx| state.snapshot());
        settings_entity.update(cx, |state, cx| {
            state.replace(
                easyscanlate_settings::Settings {
                    ui_font_size: 30,
                    ..easyscanlate_settings::Settings::default()
                },
                cx,
            )
        });

        let recorded: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        let recorded_in_work = recorded.clone();
        let (job, _guard) = cx.update(|cx| {
            dispatch.submit(
                cx,
                owner,
                JobKind::Styling,
                snapshot,
                move |job, snap| {
                    let recorded = recorded_in_work.clone();
                    async move {
                        *recorded.lock().expect("record poisoned") =
                            Some(snap.settings().ui_font_size);
                        unit_outcome(&job)
                    }
                },
            )
        });

        cx.run_until_parked();
        assert_eq!(
            *recorded.lock().expect("record poisoned"),
            Some(20),
            "background work reads the submit-time snapshot, never live GPUI state"
        );
        assert_eq!(probe.read_with(cx, |p, _cx| p.delivered.clone()), vec![job.id]);
    }

    #[gpui_kit::test]
    fn dropping_the_guard_cancels_threaded_work_and_frees_weight(cx: &mut TestAppContext) {
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let owner = OwnerId(3);
        let (_probe, _registration) = register_probe(cx, &dispatch, owner);

        let producer_saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_clone = producer_saw_cancel.clone();
        let (_job, guard) = cx.update(|cx| {
            dispatch.submit_threaded(
                cx,
                owner,
                JobKind::Ocr(OcrMode::Auto),
                font_snapshot(18),
                move |_job, _snap, _tx, cancel| {
                    // Blocking producer loop: park on the flag
                    // (bounded so a broken cancel cannot hang
                    // the test process).
                    for _ in 0..5_000 {
                        if cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    saw_clone.store(cancel.load(Ordering::SeqCst), Ordering::SeqCst);
                },
            )
        });
        let guard_flag = guard.cancel_flag().clone();
        assert_eq!(handle.lock().queue.used_weight(), 4);
        assert!(!guard_flag.load(Ordering::SeqCst));

        drop(guard);
        assert!(guard_flag.load(Ordering::SeqCst), "guard drop sets the producer flag");
        assert_eq!(
            handle.lock().queue.used_weight(),
            0,
            "guard drop frees the running slot synchronously"
        );
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn closed_thread_channel_completes_the_job_and_dispatches_the_next(cx: &mut TestAppContext) {
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let owner = OwnerId(4);
        let (probe, _registration) = register_probe(cx, &dispatch, owner);

        // First OCR job (w4) runs on a bridge thread that streams
        // its outcome, closes its channel, and signals BEFORE
        // the consumer is ever polled - deterministic under the
        // GPUI test scheduler, which panics on cross-thread
        // wake activity (the wake-on-close path itself is pinned
        // by the pure bridge tests). The second OCR job (w4)
        // stays queued until the first slot completes.
        let done = Arc::new(AtomicBool::new(false));
        let done_in_producer = done.clone();
        let (first, _guard1) = cx.update(|cx| {
            dispatch.submit_threaded(
                cx,
                owner,
                JobKind::Ocr(OcrMode::Auto),
                font_snapshot(18),
                move |job, _snap, tx, _cancel| {
                    let _ = tx.send(unit_outcome(&job));
                    drop(tx);
                    done_in_producer.store(true, Ordering::SeqCst);
                },
            )
        });
        let (second, _guard2) = cx.update(|cx| {
            dispatch.submit(
                cx,
                owner,
                JobKind::Ocr(OcrMode::Manual),
                font_snapshot(18),
                |job, _snap| async move { unit_outcome(&job) },
            )
        });
        assert_eq!(handle.lock().queue.pending_len(), 1);
        for _ in 0..5_000 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(done.load(Ordering::SeqCst), "producer closed its channel");

        cx.run_until_parked();
        assert_eq!(
            probe.read_with(cx, |p, _cx| p.delivered.clone()),
            vec![first.id, first.id, second.id],
            "streamed outcome, then the channel-close outcome, deliver for job one; job two dispatches"
        );
        let pool = handle.lock();
        assert_eq!(pool.queue.used_weight(), 0);
        assert_eq!(pool.queue.pending_len(), 0);
    }

    #[gpui_kit::test]
    fn channel_close_delivers_the_terminal_stream_outcome(cx: &mut TestAppContext) {
        struct CloseProbe {
            closed: Vec<u64>,
        }

        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        let owner = OwnerId(5);
        let probe = cx.new(|_| CloseProbe { closed: Vec::new() });
        let _registration = dispatch.register_owner(
            owner,
            probe.downgrade(),
            |probe, outcome, _cx| {
                if let EngineOutcome::StreamClosed { job_id, .. } = outcome {
                    probe.closed.push(job_id);
                }
            },
        );

        // The producer exits before sending any unit: the channel
        // close is the only terminal signal the owner receives.
        let done = Arc::new(AtomicBool::new(false));
        let done_in_producer = done.clone();
        let (job, _guard) = cx.update(|cx| {
            dispatch.submit_threaded(
                cx,
                owner,
                JobKind::Segment,
                font_snapshot(18),
                move |_job, _snap, tx, _cancel| {
                    // Close the channel before signaling so the
                    // consumer never parks on an open channel
                    // (the test scheduler forbids cross-thread
                    // wake activity).
                    drop(tx);
                    done_in_producer.store(true, Ordering::SeqCst);
                },
            )
        });
        for _ in 0..5_000 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(done.load(Ordering::SeqCst), "producer returned");

        cx.run_until_parked();
        assert_eq!(
            probe.read_with(cx, |probe, _cx| probe.closed.clone()),
            vec![job.id],
            "the closed bridge channel delivers the terminal StreamClosed outcome"
        );
        let pool = handle.lock();
        assert_eq!(pool.queue.used_weight(), 0);
        assert_eq!(pool.queue.pending_len(), 0);
    }
}
