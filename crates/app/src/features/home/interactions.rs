//! Home row interactions: click counting, context-menu actions,
//! and the keyboard navigation model (issue #105, plan section 8.4).
//!
//! One counting helper serves every Home row: HomeView owns a
//! single [`ClickCounter`] and each row's mouse-down listener feeds
//! it the row's path (plan section 8.4: "mouse-down counting in a
//! listener owned by the row's parent (one implementation,
//! reused)"). The counter is the legacy algorithm from
//! `src/app/home.rs::handle_project_click` - a second press on the
//! same row within [`DOUBLE_CLICK_DELAY`] (400 ms, the legacy
//! `ui/src/home.rs` value) is a double-click - parameterized over
//! the press instant so the boundary is unit-testable without a
//! clock. GPUI's platform `click_count` is honored as well: a
//! press the platform already counted as a repeat opens even if
//! the wall-clock helper disagrees.
//!
//! Keyboard navigation is one linear model over
//! [`HomeFocusTarget`] stops, derived from the snapshot by
//! [`focus_stops`]: the Recent sidebar filter, the Series group
//! header (when series exist), each series filter (while the
//! group is expanded), then the visible project rows. Arrows move
//! through the stops and apply them (selection follows focus, as
//! in the mouse model where clicking selects); Enter activates
//! the focused stop. The model is pure - HomeView owns the
//! retained focus target and applies the resolved stop - so the
//! full traversal is covered by unit tests and the visual test
//! drives the same code through real keystrokes.
//!
//! Opening a project emits [`HomeEvent::OpenProject`]; the shell
//! consumes it and the handler additionally validates the path and
//! confirms to the user through a Root notification. The New Project
//! button uses the same seam ([`HomeEvent::NewProject`], #251).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::SharedString;

use super::home_view::{HomeSelection, HomeSnapshot};
use super::rows::ProjectRowData;

/// Maximum gap between two presses on the same Home row to count
/// as a double-click (opens the project). Legacy parity:
/// `ui/src/home.rs::DOUBLE_CLICK_DELAY`.
pub(crate) const DOUBLE_CLICK_DELAY: Duration = Duration::from_millis(400);

/// What one row press means: select the row, or open it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PressKind {
    /// First press on the row (or a press after the double-click
    /// window expired): select only.
    Single,
    /// Second press on the same row inside the window: open.
    Double,
}

/// The one mouse-down counting helper reused by all Home rows.
///
/// Retained by HomeView across frames (guide: retained entity
/// state); rows only report presses. `record` mirrors the legacy
/// handler exactly: a press opens iff the previous press was on
/// the same path within [`DOUBLE_CLICK_DELAY`], and opening
/// resets the counter so a third press starts a fresh pair.
#[derive(Debug, Default)]
pub(crate) struct ClickCounter {
    last: Option<(Instant, SharedString)>,
}

impl ClickCounter {
    /// Record a press on `path` at `now` and classify it.
    pub(crate) fn record(&mut self, path: SharedString, now: Instant) -> PressKind {
        let is_double = self.last.as_ref().is_some_and(|(at, prev)| {
            prev == &path && now.duration_since(*at) <= DOUBLE_CLICK_DELAY
        });
        if is_double {
            self.last = None;
            PressKind::Double
        } else {
            self.last = Some((now, path));
            PressKind::Single
        }
    }

    /// Forget the remembered press (after an open, a removal, or
    /// any action that makes a stale second press meaningless).
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }

    /// Forget the remembered press only if it was on `path`.
    pub(crate) fn clear_if(&mut self, path: &str) {
        if self
            .last
            .as_ref()
            .is_some_and(|(_at, prev)| prev.as_ref() == path)
        {
            self.last = None;
        }
    }
}

/// Semantic events HomeView emits to its owner. The shell (and,
/// from Phase 4, the project editor feature) subscribes; feature
/// logic stays in HomeView and the shell only reacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeEvent {
    /// Open the project at this `.mmtl` path in the editor.
    OpenProject(SharedString),
    /// Open the shell-owned New Project dialog (Home footer
    /// button). The dialog itself, its create flow, and the
    /// document tab it produces are the shell's, not Home's.
    NewProject,
    /// Open the shell-owned settings dialog (Home footer gear).
    OpenSettings,
    /// The user reassigned or created a series for a project from the
    /// Home Series cell (HM-01, #333). Home has already written the
    /// series index and applied its snapshot; the shell owns the rest:
    /// retag an open document model (dirty, unsaved) or persist the
    /// tag into the closed project's `.mmtl` file.
    SeriesChanged {
        path: SharedString,
        series: Option<String>,
    },
}

