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
//! Interactions (#105, P3-02) extend the #104 rows rather than
//! replacing them: one mouse-down counting helper (owned here,
//! reused by every row) splits single-click select from
//! double-click open, the kit context menu dispatches Open /
//! Remove from recents / Reveal in Explorer / Copy path to the
//! methods below, and a retained focus model (root handle plus
//! one handle per row path) drives full keyboard traversal over
//! sidebar and list (see `interactions.rs` for the pure model).
//! Open emits `HomeEvent::OpenProject` - the editor consuming it
//! is Phase 4 - and validates the path with a Root notification
//! on failure. The New Project footer button emits
//! `HomeEvent::NewProject` (#251): the shell owns the retained
//! #106 `NewProjectDialog`, the create flow that builds and saves
//! the project, and the document tab it opens. Home keeps the
//! invoking focus handle (`new_project_focus`) so the dialog can
//! restore it on cancel. No parallel dialog or project creation
//! is built here.
//!
//! List bounds are the legacy ones: Recent shows at most
//! `RECENT_LIMIT` rows (the settings store itself caps recents at
//! 10) and a series view at most `SERIES_LIMIT`. Both are small and
//! bounded, so the rows render in one scrollable column owned by
//! this entity's `ScrollHandle` instead of a virtualized list
//! (guide: virtualize only unbounded collections); #105 can revisit
//! if the caps ever grow.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::*;

use easyscanlate_settings::RecentProject;
use easyscanlate_settings::series::TrackedProject;

use super::interactions::{
    ClickCounter, FocusMove, HomeEvent, HomeFocusTarget, PressKind, focus_stops, move_in_stops,
    project_display_name, reveal_in_explorer, selection_stop, snapshot_without_path,
};
use super::rows::{
    HomeEmptyState, ProjectListHeader, ProjectRow, ProjectRowData, ProjectRowHandlers,
    RowClickHandler, RowMouseDownHandler, file_size_display,
};
use super::series_cell::{SeriesCell, SeriesCellEvent};
use super::sidebar::HomeSidebar;
use super::states::{HomeErrorState, HomeListState, HomeLoadingState};
use crate::features::project::commands::OpenProject;
use crate::shell::theme::{design_rems, panel_bg, panel_hover, panel_muted, panel_text};

/// Max rows shown in the Recent view (legacy `.take(10)`; the store
/// caps recents at the same bound).
pub(crate) const RECENT_LIMIT: usize = 10;
/// Max rows shown in one series view (legacy `.take(20)`).
pub(crate) const SERIES_LIMIT: usize = 20;

/// Stable id of the HomeView root region, which carries the
/// retained root focus handle and the key handler.
pub(crate) const HOME_VIEW_ID: &str = "home-view";

/// Key context of the Home surface root (issue #252): Ctrl+O
/// dispatches the shared `OpenProject` Action here while focus is
/// anywhere inside Home, so the command does not need an editor.
pub(crate) const HOME_KEY_CONTEXT: &str = "Home";

/// Home content padding, legacy frame parity (HM-04): the Iced shell
/// insets the Home view by the 10px `OUTER_PADDING`
/// (`ui/src/shell/mod.rs:22`; `ui/src/layout.rs:31`) on top of the
/// view's own 16px card padding (`ui/src/home.rs:653`), so the
/// sidebar and list cards sit 26px from the window edge.
const HOME_PADDING: Rems = design_rems(26.);

/// Stable id and debug selector of the inline new-series editor row
/// (HM-01, #333).
const SERIES_EDITOR_ID: &str = "home-series-editor";
pub(crate) const SERIES_EDITOR_SELECTOR: &str = "home-series-editor";

/// Stable debug selectors of the project list's scroll viewport and its
/// scrollbar overlay (HM-05, #338): Iced wrapped the list in an embedded
/// scrollable, so the viewport kept a visible bar.
pub(crate) const HOME_LIST_SCROLL_SELECTOR: &str = "home-project-list";
pub(crate) const HOME_LIST_SCROLLBAR_SELECTOR: &str = "home-project-list-scrollbar";

/// The Open Project picker, returning the chosen `.mmtl` path.
/// Production awaits the native dialog; tests inject a scripted
/// result through the same seam (no native dialog in CI).
pub(crate) type ProjectPicker =
    Rc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<PathBuf>> + 'static>>>;

/// Native Open Project dialog: the legacy `.mmtl` filter, returning
/// the picked path. Boxed so `request_open_project` can await either
/// this or a test script.
fn native_project_picker() -> ProjectPicker {
    Rc::new(move || -> Pin<Box<dyn Future<Output = Option<PathBuf>>>> {
        Box::pin(async {
            rfd::AsyncFileDialog::new()
                .add_filter("Manga Translation (.mmtl)", &["mmtl"])
                .pick_file()
                .await
                .map(|file| file.path().to_path_buf())
        })
    })
}

/// Test seam for the picker: an immediate, scripted result. Lives
/// here so Home and shell tests share one picker contract.
#[cfg(test)]
pub(crate) fn picker_returning(path: PathBuf) -> ProjectPicker {
    Rc::new(move || -> Pin<Box<dyn Future<Output = Option<PathBuf>>>> {
        let path = path.clone();
        Box::pin(async move { Some(path) })
    })
}

/// Assigns (or clears) a project's series in the settings series index
/// and returns the normalized series. Production is the one settings
/// service call; tests inject a normalize-only seam so they never write
/// the real index (same pattern as [`ProjectPicker`]).
pub(crate) type SeriesAssigner = Rc<dyn Fn(&str, Option<String>) -> Option<String>>;

