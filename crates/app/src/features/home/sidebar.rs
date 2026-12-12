//! Home sidebar: Recent navigation plus the collapsible Series group
//! (issue #104, plan section 8.4).
//!
//! Rendered as the legacy Iced panel: a rounded, translucent slate card
//! inset from the window edge, with a Recent nav pill, the collapsible
//! Series group (chevron before the label, series names below), and the
//! footer action stack (New Project, then Open Project + settings).
//! The kit `Sidebar` is deliberately not used here: its own padding,
//! group headers and footer placement cannot reproduce the legacy card
//! without fighting the component's internal layout.
//!
//! Stable identity: the Recent item and every series item carry a
//! domain id (`RECENT_ITEM_ID`, `series_item_id(name)`) instead of a
//! position, so focus and tests stay on the same filter when a refresh
//! inserts or reorders series. The series id derives from the name -
//! the series' identity in the settings index - never a label
//! translation or a row index (guide: "Stable identity").
//!
//! This is a `RenderOnce` value: HomeView owns the selection and the
//! collapse flag, passes the current snapshot-derived lists plus
//! intent handlers in, and discards the value after the frame. The
//! handlers report intent only (`on_select_recent`, and so on); they
//! own no second copy of the selection (guide: controlled values).

use std::rc::Rc;

use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::*;

use super::home_view::HomeSelection;
use crate::shell::scale::{self, TEXT_NAV};
use crate::shell::theme::{
    panel_bg, panel_hover, panel_muted, panel_pressed, panel_text, row_hover, selected_bg,
};

/// Stable id of the sidebar card.
pub(crate) const SIDEBAR_ID: &str = "home-sidebar";
/// Stable id of the Recent filter item.
pub(crate) const RECENT_ITEM_ID: &str = "home-nav-recent";
/// Stable id of the Series group toggle row.
pub(crate) const SERIES_TOGGLE_ID: &str = "home-series-toggle";
/// Stable id of the footer New Project button. Same id the P1-08
/// Home placeholder used, so the control keeps its identity when
/// the placeholder is replaced by this view.
pub(crate) const NEW_PROJECT_BUTTON_ID: &str = "home-new-project";
/// New Project button label (legacy wording).
pub(crate) const NEW_PROJECT_LABEL: &str = "New Project";
/// Stable id of the footer Open Project button (issue #252).
pub(crate) const OPEN_PROJECT_BUTTON_ID: &str = "home-open-project";
/// Open Project button label (legacy wording).
pub(crate) const OPEN_PROJECT_LABEL: &str = "Open Project";

/// Sidebar width / card geometry, matching the legacy Iced values
/// through scale::s so the card and its text follow ui_font_size (P8 TH-01).
const SIDEBAR_WIDTH: Rems = scale::s(200.);
const PANEL_RADIUS: Rems = scale::s(12.);
const PANEL_PADDING: Rems = scale::s(12.);
const NAV_GAP: Rems = scale::s(4.);
const NAV_ITEM_RADIUS: Rems = scale::s(4.);
const NAV_ITEM_PADDING_X: Rems = scale::s(10.);
const NAV_ITEM_PADDING_Y: Rems = scale::s(8.);
const NAV_TEXT_SIZE: Rems = scale::s(TEXT_NAV);
const FOOTER_GAP: Rems = scale::s(8.);
const FOOTER_BUTTON_RADIUS: Rems = scale::s(4.);
const FOOTER_BUTTON_PADDING: Rems = scale::s(12.);
const GEAR_BUTTON_SIZE: Rems = scale::s(36.);

/// Stable navigation id for one series filter, derived from the
/// series name (its identity in the settings index).
pub(crate) fn series_item_id(name: &str) -> SharedString {
    SharedString::from(format!("home-series:{name}"))
}

/// Recent item label with the tracked count, legacy parity:
/// `Recent (3)` when projects exist, bare `Recent` otherwise.
pub(crate) fn recent_label(recent_count: usize) -> SharedString {
    if recent_count > 0 {
        SharedString::from(format!("Recent ({recent_count})"))
    } else {
        "Recent".into()
    }
}

/// Intent handler for a plain sidebar click (Recent, toggle, footer).
pub(crate) type SidebarClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Home sidebar value: snapshot-derived lists and selection in,
/// intent handlers out. See the module docs for ownership.
#[derive(IntoElement)]
pub(crate) struct HomeSidebar {
    recent_count: usize,
    series_items: Vec<(SharedString, SidebarClickHandler)>,
    selection: HomeSelection,
    series_collapsed: bool,
    series_group_focused: bool,
    new_project_focus: FocusHandle,
    scroll_handle: ScrollHandle,
    on_select_recent: SidebarClickHandler,
    on_toggle_series: SidebarClickHandler,
    on_new_project: SidebarClickHandler,
    on_open_project: SidebarClickHandler,
    on_settings: SidebarClickHandler,
}

