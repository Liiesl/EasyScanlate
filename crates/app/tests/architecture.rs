//! Architecture guard for the feature-crate split (issue #165).
//!
//! Runs in the existing `CI - test` job. It parses the workspace manifests (Cargo.toml only; no
//! cargo invocation) and enforces the dependency direction documented in the issue:
//!
//! - every internal edge points downward; the graph is acyclic;
//! - only `easyscanlate` may depend on a feature crate;
//! - feature crates cross-depend only through the two deliberate one-way edges
//!   (home -> project, settings-ui -> project);
//! - no GPUI crate links the legacy Iced stack;
//! - no extracted crate still imports the old app module tree.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Crates that make up the GPUI rewrite. Kept pure crates are included so the cycle check covers
/// the whole dependency graph.
const GPUI_CRATES: &[&str] = &[
    "easyscanlate",
    "easyscanlate-app-kit",
    "easyscanlate-settings-state",
    "easyscanlate-engine-dispatch",
    "easyscanlate-updater",
    "easyscanlate-project",
    "easyscanlate-home",
    "easyscanlate-settings-ui",
    "easyscanlate-onboarding",
    "easyscanlate-page-decode",
    "easyscanlate-translation-session",
];

const FEATURE_CRATES: &[&str] = &[
    "easyscanlate-project",
    "easyscanlate-home",
    "easyscanlate-settings-ui",
    "easyscanlate-onboarding",
];

const LEGACY_CRATES: &[&str] = &["iced", "neverliie-iced-widgets", "easyscanlate-ui"];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/app is two levels below the workspace root")
        .to_path_buf()
}

fn crate_manifest(root: &Path, package: &str) -> PathBuf {
    // Every package name maps to the directory that carries it. The GPUI shell package is named
    // `easyscanlate` and lives under crates/app.
    let relative = match package {
        "easyscanlate" => "crates/app/Cargo.toml",
        "easyscanlate-project" => "crates/project/Cargo.toml",
        "easyscanlate-home" => "crates/home/Cargo.toml",
        "easyscanlate-settings-ui" => "crates/settings-ui/Cargo.toml",
        "easyscanlate-onboarding" => "crates/onboarding/Cargo.toml",
        "easyscanlate-app-kit" => "crates/app-kit/Cargo.toml",
        "easyscanlate-settings-state" => "crates/settings-state/Cargo.toml",
        "easyscanlate-engine-dispatch" => "crates/engine-dispatch/Cargo.toml",
        "easyscanlate-updater" => "crates/updater/Cargo.toml",
        "easyscanlate-page-decode" => "crates/page-decode/Cargo.toml",
        "easyscanlate-translation-session" => "crates/translation-session/Cargo.toml",
        other => panic!("unknown internal package {other}"),
    };
    root.join(relative)
}

fn internal_dependencies(manifest: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(manifest)
        .unwrap_or_else(|error| panic!("read {}: {error}", manifest.display()));
    let value: toml::Value = toml::from_str(&text)
        .unwrap_or_else(|error| panic!("parse {}: {error}", manifest.display()));
    let mut dependencies = BTreeSet::new();
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        collect_dependencies(value.get(section), &mut dependencies);
    }
    if let Some(targets) = value.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                collect_dependencies(target.get(section), &mut dependencies);
            }
        }
    }
    dependencies
}

fn collect_dependencies(section: Option<&toml::Value>, out: &mut BTreeSet<String>) {
    let Some(table) = section.and_then(toml::Value::as_table) else {
        return;
    };
    for key in table.keys() {
        // The GPUI shell package is the bare `easyscanlate`; feature crates
        // use the `easyscanlate-*` prefix.
        if key.starts_with("easyscanlate") || LEGACY_CRATES.contains(&key.as_str()) {
            out.insert(key.clone());
        }
    }
}