/// One context-menu action on a project row. The menu (rows.rs),
/// the keyboard activation path, and any future toolbar entry all
/// dispatch the same variant to the same HomeView method - one
/// logical command, one owner (guide: Events, actions, and focus).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowAction {
    Open,
    RemoveFromRecents,
    RevealInExplorer,
    CopyPath,
}

impl RowAction {
    /// Menu label for the action (issue #105 wording).
    pub(crate) fn label(self) -> &'static str {
        match self {
            RowAction::Open => "Open",
            RowAction::RemoveFromRecents => "Remove from recents",
            RowAction::RevealInExplorer => "Reveal in Explorer",
            RowAction::CopyPath => "Copy path",
        }
    }

    /// Every row action, in menu order.
    pub(crate) fn all() -> [RowAction; 4] {
        [
            RowAction::Open,
            RowAction::RemoveFromRecents,
            RowAction::RevealInExplorer,
            RowAction::CopyPath,
        ]
    }
}

/// One stop in the Home keyboard traversal. Identity is the
/// sidebar filter / group / project path, never a list index, so
/// focus survives snapshot reorders like selection does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeFocusTarget {
    /// The Recent sidebar filter.
    Recent,
    /// The Series group header, which Enter expands/collapses.
    SeriesGroup,
    /// One series sidebar filter, by series name.
    Series(SharedString),
    /// One visible project row, by `.mmtl` path.
    Project(SharedString),
}

/// Direction of a keyboard traversal step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusMove {
    Next,
    Previous,
    First,
    Last,
}

/// The ordered keyboard stops for the current Home state:
/// Recent, the Series group header (when any series exists),
/// each series filter (only while the group is expanded), then
/// the visible rows for the active selection. `visible_rows` is
/// the snapshot's current row list, passed in so this stays a
/// pure derivation over values HomeView already computed.
pub(crate) fn focus_stops(
    snapshot: &HomeSnapshot,
    series_collapsed: bool,
    visible_rows: &[ProjectRowData],
) -> Vec<HomeFocusTarget> {
    let series_names = snapshot.series_names();
    let mut stops = vec![HomeFocusTarget::Recent];
    if !series_names.is_empty() {
        stops.push(HomeFocusTarget::SeriesGroup);
        if !series_collapsed {
            stops.extend(series_names.into_iter().map(HomeFocusTarget::Series));
        }
    }
    stops.extend(
        visible_rows
            .iter()
            .map(|row| HomeFocusTarget::Project(row.path.clone())),
    );
    stops
}

/// The stop the sidebar selection itself represents: Recent for
/// the recents filter, the series for a series filter, or the
/// group header when that series is currently hidden inside the
/// collapsed group. Keyboard focus starts (and Left returns) here.
pub(crate) fn selection_stop(selection: &HomeSelection, series_collapsed: bool) -> HomeFocusTarget {
    match selection {
        HomeSelection::Recent => HomeFocusTarget::Recent,
        HomeSelection::Series(name) => {
            if series_collapsed {
                HomeFocusTarget::SeriesGroup
            } else {
                HomeFocusTarget::Series(name.clone())
            }
        }
    }
}

