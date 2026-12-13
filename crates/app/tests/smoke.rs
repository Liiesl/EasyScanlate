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

use std::path::PathBuf;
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
    assert!(
        text.contains("--headless"),
        "help documents --headless:\n{text}"
    );
    assert!(
        text.contains("--version"),
        "help documents --version:\n{text}"
    );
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
    assert!(
        text.contains("\"exists\":false"),
        "JSON exists flag: {text}"
    );
    assert!(
        text.contains("\"input\":\"definitely-missing-test-uismoke.mmtl\""),
        "JSON echoes the input: {text}"
    );
}

// ---------------------------------------------------------------------------
// P7-06 (#161) CLI / headless parity matrix (black-box).
//
// Pins the legacy Iced binary's documented CLI surface against the
// GPUI binary, end to end through the real executable. The unit-level
// half of the matrix (flag_value / parse_initial_mmtl / JSON byte
// stability / assoc constants) lives in preflight.rs tests; this file
// is the smoke-test home for process-level behaviour (exit codes,
// stdout/stderr, flag precedence) per the #94 design, which is why
// these tests append here rather than in the owned preflight.rs.
// ---------------------------------------------------------------------------

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Minimal JSON string escaping for building expected headless
/// output around temp paths (avoids a serde dev-dependency here).
fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

/// Write a minimal ZIP archive (stored entries, no compression) —
/// enough for easyscanlate_mmtl load_mmtl to open in headless
/// mode. Std-only on purpose: this test crate has no zip dependency.
fn zip_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in entries {
        let crc = crc32(data);
        let offset = out.len() as u32;
        // Local file header.
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // mod date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // Central directory entry.
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0x21u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    // End of central directory.
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

/// A valid one-image .mmtl fixture (project.xml + dummy image
/// bytes; load_mmtl only checks the image entry exists). The XML
/// shape mirrors the legacy-compat fixture in the mmtl crate tests.
fn fixture_mmtl(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "easyscanlate-smoke-{}-{tag}.mmtl",
        std::process::id()
    ));
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><project version=\"1\">\
        <images next_image_id=\"1\">\
        <image id=\"0\" path=\"images/0_a.png\" width=\"100\" height=\"100\"/></images>\
        <ocr next_id=\"0\"></ocr>\
        <profiles selected=\"0\" next_id=\"1\"><profile id=\"0\" name=\"Default\"/></profiles>\
        <styles></styles><view_quads></view_quads>\
        <extras><notes></notes><inpaint_patches></inpaint_patches><shapes></shapes></extras>\
        </project>";
    let bytes = zip_stored(&[
        ("project.xml", xml.as_bytes()),
        ("images/0_a.png", b"fake png bytes".as_slice()),
    ]);
    std::fs::write(&path, bytes).expect("write .mmtl fixture");
    path
}

fn corrupt_mmtl(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "easyscanlate-smoke-{}-{tag}.mmtl",
        std::process::id()
    ));
    std::fs::write(&path, b"not a zip archive").expect("write corrupt fixture");
    path
}

/// #161 matrix: the short aliases -h / -V behave exactly like
/// --help / --version (legacy has("-h") / has("-V") checks).
#[test]
fn help_and_version_short_aliases() {
    let output = run_binary(&["-h"]);
    assert!(output.status.success(), "-h exits zero: {output:?}");
    assert!(stdout(&output).contains("Usage:"), "-h shows usage");
    let output = run_binary(&["-V"]);
    assert!(output.status.success(), "-V exits zero: {output:?}");
    let text = stdout(&output);
    assert!(
        text.trim().starts_with("easyscanlate "),
        "-V version line: {text:?}"
    );
}

/// #161 matrix: legacy flag precedence, first match wins regardless
/// of argument order — help beats version and headless, version
/// beats register. (Order in legacy main / GPUI preflight run().)
#[test]
fn flag_precedence_help_beats_version_and_headless() {
    let output = run_binary(&["--version", "--help"]);
    assert!(output.status.success(), "--help exits zero: {output:?}");
    let text = stdout(&output);
    assert!(
        text.starts_with("EasyScanlate —"),
        "help wins over version: {text:?}"
    );
    let output = run_binary(&["--headless", "--help", "--input", "missing.mmtl"]);
    assert!(output.status.success(), "help exits zero: {output:?}");
    let text = stdout(&output);
    assert!(
        text.starts_with("EasyScanlate —"),
        "help wins over headless: {text:?}"
    );
    let output = run_binary(&["--version", "--register"]);
    assert!(output.status.success(), "--version exits zero: {output:?}");
    let text = stdout(&output);
    assert!(
        text.trim().starts_with("easyscanlate "),
        "version wins over register: {text:?}"
    );
}

/// #161 matrix: --check-assoc runs before --headless and prints
/// exactly "registered" or "not-registered", exiting zero.
#[test]
fn check_assoc_output_precedes_headless() {
    let output = run_binary(&[
        "--check-assoc",
        "--headless",
        "--input",
        "definitely-missing-test-uismoke.mmtl",
    ]);
    assert!(
        output.status.success(),
        "--check-assoc exits zero: {output:?}"
    );
    let text = stdout(&output);
    let trimmed = text.trim();
    assert!(
        trimmed == "registered" || trimmed == "not-registered",
        "check-assoc prints the assoc verdict, not headless JSON: {text:?}"
    );
}

