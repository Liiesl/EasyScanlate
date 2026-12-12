//! The Results panel's translating indicator (P8 visual
//! RES-02, #381): the legacy Iced `LoadingBar` appended under
//! the entry list while a translation run is in flight
//! (`ui/src/panel/results.rs:779-781`, `ui/src/loading_bar.rs`).
//!
//! Iced paints a 4px bar whose shape follows the 3s
//! `snap-asym` keyframes and whose fill fades from the
//! transparent void edge to the aurora accent core. GPUI
//! backgrounds take a two-stop linear gradient, so the bar is
//! two halves (edge -> core -> transparent edge) inside the
//! same animated extent; the keyframe curve is ported verbatim
//! (CSS cubic-bezier ease per segment). `Animation` already
//! honours the OS reduce-motion preference, so the explicit
//! static fallback keeps a centered segment visible when
//! frames are disabled.
//!
//! The element is decorative: the panel also gates the
//! Translate/Retranslate controls on the same run state, so
//! motion is never the only signal.

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// Debug selector for the translating bar.
pub(crate) const TRANSLATE_LOADING_BAR_SELECTOR: &str = "results-translate-loading";

/// Geometry of the iced `snap-asym` keyframes: the bar's
/// extent as (left, right) fractions of the track at `phase`
/// seconds (legacy `loading_bar::snap_asym`).
pub(crate) fn snap_asym(phase: f32) -> (f32, f32) {
    let t = phase.rem_euclid(3.0);
    if t < 0.45 {
        let e = ease_in_out(t / 0.45);
        (0.0, lerp(0.95, 0.0, e))
    } else if t < 1.50 {
        let e = ease_in_out((t - 0.45) / 1.05);
        (lerp(0.0, 0.95, e), 0.0)
    } else if t < 1.95 {
        let e = ease_in_out((t - 1.50) / 0.45);
        (lerp(0.95, 0.0, e), 0.0)
    } else {
        let e = ease_in_out((t - 1.95) / 1.05);
        (0.0, lerp(0.0, 0.95, e))
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn bezier_x(p1x: f32, p2x: f32, t: f32) -> f32 {
    let o = 1.0 - t;
    3.0 * o * o * t * p1x + 3.0 * o * t * t * p2x + t * t * t
}

fn bezier_dx(p1x: f32, p2x: f32, t: f32) -> f32 {
    let o = 1.0 - t;
    3.0 * o * (1.0 - 3.0 * t) * p1x + 3.0 * t * (2.0 - 3.0 * t) * p2x + 3.0 * t * t
}

fn bezier_y(p1y: f32, p2y: f32, t: f32) -> f32 {
    let o = 1.0 - t;
    3.0 * o * o * t * p1y + 3.0 * o * t * t * p2y + t * t * t
}

/// CSS `cubic-bezier(0.42, 0, 0.58, 1)` eased value, solved
/// for x = time with Newton iterations like the Iced port.
fn cubic_bezier(p1x: f32, p1y: f32, p2x: f32, p2y: f32, time: f32) -> f32 {
    let mut t = time;
    for _ in 0..8 {
        let x = bezier_x(p1x, p2x, t) - time;
        let dx = bezier_dx(p1x, p2x, t);
        if dx.abs() < 0.0001 {
            break;
        }
        t = (t - x / dx).clamp(0.0, 1.0);
    }
    bezier_y(p1y, p2y, t)
}

fn ease_in_out(t: f32) -> f32 {
    cubic_bezier(0.42, 0.0, 0.58, 1.0, t)
}

/// The 4px translating bar (legacy `LoadingBar::view` without a
/// label). Built value-like each frame; the animation owns its
/// own frame scheduling.
#[derive(IntoElement)]
pub(crate) struct TranslateLoadingBar {
    core: Hsla,
}

impl TranslateLoadingBar {
    pub(crate) fn new(core: Hsla) -> Self {
        Self { core }
    }
}

impl RenderOnce for TranslateLoadingBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let core = self.core;
        let segment = move || {
            let edge = core.opacity(0.0);
            div()
                .flex()
                .size_full()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(edge, 0.0),
                            linear_color_stop(core, 1.0),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(core, 0.0),
                            linear_color_stop(edge, 1.0),
                        )),
                )
        };
        // Repeating animations render their start state under
        // reduce motion; a thin left sliver is not a useful
        // static signal, so use the centered segment instead.
        let extent = if cx.reduce_motion() {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(0.325))
                .right(relative(0.325))
                .child(segment())
                .into_any_element()
        } else {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .child(segment())
                .with_animation(
                    "results-translate-loading",
                    Animation::new(Duration::from_secs(3)).repeat(),
                    move |this, delta| {
                        let (left, right) = snap_asym(delta * 3.0);
                        this.left(relative(left)).right(relative(right))
                    },
                )
                .into_any_element()
        };
        div()
            .debug_selector(|| TRANSLATE_LOADING_BAR_SELECTOR.to_string())
            .relative()
            .h(px(4.0))
            .w_full()
            .rounded(px(2.0))
            .overflow_hidden()
            .child(extent)
    }
}

#[cfg(test)]
mod tests {
    use super::snap_asym;

    #[test]
    fn snap_asym_ports_the_iced_keyframes() {
        assert_eq!(snap_asym(0.0), (0.0, 0.95));
        assert_eq!(snap_asym(0.45), (0.0, 0.0));
        assert_eq!(snap_asym(1.50), (0.95, 0.0));
        assert_eq!(snap_asym(1.95), (0.0, 0.0));
        // The 3s loop wraps; the phase outside the cycle is
        // normalized like the legacy rem_euclid.
        assert_eq!(snap_asym(3.0), (0.0, 0.95));
        let (left, right) = snap_asym(0.225);
        assert_eq!(left, 0.0);
        assert!(right > 0.0 && right < 0.95, "mid-stretch extent: {right}");
    }
}
