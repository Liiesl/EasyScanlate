//! Application shell: the single view mounted under the window's one
//! Root by crate::bootstrap (guide: coding-guides Bootstrap section,
//! plan section 3.3).
//!
//! The shell is a thin composition layer: it owns the P1-02 preflight
//! outcome for the process lifetime (the primary single-instance listener
//! must stay alive or a second launch would also become primary), the
//! active placeholder view, and the window close guard. Feature logic
//! stays in the feature views it hosts; today those are placeholders
//! dispatched from [`ActiveView`].
//!
//! Onboarding gate (P1-08, plan section 4.3): each render reads the
//! onboarding completion flag from the settings store and maps the
//! raw active view through [`gated_view`] - incomplete always hosts
//! the onboarding placeholder, complete hosts Home unless the editor
//! is explicitly active. The gate lives in the shell
//! dispatch only, so the raw active view and its notify-once switch
//! (P1-04) are unchanged for the placeholder tab bar scaffold.
//!
//! test-ui fake tab (#94): constructed with the test-ui
//! constructor flag (the default `new` sets it from the empty
//! `test-ui` cargo feature, which links no engine crates), the
//! shell hosts `test_ui::TestUiView` - the fake white page and
//! fake OCR entries built through the ProjectModel event path
//! (`features::project::fake`) - instead of the gated views.
//!
//! Root host: the shell never creates a second Root and never renders
//! dialog, sheet, or notification layers itself. `gpui_kit::open_window`
//! mounts the one Root (in bootstrap) above this shell, and the Root
//! renders those layers; features reach them through the window
//! (`window.open_dialog`, `window.push_notification`).
//!
//! Project editor (P4-01, #120): the shell owns the one
//! ProjectEditor entity and hosts it for the Editor view;
//! HomeView's OpenProject event switches to it, records the
//! path, and hands it to the P4-02 loader
//! (features::project::io::open_path), which loads off-thread
//! into the editor's model (and dedups re-opens).
//!
//! Commands and menus (P4-05, #124): shell/commands.rs owns
//! the document-tab Actions and their handlers on the shell
//! root; shell/menus.rs builds the native File/Edit/Run/View/
//! Window menus from the one command policies. Bindings are
//! registered in new() before the first menus install, and
//! refresh_menus reinstalls when policies change.
//!
//! Window lifecycle: shutdown stays the framework default (quit when the
//! last window closes). The close guard stub registered in
//! [`AppShell::new`] always allows the close; the dirty-tab confirmation
//! dialog replaces it in a later issue (plan section 3.3).
//!
//! The shell also owns the settings observer (P1-06): it polls the
//! persisted aurora/`ui_font_size` snapshot on each render and
//! re-applies the theme through `Theme::update` only when the
//! snapshot changed, so theme/zoom edits land without a restart.
//!
//! Long-lived services are constructed once here (P2-07):
//! `AppShell::new` builds the `ShellServices` bundle (engine pool
//! handle, GPUI-owned settings entity, updater handle,
//! translation-session entity) and owns it for the process
//! lifetime. Features receive cloned handles from
//! [`AppShell::services`] - no feature reconstructs a service or
//! reads one from a GPUI Global. The shell observes the settings
//! entity and runs the same theme observer on change; the
//! render-time poll stays as the convergence safety net for direct
//! store writes (plan section 10.3), and both paths share the
//! observer's last-applied guard so a change applies exactly once.

pub(crate) mod aurora;
pub(crate) mod commands;
pub(crate) mod menus;
// The services bundle's individual handles are consumed by
// feature views landing in later issues (#93 home, #103 engine
// dispatch, #119 settings UI); allow dead code until then so the
// check build stays warning-free without fake callers (same
// seam as features::project in features/mod.rs).
#[allow(dead_code)]
pub(crate) mod services;
pub(crate) mod settings_observer;
mod state;
pub(crate) mod tab_bar;
pub(crate) mod test_ui;
pub(crate) mod theme;
pub(crate) mod title_bar;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use easyscanlate_model::Project;

use crate::features::home::HomeView;
use crate::features::home::interactions::HomeEvent;
use crate::features::onboarding::OnboardingPlaceholder;
use crate::features::project::commands::{ProjectCommandEvent, ProjectCommandPolicy};
use crate::features::project::editor_view::ProjectEditor;
use crate::features::project::model::ProjectModel;
use crate::features::settings_ui::SettingsView;
use crate::preflight::{IpcListener, PreflightOutcome};
use self::aurora::{AuroraBackdrop, AuroraCache, logical_size};
use self::commands::{ShellTabPolicy, ShellTabRequest};
use self::services::ShellServices;
use self::settings_observer::SettingsObserver;
use self::tab_bar::{
    SelectFirstPlaceholderTab, SelectHomeTab, SelectSecondPlaceholderTab, ShellTabBar,
    ShellTabSelection,
};
use self::test_ui::TestUiView;
use self::theme::AuroraSettings;
use self::title_bar::ShellTitleBar;
use state::{ActiveView, ShellState};

/// Whether a stored onboarding flag/version pair counts as complete.
/// Mirrors the legacy boot gate (`src/app.rs`): the flag must be set
/// and the stored version must reach the current wizard version, so
/// a stale completion from an older wizard re-gates on this build.
fn is_onboarding_completed(completed: bool, version: u32) -> bool {
    completed && version >= easyscanlate_settings::CURRENT_ONBOARDING_VERSION
}

