#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// P1-01 scaffold: this is the guide's minimal GPUI window. P1-03 replaces the
// placeholder view with the real AppShell/bootstrap and moves startup into a
// dedicated module.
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
    application().with_assets(Assets).run(|cx| {
        init(cx);

        open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| BootstrapView)
        })
        .detach_and_log_err(cx);
    });
}
