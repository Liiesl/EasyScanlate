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

pub(crate) mod aurora;
pub(crate) mod settings_observer;
pub(crate) mod theme;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::preflight::{IpcListener, PreflightOutcome};
use self::aurora::{AuroraBackdrop, AuroraCache, logical_size};
use self::settings_observer::SettingsObserver;
use self::theme::AuroraSettings;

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
    /// P1-07 aurora raster cache: retained across frames (elements
    /// are frame-local), keyed by (config, tiny size, rem_size).
    /// See aurora.rs.
    aurora_cache: AuroraCache,
}

impl AppShell {
    pub(crate) fn new(startup: PreflightOutcome) -> Self {
        Self {
            initial_mmtl_path: startup.initial_mmtl_path,
            _ipc_listener: startup.ipc_listener,
            settings_observer: SettingsObserver::new(),
            aurora_cache: AuroraCache::default(),
        }
    }

    pub(crate) fn initial_mmtl_path(&self) -> Option<&Path> {
        self.initial_mmtl_path.as_deref()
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
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child("EasyScanlate"),
            )
    }
}
