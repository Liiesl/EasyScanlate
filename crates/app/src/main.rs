#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod preflight;

// P1-01 scaffold: this is the guide's minimal GPUI window. P1-03 replaces the
// placeholder view with the real AppShell/bootstrap. P1-02 runs the ported
// pre-GPUI preflight (crash reporter, CLI flags, headless, Velopack,
// single-instance) before `application().run()` — see `preflight.rs`.
use gpui_kit::assets::Assets;
use gpui_kit::*;

struct BootstrapView;

impl Render for BootstrapView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .child("EasyScanlate GPUI bootstrap")
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(startup) = preflight::run(args) else {
        return;
    };
    // Keep the primary IPC listener and the initial project path alive for
    // the process lifetime; the P1-03 shell takes ownership and polls the
    // listener. Holding them here until `run()` returns keeps the primary
    // bound (secondaries forward + exit) for now.
    let _ipc_listener = startup.ipc_listener;
    let _initial_mmtl_path = startup.initial_mmtl_path;

    application().with_assets(Assets).run(|cx| {
        init(cx);

        open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| BootstrapView)
        })
        .detach_and_log_err(cx);
    });
}
