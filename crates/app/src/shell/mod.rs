//! Application shell: the single view mounted under the window's one
//! Root by crate::bootstrap (guide: coding-guides Bootstrap section,
//! plan section 3.3).
//!
//! The shell is a thin composition layer: it owns the P1-02 preflight
//! outcome for the process lifetime (the primary single-instance listener
//! must stay alive or a second launch would also become primary), the
//! active feature view, and the window close guard. Feature logic
//! stays in the feature views it hosts; today those are Home, the
//! onboarding wizard, and project-editor document tabs dispatched
//! from [`ActiveView`].
//!
//! Onboarding gate (P1-08, plan section 4.3): each render reads the
//! onboarding completion flag from the settings store and maps the
//! raw active view through [`gated_view`] - incomplete always hosts
//! the retained onboarding wizard (#118), complete hosts Home unless the editor
//! is explicitly active. The gate lives in the shell
//! dispatch only, so the raw active view and its notify-once switch
//! (P1-04) are unchanged for the document tab bar scaffold.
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
//! Project editor (P4-01, #120): the shell owns the boot
//! ProjectEditor entity and hosts it for the Editor view
//! before any document opens; HomeView's OpenProject event
//! switches to the editor and records the path.
//!
//! Document tabs (P4-03, #122): the shell owns the open
//! document list - one DocumentTab per open project, each
//! with a stable id, its ProjectModel and its ProjectEditor
//! - plus the retained active index. Opening a path dedups
//! against that list (plan section 4.2: dedup stays a shell
//! method), activates the existing tab instead of reloading,
//! and otherwise creates a tab (the first adopts the clean
//! boot editor) and hands the path to the P4-02 loader
//! (features::project::io::open_path), which loads off-thread
//! into the tab model. Tab titles and dirty dots are read
//! live from the tab models at render; clean tabs close
//! immediately, dirty closes block into close_pending for the
//! P4-04 (#123) confirm dialog (close_guard.rs). Home subscription
//! events carry no Window, so their opens are deferred to
//! the top of the next render, where editors can be built.
//!
//! Project-open splash (SH-01, #323): while the active document
//! tab's `.mmtl` load is in flight, the shell layers the legacy
//! blocking card over the content (loading_splash.rs) instead of
//! exposing the empty editor: the title strip is dimmed but stays
//! interactive, and the content area shows a centered
//! "Opening project..." card with the cycling 11px status line.
//! Home hides the splash without cancelling the load; the tab
//! model's loading flag is the one gate.
//!
//! New Project workflow (P3-03, #251): the shell owns the one
//! retained `NewProjectDialog` and opens it from Home's New Project
//! event at render-top (HomeEvent carries no Window), passing the
//! sidebar button focus for Cancel restoration. CreateRequested
//! queues a background worker (`features::home::new_project::create`)
//! that resolves the source images, probes dimensions, assigns the
//! series, and writes the `.mmtl`; the completion opens it through
//! the normal `open_document_path` funnel. ProjectDropped on the
//! dialog routes through the same pending-open funnel. Destination
//! comes from the dialog's "Save to" field (NP-01, legacy
//! project_location): the chosen `.mmtl` path, with a ` (n)` suffix
//! rather than overwriting an existing file.
//!
//! External file drop (P7-02, #157): the shell root registers
//! the GPUI ExternalPaths drag listeners (`platform/file_drop.rs`
//! owns the pure routing). A drop anywhere on the main window
//! opens every dropped .mmtl through the same pending-open
//! funnel as HomeEvent::OpenProject (dedup-activate plus the
//! P4-02 loader); images and folders outside the New Project
//! dialog are ignored (legacy parity -- the dialog intake owns
//! them, #107), and the hover state paints a primary drop ring
//! over the window while an external drag hovers.
//!
//! Single-instance IPC consumer (P7-01, #156, plan sections
//! 6.3/11.1): when preflight made this process primary, a
//! producer thread polling the listener socket
//! (`platform/single_instance.rs`, the section 6.1 bridge)
//! forwards parsed second-launch batches over std mpsc to one
//! retained foreground consumer task. Forwards feed the same
//! pending-open funnel as the drop and Home opens, and stage
//! a render-top `window.activate_window()` so a forwarded
//! .mmtl (or a bare focus launch) opens and focuses here
//! instead of spawning a second window. Dropping the shell
//! drops the consumer task and joins the producer thread,
//! which owns the listener socket: clean shutdown.
//!
//! Commands and menus (P4-05, #124): shell/commands.rs owns
//! the document-tab Actions and their handlers on the shell
//! root; shell/menus.rs builds the native File/Edit/Run/View/
//! Window menus from the one command policies. Bindings are
//! registered in new() before the first menus install, and
//! refresh_menus reinstalls when policies change.
//!
//! Window lifecycle (P4-04, #123, plan section 3.3): shutdown stays the
//! framework default (quit when the last window closes), but the guard
//! registered in [`AppShell::new`] ('window.on_window_should_close')
//! blocks every dirty close into the shell-owned 'close_pending'
//! state machine in close_guard.rs - platform closes and per-tab
//! closes share one Root dialog (Save All / Close Without Saving /
//! Cancel). The shell also owns the autosave loop
//! (features/project/autosave.rs: one retained foreground timer task,
//! legacy 'handle_tick' throttle as a pure function, plan section
//! 6.3): dirty pathed tabs autosave on the settings interval, a
//! fresher backup found after load prompts Load/Discard/Later, and
//! manual saves clear the backup (observed clean on the next tick).
//!
//! Update flow (P7-03, #158): the shell owns the one
//! UpdateFlow entity (platform/updater.rs) built from the
//! services updater handle; it observes the flow (re-render
//! on change) and hosts its Root popup from the render-top
//! dialog pass (update_dialog.rs), below close/autosave/
//! onboarding precedence. The Advanced tab's Updates card
//! shares the same flow via SettingsView::set_update_flow.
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
pub(crate) mod close_guard;
pub(crate) mod commands;
pub(crate) mod export_progress;
pub(crate) mod loading_splash;
pub(crate) mod menus;
pub(crate) mod segmented;
// The services bundle's individual handles are consumed by
// feature views landing in later issues (#93 home, #103 engine
// dispatch, #119 settings UI); allow dead code until then so the
// check build stays warning-free without fake callers (same
// seam as features::project in features/mod.rs).
pub(crate) mod services;
pub(crate) mod update_dialog;
pub(crate) mod settings_observer;
mod state;
pub(crate) mod tab_bar;
pub(crate) mod test_ui;
#[cfg(test)]
mod engine_wiring_tests;
pub(crate) mod theme;
pub(crate) mod title_bar;
pub(crate) mod window_state;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use easyscanlate_mmtl::InpaintImageData;
use easyscanlate_model::{ImageId, Project};

use crate::features::home::HomeView;
use crate::features::home::home_view::HomeSnapshot;
use crate::features::home::interactions::HomeEvent;
use crate::features::home::new_project::{
    CreatedProject, NewProjectCreateRequest, NewProjectDialog, NewProjectDialogEvent,
    create_project,
};
use crate::features::onboarding::{OnboardingEvent, OnboardingView};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::DialogId;

use crate::features::project::autosave::{
    AutosaveFound, clear_autosave, clear_autosave_dir, find_fresher_autosave,
    format_saved_at, load_autosave_project, now_unix, should_autosave, write_autosave,
};
use crate::features::project::commands::{ProjectCommandEvent, ProjectCommandPolicy};
use crate::features::project::io::{
    inpaint_save_payload, normalize_mmtl_path, record_opened, resolve_inpaint_payload,
    save_project_to_disk,
};
use crate::features::project::page_cache::{InpaintLayerPixels, PageInpaintLayer};
use crate::features::project::editor_view::ProjectEditor;
use crate::features::project::engine_wiring::EngineWiring;
use crate::features::project::model::ProjectModel;
use crate::features::project::project_settings::project_title;
use crate::features::project::runs::export::ExportOverlayState;
use crate::features::settings_ui::{SettingsView, SettingsViewEvent};
use crate::features::settings_ui::navigation::SettingsTab;
use crate::platform::errors::{
    ErrorDialogSpec, ErrorRetry, show_error_dialog_with_retry_on_active_window,
};
use crate::preflight::PreflightOutcome;
use self::aurora::{AuroraBackdrop, AuroraCache, logical_size};
use self::commands::ShellTabPolicy;
use self::export_progress::ExportOverlay;
use self::loading_splash::OpenSplash;
use crate::platform::updater::UpdateFlow;
use self::services::ShellServices;
use self::settings_observer::SettingsObserver;
use self::tab_bar::{DocumentTabId, DocumentTabSnapshot, ShellTabBar, ShellTabSelection};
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

/// One open document: the shell-owned tab record (P4-03, #122,
/// plan section 4.3). Each tab owns the model and editor handles
/// for its project; the shell keeps the list in display order
/// and the retained active index. Subscriptions observe the
/// model and editor for the tab's whole lifetime so dirty dots,
/// titles, and menu policies re-render when they change, and
/// record editor command events like the boot editor does.
struct DocumentTab {
    id: DocumentTabId,
    model: Entity<ProjectModel>,
    editor: Entity<ProjectEditor>,
    /// Normalized path requested at open time, retained until
    /// the model records its own path (load completion or
    /// save-as); the dedup key before then. The model path
    /// always wins once present (see effective_path).
    open_path: Option<PathBuf>,
    _model_subscription: Subscription,
    _editor_subscription: Subscription,
    _command_subscription: Subscription,
    /// Last autosave attempt (unix seconds; 0 = never) - the
    /// throttle input for 'autosave::should_autosave' (P4-04).
    last_autosave_unix: i64,
    /// An autosave write for this tab is in flight.
    autosave_busy: bool,
    /// Path the post-load recovery check already ran for
    /// (set when the check launches; one launch per load).
    autosave_checked_path: Option<PathBuf>,
}

impl DocumentTab {
    /// Normalized path this tab is deduped by: the model path
    /// once set, else the requested open path.
    fn effective_path(&self, cx: &App) -> Option<PathBuf> {
        self.model
            .read(cx)
            .mmtl_path()
            .map(Path::to_path_buf)
            .or_else(|| self.open_path.clone())
    }

    /// Display title: the .mmtl file stem of the model path
    /// (or the requested path while loading), derived through
    /// the one project_title helper (#121 legacy parity).
    fn title(&self, cx: &App) -> SharedString {
        project_title(self.model.read(cx).mmtl_path().or(self.open_path.as_deref()))
    }

    /// A tab is dirty when the model has unsaved changes or
    /// its Styling panel holds a working-copy edit that has not
    /// reached the model yet (issue #309): the close guard must
    /// never drop a style edit just because the model is clean.
    fn is_dirty(&self, cx: &App) -> bool {
        self.model.read(cx).is_dirty()
            || self.editor.read(cx).has_uncommitted_style_edits(cx)
    }
}

