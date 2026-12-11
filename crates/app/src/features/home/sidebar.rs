//! Home sidebar: Recent navigation plus the collapsible Series group
//! (issue #104, plan section 8.4).
//!
//! Built from the kit `Sidebar` (guide: component/sidebar.md): one
//! `SidebarGroup` for the Recent filter and, when any series exists,
//! one for the series filters. The Series group collapse is owned by
//! HomeView's retained state (session-only, exactly like the legacy
//! `home_series_collapsed` flag): the group header suffix chevron
//! toggles it, and this view renders the series items only while the
//! group is expanded. The persisted per-series `collapsed` set in
//! `series.toml` stays untouched (settings series docs: the sidebar
//! collapses the group as a whole now).
//!
//! Stable identity: the Recent item and every series item carry a
//! domain id (`RECENT_ITEM_ID`, `series_item_id(name)`) instead of a
//! position, so kit keyboard focus stays on the same filter when a
//! refresh inserts or reorders series. The series id derives from the
//! name - the series' identity in the settings index - never a label
//! translation or a row index (guide: "Stable identity").
//!
//! This is a `RenderOnce` value: HomeView owns the selection and the
//! collapse flag, passes the current snapshot-derived lists plus
//! intent handlers in, and discards the value after the frame. The
//! handlers report intent only (`on_select_recent`, and so on); they
//! own no second copy of the selection (guide: controlled values).
//!
//! The footer carries the sidebar's New Project button (legacy
//! placement). Its handler seam is HomeView's `request_new_project`;
//! the real dialog (`NewProjectDialog`, #106) swaps in there when it
//! lands on main - this module builds no parallel dialog.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{IconName};
use gpui_kit::*;

use super::home_view::HomeSelection;

/// Stable id of the kit Sidebar element.
pub(crate) const SIDEBAR_ID: &str = "home-sidebar";
/// Stable id of the Recent filter item.
pub(crate) const RECENT_ITEM_ID: &str = "home-nav-recent";
/// Stable id of the Series group toggle chevron button.
pub(crate) const SERIES_TOGGLE_ID: &str = "home-series-toggle";
/// Stable id of the footer New Project button. Same id the P1-08
/// Home placeholder used, so the control keeps its identity when
/// the placeholder is replaced by this view.
pub(crate) const NEW_PROJECT_BUTTON_ID: &str = "home-new-project";
/// New Project button label (legacy wording).
pub(crate) const NEW_PROJECT_LABEL: &str = "New Project";

/// Stable `SidebarMenuItem` id for one series filter, derived from
/// the series name (its identity in the settings index).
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
///
/// Series items arrive as `(name, handler)` pairs: HomeView builds
/// one click handler per series (each capturing its name), the
/// same per-row handler shape the project rows use.
#[derive(IntoElement)]
pub(crate) struct HomeSidebar {
    recent_count: usize,
    series_items: Vec<(SharedString, SidebarClickHandler)>,
    selection: HomeSelection,
    series_collapsed: bool,
    series_group_focused: bool,
    on_select_recent: SidebarClickHandler,
    on_toggle_series: SidebarClickHandler,
    on_new_project: SidebarClickHandler,
}

impl HomeSidebar {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        recent_count: usize,
        series_items: Vec<(SharedString, SidebarClickHandler)>,
        selection: HomeSelection,
        series_collapsed: bool,
        series_group_focused: bool,
        on_select_recent: SidebarClickHandler,
        on_toggle_series: SidebarClickHandler,
        on_new_project: SidebarClickHandler,
    ) -> Self {
        Self {
            recent_count,
            series_items,
            selection,
            series_collapsed,
            series_group_focused,
            on_select_recent,
            on_toggle_series,
            on_new_project,
        }
    }
}

impl RenderOnce for HomeSidebar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let recent_handler = self.on_select_recent.clone();
        let recent_item = SidebarMenuItem::new(recent_label(self.recent_count))
            .id(RECENT_ITEM_ID)
            .active(matches!(self.selection, HomeSelection::Recent))
            .on_click(move |event, window, cx| recent_handler(event, window, cx));

        // The sidebar body never collapses to icons in Home: the
        // whole panel is the point. `collapsible(false)` keeps the
        // expanded width regardless of any toggle state.
        let mut sidebar = Sidebar::new(SIDEBAR_ID)
            .collapsible(false)
            .child(
                SidebarGroup::new("Home")
                    .child(SidebarMenu::new().child(recent_item)),
            );

        // Series group: present only when at least one series name
        // exists (legacy parity). The header suffix chevron toggles
        // the group; the items render only while expanded.
        if !self.series_items.is_empty() {
            let mut series_menu = SidebarMenu::new();
            if !self.series_collapsed {
                for (name, item_handler) in &self.series_items {
                    let handler = item_handler.clone();
                    series_menu = series_menu.child(
                        SidebarMenuItem::new(name.clone())
                            .id(series_item_id(name))
                            .active(matches!(&self.selection, HomeSelection::Series(selected) if selected == name))
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    );
                }
            }
            let toggle_handler = self.on_toggle_series.clone();
            let series_collapsed = self.series_collapsed;
            let series_group_focused = self.series_group_focused;
            sidebar = sidebar.child(
                SidebarGroup::new("Series")
                    .suffix(move |_window, _cx| {
                        let handler = toggle_handler.clone();
                        // Built per call inside the Fn suffix: IconName
                        // is not Copy, so it cannot be captured by move.
                        let toggle_icon = if series_collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        };
                        // The focused Series-group stop (keyboard
                        // traversal, #105) reads as a primary button;
                        // at rest the chevron stays ghosted.
                        let toggle = Button::new(SERIES_TOGGLE_ID).xsmall();
                        let toggle = if series_group_focused {
                            toggle.primary()
                        } else {
                            toggle.ghost()
                        };
                        toggle
                            .icon(toggle_icon)
                            .on_click(move |event, window, cx| handler(event, window, cx))
                    })
                    .child(series_menu),
            );
        }

        let new_project_handler = self.on_new_project.clone();
        sidebar.footer(
            Button::new(NEW_PROJECT_BUTTON_ID)
                .label(NEW_PROJECT_LABEL)
                .icon(IconName::Plus)
                .flex_1()
                .on_click(move |event, window, cx| new_project_handler(event, window, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NEW_PROJECT_BUTTON_ID, NEW_PROJECT_LABEL, RECENT_ITEM_ID, SIDEBAR_ID, SERIES_TOGGLE_ID,
        recent_label, series_item_id,
    };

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
    }
}