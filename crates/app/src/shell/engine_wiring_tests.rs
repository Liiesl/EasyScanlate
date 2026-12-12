//! Shell-level end-to-end engine wiring test (#250).
//!
//! The P6 run-entity suites proved each entity with fakes; this
//! test proves the production path the issue reported broken:
//! boot the real AppShell (its services are built normally),
//! open a project into a document tab, dispatch the real
//! StartOcr action, let an injected OCR producer stream one
//! page, assert the committed entries, then run a real raster
//! export through the editor and assert the file on disk.
//!
//! The producer is injected through the same EngineWiring seam
//! the shell uses, replacing only the stage closures: dispatch,
//! submit-time settings snapshot, owner registration, pipeline
//! chaining, model commit, status line and export are the
//! production code paths. Verification stays CI-only.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use easyscanlate_model::Project;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::TestAppContext;

use crate::bootstrap::init_app;
use crate::features::project::engine_wiring::EngineWiring;
use crate::features::project::pipeline::{PipelineOcrProducer, PipelineProducers};
use crate::features::project::runs::ocr::{OcrLineData, OcrRunItem, OcrUnit};
use crate::preflight::PreflightOutcome;
use crate::services::engine_dispatch::EngineDispatch;
use crate::shell::services::EngineHandle;

use super::AppShell;

fn startup() -> PreflightOutcome {
    PreflightOutcome {
        initial_mmtl_path: None,
        ipc_listener: None,
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "easyscanlate-shell-wiring-{}-{tag}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// A real one-page .mmtl: a 120x160 PNG on disk plus the
/// project.xml archive save_mmtl writes. The loader extracts the
/// image into its own temp dir, which the model keeps alive.
fn project_fixture(dir: &Path) -> PathBuf {
    let page = dir.join("page.png");
    let mut img = image::RgbaImage::from_pixel(120, 160, image::Rgba([255, 255, 255, 255]));
    for y in 20..60u32 {
        for x in 20..90u32 {
            img.put_pixel(x, y, image::Rgba([30, 30, 30, 255]));
        }
    }
    img.save(&page).expect("page png");
    let mut project = Project::new();
    project.add_image(page.to_string_lossy().into_owned(), 120.0, 160.0);
    let mmtl = dir.join("wiring.mmtl");
    easyscanlate_mmtl::save_mmtl(&project, &[], &mmtl).expect("save mmtl fixture");
    mmtl
}

/// One OCR canvas unit for the single 120x160 page.
fn ocr_unit() -> OcrRunItem {
    OcrRunItem::Canvas(OcrUnit {
        index: 0,
        width: 120,
        margin_top: 0,
        lines: vec![OcrLineData::new(
            "wired line",
            0.9,
            [[20.0, 20.0], [90.0, 20.0], [90.0, 60.0], [20.0, 60.0]],
        )],
    })
}

/// Native PNG extension check without a glob dependency.
fn has_png(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext == std::ffi::OsStr::new("png"))
        {
            return Some(path);
        }
    }
    None
}

