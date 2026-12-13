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
//! The bar's content is the legacy Iced tab strip: the pinned
//! `easyscanlate` Home tab, the document tabs and the New Tab button
//! all sit in the same 34px row as the caption buttons (see
//! tab_bar.rs), with the Settings gear at the end of the strip. The
//! separate second chrome row the first port rendered is gone.
//!
//! This module owns only the bar composition: the tab strip is passed
//! in by the shell as an element (it owns the selection and click
//! handlers), and the Settings button reports its click through the
//! handler the shell supplies. The shell owns the dialog lifecycle and
//! restoring focus to this button on close.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{IconName, TitleBar};
use gpui_kit::*;

/// Debug selector for the title-bar content row, used by the shell chrome
/// visual test to prove the custom bar is drawn before anything else.
pub(crate) const TITLE_BAR_CONTENT_SELECTOR: &str = "shell-title-bar-content";

/// Stable id of the Settings button that opens the settings dialog.
pub(crate) const SETTINGS_BUTTON_ID: &str = "shell-settings";
/// Debug selector wrapping the Settings button, used by the shell
/// settings test to click the invoking control.
pub(crate) const SETTINGS_BUTTON_SELECTOR: &str = "shell-settings-button";

/// The custom title bar content: the tab strip plus the Settings button.
///
/// Value-like (RenderOnce): the shell passes the retained tab strip
/// element, the Settings button's tracked focus handle, and the
/// open-settings click handler each frame and discards this value, per
/// the coding guides ownership split. Dragging, double-click maximize,
/// and the caption buttons are the kit TitleBar own behavior, not
/// reimplemented here.
#[derive(IntoElement)]
pub(crate) struct ShellTitleBar {
    tabs: Option<AnyElement>,
    settings: bool,
    settings_focus: FocusHandle,
    on_settings_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl ShellTitleBar {
    pub(crate) fn new(settings_focus: FocusHandle) -> Self {
        Self {
            tabs: None,
            settings: true,
            settings_focus,
            on_settings_click: None,
        }
    }

    /// The tab strip rendered inside the bar: Home tab, document tabs,
    /// and the New Tab button (ShellTabBar).
    pub(crate) fn tabs(mut self, tabs: impl IntoElement) -> Self {
        self.tabs = Some(tabs.into_any_element());
        self
    }

    /// Whether the bar draws the Settings button (default true). The
    /// onboarding gate turns it off with the strip (SH-09): Iced's
    /// frame passed no title content while setup was mandatory, and
    /// the gear sits at the end of the strip row rather than in the
    /// frame's own chrome.
    pub(crate) fn settings(mut self, settings: bool) -> Self {
        self.settings = settings;
        self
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
        // shell's open path, absent only in isolated renders. The
        // button is hidden with the strip while the onboarding gate
        // blocks (SH-09, see `Self::settings`).
        let settings = self.settings.then(|| {
            let mut settings = Button::new(SETTINGS_BUTTON_ID)
                .icon(IconName::Settings)
                .tooltip("Settings")
                .ghost()
                .small()
                .track_focus(&self.settings_focus);
            if let Some(handler) = self.on_settings_click.clone() {
                settings = settings.on_click(move |event, window, cx| handler(event, window, cx));
            }
            div()
                .flex_shrink_0()
                .debug_selector(|| SETTINGS_BUTTON_SELECTOR.to_string())
                .child(settings)
        });

        let mut content = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .min_w_0()
            .h_full()
            .debug_selector(|| TITLE_BAR_CONTENT_SELECTOR.to_string());
        if let Some(tabs) = self.tabs {
            content = content.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(tabs),
            );
        } else {
            // No strip (onboarding gate, ON-02): the row stays an empty
            // band, so a Settings button that is shown keeps its
            // end-of-bar position instead of moving to the start.
            content = content.child(div().flex_1());
        }
        if let Some(settings) = settings {
            content = content.child(settings);
        }

        // SH-05 / #326: Iced's palette background is transparent, so
        // the window aurora shows through the title strip. The kit
        // TitleBar paints its own opaque title-bar gradient and a 1px
        // bottom border over the top 34px; clear both the way the
        // editor dock skin clears its chrome frames, leaving the aurora
        // backdrop visible behind the bar and its tabs.
        TitleBar::new()
            .bg(transparent_black())
            .border_color(transparent_black())
            .child(content)
    }
}
