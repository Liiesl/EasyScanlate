//! Onboarding placeholder view (issue #93, plan section 4.3:
//! onboarding incomplete gates the shell on this view).
//!
//! This is a placeholder only: the real onboarding wizard is
//! P3-15 (#118). The view is a RenderOnce value (guide:
//! coding-guides "Use RenderOnce for value-like elements"): it
//! owns no retained state, no download progress, and no model,
//! so there is no Entity lifecycle to keep. The shell constructs
//! a fresh value each render while the gate is incomplete and
//! discards it; completing the wizard is the later issue's job,
//! after which the stored settings flag flips and the shell
//! gate stops dispatching here.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// Placeholder heading.
const TITLE: &str = "Onboarding";
/// Detail copy until the real wizard lands (#118).
const DETAIL: &str = "First-run setup arrives in a later issue.";

/// Onboarding placeholder shown while the settings store reports
/// onboarding incomplete. See the module docs.
#[derive(Default, IntoElement)]
pub(crate) struct OnboardingPlaceholder;

impl OnboardingPlaceholder {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for OnboardingPlaceholder {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(TITLE)
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(DETAIL),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{DETAIL, TITLE};

    #[test]
    fn placeholder_copy_is_stable() {
        // Pin the placeholder copy #118 replaces wholesale.
        assert_eq!(TITLE, "Onboarding");
        assert_eq!(DETAIL, "First-run setup arrives in a later issue.");
    }
}
