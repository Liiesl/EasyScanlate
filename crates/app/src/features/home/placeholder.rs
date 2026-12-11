//! Home placeholder view (issue #93, plan section 4.3: onboarding
//! complete and no project selected renders Home).
//!
//! This is a placeholder only: the real HomeView (project list /
//! recents) is P3-01 (#104) and the New Project dialog is #106.
//! The view is a RenderOnce value (guide: coding-guides "Use
//! RenderOnce for value-like elements"): it owns no retained state
//! and no model, so there is no Entity lifecycle to keep and no
//! mutation to notify after. The shell constructs a fresh value
//! each render and discards it.
//!
//! Empty state: with no project list yet, the placeholder shows
//! the empty-state copy and a New Project button. The button is
//! wired to a stub for now - it pushes a notification through the
//! window's single Root host (the same host real features use via
//! the window), so the click path, focus, and accessibility the
//! kit Button supplies are exercised end to end. The dialog
//! issue swaps the notification for the real dialog without
//! changing the shell's composition.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

/// Placeholder heading.
const TITLE: &str = "Home";
/// Empty-state copy shown when no project is active.
const EMPTY_STATE: &str = "No projects yet. Create a project to get started.";
/// New Project button label.
const NEW_PROJECT_LABEL: &str = "New Project";
/// Stable element id for the New Project button (identity, not label).
const NEW_PROJECT_BUTTON_ID: &str = "home-new-project";
/// Stub feedback until the New Project dialog lands (#106).
const NEW_PROJECT_STUB_MESSAGE: &str = "New Project dialog arrives in a later issue.";

/// Home placeholder: empty state plus the New Project stub button.
/// See the module docs for the stub contract.
#[derive(Default, IntoElement)]
pub(crate) struct HomePlaceholder;

impl HomePlaceholder {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for HomePlaceholder {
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
                            .child(EMPTY_STATE),
                    )
                    .child(
                        Button::new(NEW_PROJECT_BUTTON_ID)
                            .label(NEW_PROJECT_LABEL)
                            .on_click(|_event, window, cx| {
                                window.push_notification(NEW_PROJECT_STUB_MESSAGE, cx);
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EMPTY_STATE, NEW_PROJECT_BUTTON_ID, NEW_PROJECT_LABEL, NEW_PROJECT_STUB_MESSAGE, TITLE,
    };

    #[test]
    fn placeholder_copy_and_button_identity_are_stable() {
        // The empty-state copy, button label, and button element id are
        // the placeholder contract #104 replaces wholesale; pin them so
        // a copy edit is a deliberate change, not drift.
        assert_eq!(TITLE, "Home");
        assert_eq!(EMPTY_STATE, "No projects yet. Create a project to get started.");
        assert_eq!(NEW_PROJECT_LABEL, "New Project");
        assert_eq!(NEW_PROJECT_BUTTON_ID, "home-new-project");
        assert_eq!(
            NEW_PROJECT_STUB_MESSAGE,
            "New Project dialog arrives in a later issue."
        );
    }
}