/// Resolve one traversal step over `stops`. Movement clamps at
/// both ends instead of wrapping (the composite-widget model in
/// the guide: a complete navigation model, not isolated
/// shortcuts). When `current` is absent or no longer a stop, the
/// step starts from `fallback` (the selection stop); First/Last
/// ignore both.
pub(crate) fn move_in_stops(
    stops: &[HomeFocusTarget],
    current: Option<&HomeFocusTarget>,
    fallback: &HomeFocusTarget,
    movement: FocusMove,
) -> Option<HomeFocusTarget> {
    if stops.is_empty() {
        return None;
    }
    if movement == FocusMove::First {
        return stops.first().cloned();
    }
    if movement == FocusMove::Last {
        return stops.last().cloned();
    }
    let baseline = current
        .filter(|stop| stops.contains(stop))
        .or_else(|| stops.iter().find(|stop| *stop == fallback))
        .or_else(|| stops.first())
        .expect("stops is non-empty");
    let index = stops
        .iter()
        .position(|stop| stop == baseline)
        .expect("baseline comes from stops");
    let next = match movement {
        FocusMove::Next => (index + 1).min(stops.len() - 1),
        FocusMove::Previous => index.saturating_sub(1),
        FocusMove::First | FocusMove::Last => index,
    };
    stops.get(next).cloned()
}

/// The snapshot with every trace of `path` removed: its recent
/// entry and its series-index row. HomeView applies this locally
/// after the settings writes succeed, so the list, the selection
/// reconciliation, and the focus reconciliation all see one
/// consistent snapshot through the existing `apply_snapshot`
/// path. The project file on disk is never touched.
pub(crate) fn snapshot_without_path(snapshot: &HomeSnapshot, path: &str) -> HomeSnapshot {
    HomeSnapshot::new(
        snapshot
            .recents()
            .iter()
            .filter(|recent| recent.path != path)
            .cloned()
            .collect(),
        snapshot
            .series_items()
            .iter()
            .filter(|item| item.path != path)
            .cloned()
            .collect(),
    )
}

/// Display name for notifications: the file name of `path`, or
/// the path itself when it has none.
pub(crate) fn project_display_name(path: &str) -> SharedString {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
        .into()
}