/// Read onboarding completion from the settings store. Called per
/// render (like the aurora snapshot in `Render`), so a later wizard
/// flipping the stored flag takes effect on the next frame with no
/// extra subscription - the D7 settings entity replaces this read
/// without moving the gate (plan section 4.3).
fn onboarding_completed_from_store() -> bool {
    easyscanlate_settings::get(|s| {
        is_onboarding_completed(s.onboarding_completed, s.onboarding_version)
    })
}

/// Onboarding gate (plan section 4.3): map the raw active view to
/// the view the shell actually hosts for a stored completion state.
/// Incomplete always hosts Onboarding (blocking, as legacy); once
/// complete, a raw Onboarding falls through to Home (there is no
/// onboarding left to show) and other raw views pass through.
fn gated_view(active: ActiveView, onboarding_completed: bool) -> ActiveView {
    if !onboarding_completed {
        return ActiveView::Onboarding;
    }
    match active {
        ActiveView::Onboarding => ActiveView::Home,
        other => other,
    }
}

/// Shell entity: owns startup state and the active placeholder view,
/// composes the custom title bar and document tab bar chrome (issue
/// #90, tab_bar.rs/title_bar.rs) and the active feature view, and hosts
/// Root overlays by delegation (see module docs).
pub(crate) struct AppShell {
    /// Which placeholder feature view is active (pure state, see state.rs).
    state: ShellState,
    /// First .mmtl path from the CLI (double-click association), if any.
    /// Opened by a later Phase 1+ issue; stored here from boot.
    initial_mmtl_path: Option<PathBuf>,
    /// Primary-instance IPC listener, kept alive for the process lifetime
    /// so this process stays single-instance primary. The Phase 7
    /// single-instance consumer polls it; never read in P1-04.
    _ipc_listener: Option<IpcListener>,
    /// P1-06 observer: diffs the persisted aurora/font snapshot each
    /// render and re-applies the theme on change (see
    /// settings_observer.rs; replaced by a D7 entity subscription in
    /// a later phase).
    settings_observer: SettingsObserver,
    /// P1-07 aurora raster cache: retained across frames (elements
    /// are frame-local), keyed by (config, tiny size, rem_size).
    /// See aurora.rs.
    aurora_cache: AuroraCache,
    /// Subscription observing the settings entity in `services`:
    /// applies theme changes through the settings observer when
    /// the GPUI-owned settings value is replaced. Declared before
    /// `services` so field drop order unsubscribes before the
    /// shell releases its service handles at shutdown.
    _settings_subscription: Subscription,
    /// P2-07 shell-owned services, constructed once in
    /// [`AppShell::new`] and cloned (as handles) into features.
    /// See services.rs for ownership and shutdown order.
    services: ShellServices,
    /// The one HomeView entity (P3-01, #104), constructed once here
    /// and hosted whenever the gated active view is Home. Its boot
    /// maintenance task and activation refreshes live in the
    /// feature; the shell only mounts the entity and asks for a
    /// refresh when the user switches to Home.
    home_view: Entity<HomeView>,
    /// The one SettingsView entity (P3-06, #109), constructed once
    /// here with the shell-owned settings entity handle and
    /// opened through the window's Root dialog layer from the
    /// title-bar Settings button. The entity is retained across
    /// openings, so its active tab, per-tab scroll state, and
    /// search text survive close/reopen.
    settings_view: Entity<SettingsView>,
    /// Tracked focus handle of the title-bar Settings button:
    /// the invoking control for the settings dialog, restored
    /// on close by the Dialog layer (and by SettingsView::close
    /// for programmatic closes).
    settings_focus: FocusHandle,
    /// Subscription to HomeView semantic events (P4-01): a
    /// HomeEvent::OpenProject records the path and switches
    /// the gated view to the editor. Declared after home_view
    /// so it drops (unsubscribes) before home_view.
    _home_subscription: Subscription,
    /// The one ProjectEditor entity (P4-01, #120): the
    /// three-pane Dock skeleton, constructed once here
    /// (its DockArea needs the window). It hosts whenever
    /// the gated active view is Editor; loading real
    /// projects into its model is P4-02.
    project_editor: Entity<ProjectEditor>,
    /// Last project path Home asked to open
    /// (HomeEvent::OpenProject), retained as the record of
    /// the last open request; the switch to Editor and the
    /// P4-02 load (io::open_path) happen now.
    opened_project_path: Option<SharedString>,
    /// Latest tab command the placeholder-era shell recorded
    /// instead of executing (P4-05 seam for P4-03/P4-04).
    pending_tab_command: Option<ShellTabRequest>,
    /// Latest project command event from the editor, retained
    /// for its consumer (run entities / export), mirroring
    /// opened_project_path above.
    pending_project_command: Option<ProjectCommandEvent>,
    /// Policies the installed native menus were built from;
    /// refresh_menus reinstalls only when they change.
    installed_menu_policy: Option<(ProjectCommandPolicy, ShellTabPolicy)>,
    /// Subscription to ProjectEditor command events (P4-05):
    /// records the latest request above. Declared after
    /// project_editor like _home_subscription after home_view.
    _project_command_subscription: Subscription,
    /// Observation of the editor for menu-policy refresh
    /// (P4-05): editor state changes reinstall menus when the
    /// derived policies move.
    _project_observe_subscription: Subscription,
    /// Retained application title for the custom title bar, cloned as
    /// a SharedString handle into the frame-local bar (coding guides:
    /// persistent UI text is SharedString state, not rebuilt per render).
    app_title: SharedString,
    /// Focus handle tracked on the shell root. It carries the tab-bar
    /// key context so Ctrl+1 (Home) and Ctrl+2/Ctrl+3 (placeholder
    /// tabs) dispatch while any chrome control - or nothing - has
    /// focus; focused in new() and never re-requested from render.
    shell_focus: FocusHandle,
    /// Scroll handle retained for the document tab bar: owned here so
    /// tab-bar scrolling (overflow) has one lifecycle owner.
    tab_bar_scroll: ScrollHandle,
    /// Selected placeholder document tab index (chrome only). Real
    /// document tab state is P4-03; this index only highlights which
    /// placeholder tab the folder bar shows selected while the editor
    /// placeholder is hosted.
    placeholder_tab_ix: usize,
    /// Fake project tab view (issue #94, test_ui.rs): retained
    /// only when constructed with the test-ui flag. While set,
    /// render dispatch hosts it instead of the gated views; the
    /// raw active view stays Editor on the fake placeholder tab
    /// so the chrome selection lines up when onboarding is
    /// complete.
    test_ui_view: Option<Entity<TestUiView>>,
}