/// #161 matrix: without Windows file-assoc support (Linux/macOS CI),
/// --register / --unregister fail loudly with exit 1 and the
/// legacy "Register failed:" / "Unregister failed:" stderr prefix,
/// exactly like the legacy stub. On Windows they would touch the
/// real HKCU keys, so this stub-only assertion is cfg-gated off.
#[cfg(not(windows))]
#[test]
fn register_unregister_fail_on_stub_platforms() {
    let output = run_binary(&["--register"]);
    assert!(
        !output.status.success(),
        "--register stub exits nonzero: {output:?}"
    );
    let err = stderr_of(&output);
    assert!(
        err.contains("Register failed:"),
        "register failure is reported: {err:?}"
    );
    let output = run_binary(&["--unregister"]);
    assert!(
        !output.status.success(),
        "--unregister stub exits nonzero: {output:?}"
    );
    let err = stderr_of(&output);
    assert!(
        err.contains("Unregister failed:"),
        "unregister failure is reported: {err:?}"
    );
}

/// #161 headless JSON fixture test: a valid .mmtl probes ok with
/// the byte-stable success schema on stdout and exit 0.
#[test]
fn headless_fixture_success_exact_json() {
    let path = fixture_mmtl("success");
    let path_str = path.display().to_string();
    let output = run_binary(&[
        "--headless",
        "--no-single-instance",
        "--input",
        path_str.as_str(),
        "--output",
        "out/",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "headless fixture exits zero: {output:?}"
    );
    let text = stdout(&output);
    let expected = format!(
        "{{\"ok\":true,\"input\":\"{}\",\"exists\":true,\"image_count\":1,\"output\":\"out/\",\"format\":\"json\",\"version\":\"{}\"}}",
        json_escape(&path_str),
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(text.trim_end(), expected);
    let _ = std::fs::remove_file(&path);
}

/// #161 matrix: headless input also accepts a bare .mmtl PATH and
/// the --input=<PATH> equals form; --format is echoed verbatim
/// (legacy behaviour, no validation).
#[test]
fn headless_fixture_bare_path_and_equals_forms() {
    let path = fixture_mmtl("forms");
    let path_str = path.display().to_string();
    let output = run_binary(&["--headless", path_str.as_str()]);
    assert!(output.status.success(), "bare path exits zero: {output:?}");
    let text = stdout(&output);
    assert!(text.contains("\"ok\":true"), "bare path ok: {text}");
    assert!(
        text.contains(&format!("\"input\":\"{}\"", json_escape(&path_str))),
        "bare path echoed: {text}"
    );
    assert!(
        text.contains("\"image_count\":1"),
        "fixture has 1 image: {text}"
    );
    let input_arg = format!("--input={path_str}");
    let output = run_binary(&["--headless", input_arg.as_str(), "--format=xml"]);
    assert!(
        output.status.success(),
        "equals forms exit zero: {output:?}"
    );
    let text = stdout(&output);
    assert!(text.contains("\"ok\":true"), "equals form ok: {text}");
    assert!(
        text.contains("\"format\":\"xml\""),
        "format echoed verbatim: {text}"
    );
    let _ = std::fs::remove_file(&path);
}

/// #161 matrix: an existing but unloadable .mmtl prints the
/// byte-stable load-failure schema {ok,input,error} (no
/// exists/output/format/version keys), logs to stderr, exits 1.
#[test]
fn headless_corrupt_fixture_error_schema() {
    let path = corrupt_mmtl("corrupt");
    let path_str = path.display().to_string();
    let output = run_binary(&["--headless", "--input", path_str.as_str()]);
    assert!(
        !output.status.success(),
        "corrupt headless input exits nonzero"
    );
    let text = stdout(&output);
    assert!(
        text.starts_with("{\"ok\":false,\"input\":\""),
        "error schema prefix: {text}"
    );
    assert!(text.contains(",\"error\":\""), "error schema field: {text}");
    assert!(
        !text.contains("\"exists\""),
        "error schema has no exists key: {text}"
    );
    let err = stderr_of(&output);
    assert!(
        err.contains("headless load failed:"),
        "load failure logged on stderr: {err:?}"
    );
    let _ = std::fs::remove_file(&path);
}

/// #161 matrix: no input at all (or --input with no value) probes
/// as {ok:false,input:"",exists:false,image_count:null} exit 1,
/// and --format is echoed even on failure.
#[test]
fn headless_no_input_and_missing_value() {
    let output = run_binary(&["--headless"]);
    assert!(!output.status.success(), "no-input headless exits nonzero");
    let text = stdout(&output);
    assert!(
        text.contains("\"input\":\"\""),
        "empty input echoed: {text}"
    );
    assert!(text.contains("\"exists\":false"), "exists false: {text}");
    assert!(
        text.contains("\"image_count\":null"),
        "image_count null: {text}"
    );
    let output = run_binary(&["--headless", "--input"]);
    assert!(!output.status.success(), "valueless --input exits nonzero");
    let text = stdout(&output);
    assert!(
        text.contains("\"input\":\"\""),
        "valueless --input probes empty input: {text}"
    );
    let output = run_binary(&[
        "--headless",
        "--format",
        "xml",
        "--input",
        "definitely-missing-test-uismoke.mmtl",
    ]);
    assert!(!output.status.success(), "missing input exits nonzero");
    let text = stdout(&output);
    assert!(
        text.contains("\"format\":\"xml\""),
        "format echoed on failure: {text}"
    );
}
