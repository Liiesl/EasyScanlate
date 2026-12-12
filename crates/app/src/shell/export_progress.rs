//! Raster-export progress overlay (SH-02, #324; Iced
//! `export_overlay` parity, `src/app/view.rs:65-75,273-370`).
//!
//! Iced blocked the active editor with a 520x280 card while the export
//! stream ran: 45% dim over the content and title strip, an 11px status
//! line ("Exporting {done} of {total} image(s)… (N failed)"), a 22px
//! centered "Exporting images…" headline, an 8px aurora progress bar
//! with a percent label, the destination folder in slate, and a Cancel
//! button (`UiEvent::ExportCancel`). The GPUI port only wrote the same
//! counters to the status line and left `ExportRun::cancel` without a
//! UI caller, so a long export looked like a frozen editor and could
//! not be stopped.
//!
//! This module renders the missing surface from the active editor's
//! manual export run (`features/project/runs/export.rs`
//! `overlay_state`). The shell layers it over the content area; the
//! title strip is dimmed but stays interactive, matching the Iced
//! split. The scrim uses `.occlude()` so pointer input cannot reach
//! the editor underneath, while the card's own Cancel button still
//! receives clicks. Loading takes precedence over exporting, exactly
//! as the Iced view gated `is_exporting` on `!is_loading`.
//!
//! The screenshot blur behind the Iced card is the recorded
//! ADR-0001 D1 residual (audit section 4), so this port keeps the
//! plain 45% scrim, same as the project-open splash (SH-01).

use std::rc::Rc;

use gpui_kit::component::TITLE_BAR_HEIGHT;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Window, div,
};

use super::theme::{
    export_folder_text, panel_bg, panel_border, panel_text, splash_dim, splash_status_text,
};

/// Debug selector wrapping the export card.
pub(crate) const EXPORT_CARD_SELECTOR: &str = "shell-export-card";
/// Debug selector wrapping the blocking content scrim.
pub(crate) const EXPORT_SCRIM_SELECTOR: &str = "shell-export-scrim";
/// Debug selector wrapping the status line.
pub(crate) const EXPORT_STATUS_SELECTOR: &str = "shell-export-status";
/// Debug selector wrapping the destination folder line.
pub(crate) const EXPORT_FOLDER_SELECTOR: &str = "shell-export-folder";
/// Debug selector wrapping the percent label.
pub(crate) const EXPORT_PERCENT_SELECTOR: &str = "shell-export-percent";
/// Debug selector wrapping the progress bar.
pub(crate) const EXPORT_PROGRESS_SELECTOR: &str = "shell-export-progress";
/// Debug selector wrapping the Cancel button.
pub(crate) const EXPORT_CANCEL_SELECTOR: &str = "shell-export-cancel";

const HEADLINE: &str = "Exporting images\u{2026}";
/// Legacy `scale::s` base font size; card geometry scales with the
/// app zoom through `window.rem_size()`.
const BASE_FONT_SIZE: f32 = 12.0;

/// Legacy `scale::s(base)` at the window's current rem size.
fn scaled(rem: Pixels, base: f32) -> Pixels {
    rem * (base / BASE_FONT_SIZE)
}

/// Legacy progress fraction: `done.min(total) / total.max(1)`, as a
/// percentage for the kit `Progress` value (0..=100).
pub(crate) fn export_percent_value(done: usize, total: usize) -> f32 {
    let total = total.max(1);
    let done = done.min(total);
    (done as f32 / total as f32) * 100.0
}

/// Legacy percent label (`{:.0}%`).
pub(crate) fn export_percent_label(done: usize, total: usize) -> String {
    format!("{:.0}%", export_percent_value(done, total))
}

/// Legacy status line (`Exporting {done} of {total} image(s)…`,
/// with the failed suffix only when pages have failed).
pub(crate) fn export_status_line(done: usize, total: usize, failed: usize) -> String {
    let total = total.max(1);
    let done = done.min(total);
    if failed > 0 {
        format!("Exporting {done} of {total} image(s)\u{2026} ({failed} failed)")
    } else {
        format!("Exporting {done} of {total} image(s)\u{2026}")
    }
}

