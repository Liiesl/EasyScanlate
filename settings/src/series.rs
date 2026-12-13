//! Per-project series tracking, persisted as a single `series.toml` next to
//! the main config file (e.g. `%APPDATA%\easyscanlate\config\series.toml`).
//!
//! The `.mmtl` itself is the source of truth for a project's series
//! (`Project::series` in `project.xml`); this index is a derived cache so the
//! home sidebar can group projects without opening every file. Standalone
//! projects (`series = None`) are tracked too, under the `None` group.
//!
//! This module is the one framework-free series service for every caller
//! (Iced handlers today, GPUI views later): callers must not reimplement
//! name trimming, index updates, or status wording locally.
//!
//! - list: [`list_series`] / [`series_names`]
//! - resolve: [`resolve_series`] (series recorded for a path)
//! - assign: [`assign_series`] (retag one path in the index, in place)
//! - create: [`create_series_name`] (validate a typed new-series name)
//! - rename: [`rename_series`] (retag every path in a series)
//! - prune: [`prune_missing_series`] (drop paths whose file is gone)
//!
//! Name handling is unchanged everywhere: trim surrounding whitespace,
//! blank means standalone (`None`), and case is preserved and significant
//! (`Solo` and `solo` are different series).
//!
//! Call-site parity (the three former duplicated implementations):
//!
//! - Home (`src/app/home.rs`): create-confirm with a blank name is a
//!   no-op that leaves the inline editor open; assign retags the index,
//!   updates an open tab in memory, or persists a closed project.
//! - Project settings (`src/app/settings.rs`): assign applies to the
//!   active project tab only (a non-project tab leaves the editor
//!   untouched); create-confirm routes through the same assign, so a
//!   blank name means standalone and the editor closes.
//! - New Project (`src/app/new_project.rs`): selection and create-confirm
//!   only resolve a pending name for the not-yet-created project; a
//!   blank create-confirm keeps the previous selection. No index write
//!   happens until the project exists and is recorded via
//!   [`touch_series`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::now_unix_secs;

/// One tracked `.mmtl`, with its last-known series (`None` = standalone).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedProject {
    /// Absolute path to the `.mmtl` file.
    pub path: String,
    /// File stem for display.
    pub name: String,
    /// Series name (`None` = standalone).
    #[serde(default)]
    pub series: Option<String>,
    /// Unix seconds when last opened/created.
    pub last_opened: i64,
}

/// The whole `series.toml` document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeriesStore {
    /// Most-recent first. Max [`MAX_TRACKED`].
    #[serde(default)]
    pub items: Vec<TrackedProject>,
    /// Collapsed series names in the home sidebar.
    #[serde(default)]
    pub collapsed: BTreeSet<String>,
}

/// Max tracked projects kept in `series.toml`.
pub const MAX_TRACKED: usize = 100;

/// Validates a typed new-series name: trims surrounding whitespace and
/// returns `None` for a blank name. Case is preserved (`Solo` stays
/// `Solo`); creating a name alone persists nothing -- the name enters
/// the index when a project is assigned or touched under it.
pub fn create_series_name(name: &str) -> Option<String> {
    let t = name.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// Normalizes a series selection: `None` and blank/whitespace-only
/// values mean standalone (`None`); anything else is trimmed with its
/// case preserved. This is the one normalization used by every caller
/// and by the index writes below.
pub fn normalize_series(series: Option<String>) -> Option<String> {
    series.and_then(|s| create_series_name(&s))
}

/// Status line shown after a series assignment. Kept here so the Home
/// and Project-settings handlers cannot drift apart in wording.
pub fn assignment_label(series: Option<&str>) -> String {
    match series {
        Some(name) => {
            format!("Series set to \u{201c}{name}\u{201d} \u{2014} save the project to keep it.")
        }
        None => "Series removed \u{2014} save the project to keep the change.".to_string(),
    }
}

fn display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Path of `series.toml` next to the main config file.
pub fn series_file_path() -> PathBuf {
    super::config_dir().join("series.toml")
}

/// Variant derived from an explicit config file path (useful for tests).
pub fn series_file_for_config_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(|p| p.join("series.toml"))
        .unwrap_or_else(|| PathBuf::from("series.toml"))
}

