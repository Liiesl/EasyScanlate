//! HomeView entity: recents/series snapshots, sidebar selection, and
//! the project list (issue #104, plan section 8.4).
//!
//! Ownership (guide: coding-guides architecture): this retained
//! entity is the single owner of the Home surface's model state -
//! the settings snapshot (recents + series index rows), the sidebar
//! selection, the selected project path, and the session-only series
//! group collapse flag. The shell holds one `Entity<HomeView>` for
//! the process lifetime and renders it when Home is active; feature
//! logic lives here, never in the shell. Presentation is split into
//! value-like `RenderOnce` pieces (`rows.rs`, `sidebar.rs`) fed from
//! this state each frame.
//!
//! Snapshot lifecycle (issue #104 scope):
//! - Construction reads the first snapshot from the settings store
//!   synchronously (fast first frame, legacy boot parity) and spawns
//!   the boot maintenance task: prune missing recents/series entries
//!   and backfill pre-index recents as standalone, on the background
//!   executor (plan section 6.2). The foreground completion applies
//!   the maintenance snapshot and notifies only on a real change.
//! - `refresh_on_activation` re-reads the store snapshots; the shell
//!   calls it when the user switches to Home. `apply_snapshot` is the
//!   one application path, shared by activation refreshes and the
//!   maintenance completion: it reconciles the selection (a series
//!   filter whose series vanished falls back to Recent; a selected
//!   path no longer tracked is cleared) and notifies exactly once
//!   when snapshot or selection actually changed.
//!
//! Identity: rows and selection are keyed by `.mmtl` path, never by
//! list index (see `rows::project_row_id`). Selection survives a
//! refresh that reorders rows because it stores the path.
//!
//! Interactions in this issue stop at selection: clicking a row
//! records `selected_path`. Double-click open, context menus, and
//! keyboard activation belong to #105 (P3-02), which extends these
//! rows rather than replacing them. The New Project footer button
//! routes through `request_new_project`, the seam the #106 dialog
//! swaps into; until that dialog lands on main it pushes the same
//! stub notification the P1-08 placeholder used. No parallel dialog
//! is built here, and project creation stays out of scope.
//!
//! List bounds are the legacy ones: Recent shows at most
//! `RECENT_LIMIT` rows (the settings store itself caps recents at
//! 10) and a series view at most `SERIES_LIMIT`. Both are small and
//! bounded, so the rows render in one scrollable column owned by
//! this entity's `ScrollHandle` instead of a virtualized list
//! (guide: virtualize only unbounded collections); #105 can revisit
//! if the caps ever grow.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use easyscanlate_settings::RecentProject;
use easyscanlate_settings::series::TrackedProject;

use super::rows::{HomeEmptyState, ProjectListHeader, ProjectRow, ProjectRowData, file_size_display};
use super::sidebar::HomeSidebar;

/// Max rows shown in the Recent view (legacy `.take(10)`; the store
/// caps recents at the same bound).
pub(crate) const RECENT_LIMIT: usize = 10;
/// Max rows shown in one series view (legacy `.take(20)`).
pub(crate) const SERIES_LIMIT: usize = 20;

/// Stub feedback from the New Project button until the #106 dialog
/// lands (same wording the P1-08 placeholder carried).
const NEW_PROJECT_STUB_MESSAGE: &str = "New Project dialog arrives in a later issue.";

/// Which sidebar filter the project list shows. `Recent` is the
/// standalone recents list; `Series(name)` filters the series index
/// to one series. Mirrors the legacy `HomeSelection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeSelection {
    Recent,
    Series(SharedString),
}

/// Immutable snapshot of the two settings lists Home renders. Built
/// from the store on refresh; the entity stores it as retained state
/// so render never reads the store (or the disk) itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HomeSnapshot {
    recents: Vec<RecentProject>,
    series_items: Vec<TrackedProject>,
}

impl HomeSnapshot {
    pub(crate) fn new(recents: Vec<RecentProject>, series_items: Vec<TrackedProject>) -> Self {
        Self {
            recents,
            series_items,
        }
    }

