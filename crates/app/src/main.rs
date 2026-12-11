#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bootstrap;
mod features;
mod preflight;
mod shell;

// P1-02 preflight runs before GPUI startup (crash reporter, CLI flags,
// headless, Velopack, single-instance) - see preflight.rs. P1-03 puts
// the runtime sequence (init, settings, theme sync, one window/one Root)
// in bootstrap.rs; the shell (shell/mod.rs) owns the preflight outcome
// for the process lifetime.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(startup) = preflight::run(args) else {
        return;
    };
    bootstrap::run(startup);
}