fn load_from_path(path: &Path) -> SeriesStore {
    if !path.exists() {
        return SeriesStore::default();
    }
    confy::load_path::<SeriesStore>(path).unwrap_or_default()
}

fn store_to_path(path: &Path, store: &SeriesStore) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = confy::store_path(path, store) {
        eprintln!("[series] persist failed: {e}");
    }
}

/// Loads the series index from disk; missing/corrupt yields empty.
pub fn load_series() -> SeriesStore {
    load_from_path(&series_file_path())
}

/// Records `path` under `series` (dedup by path, most-recent first).
/// `None`/empty series tracks the project as standalone.
pub fn touch_series(path: String, series: Option<String>) {
    if path.trim().is_empty() {
        return;
    }
    let file = series_file_path();
    let mut store = load_from_path(&file);
    touch_in(&mut store, &path, series, now_unix_secs());
    store_to_path(&file, &store);
}

/// In-memory [`touch_series`]: moves `path` to the front with a fresh
/// `last_opened`. Callers guarantee `path` is non-blank (the disk
/// wrapper drops blank paths before loading).
fn touch_in(store: &mut SeriesStore, path: &str, series: Option<String>, now: i64) {
    let series = normalize_series(series);
    let name = display_name(path);
    store.items.retain(|r| r.path != path);
    store.items.insert(
        0,
        TrackedProject {
            path: path.to_string(),
            name,
            series,
            last_opened: now,
        },
    );
    store.items.truncate(MAX_TRACKED);
}

/// Assigns `series` to `path` in the index and returns the normalized
/// series that was assigned (`None` = standalone). A tracked path keeps
/// its position and `last_opened`; an untracked path is inserted at the
/// front. Unlike [`touch_series`] this does not bump recency. A blank
/// path is invalid: the index is left untouched (and not written), but
/// the normalized series is still returned so callers can apply it to
/// their in-memory project exactly as before.
pub fn assign_series(path: &str, series: Option<String>) -> Option<String> {
    let series = normalize_series(series);
    if path.trim().is_empty() {
        return series;
    }
    let file = series_file_path();
    let mut store = load_from_path(&file);
    assign_to(&mut store, path, series.clone(), now_unix_secs());
    store_to_path(&file, &store);
    series
}

/// In-memory [`assign_series`]. Returns the normalized series; a blank
/// `path` mutates nothing. `now` is only used when inserting a
/// previously untracked path.
fn assign_to(
    store: &mut SeriesStore,
    path: &str,
    series: Option<String>,
    now: i64,
) -> Option<String> {
    let series = normalize_series(series);
    if path.trim().is_empty() {
        return series;
    }
    if let Some(item) = store.items.iter_mut().find(|r| r.path == path) {
        item.series = series.clone();
    } else {
        let name = display_name(path);
        store.items.insert(
            0,
            TrackedProject {
                path: path.to_string(),
                name,
                series: series.clone(),
                last_opened: now,
            },
        );
        store.items.truncate(MAX_TRACKED);
    }
    series
}

/// The series currently recorded for `path` (`None` for a standalone
/// or untracked path, including a blank one).
pub fn resolve_series(path: &str) -> Option<String> {
    resolve_in(&load_series(), path)
}

/// In-memory [`resolve_series`].
fn resolve_in(store: &SeriesStore, path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    store
        .items
        .iter()
        .find(|r| r.path == path)
        .and_then(|r| r.series.clone())
}

/// Renames a series across the whole index: every tracked project in
/// `old` (exact, case-sensitive after trimming, as everywhere) is
/// retagged to `new`; a blank `new` dissolves the series into
/// standalone. Positions and `last_opened` are preserved. Returns how
/// many projects were renamed; a blank `old` renames nothing.
pub fn rename_series(old: &str, new: &str) -> usize {
    let file = series_file_path();
    let mut store = load_from_path(&file);
    let renamed = rename_in(&mut store, old, new);
    if renamed > 0 {
        store_to_path(&file, &store);
    }
    renamed
}

