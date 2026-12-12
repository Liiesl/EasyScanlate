//! PipelineRun: the owned pipeline orchestration entity
//! (issue #154, plan sections 4.2, 6.1 and Phase 6).
//!
//! One pipeline at a time per editor. `start_pipeline`
//! chains the run entities in legacy order - OCR, SFX segment
//! filter, style classify, auto-inpaint, raster export -
//! each stage submitted through the shell `EngineDispatch`
//! (#148) under the editor's one dispatch owner, with the
//! submit-time `SettingsSnapshot` travelling with every job
//! (ADR-0001 D7). Stage completion is event-driven: this
//! entity subscribes to each run entity once at construction
//! and advances on its Finished event; no polling anywhere.
//!
//! Stage enablement mirrors the legacy chain
//! (`src/app/ocr.rs` finalize, `src/app/segment.rs`
//! `chain_segment_next`, `src/app/pipeline.rs`): segment runs
//! only with `auto_sfx_filter`, style only with
//! `auto_style_detect`, auto-inpaint only with
//! `auto_inpaint` (each also gated on its engine feature in
//! the effective config below). A stage whose start refuses
//! for legacy skip reasons (no pages/grids/jobs left, engine
//! feature off) is skipped and the chain advances. One
//! deliberate deviation, documented here and in the PR:
//! segment failure chains forward. Legacy stream failure
//! also chains once (`handle_stream_failed`), so a failed
//! segment *build* joining that rule keeps one optional
//! filtering stage from stalling style/inpaint. Style,
//! inpaint, and export failures stop the chain as `Failed`
//! (legacy stops there too). The legacy deferred, bg-aware
//! style classification (`classify_entry_with_prediction`
//! routing Solid entries away from inpaint per background
//! type) cannot ride the StyleRun seam (#151 commits plain
//! styles only), so this chain runs plain style
//! classification followed by the solo auto-inpaint job
//! list - the legacy solo path, reached from one fixed
//! stage boundary.
//!
//! Export is the final stage when the caller supplies a
//! folder (the legacy pipeline never exported; the goal of
//! #154 chains it). With no folder the pipeline ends after
//! inpaint, legacy parity. Export has no legacy progress
//! weight (progress.rs), so it reads as the completed
//! weighted stages while it runs.
//!
//! Queued-behind-other-tab is dispatch-owned (#148): a
//! stage job submitted while the pool weight is held by
//! another editor simply waits in the shared `EngineQueue`
//! - its producer thread spawns only when the queue pops
//! it. The pipeline submits one stage at a time, exactly
//! like the legacy complete-then-dispatch tail.
//!
//! Cancellation is pipeline-wide: `cancel_all` flips this
//! entity to Cancelled first (so late stage events are
//! ignored), then cancels every run entity, which drops
//! its dispatch guard/registration and sets its producer
//! flag. Progress reads None afterwards and the model
//! status line says so - the cleared-UI acceptance.
//! Staleness itself lives in the run entities (#149-#153);
//! the deeper cancellation/feature-off suite is #155.
//!
//! Producers: OCR and style are injected seams (the #149
//! caller-closure and #151 classifier contracts). Production
//! closures are built by `PipelineProducers::real` over the
//! shell engine handle: the ParallelEngine pump with the
//! canvas builder ported from `src/app/ocr_canvas.rs` (the
//! planning/dedup half already landed in runs/ocr.rs), and
//! the pool-cached styling engine. Both are feature-gated
//! (`ocr`/`styling` in crates/app/Cargo.toml, this issue);
//! without the feature the producer is None and the
//! pipeline reports the stage unavailable instead of
//! inventing work.
//!
//! This entity knows nothing about translation (a separate
//! manual run, legacy parity) and touches no legacy code.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "ocr")]
use image::{RgbImage, imageops};

use easyscanlate_engine_pool::{OwnerId, QueuedJob};
use gpui_kit::{App, Context, Entity, EventEmitter, Subscription};

use super::model::ProjectModel;
use super::page_cache::PageCache;
use super::progress::{PipelineProgressSnapshot, pipeline_progress};
use super::runs::export::{ExportRun, ExportRunEvent, build_export_plan, export_status_line};
use super::runs::inpaint::{InpaintRun, InpaintRunEvent, build_auto_jobs};
use super::runs::ocr::{OcrPageInput, OcrRun, OcrRunEvent, OcrRunItem, OcrRunPlan};
use super::runs::segment::{SegmentPageInput, SegmentRun, SegmentRunEvent};
use super::runs::style::{StyleClassifier, StyleRun, StyleRunEvent, StyleRunStatus};
use crate::platform::errors::{ErrorDialogSpec, show_error_dialog_on_active_window};
use crate::services::bridge::BridgeSender;
use crate::services::engine_dispatch::EngineDispatch;
use crate::settings_state::SettingsSnapshot;
use crate::shell::services::EngineHandle;

/// One pipeline stage, in chain order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipelineStage {
    Ocr,
    Segment,
    Style,
    Inpaint,
    Export,
}

impl PipelineStage {
    /// The stage after this one in the legacy chain, if any.
    fn next(self) -> Option<PipelineStage> {
        match self {
            PipelineStage::Ocr => Some(PipelineStage::Segment),
            PipelineStage::Segment => Some(PipelineStage::Style),
            PipelineStage::Style => Some(PipelineStage::Inpaint),
            PipelineStage::Inpaint => Some(PipelineStage::Export),
            PipelineStage::Export => None,
        }
    }
}

/// Legacy dialog title for a failed (blocking) stage - the same
/// wording the Iced engine-build handlers used.
fn stage_failure_title(stage: PipelineStage) -> &'static str {
    match stage {
        PipelineStage::Ocr => "OCR couldn't start",
        PipelineStage::Segment => "Segmentation couldn't start",
        PipelineStage::Style => "Styling couldn't start",
        PipelineStage::Inpaint => "Auto-inpainting couldn't start",
        PipelineStage::Export => "Couldn't export images",
    }
}

/// Explicit pipeline state. Terminal outcomes stay readable
/// after the chain ends; a new start replaces them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PipelineStatus {
    Idle,
    Running {
        pipeline_id: u64,
        stage: PipelineStage,
    },
    Completed {
        pipeline_id: u64,
    },
    Failed {
        pipeline_id: u64,
        stage: PipelineStage,
        message: String,
    },
    Cancelled {
        pipeline_id: u64,
    },
}

/// Semantic facts emitted by the pipeline for owners that
/// react beyond redraws (status line reads, command policy,
/// tests asserting chain order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PipelineEvent {
    Started {
        pipeline_id: u64,
    },
    StageStarted {
        pipeline_id: u64,
        stage: PipelineStage,
    },
    StageFinished {
        pipeline_id: u64,
        stage: PipelineStage,
    },
    /// A stage concluded with a failure the chain absorbs
    /// (segment only today; see the module docs).
    StageFailed {
        pipeline_id: u64,
        stage: PipelineStage,
        message: String,
    },
    Finished {
        pipeline_id: u64,
    },
    Failed {
        pipeline_id: u64,
        stage: PipelineStage,
        message: String,
    },
    Cancelled {
        pipeline_id: u64,
    },
}

/// The OCR producer seam (#149 caller closure): given the
/// popped dispatch job, the submit-time snapshot, the owned
/// run plan, the entity unit channel, and the dispatch
/// cancel flag, stream one `OcrRunItem` per finished canvas
/// run from a blocking thread. Runs wholly on the dispatch
/// producer thread, never on the foreground executor.
pub(crate) type PipelineOcrProducer = Arc<
    dyn Fn(
            QueuedJob,
            SettingsSnapshot,
            OcrRunPlan,
            BridgeSender<OcrRunItem>,
            Arc<AtomicBool>,
        ) + Send
        + Sync
        + 'static,
>;

/// The injected stage producers for one pipeline start.
/// Production builds these with [`PipelineProducers::real`];
/// tests supply fakes (the fake-engine path). A None entry
/// means that stage has no engine in this build: style is
/// then skipped, OCR fails the chain (see module docs).
#[derive(Clone)]
pub(crate) struct PipelineProducers {
    pub(crate) ocr: Option<PipelineOcrProducer>,
    pub(crate) style_classifier: Option<StyleClassifier>,
}

impl PipelineProducers {
    /// Explicit producers (tests, and callers that already
    /// hold closures for their own reasons). Test-only.
    #[cfg(test)]
    pub(crate) fn new(
        ocr: Option<PipelineOcrProducer>,
        style_classifier: Option<StyleClassifier>,
    ) -> Self {
        Self {
            ocr,
            style_classifier,
        }
    }

    /// The production producers over the shell engine pool:
    /// the real ParallelEngine OCR pump and the pool-cached
    /// styling engine, each present only when its crates/app
    /// engine feature is built in.
    pub(crate) fn real(engines: &EngineHandle) -> Self {
        #[cfg(feature = "ocr")]
        let ocr = Some(real_ocr_producer(engines.clone()));
        #[cfg(not(feature = "ocr"))]
        let ocr = None;
        #[cfg(feature = "styling")]
        let style_classifier = Some(real_style_classifier(engines.clone()));
        #[cfg(not(feature = "styling"))]
        let style_classifier = None;
        Self {
            ocr,
            style_classifier,
        }
    }
}