impl AppShell {
    /// Production construction: the test-ui flag follows the
    /// `test-ui` cargo feature (empty feature, no engine crates
    /// linked; see test_ui.rs and crates/app/Cargo.toml).
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        startup: PreflightOutcome,
    ) -> Self {
        Self::new_with_test_ui(window, cx, startup, test_ui::test_ui_enabled_by_feature())
    }

    /// Construction with an explicit test-ui constructor flag
    /// (issue #94, plan section 6.2): `true` retains the fake
    /// project tab view and hosts it at boot, bypassing the
    /// onboarding gate like the legacy `test-ui` boot.
    pub(crate) fn new_with_test_ui(
        window: &mut Window,
        cx: &mut Context<Self>,
        startup: PreflightOutcome,
        test_ui_enabled: bool,
    ) -> Self {
        // Window close guard stub (plan section 3.3): registered while the
        // window is available in the open_window builder. The callback
        // captures this entity weakly (guide: no strong back-reference);
        // a released shell cannot block the close, so it allows it. The
        // stub always returns true today - no project tabs exist yet; the
        // dirty-tab AlertDialog flow replaces it without moving the
        // registration site.
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_window, app| {
            this.update(app, |shell, _cx| shell.should_close())
                .unwrap_or(true)
        });
        // Shell-owned services, constructed exactly once (P2-07):
        // the settings entity from the store snapshot bootstrap
        // already initialized, the translation session from that
        // same snapshot, the empty engine pool, the updater.
        let services = ShellServices::new(cx);
        // Theme sync on settings-entity changes (ADR-0001 D7): the
        // observer's last-applied guard is shared with the render-
        // time poll, so each change applies exactly once whichever
        // path sees it first.
        let settings_subscription = {
            let settings = services.settings().clone();
            cx.observe(&settings, |this, _settings, cx| {
                this.settings_observer.poll(cx);
            })
        };
        let home_view = cx.new(|cx| HomeView::new(cx));
        // test-ui fake tab (#94): retained only under the flag.
        // Its model is populated through the ProjectModel event
        // path inside TestUiView::new (features/project/fake.rs).
        let test_ui_view = if test_ui_enabled {
            Some(cx.new(|cx| TestUiView::new(cx)))
        } else {
            None
        };
        // Home OpenProject seam (P4-01): the shell reacts by
        // recording the path and hosting the editor; loading
        // the project itself is P4-02.
        let home_subscription =
            cx.subscribe(&home_view, |this, _home, event: &HomeEvent, cx| {
                this.on_home_event(event, cx);
            });
        // ProjectEditor (P4-01, #120), built once here: the
        // DockArea needs the window. Under test-ui it wraps
        // the fake project model (the fake tab view still
        // renders in test-ui mode, unchanged); production
        // starts from an empty model until P4-02 loads into it.
        let editor_model = match &test_ui_view {
            Some(view) => view.read(cx).model().clone(),
            None => cx.new(|_| ProjectModel::new(Project::new())),
        };
        let editor_model_for_initial = editor_model.clone();
        let editor_translation_session = services.translation_session().clone();
        let project_editor = cx.new(|cx| {
            ProjectEditor::new_with_session(
                window,
                editor_model,
                editor_translation_session,
                cx,
            )
        });
        // Initial .mmtl path from the CLI / file association
        // (issue #121): hand it to the P4-02 loader now that
        // the editor (and its model) exists. Skipped under
        // test-ui, whose fake model must stay fake.
        if !test_ui_enabled {
            if let Some(path) = &startup.initial_mmtl_path {
                crate::features::project::io::open_path(
                    editor_model_for_initial,
                    path.clone(),
                    cx,
                );
            }
        }
        // Project command seam (P4-05): editor command events
        // are recorded for their consumer (P4-02/runs), and
        // editor changes refresh the native menu policies.
        let project_command_subscription =
            cx.subscribe(&project_editor, |this, _editor, event: &ProjectCommandEvent, cx| {
                this.pending_project_command = Some(event.clone());
                cx.notify();
            });
        let project_observe_subscription =
            cx.observe(&project_editor, |this, _editor, cx| {
                this.refresh_menus(cx);
            });
        let mut shell_state = ShellState::new();
        if test_ui_enabled {
            // Start on the editor placeholder whose tab-bar entry
            // is the pre-existing fake project placeholder tab.
            let _ = shell_state.set_active_view(ActiveView::Editor);
        }
        // Settings dialog shell (P3-06, #109): constructed once
        // with the shell-owned settings entity handle (ADR-0001
        // D7); opened later through the Root dialog layer, never
        // a second Root or a rendered overlay.
        let settings_view = {
            let settings = services.settings().clone();
            let translation_session = services.translation_session().clone();
            let updater = *services.updater();
            cx.new(|cx| SettingsView::new(window, cx, settings, translation_session, updater))
        };
        let settings_focus = cx.focus_handle().tab_stop(true);
        // Tab-bar keyboard chrome (issue #90, plan section 4.3): Ctrl+1
        // is Home, Ctrl+2/Ctrl+3 are the placeholder document tabs. The
        // bindings are scoped to the shell key context tracked on the
        // root below, so they cannot fire from feature views that set
        // their own context. Bound here, while the shell is built,
        // before the first frame can dispatch.
        cx.bind_keys([
            KeyBinding::new(
                tab_bar::KEY_SELECT_HOME,
                SelectHomeTab,
                Some(tab_bar::TAB_BAR_KEY_CONTEXT),
            ),
            KeyBinding::new(
                tab_bar::KEY_SELECT_FIRST_PLACEHOLDER_TAB,
                SelectFirstPlaceholderTab,
                Some(tab_bar::TAB_BAR_KEY_CONTEXT),
            ),
            KeyBinding::new(
                tab_bar::KEY_SELECT_SECOND_PLACEHOLDER_TAB,
                SelectSecondPlaceholderTab,
                Some(tab_bar::TAB_BAR_KEY_CONTEXT),
            ),
        ]);
        // Project-editor and shell tab commands (P4-05, #124):
        // registered here, before the first menus install in
        // refresh_menus at construction tail (menus bake the
        // keymap shortcuts at build time).
        crate::features::project::commands::bind_keys(cx);
        self::commands::bind_keys(cx);
        // Native window title for taskbar/Alt-Tab: the visible title
        // is the custom TitleBar (ADR-0001 P0-02/D8, opened with
        // TitleBar::window_options() in bootstrap); this only labels
        // the window to the OS shell.
        window.set_window_title("EasyScanlate");
        let shell_focus = cx.focus_handle();
        shell_focus.focus(window, cx);
        let mut shell = Self {
            state: shell_state,
            initial_mmtl_path: startup.initial_mmtl_path,
            _ipc_listener: startup.ipc_listener,
            settings_observer: SettingsObserver::new(),
            aurora_cache: AuroraCache::default(),
            _settings_subscription: settings_subscription,
            services,
            home_view,
            settings_view,
            settings_focus,
            _home_subscription: home_subscription,
            project_editor,
            opened_project_path: None,
            pending_tab_command: None,
            pending_project_command: None,
            installed_menu_policy: None,
            _project_command_subscription: project_command_subscription,
            _project_observe_subscription: project_observe_subscription,
            app_title: SharedString::from("EasyScanlate"),
            shell_focus,
            tab_bar_scroll: ScrollHandle::new(),
            placeholder_tab_ix: if test_ui_enabled { 1 } else { 0 },
            test_ui_view,
        };
        // First native-menus install, after every binding
        // above is registered (P4-05).
        shell.refresh_menus(cx);
        shell
    }

    /// The shell-owned services bundle. Features clone the
    /// individual handles from here (settings entity, translation
    /// session, engine pool, updater) instead of constructing
    /// their own or reading a Global.
    pub(crate) fn services(&self) -> &ShellServices {
        &self.services
    }

    pub(crate) fn initial_mmtl_path(&self) -> Option<&Path> {
        self.initial_mmtl_path.as_deref()
    }

    /// Whether this shell was constructed with the test-ui
    /// flag and therefore hosts the fake project tab (#94).
    pub(crate) fn is_test_ui(&self) -> bool {
        self.test_ui_view.is_some()
    }

    /// The retained fake project tab view, when test-ui is on.
    pub(crate) fn test_ui_view(&self) -> Option<&Entity<TestUiView>> {
        self.test_ui_view.as_ref()
    }

    /// The retained ProjectEditor entity (P4-01).
    pub(crate) fn project_editor(&self) -> &Entity<ProjectEditor> {
        &self.project_editor
    }

    /// Last project path Home asked to open, awaiting the
    /// P4-02 load consumer.
    pub(crate) fn opened_project_path(&self) -> Option<&SharedString> {
        self.opened_project_path.as_ref()
    }

    /// Latest recorded tab command awaiting its consumer
    /// (P4-05 seam; see ShellTabRequest).
    #[allow(dead_code)]
    pub(crate) fn pending_tab_command(&self) -> Option<&ShellTabRequest> {
        self.pending_tab_command.as_ref()
    }

    /// Latest recorded project command event from the editor,
    /// awaiting its consumer (run entities / export).
    #[allow(dead_code)]
    pub(crate) fn pending_project_command(&self) -> Option<&ProjectCommandEvent> {
        self.pending_project_command.as_ref()
    }

    /// Home semantic events (P4-01): opening a project
    /// records its path, hosts the editor, and hands the
    /// path to the P4-02 loader (dedup + off-thread load
    /// into the editor's model live in io.rs).
    fn on_home_event(&mut self, event: &HomeEvent, cx: &mut Context<Self>) {
        match event {
            HomeEvent::OpenProject(path) => {
                self.opened_project_path = Some(path.clone());
                self.set_active_view(ActiveView::Editor, cx);
                let model = self.project_editor.read(cx).model().clone();
                crate::features::project::io::open_path(
                    model,
                    PathBuf::from(path.as_ref()),
                    cx,
                );
            }
        }
    }

    pub(crate) fn active_view(&self) -> ActiveView {
        self.state.active_view()
    }

    /// Active view after the onboarding gate: the raw switch state
    /// mapped through the stored completion flag (see [`gated_view`]).
    /// Render dispatch and the tab-bar selection both read this, so
    /// the chrome never advertises a view the gate would not host.
    fn gated_active_view(&self) -> ActiveView {
        gated_view(self.active_view(), onboarding_completed_from_store())
    }

    /// Switch the hosted placeholder view. Notifies exactly once when the
    /// view actually changes; a same-view switch is a no-op.
    pub(crate) fn set_active_view(&mut self, view: ActiveView, cx: &mut Context<Self>) {
        if self.state.set_active_view(view) {
            // Activation refresh (P3-01): Home re-reads its
            // recents/series snapshots when it becomes visible, so
            // store writes made while it was hidden show up. The
            // initial gated Home at boot is covered by HomeView's
            // construction snapshot + maintenance completion.
            if view == ActiveView::Home {
                self.home_view
                    .update(cx, |home, cx| home.refresh_on_activation(cx));
            }
            // Tab-command policy reads the gated view (P4-05).
            self.refresh_menus(cx);
            cx.notify();
        }
    }

    /// Current chrome selection (Home entry vs placeholder document
    /// tab), derived from the gated active view (P1-08: the tab bar
    /// reads the same view the dispatch hosts, so incomplete
    /// onboarding selects no entry) plus the retained placeholder
    /// index. This is the value the tab bar renders controlled.
    pub(crate) fn tab_selection(&self) -> ShellTabSelection {
        ShellTabSelection::for_active_view(self.gated_active_view(), self.placeholder_tab_ix)
    }

    /// Selected placeholder document tab index (chrome only; real
    /// document tab state is P4-03).
    pub(crate) fn placeholder_tab_ix(&self) -> usize {
        self.placeholder_tab_ix
    }

    /// Select the Home entry: hosts the Home placeholder view. A
    /// same-view selection is a no-op through set_active_view.
    pub(crate) fn select_home(&mut self, cx: &mut Context<Self>) {
        self.set_active_view(ActiveView::Home, cx);
    }

    /// Select a placeholder document tab by tab-bar index: hosts the
    /// editor placeholder and highlights that tab. Notifies exactly
    /// once when either the view or the highlighted tab changes; an
    /// unknown index or a repeat selection notifies zero times.
    pub(crate) fn select_placeholder_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let ShellTabSelection::Placeholder(pix) =
            ShellTabSelection::placeholder_for_tab_index(ix).unwrap_or(ShellTabSelection::None)
        else {
            return;
        };
        let view_changed = self.state.set_active_view(ActiveView::Editor);
        let tab_changed = self.placeholder_tab_ix != pix;
        self.placeholder_tab_ix = pix;
        if view_changed || tab_changed {
            cx.notify();
        }
    }

    fn on_select_home_tab(
        &mut self,
        _action: &SelectHomeTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_home(cx);
    }

    fn on_select_first_placeholder_tab(
        &mut self,
        _action: &SelectFirstPlaceholderTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_placeholder_tab(0, cx);
    }

    fn on_select_second_placeholder_tab(
        &mut self,
        _action: &SelectSecondPlaceholderTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_placeholder_tab(1, cx);
    }

    /// Close guard stub: invoked by the `on_window_should_close` callback
    /// for every platform close request. Always allows the close until
    /// dirty project tabs exist to confirm against (plan section 3.3).
    pub(crate) fn should_close(&mut self) -> bool {
        true
    }

    /// Custom title bar (title_bar.rs): the kit TitleBar owns dragging
    /// and the caption buttons; the shell supplies the retained title,
    /// the Settings button's tracked focus handle, and its open
    /// handler (P3-06). This is the only chrome path - the window was
    /// opened with TitleBar::window_options(), so no native title bar
    /// exists behind it (ADR-0001 P0-02/D8).
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        ShellTitleBar::new(self.app_title.clone(), self.settings_focus.clone())
            .on_settings_click(cx.listener(|this, _event, window, cx| {
                this.open_settings(window, cx);
            }))
    }

    /// Open the settings dialog through the window's Root layer
    /// (P3-06, #109), with the title-bar Settings button as the
    /// invoking control whose focus is restored on close. The
    /// dialog entity is retained by the shell; opening while it
    /// is already open is a no-op in SettingsView::open.
    fn open_settings(&self, window: &mut Window, cx: &mut App) {
        SettingsView::open(
            &self.settings_view,
            Some(self.settings_focus.clone()),
            window,
            cx,
        );
    }

    /// Document tab bar chrome (tab_bar.rs): a distinct Home entry
    /// plus folder placeholder tabs with overflow handling. Controlled:
    /// the shell passes its selection in and applies click requests
    /// through select_home / select_placeholder_tab. No document tab
    /// state beyond the selected placeholder index lives here.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        ShellTabBar::new(self.tab_selection(), self.tab_bar_scroll.clone())
            .on_home_click(cx.listener(|this, _event, _window, cx| {
                this.select_home(cx);
            }))
            .on_tab_click(cx.listener(|this, index, _window, cx| {
                this.select_placeholder_tab(*index, cx);
            }))
    }

    /// Render dispatch to the feature views. No feature logic
    /// beyond composition lives here. Onboarding/Editor dispatch goes
    /// through the onboarding gate (see module docs): Home mounts
    /// the retained HomeView entity (P3-01), Onboarding the P1-08
    /// placeholder, and Editor mounts the retained ProjectEditor
    /// (P4-01). Arms unify as AnyElement because each hosted view
    /// is a distinct type.
    fn render_active_view(&self, _cx: &mut Context<Self>) -> AnyElement {
        // test-ui (#94): the fake tab bypasses the onboarding
        // gate entirely, mirroring the legacy test-ui boot.
        if let Some(view) = &self.test_ui_view {
            return view.clone().into_any_element();
        }
        match self.gated_active_view() {
            ActiveView::Onboarding => OnboardingPlaceholder::new().into_any_element(),
            ActiveView::Home => self.home_view.clone().into_any_element(),
            ActiveView::Editor => self.project_editor.clone().into_any_element(),
        }
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Settings observer (P1-06): applies a changed aurora/font
        // snapshot through Theme::update (guide: the only theme write
        // path) before this frame reads theme tokens. Unchanged
        // snapshots are a pure comparison, so this converges.
        self.settings_observer.poll(cx);
        // Aurora backdrop (P1-07): cached raster behind content,
        // resolved from theme tokens + the settings snapshot scalars.
        // The observer just synced the theme from the same snapshot,
        // so blob colors/count/dark agree within this frame. Cache
        // hits clone an Arc only; rasterization happens on misses.
        let settings = AuroraSettings::from_store();
        let backdrop = AuroraBackdrop::cached(
            &mut self.aurora_cache,
            cx.theme(),
            settings.blob_count,
            settings.is_dark,
            logical_size(window.viewport_size()),
            window.rem_size(),
        );
        div()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Tab-bar keyboard context (issue #90): the tracked shell
            // focus keeps Ctrl+1/Ctrl+2/Ctrl+3 dispatchable from any
            // chrome control, and the actions land on this root.
            .track_focus(&self.shell_focus)
            .key_context(tab_bar::TAB_BAR_KEY_CONTEXT)
            .on_action(cx.listener(Self::on_select_home_tab))
            .on_action(cx.listener(Self::on_select_first_placeholder_tab))
            .on_action(cx.listener(Self::on_select_second_placeholder_tab))
            .on_action(cx.listener(Self::on_action_new_tab))
            .on_action(cx.listener(Self::on_action_close_tab))
            .on_action(cx.listener(Self::on_action_close_all_tabs))
            .on_action(cx.listener(Self::on_action_next_tab))
            .on_action(cx.listener(Self::on_action_prev_tab))
            .on_action(cx.listener(Self::on_action_select_tab))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(backdrop),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(self.render_title_bar(cx))
                    .child(self.render_tab_bar(cx))
                    .child(self.render_active_view(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::{
        ActiveView, AppShell, ShellTabSelection, gated_view, is_onboarding_completed,
    };
    use crate::bootstrap::init_app;
    use crate::preflight::PreflightOutcome;

    fn startup() -> PreflightOutcome {
        PreflightOutcome {
            initial_mmtl_path: None,
            ipc_listener: None,
        }
    }

    /// Onboarding gate, both stored states (issue #93 acceptance):
    /// incomplete blocks every raw view onto Onboarding; complete
    /// falls a raw Onboarding through to Home and passes the rest.
    /// Pure mapping only - tests must not write the shared settings
    /// store (process-global, persists to disk; see settings_observer
    /// tests), so the flag/version pair is fed directly.
    #[test]
    fn onboarding_gate_switches_on_stored_flag() {
        for view in ActiveView::ALL {
            assert_eq!(
                gated_view(view, false),
                ActiveView::Onboarding,
                "incomplete onboarding must host {view:?} as Onboarding"
            );
        }
        assert_eq!(gated_view(ActiveView::Onboarding, true), ActiveView::Home);
        assert_eq!(gated_view(ActiveView::Home, true), ActiveView::Home);
        assert_eq!(gated_view(ActiveView::Editor, true), ActiveView::Editor);
    }

    #[test]
    fn onboarding_completion_requires_current_version() {
        let current = easyscanlate_settings::CURRENT_ONBOARDING_VERSION;
        assert!(is_onboarding_completed(true, current));
        assert!(is_onboarding_completed(true, current + 1));
        // Flag set by an older wizard version does not count complete.
        assert!(!is_onboarding_completed(true, current - 1));
        assert!(!is_onboarding_completed(false, current));
    }

    /// Active-view switching through the shell method: starts on
    /// Onboarding, each real switch notifies observers exactly once, a
    /// same-view switch notifies zero times, every state renders, and the
    /// registered close guard stub is invoked by a platform close request
    /// and allows it.
    #[gpui_kit::test]
    fn active_view_switching_notifies_once_per_change(cx: &mut TestAppContext) {
        // Production init sequence first (kit init + settings + theme sync
        // before any view), so the render below can read theme tokens.
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Onboarding
        );
        cx.update(|window, cx| window.render_frame(cx));

        // Count notifications delivered to observers of the shell entity.
        let notifications = Rc::new(Cell::new(0usize));
        let seen = notifications.clone();
        let _subscription = cx.update(|_window, cx| {
            cx.observe(&shell, move |_entity, _cx| seen.set(seen.get() + 1))
        });

        shell.update(cx, |shell, cx| shell.set_active_view(ActiveView::Home, cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Home
        );
        assert_eq!(notifications.get(), 1);
        cx.update(|window, cx| window.render_frame(cx));

        // Same-view switch: no state change, no notification.
        shell.update(cx, |shell, cx| shell.set_active_view(ActiveView::Home, cx));
        cx.run_until_parked();
        assert_eq!(notifications.get(), 1);

        shell.update(cx, |shell, cx| shell.set_active_view(ActiveView::Editor, cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(notifications.get(), 2);
        cx.update(|window, cx| window.render_frame(cx));

        shell.update(cx, |shell, cx| shell.set_active_view(ActiveView::Onboarding, cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Onboarding
        );
        assert_eq!(notifications.get(), 3);

        // Close guard stub: the platform close request reaches the handler
        // registered in AppShell::new and is allowed through.
        assert!(cx.simulate_close(), "close guard stub must allow close");
    }

    /// Home OpenProject wiring (P4-01): opening an existing
    /// project from Home records the path, switches the raw
    /// view to Editor, and the retained editor entity is the
    /// same one the shell built at startup. Loading the
    /// project into the editor is P4-02.
    #[gpui_kit::test]
    fn home_open_project_switches_to_editor(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-open-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("solo.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");
        let path = file.to_string_lossy().to_string();

        let editor_id =
            shell.read_with(cx, |shell, _cx| shell.project_editor().entity_id());
        let home_view = shell.read_with(cx, |shell, _cx| shell.home_view.clone());
        let opened = home_view.update(cx, |home, cx| {
            home.open_project_path(&gpui_kit::SharedString::from(path.clone()), cx)
        });
        assert!(opened);
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell
                .opened_project_path()
                .map(|path| path.as_ref().to_owned())),
            Some(path)
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.project_editor().entity_id()),
            editor_id,
            "the editor entity is retained, not rebuilt per open"
        );

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    /// The shell owns the one services bundle: a bundle cloned out
    /// of the shell shares its settings and translation-session
    /// entities, and a replacement through the clone is visible
    /// through the shell's own handles (features clone from here
    /// instead of constructing their own services).
    #[gpui_kit::test]
    fn shell_owns_the_one_services_bundle(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));

        let services = shell.read_with(cx, |shell, _cx| shell.services().clone());
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell
                .services()
                .translation_session()
                .entity_id()),
            services.translation_session().entity_id()
        );

        let replacement = easyscanlate_settings::Settings {
            ui_font_size: 20,
            ..easyscanlate_settings::Settings::default()
        };
        services
            .settings()
            .update(cx, |state, cx| state.replace(replacement, cx));
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .services()
                .settings()
                .read(cx)
                .revision()),
            1,
            "the shell's settings entity sees the clone's replacement"
        );
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .services()
                .settings()
                .read(cx)
                .settings()
                .ui_font_size),
            20
        );
    }

    /// Visual/interaction test for the shell chrome (issue #90): the
    /// custom title bar content is drawn at the top, the tab row below
    /// it renders the Home entry plus both placeholder tabs, clicking
    /// a placeholder tab selects it, clicking Home selects Home, the
    /// Ctrl-key actions dispatch through the shell focus path, and at
    /// a narrow window width the Home entry stays in the window while
    /// tab widths stay capped (overflow handling). Tab selection is
    /// asserted through the onboarding gate (P1-08: selection derives
    /// from the gated view, and tests never write the shared settings
    /// store), alongside the store-independent raw view and retained
    /// placeholder index the clicks actually move. Caption-button
    /// behavior itself is the kit TitleBar's own tested contract.
    #[gpui_kit::test]
    fn chrome_renders_and_selects_home_and_placeholder_tabs(cx: &mut TestAppContext) {
        use gpui_kit::component::TITLE_BAR_HEIGHT;
        use gpui_kit::{Modifiers, MouseButton, px, size};

        // Production init sequence first, as in the test above.
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.tab_selection()),
            shell.read_with(cx, |shell, _cx| ShellTabSelection::for_active_view(
                shell.gated_active_view(),
                shell.placeholder_tab_ix()
            )),
            "tab selection derives from the gated view, not the raw view"
        );

        let title = cx
            .debug_bounds(super::title_bar::TITLE_BAR_CONTENT_SELECTOR)
            .expect("custom title bar content is drawn");
        // The kit bar centers its content row inside its fixed
        // height, so assert containment in that first bar-height
        // band rather than a literal y of zero.
        assert!(
            f32::from(title.origin.y) < f32::from(TITLE_BAR_HEIGHT)
                && f32::from(title.origin.y) + f32::from(title.size.height)
                    <= f32::from(TITLE_BAR_HEIGHT) + 1.0
                && f32::from(title.size.height) > 0.0,
            "title bar content sits inside the top title bar"
        );
        let tab_bar = cx
            .debug_bounds(super::tab_bar::TAB_BAR_SELECTOR)
            .expect("tab bar row is drawn");
        assert!(
            f32::from(tab_bar.origin.y) >= f32::from(title.origin.y) + f32::from(title.size.height),
            "tab bar row is below the title bar"
        );
        assert!(
            cx.debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
                .expect("Home entry is drawn")
                .size
                .width
                > px(0.),
            "Home entry has non-zero width"
        );
        assert!(
            cx.debug_bounds("shell-placeholder-tab-0").is_some(),
            "first placeholder tab is drawn"
        );

        // Click the second placeholder tab: editor placeholder hosts
        // and that tab becomes the selection.
        let tab = cx
            .debug_bounds("shell-placeholder-tab-1")
            .expect("second placeholder tab is drawn");
        cx.simulate_mouse_down(tab.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(tab.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(shell.read_with(cx, |shell, _cx| shell.placeholder_tab_ix()), 1);
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.tab_selection()),
            shell.read_with(cx, |shell, _cx| ShellTabSelection::for_active_view(
                shell.gated_active_view(),
                shell.placeholder_tab_ix()
            )),
            "tab selection derives from the gated view, not the raw view"
        );

        // Click the distinct Home entry: Home hosts, no document tab
        // is selected.
        cx.update(|window, cx| window.render_frame(cx));
        let home = cx
            .debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
            .expect("Home entry is drawn");
        cx.simulate_mouse_down(home.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(home.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Home
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.tab_selection()),
            shell.read_with(cx, |shell, _cx| ShellTabSelection::for_active_view(
                shell.gated_active_view(),
                shell.placeholder_tab_ix()
            )),
            "tab selection derives from the gated view, not the raw view"
        );

        // Keyboard path: dispatching the Ctrl+2 action through the
        // shell focus handle selects the first placeholder tab,
        // distinct from the Ctrl+1 Home action.
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        cx.update(|window, cx| {
            shell_focus.dispatch_action(&super::tab_bar::SelectFirstPlaceholderTab, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(shell.read_with(cx, |shell, _cx| shell.placeholder_tab_ix()), 0);

        // Narrow window: the Home entry and the first tab stay inside
        // the window and the tab width remains capped (the overflow
        // menu/truncation configuration in tab_bar.rs), not clipped
        // mid-glyph by the window edge.
        cx.simulate_resize(size(px(220.), px(600.)));
        cx.update(|window, cx| window.render_frame(cx));
        let home = cx
            .debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
            .expect("Home entry is drawn at narrow width");
        assert!(
            f32::from(home.origin.x) + f32::from(home.size.width) <= 220.0,
            "Home entry fits a narrow window"
        );
        let tab = cx
            .debug_bounds("shell-placeholder-tab-0")
            .expect("first placeholder tab is drawn at narrow width");
        assert!(
            f32::from(tab.size.width) <= f32::from(super::tab_bar::MAX_TAB_WIDTH),
            "placeholder tab width stays capped at narrow width"
        );
    }

    /// Settings dialog from the shell (P3-06, #109): clicking the
    /// title-bar Settings button opens the Root-hosted settings
    /// dialog with the search input focused; closing it through
    /// the entity returns focus to the Settings button.
    ///
    /// Uses a real open_window (NewProjectDialog root-test
    /// precedent): add_window_view does not install the
    /// component Root entity the dialog layer looks up, so
    /// window.open_dialog would panic there (gpui-component
    /// root.rs: "component window state is missing").
    #[gpui_kit::test]
    fn settings_button_opens_dialog_and_close_restores_focus(cx: &mut TestAppContext) {
        use gpui_kit::AppContext as _;
        use gpui_kit::Focusable as _;
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, WindowOptions};

        /// The output of a task the test has already run to
        /// completion (same helper shape as the dialog tests).
        fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
            use std::future::Future as _;
            let mut task = std::pin::pin!(task);
            match task
                .as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            {
                std::task::Poll::Ready(output) => output,
                std::task::Poll::Pending => {
                    panic!("the task has not finished; run the executor first")
                }
            }
        }

        cx.update(init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| AppShell::new(window, cx, startup()))
            })
        });
        cx.run_until_parked();
        let (handle, shell) = ready(opening).expect("shell window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);

        let settings_view = shell.read_with(cx, |shell, _cx| shell.settings_view.clone());
        let settings_focus = shell.read_with(cx, |shell, _cx| shell.settings_focus.clone());
        assert!(!settings_view.read_with(cx, |view, _cx| view.is_open()));

        vcx.update(|window, cx| window.render_frame(cx));
        let button = vcx
            .debug_bounds(super::title_bar::SETTINGS_BUTTON_SELECTOR)
            .expect("Settings button is drawn in the title bar");
        vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "Settings button must open the settings dialog"
        );
        let search_input =
            settings_view.read_with(cx, |view, _cx| view.search().input().clone());
        vcx.update(|window, cx| {
            assert!(
                search_input.read(cx).focus_handle(cx).is_focused(window),
                "opening settings must focus the search input"
            );
        });

        vcx.update(|window, cx| {
            settings_view.update(cx, |view, cx| view.close(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!settings_view.read_with(cx, |view, _cx| view.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                settings_focus.is_focused(window),
                "closing settings must restore focus to the Settings button"
            );
        });
    }
}