/// In-memory [`rename_series`].
fn rename_in(store: &mut SeriesStore, old: &str, new: &str) -> usize {
    let Some(old) = create_series_name(old) else {
        return 0;
    };
    let new = create_series_name(new);
    let mut renamed = 0;
    for item in &mut store.items {
        if item.series.as_deref() == Some(old.as_str()) {
            item.series = new.clone();
            renamed += 1;
        }
    }
    renamed
}

/// All tracked projects, most-recent first (the snapshot the Home
/// sidebar renders after an assignment).
pub fn list_series() -> Vec<TrackedProject> {
    load_series().items
}

/// Drops entries whose `.mmtl` no longer exists. Skips the write when clean.
pub fn prune_missing_series() {
    let file = series_file_path();
    let mut store = load_from_path(&file);
    let removed = prune_missing_from(&mut store, |path| Path::new(path).exists());
    if removed > 0 {
        store_to_path(&file, &store);
    }
}

/// In-memory [`prune_missing_series`]: drops blank paths and paths for
/// which `exists` returns false. Returns how many entries were dropped.
fn prune_missing_from(store: &mut SeriesStore, exists: impl Fn(&str) -> bool) -> usize {
    let before = store.items.len();
    store
        .items
        .retain(|r| !r.path.trim().is_empty() && exists(&r.path));
    before - store.items.len()
}

/// Removes a single path from the index (e.g. open failed: moved/deleted).
pub fn remove_series_path(path: &str) {
    let file = series_file_path();
    let store = load_from_path(&file);
    if store.items.iter().any(|r| r.path == path) {
        let mut store = store;
        store.items.retain(|r| r.path != path);
        store_to_path(&file, &store);
    }
}

/// Sorted distinct non-empty series names, most-recently-touched first.
pub fn series_names() -> Vec<String> {
    let store = load_from_path(&series_file_path());
    series_names_of(&store)
}

fn series_names_of(store: &SeriesStore) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in &store.items {
        if let Some(s) = item.series.as_deref()
            && seen.insert(s.to_string())
        {
            out.push(s.to_string());
        }
    }
    out
}

/// Whether `name` is collapsed in the sidebar.
///
/// Kept for back-compat with existing `series.toml` files; the home sidebar
/// now collapses the `Series` group as a whole (session-only) instead.
#[allow(dead_code)]
pub fn is_collapsed(name: &str) -> bool {
    load_from_path(&series_file_path()).collapsed.contains(name)
}