/// Effective per-start stage switches: the settings snapshot
/// flags folded with this build's engine features and the
/// supplied producers, computed once at start so a queued
/// stage never re-reads live settings (ADR-0001 D7).
#[derive(Debug, Clone, Default)]
struct PipelineConfig {
    do_sfx: bool,
    do_style: bool,
    do_inpaint: bool,
    export_folder: Option<PathBuf>,
}

/// The run ids of the stages this pipeline started, for
/// event routing and the progress snapshot. A stage clears
/// its id when the chain advances past it.
#[derive(Debug, Clone, Copy, Default)]
struct StageRunIds {
    ocr: Option<u64>,
    segment: Option<u64>,
    style: Option<u64>,
    inpaint: Option<u64>,
    export: Option<u64>,
}

/// The pipeline orchestration entity owned by the project
/// editor. Data-only (no Render): the editor observes it
/// for command policy/chrome and reads its progress through
/// the editor handle.
pub(crate) struct PipelineRun {
    model: Entity<ProjectModel>,
    cache: Entity<PageCache>,
    ocr_run: Entity<OcrRun>,
    segment_run: Entity<SegmentRun>,
    style_run: Entity<StyleRun>,
    inpaint_run: Entity<InpaintRun>,
    export_run: Entity<ExportRun>,
    owner: OwnerId,
    status: PipelineStatus,
    pipeline_id: u64,
    config: PipelineConfig,
    dispatch: Option<EngineDispatch>,
    snapshot: Option<SettingsSnapshot>,
    producers: Option<PipelineProducers>,
    stage_ids: StageRunIds,
    /// Legacy `pipeline_seg_done` for this start.
    segment_done: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PipelineEvent> for PipelineRun {}

impl PipelineRun {
    /// Wire the pipeline to its run entities. Subscriptions
    /// live as long as the pipeline entity (the run entities
    /// are editor-retained and never replaced), so stage
    /// finishes/chaining need no re-subscription per start.
    pub(crate) fn new(
        model: Entity<ProjectModel>,
        cache: Entity<PageCache>,
        ocr_run: Entity<OcrRun>,
        segment_run: Entity<SegmentRun>,
        style_run: Entity<StyleRun>,
        inpaint_run: Entity<InpaintRun>,
        export_run: Entity<ExportRun>,
        owner: OwnerId,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.subscribe(&ocr_run, |this, _run, event: &OcrRunEvent, cx| {
                this.on_ocr_event(event.clone(), cx);
            }),
            cx.subscribe(
                &segment_run,
                |this, _run, event: &SegmentRunEvent, cx| {
                    this.on_segment_event(event.clone(), cx);
                },
            ),
            cx.subscribe(&style_run, |this, _run, event: &StyleRunEvent, cx| {
                this.on_style_event(event.clone(), cx);
            }),
            cx.subscribe(
                &inpaint_run,
                |this, _run, event: &InpaintRunEvent, cx| {
                    this.on_inpaint_event(event.clone(), cx);
                },
            ),
            cx.subscribe(&export_run, |this, _run, event: &ExportRunEvent, cx| {
                this.on_export_event(event.clone(), cx);
            }),
        ];
        Self {
            model,
            cache,
            ocr_run,
            segment_run,
            style_run,
            inpaint_run,
            export_run,
            owner,
            status: PipelineStatus::Idle,
            pipeline_id: 0,
            config: PipelineConfig::default(),
            dispatch: None,
            snapshot: None,
            producers: None,
            stage_ids: StageRunIds::default(),
            segment_done: false,
            _subscriptions: subscriptions,
        }
    }

    /// The current (or last) pipeline status. Test-only reader;
    /// production reads the status field through `is_running`.
    #[cfg(test)]
    pub(crate) fn status(&self) -> &PipelineStatus {
        &self.status
    }