impl HomeSidebar {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        recent_count: usize,
        series_items: Vec<(SharedString, SidebarClickHandler)>,
        selection: HomeSelection,
        series_collapsed: bool,
        series_group_focused: bool,
        new_project_focus: FocusHandle,
        scroll_handle: ScrollHandle,
        on_select_recent: SidebarClickHandler,
        on_toggle_series: SidebarClickHandler,
        on_new_project: SidebarClickHandler,
        on_open_project: SidebarClickHandler,
        on_settings: SidebarClickHandler,
    ) -> Self {
        Self {
            recent_count,
            series_items,
            selection,
            series_collapsed,
            series_group_focused,
            new_project_focus,
            scroll_handle,
            on_select_recent,
            on_toggle_series,
            on_new_project,
            on_open_project,
            on_settings,
        }
    }
}

/// One navigation row: padded, rounded, selected slate fill, hover
/// lightening. The label owns no state; HomeView supplies the intent.
fn nav_item(
    id: impl Into<ElementId>,
    label: SharedString,
    selected: bool,
    handler: SidebarClickHandler,
) -> impl IntoElement {
    let mut item = div()
        .id(id)
        .w_full()
        .px(NAV_ITEM_PADDING_X)
        .py(NAV_ITEM_PADDING_Y)
        .rounded(NAV_ITEM_RADIUS)
        .text_size(NAV_TEXT_SIZE)
        .text_color(panel_text())
        .on_click(move |event, window, cx| handler(event, window, cx));
    if selected {
        item = item.bg(selected_bg());
    } else {
        item = item.hover(|style| style.bg(row_hover()));
    }
    item.child(label)
}

/// Series group header: chevron then label, muted at rest and main text
/// on hover (legacy `group_header_style`). Keyboard focus uses the same
/// hover fill so the group is a visible focus stop.
fn series_header(
    collapsed: bool,
    focused: bool,
    rem: Pixels,
    handler: SidebarClickHandler,
) -> impl IntoElement {
    let icon = if collapsed {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };
    let text_color = if focused { panel_text() } else { panel_muted() };
    let mut header = div()
        .id(SERIES_TOGGLE_ID)
        .flex()
        .items_center()
        .gap(scale::s(4.))
        .w_full()
        .px(scale::s(8.))
        .py(scale::s(6.))
        .rounded(NAV_ITEM_RADIUS)
        .text_size(NAV_TEXT_SIZE)
        .text_color(text_color)
        .hover(|style| style.text_color(panel_text()))
        .on_click(move |event, window, cx| handler(event, window, cx))
        .child(Icon::new(icon).with_size(scale::s_px(14., rem)))
        .child(div().child("Series"));
    if focused {
        header = header.bg(row_hover());
    }
    header
}

/// Footer action: full-width panel button with an optional leading
/// icon, matching the legacy panel button style.
fn footer_button(
    id: &'static str,
    label: SharedString,
    icon: IconName,
    rem: Pixels,
    focus_handle: Option<&FocusHandle>,
    handler: SidebarClickHandler,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .items_center()
        .justify_center()
        .gap(scale::s(8.))
        .w_full()
        .px(scale::s(12.))
        .py(FOOTER_BUTTON_PADDING)
        .rounded(FOOTER_BUTTON_RADIUS)
        .bg(panel_hover())
        .text_size(NAV_TEXT_SIZE)
        .text_color(panel_text())
        .hover(|style| style.bg(panel_pressed()))
        .on_click(move |event, window, cx| handler(event, window, cx));
    if let Some(handle) = focus_handle {
        button = button.track_focus(handle);
    }
    button
        .child(Icon::new(icon).with_size(scale::s_px(14., rem)))
        .child(label)
}

impl RenderOnce for HomeSidebar {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let rem = window.rem_size();
        let recent_handler = self.on_select_recent.clone();
        let is_recent = matches!(self.selection, HomeSelection::Recent);
        let scroll_handle = self.scroll_handle.clone();

        let mut nav = div()
            .id("home-sidebar-nav")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(NAV_GAP)
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .child(nav_item(
                RECENT_ITEM_ID,
                recent_label(self.recent_count),
                is_recent,
                recent_handler,
            ));

