//! Custom shell title bar (issue #90, plan sections 4.3/9, ADR-0001
//! P0-02/D8).
//!
//! The custom TitleBar component is the only chrome path: there is no
//! native-decorations fallback. The window is opened with
//! TitleBar::window_options() (bootstrap), so the system draws no title
//! bar of its own and this element owns the drag region; the component
//! itself draws the platform caption buttons (minimize/maximize/close on
//! Windows via WindowControlArea, traffic lights on macOS) as part of
//! its layout, so no hand-rolled window controls live here.
//!
//! This module owns only the bar content: the application title and a
//! menu placeholder. Real menus arrive with the menu-bar issue that this
//! one blocks; the placeholder is a disabled button so it reads as chrome
//! in place without offering behavior that does not exist yet.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, IconName, TitleBar};
use gpui_kit::*;

/// Debug selector for the title-bar content row, used by the shell chrome
/// visual test to prove the custom bar is drawn before anything else.
pub(crate) const TITLE_BAR_CONTENT_SELECTOR: &str = "shell-title-bar-content";

/// The custom title bar content: application title plus menu placeholder.
///
/// Value-like (RenderOnce): the shell passes the retained title string
/// each frame and discards this value, per the coding guides ownership
/// split. Dragging, double-click maximize, and the caption buttons are
/// the kit TitleBar own behavior, not reimplemented here.
#[derive(IntoElement)]
pub(crate) struct ShellTitleBar {
    title: SharedString,
}

impl ShellTitleBar {
    pub(crate) fn new(title: SharedString) -> Self {
        Self { title }
    }
}

impl RenderOnce for ShellTitleBar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .debug_selector(|| TITLE_BAR_CONTENT_SELECTOR.to_string())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(self.title))
                .child(
                    Button::new("shell-menu-placeholder")
                        .label("Menu")
                        .icon(IconName::Menu)
                        .ghost()
                        .small()
                        .disabled(true),
                ),
        )
    }
}