/// The blocking raster-export progress card. Value-like: the shell
/// builds it from the active editor's in-flight run each frame and
/// supplies the Cancel handler (`ProjectEditor::cancel_export`).
#[derive(IntoElement)]
pub(crate) struct ExportOverlay {
    done: usize,
    total: usize,
    failed: usize,
    folder: Option<SharedString>,
    on_cancel: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl ExportOverlay {
    pub(crate) fn new(done: usize, total: usize, failed: usize, folder: Option<SharedString>) -> Self {
        Self {
            done,
            total,
            failed,
            folder,
            on_cancel: None,
        }
    }

    /// Handler for the Cancel button (legacy `UiEvent::ExportCancel`).
    pub(crate) fn on_cancel<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_cancel = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ExportOverlay {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let rem = window.rem_size();
        let done = self.done;
        let total = self.total.max(1);
        let failed = self.failed;
        let status = export_status_line(done, total, failed);
        let percent = export_percent_label(done, total);

        let status_row: AnyElement = div()
            .debug_selector(|| EXPORT_STATUS_SELECTOR.to_string())
            .text_size(scaled(rem, 11.0))
            .text_color(splash_status_text())
            .child(status)
            .into_any_element();

        let headline = div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .text_size(scaled(rem, 22.0))
                    .text_color(panel_text())
                    .child(HEADLINE),
            );

        let bar_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(scaled(rem, 8.0))
            .child(
                div()
                    .flex_1()
                    .debug_selector(|| EXPORT_PROGRESS_SELECTOR.to_string())
                    .child(
                        Progress::new("shell-export-progress")
                            .accessibility_label("Export progress")
                            .value(export_percent_value(done, total))
                            .h(scaled(rem, 8.0))
                            .rounded(scaled(rem, 4.0)),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| EXPORT_PERCENT_SELECTOR.to_string())
                    .flex_shrink_0()
                    .w(scaled(rem, 42.0))
                    .text_size(scaled(rem, 11.0))
                    .text_color(splash_status_text())
                    .child(percent),
            );

        let folder_row = div()
            .debug_selector(|| EXPORT_FOLDER_SELECTOR.to_string())
            .w_full()
            .text_size(scaled(rem, 11.0))
            .text_color(export_folder_text())
            .child(self.folder.unwrap_or_default());

        let mut cancel = Button::new("shell-export-cancel")
            .debug_selector(|| EXPORT_CANCEL_SELECTOR.to_string())
            .outline()
            .small()
            .label("Cancel");
        if let Some(handler) = self.on_cancel {
            cancel = cancel.on_click(move |event, window, cx| handler(event, window, cx));
        }
        let cancel_row = div()
            .w_full()
            .flex()
            .justify_center()
            .child(cancel);

        let card = div()
            .debug_selector(|| EXPORT_CARD_SELECTOR.to_string())
            .w(scaled(rem, 520.0))
            .h(scaled(rem, 280.0))
            .p(scaled(rem, 18.0))
            .flex()
            .flex_col()
            .gap(scaled(rem, 10.0))
            .rounded(scaled(rem, 16.0))
            .border_1()
            .border_color(panel_border())
            .bg(panel_bg())
            .child(status_row)
            .child(headline)
            .child(bar_row)
            .child(folder_row)
            .child(cancel_row);

        // Full-window layer. The title strip gets the same dim but no
        // hitbox, so the tab strip stays draggable/clickable exactly as
        // the Iced title-bar strip did; the content scrim occludes the
        // editor below it.
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .h(TITLE_BAR_HEIGHT)
                    .bg(splash_dim()),
            )
            .child(
                div()
                    .debug_selector(|| EXPORT_SCRIM_SELECTOR.to_string())
                    .flex_1()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(splash_dim())
                    .occlude()
                    .child(card),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_line_matches_the_legacy_card_wording() {
        assert_eq!(
            export_status_line(0, 2, 0),
            "Exporting 0 of 2 image(s)\u{2026}"
        );
        assert_eq!(
            export_status_line(1, 2, 1),
            "Exporting 1 of 2 image(s)\u{2026} (1 failed)"
        );
        assert_eq!(
            export_status_line(2, 2, 2),
            "Exporting 2 of 2 image(s)\u{2026} (2 failed)"
        );
    }

    #[test]
    fn percent_rounds_and_clamps_like_the_legacy_bar() {
        assert_eq!(export_percent_label(0, 2), "0%");
        assert_eq!(export_percent_label(1, 2), "50%");
        assert_eq!(export_percent_label(2, 2), "100%");
        assert_eq!(export_percent_label(5, 2), "100%");
        assert_eq!(export_percent_label(0, 0), "0%");
        assert!((export_percent_value(1, 4) - 25.0).abs() < f32::EPSILON);
    }

    #[test]
    fn status_clamps_done_to_total() {
        assert_eq!(
            export_status_line(9, 2, 0),
            "Exporting 2 of 2 image(s)\u{2026}"
        );
    }
}
