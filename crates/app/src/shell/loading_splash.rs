//! Project-open splash (SH-01, #323; Iced `loading_overlay`
//! parity, `src/app/view.rs:138-215` and `ui/src/shell/mod.rs:207-243`).
//!
//! Iced blocks the editor with a 520x280 card while the `.mmtl` load
//! runs off the UI thread: 45% dim over the content and title strip,
//! a 22px centered "Opening project..." headline, and an 11px
//! top-left status line cycling five stages every 1.2s (unpacking,
//! parsing, decoding, hydrating, almost there; a "creating" status
//! swaps in the create stages and a failed status paints warning
//! yellow). The GPUI port shipped without the overlay: the tab
//! opened and the empty editor rendered until the load swapped its
//! content in, so a slow open looked like an empty project.
//!
//! This module renders the missing surface from the active tab
//! model's load state (features/project/model.rs, set by
//! features/project/io.rs `spawn_load`). The shell layers it over the
//! content area; the title strip is dimmed but stays interactive,
//! matching the Iced split where tab drag/clicks passed through.
//! The card uses `.occlude()` so pointer input cannot reach the
//! empty editor underneath.
//!
//! The screenshot blur behind the Iced card is the recorded
//! ADR-0001 D1 residual (audit section 4), so this port keeps the
//! plain 45% scrim.

use std::time::Duration;

use gpui_kit::component::TITLE_BAR_HEIGHT;
// Explicit imports only (no `gpui_kit::*` glob): the glob brings
// gpui's `test` attribute macro into scope, which shadows the builtin
// `#[test]` on the pure tests below (platform/errors.rs precedent).
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div,
};

use super::theme::{
    panel_bg, panel_border, panel_text, splash_dim, splash_status_text, splash_warning,
};

/// Debug selector wrapping the splash card.
pub(crate) const SPLASH_CARD_SELECTOR: &str = "shell-open-splash-card";
/// Debug selector wrapping the cycling status line.
pub(crate) const SPLASH_STATUS_SELECTOR: &str = "shell-open-splash-status";
/// Debug selector wrapping the blocking content scrim.
pub(crate) const SPLASH_SCRIM_SELECTOR: &str = "shell-open-splash-scrim";

const HEADLINE: &str = "Opening project\u{2026}";
/// Iced `splash_status` loop: 6s split into five 1.2s stages.
const LOOP_SECONDS: f32 = 6.0;
const STAGE_SECONDS: f32 = 1.2;
const STAGES: usize = 5;
/// Legacy `scale::s` base font size; card geometry scales with the
/// app zoom through `window.rem_size()`.
const BASE_FONT_SIZE: f32 = 12.0;

/// Legacy `scale::s(base)` at the window's current rem size.
fn scaled(rem: Pixels, base: f32) -> Pixels {
    rem * (base / BASE_FONT_SIZE)
}

/// One status line in the legacy 6s cycle (`splash_status` parity).
/// `is_creating` swaps the open stages for the New Project create
/// stages; a failed status is rendered verbatim by the caller, not
/// through this helper.
pub(crate) fn splash_status(phase: f32, is_creating: bool) -> &'static str {
    // Round to whole milliseconds before splitting the loop: f32
    // stores 3.6 as 3.5999999, so a raw division would call the
    // fourth stage the third one. The animation feeds exact step
    // fractions (0, 1/5, ...), which land cleanly after rounding.
    let phase_ms = (phase.rem_euclid(LOOP_SECONDS) * 1000.0).round() as u32;
    let idx = ((phase_ms / (STAGE_SECONDS * 1000.0) as u32) as usize).min(STAGES - 1);
    if is_creating {
        match idx {
            0 => "Collecting sources\u{2026}",
            1 => "Laying out pages\u{2026}",
            2 => "Writing archive\u{2026}",
            3 => "Finalizing project\u{2026}",
            _ => "Almost there\u{2026}",
        }
    } else {
        match idx {
            0 => "Unpacking archive\u{2026}",
            1 => "Parsing manifest\u{2026}",
            2 => "Decoding pages\u{2026}",
            3 => "Hydrating workspace\u{2026}",
            _ => "Almost there\u{2026}",
        }
    }
}

/// Whether a status line reports a failure (legacy lowercase
/// `failed`/`error` check; the failed text paints warning yellow).
pub(crate) fn splash_failed(status: &str) -> bool {
    let lower = status.to_lowercase();
    lower.contains("failed") || lower.contains("error")
}

