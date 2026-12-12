//! GPUI runtime bootstrap (plan section 3.3, guide: coding-guides
//! Bootstrap section).
//!
//! Sequence: gpui_kit::init(cx) once, settings init, theme sync - all
//! before the first view is built - then exactly one open_window whose
//! view gpui_kit::open_window wraps in exactly one Root. Never add a
//! second Root around the shell. Shutdown is the framework default
//! (QuitMode::Default quits when the last window closes on
//! Windows/Linux), so closing the one window exits run cleanly.

use gpui_kit::assets::AllAssets;
use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::preflight::PreflightOutcome;
use crate::shell::AppShell;

/// Run the GPUI application. startup is the P1-02 preflight outcome;
/// ownership moves into the shell view for the process lifetime.
pub fn run(startup: PreflightOutcome) {
    // AllAssets serves the complete Lucide catalog the editor panels
    // reference (text-align, pencil, sparkles, trash, ...). The default
    // `Assets` bundle only carries the component subset, so those icons
    // rendered blank and their controls fell back to clipped text labels.
    application().with_assets(AllAssets).run(move |cx| {
        init_app(cx);
        open_shell_window(cx, startup).detach_and_log_err(cx);
    });
}

/// One-time app initialization, before any component-backed view exists:
/// GPUI Kit layers first, then the settings store, then theme sync from
/// settings so the first frame already uses the configured base font.
pub fn init_app(cx: &mut App) {
    gpui_kit::init(cx);
    // Bundled entry faces/fallbacks must be registered before anything
    // measures text (issue #256): the styling picker reads
    // `all_font_names()` and the viewer shapes Anime Ace on the first
    // frame, so this sits ahead of theme sync and `open_window`.
    crate::fonts::register_bundled_fonts(cx);
    easyscanlate_settings::init();
    crate::shell::theme::sync_theme_from_settings(cx);
}

// P1-06: the full aurora + rem-zoom sync lives in
// crate::shell::theme::sync_theme_from_settings (called from init_app
// above, before the first view). The P1-03 font-size-only stub that
// was here is deleted; bootstrap delegates to the one theme path.

/// Open the application's one window. gpui_kit::open_window wraps the
/// returned AppShell in the window's single Root (kit source:
/// base::Root::new(view, window, cx)); do not wrap again here.
pub fn open_shell_window(
    cx: &mut App,
    startup: PreflightOutcome,
) -> Task<Result<(AnyWindowHandle, Entity<AppShell>)>> {
    // Custom TitleBar is the only chrome path (issue #90, ADR-0001
    // P0-02/D8): TitleBar::window_options() suppresses the native
    // decorations and lets the bar own dragging/caption buttons. No
    // native-decorations fallback is wired anywhere.
    // Window persistence (P7-05, #160): only the bounds are
    // overridden - the TitleBar options otherwise pass through
    // unchanged. Restored bounds are clamped to the visible
    // displays; None (no/invalid store) keeps the platform's
    // centered default placement.
    let mut options = TitleBar::window_options();
    options.window_bounds = crate::shell::window_state::restored_window_bounds(cx);
    open_window(options, cx, move |window, cx| {
        cx.new(move |cx| AppShell::new(window, cx, startup))
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::base::Root;
    use gpui_kit::component::Theme;
    use gpui_kit::{TestAppContext, px};

    use super::{init_app, open_shell_window};
    use crate::preflight::PreflightOutcome;

    /// The output of a task the test has already run to completion, e.g. an
    /// open_window request after run_until_parked (kit test fixture).
    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("the task has not finished; run the executor first"),
        }
    }

    #[gpui_kit::test]
    fn bootstrap_opens_one_window_with_one_root(cx: &mut TestAppContext) {
        // Same init sequence as production bootstrap, before any view.
        cx.update(init_app);

        // Theme sync ran before the first frame: base font matches settings.
        let expected_font_size = crate::shell::theme::clamped_font_size(
            easyscanlate_settings::get(|s| s.ui_font_size),
        );
        cx.update(|cx| {
            assert_eq!(
                Theme::global(cx).font_size,
                px(expected_font_size as f32)
            );
        });

        let startup = PreflightOutcome {
            initial_mmtl_path: Some(PathBuf::from("project.mmtl")),
            ipc_listener: None,
        };
        let opening = cx.update(|cx| open_shell_window(cx, startup));
        cx.run_until_parked();
        let (handle, shell) = ready(opening).expect("shell window opens");

        // Exactly one window, and its root view is the one kit Root that
        // gpui_kit::open_window mounts around the shell.
        assert_eq!(cx.windows().len(), 1);
        assert!(handle.downcast::<Root>().is_some());

        // The mounted view is the production AppShell owning the outcome.
        cx.update(|cx| {
            assert_eq!(
                shell.read(cx).initial_mmtl_path().map(Path::to_path_buf),
                Some(PathBuf::from("project.mmtl"))
            );
        });
    }
}