    /// Read both lists from the settings store: recents from the
    /// in-memory settings value, the series index from disk via the
    /// one unified series service (#100).
    pub(crate) fn from_store() -> Self {
        Self {
            recents: easyscanlate_settings::get(|settings| settings.recent_projects.clone()),
            series_items: easyscanlate_settings::series::list_series(),
        }
    }

    pub(crate) fn recents(&self) -> &[RecentProject] {
        &self.recents
    }

    pub(crate) fn series_items(&self) -> &[TrackedProject] {
        &self.series_items
    }

    /// Distinct non-empty series names in the snapshot,
    /// most-recently-touched first (the sidebar order). Derived
    /// from the snapshot rows - the same derivation the legacy Home
    /// view used - because render works from the snapshot, not from
    /// a second disk read.
    pub(crate) fn series_names(&self) -> Vec<SharedString> {
        let mut seen = BTreeSet::new();
        let mut names = Vec::new();
        for item in &self.series_items {
            if let Some(name) = item.series.as_deref()
                && seen.insert(name.to_string())
            {
                names.push(SharedString::from(name.to_string()));
            }
        }
        names
    }

    /// Whether `path` is tracked anywhere in the snapshot (recents
    /// or the series index). Selection reconciliation keeps a
    /// selected path only while this holds.
    pub(crate) fn contains_path(&self, path: &str) -> bool {
        self.recents.iter().any(|recent| recent.path == path)
            || self.series_items.iter().any(|item| item.path == path)
    }

    /// The rows the list shows for `selection`, in display order,
    /// with sizes and relative times preformatted at snapshot-build
    /// time (never in render).
    pub(crate) fn visible_rows(&self, selection: &HomeSelection) -> Vec<ProjectRowData> {
        match selection {
            HomeSelection::Recent => self
                .recents
                .iter()
                .take(RECENT_LIMIT)
                .map(|recent| {
                    let series = self
                        .series_items
                        .iter()
                        .find(|item| item.path == recent.path)
                        .and_then(|item| item.series.clone());
                    self.row_data(&recent.path, &recent.name, series, recent.last_opened)
                })
                .collect(),
            HomeSelection::Series(name) => self
                .series_items
                .iter()
                .filter(|item| item.series.as_deref() == Some(name.as_ref()))
                .take(SERIES_LIMIT)
                .map(|item| {
                    self.row_data(
                        &item.path,
                        &item.name,
                        item.series.clone(),
                        item.last_opened,
                    )
                })
                .collect(),
        }
    }

    fn row_data(
        &self,
        path: &str,
        name: &str,
        series: Option<String>,
        last_opened: i64,
    ) -> ProjectRowData {
        ProjectRowData {
            path: SharedString::from(path.to_string()),
            name: SharedString::from(name.to_string()),
            size: file_size_display(path),
            series: series.map(SharedString::from),
            last_opened: SharedString::from(easyscanlate_settings::format_relative(last_opened)),
        }
    }
}

/// Boot maintenance, run on the background executor (plan section
/// 6.2): prune recents/series entries whose files are gone, then
/// backfill recents that predate the series index as standalone.
/// Mirrors the legacy boot task minus autosave GC, which has no GPUI
/// owner yet (the boot autosave sweep stays with its own issue).
/// Returns the post-maintenance snapshot for the foreground apply.
fn run_boot_maintenance() -> HomeSnapshot {
    easyscanlate_settings::prune_missing_recents();
    easyscanlate_settings::series::prune_missing_series();
    let store = easyscanlate_settings::series::load_series();
    let recents = easyscanlate_settings::get(|settings| settings.recent_projects.clone());
    for recent in recents.iter().rev() {
        if !store.items.iter().any(|item| item.path == recent.path) {
            easyscanlate_settings::series::touch_series(recent.path.clone(), None);
        }
    }
    HomeSnapshot::from_store()
}

