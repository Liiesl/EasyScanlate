//! TranslateRun: the owned translation-run entity (issue
//! #133, plan sections 4.2 and 6.1).
//!
//! One run at a time per editor. A dispatch snapshots
//! everything the background work needs into owned data
//! (the target snapshot and the provider snapshot: the pure
//! provider DTO, the model id, and the API key resolved at
//! dispatch time, mirroring ADR-0001 D7's rule that background
//! jobs receive snapshots, never live entities), mints a
//! run id, and spawns the foreground task that awaits the
//! pure translation service. Dropping or replacing the task
//! handle cancels the work; a completion carrying a run id
//! that is no longer current (cancelled or superseded) is
//! rejected instead of overwriting newer state.
//!
//! Completion applies through the project translation
//! glue (super::super::translation): a batch lands in one
//! coherent model update, per-entry failures are retained
//! on this entity for display and retry, and successful
//! entries are never dropped because a sibling failed.
//! This entity never touches the legacy tree and knows
//! nothing about pipeline orchestration (issue #154).

use easyscanlate_model::{EntryId, ImageId, ProfileId};
use easyscanlate_translation::{Provider, TranslateItem};
use gpui_kit::{AppContext as _, Context, Entity, EventEmitter, SharedString, Task};

use super::super::model::ProjectModel;
use super::super::translation::{
    apply_batch_results, apply_retranslate_result, retranslate_status, strip_surrounding_quotes,
};

/// The dispatch target, snapshotted at click time from the
/// results-panel payload: provider/model wire ids, the
/// target language, the resolved target profile name the
/// results land in, and the base profile the source text
/// was resolved through (None = the entries' own OCR text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslateTargetSnapshot {
    pub(crate) provider_id: String,
    pub(crate) model_id: String,
    pub(crate) lang: SharedString,
    pub(crate) target_profile_name: String,
    pub(crate) base: Option<ProfileId>,
}

/// Owned provider snapshot for one run: the gateway DTO and
/// credentials resolved from the translation session at
/// dispatch. Carried into the async work by value; no
/// session entity handle crosses into the task.
#[derive(Debug, Clone)]
pub(crate) struct ProviderSnapshot {
    pub(crate) provider: Provider,
    pub(crate) model_id: String,
    pub(crate) api_key: Option<String>,
}

/// One entry to translate, snapshotted from the project at
/// dispatch: stable ids, the wire filename tag, and the
/// source text (base-profile resolved). Completion
/// re-checks all of it before writing (staleness).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslateJob {
    pub(crate) image_id: ImageId,
    pub(crate) entry_id: EntryId,
    pub(crate) filename: String,
    pub(crate) source_text: String,
}

/// A batch dispatch: target snapshot plus every visible
/// entry job, in model order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchPlan {
    pub(crate) target: TranslateTargetSnapshot,
    pub(crate) jobs: Vec<TranslateJob>,
}

/// A single-entry retranslate dispatch: the job plus the
/// same-image context window the pure service builds its
/// prompt from. No PartialEq: the pure TranslateItem
/// context DTO does not implement it.
#[derive(Debug, Clone)]
pub(crate) struct RetranslatePlan {
    pub(crate) target: TranslateTargetSnapshot,
    pub(crate) job: TranslateJob,
    pub(crate) context: Vec<TranslateItem>,
}

/// One entry's failure, retained after a run so the editor
/// can surface it and retry exactly that entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryFailure {
    pub(crate) image_id: ImageId,
    pub(crate) entry_id: EntryId,
    pub(crate) reason: String,
}

/// Explicit run state. The previous outcome stays readable
/// after completion or failure; a new dispatch replaces it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum TranslateRunStatus {
    #[default]
    Idle,
    Running {
        run_id: u64,
        total: usize,
    },
    Completed {
        run_id: u64,
        saved: usize,
        total: usize,
    },
    Failed {
        run_id: u64,
        message: String,
    },
    /// Test-only: no production path cancels a translation run
    /// (the retry/close flows drop the task instead).
    #[cfg(test)]
    Cancelled {
        run_id: u64,
    },
}