/// Persists the collapsed flag for `name`.
///
/// Kept for back-compat; no longer called by the UI.
#[allow(dead_code)]
pub fn set_collapsed(name: String, collapsed: bool) {
    if name.trim().is_empty() {
        return;
    }
    let file = series_file_path();
    let mut store = load_from_path(&file);
    if collapsed {
        store.collapsed.insert(name);
    } else {
        store.collapsed.remove(&name);
    }
    store_to_path(&file, &store);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_empty_becomes_none() {
        assert_eq!(normalize_series(None), None);
        assert_eq!(normalize_series(Some("  ".to_string())), None);
        assert_eq!(
            normalize_series(Some("  Solo  ".to_string())),
            Some("Solo".to_string())
        );
    }

    #[test]
    fn names_dedupes_in_touch_order() {
        let store = SeriesStore {
            items: vec![
                TrackedProject {
                    path: "b.mmtl".to_string(),
                    name: "b.mmtl".to_string(),
                    series: Some("B".to_string()),
                    last_opened: 2,
                },
                TrackedProject {
                    path: "a.mmtl".to_string(),
                    name: "a.mmtl".to_string(),
                    series: Some("A".to_string()),
                    last_opened: 1,
                },
                TrackedProject {
                    path: "c.mmtl".to_string(),
                    name: "c.mmtl".to_string(),
                    series: None,
                    last_opened: 0,
                },
            ],
            collapsed: BTreeSet::new(),
        };
        assert_eq!(
            series_names_of(&store),
            vec!["B".to_string(), "A".to_string()]
        );
    }

    #[test]
    fn store_round_trips_through_toml() {
        let store = SeriesStore {
            items: vec![TrackedProject {
                path: "x.mmtl".to_string(),
                name: "x.mmtl".to_string(),
                series: Some("S".to_string()),
                last_opened: 7,
            }],
            collapsed: BTreeSet::from(["S".to_string()]),
        };
        let text = toml::to_string(&store).unwrap();
        let back: SeriesStore = toml::from_str(&text).unwrap();
        assert_eq!(back.items.len(), 1);
        assert_eq!(back.items[0].series.as_deref(), Some("S"));
        assert!(back.collapsed.contains("S"));
        // Legacy file without `series`/`collapsed` still loads.
        let legacy: SeriesStore =
            toml::from_str("[[items]]\npath = \"y.mmtl\"\nname = \"y.mmtl\"\nlast_opened = 1\n")
                .unwrap();
        assert_eq!(legacy.items[0].series, None);
        assert!(legacy.collapsed.is_empty());
    }

    fn tracked(path: &str, series: Option<&str>, last_opened: i64) -> TrackedProject {
        TrackedProject {
            path: path.to_string(),
            name: display_name(path),
            series: series.map(|s| s.to_string()),
            last_opened,
        }
    }

    #[test]
    fn create_and_normalize_trim_and_preserve_case() {
        assert_eq!(create_series_name("  SoLo  "), Some("SoLo".to_string()));
        assert_eq!(create_series_name("   "), None);
        assert_eq!(create_series_name(""), None);
        assert_eq!(
            normalize_series(Some("  solo ".to_string())),
            Some("solo".to_string()),
            "case is preserved and significant, as before"
        );
    }

    #[test]
    fn assignment_label_matches_former_call_site_wording() {
        assert_eq!(
            assignment_label(Some("Solo")),
            "Series set to \u{201c}Solo\u{201d} \u{2014} save the project to keep it."
        );
        assert_eq!(
            assignment_label(None),
            "Series removed \u{2014} save the project to keep the change."
        );
    }

    #[test]
    fn assign_existing_keeps_position_and_last_opened() {
        let mut store = SeriesStore {
            items: vec![
                tracked("b.mmtl", Some("B"), 2),
                tracked("a.mmtl", Some("Other"), 1),
            ],
            collapsed: BTreeSet::new(),
        };
        let assigned = assign_to(&mut store, "a.mmtl", Some("  New Series ".to_string()), 99);
        assert_eq!(assigned.as_deref(), Some("New Series"));
        assert_eq!(store.items[1].path, "a.mmtl", "position is kept");
        assert_eq!(store.items[1].last_opened, 1, "recency is not bumped");
        assert_eq!(store.items[1].series.as_deref(), Some("New Series"));

        let assigned = assign_to(&mut store, "b.mmtl", Some("  ".to_string()), 99);
        assert_eq!(assigned, None, "blank assignment means standalone");
        assert_eq!(store.items[0].series, None);
    }

    #[test]
    fn assign_new_path_inserts_front_under_new_or_existing_series() {
        let mut store = SeriesStore::default();
        let assigned = assign_to(&mut store, "c.mmtl", Some("  Fresh ".to_string()), 5);
        assert_eq!(assigned.as_deref(), Some("Fresh"));
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].path, "c.mmtl");
        assert_eq!(store.items[0].name, "c.mmtl");
        assert_eq!(store.items[0].last_opened, 5);

        // Joining a series that already exists shares the one name.
        assert_eq!(
            assign_to(&mut store, "d.mmtl", Some("Fresh".to_string()), 6).as_deref(),
            Some("Fresh")
        );
        assert_eq!(series_names_of(&store), vec!["Fresh".to_string()]);
    }

    #[test]
    fn assign_invalid_path_leaves_store_untouched() {
        let mut store = SeriesStore {
            items: vec![tracked("a.mmtl", Some("Solo"), 1)],
            collapsed: BTreeSet::new(),
        };
        let before = store.items.clone();
        let assigned = assign_to(&mut store, "  ", Some(" X ".to_string()), 9);
        assert_eq!(
            assigned.as_deref(),
            Some("X"),
            "normalized name is still returned"
        );
        assert_eq!(store.items, before, "blank path mutates nothing");
        assert_eq!(resolve_in(&store, "  "), None);
    }

    #[test]
    fn resolve_finds_recorded_series() {
        let store = SeriesStore {
            items: vec![
                tracked("a.mmtl", Some("Solo"), 2),
                tracked("b.mmtl", None, 1),
            ],
            collapsed: BTreeSet::new(),
        };
        assert_eq!(resolve_in(&store, "a.mmtl").as_deref(), Some("Solo"));
        assert_eq!(resolve_in(&store, "b.mmtl"), None, "standalone");
        assert_eq!(resolve_in(&store, "missing.mmtl"), None, "untracked");
    }

    #[test]
    fn rename_retags_every_match_case_sensitively() {
        let mut store = SeriesStore {
            items: vec![
                tracked("a.mmtl", Some("Solo"), 4),
                tracked("b.mmtl", Some("solo"), 3),
                tracked("c.mmtl", Some("Solo"), 2),
                tracked("d.mmtl", None, 1),
            ],
            collapsed: BTreeSet::new(),
        };
        assert_eq!(rename_in(&mut store, "  Solo ", "  Renamed "), 2);
        assert_eq!(store.items[0].series.as_deref(), Some("Renamed"));
        assert_eq!(store.items[0].last_opened, 4, "rename preserves recency");
        assert_eq!(
            store.items[1].series.as_deref(),
            Some("solo"),
            "case differs"
        );
        assert_eq!(store.items[2].series.as_deref(), Some("Renamed"));

        assert_eq!(
            rename_in(&mut store, "   ", "X"),
            0,
            "blank old renames nothing"
        );
        assert_eq!(rename_in(&mut store, "solo", ""), 1, "blank new dissolves");
        assert_eq!(store.items[1].series, None);
    }

    #[test]
    fn prune_drops_missing_and_blank_paths() {
        let mut store = SeriesStore {
            items: vec![
                tracked("keep.mmtl", Some("Solo"), 3),
                tracked("gone.mmtl", None, 2),
                tracked("  ", None, 1),
            ],
            collapsed: BTreeSet::new(),
        };
        assert_eq!(prune_missing_from(&mut store, |p| p == "keep.mmtl"), 2);
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].path, "keep.mmtl");
        assert_eq!(
            prune_missing_from(&mut store, |_| true),
            0,
            "clean store is a no-op"
        );
    }

    #[test]
    fn touch_moves_to_front_and_bumps_recency() {
        let mut store = SeriesStore {
            items: vec![
                tracked("b.mmtl", Some("B"), 2),
                tracked("a.mmtl", Some("Solo"), 1),
            ],
            collapsed: BTreeSet::new(),
        };
        touch_in(&mut store, "a.mmtl", None, 9);
        assert_eq!(store.items.len(), 2, "deduped by path");
        assert_eq!(store.items[0].path, "a.mmtl");
        assert_eq!(store.items[0].series, None);
        assert_eq!(store.items[0].last_opened, 9);
    }

    #[test]
    fn three_call_sites_share_the_same_assignment() {
        // Parity simulation of the migrated handlers against one store:
        // Home reassigns an existing path, Project settings blank-confirm
        // makes a path standalone, New Project resolves a pending name
        // that is assigned once the project exists.
        let mut store = SeriesStore {
            items: vec![
                tracked("other.mmtl", Some("Solo"), 2),
                tracked("home.mmtl", None, 1),
            ],
            collapsed: BTreeSet::new(),
        };

        // Home: join the existing series.
        let assigned = assign_to(&mut store, "home.mmtl", Some("Solo".to_string()), 0);
        assert_eq!(resolve_in(&store, "home.mmtl"), assigned);

        // Project settings: blank create-confirm routes through assign.
        let pending = create_series_name("   ");
        assert_eq!(assign_to(&mut store, "other.mmtl", pending, 0), None);
        assert_eq!(resolve_in(&store, "other.mmtl"), None);

        // New Project: a brand-new series name, assigned after creation.
        let pending = create_series_name("  Brand New ");
        assert_eq!(pending.as_deref(), Some("Brand New"));
        let assigned_new = assign_to(&mut store, "new.mmtl", pending, 3);
        assert_eq!(assigned_new.as_deref(), Some("Brand New"));

        assert_eq!(
            series_names_of(&store),
            vec!["Brand New".to_string(), "Solo".to_string()]
        );
    }
}
