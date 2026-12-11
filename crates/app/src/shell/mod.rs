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
//! placeholder is explicitly active. The gate lives in the shell
//! dispatch only, so the raw active view and its notify-once switch
//! (P1-04) are unchanged for the placeholder tab bar scaffold.
//!
//! Root host: the shell never creates a second Root and never renders
//! dialog, sheet, or notification layers itself. `gpui_kit::open_window`
//! mounts the one Root (in bootstrap) above this shell, and the Root
//! renders those layers; features reach them through the window
//! (`window.open_dialog`, `window.push_notification`). The placeholder
//! action below exercises that host end to end.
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
// The services bundle's individual handles are consumed by
// feature views landing in later issues (#93 home, #103 engine
// dispatch, #119 settings UI); allow dead code until then so the
// check build stays warning-free without fake callers (same
// seam as features::project in features/mod.rs).
#[allow(dead_code)]
pub(crate) mod services;
pub(crate) mod settings_observer;
mod state;
pub(crate) mod theme;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;

use crate::features::home::HomeView;
use crate::features::onboarding::OnboardingPlaceholder;
use crate::preflight::{IpcListener, PreflightOutcome};
use self::aurora::{AuroraBackdrop, AuroraCache, logical_size};
use self::services::ShellServices;
use self::settings_observer::SettingsObserver;
use self::theme::AuroraSettings;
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
/// composes the title-bar / tab-bar placeholder regions and the active
/// feature view, and hosts Root overlays by delegation (see module docs).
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
}

impl AppShell {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        startup: PreflightOutcome,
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
        Self {
            state: ShellState::new(),
            initial_mmtl_path: startup.initial_mmtl_path,
            _ipc_listener: startup.ipc_listener,
            settings_observer: SettingsObserver::new(),
            aurora_cache: AuroraCache::default(),
            _settings_subscription: settings_subscription,
            services,
            home_view,
        }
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
            cx.notify();
        }
    }

    /// Close guard stub: invoked by the `on_window_should_close` callback
    /// for every platform close request. Always allows the close until
    /// dirty project tabs exist to confirm against (plan section 3.3).
    pub(crate) fn should_close(&mut self) -> bool {
        true
    }

    /// Root notification host demo for placeholder views: push a toast
    /// through the window's Root instead of layering a custom overlay in
    /// the shell. Real features call the same window APIs.
    fn notify_placeholder(&self, window: &mut Window, cx: &mut App) {
        window.push_notification("Placeholder: this feature is not wired yet.", cx);
    }

    /// Title-bar placeholder region. The real custom TitleBar (window
    /// options, controls) is P1-05; this region only reserves the chrome
    /// slot at the top of the shell column.
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child("EasyScanlate")
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("placeholder title bar"),
            )
    }

    /// Tab-bar placeholder region: selects which placeholder feature view
    /// the shell hosts. Project tabs replace these entries in a later
    /// issue; switching goes through [`Self::set_active_view`].
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        TabBar::new("shell-views")
            .selected_index(self.gated_active_view().index())
            .on_click(cx.listener(|this, index, _window, cx| {
                if let Some(view) = ActiveView::from_index(*index) {
                    this.set_active_view(view, cx);
                }
            }))
            .children(
                ActiveView::ALL
                    .into_iter()
                    .map(|view| Tab::new().label(view.label())),
            )
    }

    /// Render dispatch to the feature views. No feature logic
    /// beyond composition lives here. Onboarding/Home dispatch goes
    /// through the onboarding gate (see module docs): Home mounts
    /// the retained HomeView entity (P3-01), Onboarding the P1-08
    /// placeholder, and the editor placeholder stays shell-local
    /// until its feature issue lands. Arms unify as AnyElement
    /// because each hosted view is a distinct type.
    fn render_active_view(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.gated_active_view() {
            ActiveView::Onboarding => OnboardingPlaceholder::new().into_any_element(),
            ActiveView::Home => self.home_view.clone().into_any_element(),
            ActiveView::Editor => self.render_editor_placeholder(cx).into_any_element(),
        }
    }

    /// Editor placeholder, the one shell-local placeholder left:
    /// Onboarding moved to its feature module in P1-08 and Home is
    /// the retained HomeView entity from P3-01.
    fn render_editor_placeholder(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let detail = "The project editor arrives in a later issue.";
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(ActiveView::Editor.label())
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail),
                    )
                    .child(
                        Button::new("shell-placeholder-notify")
                            .label("Placeholder action")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.notify_placeholder(window, cx);
                            })),
                    ),
            )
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

    use super::{ActiveView, AppShell, gated_view, is_onboarding_completed};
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
}