    /// The current (or last) pipeline id. Zero before the
    /// first start.
    pub(crate) fn pipeline_id(&self) -> u64 {
        self.pipeline_id
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, PipelineStatus::Running { .. })
    }

    fn mint_pipeline_id(&mut self) -> u64 {
        self.pipeline_id = self.pipeline_id.wrapping_add(1);
        if self.pipeline_id == 0 {
            self.pipeline_id = 1;
        }
        self.pipeline_id
    }

    /// Whether any stage run is in flight, this pipeline's
    /// or a manual one. The legacy already-busy guard: a
    /// pipeline start must not overlap any run on this
    /// editor (dispatch weight would queue it, but legacy
    /// refused up front with the status line below).
    fn any_stage_busy(&self, cx: &App) -> bool {
        self.ocr_run.read(cx).is_running()
            || self.segment_run.read(cx).is_filtering()
            || self.style_run.read(cx).is_running()
            || self.inpaint_run.read(cx).is_running()
            || self.export_run.read(cx).is_running()
    }

    /// Start the chain: OCR first, then each enabled stage
    /// on the previous stage's finish. Returns the new
    /// pipeline id, or None when this pipeline is already
    /// running or any stage run (manual included) is in
    /// flight - the legacy "Wait for current task to
    /// finish." refusal, mirrored on the status line.
    /// `export_folder` Some chains the raster export last;
    /// None ends the chain after inpaint (legacy parity).
    pub(crate) fn start_pipeline(
        &mut self,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        producers: PipelineProducers,
        export_folder: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() || self.any_stage_busy(cx) {
            let model = self.model.clone();
            model.update(cx, |model, cx| {
                model.set_status("Wait for current task to finish.", cx);
            });
            return None;
        }
        let settings = snapshot.settings();
        let config = PipelineConfig {
            do_sfx: settings.auto_sfx_filter && cfg!(feature = "segment"),
            do_style: settings.auto_style_detect && producers.style_classifier.is_some(),
            do_inpaint: settings.auto_inpaint && cfg!(feature = "inpaint"),
            export_folder,
        };
        let pipeline_id = self.mint_pipeline_id();
        self.config = config;
        self.dispatch = Some(dispatch.clone());
        self.snapshot = Some(snapshot.clone());
        self.producers = Some(producers);
        self.stage_ids = StageRunIds::default();
        self.segment_done = false;
        self.status = PipelineStatus::Running {
            pipeline_id,
            stage: PipelineStage::Ocr,
        };
        cx.notify();
        cx.emit(PipelineEvent::Started { pipeline_id });
        self.start_ocr_stage(cx);
        Some(pipeline_id)
    }

    /// Cancel the whole chain: flip to Cancelled first (late
    /// stage events then route nowhere), then cancel every
    /// run entity. Each cancel drops its dispatch guard and
    /// registration (producer flag set, queue weight freed)
    /// and clears its staged state; the chain starts no
    /// further stage. Progress reads None afterwards.
    pub(crate) fn cancel_all(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        let pipeline_id = self.pipeline_id;
        self.status = PipelineStatus::Cancelled { pipeline_id };
        self.stage_ids = StageRunIds::default();
        self.dispatch = None;
        self.snapshot = None;
        self.producers = None;
        let model = self.model.clone();
        model.update(cx, |model, cx| model.set_status("Pipeline cancelled.", cx));
        cx.notify();
        cx.emit(PipelineEvent::Cancelled { pipeline_id });

        let ocr_run = self.ocr_run.clone();
        ocr_run.update(cx, |run, cx| run.cancel(cx));
        let segment_run = self.segment_run.clone();
        segment_run.update(cx, |run, cx| run.cancel(cx));
        let style_run = self.style_run.clone();
        style_run.update(cx, |run, cx| run.cancel(cx));
        let inpaint_run = self.inpaint_run.clone();
        inpaint_run.update(cx, |run, cx| run.cancel(cx));
        let export_run = self.export_run.clone();
        export_run.update(cx, |run, cx| run.cancel(cx));
    }

    /// The weighted progress reading for this pipeline
    /// (progress.rs), or None when idle/terminal. Stage
    /// counters come from this pipeline's tracked runs only,
    /// so manual runs never move the reading.
    pub(crate) fn progress(&self, cx: &App) -> Option<f32> {
        pipeline_progress(&self.progress_snapshot(cx))
    }

    /// The snapshot behind `progress`: pipeline-scoped
    /// counters (see progress.rs field docs for the legacy
    /// mapping). A finished stage keeps its retained totals
    /// (OCR/segment fractional branches stay at 1.0 through
    /// them), while style/inpaint step fractions read their
    /// done state once their stage id clears.
    pub(crate) fn progress_snapshot(&self, cx: &App) -> PipelineProgressSnapshot {
        let mut snap = PipelineProgressSnapshot {
            active: self.is_running(),
            seg_done: self.segment_done,
            ..Default::default()
        };
        // OCR: tracked run counters (retained after finish).
        let ocr_counters = self.ocr_run.read(cx).counters();
        snap.ocr_running = self.stage_ids.ocr.is_some() && self.ocr_run.read(cx).is_running();
        snap.ocr_runs = ocr_counters.total;
        snap.ocr_pending = ocr_counters.total.saturating_sub(ocr_counters.arrived);
        snap.ocr_enabled = ocr_counters.total > 0 || snap.ocr_running;
        // Segment: the run's granular counters (retained
        // totals after the stage finishes).
        if self.config.do_sfx {
            snap.seg_enabled = true;
            let segment = self.segment_run.read(cx);
            snap.seg_filtering = segment.is_filtering();
            snap.seg_total = segment.total();
            snap.seg_pending = segment.pending();
        }
        // Style: incremental counters only while tracked;
        // after the stage the step fraction reads done.
        if self.config.do_style {
            snap.style_enabled = true;
            snap.style_deferred = self.config.do_inpaint;
            if self.stage_ids.style.is_some() {
                let style = self.style_run.read(cx);
                let total = match style.status() {
                    StyleRunStatus::Running { total, .. }
                    | StyleRunStatus::Completed { total, .. } => *total,
                    _ => 0,
                };
                let done = style.applied() + style.failed();
                snap.style_pending = total.saturating_sub(done);
                snap.style_results = done;
            }
        }
        // Auto-inpaint: incremental while tracked (total vs
        // settled, plus unlaunched backend queues as the
        // legacy queued-jobs flag).
        if self.config.do_inpaint {
            snap.inpaint_enabled = true;
            if self.stage_ids.inpaint.is_some() {
                let inpaint = self.inpaint_run.read(cx);
                let total = match inpaint.status() {
                    super::runs::inpaint::InpaintRunStatus::Running { total, .. }
                    | super::runs::inpaint::InpaintRunStatus::Completed { total, .. } => *total,
                    _ => 0,
                };
                let done = inpaint.applied() + inpaint.failed();
                snap.inpaint_pending = total.saturating_sub(done);
                snap.inpaint_queued = !inpaint.queues().is_empty();
            }
        }
        snap
    }

    fn set_stage(&mut self, stage: PipelineStage, cx: &mut Context<Self>) {
        self.status = PipelineStatus::Running {
            pipeline_id: self.pipeline_id,
            stage,
        };
        cx.notify();
        cx.emit(PipelineEvent::StageStarted {
            pipeline_id: self.pipeline_id,
            stage,
        });
    }

    fn emit_stage_finished(&mut self, stage: PipelineStage, cx: &mut Context<Self>) {
        cx.emit(PipelineEvent::StageFinished {
            pipeline_id: self.pipeline_id,
            stage,
        });
    }

    /// Advance past `stage`: start the next enabled stage,
    /// or complete the pipeline when the chain is done.
    fn advance_past(&mut self, stage: PipelineStage, cx: &mut Context<Self>) {
        match stage.next() {
            Some(next) => self.start_stage(next, cx),
            None => self.complete_pipeline(cx),
        }
    }

    fn start_stage(&mut self, stage: PipelineStage, cx: &mut Context<Self>) {
        match stage {
            PipelineStage::Ocr => self.start_ocr_stage(cx),
            PipelineStage::Segment => {
                if self.config.do_sfx {
                    self.start_segment_stage(cx);
                } else {
                    self.advance_past(stage, cx);
                }
            }
            PipelineStage::Style => {
                if self.config.do_style {
                    self.start_style_stage(cx);
                } else {
                    self.advance_past(stage, cx);
                }
            }
            PipelineStage::Inpaint => {
                if self.config.do_inpaint {
                    self.start_inpaint_stage(cx);
                } else {
                    self.advance_past(stage, cx);
                }
            }
            PipelineStage::Export => self.start_export_stage(cx),
        }
    }

    /// A stage that was attempted but had nothing to do
    /// (legacy skip): announce it started and finished, then
    /// advance. Disabled stages (start_stage routing) are
    /// silent instead.
    fn skip_stage(&mut self, stage: PipelineStage, cx: &mut Context<Self>) {
        self.set_stage(stage, cx);
        self.emit_stage_finished(stage, cx);
        self.advance_past(stage, cx);
    }

    /// Terminate the chain as `Failed`. `blocking` failures also
    /// raise the platform error dialog (engine unavailable, engine
    /// build failure, export failure); refusals that legacy only
    /// reported on the status line (busy, empty project, user
    /// cancellation) pass false.
    fn fail_pipeline(
        &mut self,
        stage: PipelineStage,
        message: String,
        blocking: bool,
        cx: &mut Context<Self>,
    ) {
        let pipeline_id = self.pipeline_id;
        self.status = PipelineStatus::Failed {
            pipeline_id,
            stage,
            message: message.clone(),
        };
        self.stage_ids = StageRunIds::default();
        self.dispatch = None;
        self.snapshot = None;
        self.producers = None;
        let model = self.model.clone();
        model.update(cx, |model, cx| model.set_status(message.clone(), cx));
        cx.notify();
        cx.emit(PipelineEvent::Failed {
            pipeline_id,
            stage,
            message: message.clone(),
        });
        if blocking {
            show_error_dialog_on_active_window(
                cx,
                ErrorDialogSpec::new(stage_failure_title(stage), message),
            );
        }
    }

    fn complete_pipeline(&mut self, cx: &mut Context<Self>) {
        let pipeline_id = self.pipeline_id;
        self.status = PipelineStatus::Completed { pipeline_id };
        self.stage_ids = StageRunIds::default();
        self.dispatch = None;
        self.snapshot = None;
        self.producers = None;
        // Terminal status line: the export wording when an
        // export ran (legacy "Saved N image(s) to ..."),
        // else the plain chain-done line. Per-stage run
        // entities already wrote their own lines mid-chain.
        let export_line = {
            let export = self.export_run.read(cx);
            export
                .folder()
                .map(|folder| export_status_line(export.status(), folder))
                .filter(|line| !line.is_empty())
        };
        let model = self.model.clone();
        model.update(cx, |model, cx| {
            model.set_status(
                export_line.unwrap_or_else(|| "Pipeline done.".to_string()),
                cx,
            );
        });
        cx.notify();
        cx.emit(PipelineEvent::Finished { pipeline_id });
    }

    fn start_ocr_stage(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.dispatch.clone() else {
            self.fail_pipeline(
                PipelineStage::Ocr,
                "Pipeline dispatch is not attached.".to_string(),
                true,
                cx,
            );
            return;
        };
        let Some(snapshot) = self.snapshot.clone() else {
            self.fail_pipeline(
                PipelineStage::Ocr,
                "Pipeline dispatch lost its settings snapshot.".to_string(),
                true,
                cx,
            );
            return;
        };
        let Some(producer) = self
            .producers
            .as_ref()
            .and_then(|producers| producers.ocr.clone())
        else {
            self.fail_pipeline(
                PipelineStage::Ocr,
                "OCR is not available in this build.".to_string(),
                true,
                cx,
            );
            return;
        };
        let pages: Vec<OcrPageInput> = {
            let model = self.model.read(cx);
            model
                .project()
                .images()
                .iter()
                .map(|meta| OcrPageInput {
                    image_id: meta.id,
                    path: meta.path.clone(),
                    width: meta.width.max(0.0) as u32,
                    height: meta.height.max(0.0) as u32,
                })
                .collect()
        };
        if pages.is_empty() {
            // Legacy refusal wording (handle_start_ocr).
            self.fail_pipeline(
                PipelineStage::Ocr,
                "Open images first.".to_string(),
                false,
                cx,
            );
            return;
        }
        let plan = OcrRunPlan::for_pages(&pages);
        let plan_for_producer = plan.clone();
        let model = self.model.clone();
        let owner = self.owner;
        let run_id = self.ocr_run.update(cx, |run, cx| {
            run.start_dispatched(
                plan,
                &dispatch,
                owner,
                snapshot,
                move |job, snap, tx, cancel| {
                    producer(job, snap, plan_for_producer, tx, cancel);
                },
                model,
                cx,
            )
        });
        match run_id {
            Some(run_id) => {
                self.stage_ids.ocr = Some(run_id);
                self.set_stage(PipelineStage::Ocr, cx);
            }
            None => {
                self.fail_pipeline(
                    PipelineStage::Ocr,
                    "Wait for current task to finish.".to_string(),
                    false,
                    cx,
                );
            }
        }
    }

    fn start_segment_stage(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.dispatch.clone() else {
            self.skip_stage(PipelineStage::Segment, cx);
            return;
        };
        let Some(snapshot) = self.snapshot.clone() else {
            self.skip_stage(PipelineStage::Segment, cx);
            return;
        };
        let pages: Vec<SegmentPageInput> = {
            let model = self.model.read(cx);
            let project = model.project();
            project
                .images()
                .iter()
                .map(|meta| SegmentPageInput {
                    path: meta.path.clone(),
                    width: meta.width.max(0.0) as u32,
                    height: meta.height.max(0.0) as u32,
                    ocr_boxes: project
                        .visible_for(meta.id)
                        .map(|entry| (project.view_quad(entry).bounds(), entry.id))
                        .collect(),
                })
                .collect()
        };
        let model = self.model.clone();
        let owner = self.owner;
        let run_id = self
            .segment_run
            .update(cx, |run, cx| run.start(pages, &dispatch, owner, snapshot, model, cx));
        // None is the legacy skip set (busy, no pages, plan
        // empty, feature off): the chain advances.
        match run_id {
            Some(run_id) => {
                self.stage_ids.segment = Some(run_id);
                self.set_stage(PipelineStage::Segment, cx);
            }
            None => self.skip_stage(PipelineStage::Segment, cx),
        }
    }

    fn start_style_stage(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.dispatch.clone() else {
            self.skip_stage(PipelineStage::Style, cx);
            return;
        };
        let Some(snapshot) = self.snapshot.clone() else {
            self.skip_stage(PipelineStage::Style, cx);
            return;
        };
        let Some(classifier) = self
            .producers
            .as_ref()
            .and_then(|producers| producers.style_classifier.clone())
        else {
            self.skip_stage(PipelineStage::Style, cx);
            return;
        };
        let model = self.model.clone();
        let owner = self.owner;
        let run_id = self.style_run.update(cx, |run, cx| {
            run.start_all(owner, &dispatch, snapshot, classifier, &model, cx)
        });
        // None: nothing to classify (or busy) - legacy
        // chains on past an empty style stage.
        match run_id {
            Some(run_id) => {
                self.stage_ids.style = Some(run_id);
                self.set_stage(PipelineStage::Style, cx);
            }
            None => self.skip_stage(PipelineStage::Style, cx),
        }
    }

    fn start_inpaint_stage(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.dispatch.clone() else {
            self.skip_stage(PipelineStage::Inpaint, cx);
            return;
        };
        let Some(snapshot) = self.snapshot.clone() else {
            self.skip_stage(PipelineStage::Inpaint, cx);
            return;
        };
        // Pre-check the job list so an empty auto run reads
        // as the legacy no-jobs chain tail instead of the
        // run entity's empty-plan failure.
        let has_jobs = {
            let model = self.model.read(cx);
            !build_auto_jobs(model.project()).is_empty()
        };
        if !has_jobs {
            self.skip_stage(PipelineStage::Inpaint, cx);
            return;
        }
        let run_id = self
            .inpaint_run
            .update(cx, |run, cx| run.start_auto_from_model(&dispatch, &snapshot, cx));
        match run_id {
            Some(run_id) => {
                self.stage_ids.inpaint = Some(run_id);
                self.set_stage(PipelineStage::Inpaint, cx);
            }
            None => self.skip_stage(PipelineStage::Inpaint, cx),
        }
    }

    fn start_export_stage(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.config.export_folder.clone() else {
            self.complete_pipeline(cx);
            return;
        };
        let plan = {
            let model = self.model.read(cx);
            let cache = self.cache.read(cx);
            build_export_plan(model.project(), cache, &folder)
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(message) => {
                self.fail_pipeline(PipelineStage::Export, message, true, cx);
                return;
            }
        };
        let run_id = self.export_run.update(cx, |run, cx| run.start(plan, cx));
        match run_id {
            Some(run_id) => {
                self.stage_ids.export = Some(run_id);
                self.set_stage(PipelineStage::Export, cx);
            }
            None => {
                self.fail_pipeline(
                    PipelineStage::Export,
                    "Wait for current task to finish.".to_string(),
                    false,
                    cx,
                );
            }
        }
    }

    fn on_ocr_event(&mut self, event: OcrRunEvent, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        match event {
            OcrRunEvent::Finished { run_id, .. } => {
                if self.stage_ids.ocr != Some(run_id) {
                    return;
                }
                self.stage_ids.ocr = None;
                self.emit_stage_finished(PipelineStage::Ocr, cx);
                self.advance_past(PipelineStage::Ocr, cx);
            }
            OcrRunEvent::Failed { run_id, message } => {
                if self.stage_ids.ocr == Some(run_id) {
                    self.fail_pipeline(PipelineStage::Ocr, message, true, cx);
                }
            }
            OcrRunEvent::Cancelled { run_id } => {
                if self.stage_ids.ocr == Some(run_id) {
                    self.fail_pipeline(
                        PipelineStage::Ocr,
                        "OCR cancelled.".to_string(),
                        false,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    fn on_segment_event(&mut self, event: SegmentRunEvent, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        match event {
            SegmentRunEvent::Finished { run_id, .. } => {
                if self.stage_ids.segment != Some(run_id) {
                    return;
                }
                self.segment_done = true;
                self.stage_ids.segment = None;
                self.emit_stage_finished(PipelineStage::Segment, cx);
                self.advance_past(PipelineStage::Segment, cx);
            }
            SegmentRunEvent::Failed { run_id, message } => {
                if self.stage_ids.segment != Some(run_id) {
                    return;
                }
                // Documented deviation (module docs): a
                // failed segment build chains forward like
                // the legacy stream-failure path.
                self.segment_done = true;
                self.stage_ids.segment = None;
                cx.emit(PipelineEvent::StageFailed {
                    pipeline_id: self.pipeline_id,
                    stage: PipelineStage::Segment,
                    message,
                });
                cx.notify();
                self.advance_past(PipelineStage::Segment, cx);
            }
            _ => {}
        }
    }

    fn on_style_event(&mut self, event: StyleRunEvent, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        match event {
            StyleRunEvent::Finished { run_id, .. } => {
                if self.stage_ids.style != Some(run_id) {
                    return;
                }
                self.stage_ids.style = None;
                self.emit_stage_finished(PipelineStage::Style, cx);
                self.advance_past(PipelineStage::Style, cx);
            }
            StyleRunEvent::Failed { run_id, message } => {
                if self.stage_ids.style == Some(run_id) {
                    self.fail_pipeline(PipelineStage::Style, message, true, cx);
                }
            }
            StyleRunEvent::Cancelled { run_id } => {
                if self.stage_ids.style == Some(run_id) {
                    self.fail_pipeline(
                        PipelineStage::Style,
                        "Style detection cancelled.".to_string(),
                        false,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    fn on_inpaint_event(&mut self, event: InpaintRunEvent, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        match event {
            InpaintRunEvent::Finished { run_id, .. } => {
                if self.stage_ids.inpaint != Some(run_id) {
                    return;
                }
                self.stage_ids.inpaint = None;
                self.emit_stage_finished(PipelineStage::Inpaint, cx);
                self.advance_past(PipelineStage::Inpaint, cx);
            }
            InpaintRunEvent::Failed {
                run_id, message, ..
            } => {
                if self.stage_ids.inpaint == Some(run_id) {
                    self.fail_pipeline(PipelineStage::Inpaint, message, true, cx);
                }
            }
            InpaintRunEvent::Cancelled { run_id } => {
                if self.stage_ids.inpaint == Some(run_id) {
                    self.fail_pipeline(
                        PipelineStage::Inpaint,
                        "Inpaint cancelled.".to_string(),
                        false,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    fn on_export_event(&mut self, event: ExportRunEvent, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        match event {
            ExportRunEvent::Finished { run_id, .. } => {
                if self.stage_ids.export != Some(run_id) {
                    return;
                }
                self.stage_ids.export = None;
                self.emit_stage_finished(PipelineStage::Export, cx);
                self.complete_pipeline(cx);
            }
            ExportRunEvent::Failed { run_id, message } => {
                if self.stage_ids.export == Some(run_id) {
                    self.fail_pipeline(PipelineStage::Export, message, true, cx);
                }
            }
            ExportRunEvent::Cancelled { run_id } => {
                if self.stage_ids.export == Some(run_id) {
                    self.fail_pipeline(
                        PipelineStage::Export,
                        "Export cancelled.".to_string(),
                        false,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------
// Production producers (feature-gated)
// ---------------------------------------------------------------------

/// The production style classifier (#151 seam filled): the pool-cached styling engine, built lazily on
/// first use exactly like the legacy build-on-first-detect
/// path, then `classify_entry` per job on the producer
/// thread. A build failure surfaces as that job's error and
/// the next job retries the build.
#[cfg(feature = "styling")]
fn real_style_classifier(engines: EngineHandle) -> StyleClassifier {
    use super::runs::style::StyleJob;
    Arc::new(move |job: &StyleJob| {
        let cached = engines.lock().styling.clone();
        let engine = match cached {
            Some(engine) => engine,
            None => match easyscanlate_engine_pool::styling::Engine::build() {
                Ok(engine) => {
                    engines.lock().styling = Some(engine.clone());
                    engine
                }
                Err(e) => return Err(e),
            },
        };
        engine.classify_entry(&job.path, &job.quad)
    })
}

/// The production OCR producer (#149 seam filled): the
/// ParallelEngine pump. Engine acquisition mirrors the
/// legacy queue decision (queue.rs): reuse the pool-cached
/// pipeline when its config fingerprint matches the
/// snapshot, else drop it and build exactly one fresh
/// engine. Canvases are built by the verbatim
/// `build_canvas_for` port below; `RunSession` merges and
/// reorders, and each merged canvas becomes one `OcrUnit`.
/// A build/step failure reports one per-unit `Failed` item
/// (the run entity tombstones it and still commits later
/// units that arrived; the stream then closes). The
/// dispatch cancel flag is bridged to the engine token by
/// a watcher thread, because `step` blocks in `recv`.
#[cfg(feature = "ocr")]
fn real_ocr_producer(engines: EngineHandle) -> PipelineOcrProducer {
    use easyscanlate_engine_pool::ocr::{
        ParallelEngine, RunEvent, RunSession, config_from_strings_for_lang, pipeline_fingerprint,
    };
    use super::runs::ocr::{OcrLineData, OcrUnit};
    Arc::new(move |_job, snapshot, plan, tx, cancel| {
        let settings = snapshot.settings();
        let workers = settings.ocr_workers.parse::<usize>().unwrap_or(2).max(1);
        let cfg = config_from_strings_for_lang(
            settings.ocr_language,
            &settings.ocr_text_score,
            &settings.ocr_max_side_len,
        );
        let backend = settings.ocr_language.backend();
        let (fp_workers, fp_score, fp_side, fp_backend) =
            pipeline_fingerprint(&cfg, workers, backend);
        let cached = {
            let pool = engines.lock();
            if pool.pipeline_matches(fp_workers, fp_score, fp_side, fp_backend) {
                pool.pipeline_engine()
            } else {
                None
            }
        };
        let pipeline: ParallelEngine = match cached {
            Some(engine) => engine,
            None => {
                engines.lock().clear_pipeline();
                match ParallelEngine::build_with_config(cfg, workers) {
                    Ok(engine) => {
                        engines
                            .lock()
                            .set_pipeline(engine.clone(), fp_workers, fp_score, fp_side, fp_backend);
                        engine
                    }
                    Err(e) => {
                        let _ = tx.send(OcrRunItem::Failed {
                            index: 0,
                            message: e,
                        });
                        return;
                    }
                }
            }
        };
        let token = pipeline.cancellation_token().clone();
        // Bridge the dispatch cancel flag onto the engine
        // token: step() blocks in recv_unordered, so without
        // this a cancel would only land at the next result.
        let done = Arc::new(AtomicBool::new(false));
        {
            let flag = cancel.clone();
            let done_watcher = done.clone();
            let pipeline_watcher = pipeline.clone();
            std::thread::spawn(move || {
                while !done_watcher.load(Ordering::SeqCst) && !flag.load(Ordering::SeqCst) {
                    std::thread::park_timeout(std::time::Duration::from_millis(1));
                }
                if flag.load(Ordering::SeqCst) {
                    pipeline_watcher.cancel();
                }
            });
        }
        let merge_cfg = easyscanlate_engine_pool::ocr::MergeConfig::from_threshold_str(
            &settings.ocr_merge_threshold,
        );
        let min_h = settings
            .ocr_min_text_height
            .trim()
            .parse::<f32>()
            .unwrap_or(10.0);
        let max_h = settings
            .ocr_max_text_height
            .trim()
            .parse::<f32>()
            .unwrap_or(100.0);
        let ctx = CanvasBuildCtx::from_plan(&plan);
        let mut session = RunSession::new(plan.plans.len(), workers, merge_cfg, min_h, max_h);
        let last_index = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        loop {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let last = last_index.clone();
            let step = session.step(&pipeline, &token, &mut |i| {
                last.store(i, Ordering::SeqCst);
                build_canvas_for(&ctx, i)
            });
            match step {
                Ok(Some(RunEvent::Canvas {
                    index,
                    width,
                    margin_top,
                    lines,
                })) => {
                    let item = OcrRunItem::Canvas(OcrUnit {
                        index,
                        width,
                        margin_top,
                        lines: lines
                            .into_iter()
                            .map(|line| OcrLineData::new(line.text, line.score, line.bbox.points))
                            .collect(),
                    });
                    if tx.send(item).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if cancel.load(Ordering::SeqCst) {
                        // The shared pipeline's token is
                        // terminal after a cancel (legacy
                        // clear_pipeline on cancel): drop the
                        // cache so the next tab rebuilds.
                        engines.lock().clear_pipeline();
                    } else {
                        let _ = tx.send(OcrRunItem::Failed {
                            index: last_index.load(Ordering::SeqCst),
                            message: e,
                        });
                    }
                    break;
                }
            }
        }
        done.store(true, Ordering::SeqCst);
    })
}

/// Everything the canvas builder needs for one run set: the
/// plan set (runs/ocr.rs port), native dims, and the per-run
/// image paths plus neighboring paths above/below. Legacy
/// `ocr_canvas::BuildCtx`, verbatim.
#[cfg(feature = "ocr")]
struct CanvasBuildCtx {
    runs: Vec<super::runs::ocr::OcrCanvasPlan>,
    dims: Vec<(u32, u32)>,
    paths: Vec<Vec<String>>,
    above: Vec<Option<String>>,
    below: Vec<Option<String>>,
}

#[cfg(feature = "ocr")]
impl CanvasBuildCtx {
    fn from_plan(plan: &OcrRunPlan) -> Self {
        let runs = plan.plans.clone();
        let paths: Vec<Vec<String>> = runs
            .iter()
            .map(|run| {
                (run.page_start..=run.page_end)
                    .map(|i| plan.page_paths.get(i).cloned().unwrap_or_default())
                    .collect()
            })
            .collect();
        let above: Vec<Option<String>> = runs
            .iter()
            .map(|run| {
                run.above
                    .map(|(page, _)| plan.page_paths.get(page).cloned().unwrap_or_default())
            })
            .collect();
        let below: Vec<Option<String>> = runs
            .iter()
            .map(|run| {
                run.below
                    .map(|(page, _)| plan.page_paths.get(page).cloned().unwrap_or_default())
            })
            .collect();
        Self {
            runs,
            dims: plan.dims.clone(),
            paths,
            above,
            below,
        }
    }
}

/// Builds the stitched canvas of one run (legacy
/// `ocr_canvas::build_canvas_for`, verbatim over the ported
/// plan type): pages stacked at the first page's width with
/// margin strips of neighboring content above and below.
/// Returns the canvas plus `(width, margin_top)`.
#[cfg(feature = "ocr")]
fn build_canvas_for(ctx: &CanvasBuildCtx, index: usize) -> Result<(RgbImage, u32, u32), String> {
    use super::runs::ocr::STITCH_MARGIN_RATIO;
    use easyscanlate_engine_pool::ocr::load_rgb;
    let run = *ctx
        .runs
        .get(index)
        .ok_or_else(|| format!("ocr canvas out of range: {index}"))?;
    let paths = ctx
        .paths
        .get(index)
        .ok_or_else(|| format!("ocr canvas paths out of range: {index}"))?;
    let mut loaded = Vec::with_capacity(paths.len());
    for path in paths {
        match load_rgb(path) {
            Some(image) => loaded.push(image),
            None => {
                return Err(format!("undecodable page {path} (run {index})"));
            }
        }
    }
    let Some(first) = loaded.first() else {
        return Err(format!("ocr run {index} covers no pages"));
    };
    let width = first.width();
    let end = run.page_end.min(ctx.dims.len().saturating_sub(1));
    if run.page_start >= ctx.dims.len() || end < run.page_start {
        return Err(format!("ocr run {index} covers no known pages"));
    }
    let body_h = body_height(&ctx.dims[run.page_start..=end], width, run.band);
    let margin = (STITCH_MARGIN_RATIO * body_h as f32).round().max(1.0) as u32;
    let above = match (ctx.above.get(index).and_then(|o| o.as_deref()), run.above) {
        (Some(path), Some((_, band))) => {
            load_rgb(path).and_then(|image| top_margin_strip(&image, band, width, margin))
        }
        _ => None,
    };
    let below = match (ctx.below.get(index).and_then(|o| o.as_deref()), run.below) {
        (Some(path), Some((_, band))) => {
            load_rgb(path).and_then(|image| bottom_margin_strip(&image, band, width, margin))
        }
        _ => None,
    };
    let margin_top = above.as_ref().map_or(0, |strip| strip.height());
    let canvas = stack_run(above, &loaded, below, width, run.band);
    Ok((canvas, width, margin_top))
}

/// Crops `margin` rows starting at `y` and scales the strip
/// to `width` (legacy `strip`, verbatim).
#[cfg(feature = "ocr")]
fn strip(image: &RgbImage, margin: u32, y: u32, width: u32) -> Option<RgbImage> {
    if margin == 0 || image.height() < margin || width == 0 {
        return None;
    }
    let y = y.min(image.height() - margin);
    let crop = imageops::crop_imm(image, 0, y, image.width(), margin).to_image();
    Some(imageops::resize(
        &crop,
        width,
        (margin as f32 * width as f32 / image.width().max(1) as f32)
            .round()
            .max(1.0) as u32,
        imageops::FilterType::Triangle,
    ))
}

/// Crops `margin` rows at the bottom (`bottom`) or top edge
/// of `band` and scales to `width` (legacy `band_strip`).
#[cfg(feature = "ocr")]
fn band_strip(
    image: &RgbImage,
    band: (f32, f32),
    margin: u32,
    width: u32,
    bottom: bool,
) -> Option<RgbImage> {
    let height = image.height() as f32;
    let band_height = (band.1 - band.0) * height;
    if band_height < 1.0 || margin == 0 || width == 0 {
        return None;
    }
    let band_top = band.0 * height;
    let y = if bottom {
        band_top + band_height - margin as f32
    } else {
        band_top
    };
    strip(image, margin, y.round().max(0.0) as u32, width)
}

/// The run's top margin strip (legacy, verbatim).
#[cfg(feature = "ocr")]
fn top_margin_strip(
    image: &RgbImage,
    band: (f32, f32),
    width: u32,
    margin: u32,
) -> Option<RgbImage> {
    band_strip(image, band, margin, width, true)
}

/// The run's bottom margin strip (legacy, verbatim).
#[cfg(feature = "ocr")]
fn bottom_margin_strip(
    image: &RgbImage,
    band: (f32, f32),
    width: u32,
    margin: u32,
) -> Option<RgbImage> {
    band_strip(image, band, margin, width, false)
}

/// The part of `image` covered by `band`, scaled to `width`
/// (legacy `band_body`, verbatim).
#[cfg(feature = "ocr")]
fn band_body(image: &RgbImage, band: (f32, f32), width: u32) -> RgbImage {
    let height = image.height();
    let band_top = (band.0 * height as f32).round() as u32;
    let band_bottom = (band.1 * height as f32).round() as u32;
    let band_height = band_bottom.saturating_sub(band_top);
    if band_height == 0 || width == 0 {
        return RgbImage::new(width, 0);
    }
    let crop = imageops::crop_imm(image, 0, band_top, width, band_height).to_image();
    if crop.width() == width {
        return crop;
    }
    imageops::resize(
        &crop,
        width,
        (crop.height() as f32 * width as f32 / crop.width().max(1) as f32)
            .round()
            .max(1.0) as u32,
        imageops::FilterType::Triangle,
    )
}

/// Scaled height of a run's body (legacy `body_height`).
#[cfg(feature = "ocr")]
fn body_height(pages: &[(u32, u32)], width: u32, band: (f32, f32)) -> u32 {
    if pages.is_empty() || width == 0 {
        return 0;
    }
    let stacked: f32 = pages
        .iter()
        .map(|&(w, h)| h as f32 * width as f32 / w.max(1) as f32)
        .sum();
    (stacked * (band.1 - band.0)).round() as u32
}

/// Stacks the run's canvas: top margin strip, band body,
/// bottom margin strip (legacy `stack_run`, verbatim).
#[cfg(feature = "ocr")]
fn stack_run(
    top: Option<RgbImage>,
    pages: &[RgbImage],
    bottom: Option<RgbImage>,
    width: u32,
    band: (f32, f32),
) -> RgbImage {
    let top_h = top.as_ref().map_or(0, |s| s.height());
    let bottom_h = bottom.as_ref().map_or(0, |s| s.height());
    let body: Vec<RgbImage> = pages.iter().map(|p| band_body(p, band, width)).collect();
    let body_h: u32 = body.iter().map(|b| b.height()).sum();
    let mut out = RgbImage::new(width, top_h + body_h + bottom_h);
    if let Some(strip) = top {
        imageops::replace(&mut out, &strip, 0, 0);
    }
    let mut y = top_h;
    for page in &body {
        imageops::replace(&mut out, page, 0, y as i64);
        y += page.height();
    }
    if let Some(strip) = bottom {
        imageops::replace(&mut out, &strip, 0, y as i64);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use easyscanlate_engine_pool::{JobKind, OwnerId};
    use easyscanlate_model::{EntryStyle, ImageId, Project};
    use gpui_kit::{AppContext as _, Context, Entity, TestAppContext};

    use super::super::model::ProjectModel;
    use super::super::page_cache::PageCache;
    use super::super::runs::export::{ExportPageResult, ExportRun, ExportRunStatus};
    use super::super::runs::inpaint::{InpaintRun, InpaintRunStatus};
    use super::super::runs::ocr::{OcrLineData, OcrRun, OcrRunItem, OcrRunStatus, OcrUnit};
    use super::super::runs::segment::{SegmentRun, SegmentRunStatus};
    use super::super::runs::style::{StyleJob, StyleRun, StyleRunStatus};
    use super::*;
    use crate::platform::errors::test_support::{click, open_host, render_dialog};
    use crate::platform::errors::{ERROR_MESSAGE_SELECTOR, ERROR_OK_SELECTOR};
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::shell::services::EngineHandle;

    struct Recorder {
        events: Vec<PipelineEvent>,
        _subscription: Subscription,
    }

    impl Recorder {
        fn new(run: &Entity<PipelineRun>, cx: &mut Context<Self>) -> Self {
            let subscription = cx.subscribe(run, |this, _run, event: &PipelineEvent, _cx| {
                this.events.push(event.clone());
            });
            Self {
                events: Vec::new(),
                _subscription: subscription,
            }
        }
    }

    struct Setup {
        model: Entity<ProjectModel>,
        cache: Entity<PageCache>,
        ocr_run: Entity<OcrRun>,
        segment_run: Entity<SegmentRun>,
        style_run: Entity<StyleRun>,
        inpaint_run: Entity<InpaintRun>,
        export_run: Entity<ExportRun>,
        pipeline: Entity<PipelineRun>,
        recorder: Entity<Recorder>,
        handle: EngineHandle,
        dispatch: EngineDispatch,
        image_id: ImageId,
        page_path: std::path::PathBuf,
        owner: OwnerId,
    }

    fn settings_snapshot(auto_sfx: bool, auto_style: bool, auto_inpaint: bool) -> SettingsSnapshot {
        SettingsSnapshot::new(easyscanlate_settings::Settings {
            auto_sfx_filter: auto_sfx,
            auto_style_detect: auto_style,
            auto_inpaint: auto_inpaint,
            auto_inpaint_model: easyscanlate_settings::AutoInpaintModel::Telea,
            ..Default::default()
        })
    }

    /// One real 120x160 PNG on disk (segment/inpaint/export
    /// producers decode it for real; OCR is fake-driven).
    fn setup(cx: &mut TestAppContext, name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-pipeline-test-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let page_path = dir.join(format!("{name}.png"));
        let mut img = image::RgbaImage::from_pixel(120, 160, image::Rgba([255, 255, 255, 255]));
        for y in 20..60u32 {
            for x in 20..90u32 {
                img.put_pixel(x, y, image::Rgba([30, 30, 30, 255]));
            }
        }
        img.save(&page_path).expect("page png");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image(page_path.to_string_lossy().into_owned(), 120.0, 160.0, cx)
        });
        let cache = cx.new(|_| PageCache::new());
        let ocr_run = cx.new(|_| OcrRun::new());
        let segment_run = cx.new(|_| SegmentRun::new());
        let style_run = cx.new(|_| StyleRun::new());
        let owner = OwnerId(4242);
        let inpaint_run = cx.new(|_| InpaintRun::new(model.clone(), cache.clone(), owner));
        let export_run = cx.new(|_| ExportRun::new());
        let pipeline = cx.new(|cx| {
            PipelineRun::new(
                model.clone(),
                cache.clone(),
                ocr_run.clone(),
                segment_run.clone(),
                style_run.clone(),
                inpaint_run.clone(),
                export_run.clone(),
                owner,
                cx,
            )
        });
        let recorder = cx.new(|cx| Recorder::new(&pipeline, cx));
        let handle = EngineHandle::new();
        let dispatch = EngineDispatch::new(handle.clone());
        Setup {
            model,
            cache,
            ocr_run,
            segment_run,
            style_run,
            inpaint_run,
            export_run,
            pipeline,
            recorder,
            handle,
            dispatch,
            image_id,
            page_path,
            owner,
        }
    }

    fn pipeline_status(cx: &mut TestAppContext, setup: &Setup) -> PipelineStatus {
        setup
            .pipeline
            .update(cx, |pipeline, _cx| pipeline.status().clone())
    }

    fn pipeline_progress(cx: &mut TestAppContext, setup: &Setup) -> Option<f32> {
        setup
            .pipeline
            .read_with(cx, |pipeline, cx| pipeline.progress(cx))
    }

    fn started_stages(cx: &mut TestAppContext, setup: &Setup) -> Vec<PipelineStage> {
        setup
            .recorder
            .update(cx, |recorder, _cx| {
                recorder
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        PipelineEvent::StageStarted { stage, .. } => Some(*stage),
                        _ => None,
                    })
                    .collect()
            })
    }

    fn approx(got: Option<f32>, expected: f32) {
        let got = got.expect("progress reading present");
        assert!(
            (got - expected).abs() < 1e-6,
            "progress {got} != expected {expected}"
        );
    }

    fn ocr_unit(index: usize) -> OcrRunItem {
        OcrRunItem::Canvas(OcrUnit {
            index,
            width: 120,
            margin_top: 0,
            lines: vec![OcrLineData::new(
                "fake line",
                0.9,
                [[20.0, 20.0], [90.0, 20.0], [90.0, 60.0], [20.0, 60.0]],
            )],
        })
    }

    /// Fake OCR producer that sends nothing and parks until
    /// released or cancelled (the test drives `on_item`
    /// synchronously, the repo's deterministic pattern).
    fn parked_ocr_producer(release: Arc<AtomicBool>) -> PipelineOcrProducer {
        Arc::new(move |_job, _snap, _plan, _tx, cancel| {
            while !release.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
        })
    }

    /// Gated fake classifier: records calls, parks on the
    /// gate before returning a default style per job.
    fn gated_classifier(
        gate: Arc<AtomicBool>,
        calls: Arc<std::sync::Mutex<Vec<easyscanlate_model::EntryId>>>,
    ) -> StyleClassifier {
        Arc::new(move |job: &StyleJob| {
            // Record entry first: tests use the call count
            // as the producer-dispatched signal, then hold
            // the gate so no outcome is sent early.
            calls
                .lock()
                .expect("classifier calls poisoned")
                .push(job.entry_id);
            while !gate.load(Ordering::SeqCst) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            Ok(EntryStyle::default())
        })
    }

    /// Drive the single-unit OCR run to completion
    /// synchronously (one 120x160 page plans exactly one run).
    fn drive_ocr(cx: &mut TestAppContext, setup: &Setup) {
        let ocr_id = setup.ocr_run.read_with(cx, |run, _cx| run.run_id());
        let accepted = setup.ocr_run.update(cx, |run, cx| {
            run.on_item(ocr_id, ocr_unit(0), &setup.model, cx)
        });
        assert!(accepted, "ocr unit accepted");
    }

    #[gpui_kit::test]
    fn chain_order_and_progress_across_stages(cx: &mut TestAppContext) {
        let setup = setup(cx, "chain");
        let export_folder = setup.page_path.parent().expect("temp dir").join("out");
        let ocr_release = Arc::new(AtomicBool::new(false));
        let classifier_gate = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let producers = PipelineProducers::new(
            Some(parked_ocr_producer(ocr_release.clone())),
            Some(gated_classifier(classifier_gate.clone(), calls.clone())),
        );
        // SFX + style on, solo inpaint off (covered by the
        // inpaint test below), export chained last.
        let snapshot = settings_snapshot(true, true, false);
        let started = setup.pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(
                &setup.dispatch,
                &snapshot,
                producers,
                Some(export_folder.clone()),
                cx,
            )
        });
        let pipeline_id = started.expect("pipeline started");
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Ocr,
            }
        );
        approx(pipeline_progress(cx, &setup), 0.0);
        // Second start while running refuses (legacy busy).
        let producers_again = PipelineProducers::new(None, None);
        let refused = setup.pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(
                &setup.dispatch,
                &snapshot,
                producers_again,
                None,
                cx,
            )
        });
        assert_eq!(refused, None);

        // OCR finishes synchronously -> segment stage.
        drive_ocr(cx, &setup);
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Segment,
            }
        );
        // OCR done (5), segment granular 0, style solo step
        // already 1 per the legacy rule (ocr done, not building):
        // (5 + 0 + 1) / 8.
        approx(pipeline_progress(cx, &setup), 6.0 / 8.0);

        // Segment stream failure chains forward (documented
        // deviation rule), driven synchronously.
        let segment_id = setup.segment_run.read_with(cx, |run, _cx| run.run_id());
        let settled = setup.segment_run.update(cx, |run, cx| {
            run.fail_stream(segment_id, "boom".to_string(), &setup.model, cx)
        });
        assert!(settled, "segment stream settled");
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Style,
            }
        );

        approx(pipeline_progress(cx, &setup), 1.0);

        // Dispatch-weight sequencing WITHOUT polling the
        // executor (CI run 48954568931: polling parks the
        // next stage's consumer, and its producer's send
        // then wakes it cross-thread - the test scheduler
        // panics). The parked OCR producer holds its slot
        // (weight 4), so segment/style jobs queued behind
        // it and no producer has spawned. Free the OCR slot
        // synchronously via cancel_job (weight release with
        // no App context), pre-release the classifier gate,
        // and dispatch_pending pops by priority: Styling(1)
        // beats Segment(2), and 2+4 > capacity 5 keeps the
        // real segment producer queued forever. The style
        // producer then stages, sends, and returns while
        // its consumer task has never been polled (no
        // registered waker; sends buffer harmlessly) - the
        // repo's deterministic threaded-test pattern.
        let ocr_job_id = setup
            .handle
            .lock()
            .queue
            .running_for(setup.owner, JobKind::ocr_auto())
            .map(|job| job.id)
            .expect("ocr dispatch job running");
        setup.dispatch.cancel_job(ocr_job_id);
        classifier_gate.store(true, Ordering::SeqCst);
        cx.update(|cx| setup.dispatch.dispatch_pending(cx));
        let mut dispatched = false;
        for _ in 0..10_000 {
            if calls.lock().expect("calls poisoned").len() >= 1 {
                dispatched = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(dispatched, "style producer dispatched");
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Style,
            }
        );
        // Producer stages + sends + returns while unpolled.
        std::thread::sleep(Duration::from_millis(500));

        // Settle style synchronously from its staged inbox;
        // the pipeline advances to export on this thread,
        // whose producer likewise runs unpolled.
        let style_id = setup.style_run.read_with(cx, |run, _cx| run.run_id());
        let applied = setup
            .style_run
            .update(cx, |run, cx| run.apply_staged(style_id, &setup.model, cx));
        assert!(applied, "style staged results applied");
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Export,
            }
        );

        // Record the single export page synchronously; the
        // entity finalizes and the pipeline completes. The
        // real export producer rasterizes concurrently into
        // the same plan with its consumer never polled.
        let export_id = setup.export_run.read_with(cx, |run, _cx| run.run_id());
        assert!(
            setup.export_run.read_with(cx, |run, _cx| run.is_running()),
            "export running"
        );
        let out_path = setup
            .export_run
            .read_with(cx, |run, _cx| run.output_paths()[0].clone());
        let accepted = setup.export_run.update(cx, |run, cx| {
            run.record_page_result(
                ExportPageResult {
                    run_id: export_id,
                    idx: 0,
                    image_id: setup.image_id,
                    out_path: out_path.clone(),
                    result: Ok(out_path),
                },
                cx,
            )
        });
        assert!(accepted, "export page recorded");
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Completed { pipeline_id }
        );
        assert_eq!(
            started_stages(cx, &setup),
            vec![
                PipelineStage::Ocr,
                PipelineStage::Segment,
                PipelineStage::Style,
                PipelineStage::Export,
            ],
            "chain order: inpaint disabled, export last"
        );
        assert_eq!(pipeline_progress(cx, &setup), None);
        // The OCR entry landed and style was applied to it.
        let texts: Vec<String> = setup.model.update(cx, |model, _cx| {
            model
                .project()
                .visible_for(setup.image_id)
                .map(|entry| entry.text.clone())
                .collect()
        });
        assert_eq!(texts, vec!["fake line".to_string()]);
        assert!(matches!(
            setup.style_run.read_with(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Completed { applied: 1, .. }
        ));
        assert!(matches!(
            setup.export_run.read_with(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Completed { saved: 1, .. }
        ));
        // Release the parked OCR producer so its thread exits.
        ocr_release.store(true, Ordering::SeqCst);
    }

    #[gpui_kit::test]
    fn inpaint_stage_completes_the_chain(cx: &mut TestAppContext) {
        let setup = setup(cx, "inpaint");
        let ocr_release = Arc::new(AtomicBool::new(false));
        let producers = PipelineProducers::new(Some(parked_ocr_producer(ocr_release.clone())), None);
        // Only auto-inpaint on (Telea model in the snapshot).
        let snapshot = settings_snapshot(false, false, true);
        let started = setup.pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(&setup.dispatch, &snapshot, producers, None, cx)
        });
        let pipeline_id = started.expect("pipeline started");

        drive_ocr(cx, &setup);
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Running {
                pipeline_id,
                stage: PipelineStage::Inpaint,
            }
        );
        // OCR done (5), inpaint pending its one unit (0),
        // divisor 5+3.
        approx(pipeline_progress(cx, &setup), 5.0 / 8.0);

        // The Telea producer runs on a real thread over the
        // temp PNG. Give it ample time to finish (deposit
        // patches, drop senders) BEFORE the first executor
        // poll, per the repo's deterministic threaded-test
        // pattern; then drain everything in one poll.
        std::thread::sleep(Duration::from_millis(2000));
        ocr_release.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();

        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Completed { pipeline_id }
        );
        assert_eq!(
            started_stages(cx, &setup),
            vec![PipelineStage::Ocr, PipelineStage::Inpaint],
            "disabled segment/style stages stay silent"
        );
        assert!(matches!(
            setup.inpaint_run.read_with(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Completed { applied: 1, .. }
        ));
        let patches = setup.model.update(cx, |model, _cx| {
            model.project().inpaint_for(setup.image_id).count()
        });
        assert_eq!(patches, 1, "telea patch committed to the model");
    }

    #[gpui_kit::test]
    fn cancel_all_stops_every_stage_and_clears_progress(cx: &mut TestAppContext) {
        let setup = setup(cx, "cancel");
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let ocr_producer: PipelineOcrProducer = Arc::new(move |_job, _snap, _plan, _tx, cancel| {
            let _ = started_tx.send(());
            while !cancel.load(Ordering::SeqCst) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            let _ = done_tx.send(());
        });
        let producers = PipelineProducers::new(Some(ocr_producer), None);
        let snapshot = settings_snapshot(true, true, true);
        let export_folder = setup.page_path.parent().expect("temp dir").join("cancel-out");
        let started = setup.pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(
                &setup.dispatch,
                &snapshot,
                producers,
                Some(export_folder),
                cx,
            )
        });
        let pipeline_id = started.expect("pipeline started");
        started_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("ocr producer invoked");
        let ocr_run_id = setup.ocr_run.read_with(cx, |run, _cx| run.run_id());
        assert!(setup.ocr_run.read_with(cx, |run, _cx| run.is_running()));

        setup
            .pipeline
            .update(cx, |pipeline, cx| pipeline.cancel_all(cx));

        // Synchronous effects: pipeline terminal, OCR run
        // cancelled, queue weight freed, progress cleared.
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Cancelled { pipeline_id }
        );
        assert_eq!(
            setup.ocr_run.read_with(cx, |run, _cx| run.status().clone()),
            OcrRunStatus::Cancelled {
                run_id: ocr_run_id
            }
        );
        assert_eq!(pipeline_progress(cx, &setup), None);
        assert_eq!(setup.handle.lock().queue.used_weight(), 0);
        let status = setup
            .model
            .update(cx, |model, _cx| model.status().to_string());
        assert_eq!(status, "Pipeline cancelled.");

        done_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("producer observed cancel");
        std::thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();
        // Nothing downstream ever started.
        assert!(matches!(
            setup.segment_run.read_with(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Idle
        ));
        assert!(matches!(
            setup.style_run.read_with(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Idle
        ));
        assert!(matches!(
            setup.inpaint_run.read_with(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Idle
        ));
        assert!(matches!(
            setup.export_run.read_with(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Idle
        ));
        assert_eq!(started_stages(cx, &setup), vec![PipelineStage::Ocr]);
        let visible = setup.model.update(cx, |model, _cx| {
            model.project().visible_for(setup.image_id).count()
        });
        assert_eq!(visible, 0);
        // A second cancel is a no-op (terminal stays).
        setup
            .pipeline
            .update(cx, |pipeline, cx| pipeline.cancel_all(cx));
        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Cancelled { pipeline_id }
        );
    }

    #[gpui_kit::test]
    fn ocr_stage_queues_behind_another_owners_job(cx: &mut TestAppContext) {
        let setup = setup(cx, "queued");
        // Occupy the pool: a Segment-weight (4) job for a
        // different owner (another tab), gated on release.
        // OCR also weighs 4, so 4+4 exceeds capacity 5 and
        // the pipeline's OCR job must queue, not dispatch.
        let blocker_release = Arc::new(AtomicBool::new(false));
        let (blocker_done_tx, blocker_done_rx) = mpsc::channel::<()>();
        let blocker_snapshot = settings_snapshot(false, false, false);
        let blocker_release2 = blocker_release.clone();
        let (_blocker_job, _blocker_guard) = cx.update(|cx| {
            setup.dispatch.submit_threaded(
                cx,
                OwnerId(999),
                JobKind::Segment,
                blocker_snapshot,
                move |_job, _snap, _tx, _cancel| {
                    while !blocker_release2.load(Ordering::SeqCst) {
                        std::thread::park_timeout(Duration::from_millis(1));
                    }
                    let _ = blocker_done_tx.send(());
                },
            )
        });

        let (invoked_tx, invoked_rx) = mpsc::channel::<()>();
        let (ocr_done_tx, ocr_done_rx) = mpsc::channel::<()>();
        let ocr_producer: PipelineOcrProducer = Arc::new(move |_job, _snap, _plan, tx, _cancel| {
            let _ = invoked_tx.send(());
            // Done first: the test sleeps before polling, by
            // which time the send + thread exit have landed.
            let _ = ocr_done_tx.send(());
            let _ = tx.send(ocr_unit(0));
        });
        let producers = PipelineProducers::new(Some(ocr_producer), None);
        let snapshot = settings_snapshot(false, false, false);
        let started = setup.pipeline.update(cx, |pipeline, cx| {
            pipeline.start_pipeline(&setup.dispatch, &snapshot, producers, None, cx)
        });
        let pipeline_id = started.expect("pipeline started (queued)");
        // The run entity began (Running) but its producer
        // thread must not have been spawned while queued.
        assert!(setup.ocr_run.read_with(cx, |run, _cx| run.is_running()));
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            invoked_rx.try_recv().is_err(),
            "queued OCR producer must not run behind the blocker"
        );

        blocker_release.store(true, Ordering::SeqCst);
        blocker_done_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("blocker producer finished");
        // Free the blocker's slot synchronously (cancel_job
        // releases running weight with no App context) and
        // let dispatch_pending pop the queued OCR job: its
        // producer thread spawns while every consumer task
        // stays unpolled, so its unit send buffers without
        // a cross-thread wake (CI run 48954568931 - polling
        // here parked the consumer first and stranded the
        // run Running). The unit lands in the bridge buffer;
        // settle the run synchronously via on_item below.
        setup.dispatch.cancel_job(_blocker_job.id);
        cx.update(|cx| setup.dispatch.dispatch_pending(cx));
        invoked_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("queued OCR producer dispatched after release");
        ocr_done_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("queued OCR producer finished");
        std::thread::sleep(Duration::from_millis(200));
        drive_ocr(cx, &setup);

        assert_eq!(
            pipeline_status(cx, &setup),
            PipelineStatus::Completed { pipeline_id }
        );
        assert_eq!(started_stages(cx, &setup), vec![PipelineStage::Ocr]);
        let texts: Vec<String> = setup.model.update(cx, |model, _cx| {
            model
                .project()
                .visible_for(setup.image_id)
                .map(|entry| entry.text.clone())
                .collect()
        });
        assert_eq!(texts, vec!["fake line".to_string()]);
    }

    #[gpui_kit::test]
    fn editor_start_pipeline_seam_runs_and_cancels(cx: &mut TestAppContext) {
        use crate::bootstrap::init_app;
        use crate::features::project::editor_view::ProjectEditor;
        use crate::features::project::fake::populate_fake_project;

        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            populate_fake_project(model, cx);
        });
        let (editor, mut vcx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        let dispatch = EngineDispatch::new(EngineHandle::new());
        let snapshot = settings_snapshot(false, false, false);
        let ocr_release = Arc::new(AtomicBool::new(false));
        let producers =
            PipelineProducers::new(Some(parked_ocr_producer(ocr_release.clone())), None);
        let started = editor.update(&mut *vcx, |editor, cx| {
            editor.start_pipeline(&dispatch, &snapshot, producers, None, cx)
        });
        assert!(started.is_some(), "editor pipeline started");
        let (running, ocr_running, progress) = editor.read_with(&*vcx, |editor, cx| {
            (
                editor.pipeline_running(cx),
                editor.ocr_running(cx),
                editor.pipeline_progress(cx),
            )
        });
        assert!(running, "pipeline running through the editor seam");
        assert!(ocr_running, "ocr run feeding the editor policy");
        assert_eq!(progress, Some(0.0));

        editor.update(&mut *vcx, |editor, cx| editor.cancel_pipeline(cx));
        let (running, progress) = editor.read_with(&*vcx, |editor, cx| {
            (editor.pipeline_running(cx), editor.pipeline_progress(cx))
        });
        assert!(!running, "cancel_pipeline stopped the chain");
        assert_eq!(progress, None);
        ocr_release.store(true, Ordering::SeqCst);
    }

    /// Legacy stage titles map from the pipeline stage (the Iced
    /// engine-build handlers' wording).
    #[test]
    fn stage_failure_titles_match_the_legacy_handlers() {
        assert_eq!(stage_failure_title(PipelineStage::Ocr), "OCR couldn't start");
        assert_eq!(
            stage_failure_title(PipelineStage::Segment),
            "Segmentation couldn't start"
        );
        assert_eq!(
            stage_failure_title(PipelineStage::Style),
            "Styling couldn't start"
        );
        assert_eq!(
            stage_failure_title(PipelineStage::Inpaint),
            "Auto-inpainting couldn't start"
        );
        assert_eq!(
            stage_failure_title(PipelineStage::Export),
            "Couldn't export images"
        );
    }

    /// Acceptance (#260): an engine-unavailable pipeline start
    /// (the legacy "OCR is not available in this build." engine
    /// build failure) raises the platform error dialog; OK
    /// dismisses it and the pipeline stays Failed on the status.
    #[gpui_kit::test]
    fn engine_unavailable_start_opens_error_dialog(cx: &mut TestAppContext) {
        let mut vcx = open_host(cx);
        let setup = setup(&mut vcx, "engine-dialog");
        let snapshot = settings_snapshot(false, false, false);
        let started = setup.pipeline.update(&mut vcx, |pipeline, cx| {
            pipeline.start_pipeline(
                &setup.dispatch,
                &snapshot,
                PipelineProducers::new(None, None),
                None,
                cx,
            )
        });
        let pipeline_id = started.expect("pipeline start mints an id");
        assert_eq!(
            pipeline_status(&mut vcx, &setup),
            PipelineStatus::Failed {
                pipeline_id,
                stage: PipelineStage::Ocr,
                message: "OCR is not available in this build.".to_string(),
            },
            "engine-unavailable start fails the OCR stage"
        );

        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "engine start failure draws the dialog body"
        );
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_some(),
            "engine start failure draws OK"
        );

        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the engine-start dialog"
        );

        let _ = std::fs::remove_dir_all(
            setup.page_path.parent().expect("page dir"),
        );
    }
}
