//! Per-project Dock layout persistence (issue #299, plan
//! sections 4.2 and 8.1; the P8 dead-code audit's "Dock
//! persistence" gap).
//!
//! The editor keeps the live layout in its `DockArea` and the
//! last serialized `DockAreaState` snapshot in memory; this
//! module owns the disk copy. One file per project lives
//! centrally under `config_dir()/dock-layouts/`, sibling to
//! the settings and autosave files and never next to the
//! `.mmtl` (a layout is workspace preference, not project
//! content, so saving it must not dirty the document). The
//! file name reuses the autosave store's stable
//! `<stem>__<hash>` key, so the same project always maps to
//! the same file regardless of path spelling or case.
//!
//! The file holds the plain serialized `DockAreaState`, whose
//! own `version` field is the layout schema version. The
//! editor compares it with `DOCK_SCHEMA_VERSION` before use
//! and falls back to the default arrangement on a mismatch
//! (the Dock guide's compatibility contract); this store only
//! answers "is there a readable snapshot for this path?".
//! Missing, unreadable, or corrupt files are treated exactly
//! like "never saved".
//!
//! Threading: `load`/`save` block on filesystem IO. The
//! editor loads at open (render-top, once per project) and
//! writes from its debounced save task on the background
//! executor. Tests root the store with `in_root` so they
//! never touch the real config dir.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::dock::DockAreaState;

/// Folder under the settings config dir that holds one JSON
/// snapshot per project.
const LAYOUT_DIR: &str = "dock-layouts";

/// Serial counter for unique scratch siblings of a save
/// target (parallel tests share the process).
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The per-project layout store: a root directory plus the
/// stable file naming derived from the project path.
#[derive(Debug, Clone)]
pub(crate) struct DockLayoutStore {
    root: PathBuf,
}

impl DockLayoutStore {
    /// Production root: `config_dir()/dock-layouts`, next to
    /// the settings file like the autosave store.
    pub(crate) fn config() -> Self {
        Self {
            root: easyscanlate_settings::config_dir().join(LAYOUT_DIR),
        }
    }

    /// Explicit root (tests: never touch the real config dir).
    #[cfg(test)]
    pub(crate) fn in_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The last snapshot saved for `mmtl_path`, or None when
    /// the file is missing or does not parse. The caller owns
    /// the schema-version check.
    pub(crate) fn load(&self, mmtl_path: &Path) -> Option<DockAreaState> {
        let file = layout_file_in_root(&self.root, mmtl_path);
        let bytes = std::fs::read(file).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Atomically replace the snapshot for `mmtl_path`. The
    /// JSON is written to a unique scratch sibling first and
    /// renamed into place, so a torn/failed write leaves the
    /// previous layout intact.
    pub(crate) fn save(&self, mmtl_path: &Path, state: &DockAreaState) -> Result<(), String> {
        let file = layout_file_in_root(&self.root, mmtl_path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let json = serde_json::to_vec_pretty(state)
            .map_err(|e| format!("serialize dock layout: {e}"))?;
        let tmp = temp_sibling(&file);
        std::fs::write(&tmp, &json)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if let Err(error) = replace_atomically(&tmp, &file) {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        Ok(())
    }
}

/// Stable snapshot path for `mmtl_path` under `root`:
/// `<root>/<sanitized_stem>__<hash>.json`. The key comes from
/// the settings autosave helper so both stores agree on the
/// one canonical identity of a project path.
pub(crate) fn layout_file_in_root(root: &Path, mmtl_path: &Path) -> PathBuf {
    let key = easyscanlate_settings::autosave_dir_for_in_root(root, mmtl_path);
    let name = key
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project");
    root.join(format!("{name}.json"))
}

/// A unique scratch sibling of `dest` in the same directory,
/// so the final rename stays on one filesystem.
fn temp_sibling(dest: &Path) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!(".easyscanlate-layout-{}-{n}.json", std::process::id());
    match dest.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Replace `dest` with `tmp`, keeping the previous file
/// restorable until the new one is in place: `dest` is first
/// renamed aside, `tmp` takes its place, and a failed second
/// rename puts the original back.
fn replace_atomically(tmp: &Path, dest: &Path) -> Result<(), String> {
    if !dest.exists() {
        return std::fs::rename(tmp, dest)
            .map_err(|e| format!("write {}: {e}", dest.display()));
    }
    let backup = temp_sibling(dest);
    std::fs::rename(dest, &backup)
        .map_err(|e| format!("write {}: {e}", dest.display()))?;
    match std::fs::rename(tmp, dest) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::rename(&backup, dest);
            Err(format!("write {}: {e}", dest.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use gpui_kit::component::dock::{DockAreaState, PanelInfo, PanelState};

    use super::{DockLayoutStore, layout_file_in_root};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-dock-layout-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn state() -> DockAreaState {
        DockAreaState {
            version: Some(1),
            center: PanelState {
                panel_name: "Tabs".to_string(),
                children: vec![
                    PanelState::new("ViewerPanel"),
                    PanelState::new("StylingPanel"),
                ],
                info: PanelInfo::tabs(0),
            },
            left_dock: None,
            right_dock: None,
            bottom_dock: None,
        }
    }

    /// Store round-trip: the same project path loads exactly
    /// what was saved, under the stable per-project file.
    #[test]
    fn layout_roundtrips_per_project() {
        let dir = temp_dir("roundtrip");
        let store = DockLayoutStore::in_root(dir.join("layouts"));
        let project = dir.join("chapter.mmtl");
        let saved = state();
        store.save(&project, &saved).expect("save");
        assert!(layout_file_in_root(&dir.join("layouts"), &project).exists());
        assert_eq!(store.load(&project), Some(saved));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A missing or corrupt file reads as "no saved layout", so
    /// the editor keeps the default arrangement instead of
    /// failing the open.
    #[test]
    fn missing_or_corrupt_layout_reads_as_none() {
        let dir = temp_dir("corrupt");
        let store = DockLayoutStore::in_root(dir.join("layouts"));
        let project = dir.join("chapter.mmtl");
        assert_eq!(store.load(&project), None);

        let file = layout_file_in_root(&dir.join("layouts"), &project);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("layout dir");
        std::fs::write(&file, b"not a dock layout").expect("corrupt fixture");
        assert_eq!(store.load(&project), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two projects that share a file stem in different folders
    /// get different snapshot files (the path hash disambiguates
    /// them, matching the autosave store).
    #[test]
    fn same_stem_projects_keep_distinct_layouts() {
        let root = Path::new("layouts");
        let a = std::env::temp_dir().join("a").join("chapter.mmtl");
        let b = std::env::temp_dir().join("b").join("chapter.mmtl");
        assert_ne!(
            layout_file_in_root(root, &a).file_name(),
            layout_file_in_root(root, &b).file_name(),
            "the hash keys the full project path, not only the stem"
        );
    }
}