/// Production series writer: retag the path in the unified series
/// index through the settings service (issue #100).
fn settings_series_assigner() -> SeriesAssigner {
    Rc::new(|path, series| easyscanlate_settings::series::assign_series(path, series))
}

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

    /// Distinct project display names (file stems), in snapshot
    /// order. The New Project dialog's duplicate-name validation
    /// compares typed names against this list (#251).
    pub(crate) fn project_names(&self) -> Vec<SharedString> {
        let mut seen = BTreeSet::new();
        let mut names = Vec::new();
        for name in self
            .recents
            .iter()
            .map(|recent| recent.name.as_str())
            .chain(self.series_items.iter().map(|item| item.name.as_str()))
        {
            let stem = Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(name)
                .trim();
            if !stem.is_empty() && seen.insert(stem.to_lowercase()) {
                names.push(SharedString::from(stem.to_string()));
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

    /// The snapshot with `path` retagged to `series` (`None` =
    /// standalone). An untracked path is inserted at the front, exactly
    /// like the settings service's `assign_to`, so the Home row and the
    /// sidebar see the reassignment without a second disk read. The
    /// caller owns the store write; this is the in-memory half shared
    /// by production and tests.
    pub(crate) fn with_series(&self, path: &str, series: Option<String>) -> Self {
        let mut series_items = self.series_items.clone();
        if let Some(item) = series_items.iter_mut().find(|item| item.path == path) {
            item.series = series;
        } else {
            series_items.insert(
                0,
                TrackedProject {
                    path: path.to_string(),
                    name: project_display_name(path).to_string(),
                    series,
                    last_opened: easyscanlate_settings::now_unix_secs(),
                },
            );
        }
        Self {
            recents: self.recents.clone(),
            series_items,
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

/// Background snapshot load for explicit reloads (#105): the
/// reload half of the `HomeListState` machine. The settings
/// store read is infallible today, so this returns `Ok`; the
/// `Result` keeps the failure branch real - a future fallible
/// store read surfaces as the recoverable `Failed` state
/// instead of a panic or a silently empty list.
fn load_snapshot_background() -> Result<HomeSnapshot, SharedString> {
    Ok(HomeSnapshot::from_store())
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
    /// Scroll owner for the sidebar navigation column.
    sidebar_scroll: ScrollHandle,
    /// Root focus handle for the whole Home surface (tab stop):
    /// keyboard traversal starts here when no row is focused,
    /// and sidebar stops keep focus on it (guide: retain the
    /// `FocusHandle` in the entity that owns keyboard
    /// interaction).
    focus_handle: FocusHandle,
    /// Tracked focus handle of the sidebar New Project button.
    /// Retained so the shell can pass the invoking control to
    /// `NewProjectDialog::open` and the dialog restores it on
    /// cancel (#251).
    new_project_focus: FocusHandle,
    /// One focus handle per project path, created lazily in
    /// render and pruned to the visible rows: a focused row is a
    /// real GPUI focus target, so Shift+F10 and key bubbling
    /// behave, and its ring renders from `is_focused`.
    row_focus_handles: HashMap<SharedString, FocusHandle>,
    /// Current keyboard traversal stop, by identity. Distinct
    /// from selection (guide terminology): arrows move it and
    /// apply the stop, mouse clicks move window focus to the
    /// clicked row, and snapshot refreshes reconcile it.
    focus_target: Option<HomeFocusTarget>,
    /// Loading/ready/failed list state (#105, see `states.rs`).
    list_state: HomeListState,
    /// The one mouse-down counter shared by every row.
    click_counter: ClickCounter,
    /// Boot maintenance / reload task, completing into the
    /// snapshot apply paths. Retained so dropping the entity
    /// cancels unfinished work.
    _background_task: Option<Task<()>>,
    /// Open Project picker task, separate from the snapshot load so
    /// browsing for a file cannot cancel an in-flight refresh.
    _open_project_task: Option<Task<()>>,
    /// Picker behind Open Project and Ctrl+O (issue #252): the
    /// native dialog in production, scripted in tests.
    project_picker: ProjectPicker,
    /// One retained Series dropdown cell per visible project path
    /// (HM-01, #333). Created in render on first use, pruned with the
    /// rows, and kept across frames so an open menu and its search
    /// survive re-renders. The parallel map holds the event
    /// subscriptions; dropping a cell drops its subscription.
    series_cells: HashMap<SharedString, Entity<SeriesCell>>,
    series_cell_subscriptions: HashMap<SharedString, Subscription>,
    /// Path whose inline new-series editor is open under its row
    /// (legacy `home_series_creating`), and the editor's retained
    /// input + validation error. One editor exists at a time.
    series_creating: Option<SharedString>,
    series_input: Option<Entity<InputState>>,
    _series_input_subscription: Option<Subscription>,
    /// Focus the editor input on the first frame that draws it. The
    /// footer's combobox close restores its own focus, so the focus
    /// must be applied after the editor is in the tree.
    series_focus_pending: bool,
    series_error: Option<SharedString>,
    /// Writer behind a Series cell change: the settings series service
    /// in production, a normalize-only seam in tests.
    series_assigner: SeriesAssigner,
}

impl EventEmitter<HomeEvent> for HomeView {}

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
                view.finish_loading(snapshot, cx);
            });
        });
        Self {
            snapshot,
            selection: HomeSelection::Recent,
            selected_path: None,
            series_collapsed: false,
            list_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle().tab_stop(true),
            new_project_focus: cx.focus_handle(),
            row_focus_handles: HashMap::new(),
            focus_target: None,
            list_state: HomeListState::Loading,
            click_counter: ClickCounter::default(),
            _background_task: Some(maintenance_task),
            _open_project_task: None,
            project_picker: native_project_picker(),
            series_cells: HashMap::new(),
            series_cell_subscriptions: HashMap::new(),
            series_creating: None,
            series_input: None,
            _series_input_subscription: None,
            series_focus_pending: false,
            series_error: None,
            series_assigner: settings_series_assigner(),
        }
    }

    /// Construct from an explicit snapshot with no maintenance task.
    /// Test seam (and any future caller that owns snapshot timing):
    /// proves refresh/reconcile behavior without touching the store.
    /// Takes the app only to create the retained focus handle
    /// alongside the list state; the snapshot arrives `Ready`.
    #[cfg(test)]
    pub(crate) fn with_snapshot(snapshot: HomeSnapshot, cx: &App) -> Self {
        Self {
            snapshot,
            selection: HomeSelection::Recent,
            selected_path: None,
            series_collapsed: false,
            list_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle().tab_stop(true),
            new_project_focus: cx.focus_handle(),
            row_focus_handles: HashMap::new(),
            focus_target: None,
            list_state: HomeListState::Ready,
            click_counter: ClickCounter::default(),
            _background_task: None,
            _open_project_task: None,
            project_picker: native_project_picker(),
            series_cells: HashMap::new(),
            series_cell_subscriptions: HashMap::new(),
            series_creating: None,
            series_input: None,
            _series_input_subscription: None,
            series_focus_pending: false,
            series_error: None,
            series_assigner: settings_series_assigner(),
        }
    }

    /// Replace the Open Project picker (test seam). Production keeps
    /// the native dialog from `native_project_picker`.
    #[cfg(test)]
    pub(crate) fn set_project_picker(&mut self, picker: ProjectPicker) {
        self.project_picker = picker;
    }

    /// Replace the Series cell writer (test seam). Production keeps
    /// the settings series service from `settings_series_assigner`, so
    /// tests never write the real series index.
    #[cfg(test)]
    pub(crate) fn set_series_assigner(&mut self, assigner: SeriesAssigner) {
        self.series_assigner = assigner;
    }

    /// The inline new-series editor's validation error, if any
    /// (HM-01 test seam).
    #[cfg(test)]
    pub(crate) fn series_error(&self) -> Option<&SharedString> {
        self.series_error.as_ref()
    }

    /// The retained inline new-series input (HM-01 test seam).
    #[cfg(test)]
    pub(crate) fn series_input_handle(&self) -> Option<Entity<InputState>> {
        self.series_input.clone()
    }

    /// Ctrl+O from Home and the native File > Open Project item while
    /// Home holds focus (issue #252): the editor's `OpenProject`
    /// Action, dispatched into Home's picker instead of an editor
    /// model. The picked result still enters the shell through
    /// `HomeEvent::OpenProject`.
    pub(crate) fn on_action_open_project(
        &mut self,
        _: &OpenProject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_open_project(cx);
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> &HomeSnapshot {
        &self.snapshot
    }

    #[cfg(test)]
    pub(crate) fn selection(&self) -> &HomeSelection {
        &self.selection
    }

    #[cfg(test)]
    pub(crate) fn selected_path(&self) -> Option<&SharedString> {
        self.selected_path.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn focus_target(&self) -> Option<&HomeFocusTarget> {
        self.focus_target.as_ref()
    }

    /// The tracked New Project button handle; the shell passes it
    /// to `NewProjectDialog::open` as the invoking control (#251).
    pub(crate) fn new_project_focus(&self) -> &FocusHandle {
        &self.new_project_focus
    }

    #[cfg(test)]
    pub(crate) fn list_state(&self) -> &HomeListState {
        &self.list_state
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

    /// Settle a completed background load: the state leaves
    /// `Loading` for `Ready` and the snapshot applies through
    /// the one apply path. Notifies once when either the state
    /// or the snapshot/selection actually changed.
    fn finish_loading(&mut self, snapshot: HomeSnapshot, cx: &mut Context<Self>) -> bool {
        let was_loading = self.list_state.is_loading();
        self.list_state = HomeListState::Ready;
        let changed = self.apply_snapshot(snapshot, cx);
        if was_loading && !changed {
            cx.notify();
        }
        changed || was_loading
    }

    /// Reload both snapshots on the background executor,
    /// entering the explicit `Loading` state first. A failed
    /// load lands in `Failed` (rendered with Retry); a
    /// successful one settles through `finish_loading`. No-op
    /// while a load is already in flight. This is also the
    /// error state's recovery path.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.list_state.is_loading() {
            return;
        }
        self.list_state = HomeListState::Loading;
        cx.notify();
        self._background_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_snapshot_background() })
                .await;
            _ = this.update(cx, |view, cx| match result {
                Ok(snapshot) => {
                    view.finish_loading(snapshot, cx);
                }
                Err(message) => {
                    view.list_state = HomeListState::Failed(message);
                    cx.notify();
                }
            });
        }));
    }

    /// Retry after a failed load: exactly `reload`, named for
    /// the error state's button.
    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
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
        let focus_reconciled = self.reconcile_focus_target();
        if changed || reconciled || focus_reconciled {
            cx.notify();
        }
        changed || reconciled || focus_reconciled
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

    /// Set the sidebar filter without notifying; returns whether
    /// it changed. The keyboard path batches this with the focus
    /// move into one notify; the public selectors notify after.
    fn set_selection(&mut self, next: HomeSelection) -> bool {
        if self.selection == next {
            false
        } else {
            self.selection = next;
            true
        }
    }

    /// Set the selected project path without notifying.
    fn set_selected_path(&mut self, next: Option<SharedString>) -> bool {
        if self.selected_path == next {
            false
        } else {
            self.selected_path = next;
            true
        }
    }

    /// Set the keyboard focus target without notifying.
    fn set_focus_target(&mut self, next: Option<HomeFocusTarget>) -> bool {
        if self.focus_target == next {
            false
        } else {
            self.focus_target = next;
            true
        }
    }

    /// Reconcile the focus target after the sidebar filter
    /// changed: a row focus survives only while its row is
    /// visible under the new filter; anything else follows the
    /// selection to its stop. Returns whether focus changed.
    fn focus_after_selection_change(&mut self) -> bool {
        match &self.focus_target {
            Some(HomeFocusTarget::Project(path)) => {
                let rows = self.snapshot.visible_rows(&self.selection);
                if rows.iter().any(|row| &row.path == path) {
                    false
                } else {
                    self.set_focus_target(Some(selection_stop(
                        &self.selection,
                        self.series_collapsed,
                    )))
                }
            }
            _ => self.set_focus_target(Some(selection_stop(
                &self.selection,
                self.series_collapsed,
            ))),
        }
    }

    /// Drop a focus target the current stops no longer contain
    /// (its series vanished, its row left the filtered list, the
    /// group collapsed over it) back to the selection stop.
    /// Returns whether anything was dropped.
    fn reconcile_focus_target(&mut self) -> bool {
        let Some(target) = self.focus_target.clone() else {
            return false;
        };
        let rows = self.snapshot.visible_rows(&self.selection);
        let stops = focus_stops(&self.snapshot, self.series_collapsed, &rows);
        if stops.contains(&target) {
            return false;
        }
        self.set_focus_target(Some(selection_stop(
            &self.selection,
            self.series_collapsed,
        )))
    }

    /// Select the Recent filter. Same-selection is a no-op (no
    /// notify); a change notifies once.
    pub(crate) fn select_recent(&mut self, cx: &mut Context<Self>) {
        let changed = self.set_selection(HomeSelection::Recent);
        let focus_changed = self.focus_after_selection_change();
        if changed || focus_changed {
            cx.notify();
        }
    }

    /// Select a series filter by name. Same-selection only
    /// reconciles focus (a mouse re-click keeps keyboard focus
    /// where the traversal left it when still valid).
    pub(crate) fn select_series(&mut self, name: SharedString, cx: &mut Context<Self>) {
        let changed = self.set_selection(HomeSelection::Series(name));
        let focus_changed = self.focus_after_selection_change();
        if changed || focus_changed {
            cx.notify();
        }
    }

    /// Toggle the Series group between expanded and collapsed.
    /// A series-item focus folds back to the group header stop
    /// when the group collapses over it.
    pub(crate) fn toggle_series_collapsed(&mut self, cx: &mut Context<Self>) {
        self.series_collapsed = !self.series_collapsed;
        if self.series_collapsed
            && matches!(self.focus_target, Some(HomeFocusTarget::Series(_)))
        {
            self.set_focus_target(Some(HomeFocusTarget::SeriesGroup));
        }
        cx.notify();
    }

    /// Record a row's path as the selection and the keyboard
    /// focus target. Re-selecting the already-selected row is a
    /// no-op apart from the focus move.
    pub(crate) fn select_project(&mut self, path: SharedString, cx: &mut Context<Self>) {
        let changed = self.set_selected_path(Some(path.clone()));
        let focus_changed =
            self.set_focus_target(Some(HomeFocusTarget::Project(path)));
        if changed || focus_changed {
            cx.notify();
        }
    }

    /// Focus the row at `path`, creating its retained focus
    /// handle on first use. Handles are pruned to the visible
    /// rows in render, so this map stays bounded by the list.
    fn focus_row(&mut self, path: SharedString, window: &mut Window, cx: &mut App) {
        let handle = self
            .row_focus_handles
            .entry(path)
            .or_insert_with(|| cx.focus_handle());
        handle.focus(window, cx);
    }

    /// One left press on a row (#105): classify it through the
    /// shared counting helper, focus and select the row, and on
    /// a double press open it. The platform click count counts
    /// as a double even when the wall-clock helper disagrees.
    pub(crate) fn handle_row_mouse_down(
        &mut self,
        path: SharedString,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Legacy handle_project_click: a row press dismisses an open
        // inline series editor.
        self.series_creating = None;
        self.series_error = None;
        let press = self.click_counter.record(path.clone(), Instant::now());
        self.focus_row(path.clone(), window, cx);
        self.select_project(path.clone(), cx);
        if press == PressKind::Double || event.click_count >= 2 {
            self.click_counter.reset();
            self.open_project(path, window, cx);
        }
    }

    /// Open core, window-free so tests can drive it: a tracked
    /// path that exists on disk selects, emits
    /// `HomeEvent::OpenProject` for the future editor, and
    /// returns true. A missing file returns false and emits
    /// nothing.
    pub(crate) fn open_project_path(
        &mut self,
        path: &SharedString,
        cx: &mut Context<Self>,
    ) -> bool {
        if !Path::new(path.as_ref()).exists() {
            return false;
        }
        self.select_project(path.clone(), cx);
        cx.emit(HomeEvent::OpenProject(path.clone()));
        true
    }

    /// Open a project from a row press or the context menu:
    /// validate, emit the open event, and confirm through the
    /// Root notifications. A missing file is an error
    /// notification (the row stays; boot pruning will drop the
    /// stale entry on the next launch).
    pub(crate) fn open_project(
        &mut self,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !Path::new(path.as_ref()).exists() {
            window.push_notification(
                Notification::error(format!(
                    "Couldn't open {}: file not found.",
                    project_display_name(path.as_ref())
                )),
                cx,
            );
            return false;
        }
        if self.open_project_path(&path, cx) {
            window.push_notification(
                Notification::success(format!(
                    "Opening {}",
                    project_display_name(path.as_ref())
                )),
                cx,
            );
            true
        } else {
            false
        }
    }

    /// Remove a project from Home's lists (#105 context-menu
    /// action): drop its recent entry and its series-index row
    /// in the settings store, then apply the filtered snapshot
    /// locally so selection and focus reconcile through the one
    /// apply path. The `.mmtl` file itself is never touched.
    /// A store write failure surfaces as an error notification
    /// and leaves the lists untouched.
    pub(crate) fn remove_from_recents(
        &mut self,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Err(error) = easyscanlate_settings::modify(|settings| {
            settings
                .recent_projects
                .retain(|recent| recent.path != path.as_ref());
        }) {
            window.push_notification(
                Notification::error(format!(
                    "Couldn't remove {} from recents: {error}",
                    project_display_name(path.as_ref())
                )),
                cx,
            );
            return false;
        }
        easyscanlate_settings::series::remove_series_path(path.as_ref());
        self.remove_path_local(&path, cx);
        window.push_notification(
            Notification::success(format!(
                "Removed {} from recents",
                project_display_name(path.as_ref())
            )),
            cx,
        );
        true
    }

    /// Apply a removal to the retained snapshot without touching
    /// the store (the window-free core of `remove_from_recents`,
    /// and what tests drive): forgets the click pair, filters
    /// both lists, and reconciles selection/focus. Returns
    /// whether the apply notified.
    pub(crate) fn remove_path_local(
        &mut self,
        path: &SharedString,
        cx: &mut Context<Self>,
    ) -> bool {
        self.click_counter.clear_if(path.as_ref());
        let snapshot = snapshot_without_path(&self.snapshot, path.as_ref());
        self.apply_snapshot(snapshot, cx)
    }

    /// Apply a Series cell selection (HM-01, #333): write the series
    /// index through the one settings service, apply the retained
    /// snapshot locally, and report the change to the shell so it can
    /// retag an open document or persist a closed project's `.mmtl`.
    /// Returns whether the local snapshot apply notified.
    pub(crate) fn apply_series_change(
        &mut self,
        path: SharedString,
        series: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let series = (self.series_assigner)(path.as_ref(), series);
        self.apply_series_local(&path, series, cx)
    }

    /// Window-free core of [`Self::apply_series_change`]: retag the
    /// snapshot, reconcile selection/focus through the one apply path,
    /// close any inline editor, and emit [`HomeEvent::SeriesChanged`].
    /// `series` is already normalized (the settings service's output).
    /// Production writes the index before this; tests drive it alone.
    pub(crate) fn apply_series_local(
        &mut self,
        path: &SharedString,
        series: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        // Legacy handle_series_changed: a series change consumes any
        // pending double-click pair so the next row press starts fresh.
        self.click_counter.reset();
        let editing_closed = self.series_creating.take().is_some();
        let error_cleared = self.series_error.take().is_some();
        let editor_closed = editing_closed || error_cleared;
        let snapshot = self.snapshot.with_series(path.as_ref(), series.clone());
        let changed = self.apply_snapshot(snapshot, cx);
        cx.emit(HomeEvent::SeriesChanged {
            path: path.clone(),
            series,
        });
        if editor_closed {
            cx.notify();
        }
        changed
    }

    /// Open the inline new-series editor under `path` (legacy
    /// `HomeSeriesCreateStart`), clearing any draft and focusing the
    /// retained name input. The editor and input are created once and
    /// reused for every row.
    pub(crate) fn start_series_create(
        &mut self,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.click_counter.reset();
        self.ensure_series_input(window, cx);
        let Some(input) = self.series_input.clone() else {
            return;
        };
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.series_creating = Some(path);
        self.series_error = None;
        // The footer's combobox close restores focus to its trigger,
        // so the editor claims focus on the first frame that draws it
        // (render_series_editor), after that restore has run.
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.series_focus_pending = true;
        cx.notify();
    }

    /// Confirm the inline name (Enter or Add): normalize through the
    /// settings service, then assign it exactly like a dropdown pick.
    /// A blank name keeps the editor open with an error (the one
    /// deliberate deviation from legacy, which silently ignored it;
    /// the New Project picker surfaces the same feedback).
    pub(crate) fn confirm_series_create(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.series_creating.clone() else {
            return;
        };
        let Some(input) = self.series_input.clone() else {
            return;
        };
        let draft = input.read(cx).value().to_string();
        let Some(name) = easyscanlate_settings::series::create_series_name(&draft) else {
            self.set_series_error(SharedString::from("Enter a new series name."), cx);
            input.read(cx).focus_handle(cx).focus(window, cx);
            return;
        };
        self.close_series_editor(window, cx);
        self.apply_series_change(path.clone(), Some(name), cx);
        self.focus_row(path, window, cx);
    }

    /// Discard the inline draft and keep the rows' series as they were
    /// (legacy `HomeSeriesCancel`).
    pub(crate) fn cancel_series_create(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.series_creating.clone() else {
            return;
        };
        self.close_series_editor(window, cx);
        self.focus_row(path, window, cx);
    }

    /// Close the inline editor, clear its draft and error, and notify.
    fn close_series_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.series_creating = None;
        self.series_focus_pending = false;
        self.series_error = None;
        if let Some(input) = &self.series_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Create the retained editor input exactly once. Its Change event
    /// clears a stale error; Enter confirms, matching the legacy
    /// text-input submit.
    fn ensure_series_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.series_input.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("New series name\u{2026}")
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _input, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm_series_create(window, cx),
                InputEvent::Change => this.clear_series_error(cx),
                _ => {}
            },
        );
        self.series_input = Some(input);
        self._series_input_subscription = Some(subscription);
    }

    fn set_series_error(&mut self, error: SharedString, cx: &mut Context<Self>) {
        if self.series_error.as_ref() != Some(&error) {
            self.series_error = Some(error);
            cx.notify();
        }
    }

    fn clear_series_error(&mut self, cx: &mut Context<Self>) {
        if self.series_error.take().is_some() {
            cx.notify();
        }
    }

    /// Reveal a project path in the file manager (context-menu
    /// action). Spawn failures surface as error notifications.
    pub(crate) fn reveal_project(
        &mut self,
        path: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match reveal_in_explorer(path.as_ref()) {
            Ok(()) => {
                window.push_notification(
                    Notification::success("Revealed in file manager"),
                    cx,
                );
                true
            }
            Err(error) => {
                window.push_notification(Notification::error(error), cx);
                false
            }
        }
    }

    /// Copy a project path to the clipboard (context-menu
    /// action), confirmed through the Root notifications.
    pub(crate) fn copy_project_path(
        &mut self,
        path: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
        window.push_notification(Notification::success("Path copied"), cx);
    }

    /// Move keyboard focus one traversal step and apply the
    /// resolved stop. Window-free (the window focus sync lives
    /// in `handle_home_key`) so entity tests drive the model.
    pub(crate) fn move_keyboard_focus(&mut self, movement: FocusMove, cx: &mut Context<Self>) {
        let rows = self.snapshot.visible_rows(&self.selection);
        let stops = focus_stops(&self.snapshot, self.series_collapsed, &rows);
        let fallback = selection_stop(&self.selection, self.series_collapsed);
        let Some(target) = move_in_stops(
            &stops,
            self.focus_target.as_ref(),
            &fallback,
            movement,
        ) else {
            return;
        };
        self.apply_focus_target(target, cx);
    }

    /// Apply one focus stop: move the keyboard target and the
    /// selection it implies (sidebar stops select their filter,
    /// row stops select their project and scroll it into view),
    /// notifying exactly once when anything changed. The Series
    /// group stop moves focus only; Enter toggles it.
    fn apply_focus_target(&mut self, target: HomeFocusTarget, cx: &mut Context<Self>) {
        let mut changed = self.set_focus_target(Some(target.clone()));
        match target {
            HomeFocusTarget::Recent => {
                changed |= self.set_selection(HomeSelection::Recent);
            }
            HomeFocusTarget::SeriesGroup => {}
            HomeFocusTarget::Series(name) => {
                changed |= self.set_selection(HomeSelection::Series(name));
            }
            HomeFocusTarget::Project(path) => {
                changed |= self.set_selected_path(Some(path.clone()));
                let rows = self.snapshot.visible_rows(&self.selection);
                if let Some(index) = rows.iter().position(|row| row.path == path) {
                    self.list_scroll.scroll_to_item(index);
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Point real window focus at the current target: the row's
    /// own handle for a project stop, the retained root handle
    /// for every sidebar stop.
    fn sync_keyboard_focus(&mut self, window: &mut Window, cx: &mut App) {
        match self.focus_target.clone() {
            Some(HomeFocusTarget::Project(path)) => {
                self.focus_row(path, window, cx);
            }
            _ => self.focus_handle.focus(window, cx),
        }
    }

    /// Whether Home's own keyboard model currently holds window
    /// focus (the root handle or any row handle). Enter/Space
    /// activation is gated on this so a focused kit button
    /// (New Project, the series chevron) keeps its native
    /// activation instead of also opening a stale row focus.
    fn keyboard_focus_active(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
            || self
                .row_focus_handles
                .values()
                .any(|handle| handle.is_focused(window))
    }

    /// Whether Home's traversal model may consume this window's keys:
    /// its root, a row, or the tracked New Project button. The Series
    /// cell's combobox/search and the inline editor input are outside
    /// the model, so arrow/Home/End handling must not steal them
    /// (HM-01, #333).
    fn home_keyboard_active(&self, window: &Window) -> bool {
        self.keyboard_focus_active(window) || self.new_project_focus.is_focused(window)
    }

    /// Right-arrow: jump keyboard focus to the first visible row.
    fn focus_first_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.snapshot.visible_rows(&self.selection);
        if let Some(first) = rows.first() {
            let target = HomeFocusTarget::Project(first.path.clone());
            self.apply_focus_target(target, cx);
            self.sync_keyboard_focus(window, cx);
        }
    }

    /// Activate the focused stop: sidebar stops select (already
    /// applied by traversal, so this is a no-op re-select),
    /// the group stop toggles collapse, a row stop opens. With
    /// no stop yet, Enter opens the mouse-selected row.
    fn activate_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.focus_target.clone() {
            Some(HomeFocusTarget::Recent) => self.select_recent(cx),
            Some(HomeFocusTarget::Series(name)) => self.select_series(name, cx),
            Some(HomeFocusTarget::SeriesGroup) => self.toggle_series_collapsed(cx),
            Some(HomeFocusTarget::Project(path)) => {
                self.open_project(path, window, cx);
            }
            None => {
                if let Some(path) = self.selected_path.clone() {
                    self.open_project(path, window, cx);
                }
            }
        }
    }

    /// Key handling for the whole Home surface (bubbling from
    /// whichever descendant holds focus): Down/Up/Home/End walk
    /// the unified stops, Left returns to the selection stop,
    /// Right jumps to the first row, and Enter/Space activate
    /// the focused stop while Home holds keyboard focus.
    /// Arrows are handled even when a kit button holds focus
    /// (buttons do not consume them); repeats are welcome, so
    /// holding Down keeps walking the list.
    pub(crate) fn handle_home_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.home_keyboard_active(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                self.move_keyboard_focus(FocusMove::Next, cx);
                self.sync_keyboard_focus(window, cx);
            }
            "up" => {
                self.move_keyboard_focus(FocusMove::Previous, cx);
                self.sync_keyboard_focus(window, cx);
            }
            "home" => {
                self.move_keyboard_focus(FocusMove::First, cx);
                self.sync_keyboard_focus(window, cx);
            }
            "end" => {
                self.move_keyboard_focus(FocusMove::Last, cx);
                self.sync_keyboard_focus(window, cx);
            }
            "left" => {
                let stop = selection_stop(&self.selection, self.series_collapsed);
                if self.set_focus_target(Some(stop)) {
                    cx.notify();
                }
                self.sync_keyboard_focus(window, cx);
            }
            "right" => self.focus_first_row(window, cx),
            "enter" | "return" | "space" => {
                if self.keyboard_focus_active(window) {
                    self.activate_focused(window, cx);
                }
            }
            _ => {}
        }
    }
    /// New Project intent (#251): report the request to the shell,
    /// which owns the retained `NewProjectDialog`, opens it with
    /// this button's focus handle as the invoking control, and
    /// runs the create flow. No dialog state or project creation
    /// lives in Home.
    fn request_new_project(&mut self, cx: &mut Context<Self>) {
        cx.emit(HomeEvent::NewProject);
    }

    /// Open Project footer action and Ctrl+O seam (issue #252): pick
    /// an `.mmtl` on the foreground executor, then route the result
    /// through the same window-free open path the rows use. Cancelling
    /// the picker is a no-op.
    pub(crate) fn request_open_project(&mut self, cx: &mut Context<Self>) {
        let picker = self.project_picker.clone();
        self._open_project_task = Some(cx.spawn(async move |this, cx| {
            let Some(path) = picker().await else {
                return;
            };
            _ = this.update(cx, |view, cx| {
                view.open_picked_project_path(path, cx);
            });
        }));
    }

    /// Apply one path returned by the Open Project picker (the
    /// post-dialog half of `request_open_project`): the existing open
    /// path emits `HomeEvent::OpenProject`, which the shell routes
    /// through `open_document_path` as a new document tab. Window-free
    /// so tests drive the exact picker-result route.
    pub(crate) fn open_picked_project_path(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> bool {
        let path = SharedString::from(path.to_string_lossy().into_owned());
        self.open_project_path(&path, cx)
    }

    /// Settings footer action: the shell owns the dialog, so Home only
    /// reports the semantic request (same seam as OpenProject).
    fn request_settings(&mut self, cx: &mut Context<Self>) {
        cx.emit(HomeEvent::OpenSettings);
    }

    /// Inline new-series editor shown under the creating row (legacy
    /// `home_series_editor`): label, the retained name input, Add and
    /// Cancel, and any validation error below. Value-like element;
    /// HomeView owns the input entity and every piece of state.
    fn render_series_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(input) = self.series_input.clone() else {
            return div().into_any_element();
        };
        if self.series_focus_pending {
            self.series_focus_pending = false;
            let focus = input.read(cx).focus_handle(cx).clone();
            cx.defer_in(window, move |_this, window, cx| {
                focus.focus(window, cx);
            });
        }
        let controls = div()
            .flex()
            .flex_col()
            .gap(design_rems(4.))
            .p(design_rems(8.))
            .rounded(design_rems(6.))
            .bg(panel_hover())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(design_rems(8.))
                    .w_full()
                    .child(
                        div()
                            .text_size(design_rems(11.))
                            .text_color(panel_muted())
                            .child("New series"),
                    )
                    .child(div().flex_1().min_w_0().child(Input::new(&input)))
                    .child(
                        Button::new("home-series-add")
                            .label("Add")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.confirm_series_create(window, cx);
                            })),
                    )
                    .child(
                        Button::new("home-series-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.cancel_series_create(window, cx);
                            })),
                    ),
            );
        let mut editor = div()
            .id(SERIES_EDITOR_ID)
            .debug_selector(|| SERIES_EDITOR_SELECTOR.to_string())
            .w_full()
            .child(controls);
        if let Some(error) = self.series_error.clone() {
            editor = editor.child(
                div()
                    .px(design_rems(8.))
                    .text_size(design_rems(11.))
                    .text_color(cx.theme().danger)
                    .child(error),
            );
        }
        editor.into_any_element()
    }

    fn render_main_column(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows = self.snapshot.visible_rows(&self.selection);
        let show_series = matches!(self.selection, HomeSelection::Recent);
        let title: SharedString = match &self.selection {
            HomeSelection::Recent => "Recent Projects".into(),
            HomeSelection::Series(name) => SharedString::from(format!("Series \u{2014} {name}")),
        };
        // Explicit list states (#105): a failed load replaces
        // the body with its error + Retry; a load in flight
        // over an empty snapshot shows the loading placeholder;
        // a load in flight over existing rows keeps them on
        // screen (stale-while-revalidate).
        let body: AnyElement = if let Some(message) = self.list_state.error_message().cloned() {
            let on_retry: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
                Rc::new(cx.listener(|this, _event, _window, cx| {
                    this.retry(cx);
                }));
            HomeErrorState::new(message, on_retry).into_any_element()
        } else if !self.list_state.is_ready() && rows.is_empty() {
            HomeLoadingState::new().into_any_element()
        } else if rows.is_empty() {
            HomeEmptyState::for_selection(&self.selection).into_any_element()
        } else {
            let series_names: Vec<String> = self
                .snapshot
                .series_names()
                .into_iter()
                .map(|name| name.to_string())
                .collect();
            let mut row_elements: Vec<AnyElement> = Vec::with_capacity(rows.len());
            // Prune per-row focus handles to the visible paths,
            // then retain one handle per row (created once and
            // reused across frames while the path stays listed).
            // The Series cells follow the same identity rule: one
            // retained cell per visible path, never per row index.
            let visible_paths: std::collections::HashSet<SharedString> =
                rows.iter().map(|row| row.path.clone()).collect();
            self.row_focus_handles
                .retain(|path, _handle| visible_paths.contains(path));
            if show_series {
                self.series_cells
                    .retain(|path, _cell| visible_paths.contains(path));
                self.series_cell_subscriptions
                    .retain(|path, _subscription| visible_paths.contains(path));
            }
            for row in rows {
                let is_selected = self.selected_path.as_ref() == Some(&row.path);
                let path = row.path.clone();
                let focus_handle = self
                    .row_focus_handles
                    .entry(path.clone())
                    .or_insert_with(|| cx.focus_handle())
                    .clone();
                // The Series column is the legacy searchable dropdown
                // (HM-01, #333). The cell is created once per path and
                // synced from the snapshot; the series-filtered view
                // hides the column, as before.
                let series_cell = if show_series {
                    let current = row.series.as_ref().map(|series| series.to_string());
                    let cell = match self.series_cells.get(&path).cloned() {
                        Some(cell) => {
                            cell.update(cx, |cell, cx| {
                                cell.sync(current, series_names.clone(), window, cx);
                            });
                            cell
                        }
                        None => {
                            let cell = cx.new(|cx| {
                                SeriesCell::new(
                                    path.clone(),
                                    current,
                                    series_names.clone(),
                                    window,
                                    cx,
                                )
                            });
                            let subscription = cx.subscribe_in(
                                &cell,
                                window,
                                |this, _cell, event, window, cx| match event {
                                    SeriesCellEvent::Changed { path, series } => {
                                        this.apply_series_change(
                                            path.clone(),
                                            series.clone(),
                                            cx,
                                        );
                                    }
                                    SeriesCellEvent::CreateRequested { path } => {
                                        this.start_series_create(path.clone(), window, cx);
                                    }
                                },
                            );
                            self.series_cells.insert(path.clone(), cell.clone());
                            self.series_cell_subscriptions
                                .insert(path.clone(), subscription);
                            cell
                        }
                    };
                    Some(cell)
                } else {
                    None
                };
                let creating = self.series_creating.as_ref() == Some(&path);
                let on_mouse_down: RowMouseDownHandler = Rc::new(cx.listener({
                    let path = path.clone();
                    move |this, event, window, cx| {
                        this.handle_row_mouse_down(path.clone(), event, window, cx);
                    }
                }));
                let on_open: RowClickHandler = Rc::new(cx.listener({
                    let path = path.clone();
                    move |this, _event, window, cx| {
                        this.open_project(path.clone(), window, cx);
                    }
                }));
                let on_remove: RowClickHandler = Rc::new(cx.listener({
                    let path = path.clone();
                    move |this, _event, window, cx| {
                        this.remove_from_recents(path.clone(), window, cx);
                    }
                }));
                let on_reveal: RowClickHandler = Rc::new(cx.listener({
                    let path = path.clone();
                    move |this, _event, window, cx| {
                        this.reveal_project(&path, window, cx);
                    }
                }));
                let on_copy: RowClickHandler = Rc::new(cx.listener({
                    let path = path.clone();
                    move |this, _event, window, cx| {
                        this.copy_project_path(&path, window, cx);
                    }
                }));
                row_elements.push(
                    ProjectRow::new(
                        row,
                        is_selected,
                        show_series,
                        series_cell,
                        focus_handle,
                        ProjectRowHandlers {
                            on_mouse_down,
                            on_open,
                            on_remove,
                            on_reveal,
                            on_copy,
                        },
                    )
                    .into_any_element(),
                );
                if creating {
                    row_elements.push(self.render_series_editor(window, cx));
                }
            }
            // Visual parity HM-05 (#338): Iced kept an embedded
            // scrollbar on the project list, so the viewport always
            // showed its scroll affordance. Overlay the kit's
            // vertical scrollbar on the retained handle in the
            // non-scrolling container (Results/Layers/Styling
            // precedent), pinned to the viewport while rows scroll
            // beneath it.
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("home-project-list")
                        .debug_selector(|| HOME_LIST_SCROLL_SELECTOR.to_string())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap(design_rems(2.))
                        .overflow_y_scroll()
                        .track_scroll(&self.list_scroll)
                        .children(row_elements),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .debug_selector(|| HOME_LIST_SCROLLBAR_SELECTOR.to_string())
                        .child(Scrollbar::vertical(&self.list_scroll)),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(design_rems(16.))
            .p(design_rems(16.))
            .rounded(design_rems(12.))
            .overflow_hidden()
            .bg(panel_bg())
            .child(
                div()
                    .text_size(design_rems(22.))
                    .text_color(panel_text())
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(design_rems(6.))
                    .child(ProjectListHeader::new(show_series))
                    .child(body),
            )
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            Rc::new(cx.listener(|this, _event, _window, cx| {
                this.request_new_project(cx);
            }));
        let on_open_project: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
            Rc::new(cx.listener(|this, _event, _window, cx| {
                this.request_open_project(cx);
            }));
        let on_settings: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)> =
            Rc::new(cx.listener(|this, _event, _window, cx| {
                this.request_settings(cx);
            }));
        // The Series-group stop is visibly focused only while
        // the root handle holds focus (sidebar stops sync focus
        // there); the selected filter's own highlight covers
        // the Recent/Series stops.
        let series_group_focused =
            matches!(self.focus_target, Some(HomeFocusTarget::SeriesGroup))
                && self.focus_handle.is_focused(window);
        div()
            .id(HOME_VIEW_ID)
            .track_focus(&self.focus_handle)
            .key_context(HOME_KEY_CONTEXT)
            .on_action(cx.listener(Self::on_action_open_project))
            .on_key_down(cx.listener(|this, event, window, cx| {
                this.handle_home_key(event, window, cx);
            }))
            .flex()
            .items_stretch()
            .size_full()
            .p(HOME_PADDING)
            .gap(design_rems(12.))
            .child(HomeSidebar::new(
                self.snapshot.recents().len(),
                series_items,
                self.selection.clone(),
                self.series_collapsed,
                series_group_focused,
                self.new_project_focus.clone(),
                self.sidebar_scroll.clone(),
                on_select_recent,
                on_toggle_series,
                on_new_project,
                on_open_project,
                on_settings,
            ))
            .child(self.render_main_column(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::features::home::series_cell::CREATE_SERIES_SELECTOR;
    use super::{
        FocusMove, HomeEvent, HomeFocusTarget, HomeListState, HomeSelection, HomeSnapshot,
        HomeView, HOME_LIST_SCROLLBAR_SELECTOR, HOME_LIST_SCROLL_SELECTOR, RECENT_LIMIT,
        SERIES_EDITOR_SELECTOR, SERIES_LIMIT,
    };
    use easyscanlate_settings::RecentProject;
    use easyscanlate_settings::series::TrackedProject;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, MouseButton, Modifiers, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, point, px,
    };

    use super::super::rows::{
        HOME_HEADER_NAME_SELECTOR, HOME_LIST_HEADER_SELECTOR, PROJECT_NAME_SELECTOR,
    };
    use super::super::sidebar::{
        NEW_PROJECT_BUTTON_ID, OPEN_PROJECT_BUTTON_ID, RECENT_ITEM_ID, RECENT_LABEL_SELECTOR,
        SERIES_HEADER_CONTENT_SELECTOR, SERIES_ITEM_SELECTOR, SERIES_TOGGLE_ID, SETTINGS_BUTTON_ID,
        SIDEBAR_ID, SIDEBAR_NAV_SELECTOR, SIDEBAR_SCROLLBAR_SELECTOR,
    };
    use crate::shell::theme::{panel_bg, panel_hover, panel_pressed};

    /// Click the center of a debug-selector target (the settings tests'
    /// helper shape).
    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// The topmost non-transparent fill painted at a debug target's
    /// bounds (the shell tests' DL-02 read): proves the visible surface
    /// of a control without rasterizing the frame.
    fn painted_fill(cx: &mut VisualTestContext, selector: &'static str) -> gpui_kit::Background {
        let bounds = cx.debug_bounds(selector).expect("fill target is drawn");
        cx.update(|window, _cx| {
            let scaled = bounds.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .map(|quad| quad.background)
                .unwrap_or_else(|| panic!("a fill is painted at {selector}"))
        })
    }

    /// Assert the four insets between an outer element and its
    /// content are all `expected` (the HM-04 rhythm gates).
    fn assert_padding(
        outer: gpui_kit::Bounds<gpui_kit::Pixels>,
        inner: gpui_kit::Bounds<gpui_kit::Pixels>,
        expected: f32,
        name: &str,
    ) {
        let left = f32::from(inner.origin.x) - f32::from(outer.origin.x);
        let top = f32::from(inner.origin.y) - f32::from(outer.origin.y);
        let right = f32::from(outer.origin.x) + f32::from(outer.size.width)
            - f32::from(inner.origin.x)
            - f32::from(inner.size.width);
        let bottom = f32::from(outer.origin.y) + f32::from(outer.size.height)
            - f32::from(inner.origin.y)
            - f32::from(inner.size.height);
        for (side, value) in [
            ("left", left),
            ("top", top),
            ("right", right),
            ("bottom", bottom),
        ] {
            assert!(
                (value - expected).abs() <= 0.51,
                "{name} {side} padding is {value}px, expected {expected}px"
            );
        }
    }

    /// Assert a scrollbar overlay covers its scroll viewport exactly
    /// (the HM-05 visual gate).
    fn assert_scrollbar_overlays(
        viewport: gpui_kit::Bounds<gpui_kit::Pixels>,
        bar: gpui_kit::Bounds<gpui_kit::Pixels>,
        name: &str,
    ) {
        assert!(
            (f32::from(bar.origin.x) - f32::from(viewport.origin.x)).abs() <= 0.51
                && (f32::from(bar.origin.y) - f32::from(viewport.origin.y)).abs() <= 0.51
                && (f32::from(bar.size.width) - f32::from(viewport.size.width)).abs() <= 0.51
                && (f32::from(bar.size.height) - f32::from(viewport.size.height)).abs() <= 0.51,
            "{name}: the scrollbar must cover the scroll viewport: {bar:?} vs {viewport:?}"
        );
    }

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

    /// New Project duplicate-name input (#251): stems from both
    /// recents and the series index, deduplicated case-insensitively.
    #[test]
    fn project_names_are_file_stems_deduplicated() {
        assert_eq!(
            sample_snapshot().project_names(),
            vec![
                gpui_kit::SharedString::from("zeta"),
                gpui_kit::SharedString::from("alpha"),
                gpui_kit::SharedString::from("solo"),
                gpui_kit::SharedString::from("zeta-2"),
            ]
        );
        assert!(HomeSnapshot::default().project_names().is_empty());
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
        let view = cx.new(|cx| HomeView::with_snapshot(sample_snapshot(), cx));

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
        let (view, cx) = cx.add_window_view(|_window, cx| HomeView::with_snapshot(HomeSnapshot::default(), cx));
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
        let (_view, cx) = cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        cx.update(|window, cx| window.render_frame(cx));
    }

    /// HM-02 visual gate: the footer CTA stack rests on the card's
    /// PANEL_BG and only brightens on hover. Iced's panel button maps
    /// Active to PANEL_BG, Hovered to the raised fill and Pressed to
    /// the pressed fill (`ui/src/panel/mod.rs:32-35`); the port painted
    /// the hover fill at rest, leaving New/Open and the gear lit.
    #[gpui_kit::test]
    fn footer_cta_rest_fill_matches_the_card_and_hover_brightens(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, mut vcx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let rest: gpui_kit::Background = panel_bg().into();
        let hover: gpui_kit::Background = panel_hover().into();
        assert_ne!(rest, hover, "the legacy rest and hover fills differ");
        for selector in [NEW_PROJECT_BUTTON_ID, OPEN_PROJECT_BUTTON_ID, SETTINGS_BUTTON_ID] {
            assert_eq!(
                painted_fill(&mut vcx, selector),
                rest,
                "{selector} must rest on the card fill, not the hover fill"
            );
        }

        let bounds = vcx
            .debug_bounds(NEW_PROJECT_BUTTON_ID)
            .expect("New Project is drawn");
        vcx.simulate_mouse_move(bounds.center(), None::<MouseButton>, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            painted_fill(&mut vcx, NEW_PROJECT_BUTTON_ID),
            hover,
            "hovering a footer action brightens it to the raised fill"
        );
    }

    /// HM-03 visual gate: a long series name ellipsizes to one line
    /// instead of wrapping. Iced wraps the name in
    /// `EllipsisText::max_lines(1)` (`ui/src/home.rs:81`); the port's
    /// bare label wrapped inside the fixed-width card and grew the row.
    #[gpui_kit::test]
    fn long_series_name_ellipsizes_to_one_line(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let long_name =
            "A Series Name Long Enough To Wrap Several Times Inside The Sidebar Card";
        let snapshot = HomeSnapshot::new(
            Vec::new(),
            vec![tracked("C:/books/long.mmtl", Some(long_name), 100)],
        );
        let (_view, mut vcx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(snapshot, cx));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let recent = vcx
            .debug_bounds(RECENT_ITEM_ID)
            .expect("the Recent row is drawn");
        let series = vcx
            .debug_bounds(SERIES_ITEM_SELECTOR)
            .expect("the series row is drawn");
        assert_eq!(
            series.size.height, recent.size.height,
            "a long series name must ellipsize, not grow the row: {series:?} vs {recent:?}"
        );
        let sidebar = vcx.debug_bounds(SIDEBAR_ID).expect("the sidebar card is drawn");
        assert!(
            series.size.width < sidebar.size.width,
            "the series row stays inside the sidebar card: {series:?} vs {sidebar:?}"
        );
    }

    /// HM-04 visual gate: the port flattened the Iced row/nav
    /// rhythm. Nav items pad 10 on all sides and paint the pressed
    /// fill while down (`ui/src/home.rs:125`;
    /// `ui/src/panel/mod.rs:32-35`), the Series group header pads 8
    /// (`ui/src/home.rs:438`), the table header pads 12
    /// (`ui/src/home.rs:624`), the Name cell runs at 13px inside the
    /// 12px table (`ui/src/home.rs:340`), and the shell insets Home
    /// by the 10px `OUTER_PADDING` on top of the card's 16px
    /// (`ui/src/shell/mod.rs:22`; `ui/src/layout.rs:31`).
    ///
    /// Every value is read from layout bounds and painted quads, so
    /// a drift fails without rasterizing.
    #[gpui_kit::test]
    fn home_nav_and_row_rhythm_matches_legacy(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, mut vcx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        // Design rems resolve to their authored pixels at the 12pt
        // base; 18pt proves the rhythm scales with the app zoom
        // instead of staying at fixed pixels.
        for design_base in [12.0f32, 18.0] {
            vcx.update(|window, _cx| window.set_rem_size(px(design_base)));
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
            let rem = vcx.update(|window, _cx| f32::from(window.rem_size()));
            let scale = |design: f32| design * rem / 12.0;

            // The shell gutter plus the card inset: 10 + 16 = 26.
            let sidebar = vcx
                .debug_bounds(SIDEBAR_ID)
                .expect("the sidebar card is drawn");
            assert!(
                (f32::from(sidebar.origin.x) - scale(26.0)).abs() <= 0.51
                    && (f32::from(sidebar.origin.y) - scale(26.0)).abs() <= 0.51,
                "the legacy shell gutter puts the card 26 design px from \
                 the window edge: {:?} at rem {rem}",
                sidebar.origin
            );

            let recent = vcx
                .debug_bounds(RECENT_ITEM_ID)
                .expect("the Recent row is drawn");
            let recent_label = vcx
                .debug_bounds(RECENT_LABEL_SELECTOR)
                .expect("the Recent label is drawn");
            assert_padding(recent, recent_label, scale(10.0), "Recent nav row");

            let header = vcx
                .debug_bounds(SERIES_TOGGLE_ID)
                .expect("the Series group header is drawn");
            let header_content = vcx
                .debug_bounds(SERIES_HEADER_CONTENT_SELECTOR)
                .expect("the group header content is drawn");
            assert_padding(header, header_content, scale(8.0), "Series group header");

            let table_header = vcx
                .debug_bounds(HOME_LIST_HEADER_SELECTOR)
                .expect("the list header is drawn");
            let header_name = vcx
                .debug_bounds(HOME_HEADER_NAME_SELECTOR)
                .expect("the header Name cell is drawn");
            // The Name cell is a flexible column, so only its leading
            // edge and its vertical insets equal the header padding.
            let header_left =
                f32::from(header_name.origin.x) - f32::from(table_header.origin.x);
            let header_top =
                f32::from(header_name.origin.y) - f32::from(table_header.origin.y);
            let header_bottom = f32::from(table_header.origin.y)
                + f32::from(table_header.size.height)
                - f32::from(header_name.origin.y)
                - f32::from(header_name.size.height);
            assert!(
                (header_left - scale(12.0)).abs() <= 0.51
                    && (header_top - scale(12.0)).abs() <= 0.51
                    && (header_bottom - scale(12.0)).abs() <= 0.51,
                "the table header pads 12 around its cells: left {header_left}, \
                 top {header_top}, bottom {header_bottom} at rem {rem}"
            );

            // The name cell's 13px line box is taller than the
            // header's 12px one; reverting the name to the table size
            // makes the ratio 1.0 and fails.
            let name = vcx
                .debug_bounds(PROJECT_NAME_SELECTOR)
                .expect("a row name cell is drawn");
            let ratio = f32::from(name.size.height) / f32::from(header_name.size.height);
            assert!(
                ratio > 1.02 && ratio < 1.15,
                "the row name runs at 13 design px against the 12px header: \
                 {ratio} ({:?} vs {:?}) at rem {rem}",
                name.size.height,
                header_name.size.height
            );
        }

        // Unselected nav rows use the panel button states: the
        // raised hover fill, then the pressed fill while down.
        let hover: gpui_kit::Background = panel_hover().into();
        let pressed: gpui_kit::Background = panel_pressed().into();
        let series = vcx
            .debug_bounds(SERIES_ITEM_SELECTOR)
            .expect("a series nav row is drawn");
        // Park the pointer on the row first: the hit test used by the
        // press listener is refreshed by a paint.
        vcx.simulate_mouse_move(
            series.center(),
            None::<MouseButton>,
            Modifiers::default(),
        );
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            painted_fill(&mut vcx, SERIES_ITEM_SELECTOR),
            hover,
            "a hovered nav row paints the raised panel fill"
        );
        vcx.simulate_mouse_down(series.center(), MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            painted_fill(&mut vcx, SERIES_ITEM_SELECTOR),
            pressed,
            "a pressed nav row paints the Iced pressed fill"
        );
    }

    /// HM-05 visual gate: the project list and the sidebar nav keep a
    /// visible scrollbar. Iced wrapped both in an embedded scrollable
    /// (`ui/src/home.rs:455,552`; `ui/src/scroll.rs:13-25`), so a
    /// scrolling column always showed its bar; the port left bare
    /// `overflow_y_scroll` viewports. Each retained handle now carries
    /// a kit scrollbar overlay pinned to its viewport, and the wheel
    /// still scrolls the content beneath it while the bar stays put.
    #[gpui_kit::test]
    fn home_list_and_sidebar_overlay_vertical_scrollbars(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        // Ten recents and ten distinct series overflow both columns in
        // a short window at the design rem.
        let recents: Vec<RecentProject> = (0..RECENT_LIMIT)
            .map(|ix| recent(&format!("C:/books/p{ix}.mmtl"), ix as i64))
            .collect();
        let items: Vec<TrackedProject> = (0..RECENT_LIMIT)
            .map(|ix| {
                tracked(
                    &format!("C:/books/p{ix}.mmtl"),
                    Some(&format!("Series {ix}")),
                    ix as i64,
                )
            })
            .collect();
        let snapshot = HomeSnapshot::new(recents, items);
        let (view, mut vcx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(snapshot, cx));
        vcx.simulate_resize(gpui_kit::size(px(1024.), px(400.)));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        assert!(
            view.read_with(&*vcx, |home, _cx| home.list_scroll.max_offset().y) > px(0.),
            "the project list must overflow the short test window"
        );
        assert!(
            view.read_with(&*vcx, |home, _cx| home.sidebar_scroll.max_offset().y) > px(0.),
            "the sidebar nav must overflow the short test window"
        );

        let list = vcx
            .debug_bounds(HOME_LIST_SCROLL_SELECTOR)
            .expect("the list scroll viewport is drawn");
        let list_bar = vcx
            .debug_bounds(HOME_LIST_SCROLLBAR_SELECTOR)
            .expect("the list paints a scrollbar overlay");
        assert_scrollbar_overlays(list, list_bar, "project list");

        let nav = vcx
            .debug_bounds(SIDEBAR_NAV_SELECTOR)
            .expect("the sidebar nav viewport is drawn");
        let nav_bar = vcx
            .debug_bounds(SIDEBAR_SCROLLBAR_SELECTOR)
            .expect("the sidebar nav paints a scrollbar overlay");
        assert_scrollbar_overlays(nav, nav_bar, "sidebar nav");

        // The wheel reaches the retained handle beneath the overlay;
        // the bar stays pinned to the viewport while the rows move.
        let scroll = |vcx: &mut VisualTestContext, position: gpui_kit::Point<gpui_kit::Pixels>| {
            vcx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))),
                ..Default::default()
            });
            vcx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        };
        scroll(&mut vcx, list.center());
        assert!(
            view.read_with(&*vcx, |home, _cx| home.list_scroll.offset().y) < px(0.),
            "the wheel must scroll the retained list handle"
        );
        let list_bar_after = vcx
            .debug_bounds(HOME_LIST_SCROLLBAR_SELECTOR)
            .expect("the list scrollbar stays painted while scrolling");
        assert_scrollbar_overlays(list, list_bar_after, "project list while scrolling");

        scroll(&mut vcx, nav.center());
        assert!(
            view.read_with(&*vcx, |home, _cx| home.sidebar_scroll.offset().y) < px(0.),
            "the wheel must scroll the retained sidebar handle"
        );
        let nav_bar_after = vcx
            .debug_bounds(SIDEBAR_SCROLLBAR_SELECTOR)
            .expect("the sidebar scrollbar stays painted while scrolling");
        assert_scrollbar_overlays(nav, nav_bar_after, "sidebar nav while scrolling");
    }

    /// TH-01 zoom gate: the sidebar card and the table header are
    /// rem-based, so a 24px base font doubles both instead of leaving
    /// fixed columns/text beside rem row heights.
    #[gpui_kit::test]
    fn home_geometry_tracks_rem_zoom(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (_view, vcx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        let measure = |vcx: &mut VisualTestContext, rem: f32| {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
            let sidebar = f32::from(
                vcx.debug_bounds(SIDEBAR_ID)
                    .expect("sidebar is drawn")
                    .size
                    .width,
            );
            let header = f32::from(
                vcx.debug_bounds(HOME_LIST_HEADER_SELECTOR)
                    .expect("list header is drawn")
                    .size
                    .height,
            );
            (sidebar, header)
        };
        let (narrow_sidebar, narrow_header) = measure(vcx, 12.0);
        let (wide_sidebar, wide_header) = measure(vcx, 24.0);
        assert!(
            (wide_sidebar / narrow_sidebar - 2.0).abs() < 0.05,
            "sidebar width should double: {wide_sidebar} vs {narrow_sidebar}"
        );
        assert!(
            (wide_header / narrow_header - 2.0).abs() < 0.05,
            "header height should double with its text: {wide_header} vs {narrow_header}"
        );
    }
    /// Keyboard traversal (#105 acceptance): arrows walk the
    /// unified stops - Recent, the Series group header, each
    /// series filter, then that filter's rows - applying each
    /// stop, and clamp at the last row instead of wrapping.
    #[gpui_kit::test]
    fn keyboard_traversal_walks_sidebar_then_rows(cx: &mut TestAppContext) {
        let view = cx.new(|cx| HomeView::with_snapshot(sample_snapshot(), cx));
        let focus = |cx: &TestAppContext| {
            view.read_with(cx, |home, _| home.focus_target().cloned())
        };

        // Recent -> Series group header: focus only, the filter
        // is still Recent.
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Next, cx));
        assert_eq!(focus(cx), Some(HomeFocusTarget::SeriesGroup));
        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Recent
        );

        // -> first series filter: the selection follows focus.
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Next, cx));
        assert_eq!(
            focus(cx),
            Some(HomeFocusTarget::Series("B Series".into()))
        );
        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Series("B Series".into())
        );

        // -> the remaining series filter, then that filter's
        // first (only) row: sidebar stops all precede rows.
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Next, cx));
        assert_eq!(
            focus(cx),
            Some(HomeFocusTarget::Series("A Series".into()))
        );
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Next, cx));
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some("C:/books/alpha.mmtl".into())
        );

        // The last stop clamps: another Next stays put.
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Next, cx));
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some("C:/books/alpha.mmtl".into())
        );

        // Home/End jump to the traversal ends.
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::First, cx));
        assert_eq!(focus(cx), Some(HomeFocusTarget::Recent));
        view.update(cx, |home, cx| home.move_keyboard_focus(FocusMove::Last, cx));
        // Back on Recent, the traversal ends at the last
        // recent row.
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some("C:/books/solo.mmtl".into())
        );
    }

    /// Open (#105 acceptance): an existing file emits
    /// `HomeEvent::OpenProject` exactly once and selects; a
    /// missing path emits nothing.
    #[gpui_kit::test]
    fn open_emits_only_for_existing_files(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-home-open-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("solo.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");
        let path = file.to_string_lossy().to_string();

        let snapshot = HomeSnapshot::new(vec![recent(&path, 0)], Vec::new());
        let view = cx.new(|cx| HomeView::with_snapshot(snapshot, cx));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&view, move |_entity, event, _app| {
                if let HomeEvent::OpenProject(opened) = event {
                    seen.borrow_mut().push(opened.clone());
                }
            })
        });

        let opened = view.update(cx, |home, cx| {
            home.open_project_path(&gpui_kit::SharedString::from(path.clone()), cx)
        });
        assert!(opened);
        assert_eq!(events.borrow().len(), 1);
        assert_eq!(events.borrow()[0].as_ref(), path.as_str());
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some(gpui_kit::SharedString::from(path.clone()))
        );

        let missing = view.update(cx, |home, cx| {
            home.open_project_path(&gpui_kit::SharedString::from("C:/definitely/missing.mmtl"), cx)
        });
        assert!(!missing);
        assert_eq!(events.borrow().len(), 1, "a missing file emits nothing");

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Issue #252: Ctrl+O from Home dispatches the shared
    /// `OpenProject` Action through the Home key context, runs the
    /// picker, and routes the picked path through the one open path
    /// (`HomeEvent::OpenProject`) instead of an editor model.
    #[gpui_kit::test]
    fn ctrl_o_from_home_runs_picker_and_emits_open_project(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        cx.update(crate::shell::commands::bind_keys);
        let (view, cx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        cx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-home-ctrl-o-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let picked = dir.join("picked.mmtl");
        std::fs::write(&picked, b"x").expect("temp project file");
        view.update(cx, |home, _cx| {
            home.set_project_picker(super::picker_returning(picked.clone()));
        });

        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        let _subscription = cx.update(|_window, app| {
            app.subscribe(&view, move |_entity, event, _app| {
                if let HomeEvent::OpenProject(opened) = event {
                    seen.borrow_mut().push(opened.clone());
                }
            })
        });

        let root_handle = view.read_with(cx, |home, _| home.focus_handle.clone());
        cx.update(|window, cx| root_handle.focus(window, cx));
        cx.simulate_keystrokes("ctrl-o");
        cx.run_until_parked();

        let picked_text = picked.to_string_lossy().to_string();
        assert_eq!(
            events.borrow().len(),
            1,
            "Ctrl+O must run the picker and emit one open request"
        );
        assert_eq!(events.borrow()[0].as_ref(), picked_text);
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some(gpui_kit::SharedString::from(picked_text)),
            "the picked project becomes Home's selection"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Removal core (#105): applying a removal drops the path
    /// from both lists and reconciles a selection/focus that
    /// pointed at it, without touching the settings store.
    #[gpui_kit::test]
    fn remove_path_local_reconciles_selection_and_focus(cx: &mut TestAppContext) {
        let view = cx.new(|cx| HomeView::with_snapshot(sample_snapshot(), cx));
        view.update(cx, |home, cx| {
            home.select_project("C:/books/alpha.mmtl".into(), cx);
        });
        let changed = view.update(cx, |home, cx| {
            home.remove_path_local(&"C:/books/alpha.mmtl".into(), cx)
        });
        assert!(changed);
        assert_eq!(view.read_with(cx, |home, _| home.selected_path().cloned()), None);
        assert_eq!(
            view.read_with(cx, |home, _| home.focus_target().cloned()),
            Some(HomeFocusTarget::Recent)
        );
        let remaining: Vec<String> = view.read_with(cx, |home, _| {
            home.snapshot()
                .series_items()
                .iter()
                .map(|item| item.path.clone())
                .collect()
        });
        assert!(
            remaining.iter().all(|path| path != "C:/books/alpha.mmtl"),
            "the series index row is gone too: {remaining:?}"
        );
        // Removing again is a no-op apply.
        let changed = view.update(cx, |home, cx| {
            home.remove_path_local(&"C:/books/alpha.mmtl".into(), cx)
        });
        assert!(!changed);
    }

    /// Failed loads are recoverable (#105 states): entering
    /// `Failed` and retrying reloads in the background and
    /// settles back to `Ready` (the reload reads the real
    /// store, so only the state - not the sample rows - is
    /// asserted after the flight).
    #[gpui_kit::test]
    fn retry_after_a_failed_load_recovers_to_ready(cx: &mut TestAppContext) {
        let view = cx.new(|cx| HomeView::with_snapshot(sample_snapshot(), cx));
        view.update(cx, |home, cx| {
            home.list_state = HomeListState::Failed("boom".into());
            home.retry(cx);
            assert!(home.list_state().is_loading(), "retry re-enters Loading");
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |home, _| home.list_state().is_ready()));
    }

    /// Visual keyboard test (#105 acceptance: selection and
    /// focus): real keystrokes from the focused root walk
    /// Recent -> Series group -> B Series -> A Series -> its
    /// first row, and GPUI window focus lands on that row's
    /// own handle.
    #[gpui_kit::test]
    fn keyboard_selection_and_focus_are_visible_state(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, cx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        cx.update(|window, cx| window.render_frame(cx));

        let root_handle = view.read_with(cx, |home, _| home.focus_handle.clone());
        cx.update(|window, cx| root_handle.focus(window, cx));
        cx.simulate_keystrokes("down down down down");
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            view.read_with(cx, |home, _| home.selection().clone()),
            HomeSelection::Series("A Series".into())
        );
        assert_eq!(
            view.read_with(cx, |home, _| home.selected_path().cloned()),
            Some("C:/books/alpha.mmtl".into())
        );
        assert_eq!(
            view.read_with(cx, |home, _| home.focus_target().cloned()),
            Some(HomeFocusTarget::Project("C:/books/alpha.mmtl".into()))
        );
        let row_handle = view
            .read_with(cx, |home, _| {
                home.row_focus_handles.get("C:/books/alpha.mmtl").cloned()
            })
            .expect("the focused row retained its focus handle");
        assert!(
            cx.update(|window, _cx| row_handle.is_focused(window)),
            "window focus follows the keyboard traversal to the row"
        );
    }

    /// Loading state (#105): with an empty snapshot the boot
    /// `Loading` state renders its placeholder slot without
    /// panicking (the populated stale-while-revalidate path is
    /// the ordinary rows render).
    #[gpui_kit::test]
    fn loading_state_renders_over_an_empty_snapshot(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let (view, cx) = cx.add_window_view(|_window, cx| {
            HomeView::with_snapshot(HomeSnapshot::default(), cx)
        });
        view.update(cx, |home, _cx| {
            home.list_state = HomeListState::Loading;
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert!(view.read_with(cx, |home, _| home.list_state().is_loading()));
    }

    /// HM-01 (#333) acceptance: the Series cell is the legacy
    /// searchable dropdown. A real click opens it, typed search
    /// narrows the options, Enter picks one, and Home applies the
    /// reassignment and reports it to the shell.
    #[gpui_kit::test]
    fn series_cell_reassigns_the_row_from_home(cx: &mut TestAppContext) {
        const ZETA_CELL: &str = "home-series-cell:C:/books/zeta.mmtl";
        cx.update(crate::bootstrap::init_app);
        let (view, cx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        view.update(cx, |home, _cx| {
            home.set_series_assigner(Rc::new(|_path: &str, series: Option<String>| {
                easyscanlate_settings::series::normalize_series(series)
            }));
        });

        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        let _subscription = cx.update(|_window, app| {
            app.subscribe(&view, move |_entity, event, _app| {
                if let HomeEvent::SeriesChanged { path, series } = event {
                    seen.borrow_mut().push((path.clone(), series.clone()));
                }
            })
        });

        // Open the cell, search for the target series, confirm it.
        click_selector(cx, ZETA_CELL);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_input("A Series");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let rows = view
            .read_with(cx, |home, _| home.snapshot().visible_rows(&HomeSelection::Recent));
        assert_eq!(
            rows[0].series.as_deref(),
            Some("A Series"),
            "the first row was reassigned through the Series cell"
        );
        assert_eq!(events.borrow().len(), 1, "one change reaches the shell");
        assert_eq!(events.borrow()[0].0.as_ref(), "C:/books/zeta.mmtl");
        assert_eq!(events.borrow()[0].1.as_deref(), Some("A Series"));
    }

    /// HM-01 (#333): the dropdown footer opens the inline editor under
    /// the row. A blank Add keeps it open with feedback; a named Add
    /// creates the series, assigns the row, and closes the editor.
    #[gpui_kit::test]
    fn series_footer_opens_the_inline_editor_and_creates_a_series(cx: &mut TestAppContext) {
        const ZETA_CELL: &str = "home-series-cell:C:/books/zeta.mmtl";
        cx.update(crate::bootstrap::init_app);
        let (view, cx) =
            cx.add_window_view(|_window, cx| HomeView::with_snapshot(sample_snapshot(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        view.update(cx, |home, _cx| {
            home.set_series_assigner(Rc::new(|_path: &str, series: Option<String>| {
                easyscanlate_settings::series::normalize_series(series)
            }));
        });

        click_selector(cx, ZETA_CELL);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        click_selector(cx, CREATE_SERIES_SELECTOR);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.debug_bounds(SERIES_EDITOR_SELECTOR).is_some(),
            "the footer opens the inline editor under the row"
        );

        // Blank confirm surfaces the error and keeps the editor open.
        cx.update(|window, cx| {
            view.update(cx, |home, cx| home.confirm_series_create(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            cx.debug_bounds(SERIES_EDITOR_SELECTOR).is_some(),
            "a blank name must not close the editor"
        );
        assert_eq!(
            view.read_with(cx, |home, _| home
                .series_error()
                .map(|error| error.to_string()))
                .as_deref(),
            Some("Enter a new series name.")
        );

        // A service-normalized name creates the series and closes it.
        let input = view
            .read_with(cx, |home, _| home.series_input_handle())
            .expect("the editor created its input");
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value("  Fresh  ", window, cx));
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            view.update(cx, |home, cx| home.confirm_series_create(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let rows = view
            .read_with(cx, |home, _| home.snapshot().visible_rows(&HomeSelection::Recent));
        assert_eq!(
            rows[0].series.as_deref(),
            Some("Fresh"),
            "the inline name is service-normalized and assigned"
        );
        assert!(
            view.read_with(cx, |home, _| {
                home.snapshot()
                    .series_names()
                    .iter()
                    .any(|name| name.as_ref() == "Fresh")
            }),
            "the new series joins the snapshot's known names"
        );
        assert!(
            cx.debug_bounds(SERIES_EDITOR_SELECTOR).is_none(),
            "confirming closes the inline editor"
        );
    }
}