        if !self.series_items.is_empty() {
            let toggle_handler = self.on_toggle_series.clone();
            nav = nav.child(series_header(
                self.series_collapsed,
                self.series_group_focused,
                rem,
                toggle_handler,
            ));
            if !self.series_collapsed {
                for (name, item_handler) in &self.series_items {
                    let handler = item_handler.clone();
                    let selected =
                        matches!(&self.selection, HomeSelection::Series(selected) if selected == name);
                    nav = nav.child(nav_item(
                        series_item_id(name),
                        name.clone(),
                        selected,
                        handler,
                    ));
                }
            }
        }

        let new_project_handler = self.on_new_project.clone();
        let new_project = footer_button(
            NEW_PROJECT_BUTTON_ID,
            NEW_PROJECT_LABEL.into(),
            IconName::Plus,
            rem,
            Some(&self.new_project_focus),
            new_project_handler,
        );

        let open_project_handler = self.on_open_project.clone();
        let open_project = footer_button(
            OPEN_PROJECT_BUTTON_ID,
            OPEN_PROJECT_LABEL.into(),
            IconName::FolderOpen,
            rem,
            None,
            open_project_handler,
        );

        let settings_handler = self.on_settings.clone();
        let settings = div()
            .id("home-settings")
            .flex()
            .items_center()
            .justify_center()
            .w(GEAR_BUTTON_SIZE)
            .h(GEAR_BUTTON_SIZE)
            .flex_shrink_0()
            .rounded(FOOTER_BUTTON_RADIUS)
            .bg(panel_hover())
            .text_color(panel_text())
            .hover(|style| style.bg(panel_pressed()))
            .on_click(move |event, window, cx| settings_handler(event, window, cx))
            .child(Icon::new(IconName::Settings).with_size(scale::s_px(16., rem)));

        let footer = div()
            .flex()
            .flex_col()
            .gap(FOOTER_GAP)
            .w_full()
            .child(new_project)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(FOOTER_GAP)
                    .w_full()
                    .child(div().flex_1().min_w_0().child(open_project))
                    .child(settings),
            );

        div()
            .id(SIDEBAR_ID)
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(SIDEBAR_WIDTH)
            .h_full()
            .gap(scale::s(12.))
            .p(PANEL_PADDING)
            .rounded(PANEL_RADIUS)
            .overflow_hidden()
            .bg(panel_bg())
            .child(nav)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NAV_TEXT_SIZE, NEW_PROJECT_BUTTON_ID, NEW_PROJECT_LABEL, OPEN_PROJECT_BUTTON_ID,
        OPEN_PROJECT_LABEL, RECENT_ITEM_ID, SIDEBAR_ID, SERIES_TOGGLE_ID, SIDEBAR_WIDTH,
        recent_label, series_item_id,
    };
    use crate::shell::scale;

    #[test]
    fn sidebar_geometry_follows_the_iced_scale() {
        // P8 TH-01: the Iced sidebar was scale::s(200) wide with
        // scale::s(13) navigation text; both now follow the rem anchor.
        assert_eq!(SIDEBAR_WIDTH, scale::s(200.));
        assert_eq!(NAV_TEXT_SIZE, scale::s(13.));
    }

    #[test]
    fn recent_label_includes_count_only_when_nonempty() {
        assert_eq!(recent_label(0).as_ref(), "Recent");
        assert_eq!(recent_label(3).as_ref(), "Recent (3)");
    }

    #[test]
    fn series_item_id_is_stable_and_name_based() {
        assert_eq!(series_item_id("Solo"), series_item_id("Solo"));
        assert_eq!(series_item_id("Solo").as_ref(), "home-series:Solo");
        // Case is significant in the settings index, so it is here.
        assert_ne!(series_item_id("Solo"), series_item_id("solo"));
    }

    #[test]
    fn sidebar_control_ids_are_pinned() {
        assert_eq!(SIDEBAR_ID, "home-sidebar");
        assert_eq!(RECENT_ITEM_ID, "home-nav-recent");
        assert_eq!(SERIES_TOGGLE_ID, "home-series-toggle");
        // The footer button keeps the P1-08 placeholder's identity.
        assert_eq!(NEW_PROJECT_BUTTON_ID, "home-new-project");
        assert_eq!(NEW_PROJECT_LABEL, "New Project");
        // Open Project keeps the id #269 introduced for the footer.
        assert_eq!(OPEN_PROJECT_BUTTON_ID, "home-open-project");
        assert_eq!(OPEN_PROJECT_LABEL, "Open Project");
    }
}
