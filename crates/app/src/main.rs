#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Thin binary entry point (issue #147 lib seam): every
//! module lives in the library target (src/lib.rs), so the
//! shipped binary and the tests/ integration suites link
//! the same code, and the inner unit suites run exactly
//! once per CI run (the lib harness) as they ran once in
//! the bin harness before the lib target existed.
//!
//! Preflight runs before GPUI startup (crash reporter, CLI
//! flags, headless, Velopack, single-instance); bootstrap
//! then owns the runtime sequence (init, settings, theme
//! sync, one window/one Root) and the shell constructs the
//! shell-owned services once in AppShell::new.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(startup) = easyscanlate_gpui::preflight::run(args) else {
        return;
    };
    easyscanlate_gpui::bootstrap::run(startup);
}