#[gpui_kit::test]
fn shell_open_start_ocr_export_runs_the_real_engine_path(cx: &mut TestAppContext) {
    cx.update(init_app);
    let dir = temp_dir("end-to-end");
    let fixture = project_fixture(&dir);
    let out_dir = dir.join("out");

    let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
    cx.update(|window, cx| window.render_frame(cx));

    // Boot shell -> open project: the document tab adopts the
    // boot editor, and the shell installs its engine handoff.
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_document_path(window, fixture.clone(), cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
        1,
        "one document tab opened"
    );
    let model = shell.read_with(cx, |shell, _cx| {
        shell
            .document_tab_model(0)
            .expect("tab model")
            .clone()
    });
    model.read_with(cx, |model, _cx| {
        assert_eq!(model.project().image_count(), 1, "fixture image loaded");
    });
    let editor = shell.read_with(cx, |shell, _cx| shell.active_project_editor().clone());
    assert!(
        editor.read_with(cx, |editor, _cx| editor.has_engine_wiring()),
        "the shell installed the engine handoff on the editor"
    );

    // Replace only the stage producers with a deterministic OCR
    // pump: the dispatch/snapshot/pipeline plumbing stays real.
    // Auto stages are off so the chain ends after OCR; export is
    // started explicitly below.
    let settings = shell.read_with(cx, |shell, _cx| shell.services().settings().clone());
    // In-memory replace, not update: the test must not write the
    // user's persisted settings file. Snapshots still see it.
    cx.update(|_window, cx| {
        let mut next = settings.read(cx).settings().clone();
        next.auto_sfx_filter = false;
        next.auto_style_detect = false;
        next.auto_inpaint = false;
        settings.update(cx, |state, cx| state.replace(next, cx));
    });
    let dispatch = EngineDispatch::new(EngineHandle::new());
    let (sent_tx, sent_rx) = mpsc::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let release = Arc::new(AtomicBool::new(false));
    let release_in_producer = release.clone();
    let producer: PipelineOcrProducer = Arc::new(move |_job, _snap, _plan, tx, cancel| {
        let _ = tx.send(ocr_unit());
        let _ = sent_tx.send(());
        // Park until the test releases us or the run cancels:
        // the run stays busy while the producer owns the stream.
        while !release_in_producer.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
        let _ = done_tx.send(());
    });
    let wiring = EngineWiring::with_producers(
        dispatch,
        settings,
        PipelineProducers::new(Some(producer), None),
    );
    editor.update(cx, |editor, _cx| editor.set_engine_wiring(Some(wiring)));

    // Start OCR through the editor method the actions bar
    // button calls (the Run menu's StartOcr Action delegates to
    // the same method). The shell gate may not have the editor
    // mounted in this test window, so dispatching the Action
    // through a focus handle would depend on the render frame
    // rather than on the wiring under test.
    editor.update(cx, |editor, cx| editor.start_ocr(cx));
    assert!(
        editor.read_with(cx, |editor, cx| editor.pipeline_running(cx)),
        "Start OCR started the pipeline"
    );
    assert!(
        editor.read_with(cx, |editor, cx| editor.ocr_running(cx)),
        "the OCR run owns the busy state"
    );

    sent_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the producer ran on its dispatch thread");
    release.store(true, Ordering::SeqCst);
    done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the producer returned");
    // Let the producer thread drop its channel senders before the
    // first executor poll (the #148 deterministic pattern: no
    // parked-then-woken cross-thread task while it is still live).
    std::thread::sleep(Duration::from_millis(250));
    cx.run_until_parked();

    // Committed entries from the streamed unit.
    let texts: Vec<String> = model.read_with(cx, |model, _cx| {
        model
            .project()
            .visible_entries()
            .map(|entry| entry.text.clone())
            .collect()
    });
    assert_eq!(texts, vec!["wired line".to_string()]);
    assert!(
        !editor.read_with(cx, |editor, cx| editor.pipeline_running(cx)),
        "the OCR-only chain completed"
    );
    assert!(
        editor.read_with(cx, |editor, cx| editor.pipeline_progress(cx)).is_none(),
        "progress clears once the chain ends"
    );

    // Export through the editor-owned run: plan building is the
    // #153 foreground seam, rasterization streams off-thread.
    let started = editor.update(cx, |editor, cx| editor.start_export(out_dir.clone(), cx));
    assert_eq!(started, Some(1), "first export run starts");
    assert!(
        editor.read_with(cx, |editor, cx| editor.export_running(cx)),
        "export busy state is visible"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut output = None;
    while Instant::now() < deadline {
        if let Some(path) = has_png(&out_dir) {
            output = Some(path);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = output.expect("the export wrote its raster file");
    std::thread::sleep(Duration::from_millis(250));
    cx.run_until_parked();
    assert!(
        !editor.read_with(cx, |editor, cx| editor.export_running(cx)),
        "the export run finished"
    );
    assert!(output.is_file(), "export file stays on disk");
    let status = model.read_with(cx, |model, _cx| model.status().clone());
    assert!(
        status.starts_with("Saved 1 image(s) to "),
        "the status line reports the saved export, got: {status}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