/// Semantic facts emitted by the run for owners that react
/// beyond redraws (status line, command policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TranslateRunEvent {
    Started {
        run_id: u64,
        total: usize,
    },
    Finished {
        run_id: u64,
        saved: usize,
        total: usize,
    },
    Failed {
        run_id: u64,
        message: String,
    },
    #[cfg(test)]
    Cancelled {
        run_id: u64,
    },
}

#[derive(Debug, Clone)]
enum PendingRun {
    Batch(BatchPlan),
    Retranslate(RetranslatePlan),
}

/// The translation-run entity owned by the project editor.
/// Data-only (no Render): the editor observes it for the
/// command policy and status, and reads its failure list
/// through the editor handle.
pub(crate) struct TranslateRun {
    run_id: u64,
    status: TranslateRunStatus,
    #[cfg(test)]
    target: Option<TranslateTargetSnapshot>,
    #[cfg(test)]
    failures: Vec<EntryFailure>,
    pending: Option<PendingRun>,
    task: Option<Task<()>>,
}

impl Default for TranslateRun {
    fn default() -> Self {
        Self::new()
    }
}

impl TranslateRun {
    pub(crate) fn new() -> Self {
        Self {
            run_id: 0,
            status: TranslateRunStatus::Idle,
            #[cfg(test)]
            target: None,
            #[cfg(test)]
            failures: Vec::new(),
            pending: None,
            task: None,
        }
    }