/// Whether a status line belongs to a New Project creation (legacy
/// lowercase `creating` check). Failures take precedence and render
/// their own verbose text.
pub(crate) fn splash_creating(status: &str) -> bool {
    status.to_lowercase().contains("creating")
}

/// The blocking project-open splash for one tab load. Value-like:
/// the shell builds it from the active model's status + load
/// generation each frame and only while that model is loading.
#[derive(IntoElement)]
pub(crate) struct OpenSplash {
    status: SharedString,
    /// Keys the status animation so every new open restarts the
    /// cycle at "Unpacking archive...".
    generation: u64,
}

impl OpenSplash {
    pub(crate) fn new(status: SharedString, generation: u64) -> Self {
        Self { status, generation }
    }
}

impl RenderOnce for OpenSplash {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let rem = window.rem_size();

        let status = self.status;
        let generation = self.generation;
        let failed = splash_failed(&status);
        let creating = !failed && splash_creating(&status);
        let status_color = if failed {
            splash_warning()
        } else {
            splash_status_text()
        };

        let status_row: AnyElement = if failed {
            div()
                .debug_selector(|| SPLASH_STATUS_SELECTOR.to_string())
                .text_size(scaled(rem, 11.0))
                .text_color(status_color)
                .child(status.clone())
                .into_any_element()
        } else {
            div()
                .debug_selector(|| SPLASH_STATUS_SELECTOR.to_string())
                .text_size(scaled(rem, 11.0))
                .text_color(status_color)
                .with_animation(
                    ("shell-open-splash-status", generation),
                    Animation::new(Duration::from_secs(6))
                        .repeat()
                        .with_steps(STAGES),
                    move |row, progress| {
                        row.child(splash_status(progress * LOOP_SECONDS, creating))
                    },
                )
                .into_any_element()
        };

        let card = div()
            .debug_selector(|| SPLASH_CARD_SELECTOR.to_string())
            .w(scaled(rem, 520.0))
            .h(scaled(rem, 280.0))
            .p(scaled(rem, 18.0))
            .flex()
            .flex_col()
            .gap(scaled(rem, 8.0))
            .rounded(scaled(rem, 16.0))
            .border_1()
            .border_color(panel_border())
            .bg(panel_bg())
            .child(status_row)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(scaled(rem, 22.0))
                            .text_color(panel_text())
                            .child(HEADLINE),
                    ),
            );

        // Full-window layer. The title strip gets the same dim but no
        // hitbox, so the tab bar stays draggable/clickable exactly as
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
                    .debug_selector(|| SPLASH_SCRIM_SELECTOR.to_string())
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
    fn status_cycles_legacy_stages_in_both_modes() {
        let opening = [
            splash_status(0.0, false),
            splash_status(1.2, false),
            splash_status(2.4, false),
            splash_status(3.6, false),
            splash_status(4.8, false),
        ];
        assert_eq!(
            opening,
            [
                "Unpacking archive\u{2026}",
                "Parsing manifest\u{2026}",
                "Decoding pages\u{2026}",
                "Hydrating workspace\u{2026}",
                "Almost there\u{2026}",
            ]
        );
        // 6s loop wraps; the last slice of the loop is "Almost there".
        assert_eq!(splash_status(6.0, false), opening[0]);
        assert_eq!(splash_status(5.9, false), opening[4]);
        assert_eq!(splash_status(-1.0, false), opening[4]);

        let creating = [
            splash_status(0.0, true),
            splash_status(1.2, true),
            splash_status(2.4, true),
            splash_status(3.6, true),
            splash_status(4.8, true),
        ];
        assert_eq!(
            creating,
            [
                "Collecting sources\u{2026}",
                "Laying out pages\u{2026}",
                "Writing archive\u{2026}",
                "Finalizing project\u{2026}",
                "Almost there\u{2026}",
            ]
        );
    }

    #[test]
    fn status_flags_are_case_insensitive() {
        assert!(splash_failed("Load failed: bad zip"));
        assert!(splash_failed("Couldn't open the project: ERROR"));
        assert!(!splash_failed("Loading chapter.mmtl..."));
        assert!(splash_creating("Creating chapter.mmtl..."));
        assert!(!splash_creating("Loading chapter.mmtl..."));
    }
}
