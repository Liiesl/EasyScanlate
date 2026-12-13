//! Unified run staleness / cancellation matrix (issue #155,
//! P6-08; plan section 6.1): every run entity, started twice,
//! must reject the old run's late results while accepting the
//! current run's, and cancellation must stop producer threads
//! and free dispatch weight without leaking tasks.
//!
//! This module is tests-only. Each run module already carries
//! its own unit tests (issue #149-#154); this file pins the
//! cross-kind contract from the sibling seam: start -> cancel
//! -> restart -> stale rejected, current accepted, asserted
//! against untouched model state.
//!
//! Determinism rules (the #148/#151/#152/#154 producer-thread
//! lessons, CI Forge): never poll the GPUI test executor while
//! a producer can send; producers are gated on std channels the
//! test controls, and completion is proven by blocking on the
//! producer's done signal (with a generous hang guard), never
//! by sleeping or bounded polling. Entity state is driven
//! through the synchronous pub(crate) seams (on_item,
//! apply_grid_result, apply_staged, record_page_result,
//! finish_batch, on_outcome) exactly like the in-module tests.

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    use easyscanlate_engine_pool::{EngineOutcome, JobKind, OwnerId};
    use easyscanlate_model::{EntryId, EntrySource, EntryStyle, ImageId, NewEntry, Project, Quad};
    use easyscanlate_settings::InpaintBackend;
    use easyscanlate_translation::{CompatKind, Model, ModelWire, Provider};
    use gpui_kit::{App, AppContext as _, Entity, SharedString, TestAppContext};

    use super::super::super::model::ProjectModel;
    use super::super::super::page_cache::PageCache;
    use super::super::super::pipeline::{
        PipelineOcrProducer, PipelineProducers, PipelineRun, PipelineStage, PipelineStatus,
    };
    #[cfg(not(feature = "segment"))]
    use super::super::availability::{Availability, FeatureSet, Subsystem, availability};
    use super::super::export::{
        ExportPageJob, ExportPageResult, ExportRasterizer, ExportRun, ExportRunStatus,
        ExportSnapshot, build_export_plan, export_pages_streaming,
    };
    use super::super::inpaint::{InpaintRun, InpaintRunKind, InpaintRunStatus, ManualSelectionJob};
    use super::super::ocr::{
        OcrLineData, OcrPageInput, OcrRun, OcrRunItem, OcrRunPlan, OcrRunStatus, OcrUnit,
    };
    use super::super::segment::{SegmentPageInput, SegmentRun, SegmentRunStatus};
    use super::super::style::{StyleClassifier, StyleRun, StyleRunStatus};
    use super::super::translate::{
        BatchPlan, ProviderSnapshot, TranslateJob, TranslateRun, TranslateRunStatus,
        TranslateTargetSnapshot,
    };
    use crate::services::bridge::BridgeSender;
    use crate::services::engine_dispatch::{EngineDispatch, JobGuard};
    use crate::settings_state::SettingsSnapshot;
    use crate::shell::services::EngineHandle;

    fn snapshot() -> SettingsSnapshot {
        SettingsSnapshot::new(easyscanlate_settings::Settings::default())
    }

    fn settings_snapshot(auto_sfx: bool, auto_style: bool, auto_inpaint: bool) -> SettingsSnapshot {
        SettingsSnapshot::new(easyscanlate_settings::Settings {
            auto_sfx_filter: auto_sfx,
            auto_style_detect: auto_style,
            auto_inpaint: auto_inpaint,
            ..Default::default()
        })
    }

    fn dispatch_pair() -> (EngineDispatch, EngineHandle) {
        let handle = EngineHandle::new();
        (EngineDispatch::new(handle.clone()), handle)
    }

    /// Signals when its owning producer closure is dropped
    /// (producer thread finished its loop): the test blocks on
    /// the receiver instead of polling the producer.
    struct DoneOnDrop(mpsc::Sender<()>);

    impl Drop for DoneOnDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn wait_done(rx: &mpsc::Receiver<()>, what: &str) {
        rx.recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("{what}: producer thread did not finish: {e}"));
    }

    /// Occupy the dispatch pool with a weight-4 Segment job for
    /// another owner whose producer parks on the gate. Weight-4
    /// jobs submitted afterwards (segment, OCR, Lama inpaint)
    /// stay queued: their factories are stored, no producer
    /// thread ever spawns, and cancellation frees them
    /// synchronously. Returns the guard, the gate, and the
    /// producer-done receiver.
    fn submit_gated_blocker(
        cx: &mut App,
        dispatch: &EngineDispatch,
        owner: OwnerId,
    ) -> (JobGuard, mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = Arc::new(Mutex::new(gate_rx));
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let done = DoneOnDrop(done_tx);
        let (_queued, guard) = dispatch.submit_threaded(
            cx,
            owner,
            JobKind::Segment,
            snapshot(),
            move |_job, _snap, _tx, _cancel| {
                let _ = gate_rx.lock().expect("blocker gate poisoned").recv();
                drop(done);
            },
        );
        (guard, gate_tx, done_rx)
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

    // -----------------------------------------------------------------
    // TranslateRun (batch): stale completions rejected after restart.
    // -----------------------------------------------------------------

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

    fn batch_plan(image_id: ImageId, ids: &[EntryId]) -> BatchPlan {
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

    fn translation_of(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        entry_id: EntryId,
    ) -> Option<String> {
        model.update(cx, |model, _cx| {
            let project = model.project();
            let profile_id = project.profiles.find_by_name("Korean(auto)")?;
            project
                .profiles
                .iter()
                .find(|p| p.id == profile_id)
                .and_then(|p| p.translation_of(entry_id))
                .map(str::to_string)
        })
    }

    #[gpui_kit::test]
    fn translate_stale_batch_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![entry("one"), entry("two")], cx)
            })
            .expect("entries appended");
        let run = cx.new(|_| TranslateRun::new());

        // The start_batch consumer task stays parked in the
        // test executor (never polled): completions are driven
        // synchronously through finish_batch, as in-module.
        let first = run
            .update(cx, |run, cx| {
                run.start_batch(
                    batch_plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("first run starts");
        assert_eq!(first, 1);

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Cancelled { run_id: 1 }
        );

        let second = run
            .update(cx, |run, cx| {
                run.start_batch(
                    batch_plan(image_id, &ids),
                    provider_snapshot(),
                    model.clone(),
                    cx,
                )
            })
            .expect("restart starts");
        assert_eq!(second, 2);

        // The cancelled run's late completion is stale: rejected,
        // and the current run, the model, and the failure list
        // are all untouched.
        let stale = run.update(cx, |run, cx| {
            run.finish_batch(
                first,
                Ok(vec!["uno".to_string(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(!stale, "cancelled run's completion is stale after restart");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Running {
                run_id: 2,
                total: 2
            }
        );
        assert!(run.update(cx, |run, _cx| run.failures().is_empty()));
        assert_eq!(translation_of(cx, &model, ids[0]), None);
        assert_eq!(translation_of(cx, &model, ids[1]), None);

        // The current run's completion still lands.
        let accepted = run.update(cx, |run, cx| {
            run.finish_batch(
                second,
                Ok(vec!["uno".to_string(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(accepted, "current run's completion is accepted");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Completed {
                run_id: 2,
                saved: 2,
                total: 2
            }
        );
        assert_eq!(translation_of(cx, &model, ids[0]).as_deref(), Some("uno"));
        assert_eq!(translation_of(cx, &model, ids[1]).as_deref(), Some("dos"));
    }

    // -----------------------------------------------------------------
    // OcrRun: stale streamed items rejected; cancelled producers exit.
    // -----------------------------------------------------------------

    fn ocr_unit(text: &str) -> OcrRunItem {
        OcrRunItem::Canvas(OcrUnit {
            index: 0,
            width: 100,
            margin_top: 0,
            lines: vec![OcrLineData::new(
                text,
                0.9,
                [[10.0, 10.0], [60.0, 10.0], [60.0, 30.0], [10.0, 30.0]],
            )],
        })
    }

    /// A producer that parks on the gate, then tries one late
    /// send (which must fail once its consumer was cancelled)
    /// and signals completion on drop.
    fn gated_ocr_producer(
        gate: Arc<Mutex<mpsc::Receiver<()>>>,
        done_tx: mpsc::Sender<()>,
    ) -> impl FnOnce(BridgeSender<OcrRunItem>, Arc<AtomicBool>) + Send + 'static {
        move |tx, _flag| {
            let done = DoneOnDrop(done_tx);
            let _ = gate.lock().expect("ocr gate poisoned").recv();
            let _ = tx.send(OcrRunItem::Failed {
                index: 0,
                message: "late result".to_string(),
            });
            drop(done);
        }
    }

    fn gated_channel() -> (Arc<Mutex<mpsc::Receiver<()>>>, mpsc::Sender<()>) {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        (Arc::new(Mutex::new(gate_rx)), gate_tx)
    }

    fn visible_texts(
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

    #[gpui_kit::test]
    fn ocr_stale_items_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let plan = OcrRunPlan::for_pages(&[OcrPageInput {
            image_id,
            path: "page1.png".to_string(),
            width: 100,
            height: 200,
        }]);
        assert_eq!(plan.total_runs(), 1);
        let run = cx.new(|_| OcrRun::new());

        let (gate1, release1) = gated_channel();
        let (done1_tx, done1_rx) = mpsc::channel::<()>();
        let first = run
            .update(cx, |run, cx| {
                run.start(
                    plan.clone(),
                    gated_ocr_producer(gate1, done1_tx),
                    model.clone(),
                    cx,
                )
            })
            .expect("first ocr run starts");
        assert_eq!(first, 1);

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            OcrRunStatus::Cancelled { run_id: 1 }
        );

        let (gate2, _release2) = gated_channel();
        let (done2_tx, done2_rx) = mpsc::channel::<()>();
        let second = run
            .update(cx, |run, cx| {
                run.start(plan, gated_ocr_producer(gate2, done2_tx), model.clone(), cx)
            })
            .expect("restart starts");
        assert_eq!(second, 2);

        // The cancelled run's item arriving after restart is
        // stale: rejected, nothing committed to the model.
        let stale = run.update(cx, |run, cx| {
            run.on_item(first, ocr_unit("stale copy"), &model, cx)
        });
        assert!(!stale, "cancelled run's item is stale after restart");
        assert_eq!(visible_texts(cx, &model, image_id), Vec::<String>::new());
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            OcrRunStatus::Running { run_id: 2, .. }
        ));

        // The current run's item commits and finalizes the run.
        let accepted = run.update(cx, |run, cx| {
            run.on_item(second, ocr_unit("current"), &model, cx)
        });
        assert!(accepted, "current run's item is accepted");
        assert_eq!(
            visible_texts(cx, &model, image_id),
            vec!["current".to_string()]
        );

        // Cancelling the finished state is a no-op status-wise,
        // but still sets the second producer's flag.
        run.update(cx, |run, cx| run.cancel(cx));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            OcrRunStatus::Completed { run_id: 2, .. }
        ));

        // Release both gated producers: each must observe its
        // closed channel / dropped consumer and exit. Blocking
        // on the done signals proves no producer thread leaks.
        let _ = _release2.send(());
        let _ = release1.send(());
        wait_done(&done1_rx, "first ocr producer");
        wait_done(&done2_rx, "second ocr producer");
    }

    // -----------------------------------------------------------------
    // SegmentRun: stale grids rejected; queued behind a blocker.
    // -----------------------------------------------------------------

    #[cfg(feature = "segment")]
    #[gpui_kit::test]
    fn segment_stale_grid_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            model.add_image("page1.png", 600.0, 600.0, cx)
        });
        let run = cx.new(|_| SegmentRun::new());
        let (dispatch, handle) = dispatch_pair();

        // A weight-4 job for another owner occupies the pool, so
        // both segment runs stay queued behind it: no segment
        // producer thread (and no engine build) ever spawns.
        let (blocker_guard, gate_tx, done_rx) = run.update(cx, |_run, cx| {
            submit_gated_blocker(cx, &dispatch, OwnerId(99))
        });

        let pages = vec![SegmentPageInput {
            path: "page1.png".to_string(),
            width: 600,
            height: 600,
            ocr_boxes: Vec::new(),
        }];
        let first = run
            .update(cx, |run, cx| {
                run.start(
                    pages.clone(),
                    &dispatch,
                    OwnerId(1),
                    settings_snapshot(true, false, false),
                    model.clone(),
                    cx,
                )
            })
            .expect("first segment run starts");
        assert_eq!(first, 1);
        assert!(run.update(cx, |run, _cx| run.is_running()));
        assert_eq!(handle.lock().queue.used_weight(), 4, "blocker only");

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Cancelled { run_id: 1 }
        );

        let second = run
            .update(cx, |run, cx| {
                run.start(
                    pages,
                    &dispatch,
                    OwnerId(1),
                    settings_snapshot(true, false, false),
                    model.clone(),
                    cx,
                )
            })
            .expect("restart starts");
        assert_eq!(second, 2);

        let pending_before = run.update(cx, |run, _cx| run.pending());
        assert!(pending_before >= 1, "run has grids pending");

        // The cancelled run's grid arriving after restart is
        // stale: rejected, pending untouched.
        let stale = run.update(cx, |run, cx| {
            run.apply_grid_result(first, Ok((0, Vec::new())), &model, cx)
        });
        assert!(!stale, "cancelled run's grid is stale after restart");
        assert_eq!(run.update(cx, |run, _cx| run.pending()), pending_before);
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Running { run_id: 2, .. }
        ));

        // The current run's grid is accepted (one pending unit).
        let accepted = run.update(cx, |run, cx| {
            run.apply_grid_result(second, Ok((0, Vec::new())), &model, cx)
        });
        assert!(accepted, "current run's grid is accepted");
        assert_eq!(run.update(cx, |run, _cx| run.pending()), pending_before - 1);

        // The single 600x600 page plans exactly one grid, so
        // the accepted apply completed run 2; a cancel after
        // completion is a status no-op.
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed {
                run_id: 2,
                removed: 0,
                failed: 0,
                total: 1
            }
        );
        run.update(cx, |run, cx| run.cancel(cx));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Completed { run_id: 2, .. }
        ));

        // Drop the blocker: queue weight frees synchronously
        // on guard drop, then the gated blocker producer
        // exits when released (no leaked thread).

        drop(blocker_guard);
        assert_eq!(handle.lock().queue.used_weight(), 0, "weight freed");
        let _ = gate_tx.send(());
        wait_done(&done_rx, "segment blocker producer");
    }

    #[cfg(not(feature = "segment"))]
    #[gpui_kit::test]
    fn segment_start_is_unavailable_without_the_feature(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            model.add_image("page1.png", 600.0, 600.0, cx)
        });
        let run = cx.new(|_| SegmentRun::new());
        let (dispatch, _handle) = dispatch_pair();
        let pages = vec![SegmentPageInput {
            path: "page1.png".to_string(),
            width: 600,
            height: 600,
            ocr_boxes: Vec::new(),
        }];
        // Feature off: start touches no status (legacy Task::none
        // path), and the availability matrix says unavailable.
        let started = run.update(cx, |run, cx| {
            run.start(
                pages,
                &dispatch,
                OwnerId(1),
                settings_snapshot(true, false, false),
                model.clone(),
                cx,
            )
        });
        assert_eq!(started, None);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Idle
        );
        assert_eq!(
            availability(FeatureSet::current(), Subsystem::Segment),
            Availability::Unavailable(Subsystem::Segment.unavailable_message())
        );
    }

    // -----------------------------------------------------------------
    // StyleRun: stale staged outcomes rejected while gated.
    // -----------------------------------------------------------------

    /// A classifier that parks on the gate before returning a
    /// default style. The done signal fires when the producer
    /// closure (and its classifier Arc) is dropped, i.e. after
    /// the producer loop has pushed its staged result and
    /// exited: observing it proves staged state is complete
    /// and the thread is gone, with no polling.
    fn gated_classifier(
        gate: Arc<Mutex<mpsc::Receiver<()>>>,
        done_tx: mpsc::Sender<()>,
    ) -> StyleClassifier {
        let done = DoneOnDrop(done_tx);
        Arc::new(move |_job| {
            let _ = &done.0;
            let _ = gate.lock().expect("style gate poisoned").recv();
            Ok(EntryStyle::default())
        })
    }

    #[gpui_kit::test]
    fn style_stale_outcome_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![entry("one")], cx)
            })
            .expect("entry appended");
        let entry_id = ids[0];
        let run = cx.new(|_| StyleRun::new());
        let (dispatch, _handle) = dispatch_pair();

        let (gate1, release1) = gated_channel();
        let (done1_tx, done1_rx) = mpsc::channel::<()>();
        let first = run
            .update(cx, |run, cx| {
                run.start_all(
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    gated_classifier(gate1, done1_tx),
                    &model,
                    cx,
                )
            })
            .expect("first style run starts");
        assert_eq!(first, 1);

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Cancelled { run_id: 1 }
        );

        let (gate2, release2) = gated_channel();
        let (done2_tx, done2_rx) = mpsc::channel::<()>();
        let second = run
            .update(cx, |run, cx| {
                run.start_all(
                    OwnerId(1),
                    &dispatch,
                    snapshot(),
                    gated_classifier(gate2, done2_tx),
                    &model,
                    cx,
                )
            })
            .expect("restart starts");
        assert_eq!(second, 2);

        // The cancelled run's staged outcome (its producer is
        // still gated) is stale while run 2 is current.
        let stale = run.update(cx, |run, cx| run.apply_staged(first, &model, cx));
        assert!(!stale, "cancelled run's outcome is stale after restart");
        assert!(run.update(cx, |run, _cx| run.is_running()));
        assert!(!run.update(cx, |run, _cx| run.is_done(image_id, entry_id)));

        // Release run 2's producer and block until its loop has
        // finished and staged its result, then apply: accepted.
        let _ = release2.send(());
        wait_done(&done2_rx, "second style producer");
        let accepted = run.update(cx, |run, cx| run.apply_staged(second, &model, cx));
        assert!(accepted, "current run's outcome is accepted");
        assert!(run.update(cx, |run, _cx| run.is_done(image_id, entry_id)));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            StyleRunStatus::Completed { run_id: 2, .. }
        ));

        // Release run 1's producer: it classifies into its
        // orphaned inbox, its outcome send fails against the
        // cancelled dispatch job, and the thread exits.
        let _ = release1.send(());
        wait_done(&done1_rx, "first style producer");
    }

    // -----------------------------------------------------------------
    // InpaintRun: stale job outcomes rejected after restart.
    // -----------------------------------------------------------------

    fn manual_jobs(image_id: ImageId) -> Vec<ManualSelectionJob> {
        vec![ManualSelectionJob {
            index: 0,
            image_id,
            path: "page0.png".to_string(),
            rect: [10.0, 10.0, 20.0, 20.0],
            quads: Vec::new(),
        }]
    }

    #[gpui_kit::test]
    fn inpaint_stale_outcome_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page0.png", 200.0, 100.0, cx)
        });
        let cache = cx.new(|_| PageCache::new());
        let run = {
            let model = model.clone();
            let cache = cache.clone();
            cx.new(move |_| InpaintRun::new(model, cache, OwnerId(7)))
        };
        let (dispatch, handle) = dispatch_pair();

        // Weight-4 blocker for another owner: the Lama manual
        // phase (also weight 4) stays queued behind it in both
        // runs, so no inpaint producer thread ever spawns.
        // Fresh dispatch queue ids are sequential: blocker=1,
        // first phase=2, second phase=3.
        let (blocker_guard, gate_tx, done_rx) = run.update(cx, |_run, cx| {
            submit_gated_blocker(cx, &dispatch, OwnerId(99))
        });

        let first = run
            .update(cx, |run, cx| {
                run.start_manual(
                    manual_jobs(image_id),
                    InpaintBackend::Lama,
                    &dispatch,
                    &snapshot(),
                    cx,
                )
            })
            .expect("first inpaint run starts");
        assert_eq!(first, 1);
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Running {
                run_id: 1,
                kind: InpaintRunKind::Manual,
                ..
            }
        ));
        assert_eq!(handle.lock().queue.used_weight(), 4, "blocker only");

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Cancelled { run_id: 1 }
        );

        let second = run
            .update(cx, |run, cx| {
                run.start_manual(
                    manual_jobs(image_id),
                    InpaintBackend::Lama,
                    &dispatch,
                    &snapshot(),
                    cx,
                )
            })
            .expect("restart starts");
        assert_eq!(second, 2);

        // The first run's phase outcome (job 2) arriving after
        // restart is stale: dropped untouched, run 2 still
        // Running with nothing applied.
        let stale_outcome = EngineOutcome::UnitFinished {
            job_id: 2,
            owner: OwnerId(7),
            kind: JobKind::Inpaint(InpaintBackend::Lama),
        };
        run.update(cx, |run, cx| run.on_outcome(stale_outcome, cx));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Running {
                run_id: 2,
                kind: InpaintRunKind::Manual,
                ..
            }
        ));
        assert_eq!(run.update(cx, |run, _cx| run.applied()), 0);
        assert_eq!(run.update(cx, |run, _cx| run.failed()), 0);

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Cancelled { run_id: 2 }
        );
        drop(blocker_guard);
        assert_eq!(handle.lock().queue.used_weight(), 0, "weight freed");
        let _ = gate_tx.send(());
        wait_done(&done_rx, "inpaint blocker producer");
    }

    // -----------------------------------------------------------------
    // ExportRun: stale page results rejected after restart.
    // -----------------------------------------------------------------

    #[gpui_kit::test]
    fn export_stale_page_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-staleness-export-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let page_path = dir.join("page.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]))
            .save(&page_path)
            .expect("page png");

        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image0 = model.update(cx, |model, cx| {
            model.add_image(page_path.to_string_lossy().into_owned(), 8.0, 8.0, cx)
        });
        let _image1 = model.update(cx, |model, cx| {
            model.add_image(page_path.to_string_lossy().into_owned(), 8.0, 8.0, cx)
        });
        let cache = PageCache::new();
        let folder1 = dir.join("out1");
        let folder2 = dir.join("out2");
        let run = cx.new(|_| ExportRun::new());

        // Real producer threads rasterize the tiny pages; the
        // consumer tasks stay parked (never polled), so every
        // assertion below is driven synchronously through the
        // record seams and is independent of producer timing.
        let plan1 = model
            .update(cx, |model, _cx| {
                build_export_plan(model.project(), &cache, &folder1)
            })
            .expect("first plan builds");
        let first = run
            .update(cx, |run, cx| run.start(plan1, cx))
            .expect("first export starts");
        assert_eq!(first, 1);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Running {
                run_id: 1,
                total: 2,
                done: 0,
                failed: 0
            }
        );

        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Cancelled { run_id: 1 }
        );

        let plan2 = model
            .update(cx, |model, _cx| {
                build_export_plan(model.project(), &cache, &folder2)
            })
            .expect("second plan builds");
        let second = run
            .update(cx, |run, cx| run.start(plan2, cx))
            .expect("restart starts");
        assert_eq!(second, 2);

        let stale_page = ExportPageResult {
            run_id: first,
            idx: 0,
            image_id: image0,
            result: Ok(folder1.join("page_export.png")),
        };
        let stale = run.update(cx, |run, cx| run.record_page_result(stale_page, cx));
        assert!(!stale, "cancelled run's page is stale after restart");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Running {
                run_id: 2,
                total: 2,
                done: 0,
                failed: 0
            }
        );

        let current_page = ExportPageResult {
            run_id: second,
            idx: 0,
            image_id: image0,
            result: Ok(folder2.join("page_export.png")),
        };
        let accepted = run.update(cx, |run, cx| run.record_page_result(current_page, cx));
        assert!(accepted, "current run's page is accepted");

        // Stream-end for the old run is stale; for the current
        // run it finalizes (the unlanded page counts as failed).
        assert!(
            !run.update(cx, |run, cx| run.finish_stream(first, cx)),
            "old run's stream-end is stale"
        );
        assert!(run.update(cx, |run, cx| run.finish_stream(second, cx)));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            ExportRunStatus::Completed {
                run_id: 2,
                saved: 1,
                total: 2,
                failed: 1
            }
        );
    }

    // -----------------------------------------------------------------
    // Export producer loop: the cancel flag stops it before any page.
    // -----------------------------------------------------------------

    #[test]
    fn export_streaming_cancel_flag_stops_the_loop_before_any_page() {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-staleness-streaming-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let out0 = dir.join("a_export.png");
        let out1 = dir.join("b_export.png");
        let job = |idx: usize, out_path: std::path::PathBuf| ExportPageJob {
            idx,
            image_id: ImageId(0),
            out_path,
            ext: "png".to_string(),
            base: image::RgbaImage::new(1, 1),
            // Per-page decode failure: each page errors without
            // rasterizing or touching the filesystem.
            base_error: Some("decode boom".to_string()),
            inpaint: Vec::new(),
        };
        let snapshot = ExportSnapshot::build(&Project::new());
        let mut rasterizer = ExportRasterizer::new();

        // Pre-cancelled: the loop breaks at the first page
        // boundary, emits nothing, creates no files.
        let mut seen: Vec<(u64, usize)> = Vec::new();
        export_pages_streaming(
            vec![job(0, out0.clone()), job(1, out1.clone())],
            &snapshot,
            7,
            &AtomicBool::new(true),
            &mut rasterizer,
            |item| {
                seen.push((item.run_id, item.idx));
                true
            },
        );
        assert!(seen.is_empty(), "cancelled loop emits nothing: {seen:?}");
        assert!(
            !out0.exists() && !out1.exists(),
            "cancelled loop writes nothing"
        );

        // Uncancelled: every page emits exactly one result, in
        // order, still without touching the filesystem.
        export_pages_streaming(
            vec![job(0, out0.clone()), job(1, out1.clone())],
            &snapshot,
            7,
            &AtomicBool::new(false),
            &mut rasterizer,
            |item| {
                assert!(matches!(item.result, Err(_)), "base_error stays per-page");
                seen.push((item.run_id, item.idx));
                true
            },
        );
        assert_eq!(seen, vec![(7, 0), (7, 1)]);
        assert!(!out0.exists() && !out1.exists());
    }

    // -----------------------------------------------------------------
    // PipelineRun: a cancelled pipeline's stage results are stale
    // in the restarted pipeline; the current stage still advances.
    // -----------------------------------------------------------------

    fn gated_pipeline_ocr(
        gate: Arc<Mutex<mpsc::Receiver<()>>>,
        done_tx: mpsc::Sender<()>,
    ) -> PipelineOcrProducer {
        let done = DoneOnDrop(done_tx);
        Arc::new(move |_job, _snap, _plan, _tx, _cancel| {
            let _ = &done.0;
            let _ = gate.lock().expect("pipeline gate poisoned").recv();
        })
    }

    #[gpui_kit::test]
    fn pipeline_stale_stage_rejected_after_cancel_and_restart(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 120.0, 160.0, cx)
        });
        let cache = cx.new(|_| PageCache::new());
        let ocr_run = cx.new(|_| OcrRun::new());
        let segment_run = cx.new(|_| SegmentRun::new());
        let style_run = cx.new(|_| StyleRun::new());
        let owner = OwnerId(4242);
        let inpaint_run = {
            let model = model.clone();
            let cache = cache.clone();
            cx.new(move |_| InpaintRun::new(model, cache, owner))
        };
        let export_run = cx.new(|_| ExportRun::new());
        let pipeline = {
            let model = model.clone();
            let cache = cache.clone();
            let ocr_run = ocr_run.clone();
            let segment_run = segment_run.clone();
            let style_run = style_run.clone();
            let inpaint_run = inpaint_run.clone();
            let export_run = export_run.clone();
            cx.new(move |cx| {
                PipelineRun::new(
                    model,
                    cache,
                    ocr_run,
                    segment_run,
                    style_run,
                    inpaint_run,
                    export_run,
                    owner,
                    cx,
                )
            })
        };
        let (dispatch, _handle) = dispatch_pair();
        // OCR-only chain: every later stage disabled, no export
        // folder, so a finished OCR stage completes the chain.
        let snapshot = settings_snapshot(false, false, false);

        let (gate1, release1) = gated_channel();
        let (done1_tx, done1_rx) = mpsc::channel::<()>();
        let producers1 = PipelineProducers::new(Some(gated_pipeline_ocr(gate1, done1_tx)), None);
        let first_pipeline = pipeline
            .update(cx, |pipeline, cx| {
                pipeline.start_pipeline(&dispatch, &snapshot, producers1, None, cx)
            })
            .expect("first pipeline starts");
        assert_eq!(first_pipeline, 1);
        let first_ocr = ocr_run.read_with(cx, |run, _cx| run.run_id());
        assert_eq!(first_ocr, 1);
        assert!(matches!(
            pipeline.read_with(cx, |p, _cx| p.status().clone()),
            PipelineStatus::Running {
                pipeline_id: 1,
                stage: PipelineStage::Ocr
            }
        ));

        pipeline.update(cx, |pipeline, cx| pipeline.cancel_all(cx));
        assert_eq!(
            pipeline.read_with(cx, |p, _cx| p.status().clone()),
            PipelineStatus::Cancelled { pipeline_id: 1 }
        );
        assert_eq!(
            ocr_run.read_with(cx, |run, _cx| run.status().clone()),
            OcrRunStatus::Cancelled { run_id: 1 }
        );

        let (gate2, release2) = gated_channel();
        let (done2_tx, done2_rx) = mpsc::channel::<()>();
        let producers2 = PipelineProducers::new(Some(gated_pipeline_ocr(gate2, done2_tx)), None);
        let second_pipeline = pipeline
            .update(cx, |pipeline, cx| {
                pipeline.start_pipeline(&dispatch, &snapshot, producers2, None, cx)
            })
            .expect("restart starts");
        assert_eq!(second_pipeline, 2);
        let second_ocr = ocr_run.read_with(cx, |run, _cx| run.run_id());
        assert_eq!(second_ocr, 2);

        let unit = || {
            OcrRunItem::Canvas(OcrUnit {
                index: 0,
                width: 120,
                margin_top: 0,
                lines: vec![OcrLineData::new(
                    "fake line",
                    0.9,
                    [[20.0, 20.0], [90.0, 20.0], [90.0, 60.0], [20.0, 60.0]],
                )],
            })
        };

        // The cancelled pipeline's OCR item arriving in the
        // restarted pipeline is stale at the OCR entity, so the
        // pipeline does not advance and no entry lands.
        let stale = ocr_run.update(cx, |run, cx| run.on_item(first_ocr, unit(), &model, cx));
        assert!(!stale, "cancelled pipeline's ocr item is stale");
        assert!(matches!(
            pipeline.read_with(cx, |p, _cx| p.status().clone()),
            PipelineStatus::Running {
                pipeline_id: 2,
                stage: PipelineStage::Ocr
            }
        ));
        assert_eq!(
            segment_run.read_with(cx, |run, _cx| run.status().clone()),
            SegmentRunStatus::Idle
        );
        assert_eq!(visible_texts(cx, &model, image_id), Vec::<String>::new());

        // The current pipeline's OCR item lands and the
        // OCR-only chain completes.
        let accepted = ocr_run.update(cx, |run, cx| run.on_item(second_ocr, unit(), &model, cx));
        assert!(accepted, "current pipeline's ocr item is accepted");
        assert_eq!(
            pipeline.read_with(cx, |p, _cx| p.status().clone()),
            PipelineStatus::Completed { pipeline_id: 2 }
        );
        assert_eq!(visible_texts(cx, &model, image_id).len(), 1);

        // Both gated OCR producers exit on release: no leaked
        // threads from either pipeline start.
        let _ = release1.send(());
        let _ = release2.send(());
        wait_done(&done1_rx, "first pipeline ocr producer");
        wait_done(&done2_rx, "second pipeline ocr producer");
    }
}