/// Retained Home entity. See the module docs for the ownership and
/// snapshot lifecycle contract.
pub(crate) struct HomeView {
    snapshot: HomeSnapshot,
    selection: HomeSelection,
    selected_path: Option<SharedString>,
    /// Session-only collapse of the whole Series group (legacy
    /// `home_series_collapsed`); never persisted.
    series_collapsed: bool,
    /// Scroll owner for the project list column.
    list_scroll: ScrollHandle,
    /// Boot maintenance task, completing into `apply_snapshot`.
    /// Retained so dropping the entity cancels unfinished work.
    _maintenance_task: Option<Task<()>>,
}

impl HomeView {
    /// Construct with the first snapshot read from the store, then
    /// spawn boot maintenance (prune + backfill) on the background
    /// executor; its foreground completion reapplies the snapshot.
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let snapshot = HomeSnapshot::from_store();
        let maintenance_task = cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { run_boot_maintenance() })
                .await;
            _ = this.update(cx, |view, cx| {
                view.apply_snapshot(snapshot, cx);
            });
        });
        Self {
            snapshot,
            selection: HomeSelection::Recent,
            selected_path: None,
            series_collapsed: false,
            list_scroll: ScrollHandle::new(),
            _maintenance_task: Some(maintenance_task),
        }
    }

    /// Construct from an explicit snapshot with no maintenance task.
    /// Test seam (and any future caller that owns snapshot timing):
    /// proves refresh/reconcile behavior without touching the store.
    pub(crate) fn with_snapshot(snapshot: HomeSnapshot) -> Self {
        Self {
            snapshot,
            selection: HomeSelection::Recent,
            selected_path: None,
            series_collapsed: false,
            list_scroll: ScrollHandle::new(),
            _maintenance_task: None,
        }
    }

    pub(crate) fn snapshot(&self) -> &HomeSnapshot {
        &self.snapshot
    }

    pub(crate) fn selection(&self) -> &HomeSelection {
        &self.selection
    }

    pub(crate) fn selected_path(&self) -> Option<&SharedString> {
        self.selected_path.as_ref()
    }

    pub(crate) fn is_series_collapsed(&self) -> bool {
        self.series_collapsed
    }

    /// Re-read both snapshots from the settings store and apply
    /// them. The shell calls this on activation (switching to Home);
    /// it is also the foreground half of any future background-write
    /// completion that wants a fresh read instead of a carried
    /// snapshot. Notifies once iff the apply changed anything.
    pub(crate) fn refresh_snapshots(&mut self, cx: &mut Context<Self>) {
        let snapshot = HomeSnapshot::from_store();
        self.apply_snapshot(snapshot, cx);
    }

    /// Activation refresh: Home became the visible view, so its
    /// snapshots must reflect any store writes made while it was
    /// hidden (project opened/created elsewhere, series retagged).
    pub(crate) fn refresh_on_activation(&mut self, cx: &mut Context<Self>) {
        self.refresh_snapshots(cx);
    }

    /// Apply a snapshot (activation refresh or background
    /// maintenance completion) and reconcile retained selection
    /// against it. Notifies exactly once when the snapshot or the
    /// reconciliation changed anything; an identical snapshot is a
    /// no-op. Returns whether a notification was issued, which is
    /// also what the tests pin.
    pub(crate) fn apply_snapshot(
        &mut self,
        snapshot: HomeSnapshot,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = snapshot != self.snapshot;
        self.snapshot = snapshot;
        let reconciled = self.reconcile_selection();
        if changed || reconciled {
            cx.notify();
        }
        changed || reconciled
    }

    /// Drop retained selections the new snapshot no longer
    /// supports: a series filter whose series has no tracked
    /// projects falls back to Recent, and a selected path that is
    /// no longer tracked anywhere is cleared. Returns whether
    /// anything was dropped.
    fn reconcile_selection(&mut self) -> bool {
        let mut reconciled = false;
        if let HomeSelection::Series(name) = &self.selection
            && !self.snapshot.series_names().contains(name)
        {
            self.selection = HomeSelection::Recent;
            reconciled = true;
        }
        if let Some(path) = self.selected_path.clone()
            && !self.snapshot.contains_path(&path)
        {
            self.selected_path = None;
            reconciled = true;
        }
        reconciled
    }

    /// Select the Recent filter. Same-selection is a no-op (no
    /// notify); a change notifies once.
    pub(crate) fn select_recent(&mut self, cx: &mut Context<Self>) {
        if self.selection != HomeSelection::Recent {
            self.selection = HomeSelection::Recent;
            cx.notify();
        }
    }

    /// Select a series filter by name. Same-selection is a no-op.
    pub(crate) fn select_series(&mut self, name: SharedString, cx: &mut Context<Self>) {
        let next = HomeSelection::Series(name);
        if self.selection != next {
            self.selection = next;
            cx.notify();
        }
    }

    /// Toggle the Series group between expanded and collapsed.
    pub(crate) fn toggle_series_collapsed(&mut self, cx: &mut Context<Self>) {
        self.series_collapsed = !self.series_collapsed;
        cx.notify();
    }

    /// Record the clicked row's path as the selection. Re-clicking
    /// the already-selected row is a no-op. This is the whole row
    /// interaction in #104; opening is #105.
    pub(crate) fn select_project(&mut self, path: SharedString, cx: &mut Context<Self>) {
        if self.selected_path.as_ref() != Some(&path) {
            self.selected_path = Some(path);
            cx.notify();
        }
    }

    /// New Project intent seam. The #106 `NewProjectDialog` entity
    /// is the dialog this button opens; when it lands on main, this
    /// one handler creates/opens it (its `open` takes the invoking
    /// focus) and Home subscribes to its create request. Until then
    /// it pushes the placeholder stub notification through the
    /// window's single Root host, exactly as P1-08 did - no parallel
    /// dialog is built in Home.
    fn request_new_project(&self, window: &mut Window, cx: &mut App) {
        window.push_notification(NEW_PROJECT_STUB_MESSAGE, cx);
    }

    fn render_main_column(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.snapshot.visible_rows(&self.selection);
        let show_series = matches!(self.selection, HomeSelection::Recent);
        let title: SharedString = match &self.selection {
            HomeSelection::Recent => "Recent Projects".into(),
            HomeSelection::Series(name) => SharedString::from(format!("Series \u{2014} {name}")),
        };
        let body: AnyElement = if rows.is_empty() {
            HomeEmptyState::for_selection(&self.selection).into_any_element()
        } else {
            let selected_path = self.selected_path.clone();
            let mut row_elements: Vec<ProjectRow> = Vec::with_capacity(rows.len());
            for row in rows {
                let is_selected = selected_path.as_ref() == Some(&row.path);
                let path = row.path.clone();
                let on_click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> = Rc::new(
                    cx.listener(move |this, _event, _window, cx| {
                        this.select_project(path.clone(), cx);
                    }),
                );
                row_elements.push(ProjectRow::new(row, is_selected, show_series, on_click));
            }
            div()
                .id("home-project-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_1()
                .overflow_y_scroll()
                .track_scroll(&self.list_scroll)
                .children(row_elements)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_3()
            .p_4()
            .child(div().text_xl().text_color(theme.foreground).child(title))
            .child(ProjectListHeader::new(show_series))
            .child(body)
    }
}

impl Render for HomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_select_recent: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
            Rc::new(cx.listener(|this, _event, _window, cx| {
                this.select_recent(cx);
            }));
        // One handler per series item, each capturing its name
        // (the rows.rs per-row pattern): `cx.listener` carries a
        // single event type, so the name cannot ride the event.
        let series_items: Vec<(SharedString, Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>)> =
            self.snapshot
                .series_names()
                .into_iter()
                .map(|name| {
                    let item_name = name.clone();
                    let handler: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> = Rc::new(
                        cx.listener(move |this, _event, _window, cx| {
                            this.select_series(name.clone(), cx);
                        }),
                    );
                    (item_name, handler)
                })
                .collect();
        let on_toggle_series: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
            Rc::new(cx.listener(|this, _event, _window, cx| {
                this.toggle_series_collapsed(cx);
            }));
        let on_new_project: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
            Rc::new(cx.listener(|this, _event, window, cx| {
                this.request_new_project(window, cx);
            }));
        div()
            .flex()
            .items_stretch()
            .size_full()
            .child(HomeSidebar::new(
                self.snapshot.recents().len(),
                series_items,
                self.selection.clone(),
                self.series_collapsed,
                on_select_recent,
                on_toggle_series,
                on_new_project,
            ))
            .child(self.render_main_column(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HomeSelection, HomeSnapshot, HomeView, RECENT_LIMIT, SERIES_LIMIT,
    };
    use easyscanlate_settings::RecentProject;
    use easyscanlate_settings::series::TrackedProject;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};

    fn recent(path: &str, last_opened: i64) -> RecentProject {
        RecentProject {
            path: path.to_string(),
            name: std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string()),
            last_opened,
        }
    }

    fn tracked(path: &str, series: Option<&str>, last_opened: i64) -> TrackedProject {
        TrackedProject {
            path: path.to_string(),
            name: std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string()),
            series: series.map(|name| name.to_string()),
            last_opened,
        }
    }

    fn sample_snapshot() -> HomeSnapshot {
        HomeSnapshot::new(
            vec![
                recent("C:/books/zeta.mmtl", 300),
                recent("C:/books/alpha.mmtl", 200),
                recent("C:/books/solo.mmtl", 100),
            ],
            vec![
                tracked("C:/books/zeta.mmtl", Some("B Series"), 300),
                tracked("C:/books/alpha.mmtl", Some("A Series"), 200),
                tracked("C:/books/solo.mmtl", None, 100),
                tracked("C:/books/zeta-2.mmtl", Some("B Series"), 250),
            ],
        )
    }

    #[test]
    fn recent_rows_use_store_order_and_series_lookup() {
        let snapshot = sample_snapshot();
        let rows = snapshot.visible_rows(&HomeSelection::Recent);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].path.as_ref(), "C:/books/zeta.mmtl");
        assert_eq!(rows[0].series.as_deref(), Some("B Series"));
        assert_eq!(rows[2].series, None, "standalone recent has no series");
        // Sizes fall back to the em dash for missing files (CI paths
        // do not exist), never a panic or a zero.
        assert_eq!(rows[0].size.as_ref(), "\u{2014}");
    }

    #[test]
    fn series_rows_filter_by_name_in_index_order() {
        let snapshot = sample_snapshot();
        let rows = snapshot.visible_rows(&HomeSelection::Series("B Series".into()));
        let paths: Vec<&str> = rows.iter().map(|row| row.path.as_ref()).collect();
        assert_eq!(paths, ["C:/books/zeta.mmtl", "C:/books/zeta-2.mmtl"]);
    }

    #[test]
    fn visible_rows_respect_legacy_caps() {
        let recents: Vec<RecentProject> = (0..RECENT_LIMIT + 5)
            .map(|ix| recent(&format!("C:/books/p{ix}.mmtl"), ix as i64))
            .collect();
        let items: Vec<TrackedProject> = (0..SERIES_LIMIT + 5)
            .map(|ix| tracked(&format!("C:/books/s{ix}.mmtl"), Some("S"), ix as i64))
            .collect();
        let snapshot = HomeSnapshot::new(recents, items);
        assert_eq!(snapshot.visible_rows(&HomeSelection::Recent).len(), RECENT_LIMIT);
        assert_eq!(
            snapshot.visible_rows(&HomeSelection::Series("S".into())).len(),
            SERIES_LIMIT
        );
    }

    #[test]
    fn series_names_dedupe_most_recent_first() {
        assert_eq!(
            sample_snapshot().series_names(),
            vec![
                gpui_kit::SharedString::from("B Series"),
                gpui_kit::SharedString::from("A Series"),
            ]
        );
        assert!(HomeSnapshot::default().series_names().is_empty());
    }

    #[test]
    fn empty_snapshot_has_no_rows_for_either_selection() {
        let snapshot = HomeSnapshot::default();
        assert!(snapshot.visible_rows(&HomeSelection::Recent).is_empty());
        assert!(snapshot.visible_rows(&HomeSelection::Series("Solo".into())).is_empty());
    }

    /// Snapshot refresh and stable path identity (acceptance): an
    /// identical snapshot is a no-op, a reordered snapshot keeps the
    /// selected path selected (identity is the path, not the index),
    /// a series filter whose series vanished falls back to Recent,
    /// and a selected path that disappears is cleared.
    #[gpui_kit::test]
    fn snapshot_refresh_reconciles_selection_by_path(cx: &mut TestAppContext) {
        let view = cx.new(|_| HomeView::with_snapshot(sample_snapshot()));

        // Select a project and a series filter by their identities.
        view.update(cx, |home, cx| {
            home.select_project("C:/books/alpha.mmtl".into(), cx);
            home.select_series("A Series".into(), cx);
        });

        // Identical snapshot: no change, no notify decision.
        let changed = view.update(cx, |home, cx| home.apply_snapshot(sample_snapshot(), cx));
        assert!(!changed);
        assert_eq!(view.read_with(cx, |home, _| home.selected_path().cloned()), Some("C:/books/alpha.mmtl".into()));
        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Series("A Series".into())
        );

        // Reordered snapshot (alpha moved): the path is still
        // selected and the series filter still resolves - identity
        // followed the path through the reorder.
        let reordered = HomeSnapshot::new(
            vec![
                recent("C:/books/alpha.mmtl", 400),
                recent("C:/books/zeta.mmtl", 300),
                recent("C:/books/solo.mmtl", 100),
            ],
            vec![
                tracked("C:/books/alpha.mmtl", Some("A Series"), 400),
                tracked("C:/books/zeta.mmtl", Some("B Series"), 300),
                tracked("C:/books/solo.mmtl", None, 100),
            ],
        );
        let changed = view.update(cx, |home, cx| home.apply_snapshot(reordered, cx));
        assert!(changed, "the snapshot itself changed");
        assert_eq!(view.read_with(cx, |home, _| home.selected_path().cloned()), Some("C:/books/alpha.mmtl".into()));
        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Series("A Series".into())
        );

        // The series vanishes and the selected path is untracked:
        // both fall back/clear in the same apply.
        let shrunk = HomeSnapshot::new(
            vec![recent("C:/books/zeta.mmtl", 300)],
            vec![tracked("C:/books/zeta.mmtl", Some("B Series"), 300)],
        );
        let changed = view.update(cx, |home, cx| home.apply_snapshot(shrunk, cx));
        assert!(changed);
        assert_eq!(view.read_with(cx, |home, _| home.selection().clone()), HomeSelection::Recent);
        assert_eq!(view.read_with(cx, |home, _| home.selected_path().cloned()), None);
    }

    #[gpui_kit::test]
    fn empty_home_renders_without_panicking(cx: &mut TestAppContext) {
        // Production init first so theme tokens exist (shell test
        // precedent); the empty snapshot proves the empty state
        // renders - no recents, no series, no rows.
        cx.update(crate::bootstrap::init_app);
        let (view, cx) = cx.add_window_view(|_window, _cx| HomeView::with_snapshot(HomeSnapshot::default()));
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Recent
        );
        assert!(view.read_with(cx, |home, _| home.snapshot().visible_rows(home.selection())).is_empty());
    }

    #[gpui_kit::test]
    fn populated_home_renders_sidebar_and_rows(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, cx) = cx.add_window_view(|_window, _cx| HomeView::with_snapshot(sample_snapshot()));
        cx.update(|window, cx| window.render_frame(cx));
    }
}