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
//! This module owns only the bar content: the application title, a
//! menu placeholder, and the Settings button (P3-06, #109) that opens
//! the Root-hosted SettingsView dialog. Real menus arrive with the
//! menu-bar issue this one blocks; the menu placeholder stays a
//! disabled button so it reads as chrome in place without offering
//! behavior that does not exist yet. The Settings button is live
//! chrome, not a placeholder: its click handler and tracked focus
//! handle come from the shell, which owns opening the dialog and
//! restoring focus to this button on close.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, IconName, TitleBar};
use gpui_kit::*;

/// Debug selector for the title-bar content row, used by the shell chrome
/// visual test to prove the custom bar is drawn before anything else.
pub(crate) const TITLE_BAR_CONTENT_SELECTOR: &str = "shell-title-bar-content";

/// Stable id of the Settings button that opens the settings dialog.
pub(crate) const SETTINGS_BUTTON_ID: &str = "shell-settings";
/// Debug selector wrapping the Settings button, used by the shell
/// settings test to click the invoking control.
pub(crate) const SETTINGS_BUTTON_SELECTOR: &str = "shell-settings-button";

/// The custom title bar content: application title, menu
/// placeholder, and the Settings button.
///
/// Value-like (RenderOnce): the shell passes the retained title string,
/// the Settings button's tracked focus handle, and the open-settings
/// click handler each frame and discards this value, per the coding
/// guides ownership split. Dragging, double-click maximize, and the
/// caption buttons are the kit TitleBar own behavior, not reimplemented
/// here. The shell owns the dialog lifecycle; this bar only reports
/// the Settings click (the tab-bar handler pattern in tab_bar.rs).
#[derive(IntoElement)]
pub(crate) struct ShellTitleBar {
    title: SharedString,
    settings_focus: FocusHandle,
    on_settings_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl ShellTitleBar {
    pub(crate) fn new(title: SharedString, settings_focus: FocusHandle) -> Self {
        Self {
            title,
            settings_focus,
            on_settings_click: None,
        }
    }

    /// Handler for the Settings button: the shell opens the
    /// settings dialog with this button as the invoking control
    /// (its tracked focus handle), so close restores focus here.
    pub(crate) fn on_settings_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_settings_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ShellTitleBar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // Settings invoking control: tracked on the shell-owned
        // focus handle so the Dialog layer can restore focus to
        // this button on close (P3-06); the click handler is the
        // shell's open path, absent only in isolated renders.
        let mut settings = Button::new(SETTINGS_BUTTON_ID)
            .label("Settings")
            .ghost()
            .small()
            .track_focus(&self.settings_focus);
        if let Some(handler) = self.on_settings_click.clone() {
            settings = settings.on_click(move |event, window, cx| handler(event, window, cx));
        }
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
                )
                .child(
                    div()
                        .debug_selector(|| SETTINGS_BUTTON_SELECTOR.to_string())
                        .child(settings),
                ),
        )
    }
}