/// The platform command that reveals `path` in the file manager
/// with the file selected where supported. Pure, so each
/// platform branch is pinned by the shape of its arguments:
///
/// - Windows: `explorer.exe /select,<path>` (selects the file).
/// - macOS: `open -R <path>` (Reveal in Finder).
/// - Other Unix: `xdg-open <parent-dir>` (no select variant;
///   the folder opens, the closest portable equivalent).
pub(crate) fn reveal_command(path: &str) -> (PathBuf, Vec<String>) {
    #[cfg(windows)]
    {
        (
            PathBuf::from("explorer.exe"),
            vec![format!("/select,{path}")],
        )
    }
    #[cfg(target_os = "macos")]
    {
        (
            PathBuf::from("open"),
            vec!["-R".to_string(), path.to_string()],
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let parent = Path::new(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(path));
        (
            PathBuf::from("xdg-open"),
            vec![parent.to_string_lossy().to_string()],
        )
    }
}

/// Reveal `path` in the file manager, spawning detached (the
/// explorer exits on its own; its exit code carries no useful
/// failure signal, so only a spawn failure is an error). The
/// blocking-free spawn keeps the UI thread responsive.
pub(crate) fn reveal_in_explorer(path: &str) -> Result<(), String> {
    let (program, args) = reveal_command(path);
    std::process::Command::new(&program)
        .args(&args)
        .spawn()
        .map(|_child| ())
        .map_err(|error| format!("could not open the file manager: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{
        ClickCounter, DOUBLE_CLICK_DELAY, Duration, FocusMove, HomeFocusTarget, Instant, PressKind,
        RowAction, focus_stops, move_in_stops, project_display_name, reveal_command,
        selection_stop, snapshot_without_path,
    };
    use crate::features::home::home_view::{HomeSelection, HomeSnapshot};
    use crate::features::home::rows::ProjectRowData;
    use easyscanlate_settings::RecentProject;
    use easyscanlate_settings::series::TrackedProject;
    use gpui_kit::SharedString;

    fn row(path: &str) -> ProjectRowData {
        ProjectRowData {
            path: SharedString::from(path),
            name: SharedString::from(path),
            size: "\u{2014}".into(),
            series: None,
            last_opened: "just now".into(),
        }
    }

    fn recent(path: &str) -> RecentProject {
        RecentProject {
            path: path.to_string(),
            name: path.to_string(),
            last_opened: 0,
        }
    }

    fn tracked(path: &str, series: Option<&str>) -> TrackedProject {
        TrackedProject {
            path: path.to_string(),
            name: path.to_string(),
            series: series.map(|name| name.to_string()),
            last_opened: 0,
        }
    }

    #[test]
    fn counter_requires_same_path_within_delay() {
        let t0 = Instant::now();
        let mut counter = ClickCounter::default();

        // First press selects; a press on another row also only
        // selects and replaces the remembered press.
        assert_eq!(counter.record("C:/a.mmtl".into(), t0), PressKind::Single);
        assert_eq!(counter.record("C:/b.mmtl".into(), t0), PressKind::Single);
        // Second press on the same row inside the window opens,
        // and opening consumes the pair.
        assert_eq!(
            counter.record("C:/b.mmtl".into(), t0 + DOUBLE_CLICK_DELAY),
            PressKind::Double
        );
        assert_eq!(
            counter.record("C:/b.mmtl".into(), t0 + DOUBLE_CLICK_DELAY),
            PressKind::Single,
            "a third press starts a fresh pair"
        );
    }

    #[test]
    fn counter_expires_after_the_delay() {
        let t0 = Instant::now();
        let mut counter = ClickCounter::default();
        assert_eq!(counter.record("C:/a.mmtl".into(), t0), PressKind::Single);
        assert_eq!(
            counter.record(
                "C:/a.mmtl".into(),
                t0 + DOUBLE_CLICK_DELAY + Duration::from_millis(1),
            ),
            PressKind::Single,
            "just past the legacy 400 ms window is a new single press"
        );
    }

    #[test]
    fn counter_reset_and_clear_if_prevent_stale_doubles() {
        let t0 = Instant::now();
        let mut counter = ClickCounter::default();
        counter.record("C:/a.mmtl".into(), t0);
        counter.clear_if("C:/other.mmtl");
        assert_eq!(
            counter.record("C:/a.mmtl".into(), t0),
            PressKind::Double,
            "clearing a different path leaves the pair intact"
        );
        counter.record("C:/a.mmtl".into(), t0);
        counter.clear_if("C:/a.mmtl");
        assert_eq!(counter.record("C:/a.mmtl".into(), t0), PressKind::Single);

        counter.record("C:/a.mmtl".into(), t0);
        counter.reset();
        assert_eq!(counter.record("C:/a.mmtl".into(), t0), PressKind::Single);
    }

    #[test]
    fn row_action_labels_match_the_context_menu() {
        assert_eq!(RowAction::Open.label(), "Open");
        assert_eq!(RowAction::RemoveFromRecents.label(), "Remove from recents");
        assert_eq!(RowAction::RevealInExplorer.label(), "Reveal in Explorer");
        assert_eq!(RowAction::CopyPath.label(), "Copy path");
        assert_eq!(RowAction::all().len(), 4);
    }

    fn stops_snapshot() -> HomeSnapshot {
        HomeSnapshot::new(
            vec![recent("C:/a.mmtl")],
            vec![
                tracked("C:/a.mmtl", Some("B Series")),
                tracked("C:/b.mmtl", Some("A Series")),
            ],
        )
    }

    #[test]
    fn stops_cover_sidebar_then_group_then_series_then_rows() {
        let snapshot = stops_snapshot();
        let rows = vec![row("C:/a.mmtl"), row("C:/b.mmtl")];
        assert_eq!(
            focus_stops(&snapshot, false, &rows),
            vec![
                HomeFocusTarget::Recent,
                HomeFocusTarget::SeriesGroup,
                HomeFocusTarget::Series("B Series".into()),
                HomeFocusTarget::Series("A Series".into()),
                HomeFocusTarget::Project("C:/a.mmtl".into()),
                HomeFocusTarget::Project("C:/b.mmtl".into()),
            ]
        );
        // Collapsed: the series filters drop out, the group header
        // (which expands them) stays reachable.
        assert_eq!(
            focus_stops(&snapshot, true, &rows),
            vec![
                HomeFocusTarget::Recent,
                HomeFocusTarget::SeriesGroup,
                HomeFocusTarget::Project("C:/a.mmtl".into()),
                HomeFocusTarget::Project("C:/b.mmtl".into()),
            ]
        );
        // No series at all: no group header stop either.
        let plain = HomeSnapshot::new(vec![recent("C:/a.mmtl")], Vec::new());
        assert_eq!(
            focus_stops(&plain, false, &rows),
            vec![
                HomeFocusTarget::Recent,
                HomeFocusTarget::Project("C:/a.mmtl".into()),
                HomeFocusTarget::Project("C:/b.mmtl".into()),
            ]
        );
    }

    #[test]
    fn move_clamps_and_falls_back_to_the_selection_stop() {
        let stops = vec![
            HomeFocusTarget::Recent,
            HomeFocusTarget::Series("B Series".into()),
            HomeFocusTarget::Project("C:/a.mmtl".into()),
        ];
        let fallback = HomeFocusTarget::Recent;

        // No current focus: Next starts from the fallback stop.
        assert_eq!(
            move_in_stops(&stops, None, &fallback, FocusMove::Next),
            Some(HomeFocusTarget::Series("B Series".into()))
        );
        // A stale current (row gone after a refresh) also falls
        // back instead of jumping to an arbitrary stop.
        let stale = HomeFocusTarget::Project("C:/gone.mmtl".into());
        assert_eq!(
            move_in_stops(&stops, Some(&stale), &fallback, FocusMove::Previous),
            Some(HomeFocusTarget::Recent),
            "Previous from the fallback clamps at the first stop"
        );
        // Ends clamp; they never wrap to the other side.
        assert_eq!(
            move_in_stops(
                &stops,
                Some(&HomeFocusTarget::Recent),
                &fallback,
                FocusMove::Previous
            ),
            Some(HomeFocusTarget::Recent)
        );
        let last = HomeFocusTarget::Project("C:/a.mmtl".into());
        assert_eq!(
            move_in_stops(&stops, Some(&last), &fallback, FocusMove::Next),
            Some(last.clone())
        );
        assert_eq!(
            move_in_stops(&stops, Some(&last), &fallback, FocusMove::First),
            Some(HomeFocusTarget::Recent)
        );
        assert_eq!(
            move_in_stops(&stops, None, &fallback, FocusMove::Last),
            Some(last)
        );
        assert_eq!(move_in_stops(&[], None, &fallback, FocusMove::Next), None);
    }

    #[test]
    fn selection_stop_tracks_the_active_filter() {
        assert_eq!(
            selection_stop(&HomeSelection::Recent, false),
            HomeFocusTarget::Recent
        );
        assert_eq!(
            selection_stop(&HomeSelection::Series("B Series".into()), false),
            HomeFocusTarget::Series("B Series".into())
        );
        assert_eq!(
            selection_stop(&HomeSelection::Series("B Series".into()), true),
            HomeFocusTarget::SeriesGroup,
            "a hidden series filter is represented by its group header"
        );
    }

    #[test]
    fn snapshot_without_path_drops_recents_and_series_rows() {
        let snapshot = stops_snapshot();
        let filtered = snapshot_without_path(&snapshot, "C:/a.mmtl");
        assert!(filtered.recents().is_empty());
        let remaining: Vec<&str> = filtered
            .series_items()
            .iter()
            .map(|item| item.path.as_str())
            .collect();
        assert_eq!(remaining, ["C:/b.mmtl"]);
        // Removing an untracked path is a no-op snapshot.
        assert_eq!(snapshot_without_path(&snapshot, "C:/nope.mmtl"), snapshot);
    }

    #[test]
    fn display_name_is_the_file_name() {
        assert_eq!(
            project_display_name("C:/books/solo.mmtl").as_ref(),
            "solo.mmtl"
        );
        assert_eq!(project_display_name("solo.mmtl").as_ref(), "solo.mmtl");
    }

    #[test]
    fn reveal_command_selects_the_path_where_supported() {
        let (program, args) = reveal_command("C:/books/solo.mmtl");
        let joined = args.join(" ");
        #[cfg(windows)]
        assert_eq!(program.to_string_lossy(), "explorer.exe");
        #[cfg(target_os = "macos")]
        assert_eq!(program.to_string_lossy(), "open");
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(program.to_string_lossy(), "xdg-open");
        assert!(
            joined.contains("solo.mmtl") || joined.contains("books"),
            "the reveal target must name the file or its folder: {joined:?}"
        );
    }
}
