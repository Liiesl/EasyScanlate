#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bootstrap;
mod crash;
mod features;
// Platform services (#157 file drop, P7-03 #158 updater flow).
mod platform;
mod preflight;
// GPUI-owned settings entity (P2-07, settings_state.rs): its
// persisting mutator is consumed by the settings UI in a later
// issue; allow dead code until then (same seam as features::project).
#[allow(dead_code)]
mod settings_state;
// Thread-to-async bridge + EngineQueue dispatch service
// (issue #148): consumed by the Phase 6 run entities landing
// in later issues; allow dead code until then (same seam as
// settings_state above).
#[allow(dead_code)]
mod services;
mod shell;

// P1-02 preflight runs before GPUI startup (crash reporter, CLI flags,
// headless, Velopack, single-instance) - see preflight.rs. P1-03 puts
// the runtime sequence (init, settings, theme sync, one window/one Root)
// in bootstrap.rs; the shell (shell/mod.rs) owns the preflight outcome
// for the process lifetime and constructs the shell-owned services
// (shell/services.rs) once in AppShell::new.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(startup) = preflight::run(args) else {
        return;
    };
    bootstrap::run(startup);
}