/// Shell entity: owns startup state and the active feature view,
/// composes the custom title bar and document tab bar chrome (issue
/// #90, tab_bar.rs/title_bar.rs) and the active feature view, and hosts
/// Root overlays by delegation (see module docs).
pub(crate) struct AppShell {
    /// Which feature view is active (pure state, see state.rs).
    state: ShellState,
    /// Single-instance producer bridge (P7-01, #156): owns the
    /// listener thread polling the preflight primary socket
    /// off the UI thread (platform/single_instance.rs). Kept
    /// for the process lifetime so this process stays primary;
    /// dropping it (shell drop) stops and joins the thread.
    /// `None` when preflight acquired no listener.
    _ipc_bridge: Option<crate::platform::single_instance::ListenerBridge>,
    /// Foreground consumer task draining the bridge channel
    /// into apply_ipc_forward (P7-01, #156): one retained task
    /// for the shell lifetime; dropping the shell cancels it
    /// (and the bridge drop then disconnects the producer).
    _ipc_task: Option<Task<()>>,
    /// Staged IPC window activation (P7-01, #156): set by
    /// apply_ipc_forward for any accepted secondary launch,
    /// consumed by process_ipc_focus at render-top, where the
    /// Window is at hand.
    ipc_focus_requested: bool,
    /// P1-06 observer: diffs the persisted aurora/font snapshot each
    /// render and re-applies the theme on change (see
    /// settings_observer.rs). The D7 settings-entity subscription
    /// calls the same sync for committed writes; this poll is the
    /// store backstop for feature-owned readers.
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
    /// Engine handoff (#250), built once from `services` and
    /// cloned into every editor (boot and document tabs): the
    /// dispatch service, the settings entity snapshotted at
    /// submit time, and the real stage producers.
    engine_wiring: EngineWiring,
    /// The one HomeView entity (P3-01, #104), constructed once here
    /// and hosted whenever the gated active view is Home. Its boot
    /// maintenance task and activation refreshes live in the
    /// feature; the shell only mounts the entity and asks for a
    /// refresh when the user switches to Home.
    home_view: Entity<HomeView>,
    /// The one OnboardingView entity (P3-15, #118), constructed
    /// once here with the shell-owned settings/session handles
    /// and hosted by the gate while onboarding is incomplete.
    /// Its Completed event re-renders the shell so the gate
    /// read sees the persisted flag flip and unblocks Home.
    onboarding_view: Entity<OnboardingView>,
    /// Subscription to OnboardingView semantic events (P3-15):
    /// Completed notifies the shell through the gate. Declared
    /// after home_view (before its subscription below-anyway)
    /// so it drops before onboarding_view.
    _onboarding_subscription: Subscription,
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
    /// Subscription to SettingsView semantic events: the Setup
    /// Wizard replay card (ST-13) closes the dialog itself after
    /// resetting the stored completion flag, and this restarts
    /// the retained wizard at Welcome. Declared after
    /// settings_view so it drops (unsubscribes) first.
    _settings_view_subscription: Subscription,
    /// Subscription to HomeView semantic events (P4-01): a
    /// HomeEvent::OpenProject records the path and switches
    /// the gated view to the editor. Declared after home_view
    /// so it drops (unsubscribes) before home_view.
    _home_subscription: Subscription,
    /// The one retained New Project dialog entity (#251, P3-03),
    /// constructed here because it owns window-bound InputStates
    /// and the shell owns the create flow it feeds. Opened from
    /// HomeEvent::NewProject at render-top, where the Root layer
    /// is reachable.
    new_project_dialog: Entity<NewProjectDialog>,
    /// Subscription to NewProjectDialogEvent (#251): CreateRequested
    /// queues project creation, ProjectDropped routes into the
    /// document-tab open funnel, Cancelled needs no shell state
    /// (the dialog restores the invoking focus itself). Declared
    /// after new_project_dialog so it drops first.
    _new_project_subscription: Subscription,
    /// Home asked to open the New Project dialog; consumed at
    /// render-top (the Home subscription carries no Window).
    pending_new_project_open: bool,
    /// A produced or dropped project consumes the dialog: close it
    /// at render-top before opening/creating anything.
    pending_new_project_close: bool,
    /// Validated create requests awaiting a background worker.
    pending_project_creations: VecDeque<NewProjectCreateRequest>,
    /// Finished background creations awaiting their render-top
    /// document-tab open (Ok) or error notification (Err).
    pending_created_projects: Vec<Result<CreatedProject, String>>,
    /// A create worker is in flight; requests queue behind it.
    creating_project: bool,
    /// Retained create worker task (dropping the shell cancels it).
    _new_project_task: Option<Task<()>>,
    /// The boot ProjectEditor entity (P4-01, #120): the
    /// three-pane Dock skeleton, constructed once here
    /// (its DockArea needs the window). It hosts whenever
    /// the gated active view is Editor and no document tab
    /// is active, and backs the first document tab while
    /// its model is clean and pathless (document_tabs
    /// adoption, P4-03 #122).
    project_editor: Entity<ProjectEditor>,
    /// Open document tabs in display order (P4-03, #122):
    /// one per open project. See DocumentTab above.
    document_tabs: Vec<DocumentTab>,
    /// Retained active document tab index: set whenever a
    /// document tab is selected, kept while Home is hosted so
    /// cycling resumes at the same tab. None before the first
    /// document opens.
    active_document_ix: Option<usize>,
    /// Next stable DocumentTabId to assign (starts at 1, never
    /// reused within the shell lifetime).
    next_document_tab_id: u64,
    /// Open paths handed over by the HomeEvent subscription,
    /// which carries no Window; processed into document tabs
    /// at the top of the next render, where editors can be
    /// built (P4-03).
    pending_open_paths: Vec<PathBuf>,
    /// Home footer gear or an editor command requested the
    /// settings dialog; opened at render-top where the Window is
    /// available (the subscriptions carry no Window).
    pending_settings_open: bool,
    /// Tab named by a pending open-settings request (RES-03; the
    /// translate bar's not-connected gear asks for Translation).
    /// None keeps the dialog's retained tab.
    pending_settings_tab: Option<SettingsTab>,
    /// The translate bar's model-dropdown footer requested the
    /// retained Manage Models dialog (RES-04, #449). Opened at
    /// render-top above Settings, where the Root layer is
    /// reachable.
    pending_manage_models_open: bool,
    /// Series-tag persistence failures from the deferred background
    /// write (HM-01, #333), surfaced as notifications at render-top
    /// where the Root layer is reachable.
    pending_series_notices: VecDeque<SharedString>,
    /// App-level Explorer-drop hover highlight (P7-02, #157):
    /// true while an ExternalPaths drag hovers the shell root.
    /// Cleared on drop and on file-drop-exit; painted as a
    /// primary border ring in render.
    file_drop_hovered: bool,
    /// Blocked close awaiting the confirm dialog (P4-04,
    /// plan section 3.3): the shell-owned state machine in
    /// close_guard.rs. Window closes and per-tab closes land
    /// here; the dialog opens from the render-top pass.
    close_pending: Option<close_guard::ClosePending>,
    /// Root dialog id of the open close-confirm dialog.
    close_dialog_id: Option<DialogId>,
    /// A confirmed window close executing at the next render
    /// (Save All succeeded, or Close Without Saving chosen):
    /// the render-top pass closes the dialog and removes the
    /// window, which needs the live Window the completion
    /// path does not hold.
    ready_close: Option<close_guard::CloseRequest>,
    /// Retained Save All task (dropping the shell cancels it).
    _close_save_task: Option<Task<()>>,
    /// Pending autosave-recovery prompt (Load/Discard/Later).
    autosave_prompt: Option<close_guard::AutosavePrompt>,
    /// Root dialog id of the open autosave prompt.
    autosave_dialog_id: Option<DialogId>,
    /// Observation of the update flow (P7-03, #158): any flow
    /// change re-renders the shell so the render-top pass can
    /// open/close the update popup by id. Declared before
    /// update_flow so it drops (unsubscribes) first.
    _update_flow_subscription: Subscription,
    /// Shell-owned update flow (P7-03): check/download/apply
    /// state machine plus tasks (platform/updater.rs), built
    /// once from the services updater handle.
    update_flow: Entity<UpdateFlow>,
    /// Root dialog id of the open update popup.
    update_dialog_id: Option<DialogId>,
    /// Recovery checks finished while a prompt/close dialog
    /// held precedence; drained when the slot frees (P4-04).
    pending_autosave_found: Vec<(DocumentTabId, AutosaveFound)>,
    /// Retained autosave timer loop (one foreground task for
    /// the shell lifetime; dropping the shell cancels it -
    /// plan section 6.3 replaces the legacy 5 s poll with it).
    _autosave_task: Task<()>,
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
    /// Focus handle tracked on the shell root. It carries the
    /// tab-bar key context so Ctrl+1 (Home) and Ctrl+2..9
    /// (document tabs, via SelectTab in commands.rs) dispatch
    /// while any chrome control - or nothing - has focus;
    /// focused in new() and never re-requested from render.
    shell_focus: FocusHandle,
    /// Scroll handle retained for the document tab bar: owned here so
    /// tab-bar scrolling (overflow) has one lifecycle owner.
    tab_bar_scroll: ScrollHandle,
    /// Fake project tab view (issue #94, test_ui.rs): retained
    /// only when constructed with the test-ui flag. While set,
    /// render dispatch hosts it instead of the gated views; the
    /// raw active view stays Editor and the construction tail
    /// creates the fake project as the single document tab so
    /// the chrome selection lines up when onboarding is
    /// complete (P4-03).
    test_ui_view: Option<Entity<TestUiView>>,
    /// Test-only onboarding gate override: the shell tests exercise
    /// Home-hosted flows (New Project, #251) without writing the
    /// process-global persisted settings store. Absent in production
    /// builds, where the gate always reads the store.
    #[cfg(test)]
    onboarding_completed_override: Option<bool>,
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
        // Window close guard (P4-04, plan section 3.3): registered
        // while the window is available in the open_window builder.
        // The callback captures this entity weakly (guide: no strong
        // back-reference); a released shell cannot block the close,
        // so it allows it. A dirty close returns false (cancelling
        // the platform close), records close_pending, and opens
        // the one confirm dialog while the Window is at hand.
        // Clean closes pass through untouched.
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, app| {
            let should_close = this
                .update(app, |shell, cx| shell.on_should_close(cx))
                .unwrap_or(true);
            if should_close {
                // Window persistence (P7-05, #160): capture the
                // restorable bounds while the window still exists -
                // an allowed close removes it. A blocked close
                // persists nothing; the confirmed-close path in
                // process_dialogs captures before remove_window.
                self::window_state::persist_window_bounds(window);
            } else {
                // Blocked: open the one confirm dialog now, while
                // the callback still holds the Window (opening from
                // render would need the Root layer - present in
                // production windows, absent in bare test windows).
                let _ = this.update(app, |shell, cx| {
                    shell.open_close_dialog_now(window, cx);
                });
            }
            should_close
        });
        // Autosave timer loop (P4-04, plan section 6.3): one
        // retained foreground task on the shell for its lifetime
        // (5 s tick, settings-interval throttle inside the tick;
        // dropping the shell cancels it). Started here, before
        // the literal below, so the handle lands in the field -
        // never re-spawned per render (guide task.md).
        let autosave_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                let _ = this.update(cx, |shell, cx| shell.autosave_tick(cx));
            }
        });
        // Single-instance IPC consumer (P7-01, plan sections
        // 6.3/11.1): when preflight acquired the primary listener,
        // its producer thread (platform/single_instance.rs, the
        // section 6.1 bridge) polls the socket off the UI thread
        // and forwards parsed batches over std mpsc; one retained
        // foreground task drains that channel on the poll timer
        // into apply_ipc_forward (the pending-open funnel plus a
        // render-top window activation). Started here, before the
        // literal, like the autosave task; dropping the shell
        // drops the task and joins the bridge thread, which owns
        // the listener socket (clean shutdown). No listener
        // (--no-single-instance / bind failure): no thread, no task.
        let ipc_listener = startup.ipc_listener;
        let (ipc_bridge, ipc_task) = match ipc_listener {
            Some(mut listener) => {
                let (bridge, rx) =
                    crate::platform::single_instance::ListenerBridge::spawn(
                        move || listener.poll(),
                    );
                let task = cx.spawn(async move |this, cx| {
                    use std::sync::mpsc::TryRecvError;
                    loop {
                        cx.background_executor()
                            .timer(crate::platform::single_instance::POLL_INTERVAL)
                            .await;
                        let mut forwards = Vec::new();
                        let mut disconnected = false;
                        loop {
                            match rx.try_recv() {
                                Ok(forward) => forwards.push(forward),
                                Err(TryRecvError::Empty) => break,
                                Err(TryRecvError::Disconnected) => {
                                    disconnected = true;
                                    break;
                                }
                            }
                        }
                        if forwards.is_empty() && !disconnected {
                            continue;
                        }
                        let updated = this.update(cx, |shell, cx| {
                            for forward in forwards {
                                shell.apply_ipc_forward(forward, cx);
                            }
                        });
                        if updated.is_err() || disconnected {
                            break;
                        }
                    }
                });
                (Some(bridge), Some(task))
            }
            None => (None, None),
        };
        // Shell-owned services, constructed exactly once (P2-07):
        // the settings entity from the store snapshot bootstrap
        // already initialized, the translation session from that
        // same snapshot, the empty engine pool, the updater.
        let services = ShellServices::new(cx);
        // Engine handoff (#250): one wiring over the shell's one
        // pool/dispatch/settings, cloned into every editor below.
        let engine_wiring = EngineWiring::real(
            services.engine_dispatch().clone(),
            services.engines(),
            services.settings().clone(),
        );
        // Update flow (P7-03, #158): the one flow entity,
        // built from the services updater handle. The shell
        // observes it so flow changes re-render for the
        // render-top popup pass; the startup auto-check
        // (2 s delayed inside the flow, legacy parity) runs
        // only when the persisted setting is on. Stub builds
        // (updates off) schedule nothing.
        let update_flow = cx.new(|_| UpdateFlow::new(*services.updater()));
        let update_flow_subscription = cx.observe(&update_flow, |_this, _flow, cx| {
            cx.notify();
        });
        if services.settings().read(cx).settings().auto_check_updates {
            update_flow.update(cx, |flow, cx| {
                flow.start_auto_check(cx);
            });
        }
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
        // New Project dialog (#251, P3-03): one retained entity,
        // seeded from the current projects/series so the dialog's
        // duplicate-name check and series picker are honest on the
        // first open. The render-top open refreshes both lists.
        let new_project_dialog = {
            let snapshot = HomeSnapshot::from_store();
            let existing_names = snapshot.project_names();
            let available_series = snapshot
                .series_names()
                .into_iter()
                .map(|name| name.to_string())
                .collect();
            cx.new(|cx| NewProjectDialog::new(window, cx, existing_names, available_series))
        };
        let new_project_subscription = cx.subscribe(
            &new_project_dialog,
            |this, _dialog, event: &NewProjectDialogEvent, cx| {
                this.on_new_project_event(event, cx);
            },
        );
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
        let editor_translation_session = services.translation_session().clone();
        let project_editor = cx.new(|cx| {
            ProjectEditor::new_with_session(
                window,
                editor_model,
                editor_translation_session,
                cx,
            )
        });
        // Install the shell's engine handoff (#250) on the boot
        // editor; document tabs get the same clone in
        // add_document_tab.
        project_editor.update(cx, |editor, _cx| {
            editor.set_engine_wiring(Some(engine_wiring.clone()));
        });
        // Initial .mmtl path from the CLI / file association
        // (issue #121): opened as the first document tab at the
        // construction tail below, once the shell fields exist
        // (P4-03 #122). Skipped under test-ui, whose fake model
        // must stay fake.
        let initial_mmtl_path = if test_ui_enabled {
            None
        } else {
            startup.initial_mmtl_path.clone()
        };
        // Project command seam (P4-05): editor command events
        // are routed by on_project_command_event (opens defer to
        // the pending-open funnel, #253); engine commands run
        // inside the editor through its wiring (#250).
        let project_command_subscription =
            cx.subscribe(&project_editor, |this, _editor, event: &ProjectCommandEvent, cx| {
                this.on_project_command_event(event, cx);
            });
        let project_observe_subscription =
            cx.observe(&project_editor, |this, _editor, cx| {
                this.refresh_menus(cx);
            });
        let mut shell_state = ShellState::new();
        if test_ui_enabled {
            // Start on the editor whose tab-bar entry is the
            // pre-existing fake project tab.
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
        // Wire the update flow into the settings shell's
        // Advanced tab (P7-03): its Updates card then shares
        // the one flow with the startup check and popup.
        settings_view.update(cx, |view, cx| view.set_update_flow(update_flow.clone(), cx));
        // Onboarding wizard (P3-15, #118): constructed once
        // with the shell-owned handles; the gate hosts it while
        // incomplete. Its Completed event re-renders the shell
        // so the per-render gate read unblocks Home.
        let onboarding_view = {
            let settings = services.settings().clone();
            let translation_session = services.translation_session().clone();
            cx.new(|cx| OnboardingView::new(window, cx, settings, translation_session))
        };
        let onboarding_subscription = cx.subscribe(
            &onboarding_view,
            |this, _view, event: &OnboardingEvent, cx| {
                if matches!(event, OnboardingEvent::Completed) {
                    this.refresh_menus(cx);
                    cx.notify();
                }
            },
        );
        // Setup Wizard replay (ST-13): the General tab has already
        // reset the stored completion flag and the Settings shell
        // has closed itself; restart the retained wizard so the
        // gate hosts a fresh run and refresh the menus for the
        // onboarding chrome.
        let settings_view_subscription = cx.subscribe(
            &settings_view,
            |this, _view, event: &SettingsViewEvent, cx| {
                if matches!(event, SettingsViewEvent::OnboardingReplay) {
                    this.onboarding_view.update(cx, |wizard, cx| wizard.restart(cx));
                    this.refresh_menus(cx);
                    cx.notify();
                }
            },
        );
        let settings_focus = cx.focus_handle().tab_stop(true);
        // Tab-bar keyboard chrome (issue #90, plan section 4.3):
        // Ctrl+1 is Home and Ctrl+2..9 are document tabs 1..8,
        // bound as the one SelectTab action by
        // shell/commands.rs bind_keys below (both the shell
        // chrome context tracked on the root and the editor
        // context, P4-03 #122; the #90 placeholder-era actions
        // are consolidated into TabSelect per plan section 5.2).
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
            _ipc_bridge: ipc_bridge,
            _ipc_task: ipc_task,
            ipc_focus_requested: false,
            settings_observer: SettingsObserver::new(),
            aurora_cache: AuroraCache::default(),
            _settings_subscription: settings_subscription,
            services,
            engine_wiring,
            home_view,
            onboarding_view,
            _onboarding_subscription: onboarding_subscription,
            settings_view,
            settings_focus,
            _settings_view_subscription: settings_view_subscription,
            _update_flow_subscription: update_flow_subscription,
            update_flow,
            update_dialog_id: None,
            _home_subscription: home_subscription,
            new_project_dialog,
            _new_project_subscription: new_project_subscription,
            pending_new_project_open: false,
            pending_new_project_close: false,
            pending_project_creations: VecDeque::new(),
            pending_created_projects: Vec::new(),
            creating_project: false,
            _new_project_task: None,
            project_editor,
            document_tabs: Vec::new(),
            active_document_ix: None,
            next_document_tab_id: 1,
            pending_open_paths: Vec::new(),
            pending_settings_open: false,
            pending_settings_tab: None,
            pending_manage_models_open: false,
            pending_series_notices: VecDeque::new(),
            file_drop_hovered: false,
            close_pending: None,
            close_dialog_id: None,
            ready_close: None,
            _close_save_task: None,
            autosave_prompt: None,
            autosave_dialog_id: None,
            pending_autosave_found: Vec::new(),
            _autosave_task: autosave_task,
            installed_menu_policy: None,
            _project_command_subscription: project_command_subscription,
            _project_observe_subscription: project_observe_subscription,
            shell_focus,
            tab_bar_scroll: ScrollHandle::new(),
            test_ui_view,
            #[cfg(test)]
            onboarding_completed_override: None,
        };
        // Initial .mmtl document tab (issues #121/#122): the
        // window is available at construction, so the tab and
        // its editor are built now; the load itself runs
        // off-thread through the P4-02 loader.
        if let Some(path) = initial_mmtl_path {
            shell.open_document_path(window, path, cx);
        }
        if test_ui_enabled {
            // The fake project is presented as the single document
            // tab in test-ui mode (#94): the retained fake view
            // still hosts the content, this tab only keeps the
            // chrome (label + selection) aligned. Its model is
            // never adopted or opened (fake.rs parity).
            let ix = shell.add_document_tab(
                window,
                cx,
                Some(PathBuf::from("test-ui fake project.mmtl")),
            );
            shell.select_document_tab(ix, cx);
        }
        // First native-menus install, after every binding
        // above is registered (P4-05).
        shell.refresh_menus(cx);
        shell
    }

    /// The shell-owned services bundle. Features clone the
    /// individual handles from here (settings entity, translation
    /// session, engine pool, updater) instead of constructing
    /// their own or reading a Global.
    #[cfg(test)]
    pub(crate) fn services(&self) -> &ShellServices {
        &self.services
    }

    /// Whether this shell was constructed with the test-ui
    /// flag and therefore hosts the fake project tab (#94).
    pub(crate) fn is_test_ui(&self) -> bool {
        self.test_ui_view.is_some()
    }

    /// The retained fake project tab view, when test-ui is on.
    #[cfg(test)]
    pub(crate) fn test_ui_view(&self) -> Option<&Entity<TestUiView>> {
        self.test_ui_view.as_ref()
    }

    /// The ProjectEditor entity to host and read policy from:
    /// the active document tab editor, or the boot editor when
    /// no document tab is active (the P4-01 fallback retained
    /// for the gated Editor view before any document opens).
    #[cfg(test)]
    pub(crate) fn project_editor(&self) -> &Entity<ProjectEditor> {
        self.active_project_editor()
    }

    /// Active document editor, else the boot editor. See
    /// project_editor above.
    pub(crate) fn active_project_editor(&self) -> &Entity<ProjectEditor> {
        self.active_document_ix
            .and_then(|ix| self.document_tabs.get(ix))
            .map(|tab| &tab.editor)
            .unwrap_or(&self.project_editor)
    }

    /// Number of open document tabs (P4-03, #122).
    pub(crate) fn document_tab_count(&self) -> usize {
        self.document_tabs.len()
    }

    /// Retained active document tab index, if any (P4-03).
    pub(crate) fn active_document_ix(&self) -> Option<usize> {
        self.active_document_ix
    }

    /// Stable id of the document tab at index, if any (P4-03).
    pub(crate) fn document_tab_id(&self, ix: usize) -> Option<DocumentTabId> {
        self.document_tabs.get(ix).map(|tab| tab.id)
    }

    /// Model of the document tab at index, if any (tests and
    /// dirty inspection read through here; the editor is the
    /// usual door).
    #[cfg(test)]
    pub(crate) fn document_tab_model(&self, ix: usize) -> Option<Entity<ProjectModel>> {
        self.document_tabs.get(ix).map(|tab| tab.model.clone())
    }

    /// Render snapshots for the tab bar, taken live from each
    /// tab model (title + dirty) so the chrome never carries a
    /// second copy of document state (P4-03).
    pub(crate) fn document_tab_snapshots(&self, cx: &App) -> Vec<DocumentTabSnapshot> {
        self.document_tabs
            .iter()
            .map(|tab| DocumentTabSnapshot::new(tab.id, tab.title(cx), tab.is_dirty(cx)))
            .collect()
    }

    /// First dirty tab blocking the pending close, read from
    /// the close guard's request (legacy 'pending_close'
    /// parity; shell tests assert the blocked tab through
    /// here). The P4-04 (#123) dialog reads the pending
    /// 'targets' from close_pending() in close_guard.rs.
    #[cfg(test)]
    pub(crate) fn pending_close_tab(&self) -> Option<DocumentTabId> {
        self.close_pending
            .as_ref()
            .and_then(|pending| pending.request.first_dirty())
    }

    /// Blocked-close state for the confirm dialog builder
    /// (close_guard.rs reads it on every rebuild).
    pub(crate) fn close_pending(&self) -> Option<&close_guard::ClosePending> {
        self.close_pending.as_ref()
    }

    /// Pending autosave prompt for its dialog builder.
    pub(crate) fn autosave_prompt(&self) -> Option<&close_guard::AutosavePrompt> {
        self.autosave_prompt.as_ref()
    }

    /// ProjectEditor command events, shared by the boot editor
    /// and every document-tab editor (P4-05): an OpenProject
    /// request (#253) enters the same pending-open funnel as a
    /// Home open, so Ctrl+O opens a tab instead of replacing
    /// the requesting model; Settings opens the Root dialog.
    /// RES-04's manage-models request opens that dialog with the
    /// nested Manage Models dialog. Engine commands run inside
    /// the editor through its wiring (#250), so no other event
    /// is staged here. The open funnel is deferred to render
    /// because the subscription carries no Window for building
    /// the tab editor.
    fn on_project_command_event(&mut self, event: &ProjectCommandEvent, cx: &mut Context<Self>) {
        match event {
            ProjectCommandEvent::OpenProjectRequested { path } => {
                self.pending_open_paths.push(path.clone());
                self.set_active_view(ActiveView::Editor, cx);
            }
            ProjectCommandEvent::OpenSettingsRequested { tab } => {
                self.pending_settings_open = true;
                self.pending_settings_tab = *tab;
            }
            ProjectCommandEvent::ManageModelsRequested => {
                self.pending_manage_models_open = true;
            }
            _ => {}
        }
        cx.notify();
    }

    /// Home semantic events (P4-01): opening a project
    /// records its path and hosts the editor (P4-03: the
    /// subscription carries no Window, so the document tab -
    /// dedup, editor build, P4-02 off-thread load - is
    /// deferred to process_pending_open_paths at the top of
    /// the next render).
    fn on_home_event(&mut self, event: &HomeEvent, cx: &mut Context<Self>) {
        match event {
            HomeEvent::OpenProject(path) => {
                self.pending_open_paths.push(PathBuf::from(path.as_ref()));
                self.set_active_view(ActiveView::Editor, cx);
            }
            HomeEvent::NewProject => {
                // The subscription carries no Window; the dialog
                // opens at the next render-top pass (#251).
                self.pending_new_project_open = true;
                cx.notify();
            }
            HomeEvent::OpenSettings => {
                self.pending_settings_open = true;
                cx.notify();
            }
            HomeEvent::SeriesChanged { path, series } => {
                self.apply_home_series_change(path.clone(), series.clone(), cx);
            }
        }
    }

    /// A Home Series cell reassigned a project (HM-01, #333). Home has
    /// already written the series index and applied its snapshot; the
    /// shell owns the open-document side: retag a matching tab model
    /// (dirty and unsaved, exactly like the Project settings tab) or
    /// persist the tag into the closed project's `.mmtl` on the
    /// background executor, surfacing failures at render-top. Legacy
    /// parity: `src/app/home.rs::apply_series_change`.
    fn apply_home_series_change(
        &mut self,
        path: SharedString,
        series: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let path = PathBuf::from(path.as_ref());
        if let Some(ix) = self
            .document_tabs
            .iter()
            .position(|tab| tab.effective_path(cx).as_deref() == Some(path.as_path()))
        {
            let model = self.document_tabs[ix].model.clone();
            model.update(cx, |model, cx| {
                if model.set_series(series.clone(), cx) {
                    model.set_status(
                        easyscanlate_settings::series::assignment_label(series.as_deref()),
                        cx,
                    );
                }
            });
            cx.notify();
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let result = cx
                .background_spawn(async move {
                    easyscanlate_mmtl::update_project_series(&write_path, series)
                })
                .await;
            if let Err(error) = result {
                let message = format!(
                    "Couldn't save the series tag for {}: {error}",
                    path.display()
                );
                _ = this.update(cx, |shell, cx| {
                    shell
                        .pending_series_notices
                        .push_back(SharedString::from(message));
                    cx.notify();
                });
            }
        });
        // One-shot persistence: no cancellable owner needs the handle.
        task.detach();
    }

    /// Drain deferred Series persistence failures into the Root
    /// notifications (HM-01, #333), at render-top where the Window is
    /// at hand.
    fn process_series_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(message) = self.pending_series_notices.pop_front() {
            window.push_notification(Notification::error(message), cx);
        }
    }

    /// NewProjectDialogEvent consumer (#251). CreateRequested queues
    /// the blocking create worker and closes the dialog; ProjectDropped
    /// enters the same pending-open funnel as a Home/drop/CLI open and
    /// hosts the editor; Cancelled needs no shell state (the dialog
    /// already restored the New Project button focus).
    fn on_new_project_event(
        &mut self,
        event: &NewProjectDialogEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            NewProjectDialogEvent::CreateRequested(request) => {
                self.pending_project_creations.push_back(request.clone());
                self.pending_new_project_close = true;
                cx.notify();
            }
            NewProjectDialogEvent::ProjectDropped(path) => {
                self.pending_open_paths.push(path.clone());
                self.pending_new_project_close = true;
                self.set_active_view(ActiveView::Editor, cx);
                cx.notify();
            }
            NewProjectDialogEvent::Cancelled => {}
        }
    }

    /// Set or clear the app-level drop highlight, notifying
    /// once on a real change (P7-02, #157; the drop_zone
    /// set_drop_hovered pattern).
    fn set_file_drop_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.file_drop_hovered != hovered {
            self.file_drop_hovered = hovered;
            cx.notify();
        }
    }

    /// Drag-move over the shell root: highlight exactly while
    /// an ExternalPaths drag is over the window. The event
    /// bounds are the root element's bounds; containment
    /// decides hover (drop_zone::on_drag_move parity).
    fn on_app_drag_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        cx: &mut Context<Self>,
    ) {
        let hovered = event.bounds.contains(&event.event.position);
        self.set_file_drop_hovered(hovered, cx);
    }

    /// App-level drop (P7-02, #157): open every dropped .mmtl
    /// through the pending-open funnel process_pending_open_paths
    /// drains at render-top -- the same dedup-activate plus
    /// io::open_path load as HomeEvent::OpenProject and the CLI
    /// initial path. Images/folders and junk extract no project
    /// and are ignored here (legacy parity: the New Project
    /// dialog intake owns images, #107). Always clears the
    /// highlight. Suppressed under test-ui, whose fake model
    /// must stay fake (the initial-path guard precedent).
    fn on_app_drop_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.set_file_drop_hovered(false, cx);
        if self.is_test_ui() {
            return;
        }
        let projects = crate::platform::file_drop::project_paths_in(paths);
        if projects.is_empty() {
            return;
        }
        for project in projects {
            self.pending_open_paths.push(project);
        }
        self.set_active_view(ActiveView::Editor, cx);
    }

    /// Apply one single-instance forward from the IPC consumer
    /// task (P7-01, #156): projects enter the same pending-open
    /// funnel as HomeEvent::OpenProject and the Explorer drop
    /// (process_pending_open_paths drains at render-top into
    /// open_document_path: dedup-activate plus the P4-02 loader),
    /// the Editor view hosts, and the focus request is staged
    /// for process_ipc_focus at the same render-top pass, which
    /// holds the Window activation needs. Empty forwards are
    /// no-ops; under test-ui the forward is dropped whole (the
    /// fake model must stay fake, the CLI/drop precedent).
    fn apply_ipc_forward(
        &mut self,
        forward: crate::platform::single_instance::IpcForward,
        cx: &mut Context<Self>,
    ) {
        if self.is_test_ui() || forward.is_empty() {
            return;
        }
        if forward.focus {
            self.ipc_focus_requested = true;
        }
        if !forward.projects.is_empty() {
            for project in forward.projects {
                self.pending_open_paths.push(project);
            }
            self.set_active_view(ActiveView::Editor, cx);
        }
        cx.notify();
    }

    pub(crate) fn active_view(&self) -> ActiveView {
        self.state.active_view()
    }

    /// Onboarding completion as the gate consumes it: the
    /// persisted store in production; shell tests may pin a value
    /// so Home-hosted flows do not mutate the shared settings file.
    fn onboarding_completed(&self) -> bool {
        #[cfg(test)]
        {
            if let Some(completed) = self.onboarding_completed_override {
                return completed;
            }
        }
        onboarding_completed_from_store()
    }

    /// Test-only gate override (see the field docs): re-renders so
    /// the gated view switches immediately.
    #[cfg(test)]
    pub(crate) fn set_onboarding_completed_override(
        &mut self,
        completed: bool,
        cx: &mut Context<Self>,
    ) {
        self.onboarding_completed_override = Some(completed);
        cx.notify();
    }

    /// Active view after the onboarding gate: the raw switch state
    /// mapped through the stored completion flag (see [`gated_view`]).
    /// Render dispatch and the tab-bar selection both read this, so
    /// the chrome never advertises a view the gate would not host.
    fn gated_active_view(&self) -> ActiveView {
        gated_view(self.active_view(), self.onboarding_completed())
    }

    /// Switch the hosted feature view. Notifies exactly once when the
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

    /// Current chrome selection (Home entry vs active document
    /// tab), derived from the gated active view (P1-08: the tab
    /// bar reads the same view the dispatch hosts, so incomplete
    /// onboarding selects no entry) plus the retained active
    /// document index. This is the value the tab bar renders
    /// controlled (P4-03, #122).
    pub(crate) fn tab_selection(&self) -> ShellTabSelection {
        ShellTabSelection::for_active_view(
            self.gated_active_view(),
            self.active_document_ix
                .filter(|ix| *ix < self.document_tabs.len()),
        )
    }

    /// Select the Home entry: hosts the Home view. A
    /// same-view selection is a no-op through set_active_view.
    pub(crate) fn select_home(&mut self, cx: &mut Context<Self>) {
        self.set_active_view(ActiveView::Home, cx);
    }

    /// Select a document tab by tab-bar index: hosts its editor
    /// and highlights that tab. Notifies (and refreshes menus,
    /// whose project policy follows the active editor) exactly
    /// once when either the view or the tab changes; an unknown
    /// index or a repeat selection notifies zero times.
    pub(crate) fn select_document_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let ShellTabSelection::Project(ix) =
            ShellTabSelection::project_for_tab_index(ix, self.document_tabs.len())
                .unwrap_or(ShellTabSelection::None)
        else {
            return;
        };
        let view_changed = self.state.set_active_view(ActiveView::Editor);
        let tab_changed = self.active_document_ix != Some(ix);
        self.active_document_ix = Some(ix);
        if view_changed || tab_changed {
            self.refresh_menus(cx);
            cx.notify();
        }
    }

    /// Open path as a document tab and select it (P4-03):
    /// dedup-activate the tab already holding that path when
    /// one exists (legacy dedup_activate stayed a shell method,
    /// plan section 4.2; the single-model dedup in io.rs only
    /// sees the model it is handed), otherwise create a new
    /// tab and hand the path to the P4-02 loader. Returns the
    /// activated tab index.
    pub(crate) fn open_document_path(
        &mut self,
        window: &mut Window,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> usize {
        // Opening a project is the Settings dialog's production
        // close path (#308). The dialog is modal over Home and the
        // editor, so an open arriving from the picker, Ctrl+O, a
        // drag-drop, or a forwarded CLI launch must not leave it
        // stacked over the project it hides. close() emits Closed
        // once, closes this dialog by id (safe below a nested
        // dialog) and restores focus to the invoking title-bar
        // Settings button; a closed dialog is a no-op.
        let settings_view = self.settings_view.clone();
        settings_view.update(cx, |view, cx| view.close(window, cx));
        let normalized = crate::features::project::io::normalize_mmtl_path(&path);
        if let Some(ix) = self.document_tabs.iter().position(|tab| {
            tab.effective_path(cx).as_deref() == Some(normalized.as_path())
        }) {
            // Mirror the io dedup side effects (status wording
            // and recents bump) on the existing tab model.
            let model = self.document_tabs[ix].model.clone();
            let title = project_title(Some(&normalized));
            model.update(cx, |model, cx| {
                // A tab still loading keeps its placeholder status
                // (legacy dedup_activate skipped loading tabs); the
                // load completion writes "Loaded ..." over it.
                if !model.is_loading() {
                    model.set_status(format!("Already open: {}", &*title), cx);
                }
            });
            crate::features::project::io::bump_opened(&normalized);
            self.select_document_tab(ix, cx);
            return ix;
        }
        let ix = self.add_document_tab(window, cx, Some(normalized));
        let model = self.document_tabs[ix].model.clone();
        crate::features::project::io::open_path(model, path, cx);
        self.select_document_tab(ix, cx);
        ix
    }

    /// Create a fresh untitled document tab and select it
    /// (Ctrl+T / NewTab, legacy parity): an empty clean project
    /// titled by its future save path.
    pub(crate) fn new_document_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let ix = self.add_document_tab(window, cx, None);
        self.select_document_tab(ix, cx);
        ix
    }

    /// Append one document tab (model + editor) and return its
    /// index. The first tab adopts the boot editor while its
    /// model is still clean and pathless (the P4-01 retained
    /// editor contract: the first open hosts the editor built
    /// at startup and discards nothing); every later tab builds
    /// a fresh editor over a fresh model. Subscriptions keep
    /// the shell (dirty dots, titles, menu policies) in step
    /// with each tab model and editor for its whole lifetime.
    fn add_document_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open_path: Option<PathBuf>,
    ) -> usize {
        let adopt_boot = self.document_tabs.is_empty()
            && !self.is_test_ui()
            && {
                let boot_model = self.project_editor.read(cx).model().clone();
                let boot = boot_model.read(cx);
                boot.mmtl_path().is_none() && !boot.is_dirty()
            };
        let (model, editor) = if adopt_boot {
            let editor = self.project_editor.clone();
            let model = editor.read(cx).model().clone();
            (model, editor)
        } else {
            let model = cx.new(|_| ProjectModel::new(Project::new()));
            let session = self.services.translation_session().clone();
            let model_for_editor = model.clone();
            let editor = cx.new(|cx| {
                ProjectEditor::new_with_session(window, model_for_editor, session, cx)
            });
            (model, editor)
        };
        // Engine handoff (#250): every tab editor starts runs
        // through the shell's one dispatch/settings/producer
        // wiring. Re-setting the adopted boot editor is harmless
        // (it already holds the same clone).
        editor.update(cx, |editor, _cx| {
            editor.set_engine_wiring(Some(self.engine_wiring.clone()));
        });
        let model_subscription = cx.observe(&model, |this, _model, cx| {
            this.refresh_menus(cx);
            cx.notify();
        });
        let editor_subscription = cx.observe(&editor, |this, _editor, cx| {
            this.refresh_menus(cx);
            cx.notify();
        });
        let command_subscription =
            cx.subscribe(&editor, |this, _editor, event: &ProjectCommandEvent, cx| {
                this.on_project_command_event(event, cx);
            });
        let id = DocumentTabId(self.next_document_tab_id);
        self.next_document_tab_id += 1;
        self.document_tabs.push(DocumentTab {
            id,
            model,
            editor,
            open_path,
            _model_subscription: model_subscription,
            _editor_subscription: editor_subscription,
            _command_subscription: command_subscription,
            last_autosave_unix: 0,
            autosave_busy: false,
            autosave_checked_path: None,
        });
        self.document_tabs.len() - 1
    }

    /// Close the document tab with this stable id (tab-bar close
    /// button, context menu Close, Ctrl+W): a clean tab is
    /// removed immediately and selection falls to the tab that
    /// took its place (or the previous tab, or Home when none
    /// remain). A dirty tab is never silently dropped (plan
    /// section 3.3): the close blocks into close_pending and
    /// the one confirm dialog (close_guard.rs) offers Save All
    /// / Close Without Saving / Cancel for exactly this tab.
    pub(crate) fn close_document_tab(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        let Some(ix) = self.document_tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.commit_styling_edits(cx);
        if self.document_tabs[ix].is_dirty(cx) {
            self.begin_close_request(close_guard::CloseRequest::Tab(id), cx);
            return;
        }
        let active_before = self.active_document_id();
        self.document_tabs.remove(ix);
        self.resolve_active_after_removal(active_before, ix, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Close every document tab except the kept one (context
    /// menu Close Others): legacy parity - if any other tab is
    /// dirty, nothing closes and every dirty other blocks into
    /// close_pending for the P4-04 (#123) confirm dialog;
    /// otherwise all others are removed and the kept tab
    /// becomes the retained active tab.
    pub(crate) fn close_other_document_tabs(
        &mut self,
        keep: DocumentTabId,
        cx: &mut Context<Self>,
    ) {
        if !self.document_tabs.iter().any(|tab| tab.id == keep) {
            return;
        }
        self.commit_styling_edits(cx);
        let dirty: Vec<DocumentTabId> = self
            .document_tabs
            .iter()
            .filter(|tab| tab.id != keep && tab.is_dirty(cx))
            .map(|tab| tab.id)
            .collect();
        if !dirty.is_empty() {
            self.begin_close_request(
                close_guard::CloseRequest::Others { keep, dirty },
                cx,
            );
            return;
        }
        self.document_tabs.retain(|tab| tab.id == keep);
        self.active_document_ix = Some(0);
        self.clear_pending_close_if_gone();
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Close all document tabs (context menu Close All,
    /// Ctrl+Shift+W): legacy parity - if any tab is dirty,
    /// nothing closes and every dirty tab blocks into
    /// close_pending for P4-04 (#123); otherwise every tab
    /// is removed and Home becomes the hosted view.
    pub(crate) fn close_all_document_tabs(&mut self, cx: &mut Context<Self>) {
        self.commit_styling_edits(cx);
        let dirty = self.dirty_document_tab_ids(cx);
        if !dirty.is_empty() {
            self.begin_close_request(close_guard::CloseRequest::All { dirty }, cx);
            return;
        }
        self.document_tabs.clear();
        self.active_document_ix = None;
        self.close_pending = None;
        self.set_active_view(ActiveView::Home, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Cancel the pending close (dialog Cancel / Escape): clear
    /// the request and do nothing else - for a window close the
    /// guard's false already cancelled the platform close (plan
    /// section 3.3 step 2). Inert while Save All is running.
    pub(crate) fn cancel_close(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.close_pending else {
            return;
        };
        if pending.is_saving() {
            return;
        }
        self.close_pending = None;
        cx.notify();
    }

    /// Close Without Saving (plan section 3.3 step 3): execute
    /// the blocked close now, discarding unsaved work the user
    /// explicitly chose to drop. Window requests stage
    /// 'ready_close' for the render-top pass (which holds the
    /// Window 'remove_window' needs); tab requests execute here.
    pub(crate) fn confirm_close_without_saving(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.close_pending.take() else {
            return;
        };
        if pending.is_saving() {
            self.close_pending = Some(pending);
            return;
        }
        let request = pending.request;
        match request {
            close_guard::CloseRequest::Window { .. } => {
                self.ready_close = Some(request);
                cx.notify();
            }
            request => self.execute_tab_close(request, cx),
        }
    }

    /// Save All (plan section 3.3 step 4): save every dirty
    /// target off-thread (a picker per untitled tab, legacy
    /// parity), then execute the close only when all complete
    /// clean. Any failure keeps the dialog open with the error
    /// inline. The retained task applies each result to its
    /// model (dirty clears only on save success - io.rs
    /// contract) and finishes through 'finish_save_all'.
    pub(crate) fn confirm_save_all(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.close_pending.as_mut() else {
            return;
        };
        if pending.is_saving() {
            return;
        }
        let targets: Vec<(
            DocumentTabId,
            SharedString,
            Entity<ProjectModel>,
            Entity<ProjectEditor>,
        )> = pending
            .targets
            .iter()
            .filter_map(|(id, title)| {
                self.document_tabs
                    .iter()
                    .find(|tab| tab.id == *id)
                    .map(|tab| {
                        (
                            *id,
                            title.clone(),
                            tab.model.clone(),
                            tab.editor.clone(),
                        )
                    })
            })
            .collect();
        if targets.is_empty() {
            self.close_pending = None;
            cx.notify();
            return;
        }
        pending.phase = close_guard::ClosePhase::Saving;
        cx.notify();
        self._close_save_task = Some(cx.spawn(async move |this, cx| {
            let mut failures: Vec<(SharedString, String)> = Vec::new();
            for (_id, title, model, editor) in targets {
                // The dialog can sit open while the user keeps
                // editing style controls; commit the working
                // copy right before the snapshot (issue #309).
                editor.update(cx, |editor, cx| {
                    editor.commit_styling_edits(cx);
                });
                let model_weak = model.downgrade();
                let recorded = model_weak
                    .update(cx, |m, _cx| m.mmtl_path().map(Path::to_path_buf))
                    .ok()
                    .flatten();
                let dest = match recorded {
                    Some(p) => p,
                    None => {
                        let picked = rfd::AsyncFileDialog::new()
                            .add_filter("Manga Translation (.mmtl)", &["mmtl"])
                            .set_file_name("project.mmtl")
                            .save_file()
                            .await;
                        match picked {
                            Some(file) => file.path().to_path_buf(),
                            None => {
                                failures.push((title.clone(), "Save cancelled".into()));
                                continue;
                            }
                        }
                    }
                };
                // Snapshot with save-as id semantics (io.rs
                // 'begin_save_as' parity): fork when the dest
                // diverges from the recorded path.
                let cache_pixels =
                    editor.read_with(cx, |editor, cx| editor.inpaint_cache_pixels(cx));
                let snapshot = model_weak.update(cx, |m, cx| {
                    let dest = normalize_mmtl_path(&dest);
                    let is_new = m.mmtl_path().is_some_and(|old| old != dest.as_path());
                    if is_new {
                        m.fork_project_id(cx);
                    } else {
                        m.ensure_project_id(cx);
                    }
                    (
                        m.project().clone(),
                        inpaint_save_payload(m, cache_pixels),
                        dest,
                    )
                });
                let Ok((project, payload, dest)) = snapshot else {
                    failures.push((title.clone(), "project closed while saving".into()));
                    continue;
                };
                let result = cx
                    .background_spawn(async move {
                        save_project_to_disk(&project, &payload, &dest)
                    })
                    .await;
                let applied = model_weak.update(cx, |m, cx| {
                    match &result {
                        Ok(p) => {
                            let series = m.project().series().map(str::to_owned);
                            let pid = m.project().project_id().map(str::to_owned);
                            m.mark_saved(p.clone(), cx);
                            m.set_status(format!("Saved to {}", p.display()), cx);
                            record_opened(p, series);
                            // Manual save makes the backup
                            // redundant (legacy parity).
                            clear_autosave(p, pid.as_deref());
                        }
                        Err(e) => {
                            m.set_status(format!("Save failed: {e}"), cx);
                        }
                    }
                });
                let _ = applied;
                if let Err(e) = &result {
                    failures.push((title.clone(), e.clone()));
                }
            }
            let _ = this.update(cx, |shell, cx| shell.finish_save_all(failures, cx));
        }));
    }

    /// Save All completion: on full success execute the close
    /// (window via 'ready_close' for the render-top pass, tabs
    /// here); on any failure keep the dialog open with the
    /// first error inline. Targets edited back to dirty while
    /// saving keep the dialog in Confirming instead of closing
    /// over fresh unsaved work.
    fn finish_save_all(
        &mut self,
        failures: Vec<(SharedString, String)>,
        cx: &mut Context<Self>,
    ) {
        self._close_save_task = None;
        let Some(mut pending) = self.close_pending.take() else {
            return;
        };
        if failures.is_empty() {
            let remaining: Vec<DocumentTabId> = pending
                .request
                .dirty_ids()
                .into_iter()
                .filter(|id| {
                    self.document_tabs
                        .iter()
                        .find(|tab| tab.id == *id)
                        .is_some_and(|tab| tab.is_dirty(cx))
                })
                .collect();
            if !remaining.is_empty() {
                match &mut pending.request {
                    close_guard::CloseRequest::Window { dirty }
                    | close_guard::CloseRequest::All { dirty } => *dirty = remaining.clone(),
                    close_guard::CloseRequest::Others { dirty, .. } => {
                        *dirty = remaining.clone()
                    }
                    close_guard::CloseRequest::Tab(_) => {}
                }
                pending.targets.retain(|(id, _)| remaining.contains(id));
                pending.phase = close_guard::ClosePhase::Confirming;
                self.close_pending = Some(pending);
                cx.notify();
                return;
            }
            let request = pending.request;
            match request {
                close_guard::CloseRequest::Window { .. } => {
                    self.ready_close = Some(request);
                    cx.notify();
                }
                request => self.execute_tab_close(request, cx),
            }
        } else {
            let message = close_guard::first_save_error(&failures)
                .unwrap_or_else(|| "save failed".to_string());
            pending.phase = close_guard::ClosePhase::Failed(message.clone().into());
            self.close_pending = Some(pending);
            cx.notify();
            // Blocking failure: the close dialog stays open with the
            // inline record, and the platform error service adds the
            // Copy details surface plus a Retry that reruns Save All.
            // A user-cancelled picker is not an error worth a second
            // interrupt when every failure was a cancellation.
            if failures
                .iter()
                .any(|(_, error)| error.as_str() != "Save cancelled")
            {
                let retry = ErrorRetry::new("Try again", {
                    let shell = cx.weak_entity();
                    move |_window, cx| {
                        if let Some(shell) = shell.upgrade() {
                            shell.update(cx, |shell, cx| shell.confirm_save_all(cx));
                        }
                    }
                });
                show_error_dialog_with_retry_on_active_window(
                    cx,
                    ErrorDialogSpec::new("Couldn't save the project", message),
                    retry,
                );
            }
        }
    }

    /// Execute a confirmed tab-scoped close (Save All clean or
    /// Close Without Saving): remove exactly what the request
    /// scoped, resolving selection like the clean paths do.
    fn execute_tab_close(&mut self, request: close_guard::CloseRequest, cx: &mut Context<Self>) {
        match request {
            close_guard::CloseRequest::Tab(id) => {
                self.remove_document_tab_now(id, cx);
            }
            close_guard::CloseRequest::Others { keep, .. } => {
                self.document_tabs.retain(|tab| tab.id == keep);
                self.active_document_ix =
                    self.document_tabs.iter().position(|tab| tab.id == keep);
                self.refresh_menus(cx);
                cx.notify();
            }
            close_guard::CloseRequest::All { .. } => {
                self.document_tabs.clear();
                self.active_document_ix = None;
                self.set_active_view(ActiveView::Home, cx);
                self.refresh_menus(cx);
                cx.notify();
            }
            close_guard::CloseRequest::Window { .. } => {
                // Defensive: window requests stage ready_close.
                self.ready_close = Some(request);
                cx.notify();
            }
        }
    }

    /// Remove one tab now (no dirty check - the caller already
    /// confirmed), falling selection like a clean close.
    fn remove_document_tab_now(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        let Some(ix) = self.document_tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let active_before = self.active_document_id();
        self.document_tabs.remove(ix);
        self.resolve_active_after_removal(active_before, ix, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// One autosave tick (the retained loop's 5 s heartbeat,
    /// plan section 6.3): write every due dirty tab off-thread,
    /// and clear backups for tabs a manual save already cleaned
    /// (io.rs saves detach, so the tick is where the legacy
    /// 'clear on save' lands in the GPUI shell).
    fn autosave_tick(&mut self, cx: &mut Context<Self>) {
        if !easyscanlate_settings::autosave_enabled() {
            return;
        }
        // Flush pending Styling edits so the backup carries
        // them and the dirty gate below sees them (issue #309).
        self.commit_styling_edits(cx);
        let interval = easyscanlate_settings::autosave_interval_secs();
        let now = now_unix();
        let mut writes: Vec<(
            DocumentTabId,
            Entity<ProjectModel>,
            PathBuf,
            Vec<InpaintLayerPixels>,
        )> = Vec::new();
        let mut clears: Vec<(PathBuf, Option<String>)> = Vec::new();
        for tab in &mut self.document_tabs {
            let (dirty, path, pid) = {
                let model = tab.model.read(cx);
                (
                    model.is_dirty(),
                    model.mmtl_path().map(Path::to_path_buf),
                    model.project().project_id().map(str::to_owned),
                )
            };
            if !dirty {
                if let Some(path) = &path
                    && easyscanlate_settings::autosave_dir_for(path).exists()
                {
                    clears.push((path.clone(), pid));
                }
                continue;
            }
            let Some(path) = path else {
                continue;
            };
            if !should_autosave(
                true,
                now,
                tab.last_autosave_unix,
                interval,
                dirty,
                true,
                tab.autosave_busy,
            ) {
                continue;
            }
            tab.autosave_busy = true;
            tab.last_autosave_unix = now;
            let cache_pixels = tab.editor.read(cx).inpaint_cache_pixels(cx);
            writes.push((tab.id, tab.model.clone(), path, cache_pixels));
        }
        for (path, pid) in clears {
            cx.spawn(async move |_this, cx| {
                cx.background_spawn(async move { clear_autosave(&path, pid.as_deref()) })
                    .await;
            })
            .detach();
        }
        for (id, model, path, cache_pixels) in writes {
            let (project, payload) = model.update(cx, |m, cx| {
                m.ensure_project_id(cx);
                (m.project().clone(), inpaint_save_payload(m, cache_pixels))
            });
            let shell_weak = cx.weak_entity();
            cx.spawn(async move |_this, cx| {
                let result = cx
                    .background_spawn(async move {
                        resolve_inpaint_payload(&project, &payload)
                            .and_then(|data| write_autosave(&project, &data, &path).map(|_| ()))
                    })
                    .await;
                let _ = shell_weak.update(cx, |shell, cx| {
                    shell.autosave_write_done(id, result, cx);
                });
            })
            .detach();
        }
    }

    /// Autosave write completion: clear busy; on success stamp
    /// the attempt time and mirror the legacy idle status (only
    /// when the status line is empty or already an autosave
    /// note); failures log only (legacy: never modal).
    fn autosave_write_done(
        &mut self,
        id: DocumentTabId,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.document_tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.autosave_busy = false;
        let done = match result {
            Ok(()) => {
                tab.last_autosave_unix = now_unix();
                Some((tab.model.clone(), tab.last_autosave_unix))
            }
            Err(e) => {
                eprintln!("[autosave] write failed: {e}");
                None
            }
        };
        if let Some((model, last)) = done {
                model.update(cx, |m, cx| {
                    if m.status().is_empty() || m.status().starts_with("Autosaved") {
                        m.set_status(format!("Autosaved {}", format_saved_at(last)), cx);
                    }
                });
        }
    }

    /// Launch post-load recovery checks for clean pathed tabs
    /// not yet checked for their path (render-top pass; one
    /// launch per load, guarded by 'autosave_checked_path' -
    /// the pending-opens precedent). Results land in
    /// 'autosave_check_done' off-thread.
    fn process_autosave_checks(&mut self, cx: &mut Context<Self>) {
        if !easyscanlate_settings::autosave_enabled() {
            return;
        }
        let mut launches: Vec<(DocumentTabId, PathBuf, Option<String>)> = Vec::new();
        for tab in &mut self.document_tabs {
            if tab.autosave_checked_path.is_some() {
                continue;
            }
            let (dirty, path, pid) = {
                let model = tab.model.read(cx);
                (
                    model.is_dirty(),
                    model.mmtl_path().map(Path::to_path_buf),
                    model.project().project_id().map(str::to_owned),
                )
            };
            if dirty {
                continue;
            }
            let Some(path) = path else {
                continue;
            };
            tab.autosave_checked_path = Some(path.clone());
            launches.push((tab.id, path, pid));
        }
        for (id, path, pid) in launches {
            let shell_weak = cx.weak_entity();
            cx.spawn(async move |_this, cx| {
                let found = cx
                    .background_spawn(async move { find_fresher_autosave(&path, pid.as_deref()) })
                    .await;
                let _ = shell_weak.update(cx, |shell, cx| {
                    shell.autosave_check_done(id, found, cx);
                });
            })
            .detach();
        }
    }

    /// Recovery check completion: prompt only when the tab
    /// still exists and is clean (fresh load). One prompt at a
    /// time; a pending close takes precedence (legacy), so a
    /// found backup queues until both slots free.
    fn autosave_check_done(
        &mut self,
        id: DocumentTabId,
        found: Option<AutosaveFound>,
        cx: &mut Context<Self>,
    ) {
        let Some(found) = found else {
            return;
        };
        let title = self
            .document_tabs
            .iter()
            .find(|tab| tab.id == id && !tab.is_dirty(cx))
            .map(|tab| tab.title(cx));
        let Some(title) = title else {
            return;
        };
        if self.autosave_prompt.is_some() || self.close_pending.is_some() {
            self.pending_autosave_found.push((id, found));
            return;
        }
        self.autosave_prompt = Some(close_guard::AutosavePrompt::new(id, title, found));
        cx.notify();
    }

    /// Drain one queued recovery find into the prompt slot
    /// when both dialogs are free (render-top pass).
    fn process_autosave_found(&mut self, cx: &App) {
        if self.autosave_prompt.is_some() || self.close_pending.is_some() {
            return;
        }
        while let Some((id, found)) = self.pending_autosave_found.first().cloned() {
            self.pending_autosave_found.remove(0);
            let title = self
                .document_tabs
                .iter()
                .find(|tab| tab.id == id && !tab.is_dirty(cx))
                .map(|tab| tab.title(cx));
            if let Some(title) = title {
                self.autosave_prompt =
                    Some(close_guard::AutosavePrompt::new(id, title, found));
                return;
            }
        }
    }

    /// Load the prompted autosave (dialog Load / Enter): read
    /// merges onto the tab's live images off-thread; success
    /// swaps the project in dirty (files kept until the next
    /// manual save - legacy), failure stays inline.
    pub(crate) fn load_autosave(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.autosave_prompt.as_mut() else {
            return;
        };
        if prompt.loading {
            return;
        }
        prompt.loading = true;
        prompt.error = None;
        let (dir, tab_id) = (prompt.dir.clone(), prompt.tab_id);
        let Some(tab) = self.document_tabs.iter().find(|tab| tab.id == tab_id) else {
            self.autosave_prompt = None;
            cx.notify();
            return;
        };
        let model = tab.model.clone();
        let (current, fallback_pid, fallback_series) = {
            let project = model.read(cx).project();
            (
                project
                    .images()
                    .iter()
                    .map(|m| (m.id, m.path.clone()))
                    .collect::<Vec<(ImageId, String)>>(),
                project.project_id().map(str::to_owned),
                project.series().map(str::to_owned),
            )
        };
        cx.notify();
        let shell_weak = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            let result = cx
                .background_spawn(async move {
                    load_autosave_project(&dir, &current, fallback_pid, fallback_series)
                })
                .await;
            let _ = shell_weak.update(cx, |shell, cx| {
                shell.finish_autosave_load(tab_id, result, cx);
            });
        })
        .detach();
    }

    /// Autosave load completion (see 'load_autosave').
    fn finish_autosave_load(
        &mut self,
        tab_id: DocumentTabId,
        result: Result<(Project, Vec<InpaintImageData>), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok((project, layers)) => {
                let display = self
                    .autosave_prompt
                    .as_ref()
                    .map(|p| p.saved_at_display.to_string())
                    .unwrap_or_default();
                let count = layers.len();
                if let Some(tab) = self.document_tabs.iter().find(|tab| tab.id == tab_id) {
                    let model = tab.model.clone();
                    let cache = tab.editor.read(cx).page_cache(cx);
                    // Rebuild the cache layers from the recovered
                    // pixels, grouped per page in manifest order;
                    // the recovered patch quad (when the metadata
                    // has one) rides along for clipped painting.
                    let mut restored: Vec<(ImageId, Vec<PageInpaintLayer>)> = Vec::new();
                    for data in &layers {
                        let quad = project
                            .inpaint_for(data.image_id)
                            .find(|patch| patch.bounds == data.bounds)
                            .and_then(|patch| patch.quad);
                        let layer = PageInpaintLayer::from_rgba(
                            data.bounds,
                            quad,
                            data.width,
                            data.height,
                            data.rgba.clone(),
                        );
                        match restored.iter_mut().find(|(id, _)| *id == data.image_id) {
                            Some((_, group)) => group.push(layer),
                            None => restored.push((data.image_id, vec![layer])),
                        }
                    }
                    model.update(cx, |m, cx| {
                        m.apply_autosave_recovery(
                            project,
                            format!(
                                "Loaded autosave from {display} ({count} inpaint layer(s)). Save to keep it."
                            )
                            .into(),
                            cx,
                        );
                    });
                    cache.update(cx, |cache, cx| {
                        for (image_id, group) in restored {
                            cache.set_inpaint_layers(image_id, group, cx);
                        }
                    });
                }
                // Keep the autosave files until the next manual
                // save (crash during review still recovers);
                // only dismiss the prompt (dialog closes at the
                // render-top pass).
                self.autosave_prompt = None;
            }
            Err(e) => {
                if let Some(prompt) = self.autosave_prompt.as_mut() {
                    prompt.loading = false;
                    prompt.error = Some(e.into());
                }
            }
        }
        cx.notify();
    }

    /// Discard the prompted autosave (dialog Discard): delete
    /// the dir off-thread and note it on the tab status.
    pub(crate) fn discard_autosave(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.autosave_prompt.take() else {
            return;
        };
        if prompt.loading {
            self.autosave_prompt = Some(prompt);
            return;
        }
        if let Some(tab) = self
            .document_tabs
            .iter()
            .find(|tab| tab.id == prompt.tab_id)
        {
            let model = tab.model.clone();
            model.update(cx, |m, cx| m.set_status("Autosave discarded.", cx));
        }
        let dir = prompt.dir.clone();
        cx.spawn(async move |_this, cx| {
            cx.background_spawn(async move { clear_autosave_dir(&dir) })
                .await;
        })
        .detach();
        cx.notify();
    }

    /// Dismiss the autosave prompt without deleting (dialog
    /// Later / Escape / overlay): the backup survives for the
    /// next load's check.
    pub(crate) fn dismiss_autosave_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.autosave_prompt.take() else {
            return;
        };
        if prompt.loading {
            self.autosave_prompt = Some(prompt);
            return;
        }
        cx.notify();
    }

    /// Open the close-confirm dialog now, while a Window is at
    /// hand (guard callback, tab-bar listeners, shell actions).
    /// No-op when nothing is pending or the dialog is already
    /// open; an autosave prompt yields (close wins).
    fn open_close_dialog_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_pending.is_none() {
            return;
        }
        if let Some(id) = self.autosave_dialog_id.take() {
            window.close_dialog_by_id(id, cx);
        }
        self.autosave_prompt = None;
        if let Some(id) = self.update_dialog_id.take() {
            window.close_dialog_by_id(id, cx);
        }
        if self.close_dialog_id.is_none()
            && let Some(entity) = cx.weak_entity().upgrade()
        {
            self.close_dialog_id =
                Some(close_guard::show_close_dialog(window, cx, entity));
        }
    }

    /// Render-top dialog pass (P4-04): execute a staged window
    /// close, close dialogs whose state cleared, drain queued
    /// autosave finds, and open the autosave prompt when both
    /// slots are free. The close dialog opens eagerly from the
    /// Window-holding entry points (open_close_dialog_now);
    /// a pending close suppresses the autosave prompt here.
    fn process_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.ready_close.take() {
            if let Some(id) = self.close_dialog_id.take() {
                window.close_dialog_by_id(id, cx);
            }
            if request.is_window() {
                // Window persistence (P7-05, #160): remove_window
                // bypasses the should-close guard, so capture the
                // restorable bounds here, before removal.
                self::window_state::persist_window_bounds(window);
                window.remove_window();
            } else {
                self.execute_tab_close(request, cx);
            }
            return;
        }
        if self.close_pending.is_none()
            && let Some(id) = self.close_dialog_id.take()
        {
            window.close_dialog_by_id(id, cx);
        }
        if self.autosave_prompt.is_none()
            && let Some(id) = self.autosave_dialog_id.take()
        {
            window.close_dialog_by_id(id, cx);
        }
        self.process_autosave_found(cx);
        // Update popup (P7-03, #158; DL-06): the pure gate in
        // update_dialog.rs carries the legacy precedence - close
        // confirm, autosave, onboarding, Settings (with the nested
        // Manage Models/Connect dialogs), New Project, the active
        // project's loading splash, and export all win - and it
        // opens once; an open popup closes by id when dismissed or
        // suppressed, and reopens when the blocking surface clears.
        {
            let popup_requested = self.update_flow.read(cx).popup_requested();
            let loading = self.open_splash(cx).is_some();
            // Legacy gated export on !loading; loading wins when both.
            let exporting = !loading && self.export_overlay(cx).is_some();
            let blockers = update_dialog::UpdatePopupBlockers {
                close_pending: self.close_pending.is_some(),
                autosave_prompt: self.autosave_prompt.is_some(),
                onboarding_completed: self.onboarding_completed(),
                settings_open: self.settings_view.read(cx).is_open(),
                new_project_open: self.new_project_dialog.read(cx).is_open(),
                loading,
                exporting,
            };
            if update_dialog::update_popup_should_open(
                popup_requested,
                blockers,
                self.update_dialog_id.is_some(),
            ) {
                let flow = self.update_flow.clone();
                self.update_dialog_id =
                    Some(update_dialog::show_update_dialog(window, cx, flow));
            } else if self.update_dialog_id.is_some()
                && (!popup_requested || blockers.is_suppressed())
            {
                if let Some(id) = self.update_dialog_id.take() {
                    window.close_dialog_by_id(id, cx);
                }
            }
        }
        if self.close_pending.is_some() {
            // Close wins over an autosave prompt (legacy
            // precedence). The close dialog itself opens eagerly
            // from the Window-holding entry points (guard
            // callback, tab-bar/action handlers) via
            // open_close_dialog_now - never from render, where a
            // Root-less window would panic in open_dialog.
            if let Some(id) = self.autosave_dialog_id.take() {
                window.close_dialog_by_id(id, cx);
            }
            self.autosave_prompt = None;
            return;
        }
        if self.autosave_prompt.is_some() && self.autosave_dialog_id.is_none()
            && let Some(entity) = cx.weak_entity().upgrade()
        {
            self.autosave_dialog_id =
                Some(close_guard::show_autosave_dialog(window, cx, entity));
        }
    }
    fn active_document_id(&self) -> Option<DocumentTabId> {
        self.active_document_ix
            .and_then(|ix| self.document_tabs.get(ix))
            .map(|tab| tab.id)
    }

    /// Prune the pending close against the live tab list:
    /// targets that vanished drop out, and an emptied request
    /// clears (its open dialog closes at the render-top pass).
    fn clear_pending_close_if_gone(&mut self) {
        let Some(mut pending) = self.close_pending.take() else {
            return;
        };
        let existing: Vec<DocumentTabId> =
            self.document_tabs.iter().map(|tab| tab.id).collect();
        if pending.request.retain_existing(&existing) {
            pending
                .targets
                .retain(|(id, _)| existing.contains(id));
            self.close_pending = Some(pending);
        }
    }

    /// Re-resolve the retained active index after a removal:
    /// the previously active tab keeps selection at its shifted
    /// position; if it was removed, the tab that took its place
    /// (or the new last tab) takes over; with no tabs left the
    /// hosted view falls back to Home.
    fn resolve_active_after_removal(
        &mut self,
        active_before: Option<DocumentTabId>,
        removed_ix: usize,
        cx: &mut Context<Self>,
    ) {
        self.clear_pending_close_if_gone();
        if self.document_tabs.is_empty() {
            self.active_document_ix = None;
            self.set_active_view(ActiveView::Home, cx);
            return;
        }
        if let Some(id) = active_before {
            if let Some(ix) = self.document_tabs.iter().position(|tab| tab.id == id) {
                self.active_document_ix = Some(ix);
                return;
            }
        }
        let ix = removed_ix.min(self.document_tabs.len() - 1);
        self.active_document_ix = Some(ix);
    }

    /// Process HomeEvent open requests deferred from the
    /// subscription (which carries no Window): called at the
    /// top of render, where editors can be built (P4-03).
    fn process_pending_open_paths(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_open_paths.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = std::mem::take(&mut self.pending_open_paths);
        for path in paths {
            self.open_document_path(window, path, cx);
        }
    }

    /// Open a settings request raised from Home (which has no Window)
    /// at render-top, where the Root dialog layer is reachable. A
    /// manage-models request (RES-04) raises Settings first when it
    /// is closed, then opens the retained Manage Models dialog as
    /// its nested dialog, matching the Settings sidebar action.
    fn process_pending_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_settings_open {
            self.pending_settings_open = false;
            if let Some(tab) = self.pending_settings_tab.take() {
                self.settings_view
                    .update(cx, |view, cx| view.select_tab(tab, cx));
            }
            self.open_settings(window, cx);
        }
        if self.pending_manage_models_open {
            self.pending_manage_models_open = false;
            if !self.settings_view.read(cx).is_open() {
                self.open_settings(window, cx);
            }
            let settings_view = self.settings_view.clone();
            settings_view.update(cx, |view, cx| {
                view.open_manage_models(window, cx);
            });
        }
    }

    /// Open the retained New Project dialog for HomeEvent::NewProject
    /// at render-top (#251): refresh its duplicate-name and series
    /// lists from the store first, then open with the sidebar button
    /// as the invoking focus so Cancel restores it.
    fn process_pending_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pending_new_project_open {
            return;
        }
        self.pending_new_project_open = false;
        let snapshot = HomeSnapshot::from_store();
        let existing_names = snapshot.project_names();
        let available_series = snapshot
            .series_names()
            .into_iter()
            .map(|name| name.to_string())
            .collect();
        let invoking_focus = self.home_view.read(cx).new_project_focus().clone();
        let dialog = self.new_project_dialog.clone();
        dialog.update(cx, |dialog, cx| {
            dialog.set_existing_project_names(existing_names, cx);
            dialog.set_available_series(available_series, window, cx);
        });
        NewProjectDialog::open(&dialog, Some(invoking_focus), window, cx);
    }

    /// Consume dialog events staged by the subscription (#251): close
    /// the dialog once a request or dropped project consumes it, and
    /// start the next background create worker when idle. The worker's
    /// blocking work (dimension probes + .mmtl write) runs on the
    /// background executor; its result lands in
    /// pending_created_projects for the render-top open.
    fn process_new_project_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_new_project_close {
            self.pending_new_project_close = false;
            let dialog = self.new_project_dialog.clone();
            dialog.update(cx, |dialog, cx| dialog.close(window, cx));
        }
        if self.creating_project {
            return;
        }
        let Some(request) = self.pending_project_creations.pop_front() else {
            return;
        };
        self.creating_project = true;
        self._new_project_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { create_project(&request) })
                .await;
            _ = this.update(cx, |shell, cx| {
                shell.creating_project = false;
                shell.pending_created_projects.push(result);
                cx.notify();
            });
        }));
    }

    /// Open finished project creations as document tabs (#251): the
    /// save already wrote the .mmtl, so the normal loader / recents /
    /// series bookkeeping owns the rest. Failures surface through the
    /// Root notification layer and create no tab.
    fn process_created_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(result) = self.pending_created_projects.pop() {
            match result {
                Ok(created) => {
                    let title = project_title(Some(created.path.as_path()));
                    self.open_document_path(window, created.path, cx);
                    window.push_notification(
                        Notification::success(format!(
                            "Created {} ({} image(s), {})",
                            &*title, created.image_count, created.language
                        )),
                        cx,
                    );
                }
                Err(error) => {
                    window.push_notification(
                        Notification::error(format!(
                            "Couldn't create the project: {error}"
                        )),
                        cx,
                    );
                }
            }
        }
    }

    /// Window activation for IPC forwards (P7-01): a secondary
    /// launch (project or focus-only) brings the primary window
    /// forward. Runs at render-top beside the pending-open
    /// funnel, the first point holding the Window each frame;
    /// the staged flag clears as it fires, so later frames are
    /// untouched.
    fn process_ipc_focus(&mut self, window: &mut Window) {
        if self.ipc_focus_requested {
            self.ipc_focus_requested = false;
            window.activate_window();
        }
    }

    /// Platform close decision (P4-04, plan section 3.3): invoked
    /// by the 'on_window_should_close' callback for every platform
    /// close request. Clean shells close; any dirty tab blocks
    /// (returns false, which already cancelled the platform
    /// close) into a Window close request - a newer window close
    /// replaces a tab-scoped request so the dialog always names
    /// every dirty tab. An autosave prompt yields to the close
    /// (legacy: one prompt at a time, close wins).
    pub(crate) fn on_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        // Pending Styling edits must be visible to the guard
        // before it decides the window is clean (issue #309).
        self.commit_styling_edits(cx);
        let dirty: Vec<DocumentTabId> = self.dirty_document_tab_ids(cx);
        if dirty.is_empty() {
            return true;
        }
        let already = matches!(
            self.close_pending.as_ref().map(|p| &p.request),
            Some(close_guard::CloseRequest::Window { .. })
        );
        if !already {
            self.begin_close_request(close_guard::CloseRequest::Window { dirty }, cx);
        }
        false
    }

    /// Commit every tab editor's Styling working copy (issue
    /// #309) before a close decision or a shell-owned save
    /// snapshot. The panel's own commit points are selection
    /// changes and preset applies, so an edit made while the
    /// selection held still must be flushed here or it never
    /// reaches the model the save/guard reads.
    fn commit_styling_edits(&self, cx: &mut Context<Self>) {
        for tab in &self.document_tabs {
            tab.editor.update(cx, |editor, cx| {
                editor.commit_styling_edits(cx);
            });
        }
    }

    /// Ids of every dirty document tab, in display order.
    fn dirty_document_tab_ids(&self, cx: &App) -> Vec<DocumentTabId> {
        self.document_tabs
            .iter()
            .filter(|tab| tab.is_dirty(cx))
            .map(|tab| tab.id)
            .collect()
    }

    /// Record a blocked close (plan section 3.3): snapshot the
    /// dirty targets' titles for the dialog, replace any
    /// earlier pending request, and notify (the render-top
    /// pass opens the dialog where a Window is at hand).
    fn begin_close_request(
        &mut self,
        request: close_guard::CloseRequest,
        cx: &mut Context<Self>,
    ) {
        let targets = request
            .dirty_ids()
            .iter()
            .filter_map(|id| {
                self.document_tabs
                    .iter()
                    .find(|tab| tab.id == *id)
                    .map(|tab| (*id, tab.title(cx)))
            })
            .collect();
        self.close_pending = Some(close_guard::ClosePending::new(request, targets));
        cx.notify();
    }

    /// Custom title bar (title_bar.rs): the kit TitleBar owns dragging
    /// and the caption buttons; the shell supplies the retained title,
    /// the Settings button's tracked focus handle, and its open
    /// handler (P3-06). This is the only chrome path - the window was
    /// opened with TitleBar::window_options(), so no native title bar
    /// exists behind it (ADR-0001 P0-02/D8).
    ///
    /// Onboarding gate chrome (ON-02, #348; SH-09, #330): the legacy
    /// frame was called without title content while setup was
    /// mandatory (`src/app/view.rs:16-20`), so the tab strip
    /// disappeared while the title bar itself stayed. The strip
    /// renders only when the gate hosts a non-onboarding view; the
    /// fake test-ui tab bypasses the gate and keeps it. The Settings
    /// gear sits at the end of the strip row, so it hides with the
    /// strip instead of staying as the only content.
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let strip_visible = self.is_tab_strip_visible();
        let mut title_bar = ShellTitleBar::new(self.settings_focus.clone())
            .settings(strip_visible)
            .on_settings_click(cx.listener(|this, _event, window, cx| {
                this.open_settings(window, cx);
            }));
        if strip_visible {
            title_bar = title_bar.tabs(self.render_tab_bar(cx));
        }
        title_bar
    }

    /// Whether the title-bar tab strip is visible. The onboarding
    /// gate is blocking (see `render_title_bar`); test-ui bypasses
    /// the gate, so the fake tab keeps the full chrome.
    fn is_tab_strip_visible(&self) -> bool {
        self.is_test_ui() || self.gated_active_view() != ActiveView::Onboarding
    }

    /// Project-open splash state (SH-01, #323): the active editor
    /// tab's in-flight load as the (status, generation) pair the
    /// splash renders, or None when no editor load is running.
    /// Iced gated the splash on the active non-Home tab's own
    /// loading flag, so switching Home hides it without cancelling
    /// the load.
    fn open_splash(&self, cx: &App) -> Option<(SharedString, u64)> {
        if self.gated_active_view() != ActiveView::Editor {
            return None;
        }
        let editor = self.active_project_editor().read(cx);
        let model = editor.model().read(cx);
        if !model.is_loading() {
            return None;
        }
        Some((model.status().clone(), model.load_generation()))
    }

    /// Raster-export progress state (SH-02, #324): the active editor
    /// tab's in-flight manual export counters and destination, or
    /// None when nothing is exporting. Iced gated its overlay on the
    /// active non-Home tab's own `exporting` flag (loading took
    /// precedence), so switching to Home hides the card without
    /// cancelling the run.
    fn export_overlay(&self, cx: &App) -> Option<ExportOverlayState> {
        if self.gated_active_view() != ActiveView::Editor {
            return None;
        }
        self.active_project_editor().read(cx).export_overlay(cx)
    }

    /// Open the settings dialog through the window's Root layer
    /// (P3-06, #109), with the title-bar Settings button as the
    /// invoking control whose focus is restored on close. The
    /// dialog entity is retained by the shell; opening while it
    /// is already open is a no-op in SettingsView::open.
    ///
    /// The Project tab (#261) is bound to the hosted editor's
    /// model; no project is passed while Home (or the onboarding
    /// gate) is the active view, so the tab renders its empty
    /// state instead of the boot editor's model. The Advanced
    /// tab's translation transfer card (#282) receives the same
    /// active model through its own set_project seam.
    fn open_settings(&self, window: &mut Window, cx: &mut App) {
        // Hand the Advanced tab's translation transfer card the
        // active project model (the settings shell owns none of
        // its own); Home/Onboarding pass None so the card shows
        // its open-a-project copy.
        let project = if self.active_view() == ActiveView::Editor {
            Some(self.active_project_editor().read(cx).model().clone())
        } else {
            None
        };
        let advanced_tab = self
            .settings_view
            .read(cx)
            .advanced_tab()
            .clone();
        advanced_tab.update(cx, |tab, cx| {
            tab.set_project(window, project.clone(), cx);
        });
        let settings_view = self.settings_view.clone();
        settings_view.update(cx, |view, cx| view.set_project(project, window, cx));
        SettingsView::open(
            &self.settings_view,
            Some(self.settings_focus.clone()),
            window,
            cx,
        );
    }

    /// Document tab bar chrome (tab_bar.rs): a distinct Home entry
    /// plus the document chip strip with overflow handling (P4-03).
    /// Controlled: the shell passes live tab snapshots (title +
    /// dirty from each tab model) and its selection in, and
    /// applies click and close requests through
    /// select_document_tab / close_document_tab /
    /// close_other_document_tabs / close_all_document_tabs.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        ShellTabBar::new(self.tab_selection(), self.tab_bar_scroll.clone())
            .tabs(self.document_tab_snapshots(cx))
            .on_home_click(cx.listener(|this, _event, _window, cx| {
                this.select_home(cx);
            }))
            .on_new_tab(cx.listener(|this, _event, window, cx| {
                this.new_document_tab(window, cx);
            }))
            .on_tab_click(cx.listener(|this, index, _window, cx| {
                this.select_document_tab(*index, cx);
            }))
            .on_close_tab(cx.listener(|this, id, window, cx| {
                this.close_document_tab(*id, cx);
                this.open_close_dialog_now(window, cx);
            }))
            .on_close_others(cx.listener(|this, id, window, cx| {
                this.close_other_document_tabs(*id, cx);
                this.open_close_dialog_now(window, cx);
            }))
            .on_close_all(cx.listener(|this, _event, window, cx| {
                this.close_all_document_tabs(cx);
                this.open_close_dialog_now(window, cx);
            }))
    }

    /// Render dispatch to the feature views. No feature logic
    /// beyond composition lives here. Onboarding/Editor dispatch goes
    /// through the onboarding gate (see module docs): Home mounts
    /// the retained HomeView entity (P3-01), Onboarding the retained
    /// OnboardingView wizard (P3-15), and Editor mounts the active document tab
    /// editor (P4-03), falling back to the boot ProjectEditor
    /// (P4-01) before any document opens. Arms unify as
    /// AnyElement because each hosted view
    /// is a distinct type.
    fn render_active_view(&self, _cx: &mut Context<Self>) -> AnyElement {
        // test-ui (#94): the fake tab bypasses the onboarding
        // gate entirely, mirroring the legacy test-ui boot.
        if let Some(view) = &self.test_ui_view {
            return view.clone().into_any_element();
        }
        match self.gated_active_view() {
            ActiveView::Onboarding => self.onboarding_view.clone().into_any_element(),
            ActiveView::Home => self.home_view.clone().into_any_element(),
            ActiveView::Editor => self.active_project_editor().clone().into_any_element(),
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
        // Deferred HomeEvent opens (P4-03): build their document
        // tabs now that the window is at hand, before either
        // the tab bar or the hosted editor renders.
        self.process_pending_open_paths(window, cx);
        self.process_pending_settings(window, cx);
        self.process_series_notices(window, cx);
        // New Project workflow (#251): open the dialog a Home button
        // click requested, close it when a create request or dropped
        // project consumed it, and open finished creations as tabs.
        self.process_pending_new_project(window, cx);
        self.process_new_project_requests(window, cx);
        self.process_created_projects(window, cx);
        // Single-instance focus (P7-01, #156): a forwarded
        // secondary launch activates this window at the same
        // render-top pass (guide window.md: activate_window on
        // the live Window). No-op unless a forward staged it.
        self.process_ipc_focus(window);
        // Autosave lifecycle (P4-04): launch post-load recovery
        // checks for newly clean pathed tabs, then open/close
        // dialogs whose state changed (close guard + autosave
        // prompt share this one pass, close taking precedence).
        self.process_autosave_checks(cx);
        self.process_dialogs(window, cx);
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
        let mut root = div()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Tab-bar keyboard context (issues #90/#122): the tracked
            // shell focus keeps Ctrl+1..9 dispatchable from any
            // chrome control, and the actions land on this root.
            .track_focus(&self.shell_focus)
            .key_context(tab_bar::TAB_BAR_KEY_CONTEXT)
            .on_action(cx.listener(Self::on_action_new_tab))
            .on_action(cx.listener(Self::on_action_close_tab))
            .on_action(cx.listener(Self::on_action_close_all_tabs))
            .on_action(cx.listener(Self::on_action_next_tab))
            .on_action(cx.listener(Self::on_action_prev_tab))
            .on_action(cx.listener(Self::on_action_select_tab))
            // File > Open Project from shell chrome while Home is
            // hosted (issue #252): the editor's own handler stays
            // authoritative whenever an editor holds focus.
            .on_action(cx.listener(Self::on_action_open_project))
            // External file drop (P7-02, #157): drag-move paints
            // the hover ring, drop opens dropped .mmtl projects
            // (platform::file_drop routing), exit clears. The
            // New Project dialog form registers its own intake
            // listeners in its Root overlay tree (#107); those
            // drops never reach this root.
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    this.on_app_drag_move(event, cx);
                },
            ))
            .on_drop(cx.listener(
                |this, paths: &ExternalPaths, _window, cx| {
                    this.on_app_drop_paths(paths.paths(), cx);
                },
            ))
            .on_file_drop_exit(cx.listener(|this, _event, _window, cx| {
                this.set_file_drop_hovered(false, cx);
            }))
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
                    .child(self.render_active_view(cx)),
            );
        // External-drop hover ring (P7-02, #157): a primary
        // border over the window edges while an Explorer drag
        // hovers the shell; dropped .mmtl opening is the
        // on_drop path above. Painted last (topmost) and only
        // during the drag, so it never sits in the click path
        // at rest.
        if self.file_drop_hovered {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .border_1()
                    .border_color(cx.theme().primary),
            );
        }
        // Project-open splash (SH-01, #323): block the empty editor
        // while the active tab's load is still in flight. Painted
        // last so it sits over the content and the drop ring; its
        // title strip has no hitbox, so the tab bar stays live.
        if let Some((status, generation)) = self.open_splash(cx) {
            root = root.child(OpenSplash::new(status, generation));
        }
        // Raster-export progress overlay (SH-02, #324): block the
        // editor while the active tab's manual export runs, with the
        // legacy counts, bar, percent, folder and Cancel. Loading
        // wins when both, as the Iced view gated `is_exporting` on
        // `!is_loading`.
        if self.open_splash(cx).is_none()
            && let Some(state) = self.export_overlay(cx)
        {
            let folder = state
                .folder
                .as_ref()
                .map(|folder| folder.display().to_string().into());
            root = root.child(
                ExportOverlay::new(state.done, state.total, state.failed, folder).on_cancel(
                    cx.listener(|this, _event, _window, cx| {
                        if this.gated_active_view() == ActiveView::Editor {
                            this.active_project_editor()
                                .update(cx, |editor, cx| editor.cancel_export(cx));
                        }
                    }),
                ),
            );
        }
        root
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
            shell.read_with(cx, |shell, _cx| shell.project_editor().entity_id()),
            editor_id,
            "the editor entity is retained, not rebuilt per open"
        );

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Project-open splash (SH-01 / #323): an unresolved `.mmtl` load
    /// blocks the editor with the legacy card instead of exposing the
    /// empty project. The title strip stays interactive (only the
    /// content area occludes), Home hides the splash without
    /// cancelling the load, and the resolved load unmounts it.
    #[gpui_kit::test]
    fn open_splash_covers_the_editor_until_the_load_resolves(cx: &mut TestAppContext) {
        use gpui_kit::component::TITLE_BAR_HEIGHT;

        use super::loading_splash::{
            SPLASH_CARD_SELECTOR, SPLASH_SCRIM_SELECTOR, SPLASH_STATUS_SELECTOR,
        };

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        shell.update(cx, |shell, cx| shell.set_onboarding_completed_override(true, cx));
        cx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-splash-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("pending.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");

        // Stage an open without pumping the background loader: this
        // is the frame a slow load leaves on screen.
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_document_path(window, file.clone(), cx);
            });
        });
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("open adds a tab");
        assert!(
            model.read_with(cx, |model, _cx| model.is_loading()),
            "the tab model is in its loading state"
        );
        assert!(shell.read_with(cx, |shell, cx| shell.open_splash(cx).is_some()));

        cx.update(|window, cx| window.render_frame(cx));
        let viewport = cx.update(|window, _cx| window.viewport_size());
        let scrim = cx
            .debug_bounds(SPLASH_SCRIM_SELECTOR)
            .expect("content scrim is drawn");
        let card = cx
            .debug_bounds(SPLASH_CARD_SELECTOR)
            .expect("splash card is drawn");
        let status = cx
            .debug_bounds(SPLASH_STATUS_SELECTOR)
            .expect("status line is drawn");

        // The title strip is dimmed only: the content scrim starts
        // under the kit title bar and covers the rest of the window.
        assert!(
            f32::from(scrim.origin.y) >= f32::from(TITLE_BAR_HEIGHT),
            "the splash leaves the title bar band interactive"
        );
        assert!(
            (f32::from(scrim.origin.y) + f32::from(scrim.size.height)
                - f32::from(viewport.height))
            .abs()
                <= 1.0,
            "the scrim reaches the window bottom"
        );
        assert!(
            (f32::from(scrim.size.width) - f32::from(viewport.width)).abs() <= 1.0,
            "the scrim spans the window width"
        );

        // The card is centered in the dimmed content area; the status
        // line paints inside it (top-left, legacy layout).
        let card_center = f32::from(card.origin.y) + f32::from(card.size.height) / 2.0;
        let content_center =
            f32::from(scrim.origin.y) + f32::from(scrim.size.height) / 2.0;
        assert!(
            (card_center - content_center).abs() <= 1.0,
            "the splash card is centered in the content area"
        );
        assert!(
            f32::from(status.origin.y) >= f32::from(card.origin.y)
                && f32::from(status.origin.y)
                    < f32::from(card.origin.y) + f32::from(card.size.height),
            "the status line paints inside the card"
        );

        // Home hides the splash without cancelling the load; returning
        // to the tab restores it.
        shell.update(cx, |shell, cx| shell.select_home(cx));
        cx.update(|window, cx| window.render_frame(cx));
        assert!(cx.debug_bounds(SPLASH_CARD_SELECTOR).is_none());
        assert!(model.read_with(cx, |model, _cx| model.is_loading()));

        shell.update(cx, |shell, cx| shell.select_document_tab(0, cx));
        cx.update(|window, cx| window.render_frame(cx));
        assert!(cx.debug_bounds(SPLASH_CARD_SELECTOR).is_some());

        // Resolving the load (the fixture fails fast) clears the flag
        // and unmounts the splash.
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(!model.read_with(cx, |model, _cx| model.is_loading()));
        assert!(
            cx.debug_bounds(SPLASH_CARD_SELECTOR).is_none(),
            "a resolved load leaves no splash"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Raster-export overlay (SH-02 / #324): while the active tab's
    /// manual export runs, the shell draws the legacy card (status,
    /// percent, folder, Cancel) over a blocking scrim. Cancel stops the
    /// run, unmounts the card and reports the legacy status line.
    #[gpui_kit::test]
    fn export_overlay_draws_progress_and_cancel_stops_the_run(cx: &mut TestAppContext) {
        use gpui_kit::{Modifiers, MouseButton};

        use super::export_progress::{
            EXPORT_CANCEL_SELECTOR, EXPORT_CARD_SELECTOR, EXPORT_FOLDER_SELECTOR,
            EXPORT_PERCENT_SELECTOR, EXPORT_PROGRESS_SELECTOR, EXPORT_SCRIM_SELECTOR,
            EXPORT_STATUS_SELECTOR,
        };

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, _cx| window.activate_window());
        shell.update(&mut vcx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
            shell.set_active_view(ActiveView::Editor, cx);
        });

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-export-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let editor = shell.read_with(&*vcx, |shell, _cx| shell.project_editor().clone());
        let model = editor.read_with(&*vcx, |editor, cx| editor.model().clone());
        model.update(&mut vcx, |model, cx| {
            // Missing sources fail per page at export time; the run
            // is held below so those results never finalize it.
            for name in ["missing-a.png", "missing-b.png"] {
                model.add_image(dir.join(name).display().to_string(), 10.0, 10.0, cx);
            }
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let out = dir.join("out");
        editor.update(&mut vcx, |editor, cx| {
            editor
                .start_export(out.clone(), cx)
                .expect("manual export starts");
            // Hold the in-flight state: drop the consumer task so the
            // producer's page results cannot finalize the run before
            // the Cancel click, keeping the interaction deterministic.
            editor.export_run().update(cx, |run, _cx| run.hold_for_test());
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let card = vcx
            .debug_bounds(EXPORT_CARD_SELECTOR)
            .expect("export card is drawn");
        let scrim = vcx
            .debug_bounds(EXPORT_SCRIM_SELECTOR)
            .expect("export scrim is drawn");
        let status = vcx
            .debug_bounds(EXPORT_STATUS_SELECTOR)
            .expect("export status line is drawn");
        assert!(vcx.debug_bounds(EXPORT_PROGRESS_SELECTOR).is_some());
        assert!(vcx.debug_bounds(EXPORT_PERCENT_SELECTOR).is_some());
        assert!(vcx.debug_bounds(EXPORT_FOLDER_SELECTOR).is_some());
        let cancel = vcx
            .debug_bounds(EXPORT_CANCEL_SELECTOR)
            .expect("export Cancel button is drawn");

        // The card sits centered over the content; its lines paint
        // inside it, as the Iced column did.
        assert!(
            f32::from(status.origin.y) >= f32::from(card.origin.y)
                && f32::from(status.origin.y)
                    < f32::from(card.origin.y) + f32::from(card.size.height),
            "the status line paints inside the card"
        );
        assert!(
            f32::from(cancel.origin.y) >= f32::from(card.origin.y)
                && f32::from(cancel.origin.y) + f32::from(cancel.size.height)
                    <= f32::from(card.origin.y) + f32::from(card.size.height),
            "Cancel paints inside the card"
        );
        assert!(
            f32::from(scrim.origin.y) >= f32::from(gpui_kit::component::TITLE_BAR_HEIGHT),
            "the export scrim leaves the title bar band interactive"
        );

        vcx.simulate_mouse_down(cancel.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(cancel.center(), MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(
            vcx.debug_bounds(EXPORT_CARD_SELECTOR).is_none(),
            "Cancel unmounts the export card"
        );
        assert!(
            !editor.read_with(&*vcx, |editor, cx| editor.export_running(cx)),
            "Cancel stops the run"
        );
        model.read_with(&*vcx, |model, _cx| {
            assert_eq!(
                model.status().as_str(),
                "Export cancelled.",
                "Cancel reports the legacy status line"
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue #252 acceptance: an Open Project picker result from Home
    /// routes through the shell's `open_document_path` as a new
    /// document tab, and an existing dirty tab keeps its identity,
    /// model, and dirty state.
    #[gpui_kit::test]
    fn home_open_project_pick_opens_new_tab_and_keeps_dirty_tab(cx: &mut TestAppContext) {
        use super::tab_bar::DocumentTabId;
        use crate::features::home::home_view::picker_returning;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));

        // One existing document tab, edited so it is dirty.
        let shell_focus = shell.read_with(&vcx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let dirty_model = shell
            .read_with(&vcx, |shell, _cx| shell.document_tab_model(0))
            .expect("dirty tab model exists");
        mark_document_dirty(&dirty_model, &mut vcx);
        assert!(dirty_model.read_with(&vcx, |model, _cx| model.is_dirty()));

        // Home runs its picker; the scripted result stands in for the
        // native dialog so CI never opens one.
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-home-pick-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let picked = dir.join("picked.mmtl");
        std::fs::write(&picked, b"x").expect("temp project file");

        let home_view = shell.read_with(&vcx, |shell, _cx| shell.home_view.clone());
        home_view.update(&mut vcx, |home, cx| {
            home.set_project_picker(picker_returning(picked.clone()));
            home.request_open_project(cx);
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.document_tab_count()),
            2,
            "the picker result opens one new document tab"
        );
        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.document_tab_id(0)),
            Some(DocumentTabId(1)),
            "the existing tab keeps its stable id"
        );
        assert!(
            dirty_model.read_with(&vcx, |model, _cx| model.is_dirty()),
            "the existing dirty tab is untouched"
        );
        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.active_document_ix()),
            Some(1),
            "the new tab becomes active"
        );
        let expected = crate::features::project::io::normalize_mmtl_path(&picked);
        assert_eq!(
            shell.read_with(&vcx, |shell, cx| shell.document_tabs[1].effective_path(cx)),
            Some(expected),
            "the picked path lands in the new tab"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HM-01 (#333): a Home Series change retags the matching open
    /// document tab model (dirty and unsaved) instead of writing the
    /// file underneath the editor.
    #[gpui_kit::test]
    fn home_series_change_retags_an_open_document_tab(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));

        let shell_focus = shell.read_with(&vcx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(&vcx, |shell, _cx| shell.document_tab_model(0))
            .expect("document tab model");
        let path = std::path::PathBuf::from("C:/books/keep-me.mmtl");
        model.update(&mut vcx, |model, cx| model.mark_saved(path.clone(), cx));

        let home = shell.read_with(&vcx, |shell, _cx| shell.home_view.clone());
        home.update(&mut vcx, |home, cx| {
            home.apply_series_local(
                &gpui_kit::SharedString::from(path.to_string_lossy().into_owned()),
                Some("Solo Leveling".to_string()),
                cx,
            );
        });
        vcx.run_until_parked();

        assert_eq!(
            model.read_with(&vcx, |model, _cx| model
                .project()
                .series()
                .map(str::to_owned)),
            Some("Solo Leveling".to_string()),
            "the open tab takes the Home reassignment"
        );
        assert!(
            model.read_with(&vcx, |model, _cx| model.is_dirty()),
            "the open tab keeps the change unsaved, like the settings tab"
        );
        assert_eq!(
            model.read_with(&vcx, |model, _cx| model.status().to_string()),
            easyscanlate_settings::series::assignment_label(Some("Solo Leveling"))
        );
    }

    /// HM-01 (#333): with no matching tab, the shell persists the tag
    /// into the closed project's `.mmtl` on the background executor.
    #[gpui_kit::test]
    fn home_series_change_persists_to_a_closed_project(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-home-series-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("closed.mmtl");
        easyscanlate_mmtl::save_mmtl(&easyscanlate_model::Project::new(), &[], &path)
            .expect("seed project file");

        let home = shell.read_with(&vcx, |shell, _cx| shell.home_view.clone());
        home.update(&mut vcx, |home, cx| {
            home.apply_series_local(
                &gpui_kit::SharedString::from(path.to_string_lossy().into_owned()),
                Some("Persisted".to_string()),
                cx,
            );
        });

        // The detached write runs off the foreground executor; poll the
        // file briefly instead of assuming one scheduler pump completes
        // the disk roundtrip.
        let mut persisted = false;
        for _ in 0..100 {
            vcx.run_until_parked();
            if easyscanlate_mmtl::load_mmtl(&path)
                .is_ok_and(|loaded| loaded.project.series() == Some("Persisted"))
            {
                persisted = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(persisted, "the closed project's series tag was written");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Open Project never replaces the active model (issue
    /// #253): with tab A dirty, the Ctrl+O path (the editor
    /// picker continuation requesting tab B) opens B alongside
    /// A; A keeps its stable id, dirty flag, and content.
    /// Picking A again dedups to its existing tab instead of
    /// reloading over the edit.
    #[gpui_kit::test]
    fn open_project_request_opens_new_tab_and_keeps_dirty_tab(cx: &mut TestAppContext) {
        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-open-new-tab-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let first_path = dir.join("first.mmtl");
        let second_path = dir.join("second.mmtl");
        let page_path = dir.join("page.png");
        std::fs::write(&first_path, b"x").expect("first fixture");
        std::fs::write(&second_path, b"x").expect("second fixture");
        let page = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(page)
            .save(&page_path)
            .expect("write tiny png");

        // Tab A through the same shell seam every open funnels
        // into once a path is at hand.
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_document_path(window, first_path.clone(), cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let first_model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab A model exists");
        first_model.update(cx, |model, cx| {
            model.add_image(page_path.to_string_lossy().into_owned(), 2.0, 2.0, cx);
            let _ = model.set_series(Some("Keep Me".to_owned()), cx);
        });
        cx.run_until_parked();
        assert!(first_model.read_with(cx, |model, _cx| model.is_dirty()));
        let first_editor = shell.read_with(cx, |shell, _cx| shell.active_project_editor().clone());

        // Ctrl+O on tab A: the picker would return second_path
        // and its continuation requests the shell open it.
        first_editor.update(cx, |editor, cx| editor.request_open_project_path(second_path, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            2,
            "opening B adds a tab instead of replacing A"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(1),
            "the newly opened tab is active"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_id(0)),
            Some(DocumentTabId(1)),
            "tab A keeps its stable id"
        );
        first_model.update(cx, |model, _cx| {
            assert!(model.is_dirty(), "opening B leaves tab A dirty");
            assert_eq!(model.project().series(), Some("Keep Me"));
            assert_eq!(model.project().image_count(), 1, "content intact");
        });

        // Picking A again (same path) dedups to the existing
        // tab: no third tab, A active again, edit intact.
        first_editor.update(cx, |editor, cx| editor.request_open_project_path(first_path, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            2,
            "same-path open dedups instead of adding a tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(0),
            "dedup activates the existing tab"
        );
        first_model.update(cx, |model, _cx| {
            assert!(model.is_dirty(), "dedup-open preserves dirty");
            assert_eq!(model.project().series(), Some("Keep Me"));
            assert_eq!(model.project().image_count(), 1);
            assert_eq!(model.status().as_str(), "Already open: first");
        });

        let _ = std::fs::remove_dir_all(&dir);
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

    /// Visual/interaction test for the shell chrome (issues
    /// #90/#122): the custom title bar content is drawn at the
    /// top, the tab row below it renders the Home entry plus one
    /// chip per open document, clicking a document tab
    /// selects it, clicking Home selects Home, the close button
    /// removes a clean tab, a dirty model edit shows the dirty
    /// dot, the Ctrl-key actions dispatch through the shell
    /// focus path, and at a narrow window width the Home entry
    /// stays in the window while tab widths stay capped
    /// (overflow handling). Tab selection is asserted through
    /// the onboarding gate (P1-08: selection derives from the
    /// gated view, and tests never write the shared settings
    /// store), alongside the store-independent raw view and
    /// retained active document index the clicks actually move.
    /// Caption-button behavior itself is the kit TitleBar own
    /// tested contract.
    #[gpui_kit::test]
    fn chrome_renders_and_selects_home_and_document_tabs(cx: &mut TestAppContext) {
        use gpui_kit::component::TITLE_BAR_HEIGHT;
        use gpui_kit::{Modifiers, MouseButton, px, size};

        // Production init sequence first, as in the test above.
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        // Pin the gate complete: ON-02 hides the strip while setup is
        // mandatory, and this test exercises the ready-state chrome.
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.tab_selection()),
            shell.read_with(cx, |shell, _cx| ShellTabSelection::for_active_view(
                shell.gated_active_view(),
                shell.active_document_ix()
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
            f32::from(tab_bar.origin.y) >= f32::from(title.origin.y)
                && f32::from(tab_bar.origin.y) + f32::from(tab_bar.size.height)
                    <= f32::from(title.origin.y) + f32::from(title.size.height) + 1.0,
            "tab strip sits inside the title bar"
        );
        let home_entry = cx
            .debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
            .expect("Home entry is drawn");
        assert!(
            home_entry.size.width > px(0.),
            "Home entry has non-zero width"
        );
        // SH-10: the chip carries the bundled app mark at the legacy
        // 14x14 size, not the document glyph the port substituted.
        let home_icon = cx
            .debug_bounds(super::tab_bar::HOME_ICON_SELECTOR)
            .expect("the Home chip draws the app mark");
        assert_eq!(
            (home_icon.size.width, home_icon.size.height),
            (px(14.), px(14.)),
            "the app mark keeps the legacy 14x14 size"
        );
        assert!(
            home_icon.origin.x >= home_entry.origin.x
                && home_icon.origin.x + home_icon.size.width
                    <= home_entry.origin.x + home_entry.size.width
                && home_icon.origin.y >= home_entry.origin.y
                && home_icon.origin.y + home_icon.size.height
                    <= home_entry.origin.y + home_entry.size.height,
            "the app mark sits inside the Home chip"
        );
        assert!(
            selector_bounds(cx, super::tab_bar::document_tab_selector(
                super::tab_bar::DocumentTabId(1)
            ))
            .is_none(),
            "no document tabs are drawn before any document opens"
        );

        // Open two documents through the NewTab action (the
        // Ctrl+T path): each renders one chip under a
        // stable id, and the newest becomes the selection.
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        for _ in 0..2 {
            cx.update(|window, cx| {
                shell_focus.dispatch_action(&super::commands::NewTab, window, cx)
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
        }
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            2
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(1)
        );
        assert!(
            selector_bounds(cx, super::tab_bar::document_tab_selector(
                super::tab_bar::DocumentTabId(1)
            ))
            .is_some(),
            "first document tab is drawn"
        );

        // Click the first document tab: its editor hosts and
        // that tab becomes the selection.
        let tab = selector_bounds(
            cx, super::tab_bar::document_tab_selector(
                super::tab_bar::DocumentTabId(1),
            ))
            .expect("first document tab is drawn");
        cx.simulate_mouse_down(tab.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(tab.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(0)
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.tab_selection()),
            shell.read_with(cx, |shell, _cx| ShellTabSelection::for_active_view(
                shell.gated_active_view(),
                shell.active_document_ix()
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
                shell.active_document_ix()
            )),
            "tab selection derives from the gated view, not the raw view"
        );

        // Keyboard path: dispatching SelectTab{Project(0)} (the
        // Ctrl+2 action) through the shell focus handle selects
        // the first document tab, distinct from Ctrl+1 Home.
        cx.update(|window, cx| {
            shell_focus.dispatch_action(
                &super::commands::SelectTab {
                    selection: super::commands::TabSelect::Project(0),
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(0)
        );

        // Close button: clicking the second tab close button
        // removes that (clean) tab without selecting it first.
        cx.update(|window, cx| window.render_frame(cx));
        let close = selector_bounds(
            cx, super::tab_bar::document_tab_close_selector(
                super::tab_bar::DocumentTabId(2),
            ))
            .expect("second document tab close button is drawn");
        cx.simulate_mouse_down(close.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(close.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "close button removed its clean tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(0)
        );

        // Dirty dot: the remaining tab is clean (no dot), then a
        // model edit (dirty) renders its dot and its snapshot
        // reports the dirty state live from the model.
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            selector_bounds(cx, super::tab_bar::document_tab_dirty_selector(
                super::tab_bar::DocumentTabId(1)
            ))
            .is_none(),
            "clean tab shows no dirty dot"
        );
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("active document model exists");
        model.update(cx, |model, cx| {
            let _ = model.set_series(Some("Dirty Series".to_owned()), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            selector_bounds(cx, super::tab_bar::document_tab_dirty_selector(
                super::tab_bar::DocumentTabId(1)
            ))
            .is_some(),
            "dirty tab shows its dirty dot"
        );
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .document_tab_snapshots(cx)
                .iter()
                .map(|tab| tab.is_dirty())
                .collect::<Vec<_>>()),
            vec![true],
            "tab snapshot reflects the model dirty state"
        );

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
        let tab = selector_bounds(
            cx, super::tab_bar::document_tab_selector(
                super::tab_bar::DocumentTabId(1),
            ))
            .expect("first document tab is drawn at narrow width");
        assert_eq!(
            tab.size.width,
            super::tab_bar::TAB_CHIP_WIDTH,
            "document chip keeps the fixed legacy width at narrow width"
        );
    }

    /// SH-04 / #325: document tabs are the legacy 160x24 chips, not
    /// kit folder tabs. The inactive chips stay transparent over the
    /// strip, the selected chip paints the 0.70 panel fill with a
    /// top-only 6px radius, and every chip keeps the fixed legacy
    /// width instead of shrinking to its label.
    #[gpui_kit::test]
    fn document_tab_chips_use_the_iced_geometry(cx: &mut TestAppContext) {
        use gpui_kit::{Background, px, size};

        use super::tab_bar::{
            DocumentTabId, TAB_CHIP_HEIGHT, TAB_CHIP_WIDTH, document_tab_selector,
        };
        use crate::shell::theme::panel_bg;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        // Ready-state chrome: the strip is hidden while setup is
        // mandatory (ON-02 hides it).
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(cx, &shell_focus);
        create_document_tab(cx, &shell_focus);
        cx.update(|window, cx| window.render_frame(cx));

        let home = cx
            .debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
            .expect("Home chip is drawn");
        let inactive =
            selector_bounds(cx, document_tab_selector(DocumentTabId(1)))
                .expect("first document chip is drawn");
        let active =
            selector_bounds(cx, document_tab_selector(DocumentTabId(2)))
                .expect("second document chip is drawn");
        for (name, bounds) in [("Home", home), ("inactive", inactive), ("active", active)] {
            assert_eq!(
                bounds.size,
                size(TAB_CHIP_WIDTH, TAB_CHIP_HEIGHT),
                "{name} chip keeps the legacy fixed chip size"
            );
        }

        let active_fill: Background = panel_bg().into();
        assert_eq!(
            painted_button_fill(cx, active),
            active_fill,
            "the selected chip paints the 0.70 panel fill"
        );
        let inactive_fill = cx.update(|window, _cx| {
            let scaled = inactive.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .map(|quad| quad.background)
        });
        assert!(
            inactive_fill.is_none(),
            "an inactive chip stays transparent (no opaque chip bar)"
        );

        let scale = cx.update(|window, _cx| window.scale_factor());
        let radii = cx.update(|window, _cx| {
            let scaled = active.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .expect("the selected chip paints its fill")
                .corner_radii
        });
        let radius = px(6.).scale(scale);
        assert_eq!(radii.top_left, radius, "top-left radius is the legacy 6px");
        assert_eq!(radii.top_right, radius, "top-right radius is the legacy 6px");
        assert_eq!(
            radii.bottom_left,
            px(0.).scale(scale),
            "the chip bottom stays square (no curve into the content)"
        );
        assert_eq!(
            radii.bottom_right,
            px(0.).scale(scale),
            "the chip bottom stays square (no curve into the content)"
        );
    }

    /// SH-05 / #326: the title/tab strip is transparent over the
    /// aurora. Iced used a transparent palette with the aurora stacked
    /// under the 32px title bar; the kit TitleBar painted an opaque
    /// title-bar gradient and a 1px bottom border, flattening the top
    /// 34px. The bar clears both chrome fills the way the editor dock
    /// skin clears its frames, so no bar-wide opaque fill covers the
    /// strip and the aurora backdrop shows behind the tabs.
    #[gpui_kit::test]
    fn title_strip_is_transparent_over_the_aurora(cx: &mut TestAppContext) {
        use gpui_kit::component::TITLE_BAR_HEIGHT;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        // Ready-state chrome: the strip is hidden while setup is
        // mandatory (ON-02).
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        cx.update(|window, cx| window.render_frame(cx));

        let content = cx
            .debug_bounds(super::title_bar::TITLE_BAR_CONTENT_SELECTOR)
            .expect("custom title bar content is drawn");
        let fills = cx.update(|window, _cx| {
            let scale = window.scale_factor();
            let bar_height = TITLE_BAR_HEIGHT.scale(scale);
            let content_width = content.size.width.scale(scale);
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| !quad.background.is_transparent())
                .filter(|quad| quad.bounds.size.height == bar_height)
                .filter(|quad| quad.bounds.size.width >= content_width)
                .map(|quad| (quad.bounds, quad.background))
                .collect::<Vec<_>>()
        });
        assert!(
            fills.is_empty(),
            "the title strip paints no opaque chrome over the aurora; painted {fills:?}"
        );
    }

    /// SH-03 / #440: the tab-bar overflow menu names document tabs
    /// with their titles. The menu lists the shell's snapshots; the
    /// kit label-based menu used to read an unset `Tab.label` and
    /// render "Unnamed" for every document entry.
    #[gpui_kit::test]
    fn document_tab_overflow_menu_uses_the_document_title(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        // Ready-state chrome: the strip is hidden while setup is
        // mandatory (ON-02).
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(cx, &shell_focus);
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .document_tab_snapshots(cx)
                .first()
                .map(|tab| tab.title().to_string())),
            Some("Untitled project".to_owned()),
            "an untitled document tab carries the legacy placeholder title"
        );

        // The overflow drop-down is the label-less, tooltip-less
        // Button inside the tab row: the New tab button beside it
        // exposes its "New tab" tooltip as an accessibility
        // description, and the tab entries carry their titles.
        let tab_bar = cx
            .debug_bounds(super::tab_bar::TAB_BAR_SELECTOR)
            .expect("tab bar row is drawn");
        let more = cx.update(|window, _cx| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|node| node.role() == Some(gpui_kit::Role::Button))
                .filter(|node| node.label().is_none() && node.description().is_none())
                .map(|node| node.bounds().center())
                .filter(|center| tab_bar.contains(center))
                .min_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)))
                .expect("the overflow menu button is registered")
        });
        cx.simulate_click(more, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        // Each overflow entry is named from the document title;
        // before the fix the kit read an unset Tab.label, so an
        // untitled document read "Unnamed" here.
        let labels: Vec<String> = cx.update(|window, _cx| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|node| node.role() == Some(gpui_kit::Role::MenuItem))
                .filter_map(|node| node.label().map(str::to_owned))
                .collect()
        });
        assert!(
            labels.iter().any(|label| label == "Untitled project"),
            "the overflow entry names the document tab by its title, got {labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label == "Unnamed"),
            "no overflow entry falls back to the kit placeholder, got {labels:?}"
        );
    }

    /// ON-02 / #348 and SH-09 / #330: while setup is mandatory the
    /// gate hosts the wizard without the title-bar tab strip or its
    /// Settings gear, matching the legacy frame call that passed no
    /// title content (`src/app/view.rs:16-20`). Only the title bar
    /// itself stays, and completing setup brings the full chrome back.
    #[gpui_kit::test]
    fn onboarding_gate_hides_tab_strip_and_settings_gear(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(false, cx)
        });
        vcx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Onboarding,
            "the incomplete gate must host the wizard"
        );
        assert!(
            vcx.debug_bounds(crate::features::onboarding::NEXT_SELECTOR).is_some(),
            "the wizard is drawn"
        );
        assert!(
            vcx.debug_bounds(super::title_bar::TITLE_BAR_CONTENT_SELECTOR).is_some(),
            "the title bar stays visible while setup is mandatory"
        );
        assert!(
            vcx.debug_bounds(super::title_bar::SETTINGS_BUTTON_SELECTOR).is_none(),
            "the Settings gear is part of the strip row and hides with it while setup is mandatory"
        );
        assert!(
            vcx.debug_bounds(super::tab_bar::TAB_BAR_SELECTOR).is_none(),
            "the tab strip is hidden while setup is mandatory"
        );

        // Finish-style completion flips the gate: the same chrome
        // brings the ready-state strip back.
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx)
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Home
        );
        assert!(
            vcx.debug_bounds(super::tab_bar::TAB_BAR_SELECTOR).is_some(),
            "the tab strip returns once setup is complete"
        );
        assert!(
            vcx.debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR).is_some(),
            "the Home entry is part of the restored strip"
        );
        assert!(
            vcx.debug_bounds(super::title_bar::SETTINGS_BUTTON_SELECTOR).is_some(),
            "the Settings control still renders with the strip"
        );
    }

    /// Bounds lookup for a formatted document tab selector:
    /// debug_bounds takes a static str while tab selectors are
    /// formatted from stable ids, so the (test-only, handful of)
    /// formatted strings are leaked for the lookup.
    fn selector_bounds(
        cx: &mut gpui_kit::VisualTestContext,
        selector: String,
    ) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
        cx.debug_bounds(Box::leak(selector.into_boxed_str()))
    }

    /// Create one document tab through the NewTab action (the
    /// Ctrl+T path), rendering afterwards so its editor mounts.
    /// Open the shell in a real kit window (Root present) for
    /// dialog-opening flows (P4-04): add_window_view windows
    /// have no Root layer, so open_dialog panics there
    /// (gpui-component root.rs). Returns the visual context
    /// plus the shell entity (settings-dialog test precedent).
    fn open_shell_window(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::VisualTestContext, gpui_kit::Entity<AppShell>) {
        use gpui_kit::AppContext as _;
        use gpui_kit::{VisualTestContext, WindowOptions};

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

        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| AppShell::new(window, cx, startup()))
            })
        });
        cx.run_until_parked();
        let (handle, shell) = ready(opening).expect("shell window opens");
        (VisualTestContext::from_window(handle, cx), shell)
    }

    /// Draw a just-opened dialog's entrance to rest so its painted
    /// bounds and accessibility registration are stable (DL-02/DL-03).
    fn settle_dialog(vcx: &mut gpui_kit::VisualTestContext, cx: &mut TestAppContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }

    /// Labels of the dialogs registered in the last painted frame;
    /// the dialog builder stores its plain-text title there
    /// (gpui-component dialog.rs accessible_title).
    fn dialog_labels(vcx: &mut gpui_kit::VisualTestContext) -> Vec<String> {
        vcx.update(|window, _cx| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter(|node| node.role() == Some(gpui_kit::Role::Dialog))
                .filter_map(|node| node.label().map(str::to_owned))
                .collect()
        })
    }

    fn create_document_tab(
        cx: &mut gpui_kit::VisualTestContext,
        shell_focus: &gpui_kit::FocusHandle,
    ) {
        cx.update(|window, cx| {
            shell_focus.dispatch_action(&super::commands::NewTab, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    /// Mark a tab model dirty through the one wrapper path that
    /// flips the dirty flag on a model event (set_series).
    fn mark_document_dirty(
        model: &gpui_kit::Entity<crate::features::project::model::ProjectModel>,
        cx: &mut gpui_kit::VisualTestContext,
    ) {
        model.update(cx, |model, cx| {
            let _ = model.set_series(Some("Dirty Series".to_owned()), cx);
        });
        cx.run_until_parked();
    }

    /// Topmost non-transparent fill painted exactly over 'bounds'.
    /// Kit buttons paint their variant background on the root quad,
    /// and painted quads stay unclipped in scaled pixels, so a
    /// dialog choice's fill can be asserted without rasterizing
    /// the frame. The dialog scrim spans the window and never
    /// matches an individual button's bounds.
    fn painted_button_fill(
        cx: &mut gpui_kit::VisualTestContext,
        bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    ) -> gpui_kit::Background {
        cx.update(|window, _cx| {
            let scaled = bounds.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .map(|quad| quad.background)
                .unwrap_or_else(|| panic!("a button fill is painted at {bounds:?}"))
        })
    }

    /// Document tab close actions (P4-03, #122): the tab-bar
    /// close button, context menu, and keyboard actions land on
    /// the shell close methods - clean tabs remove immediately
    /// with selection falling to the tab that took their place,
    /// Close Others keeps only its tab, and any dirty target
    /// blocks the whole operation into close_pending (P4-04
    /// #123) instead of dropping unsaved work.
    #[gpui_kit::test]
    fn document_tab_close_actions_dispatch_shell_methods(cx: &mut TestAppContext) {
        use std::path::PathBuf;

        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        for _ in 0..3 {
            create_document_tab(cx, &shell_focus);
        }
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell
                .document_tab_snapshots(cx)
                .iter()
                .map(|tab| tab.id())
                .collect::<Vec<_>>()),
            vec![DocumentTabId(1), DocumentTabId(2), DocumentTabId(3)]
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(2)
        );

        // Clean close of the middle tab: it removes, and the
        // active tab (id 3) keeps selection at its shifted index.
        shell.update(cx, |shell, cx| shell.close_document_tab(DocumentTabId(2), cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            2
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(1)
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_id(1)),
            Some(DocumentTabId(3)),
            "active selection followed its tab to the shifted index"
        );

        // Close Others keeps only the named tab and activates it.
        shell.update(cx, |shell, cx| {
            shell.close_other_document_tabs(DocumentTabId(1), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            Some(0)
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_id(0)),
            Some(DocumentTabId(1))
        );

        // Two more documents (ids 4 and 5); id 4 goes dirty.
        for _ in 0..2 {
            create_document_tab(cx, &shell_focus);
        }
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            3
        );
        let dirty_model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(1))
            .expect("second tab model exists");
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_id(1)),
            Some(DocumentTabId(4))
        );
        mark_document_dirty(&dirty_model, cx);

        // Close All with a dirty tab blocks entirely: nothing
        // closes and the first dirty tab is the pending close.
        shell.update(cx, |shell, cx| shell.close_all_document_tabs(cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            3,
            "dirty tab blocks Close All"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            Some(DocumentTabId(4))
        );

        // A direct dirty close blocks the same way.
        shell.update(cx, |shell, cx| shell.close_document_tab(DocumentTabId(4), cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            3,
            "dirty tab blocks its own close"
        );

        // Close Others against a dirty other blocks too, naming
        // that dirty tab.
        shell.update(cx, |shell, cx| {
            shell.close_other_document_tabs(DocumentTabId(5), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            3,
            "dirty other blocks Close Others"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            Some(DocumentTabId(4))
        );

        // Saving the dirty tab (the model path the P4-04 dialog
        // will drive) unblocks Close All: every tab removes,
        // Home hosts, and no pending close remains.
        dirty_model.update(cx, |model, cx| {
            model.mark_saved(PathBuf::from("saved.mmtl"), cx);
        });
        cx.run_until_parked();
        shell.update(cx, |shell, cx| shell.close_all_document_tabs(cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_document_ix()),
            None
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Home
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None
        );
    }

    /// Overflow with many tabs (P4-03 acceptance): at the
    /// default width every created tab is drawn under its
    /// stable id; at a narrow width the chip strip keeps the
    /// fixed chip widths scrollable (the overflow menu and
    /// truncation configured in tab_bar.rs) instead of clipping
    /// tabs at the window edge, and the Home entry stays inside
    /// the window.
    #[gpui_kit::test]
    fn many_document_tabs_render_and_cap_at_narrow_width(cx: &mut TestAppContext) {
        use gpui_kit::{px, size};

        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        // The strip under test is ready-state chrome (ON-02 hides it
        // while setup is mandatory); pin the gate so the shared store
        // cannot decide the assertion.
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        for _ in 0..6 {
            create_document_tab(cx, &shell_focus);
        }
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            6
        );
        for raw in 1..=6u64 {
            assert!(
                selector_bounds(cx, super::tab_bar::document_tab_selector(DocumentTabId(raw)))
                    .is_some(),
                "document tab {raw} is drawn at default width"
            );
        }

        cx.simulate_resize(size(px(220.), px(600.)));
        cx.update(|window, cx| window.render_frame(cx));
        let home = cx
            .debug_bounds(super::tab_bar::HOME_ENTRY_SELECTOR)
            .expect("Home entry is drawn at narrow width");
        assert!(
            f32::from(home.origin.x) + f32::from(home.size.width) <= 220.0,
            "Home entry fits a narrow window with many tabs"
        );
        let first =
            selector_bounds(cx, super::tab_bar::document_tab_selector(DocumentTabId(1)))
            .expect("first document tab is drawn at narrow width");
        assert_eq!(
            first.size.width,
            super::tab_bar::TAB_CHIP_WIDTH,
            "document chip keeps the fixed legacy width at narrow width"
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
        // Ready-state chrome: the Settings gear lives at the end of the
        // tab strip and is hidden with it while setup is mandatory
        // (ON-02/SH-09), so pin the gate complete before rendering the
        // bar this test clicks.
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });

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

    /// #308 acceptance: opening a project is the Settings
    /// dialog's production close path. The dialog closes before
    /// the document tab opens, so a request that arrives while
    /// Settings is up (Home picker, Ctrl+O, drag-drop, or a
    /// forwarded CLI launch) never leaves the modal stacked over
    /// the project it hides, and the close still restores focus
    /// to the title-bar Settings button.
    #[gpui_kit::test]
    fn opening_a_project_closes_settings_and_restores_focus(cx: &mut TestAppContext) {
        use gpui_kit::Focusable as _;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        // Ready-state chrome: the Settings gear is hidden with the
        // onboarding strip (ON-02/SH-09), and the close path restores
        // focus to that button, so pin the completed gate.
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let settings_view = shell.read_with(&vcx, |shell, _cx| shell.settings_view.clone());
        let settings_focus = shell.read_with(&vcx, |shell, _cx| shell.settings_focus.clone());

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-settings-close-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let picked = dir.join("picked.mmtl");
        std::fs::write(&picked, b"x").expect("temp project file");

        // The first open builds the tab editor with Settings
        // closed, so the new close path is a no-op here.
        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_document_path(window, picked.clone(), cx);
            });
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.document_tab_count()),
            1,
            "the project opens as one document tab"
        );

        // Re-open the same project with Settings up: the dedup
        // path builds no editor, so the production close and its
        // focus restore stay observable after the render.
        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "Settings is open before the project request"
        );

        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_document_path(window, picked.clone(), cx);
            });
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(
            !settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "opening a project closes the Settings dialog"
        );
        vcx.update(|window, _cx| {
            assert!(
                settings_focus.is_focused(window),
                "the production close keeps restoring focus to the Settings button"
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #262: opening Settings hands the Advanced tab's
    /// translation transfer card the active document project,
    /// so its export/import actions always act on the project
    /// the editor is showing (Home/Onboarding pass None).
    #[gpui_kit::test]
    fn settings_open_wires_the_active_project_into_the_advanced_tab(
        cx: &mut TestAppContext,
    ) {
        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("document tab model exists");

        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        });
        cx.run_until_parked();
        let settings_view = shell.read_with(cx, |shell, _cx| shell.settings_view.clone());
        assert!(
            settings_view.read_with(cx, |view, _cx| view.is_open()),
            "settings dialog opens through Root"
        );
        let advanced = settings_view
            .read_with(cx, |view, _cx| view.advanced_tab().clone());
        assert_eq!(
            advanced.read_with(cx, |tab, _cx| tab
                .project()
                .map(|project| project.entity_id())),
            Some(model.entity_id()),
            "the transfer card receives the active document model"
        );
    }

    /// Acceptance (RES-03, #448): an editor command that names the
    /// Translation tab opens the retained dialog there, so the
    /// not-connected translate bar's gear jumps straight to the
    /// connection controls instead of dead-ending.
    #[gpui_kit::test]
    fn translation_settings_request_opens_settings_on_that_tab(cx: &mut TestAppContext) {
        use crate::features::settings_ui::navigation::SettingsTab;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(&vcx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let editor = shell.read_with(&vcx, |shell, _cx| shell.active_project_editor().clone());
        let settings_view = shell.read_with(&vcx, |shell, _cx| shell.settings_view.clone());
        // Move away from Translation first so the jump is observable.
        settings_view.update(&mut vcx, |view, cx| {
            view.select_tab(SettingsTab::General, cx);
        });
        assert!(!settings_view.read_with(&vcx, |view, _cx| view.is_open()));

        editor.update(&mut vcx, |editor, cx| {
            editor.open_settings_on(Some(SettingsTab::Translation), cx);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(
            settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "the gear request opens the shell-owned Settings dialog"
        );
        assert_eq!(
            settings_view.read_with(&vcx, |view, _cx| view.active_tab()),
            SettingsTab::Translation,
            "the dialog lands on the Translation tab"
        );
    }

    /// Acceptance (RES-04, #449): the translate bar's model
    /// dropdown footer reports the manage-models intent; the
    /// shell raises the retained Settings dialog below the
    /// retained Manage Models dialog instead of dropping the
    /// footer action.
    #[gpui_kit::test]
    fn manage_models_request_opens_settings_and_the_nested_dialog(
        cx: &mut TestAppContext,
    ) {
        use crate::features::project::panels::results::ResultsPanelEvent;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(&vcx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let editor = shell.read_with(&vcx, |shell, _cx| shell.active_project_editor().clone());
        let settings_view = shell.read_with(&vcx, |shell, _cx| shell.settings_view.clone());
        let manage_models =
            settings_view.read_with(&vcx, |view, _cx| view.manage_models().clone());
        assert!(!settings_view.read_with(&vcx, |view, _cx| view.is_open()));

        let results = editor.read_with(&vcx, |editor, _cx| editor.results_panel().clone());
        results.update(&mut vcx, |_panel, cx| {
            cx.emit(ResultsPanelEvent::ManageModelsRequested);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(
            settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "the footer request raises Settings below the nested dialog"
        );
        assert!(
            manage_models.read_with(&vcx, |dialog, _cx| dialog.is_open()),
            "the footer request opens Manage Models"
        );
    }

    /// DL-06 (#431): the update popup follows the Iced
    /// `update_popup::should_show` precedence over modals. Settings
    /// (including Manage Models nested above it) and the New Project
    /// dialog suppress it; the pending request surfaces again once
    /// the modal closes instead of stacking over it or being lost.
    #[gpui_kit::test]
    fn update_popup_waits_for_settings_and_new_project(cx: &mut TestAppContext) {
        use gpui_kit::{Modifiers, MouseButton};

        use crate::platform::updater::UpdateDescriptor;

        fn seed_update(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) {
            shell.update(cx, |shell, cx| {
                shell.update_flow.update(cx, |flow, _cx| {
                    flow.seed_available_for_test(UpdateDescriptor {
                        version: "9.9.9".to_string(),
                        notes: None,
                    });
                });
            });
            cx.run_until_parked();
        }

        fn update_popup_drawn(vcx: &mut gpui_kit::VisualTestContext) -> bool {
            dialog_labels(vcx)
                .iter()
                .any(|label| label == "Update available")
        }

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        shell.update(cx, |shell, cx| shell.set_onboarding_completed_override(true, cx));
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Home
        );
        let settings_view = shell.read_with(cx, |shell, _cx| shell.settings_view.clone());
        let manage_models =
            settings_view.read_with(cx, |view, _cx| view.manage_models().clone());

        // The check finds an update while Settings is up: the popup
        // stays hidden instead of stacking over the modal.
        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        });
        settle_dialog(&mut vcx, cx);
        assert!(settings_view.read_with(cx, |view, _cx| view.is_open()));
        seed_update(&shell, cx);
        settle_dialog(&mut vcx, cx);
        assert!(
            !update_popup_drawn(&mut vcx),
            "no update popup over Settings: {:?}",
            dialog_labels(&mut vcx)
        );

        // Manage Models nests above Settings (#117); the popup stays
        // below both.
        vcx.update(|window, cx| {
            settings_view.update(cx, |view, cx| {
                view.open_manage_models(window, cx);
            });
        });
        settle_dialog(&mut vcx, cx);
        assert!(manage_models.read_with(cx, |dialog, _cx| dialog.is_open()));
        assert!(
            !update_popup_drawn(&mut vcx),
            "no update popup over Manage Models"
        );

        // Closing the modal stack releases the pending request.
        vcx.update(|window, cx| {
            manage_models.update(cx, |dialog, cx| dialog.close(window, cx));
            settings_view.update(cx, |view, cx| view.close(window, cx));
        });
        settle_dialog(&mut vcx, cx);
        assert!(
            update_popup_drawn(&mut vcx),
            "the deferred popup opens once the modal stack clears: {:?}",
            dialog_labels(&mut vcx)
        );

        // Later dismisses it; New Project then blocks the next find.
        shell.update(cx, |shell, cx| {
            shell.update_flow.update(cx, |flow, cx| flow.dismiss_popup(cx));
        });
        settle_dialog(&mut vcx, cx);
        assert!(!update_popup_drawn(&mut vcx));

        let new_project = vcx
            .debug_bounds(crate::features::home::sidebar::NEW_PROJECT_BUTTON_ID)
            .expect("New Project button is drawn on Home");
        vcx.simulate_mouse_down(new_project.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(new_project.center(), MouseButton::Left, Modifiers::default());
        settle_dialog(&mut vcx, cx);
        let new_project_dialog =
            shell.read_with(cx, |shell, _cx| shell.new_project_dialog.clone());
        assert!(
            new_project_dialog.read_with(cx, |dialog, _cx| dialog.is_open()),
            "the New Project dialog opens from the Home sidebar"
        );

        seed_update(&shell, cx);
        settle_dialog(&mut vcx, cx);
        assert!(
            !update_popup_drawn(&mut vcx),
            "no update popup over New Project: {:?}",
            dialog_labels(&mut vcx)
        );

        // Cancel restores the deferred popup.
        vcx.update(|window, cx| {
            new_project_dialog.update(cx, |dialog, cx| dialog.cancel(window, cx));
        });
        settle_dialog(&mut vcx, cx);
        assert!(
            update_popup_drawn(&mut vcx),
            "the deferred popup opens after New Project closes: {:?}",
            dialog_labels(&mut vcx)
        );
    }

    /// DL-06 (#431): a loading project suppresses the popup the same
    /// way Iced gated on the active tab's `loading` flag; the opening
    /// splash, not the update card, owns the frame.
    #[gpui_kit::test]
    fn update_popup_waits_for_a_loading_project(cx: &mut TestAppContext) {
        use crate::platform::updater::UpdateDescriptor;

        use super::loading_splash::SPLASH_CARD_SELECTOR;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        shell.update(cx, |shell, cx| shell.set_onboarding_completed_override(true, cx));
        vcx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-dl06-loading-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("pending.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");

        // Stage the open without pumping the loader: this is the
        // frame a slow load leaves on screen.
        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_document_path(window, file.clone(), cx);
            });
        });
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("open adds a tab");
        assert!(model.read_with(cx, |model, _cx| model.is_loading()));

        shell.update(cx, |shell, cx| {
            shell.update_flow.update(cx, |flow, _cx| {
                flow.seed_available_for_test(UpdateDescriptor {
                    version: "9.9.9".to_string(),
                    notes: None,
                });
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(SPLASH_CARD_SELECTOR).is_some(),
            "the loading splash owns the frame"
        );
        assert!(
            !dialog_labels(&mut vcx)
                .iter()
                .any(|label| label == "Update available"),
            "no update popup over the loading splash"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// DL-06 (#431): an in-flight export suppresses the popup (Iced
    /// gated `is_exporting` on `!is_loading`); the export card keeps
    /// the frame.
    #[gpui_kit::test]
    fn update_popup_waits_for_an_export(cx: &mut TestAppContext) {
        use crate::platform::updater::UpdateDescriptor;

        use super::export_progress::EXPORT_CARD_SELECTOR;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, _cx| window.activate_window());
        shell.update(&mut vcx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
            shell.set_active_view(ActiveView::Editor, cx);
        });

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-dl06-export-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let editor = shell.read_with(&vcx, |shell, _cx| shell.project_editor().clone());
        let model = editor.read_with(&vcx, |editor, cx| editor.model().clone());
        model.update(&mut vcx, |model, cx| {
            for name in ["missing-a.png", "missing-b.png"] {
                model.add_image(dir.join(name).display().to_string(), 10.0, 10.0, cx);
            }
        });
        vcx.update(|window, cx| window.render_frame(cx));

        let out = dir.join("out");
        editor.update(&mut vcx, |editor, cx| {
            editor
                .start_export(out.clone(), cx)
                .expect("manual export starts");
            // Hold the run so page failures cannot finalize it
            // before the assertion.
            editor.export_run().update(cx, |run, _cx| run.hold_for_test());
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(EXPORT_CARD_SELECTOR).is_some());

        shell.update(cx, |shell, cx| {
            shell.update_flow.update(cx, |flow, _cx| {
                flow.seed_available_for_test(UpdateDescriptor {
                    version: "9.9.9".to_string(),
                    notes: None,
                });
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(EXPORT_CARD_SELECTOR).is_some(),
            "the export card owns the frame"
        );
        assert!(
            !dialog_labels(&mut vcx)
                .iter()
                .any(|label| label == "Update available"),
            "no update popup over the export card"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Window close guard (P4-04, #123, plan section 3.3): a
    /// dirty window close blocks (simulate_close false) into a
    /// Window request naming the tab; Cancel clears it without
    /// touching the tab; a dirty per-tab close reuses the same
    /// machine and Close Without Saving removes the tab.
    #[gpui_kit::test]
    fn window_close_guard_blocks_dirty_cancel_and_discard(cx: &mut TestAppContext) {
        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-guard-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mmtl = dir.join("chapter.mmtl");
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        mark_document_dirty(&model, &mut vcx);
        assert!(model.read_with(cx, |m, _cx| m.is_dirty()));

        assert!(!vcx.simulate_close(), "dirty window close must block");
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            Some(DocumentTabId(1))
        );
        assert!(
            shell
                .read_with(cx, |shell, _cx| shell
                    .close_pending()
                    .is_some_and(|p| p.request.is_window())),
            "window close records a Window request"
        );

        shell.update(cx, |shell, cx| shell.cancel_close(cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "cancel keeps the dirty tab"
        );

        shell.update(cx, |shell, cx| shell.close_document_tab(DocumentTabId(1), cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "dirty per-tab close blocks into the same machine"
        );
        shell.update(cx, |shell, cx| shell.confirm_close_without_saving(cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0,
            "Close Without Saving removes the tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (#309): a Styling edit that never changed the
    /// selection leaves the model clean until commit, but the
    /// close guard still blocks the close - the tab is dirty
    /// through the editor's pending-edit seam, and the guard's
    /// commit keeps the edit instead of dropping it.
    #[gpui_kit::test]
    fn close_guard_blocks_on_uncommitted_styling_edits(cx: &mut TestAppContext) {
        use easyscanlate_model::{EntrySource, NewEntry, Quad};

        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);

        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let (image_id, entry_id) = model.update(cx, |model, cx| {
            let image_id = model.add_image("page.png", 900.0, 1200.0, cx);
            let ids = model
                .append_ocr_for_image(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "style me".to_string(),
                        score: 0.9,
                        quad: Quad {
                            points: [[10.0, 10.0], [110.0, 10.0], [110.0, 60.0], [10.0, 60.0]],
                        },
                    }],
                    cx,
                )
                .expect("entry appended");
            (image_id, ids[0])
        });
        let editor = shell.read_with(cx, |shell, _cx| shell.project_editor().clone());
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-style-guard-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        model.update(cx, |model, cx| {
            model.mark_saved(dir.join("chapter.mmtl"), cx);
        });

        editor.update(cx, |editor, cx| {
            editor.set_selected_entry(Some((image_id, entry_id)), cx);
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        let styling = editor.read_with(cx, |editor, _cx| editor.styling_panel().clone());
        styling.update(cx, |panel, cx| panel.set_font_size(48.0, cx));
        vcx.run_until_parked();

        assert!(
            !model.read_with(cx, |model, _cx| model.is_dirty()),
            "only the Styling working copy changed"
        );
        assert!(editor.read_with(cx, |editor, cx| editor.has_uncommitted_style_edits(cx)));

        assert!(
            !vcx.simulate_close(),
            "a pending style edit must block the window close"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            Some(DocumentTabId(1)),
            "the close guard records the tab as dirty"
        );
        assert!(
            model.read_with(cx, |model, _cx| model.is_dirty()),
            "the guard's commit moved the edit into the model"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Save All (P4-04): a dirty titled tab saves off-thread,
    /// dirty clears only on success, the file lands on disk,
    /// and the blocked per-tab close then executes.
    #[gpui_kit::test]
    fn save_all_saves_dirty_tab_then_executes_close(cx: &mut TestAppContext) {
        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(cx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-saveall-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mmtl = dir.join("chapter.mmtl");
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        mark_document_dirty(&model, cx);

        shell.update(cx, |shell, cx| shell.close_document_tab(DocumentTabId(1), cx));
        shell.update(cx, |shell, cx| shell.confirm_save_all(cx));
        cx.run_until_parked();

        assert!(mmtl.exists(), "Save All wrote the .mmtl");
        assert!(
            !model.read_with(cx, |m, _cx| m.is_dirty()),
            "successful save clears dirty"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0,
            "saved tab close executes"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Save All failure (P4-04): the tab stays open and dirty,
    /// the request stays pending in Failed phase with the error
    /// inline (dialog state), ready to retry or discard.
    #[gpui_kit::test]
    fn save_all_failure_keeps_tab_and_failed_phase(cx: &mut TestAppContext) {
        use super::close_guard::ClosePhase;
        use super::tab_bar::DocumentTabId;

        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(cx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-savefail-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Parent dir does not exist: the save must fail.
        let mmtl = dir.join("missing").join("chapter.mmtl");
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        mark_document_dirty(&model, cx);

        shell.update(cx, |shell, cx| shell.close_document_tab(DocumentTabId(1), cx));
        shell.update(cx, |shell, cx| shell.confirm_save_all(cx));
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "failed Save All keeps the tab"
        );
        assert!(
            model.read_with(cx, |m, _cx| m.is_dirty()),
            "failed save keeps dirty"
        );
        assert!(
            model
                .read_with(cx, |m, _cx| m.status().starts_with("Save failed:")),
            "failure reports on the model status"
        );
        assert!(
            shell.read_with(cx, |shell, _cx| shell
                .close_pending()
                .is_some_and(|p| matches!(p.phase, ClosePhase::Failed(_)))),
            "dialog stays open in Failed phase"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (P7-09, #260): a failed Save All keeps the
    /// close dialog in Failed phase inline *and* raises the
    /// platform error dialog (Copy details / Retry / OK) on the
    /// active window; OK returns to the still-open close dialog.
    #[gpui_kit::test]
    fn failed_save_all_opens_error_dialog(cx: &mut TestAppContext) {
        use super::close_guard::CLOSE_SAVE_ALL_SELECTOR;
        use crate::platform::errors::test_support::{click, render_dialog};
        use crate::platform::errors::{ERROR_MESSAGE_SELECTOR, ERROR_OK_SELECTOR};

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, _cx| window.activate_window());
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(&*vcx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(&*vcx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-saveall-dialog-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Parent dir does not exist: Save All must fail.
        let mmtl = dir.join("missing").join("chapter.mmtl");
        model.update(&mut vcx, |m, cx| m.mark_saved(mmtl, cx));
        mark_document_dirty(&model, &mut vcx);

        // The dirty window close guard opens the confirm dialog
        // eagerly (the callback holds the Window).
        assert!(!vcx.simulate_close(), "dirty window close blocks");
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(CLOSE_SAVE_ALL_SELECTOR).is_some(),
            "close dialog offers Save All"
        );

        click(&mut vcx, CLOSE_SAVE_ALL_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "failed Save All draws the error dialog body"
        );
        assert!(
            vcx.debug_bounds(CLOSE_SAVE_ALL_SELECTOR).is_some(),
            "the close dialog stays behind the error dialog"
        );

        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the Save All error dialog"
        );
        assert!(
            vcx.debug_bounds(CLOSE_SAVE_ALL_SELECTOR).is_some(),
            "OK returns to the still-open close dialog"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Window Save All success stages the window removal
    /// (ready_close) instead of executing inline - the
    /// render-top pass owns the Window. No frame is rendered
    /// here after staging (that would remove the test window).
    #[gpui_kit::test]
    fn window_save_all_stages_ready_close(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-winsave-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mmtl = dir.join("chapter.mmtl");
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        mark_document_dirty(&model, &mut vcx);

        assert!(!vcx.simulate_close(), "dirty window close blocks");
        assert!(
            shell.read_with(cx, |shell, _cx| shell.close_dialog_id.is_some()),
            "guard opened the confirm dialog"
        );
        shell.update(cx, |shell, cx| shell.confirm_save_all(cx));
        cx.run_until_parked();

        assert!(mmtl.exists(), "Save All wrote the .mmtl");
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None
        );
        // Staged for the render-top pass - or already executed
        // by a frame the parked executor drew after staging
        // (close_dialog_id was Some above; execution takes it).
        // Either way pending cleared + file saved (asserted
        // above) proves the clean Save All completion ran.
        let staged = shell.read_with(cx, |shell, _cx| {
            shell
                .ready_close
                .as_ref()
                .is_some_and(|r| r.is_window())
        });
        let executed = shell.read_with(cx, |shell, _cx| shell.close_dialog_id.is_none());
        assert!(
            staged || executed,
            "window removal staged (or executed by a parked render)"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "tabs survive until the window actually closes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Autosave prompt lifecycle (P4-04): a fresher backup
    /// found for a clean tab prompts; Load recovers dirty with
    /// the legacy status and keeps the files; a second prompt's
    /// Discard deletes the backup and notes the tab.
    #[gpui_kit::test]
    fn autosave_prompt_load_recovers_and_discard_clears(cx: &mut TestAppContext) {
        use gpui_kit::component::ActiveTheme as _;

        use super::tab_bar::DocumentTabId;
        use crate::features::project::autosave::{
            AutosaveFound, write_autosave_in_root,
        };

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-autoprompt-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mmtl = dir.join("chapter.mmtl");
        std::fs::write(&mmtl, b"fake").expect("mmtl fixture");
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        let project = model.read_with(cx, |m, _cx| m.project().clone());
        let root = dir.join("autosave-root");
        let backup_dir =
            write_autosave_in_root(&root, &project, &[], &mmtl, "0.1.0").expect("write backup");
        let found = AutosaveFound {
            dir: backup_dir.clone(),
            saved_at_display: "2024-01-01 00:00:00 UTC".to_string(),
        };

        shell.update(cx, |shell, cx| {
            shell.autosave_check_done(DocumentTabId(1), Some(found), cx);
        });
        cx.run_until_parked();
        assert!(
            shell.read_with(cx, |shell, _cx| shell.autosave_prompt().is_some()),
            "fresher backup prompts on the clean tab"
        );

        // DL-04: the prompt names the tab's project and keeps Iced's
        // found/consequence body (autosave.rs:73-81).
        let tab_title = shell.read_with(cx, |shell, cx| shell.document_tabs[0].title(cx));
        // DL-01/DL-02: settle the dialog entrance so the painted
        // bounds and fills are at rest before reading them.
        settle_dialog(&mut vcx, cx);
        assert_eq!(
            dialog_labels(&mut vcx),
            [format!("Load autosave for \"{tab_title}\"?")],
            "the question quotes the tab's project title"
        );
        let body = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_BODY_SELECTOR)
            .expect("autosave dialog body is drawn");
        let found_line = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_TIMESTAMP_SELECTOR)
            .expect("the found-timestamp line is drawn");
        let consequence = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_CONSEQUENCE_SELECTOR)
            .expect("the consequence line is drawn");
        assert!(
            body.top() <= found_line.top() && found_line.bottom() < consequence.top(),
            "the timestamp precedes the consequence line: body {body:?}, found {found_line:?}, consequence {consequence:?}"
        );
        let load = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_LOAD_SELECTOR)
            .expect("Load autosave button is drawn");
        let later = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_LATER_SELECTOR)
            .expect("Later button is drawn");
        assert!(
            body.right() - load.right() <= gpui_kit::px(1.),
            "Load autosave ends on the trailing edge: body {body:?}, button {load:?}"
        );
        assert!(
            later.left() - body.left() > body.right() - load.right(),
            "the footer group sits at the trailing edge: body {body:?}, Later {later:?}"
        );

        // DL-02: Discard keeps Iced's danger fill; Later stays
        // neutral.
        let discard = vcx
            .debug_bounds(super::close_guard::AUTOSAVE_DISCARD_SELECTOR)
            .expect("Discard button is drawn");
        let danger_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button_danger.into());
        assert_eq!(
            painted_button_fill(&mut vcx, discard),
            danger_fill,
            "Discard paints the kit danger fill"
        );
        assert_ne!(
            painted_button_fill(&mut vcx, later),
            danger_fill,
            "Later stays a neutral outline"
        );

        shell.update(cx, |shell, cx| shell.load_autosave(cx));
        cx.run_until_parked();
        assert!(
            shell.read_with(cx, |shell, _cx| shell.autosave_prompt().is_none()),
            "load dismisses the prompt"
        );
        assert!(
            model.read_with(cx, |m, _cx| m.is_dirty()),
            "recovered work is unsaved (dirty)"
        );
        assert!(
            model
                .read_with(cx, |m, _cx| m.status().starts_with("Loaded autosave from")),
            "legacy recovery status"
        );
        assert!(
            backup_dir.exists(),
            "load keeps the backup until the next manual save"
        );

        // Clean again (as if saved) and prompt once more: Discard.
        model.update(cx, |m, cx| m.mark_saved(mmtl.clone(), cx));
        let found = AutosaveFound {
            dir: backup_dir.clone(),
            saved_at_display: "2024-01-01 00:00:00 UTC".to_string(),
        };
        shell.update(cx, |shell, cx| {
            shell.autosave_check_done(DocumentTabId(1), Some(found), cx);
        });
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _cx| shell.autosave_prompt().is_some()));
        shell.update(cx, |shell, cx| shell.discard_autosave(cx));
        cx.run_until_parked();
        assert!(
            shell.read_with(cx, |shell, _cx| shell.autosave_prompt().is_none()),
            "discard dismisses the prompt"
        );
        assert!(!backup_dir.exists(), "discard deletes the backup");
        assert!(
            model
                .read_with(cx, |m, _cx| m.status().as_str() == "Autosave discarded."),
            "discard notes the tab status"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #254: autosave recovery restores the in-session inpaint
    /// pixels into the PageCache, not just the patch metadata.
    #[gpui_kit::test]
    fn autosave_recovery_restores_inpaint_layer_pixels(cx: &mut TestAppContext) {
        use easyscanlate_mmtl::InpaintImageData;

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        vcx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tab(&mut vcx, &shell_focus);

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-autosave-inpaint-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let page = dir.join("page.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]))
            .save(&page)
            .expect("page fixture");

        let (model, editor, tab_id) = shell.read_with(cx, |shell, _cx| {
            let tab = &shell.document_tabs[0];
            (tab.model.clone(), tab.editor.clone(), tab.id)
        });
        let bounds = [0.0, 0.0, 2.0, 1.0];
        let image_id = model.update(cx, |m, cx| {
            let image_id = m.add_image(page.to_string_lossy().into_owned(), 2.0, 2.0, cx);
            let _ = m.add_inpaint_patch_with_bounds_and_quad(image_id, bounds, None, cx);
            image_id
        });
        cx.run_until_parked();
        let cache = editor.read_with(cx, |editor, cx| editor.page_cache(cx));
        assert!(
            cache.read_with(cx, |cache, _cx| cache
                .get(image_id)
                .is_none_or(|entry| entry.inpaint_layers().is_empty())),
            "the cache starts without inpaint layers"
        );

        let source = vec![200u8, 30, 90, 255, 10, 20, 30, 255];
        let project = model.read_with(cx, |m, _cx| m.project().clone());
        let recovered = vec![InpaintImageData {
            image_id,
            bounds,
            width: 2,
            height: 1,
            rgba: source.clone(),
        }];
        shell.update(cx, |shell, cx| {
            shell.finish_autosave_load(tab_id, Ok((project, recovered)), cx);
        });
        cx.run_until_parked();

        let layers = cache
            .read_with(cx, |cache, _cx| {
                cache.get(image_id).map(|entry| entry.inpaint_layers().to_vec())
            })
            .expect("page entry survives recovery");
        assert_eq!(layers.len(), 1, "recovered pixels land in the cache");
        assert_eq!(layers[0].bounds(), bounds);
        assert_eq!(layers[0].width(), 2);
        assert_eq!(layers[0].height(), 1);
        assert_eq!(layers[0].to_rgba().expect("layer rgba"), source);
        assert!(
            model.read_with(cx, |m, _cx| m.is_dirty()),
            "recovered work stays unsaved"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Close dialog from a real window (P4-04): a dirty window
    /// close opens the Root dialog with all three choices
    /// drawn; Cancel clears the pending close and the tab (and
    /// window) survive. Real open_window like the settings
    /// dialog test - add_window_view has no Root layer.
    #[gpui_kit::test]
    fn close_dialog_opens_on_dirty_window_close_and_cancel_keeps_tab(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, WindowOptions};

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

        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.new_document_tab(window, cx);
            });
        });
        cx.run_until_parked();
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        model.update(cx, |m, cx| {
            m.mark_saved(std::path::PathBuf::from("chapter.mmtl"), cx);
            let _ = m.set_series(Some("Dirty Series".to_string()), cx);
        });
        cx.run_until_parked();

        assert!(
            !vcx.simulate_close(),
            "dirty window close must block"
        );
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        // DL-02: settle the dialog entrance so the painted bounds and
        // fills are at rest before reading them.
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let body = vcx
            .debug_bounds(super::close_guard::CLOSE_BODY_SELECTOR)
            .expect("close dialog body is drawn");
        let save_all = vcx
            .debug_bounds(super::close_guard::CLOSE_SAVE_ALL_SELECTOR)
            .expect("Save All button is drawn");
        let discard = vcx
            .debug_bounds(super::close_guard::CLOSE_WITHOUT_SELECTOR)
            .expect("Close Without Saving button is drawn");
        let cancel = vcx
            .debug_bounds(super::close_guard::CLOSE_CANCEL_SELECTOR)
            .expect("Cancel button is drawn");
        // DL-01: the choices end on the body's trailing edge
        // (DialogFooter), not at its leading edge.
        assert!(
            body.right() - save_all.right() <= gpui_kit::px(1.),
            "Save All ends on the trailing edge: body {body:?}, button {save_all:?}"
        );
        assert!(
            cancel.left() - body.left() > body.right() - save_all.right(),
            "the footer group sits at the trailing edge: body {body:?}, Cancel {cancel:?}"
        );
        // DL-02: Close Without Saving keeps Iced's danger fill;
        // Cancel stays neutral.
        let danger_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button_danger.into());
        assert_eq!(
            painted_button_fill(&mut vcx, discard),
            danger_fill,
            "Close Without Saving paints the kit danger fill"
        );
        assert_ne!(
            painted_button_fill(&mut vcx, cancel),
            danger_fill,
            "Cancel stays a neutral outline"
        );
        vcx.simulate_mouse_down(cancel.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(cancel.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None,
            "Cancel clears the pending close"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "cancel keeps the dirty tab (and the window)"
        );
    }

    /// DL-08 (#433): Iced's dirty-close overlay routes a press on the
    /// dim layer to TabCloseCancel (confirm_close.rs:143-161); the port
    /// disabled the backdrop, leaving only Escape and Cancel. A press
    /// below the card must clear the pending close and keep the tab.
    #[gpui_kit::test]
    fn close_dialog_backdrop_press_cancels_the_pending_close(cx: &mut TestAppContext) {
        use std::path::PathBuf;

        use gpui_kit::{Modifiers, MouseButton};

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        create_document_tab(&mut vcx, &shell_focus);
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        model.update(cx, |model, cx| {
            model.mark_saved(PathBuf::from("chapter.mmtl"), cx);
            let _ = model.set_series(Some("Dirty Series".to_owned()), cx);
        });
        cx.run_until_parked();

        assert!(!vcx.simulate_close(), "dirty window close must block");
        settle_dialog(&mut vcx, cx);
        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the confirm card is drawn");
        assert!(
            shell.read_with(cx, |shell, _cx| shell.close_pending().is_some()),
            "the confirm dialog is up before the press"
        );

        // The dim layer below the card (above it is the non-cancelling
        // title strip, like Iced's title_dim).
        let below = gpui_kit::point(surface.center().x, surface.bottom() + gpui_kit::px(40.));
        vcx.simulate_mouse_down(below, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(below, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        settle_dialog(&mut vcx, cx);

        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.pending_close_tab()),
            None,
            "a backdrop press cancels like Iced's TabCloseCancel"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "cancel keeps the dirty tab (and the window)"
        );
    }

    /// DL-03 (#428): the dirty-close dialog keeps Iced's copy
    /// (confirm_close.rs:74-79) - the question quotes a single tab
    /// name, a batch counts the blocking tabs and lists one quoted
    /// row per tab, and the consequence line follows both. The
    /// dialog's accessibility label pins the question text; the
    /// painted body pins the listing and the consequence line.
    #[gpui_kit::test]
    fn close_dialog_quotes_the_tab_and_lists_every_blocking_tab(cx: &mut TestAppContext) {
        use std::path::PathBuf;

        use gpui_kit::{Modifiers, MouseButton};

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        create_document_tab(&mut vcx, &shell_focus);
        let first_model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("first tab model exists");
        first_model.update(cx, |model, cx| {
            model.mark_saved(PathBuf::from("chapter.mmtl"), cx);
            let _ = model.set_series(Some("Dirty Series".to_owned()), cx);
        });
        cx.run_until_parked();
        let first_title = shell.read_with(cx, |shell, cx| shell.document_tabs[0].title(cx));

        assert!(!vcx.simulate_close(), "dirty window close must block");
        settle_dialog(&mut vcx, cx);

        assert_eq!(
            dialog_labels(&mut vcx),
            [format!("Save changes to \"{first_title}\"?")],
            "one tab is named in quotes in the question"
        );
        let body = vcx
            .debug_bounds(super::close_guard::CLOSE_BODY_SELECTOR)
            .expect("close dialog body is drawn");
        let consequence = vcx
            .debug_bounds(super::close_guard::CLOSE_CONSEQUENCE_SELECTOR)
            .expect("the consequence line is drawn");
        assert!(
            consequence.top() >= body.top() && consequence.bottom() <= body.bottom(),
            "the consequence line lives in the body: body {body:?}, line {consequence:?}"
        );
        assert_eq!(
            selector_bounds(&mut vcx, super::close_guard::close_tab_row_selector(0)),
            None,
            "a single target needs no per-tab row"
        );

        let cancel = vcx
            .debug_bounds(super::close_guard::CLOSE_CANCEL_SELECTOR)
            .expect("Cancel is drawn");
        vcx.simulate_mouse_down(cancel.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(cancel.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        settle_dialog(&mut vcx, cx);

        // A second dirty tab: the batch counts the targets and lists
        // one quoted row per tab instead of joining names in a sentence.
        create_document_tab(&mut vcx, &shell_focus);
        let second_model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(1))
            .expect("second tab model exists");
        second_model.update(cx, |model, cx| {
            model.mark_saved(PathBuf::from("chapter-2.mmtl"), cx);
            let _ = model.set_series(Some("Dirty Series".to_owned()), cx);
        });
        cx.run_until_parked();
        assert!(
            first_model.read_with(cx, |model, _cx| model.is_dirty())
                && second_model.read_with(cx, |model, _cx| model.is_dirty()),
            "both tabs are dirty"
        );

        vcx.update(|window, cx| {
            shell_focus.dispatch_action(&super::commands::CloseAllTabs, window, cx);
        });
        cx.run_until_parked();
        settle_dialog(&mut vcx, cx);

        assert_eq!(
            dialog_labels(&mut vcx),
            [String::from("Save changes to 2 tabs?")],
            "a batch counts the blocking tabs"
        );
        let first_row = selector_bounds(&mut vcx, super::close_guard::close_tab_row_selector(0))
            .expect("first per-tab row is drawn");
        let second_row = selector_bounds(&mut vcx, super::close_guard::close_tab_row_selector(1))
            .expect("second per-tab row is drawn");
        assert!(
            second_row.top() > first_row.top(),
            "per-tab rows stack: {first_row:?}, {second_row:?}"
        );
        assert_eq!(
            selector_bounds(&mut vcx, super::close_guard::close_tab_row_selector(2)),
            None,
            "one row per blocking tab"
        );
        let consequence = vcx
            .debug_bounds(super::close_guard::CLOSE_CONSEQUENCE_SELECTOR)
            .expect("the consequence line follows the listing");
        assert!(
            consequence.top() > second_row.top(),
            "the consequence line sits under the listing: row {second_row:?}, line {consequence:?}"
        );
    }

    /// App-level Explorer drop (P7-02, #157): a dropped .mmtl
    /// opens through the pending-open funnel (a second drop of
    /// the same path dedup-activates instead of a new tab), an
    /// image-only drop opens nothing, and the hover flag
    /// toggles and clears on drop.
    #[gpui_kit::test]
    fn app_drop_opens_mmtl_and_ignores_images(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-drop-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("dropped.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");

        // Hover on, then an image-only drop clears it and opens
        // nothing (images belong to the dialog intake, #107).
        shell.update(cx, |shell, cx| shell.set_file_drop_hovered(true, cx));
        assert!(shell.read_with(cx, |shell, _cx| shell.file_drop_hovered));
        shell.update(cx, |shell, cx| {
            shell.on_app_drop_paths(&[dir.join("page.png")], cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(!shell.read_with(cx, |shell, _cx| shell.file_drop_hovered));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Onboarding
        );

        // A .mmtl drop queues the open; the render-top pass
        // creates the tab and hosts the editor.
        shell.update(cx, |shell, cx| {
            shell.on_app_drop_paths(std::slice::from_ref(&file), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );

        // A second drop of the same path dedup-activates.
        shell.update(cx, |shell, cx| {
            shell.on_app_drop_paths(std::slice::from_ref(&file), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "re-dropping an open project must not add a tab"
        );

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Single-instance IPC consumer (P7-01, #156): a forwarded
    /// .mmtl opens through the pending-open funnel and stages a
    /// focus activation consumed at render-top; a focus-only
    /// forward (bare secondary launch) activates without
    /// opening; malformed forwards open nothing. Constructed
    /// with no listener (startup()), so no producer thread or
    /// consumer task exists -- the clean-shutdown state; the
    /// bridge thread itself is covered in platform tests.
    #[gpui_kit::test]
    fn ipc_forward_opens_focuses_and_ignores_junk(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        assert!(shell.read_with(cx, |shell, _cx| shell._ipc_task.is_none()));
        assert!(shell.read_with(cx, |shell, _cx| shell._ipc_bridge.is_none()));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-shell-ipc-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("forwarded.mmtl");
        std::fs::write(&file, b"x").expect("temp project file");

        // Malformed-only forward: stages focus, opens nothing,
        // and the render-top activation consumes the flag (the
        // staging assert runs inside the update: the test
        // context flushes a render on update return, which
        // would already consume it).
        shell.update(cx, |shell, cx| {
            shell.apply_ipc_forward(
                crate::platform::single_instance::parse_forwarded(&[
                    "junk.txt".to_string(),
                ]),
                cx,
            );
            assert!(shell.ipc_focus_requested, "apply must stage activation");
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert!(!shell.read_with(cx, |shell, _cx| shell.ipc_focus_requested));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0,
            "malformed forwarded input must never open a project"
        );

        // Focus-only forward (empty secondary payload): same
        // activation, still no tab.
        shell.update(cx, |shell, cx| {
            shell.apply_ipc_forward(
                crate::platform::single_instance::parse_forwarded(&[String::new()]),
                cx,
            );
            assert!(shell.ipc_focus_requested, "apply must stage activation");
        });
        cx.update(|window, cx| window.render_frame(cx));
        assert!(!shell.read_with(cx, |shell, _cx| shell.ipc_focus_requested));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            0
        );

        // Project forward: pending-open funnel creates the tab
        // at render-top and hosts the editor; activation staged
        // alongside is consumed by the same pass.
        shell.update(cx, |shell, cx| {
            shell.apply_ipc_forward(
                crate::platform::single_instance::parse_forwarded(&[
                    file.to_string_lossy().into_owned(),
                ]),
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "forwarded .mmtl must open a document tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        assert!(!shell.read_with(cx, |shell, _cx| shell.ipc_focus_requested));

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    /// New Project end-to-end (#251 acceptance): click the Home
    /// sidebar button, fill the retained dialog, submit the form,
    /// and the created .mmtl opens as a document tab with every
    /// source image. Verification is the real UI path: the button
    /// click, the dialog's Load path intake, and submit (the Create
    /// button's handler body); the background creation and tab load
    /// then settle through the shell's render-top passes.
    #[gpui_kit::test]
    fn new_project_button_creates_saves_and_opens_a_project_tab(
        cx: &mut TestAppContext,
    ) {
        use std::path::{Path, PathBuf};

        use gpui_kit::{Modifiers, MouseButton};

        fn write_png(path: &Path) {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                4,
                3,
                image::Rgba([90, 120, 180, 255]),
            ))
            .save(path)
            .expect("write png");
        }

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx)
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Home,
            "the test gate override must host Home"
        );

        // Click the real Home sidebar button.
        let button = vcx
            .debug_bounds(crate::features::home::sidebar::NEW_PROJECT_BUTTON_ID)
            .expect("New Project button is drawn on Home");
        vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        let dialog = shell.read_with(cx, |shell, _cx| shell.new_project_dialog.clone());
        assert!(
            dialog.read_with(cx, |dialog, _cx| dialog.is_open()),
            "the retained dialog must open from the sidebar button"
        );

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-new-project-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        write_png(&dir.join("1.png"));
        write_png(&dir.join("2.png"));

        // Fill the form: name + typed source folder, then the same
        // Load path intake the dialog button runs.
        let name_input =
            dialog.read_with(cx, |dialog, _cx| dialog.inputs().name().clone());
        let path_input =
            dialog.read_with(cx, |dialog, _cx| dialog.inputs().path().clone());
        let folder = dir.to_string_lossy().into_owned();
        // Unique per process so a persisted project name on a
        // developer machine cannot trip the duplicate-name check.
        let name = format!("Issue 251 Chapter {}", std::process::id());
        let name_for_input = name.clone();
        vcx.update(|window, cx| {
            name_input.update(cx, |state, cx| {
                state.set_value(name_for_input.clone(), window, cx)
            });
            path_input.update(cx, |state, cx| state.set_value(folder, window, cx));
        });
        dialog.update(cx, |dialog, cx| {
            crate::features::home::new_project::intake::load_typed_path(dialog, cx)
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            dialog.read_with(cx, |dialog, _cx| dialog.image_paths().len()),
            2,
            "the folder intake must supply both pages"
        );

        // NP-01: a save location is required before Create. Pick the
        // temp folder's project file the way the Change picker does.
        let destination = dir.join(format!("{name}.mmtl"));
        vcx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| {
                dialog.set_destination(destination, window, cx);
            });
        });

        // Create: submit is the Create button's handler body.
        vcx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| {
                assert!(dialog.submit(window, cx), "the filled form must submit");
            });
        });

        // Settle the dialog close, the background save, the
        // render-top tab open, and the off-thread load.
        for _ in 0..3 {
            cx.run_until_parked();
            vcx.update(|window, cx| window.render_frame(cx));
        }
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(!dialog.read_with(cx, |dialog, _cx| dialog.is_open()));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "creating must produce one document tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );
        let tab_id = shell
            .read_with(cx, |shell, _cx| shell.document_tab_id(0))
            .expect("document tab exists");
        assert!(
            selector_bounds(
                &mut vcx,
                super::tab_bar::document_tab_selector(tab_id)
            )
            .is_some(),
            "the project tab is drawn in the tab bar"
        );
        let model = shell
            .read_with(cx, |shell, _cx| shell.document_tab_model(0))
            .expect("tab model exists");
        assert_eq!(
            model.read_with(cx, |model, _cx| model.project().image_count()),
            2,
            "the opened project carries every source image"
        );
        let mmtl: PathBuf = model
            .read_with(cx, |model, _cx| model.mmtl_path().map(Path::to_path_buf))
            .expect("created project records its .mmtl path");
        assert!(mmtl.exists(), "the .mmtl was saved");
        assert_eq!(
            mmtl.file_stem().and_then(|stem| stem.to_str()),
            Some(name.as_str())
        );
        assert_eq!(mmtl.parent(), Some(dir.as_path()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// New Project dialog ownership (#251): Cancel restores focus to
    /// the sidebar button, and a .mmtl dropped on the dialog is
    /// handed to the shell, which closes the dialog and opens the
    /// project through the document-tab funnel.
    #[gpui_kit::test]
    fn new_project_cancel_restores_focus_and_dropped_project_opens_tab(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{Modifiers, MouseButton};

        cx.update(init_app);
        let (mut vcx, shell) = open_shell_window(cx);
        shell.update(cx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx)
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Home,
            "the test gate override must host Home"
        );

        let new_project_focus = shell.read_with(cx, |shell, cx| {
            shell.home_view.read(cx).new_project_focus().clone()
        });
        let button = vcx
            .debug_bounds(crate::features::home::sidebar::NEW_PROJECT_BUTTON_ID)
            .expect("New Project button is drawn on Home");
        vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        let dialog = shell.read_with(cx, |shell, _cx| shell.new_project_dialog.clone());
        assert!(dialog.read_with(cx, |dialog, _cx| dialog.is_open()));

        // Cancel (the same method the Cancel button and on_cancel
        // call) closes the dialog and restores the invoking focus.
        vcx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| dialog.cancel(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!dialog.read_with(cx, |dialog, _cx| dialog.is_open()));
        vcx.update(|window, _cx| {
            assert!(
                new_project_focus.is_focused(window),
                "cancel must restore focus to the New Project button"
            );
        });

        // Reopen and drop a .mmtl project file onto the dialog: the
        // dialog emits ProjectDropped and the shell opens it.
        let button = vcx
            .debug_bounds(crate::features::home::sidebar::NEW_PROJECT_BUTTON_ID)
            .expect("New Project button is drawn on Home");
        vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(dialog.read_with(cx, |dialog, _cx| dialog.is_open()));

        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-new-project-drop-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let project = dir.join("dropped.mmtl");
        std::fs::write(&project, b"x").expect("temp project file");
        dialog.update(cx, |dialog, cx| {
            crate::features::home::new_project::drop_zone::on_drop_paths(
                dialog,
                std::slice::from_ref(&project),
                cx,
            );
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(!dialog.read_with(cx, |dialog, _cx| dialog.is_open()));
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.document_tab_count()),
            1,
            "a project dropped on the dialog opens one document tab"
        );
        assert_eq!(
            shell.read_with(cx, |shell, _cx| shell.active_view()),
            ActiveView::Editor
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ST-13: the Setup Wizard card in Settings → General replays
    /// onboarding. The card resets the stored completion flag, the
    /// Settings dialog closes, the gate hosts the wizard again and
    /// the retained wizard restarts at Welcome.
    #[gpui_kit::test]
    fn setup_wizard_replay_closes_settings_and_restarts_onboarding(
        cx: &mut TestAppContext,
    ) {
        use crate::features::onboarding::state::OnboardingStep;

        cx.update(init_app);
        let original = easyscanlate_settings::get(|s| s.clone());
        let (mut vcx, shell) = open_shell_window(cx);
        // A fresh store is incomplete; force the gate complete so
        // Settings opens, then mark this run complete in the entity
        // + store so the card's reset is observable.
        shell.update(&mut vcx, |shell, cx| {
            shell.set_onboarding_completed_override(true, cx);
        });
        let settings = shell.read_with(&vcx, |shell, _cx| shell.services.settings().clone());
        settings.update(&mut vcx, |state, cx| {
            let _ = state.update(
                |s| {
                    s.onboarding_completed = true;
                    s.onboarding_version =
                        easyscanlate_settings::CURRENT_ONBOARDING_VERSION;
                },
                cx,
            );
        });
        // Back to the production gate read before the replay.
        shell.update(&mut vcx, |shell, cx| {
            shell.onboarding_completed_override = None;
            cx.notify();
        });
        vcx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        let settings_view = shell.read_with(&vcx, |shell, _cx| shell.settings_view.clone());
        assert!(
            settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "Settings opens through Root"
        );

        // Click the real card button in the retained General tab.
        let bounds = vcx
            .debug_bounds(
                crate::features::settings_ui::tabs::general::SETUP_WIZARD_BUTTON_SELECTOR,
            )
            .expect("the Setup Wizard card is drawn in Settings → General");
        vcx.simulate_mouse_down(
            bounds.center(),
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            bounds.center(),
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        assert!(
            !settings_view.read_with(&vcx, |view, _cx| view.is_open()),
            "replaying setup closes the Settings dialog"
        );
        assert!(
            !settings.read_with(&vcx, |state, _cx| state.settings().onboarding_completed),
            "the card resets the stored completion flag"
        );
        assert_eq!(
            settings.read_with(&vcx, |state, _cx| state.settings().onboarding_version),
            0,
            "legacy reset_onboarding clears the stored version"
        );
        assert_eq!(
            shell.read_with(&vcx, |shell, _cx| shell.gated_active_view()),
            ActiveView::Onboarding,
            "the gate hosts the wizard again"
        );
        assert_eq!(
            shell.read_with(&vcx, |shell, cx| shell.onboarding_view.read(cx).step()),
            OnboardingStep::Welcome,
            "the retained wizard restarts at Welcome"
        );

        // Restore the process store this test wrote.
        settings.update(&mut vcx, |state, cx| {
            let _ = state.update(|s| *s = original, cx);
        });
    }
}