    /// The current (or last) run id. Zero before the first
    /// dispatch; a completion is current only while the run
    /// is Running under this id. Test-only reader.
    #[cfg(test)]
    pub(crate) fn run_id(&self) -> u64 {
        self.run_id
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> &TranslateRunStatus {
        &self.status
    }

    /// The target snapshot of the current/last dispatch.
    /// Test-only reader; the retry chain (#297) will re-gate it.
    #[cfg(test)]
    pub(crate) fn target(&self) -> Option<&TranslateTargetSnapshot> {
        self.target.as_ref()
    }

    /// Per-entry failures of the current/last dispatch:
    /// visible through the editor, retryable via a retry
    /// dispatch over exactly these entries. Test-only reader;
    /// the retry chain (#297) will re-gate it.
    #[cfg(test)]
    pub(crate) fn failures(&self) -> &[EntryFailure] {
        &self.failures
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, TranslateRunStatus::Running { .. })
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    /// Begin a batch run. Returns the new run id, or None
    /// when a run is already in flight (the caller reports
    /// the busy state; this run keeps owning the model).
    pub(crate) fn start_batch(
        &mut self,
        plan: BatchPlan,
        provider: ProviderSnapshot,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let run_id = self.mint_run_id();
        let total = plan.jobs.len();
        #[cfg(test)]
        {
            self.target = Some(plan.target.clone());
            self.failures.clear();
        }
        self.pending = Some(PendingRun::Batch(plan.clone()));
        self.status = TranslateRunStatus::Running { run_id, total };
        cx.notify();
        cx.emit(TranslateRunEvent::Started { run_id, total });

        let items: Vec<TranslateItem> = plan
            .jobs
            .iter()
            .map(|job| TranslateItem {
                filename: job.filename.clone(),
                id: job.entry_id.0,
                text: job.source_text.clone(),
            })
            .collect();
        let lang = plan.target.lang.to_string();
        let gateway = provider.provider;
        let model_id = provider.model_id;
        let api_key = provider.api_key;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result =
                easyscanlate_translation::translate_all(&items, &lang, &gateway, &model_id, api_key)
                    .await;
            let _ = this.update(cx, |run, cx| {
                run.finish_batch(run_id, result, &model, cx);
            });
        }));
        Some(run_id)
    }

    /// Begin a single-entry retranslate run for the plan's
    /// (ImageId, EntryId). Same busy contract as start_batch.
    pub(crate) fn start_retranslate(
        &mut self,
        plan: RetranslatePlan,
        provider: ProviderSnapshot,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let run_id = self.mint_run_id();
        let total = 1;
        #[cfg(test)]
        {
            self.target = Some(plan.target.clone());
            self.failures.clear();
        }
        self.pending = Some(PendingRun::Retranslate(plan.clone()));
        self.status = TranslateRunStatus::Running { run_id, total };
        cx.notify();
        cx.emit(TranslateRunEvent::Started { run_id, total });

        let text = plan.job.source_text.clone();
        let filename = plan.job.filename.clone();
        let entry_id = plan.job.entry_id.0;
        let context = plan.context.clone();
        let lang = plan.target.lang.to_string();
        let gateway = provider.provider;
        let model_id = provider.model_id;
        let api_key = provider.api_key;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = easyscanlate_translation::translate_one_with_context(
                &text,
                &lang,
                &gateway,
                &model_id,
                api_key,
                &context,
                entry_id,
                &filename,
            )
            .await;
            let _ = this.update(cx, |run, cx| {
                run.finish_retranslate(run_id, result, &model, cx);
            });
        }));
        Some(run_id)
    }

    /// Cancel the in-flight run, if any: dropping the task
    /// handle cancels the work and clearing the pending plan
    /// makes any late completion stale. A no-op status-wise
    /// when idle/completed (the completed task handle is
    /// dropped either way). Test-only: no production caller.
    #[cfg(test)]
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        if let TranslateRunStatus::Running { run_id, .. } = self.status {
            self.pending = None;
            self.status = TranslateRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(TranslateRunEvent::Cancelled { run_id });
        }
    }

    /// Record a dispatch that never started (not connected,
    /// nothing to translate, stale selection). While a run is
    /// in flight this changes nothing: the running dispatch
    /// owns the state and the caller reports busy separately.
    pub(crate) fn record_start_failure(&mut self, message: String, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let run_id = self.run_id;
        #[cfg(test)]
        self.failures.clear();
        self.status = TranslateRunStatus::Failed {
            run_id,
            message: message.clone(),
        };
        cx.notify();
        cx.emit(TranslateRunEvent::Failed { run_id, message });
    }

    fn take_pending_batch(&mut self, run_id: u64) -> Option<BatchPlan> {
        if !matches!(self.status, TranslateRunStatus::Running{run_id: current, ..} if current == run_id) {
            return None;
        }
        match self.pending.take() {
            Some(PendingRun::Batch(plan)) => Some(plan),
            other => {
                self.pending = other;
                None
            }
        }
    }

    fn take_pending_retranslate(&mut self, run_id: u64) -> Option<RetranslatePlan> {
        if !matches!(self.status, TranslateRunStatus::Running{run_id: current, ..} if current == run_id) {
            return None;
        }
        match self.pending.take() {
            Some(PendingRun::Retranslate(plan)) => Some(plan),
            other => {
                self.pending = other;
                None
            }
        }
    }

    /// Apply a batch completion iff it is still the current
    /// run. Stale completions return false and touch nothing.
    /// Successful entries land in one coherent model update;
    /// per-entry failures (empty, missing, or stale) are
    /// retained for retry and never drop a sibling success.
    pub(crate) fn finish_batch(
        &mut self,
        run_id: u64,
        result: Result<Vec<String>, String>,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(plan) = self.take_pending_batch(run_id) else {
            return false;
        };
        let total = plan.jobs.len();
        match result {
            Err(error) => {
                #[cfg(test)]
                {
                    self.failures = plan
                        .jobs
                        .iter()
                        .map(|job| EntryFailure {
                            image_id: job.image_id,
                            entry_id: job.entry_id,
                            reason: error.clone(),
                        })
                        .collect();
                }
                self.status = TranslateRunStatus::Failed {
                    run_id,
                    message: error.clone(),
                };
                model.update(cx, |model, cx| model.set_status(error.clone(), cx));
                cx.notify();
                cx.emit(TranslateRunEvent::Failed {
                    run_id,
                    message: error,
                });
            }
            Ok(translations) => {
                let (saved, _failures) = model.update(cx, |model, cx| {
                    let outcome = apply_batch_results(model, &plan, &translations, cx);
                    model.set_status(super::super::translation::batch_status(&plan, &outcome), cx);
                    (outcome.saved, outcome.failures)
                });
                #[cfg(test)]
                {
                    self.failures = _failures;
                }
                self.status = TranslateRunStatus::Completed {
                    run_id,
                    saved,
                    total,
                };
                cx.notify();
                cx.emit(TranslateRunEvent::Finished {
                    run_id,
                    saved,
                    total,
                });
            }
        }
        true
    }

    /// Apply a retranslate completion iff it is still the
    /// current run and the (ImageId, EntryId) target still
    /// holds the snapshotted source text. Stale results are
    /// rejected as a per-entry failure; nothing is written.
    pub(crate) fn finish_retranslate(
        &mut self,
        run_id: u64,
        result: Result<String, String>,
        model: &Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(plan) = self.take_pending_retranslate(run_id) else {
            return false;
        };
        match result {
            Err(error) => {
                #[cfg(test)]
                {
                    self.failures = vec![EntryFailure {
                        image_id: plan.job.image_id,
                        entry_id: plan.job.entry_id,
                        reason: error.clone(),
                    }];
                }
                self.status = TranslateRunStatus::Failed {
                    run_id,
                    message: error.clone(),
                };
                model.update(cx, |model, cx| model.set_status(error.clone(), cx));
                cx.notify();
                cx.emit(TranslateRunEvent::Failed {
                    run_id,
                    message: error,
                });
            }
            Ok(text) => {
                let text = strip_surrounding_quotes(text);
                let outcome = model.update(cx, |model, cx| {
                    let outcome = apply_retranslate_result(model, &plan, text.clone(), cx);
                    model.set_status(retranslate_status(&plan, &outcome), cx);
                    outcome
                });
                #[cfg(test)]
                {
                    self.failures = outcome
                        .failure
                        .map(|failure| vec![failure])
                        .unwrap_or_default();
                }
                self.status = TranslateRunStatus::Completed {
                    run_id,
                    saved: usize::from(outcome.saved),
                    total: 1,
                };
                cx.notify();
                cx.emit(TranslateRunEvent::Finished {
                    run_id,
                    saved: usize::from(outcome.saved),
                    total: 1,
                });
            }
        }
        true
    }
}

