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

pub(crate) mod aurora;
pub(crate) mod settings_observer;
mod state;
pub(crate) mod theme;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;

use crate::preflight::{IpcListener, PreflightOutcome};
use self::aurora::{AuroraBackdrop, AuroraCache, logical_size};
use self::settings_observer::SettingsObserver;
use self::theme::AuroraSettings;
use state::{ActiveView, ShellState};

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
        Self {
            state: ShellState::new(),
            initial_mmtl_path: startup.initial_mmtl_path,
            _ipc_listener: startup.ipc_listener,
            settings_observer: SettingsObserver::new(),
            aurora_cache: AuroraCache::default(),
        }
    }

    pub(crate) fn initial_mmtl_path(&self) -> Option<&Path> {
        self.initial_mmtl_path.as_deref()
    }

    pub(crate) fn active_view(&self) -> ActiveView {
        self.state.active_view()
    }

    /// Switch the hosted placeholder view. Notifies exactly once when the
    /// view actually changes; a same-view switch is a no-op.
    pub(crate) fn set_active_view(&mut self, view: ActiveView, cx: &mut Context<Self>) {
        if self.state.set_active_view(view) {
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
            .selected_index(self.active_view().index())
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

    /// Render dispatch to the placeholder feature views. No feature logic
    /// beyond composition lives here.
    fn render_active_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.active_view() {
            ActiveView::Onboarding => self.render_placeholder(cx, ActiveView::Onboarding),
            ActiveView::Home => self.render_placeholder(cx, ActiveView::Home),
            ActiveView::Editor => self.render_placeholder(cx, ActiveView::Editor),
        }
    }

    fn render_placeholder(&self, cx: &mut Context<Self>, view: ActiveView) -> impl IntoElement {
        let detail = match view {
            ActiveView::Onboarding => "First-run setup arrives in a later issue.",
            ActiveView::Home => "The project home arrives in a later issue.",
            ActiveView::Editor => "The project editor arrives in a later issue.",
        };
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
                    .child(view.label())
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

    use super::{ActiveView, AppShell};
    use crate::bootstrap::init_app;
    use crate::preflight::PreflightOutcome;

    fn startup() -> PreflightOutcome {
        PreflightOutcome {
            initial_mmtl_path: None,
            ipc_listener: None,
        }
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
}
