//! Black-box half of the P6-08 matrix (issue #155): the
//! feature declarations the availability module maps, audited
//! at the manifest level, plus the feature-independent binary
//! fast paths. The entity-level staleness/cancellation tests
//! live in-crate in features::project::runs::staleness (this
//! package is binary-only, so integration tests cannot import
//! its modules; tests/smoke.rs uses the same split).
//!
//! Dependency-tree claim under audit: a `--features test-ui`
//! build of this package links no engine crates by
//! construction. The app's `test-ui` feature is empty, and the
//! engine-pool dependency pins `default-features = false` at
//! the workspace level, so no OCR/segment/styling/inpaint
//! engine crate enters the graph unless its forwarding
//! feature is enabled. The fake tab / fake engines still run
//! under that build (proven in-crate by the shell test_ui
//! and fake-tab tests run by the same CI job).

use std::path::PathBuf;
use std::process::{Command, Output};

fn manifest() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn workspace_manifest() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The generated `default = [...]` feature list body.
fn default_features(text: &str) -> String {
    let start = text
        .find("default = [")
        .expect("manifest declares a default feature list");
    let rest = &text[start..];
    let end = rest.find(']').expect("default list closes");
    rest[..end].to_string()
}

fn run_binary(args: &[&str]) -> Output {
    let exe = env!("CARGO_BIN_EXE_easyscanlate");
    Command::new(exe)
        .args(args)
        .output()
        .expect("GPUI binary runs")
}

#[test]
fn gpui_default_features_enable_every_switchable_subsystem() {
    let defaults = default_features(&manifest());
    for feature in [
        "\"file-assoc\"",
        "\"updates\"",
        "\"models\"",
        "\"segment\"",
        "\"inpaint\"",
        "\"ocr\"",
        "\"styling\"",
        "\"directml\"",
    ] {
        assert!(
            defaults.contains(feature),
            "GPUI default features must include {feature}: {defaults}"
        );
    }
}

#[test]
fn engine_features_forward_to_the_pool() {
    // The shell forwards each engine switch to the pool, and the project feature crate carries
    // the engine-gated code that consumes it.
    let text = manifest();
    for feature in ["ocr", "segment", "styling", "inpaint", "directml"] {
        let pool = format!("\"easyscanlate-engine-pool/{feature}\"");
        let project = format!("\"easyscanlate-project/{feature}\"");
        assert!(
            text.contains(&pool),
            "the shell still forwards {feature} to the engine pool"
        );
        assert!(
            text.contains(&project),
            "the project feature crate carries the {feature} engine code"
        );
    }
}

#[test]
fn test_ui_feature_is_empty_and_pool_defaults_are_off() {
    let text = manifest();
    assert!(
        text.contains("\ntest-ui = []"),
        "test-ui must stay empty (links no engine deps)"
    );
    let workspace = workspace_manifest();
    assert!(
        workspace.contains(
            "easyscanlate-engine-pool = { path = \"engine-pool\", default-features = false }"
        ),
        "workspace pins the pool handle to default-features = false"
    );
}

#[test]
fn translation_has_no_gpui_switch_and_directml_does() {
    // runs/availability.rs mapping: the GPUI binary links
    // translation unconditionally, and directml is a real
    // forwarded switch (default-on in crates/app).
    let text = manifest();
    assert!(
        !text.contains("\ntranslation ="),
        "GPUI app must not grow a translation feature silently"
    );
    assert!(
        text.contains("\ndirectml ="),
        "GPUI app declares the directml switch"
    );
    assert!(
        text.contains("\"easyscanlate-engine-pool/directml\""),
        "directml forwarding reaches the engine pool"
    );
    assert!(
        text.contains("\"easyscanlate-project/directml\""),
        "directml forwarding reaches the project availability matrix"
    );
    let legacy = default_features(&workspace_manifest());
    assert!(
        legacy.contains("\"translation\""),
        "legacy root has translation"
    );
    assert!(legacy.contains("\"directml\""), "legacy root has directml");
}

#[test]
fn binary_fast_paths_ignore_feature_configuration() {
    // --help / --version exit before any window or engine work,
    // in every feature configuration (default and test-ui alike).
    let help = run_binary(&["--help"]);
    assert!(help.status.success(), "--help exits zero: {help:?}");
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("Usage:"), "help shows usage:\n{text}");

    let version = run_binary(&["--version"]);
    assert!(
        version.status.success(),
        "--version exits zero: {version:?}"
    );
    let text = String::from_utf8_lossy(&version.stdout);
    assert!(
        text.trim().starts_with("easyscanlate "),
        "version line names the binary: {text:?}"
    );
}