impl EventEmitter<TranslateRunEvent> for TranslateRun {}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, ImageId, NewEntry, Project, Quad};
    use easyscanlate_translation::{CompatKind, Model, ModelWire, Provider};
    use gpui_kit::{AppContext as _, Entity, Subscription, TestAppContext};

    use super::*;
    use crate::features::project::model::ProjectModel;

    #[derive(Default)]
    struct Recorder {
        observed: usize,
        _subscriptions: Vec<Subscription>,
    }

    impl Recorder {
        fn new(model: &Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
            let observed = cx.observe(model, |this, _model, _cx| {
                this.observed += 1;
            });
            Self {
                observed: 0,
                _subscriptions: vec![observed],
            }
        }
    }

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

    /// One image with two entries, plus a run entity. The
    /// recorder subscribes before the run is driven.
    fn setup(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectModel>,
        Entity<Recorder>,
        Entity<TranslateRun>,
        ImageId,
        Vec<EntryId>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let recorder = {
            let model = model.clone();
            cx.new(move |cx| Recorder::new(&model, cx))
        };
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![entry("one"), entry("two")], cx)
            })
            .expect("entries appended");
        let run = cx.new(|_| TranslateRun::new());
        cx.run_until_parked();
        recorder.update(cx, |recorder, _cx| recorder.observed = 0);
        (model, recorder, run, image_id, ids)
    }

    fn plan(image_id: ImageId, ids: &[EntryId]) -> BatchPlan {
        BatchPlan {
            target: TranslateTargetSnapshot {
                provider_id: "deepseek".to_string(),
                model_id: "deepseek-chat".to_string(),
                lang: SharedString::from("Korean"),
                target_profile_name: "Korean(auto)".to_string(),
                base: None,
            },
            jobs: ids
                .iter()
                .zip(["one", "two"].iter())
                .map(|(entry_id, text)| TranslateJob {
                    image_id,
                    entry_id: *entry_id,
                    filename: "page1.png".to_string(),
                    source_text: text.to_string(),
                })
                .collect(),
        }
    }

    fn provider_snapshot() -> ProviderSnapshot {
        // Empty base URL: if a parked task ever polls it, the
        // pure service fails fast locally without network.
        ProviderSnapshot {
            provider: Provider {
                id: "deepseek".to_string(),
                name: "DeepSeek".to_string(),
                api: String::new(),
                kind: CompatKind::OpenAI,
                api_key_env: "DEEPSEEK_API_KEY".to_string(),
                models: vec![Model {
                    id: "deepseek-chat".to_string(),
                    name: "DeepSeek Chat".to_string(),
                    free: false,
                    family: None,
                    release_date: None,
                    last_updated: None,
                    wire: ModelWire::Chat,
                }],
            },
            model_id: "deepseek-chat".to_string(),
            api_key: Some("test-key".to_string()),
        }
    }

    fn observed(cx: &mut TestAppContext, recorder: &Entity<Recorder>) -> usize {
        recorder.update(cx, |recorder, _cx| recorder.observed)
    }

    fn translation(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        profile: &str,
        entry_id: EntryId,
    ) -> Option<String> {
        model.update(cx, |model, _cx| {
            let project = model.project();
            let profile_id = project.profiles.find_by_name(profile)?;
            project
                .profiles
                .iter()
                .find(|p| p.id == profile_id)
                .and_then(|p| p.translation_of(entry_id))
                .map(str::to_string)
        })
    }

    fn model_status(cx: &mut TestAppContext, model: &Entity<ProjectModel>) -> String {
        model.update(cx, |model, _cx| model.status().to_string())
    }

    #[gpui_kit::test]
    fn batch_finish_applies_in_one_coherent_update(cx: &mut TestAppContext) {
        let (model, recorder, run, image_id, ids) = setup(cx);
        let run_id = run
            .update(cx, |run, cx| {
                run.start_batch(
                    plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("run started");
        assert_eq!(run_id, 1);
        assert!(run.update(cx, |run, _cx| run.is_running()));

        let accepted = run.update(cx, |run, cx| {
            run.finish_batch(
                run_id,
                Ok(vec!["uno".to_string(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(accepted);

        assert_eq!(
            translation(cx, &model, "Korean(auto)", ids[0]).as_deref(),
            Some("uno")
        );
        assert_eq!(
            translation(cx, &model, "Korean(auto)", ids[1]).as_deref(),
            Some("dos")
        );
        cx.run_until_parked();
        // One model update for the whole batch (profile create
        // + selects + both entries + status), one observation.
        assert_eq!(observed(cx, &recorder), 1, "batch lands coherently");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Completed {
                run_id,
                saved: 2,
                total: 2
            }
        );
        assert!(run.update(cx, |run, _cx| run.failures().is_empty()));
        // Drop the never-polled task handle before parking.
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn batch_partial_failure_keeps_successes_and_records_the_failed_entry(cx: &mut TestAppContext) {
        let (model, _recorder, run, image_id, ids) = setup(cx);
        let run_id = run
            .update(cx, |run, cx| {
                run.start_batch(
                    plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("run started");

        let accepted = run.update(cx, |run, cx| {
            run.finish_batch(
                run_id,
                Ok(vec![String::new(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(accepted);
        assert_eq!(translation(cx, &model, "Korean(auto)", ids[0]), None);
        assert_eq!(
            translation(cx, &model, "Korean(auto)", ids[1]).as_deref(),
            Some("dos"),
            "a sibling success is never dropped"
        );
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].entry_id, ids[0]);
        assert!(failures[0].reason.contains("empty"));
        assert!(model_status(cx, &model).contains("1 failed"));
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn batch_error_records_every_entry_and_writes_nothing(cx: &mut TestAppContext) {
        let (model, _recorder, run, image_id, ids) = setup(cx);
        let run_id = run
            .update(cx, |run, cx| {
                run.start_batch(
                    plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("run started");

        let accepted = run.update(cx, |run, cx| {
            run.finish_batch(run_id, Err("boom".to_string()), &model, cx)
        });
        assert!(accepted);
        assert_eq!(translation(cx, &model, "Korean(auto)", ids[0]), None);
        assert_eq!(translation(cx, &model, "Korean(auto)", ids[1]), None);
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 2);
        assert!(failures.iter().all(|failure| failure.reason == "boom"));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Failed {
                run_id,
                message: "boom".to_string()
            }
        );
        assert_eq!(model_status(cx, &model), "boom");
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn stale_batch_completion_is_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let (model, _recorder, run, image_id, ids) = setup(cx);
        let first = run
            .update(cx, |run, cx| {
                run.start_batch(
                    plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("first run started");
        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Cancelled { run_id: first }
        );

        let second = run
            .update(cx, |run, cx| {
                run.start_batch(
                    plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("second run started");
        assert_ne!(first, second);

        let stale = run.update(cx, |run, cx| {
            run.finish_batch(
                first,
                Ok(vec!["late".to_string(), "late".to_string()]),
                &model,
                cx,
            )
        });
        assert!(!stale, "the cancelled run's completion is stale");
        assert_eq!(translation(cx, &model, "Korean(auto)", ids[0]), None);
        assert!(run.update(cx, |run, _cx| run.is_running()));

        let current = run.update(cx, |run, cx| {
            run.finish_batch(
                second,
                Ok(vec!["uno".to_string(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(current);
        assert_eq!(
            translation(cx, &model, "Korean(auto)", ids[0]).as_deref(),
            Some("uno")
        );
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn busy_run_rejects_a_second_dispatch(cx: &mut TestAppContext) {
        let (model, _recorder, run, image_id, ids) = setup(cx);
        run.update(cx, |run, cx| {
            run.start_batch(
                plan(image_id, &ids),
                provider_snapshot(),
                model.clone(),
                cx,
            )
        });
        let second = run.update(cx, |run, cx| {
            run.start_batch(
                plan(image_id, &ids),
                provider_snapshot(),
                model.clone(),
                cx,
            )
        });
        assert_eq!(second, None);
        assert_eq!(run.update(cx, |run, _cx| run.run_id()), 1);
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[gpui_kit::test]
    fn retranslate_finish_rejects_stale_source(cx: &mut TestAppContext) {
        let (model, _recorder, run, image_id, ids) = setup(cx);
        let target = plan(image_id, &ids).target.clone();
        let retranslate = RetranslatePlan {
            target: target.clone(),
            job: TranslateJob {
                image_id,
                entry_id: ids[0],
                filename: "page1.png".to_string(),
                source_text: "one".to_string(),
            },
            context: Vec::new(),
        };
        let run_id = run
            .update(cx, |run, cx| {
                run.start_retranslate(retranslate, provider_snapshot(), model.clone(), cx)
            })
            .expect("retranslate started");

        // The source moves after dispatch (here: the entry is
        // soft-deleted, so it is no longer visible).
        model.update(cx, |model, cx| {
            model.delete_entry(ids[0], cx);
        });

        let accepted = run.update(cx, |run, cx| {
            run.finish_retranslate(run_id, Ok("uno".to_string()), &model, cx)
        });
        assert!(accepted, "the current run completes, as a failure");
        assert_eq!(translation(cx, &model, "Korean(auto)", ids[0]), None);
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].entry_id, ids[0]);
        assert!(failures[0].reason.contains("stale"));
        run.update(cx, |run, cx| run.cancel(cx));
    }
}
