//! Skeleton smoke tests for the GPUI binary (issue #94, plan
//! section 15: application smoke tests for complete workflows).
//!
//! These are black-box integration tests: they run the built
//! `easyscanlate-gpui` binary through its pre-window fast paths
//! (CLI flags, headless JSON) and never open a window, so they
//! pass in the headless CI jobs. The fake-tab proof ("the smoke
//! test opens the fake tab") lives at the lower layers the guide
//! prescribes: the `ProjectModel` event-path context test in
//! `features::project::fake` and the `VisualTestContext` shell
//! test in `shell::test_ui`, both compiled into the binary's
//! test harness and run by the same CI test job - including
//! under `--features test-ui`, where the shell also hosts the
//! fake tab by default at boot.
//!
//! Dev commands (verification itself stays CI-only per the
//! issue; never run these during agent verification):
//!
//! ```text
//! cargo test -p easyscanlate-gpui --features test-ui
//! cargo run -p easyscanlate-gpui --features test-ui
//! ```
//!
//! The `test-ui` feature is empty: it links no
//! OCR/inpaint/styling/translation/engine crates (the GPUI
//! package already depends on the engine pool handle with
//! default features off), so a dependency audit of the
//! `test-ui` build contains no engine crates by construction.

use std::process::{Command, Output};

/// Run the GPUI binary under test with `args`, capturing output.
/// The binary path comes from Cargo (`CARGO_BIN_EXE_<name>` for
/// the package's `[[bin]]` target).
fn run_binary(args: &[&str]) -> Output {
    let exe = env!("CARGO_BIN_EXE_easyscanlate-gpui");
    Command::new(exe)
        .args(args)
        .output()
        .expect("GPUI binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Second-binary smoke: this package builds the GPUI binary
/// alongside the legacy Iced binary (root package, kept
/// buildable until Phase 8). Prove the GPUI binary exists as a
/// real, non-empty executable artifact.
#[test]
fn second_binary_is_built() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_easyscanlate-gpui"));
    assert!(exe.is_file(), "GPUI binary exists at {exe:?}");
    let len = std::fs::metadata(exe).expect("binary metadata").len();
    assert!(len > 0, "GPUI binary is non-empty");
}

/// CLI fast path: `--help` exits 0 before any window and
/// documents the flags the smoke surface relies on.
#[test]
fn help_exits_zero_and_documents_flags() {
    let output = run_binary(&["--help"]);
    assert!(output.status.success(), "--help exits zero: {output:?}");
    let text = stdout(&output);
    assert!(text.contains("Usage:"), "help shows usage:\n{text}");
    assert!(text.contains("--headless"), "help documents --headless:\n{text}");
    assert!(text.contains("--version"), "help documents --version:\n{text}");
}

/// CLI fast path: `--version` exits 0 with the package version
/// line (also true for a `--features test-ui` build, whose
/// binary takes the same preflight path).
#[test]
fn version_exits_zero() {
    let output = run_binary(&["--version"]);
    assert!(output.status.success(), "--version exits zero: {output:?}");
    let text = stdout(&output);
    assert!(
        text.trim().starts_with("easyscanlate "),
        "version line names the binary: {text:?}"
    );
}

/// Headless smoke: a missing input reports the stable JSON
/// failure schema on stdout and exits nonzero, without a
/// window, single-instance handshake, or engine work.
#[test]
fn headless_missing_input_reports_json_failure() {
    let output = run_binary(&[
        "--headless",
        "--no-single-instance",
        "--input",
        "definitely-missing-test-uismoke.mmtl",
    ]);
    assert!(
        !output.status.success(),
        "missing headless input exits nonzero"
    );
    let text = stdout(&output);
    assert!(text.contains("\"ok\":false"), "JSON failure flag: {text}");
    assert!(text.contains("\"exists\":false"), "JSON exists flag: {text}");
    assert!(
        text.contains("\"input\":\"definitely-missing-test-uismoke.mmtl\""),
        "JSON echoes the input: {text}"
    );
}