//! Application shell: the single view mounted under the window's one
//! Root by crate::bootstrap (guide: coding-guides Bootstrap section).
//!
//! P1-03 is a placeholder shell. It owns the P1-02 preflight outcome for
//! the process lifetime (the primary single-instance listener must stay
//! alive or a second launch would also become primary) and renders a
//! centred title. Feature views, tabs, and dialogs arrive in later
//! Phase 1+ issues; the Phase 7 consumer polls the listener.
//!
//! The shell also owns the settings observer (P1-06): it polls the
//! persisted aurora/`ui_font_size` snapshot on each render and
//! re-applies the theme through `Theme::update` only when the
//! snapshot changed, so theme/zoom edits land without a restart.

pub(crate) mod settings_observer;
pub(crate) mod theme;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::preflight::{IpcListener, PreflightOutcome};
use self::settings_observer::SettingsObserver;

/// Placeholder shell view: owns startup state, renders the app title.
pub(crate) struct AppShell {
    /// First .mmtl path from the CLI (double-click association), if any.
    /// Opened by a later Phase 1+ issue; stored here from boot.
    initial_mmtl_path: Option<PathBuf>,
    /// Primary-instance IPC listener, kept alive for the process lifetime
    /// so this process stays single-instance primary. The Phase 7
    /// single-instance consumer polls it; never read in P1-03.
    _ipc_listener: Option<IpcListener>,
    /// P1-06 observer: diffs the persisted aurora/font snapshot each
    /// render and re-applies the theme on change (see
    /// settings_observer.rs; replaced by a D7 entity subscription in
    /// a later phase).
    settings_observer: SettingsObserver,
}

impl AppShell {
    pub(crate) fn new(startup: PreflightOutcome) -> Self {
        Self {
            initial_mmtl_path: startup.initial_mmtl_path,
            _ipc_listener: startup.ipc_listener,
            settings_observer: SettingsObserver::new(),
        }
    }

    pub(crate) fn initial_mmtl_path(&self) -> Option<&Path> {
        self.initial_mmtl_path.as_deref()
    }
}

impl Render for AppShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Settings observer (P1-06): applies a changed aurora/font
        // snapshot through Theme::update (guide: the only theme write
        // path) before this frame reads theme tokens. Unchanged
        // snapshots are a pure comparison, so this converges.
        self.settings_observer.poll(cx);
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child("EasyScanlate")
    }
}
