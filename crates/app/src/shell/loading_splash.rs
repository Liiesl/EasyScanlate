//! Project-open splash (P8 SH-01, legacy `src/app/view.rs`
//! `loading_overlay`): while a document tab's off-thread load is
//! in flight the shell dims the content area 45% and paints a
//! centered 520x280 panel with "Opening project…" plus a cycling
//! 11px status line (unpacking → parsing → decoding → hydrating
//! → almost there). The failure form keeps the tab status on the
//! line in the legacy warning yellow.
//!
//! The scrim blocks the content area but not the title/tab strip
//! (Iced kept the title bar interactive during a load); the
//! legacy blurred snapshot behind the card is the accepted
//! ADR-0001 D1 drop, so the scrim is flat. The card language
//! matches the Iced panel: PANEL_BG fill, 8% white 1px border,
//! 16px radius, 18px padding.

use gpui_kit::*;

use crate::shell::theme::{hsla, panel_bg, panel_text};

/// Debug selector for the open-splash scrim (visual parity test).
pub(crate) const LOADING_SPLASH_SELECTOR: &str = "shell-loading-splash";
/// Debug selector for the splash's card.
pub(crate) const LOADING_CARD_SELECTOR: &str = "shell-loading-card";
/// Debug selector for the cycling status line.
pub(crate) const LOADING_STATUS_SELECTOR: &str = "shell-loading-status";

/// Legacy status cycle (`src/app/view.rs::splash_status`): a 6s
/// loop, five stages at 1.2s each. A load that reports a creating
/// status uses the creation wording.
pub(crate) fn opening_status_line(phase: u8, is_creating: bool) -> &'static str {
    if is_creating {
        match phase % 5 {
            0 => "Collecting sources…",
            1 => "Laying out pages…",
            2 => "Writing archive…",
            3 => "Finalizing project…",
            _ => "Almost there…",
        }
    } else {
        match phase % 5 {
            0 => "Unpacking archive…",
            1 => "Parsing manifest…",
            2 => "Decoding pages…",
            3 => "Hydrating workspace…",
            _ => "Almost there…",
        }
    }
}

/// The blocking open splash. Value-like (`RenderOnce`): the shell
/// passes the model's phase and status each frame.
#[derive(IntoElement)]
pub(crate) struct LoadingSplash {
    phase: u8,
    status: SharedString,
}

impl LoadingSplash {
    pub(crate) fn new(phase: u8, status: SharedString) -> Self {
        Self { phase, status }
    }
}

impl RenderOnce for LoadingSplash {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let lower = self.status.to_lowercase();
        let is_failed = lower.contains("failed") || lower.contains("error");
        let is_creating = !is_failed && lower.contains("creating");
        let line = if is_failed {
            self.status.clone()
        } else {
            SharedString::from(opening_status_line(self.phase, is_creating))
        };
        let line_color = if is_failed {
            // Legacy failure yellow in the splash status line.
            hsla([240, 200, 80, 255])
        } else {
            hsla([148, 163, 184, 255])
        };

        div()
            .absolute()
            .top(gpui_kit::component::TITLE_BAR_HEIGHT)
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla([0, 0, 0, 115]))
            .occlude()
            .debug_selector(|| LOADING_SPLASH_SELECTOR.to_string())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .w(px(520.))
                    .h(px(280.))
                    .p(px(18.))
                    .rounded(px(16.))
                    .bg(panel_bg())
                    .border_1()
                    .border_color(hsla([255, 255, 255, 20]))
                    .debug_selector(|| LOADING_CARD_SELECTOR.to_string())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(line_color)
                            .debug_selector(|| LOADING_STATUS_SELECTOR.to_string())
                            .child(line),
                    )
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .text_color(panel_text())
                                    .child("Opening project…"),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::opening_status_line;

    /// The 11px status line keeps the legacy wording and cycles
    /// through all five stages in order (Iced splash_status).
    #[test]
    fn opening_status_cycle_matches_legacy_wording() {
        assert_eq!(
            (0..5).map(|phase| opening_status_line(phase, false)).collect::<Vec<_>>(),
            vec![
                "Unpacking archive…",
                "Parsing manifest…",
                "Decoding pages…",
                "Hydrating workspace…",
                "Almost there…",
            ]
        );
        assert_eq!(opening_status_line(5, false), "Unpacking archive…");
        assert_eq!(
            (0..5).map(|phase| opening_status_line(phase, true)).collect::<Vec<_>>(),
            vec![
                "Collecting sources…",
                "Laying out pages…",
                "Writing archive…",
                "Finalizing project…",
                "Almost there…",
            ]
        );
    }
}