#[test]
fn dependency_graph_is_acyclic_and_points_downward() {
    let root = workspace_root();
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in GPUI_CRATES {
        graph.insert((*package).to_string(), internal_dependencies(&crate_manifest(&root, package)));
    }

    // Downward direction: the shell composes features; features never depend on the shell.
    for (package, dependencies) in &graph {
        if package != "easyscanlate" {
            assert!(
                !dependencies.contains("easyscanlate"),
                "{package} must not depend on the shell crate"
            );
        }
        for legacy in LEGACY_CRATES {
            assert!(
                !dependencies.contains(*legacy),
                "{package} must not depend on the legacy Iced stack ({legacy})"
            );
        }
    }

    // Feature <-> feature edges: exactly the two documented one-way dependencies.
    let allowed: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::from([
        ("easyscanlate-home", BTreeSet::from(["easyscanlate-project"])),
        ("easyscanlate-settings-ui", BTreeSet::from(["easyscanlate-project"])),
    ]);
    for package in FEATURE_CRATES {
        let empty = BTreeSet::new();
        let allowed_for = allowed.get(package).unwrap_or(&empty);
        for dependency in graph.get(*package).expect("feature crate in graph") {
            if FEATURE_CRATES.contains(&dependency.as_str()) {
                assert!(
                    allowed_for.contains(dependency.as_str()),
                    "{package} must not depend on sibling feature {dependency}"
                );
            }
        }
    }

    // Cycle check over every internal edge (features + shared + kept crates).
    let mut visiting = BTreeSet::new();
    let mut done = BTreeSet::new();
    for package in graph.keys() {
        visit(package, &graph, &mut visiting, &mut done);
    }
}

fn visit(
    package: &str,
    graph: &BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
    done: &mut BTreeSet<String>,
) {
    if done.contains(package) {
        return;
    }
    assert!(
        visiting.insert(package.to_string()),
        "dependency cycle through {package}"
    );
    if let Some(dependencies) = graph.get(package) {
        for dependency in dependencies {
            if graph.contains_key(dependency) {
                visit(dependency, graph, visiting, done);
            }
        }
    }
    visiting.remove(package);
    done.insert(package.to_string());
}

#[test]
fn app_shell_has_no_feature_implementation() {
    let features = workspace_root().join("crates/app/src/features");
    for entry in fs::read_dir(&features).expect("crates/app/src/features exists") {
        let entry = entry.expect("feature directory entry");
        let name = entry.file_name();
        assert_eq!(
            name.to_string_lossy(),
            "mod.rs",
            "feature implementation must live in its own crate, found {name:?}"
        );
    }
}

#[test]
fn extracted_crates_do_not_import_the_app_tree() {
    let root = workspace_root();
    let forbidden = [
        "crate::features",
        "easyscanlate::",
        "use iced",
        "neverliie_iced_widgets",
        "easyscanlate_ui",
    ];
    for package in GPUI_CRATES.iter().filter(|package| **package != "easyscanlate") {
        let src = match *package {
            "easyscanlate-project" => root.join("crates/project/src"),
            "easyscanlate-home" => root.join("crates/home/src"),
            "easyscanlate-settings-ui" => root.join("crates/settings-ui/src"),
            "easyscanlate-onboarding" => root.join("crates/onboarding/src"),
            "easyscanlate-app-kit" => root.join("crates/app-kit/src"),
            "easyscanlate-settings-state" => root.join("crates/settings-state/src"),
            "easyscanlate-engine-dispatch" => root.join("crates/engine-dispatch/src"),
            "easyscanlate-updater" => root.join("crates/updater/src"),
            "easyscanlate-page-decode" => root.join("crates/page-decode/src"),
            "easyscanlate-translation-session" => root.join("crates/translation-session/src"),
            other => panic!("unknown internal package {other}"),
        };
        let mut stack = vec![src];
        while let Some(path) = stack.pop() {
            for entry in fs::read_dir(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())) {
                let entry = entry.expect("source entry");
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                    continue;
                }
                let text = fs::read_to_string(&path).expect("read source file");
                // Documentation may mention the legacy stack as history; only actual code
                // imports are architecture violations.
                let code = text
                    .lines()
                    .filter(|line| {
                        let line = line.trim_start();
                        !line.starts_with("//")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                for needle in forbidden {
                    assert!(
                        !code.contains(needle),
                        "{} still references {needle:?}",
                        path.display()
                    );
                }
            }
        }
    }
}
