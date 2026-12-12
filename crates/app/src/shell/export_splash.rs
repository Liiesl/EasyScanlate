//! Export progress splash (P8 SH-02, legacy `src/app/view.rs`
//! `export_overlay`): while a raster export is in flight the shell
//! dims the content area 45% and paints the legacy 520x280 panel
//! with "Exporting images…", a progress bar plus percent,
//! "Exporting {done} of {total} image(s)… (N failed)", the
//! destination folder and a Cancel button.
//!
//! The scrim starts below the title bar (tabs/drag stay usable,
//! as in Iced) and blocks the content area. The legacy blurred
//! snapshot behind the card is the accepted ADR-0001 D1 drop.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::*;

use crate::features::project::runs::export::ExportSplashSnapshot;
use crate::shell::theme::{hsla, panel_bg, panel_text};

/// Debug selector for the export-splash scrim.
pub(crate) const EXPORT_SPLASH_SELECTOR: &str = "shell-export-splash";
/// Debug selector for the export splash's card.
pub(crate) const EXPORT_CARD_SELECTOR: &str = "shell-export-card";
/// Debug selector for the export counters line.
pub(crate) const EXPORT_STATUS_SELECTOR: &str = "shell-export-status";
/// Debug selector for the destination folder line.
pub(crate) const EXPORT_FOLDER_SELECTOR: &str = "shell-export-folder";
/// Debug selector for the percent readout.
pub(crate) const EXPORT_PERCENT_SELECTOR: &str = "shell-export-percent";
/// Debug selector for the progress-bar slot.
pub(crate) const EXPORT_PROGRESS_SELECTOR: &str = "shell-export-progress-slot";
/// Debug selector wrapping the Cancel button.
pub(crate) const EXPORT_CANCEL_SELECTOR: &str = "shell-export-cancel";
/// Stable id of the Cancel button.
pub(crate) const EXPORT_CANCEL_ID: &str = "shell-export-cancel-button";
/// Stable id of the determinate progress bar.
pub(crate) const EXPORT_PROGRESS_ID: &str = "shell-export-progress";

/// Legacy counters line (Iced `export_overlay`): unicode ellipsis
/// and the failed count only when non-zero.
pub(crate) fn export_status_line(done: usize, total: usize, failed: usize) -> String {
    if failed > 0 {
        format!("Exporting {done} of {total} image(s)… ({failed} failed)")
    } else {
        format!("Exporting {done} of {total} image(s)…")
    }
}

/// Legacy progress fraction (0..=1) and rounded percent text.
pub(crate) fn export_progress(done: usize, total: usize) -> (f32, String) {
    let total = total.max(1);
    let done = done.min(total);
    let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
    (frac, format!("{:.0}%", frac * 100.0))
}

/// Intent handler for the splash's Cancel button.
pub(crate) type CancelHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The blocking export splash. Value-like (`RenderOnce`): the
/// shell passes the run snapshot and cancel handler each frame.
#[derive(IntoElement)]
pub(crate) struct ExportSplash {
    snapshot: ExportSplashSnapshot,
    on_cancel: CancelHandler,
}

impl ExportSplash {
    pub(crate) fn new(snapshot: ExportSplashSnapshot, on_cancel: CancelHandler) -> Self {
        Self { snapshot, on_cancel }
    }
}

impl RenderOnce for ExportSplash {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (frac, percent) = export_progress(self.snapshot.done, self.snapshot.total);
        let status = export_status_line(
            self.snapshot.done,
            self.snapshot.total,
            self.snapshot.failed,
        );
        let folder = self
            .snapshot
            .folder
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();

        let on_cancel = self.on_cancel;
        let cancel = Button::new(EXPORT_CANCEL_ID)
            .label("Cancel")
            .small()
            .on_click(move |event, window, cx| (on_cancel)(event, window, cx));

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
            .debug_selector(|| EXPORT_SPLASH_SELECTOR.to_string())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .w(px(520.))
                    .h(px(280.))
                    .p(px(18.))
                    .rounded(px(16.))
                    .bg(panel_bg())
                    .border_1()
                    .border_color(hsla([255, 255, 255, 20]))
                    .debug_selector(|| EXPORT_CARD_SELECTOR.to_string())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(hsla([148, 163, 184, 255]))
                            .debug_selector(|| EXPORT_STATUS_SELECTOR.to_string())
                            .child(status),
                    )
                    .child(
                        div().w_full().flex().justify_center().child(
                            div()
                                .text_size(px(22.))
                                .text_color(panel_text())
                                .child("Exporting images…"),
                        ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(|| {
                                        EXPORT_PROGRESS_SELECTOR.to_string()
                                    })
                                    .child(
                                        Progress::new(EXPORT_PROGRESS_ID)
                                            .value(frac * 100.0)
                                            .h(px(8.))
                                            .rounded(px(4.)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(42.))
                                    .text_size(px(11.))
                                    .text_color(hsla([148, 163, 184, 255]))
                                    .debug_selector(|| EXPORT_PERCENT_SELECTOR.to_string())
                                    .child(percent),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(hsla([100, 116, 139, 255]))
                            .debug_selector(|| EXPORT_FOLDER_SELECTOR.to_string())
                            .child(folder),
                    )
                    .child(
                        div().w_full().flex().justify_center().child(
                            div()
                                .debug_selector(|| EXPORT_CANCEL_SELECTOR.to_string())
                                .child(cancel),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{export_progress, export_status_line};

    /// The splash counters keep the legacy Iced wording, including
    /// the unicode ellipsis and the failed suffix only when present.
    #[test]
    fn export_status_keeps_legacy_wording() {
        assert_eq!(
            export_status_line(0, 3, 0),
            "Exporting 0 of 3 image(s)…"
        );
        assert_eq!(
            export_status_line(2, 3, 1),
            "Exporting 2 of 3 image(s)… (1 failed)"
        );
    }

    #[test]
    fn export_progress_rounds_percent_and_clamps() {
        assert_eq!(export_progress(0, 0), (0.0, "0%".to_string()));
        assert_eq!(export_progress(1, 3), (1.0 / 3.0, "33%".to_string()));
        assert_eq!(export_progress(9, 3), (1.0, "100%".to_string()));
    }
}
