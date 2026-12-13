//! Project rows for the Home list (issue #104, plan section 8.4).
//!
//! Rows are `RenderOnce` values (guide: coding-guides "Use RenderOnce
//! for value-like elements"): the Home entity owns the snapshot and
//! the selection, and each frame it hands the current row data plus
//! the selected flag to a fresh `ProjectRow`. Retained text is
//! `SharedString` (guide: "Own persistent UI text with SharedString"):
//! cloning row data for a frame does not copy the text bytes.
//!
//! Stable identity (issue #104 acceptance, guide: "Stable identity"):
//! a row's element id is derived from the `.mmtl` path via
//! `project_row_id`, never from its list position, so refreshing or
//! reordering the snapshot keeps a row's identity - and the selection
//! pointing at its path - intact.
//!
//! Cells truncate through GPUI layout (`div().truncate()` on a
//! `min_w_0()` flex child): there is no hand-rolled table measurement
//! and no text measuring. Name/Path take the flexible space; Size,
//! Series, and Last Opened keep fixed rem widths and ellipsize instead
//! of pushing the row wider (legacy `ui/src/home.rs` column parity).
//!
//! Row interaction (#105): the row reports left mouse-downs to
//! HomeView's one counting helper (single-click select,
//! double-click open), carries its own focus handle for keyboard
//! traversal, and wraps itself in the kit context menu whose
//! items dispatch the `interactions::RowAction` commands back to
//! HomeView. This module stays presentation only: it owns no
//! click state and decides nothing about what a press means.

use std::rc::Rc;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::*;

use super::home_view::HomeSelection;
use super::interactions::RowAction;
use super::series_cell::SeriesCell;
use crate::shell::theme::{
    design_rems, header_bg, panel_muted, panel_text, row_hover, selected_bg,
};

/// Column labels, mirroring the legacy Home table header.
const HEADER_NAME: &str = "Name";
const HEADER_SIZE: &str = "Size";
const HEADER_PATH: &str = "Path";
const HEADER_SERIES: &str = "Series";
const HEADER_LAST_OPENED: &str = "Last Opened";

/// Fixed column widths, legacy `ui/src/home.rs` parity (SIZE_W,
/// SERIES_W, REL_W) as rems so `ui_font_size` widens the table with
/// its text. Name and Path split the remaining width 1:2.
const SIZE_W: Rems = design_rems(80.);
const SERIES_W: Rems = design_rems(150.);
const LAST_OPENED_W: Rems = design_rems(140.);
/// Text size shared by the header and the row cells (scale::s(12)).
const TABLE_TEXT_SIZE: Rems = design_rems(12.);
/// Name cell text: Iced renders the project name at 13
/// (`ui/src/home.rs:340`) inside the 12px table (HM-04).
const NAME_TEXT_SIZE: Rems = design_rems(13.);
/// Row padding and gap (legacy row padding 10, spacing 8).
const ROW_PADDING_X: Rems = design_rems(10.);
const ROW_PADDING_Y: Rems = design_rems(10.);
const COLUMN_GAP: Rems = design_rems(8.);
const ROW_RADIUS: Rems = design_rems(6.);
const HEADER_RADIUS: Rems = design_rems(8.);
/// Table header padding: Iced's header container pads all four
/// sides by 12 (`ui/src/home.rs:624`); the port kept 12 horizontal
/// but 10 vertical (HM-04).
const HEADER_PADDING: Rems = design_rems(12.);

/// Debug selector for the project list header (the zoom gate
/// measures its text + rem paddings at two base-font sizes).
pub(crate) const HOME_LIST_HEADER_SELECTOR: &str = "home-list-header";
/// Debug selector for the header's Name cell (the HM-04 gate
/// measures the header's 12px padding against it and compares its
/// 12px line box with the row name's 13px one).
pub(crate) const HOME_HEADER_NAME_SELECTOR: &str = "home-list-header-name";
/// Debug selector for a row's Name cell (HM-04: the legacy name
/// column runs at 13px, the rest of the row at 12px).
pub(crate) const PROJECT_NAME_SELECTOR: &str = "home-row-name";

/// Empty-state copy for the Recent view (legacy wording).
pub(crate) const EMPTY_RECENTS: &str = "No recent projects. Create or open one to begin.";
/// Empty-state copy for a series view with no projects (legacy wording).
pub(crate) const EMPTY_SERIES: &str = "No projects in this series yet.";

/// Stable element id for a project row, derived from the project path.
/// The path is the identity (issue #104): two refreshes that move the
/// same project keep the same id, and different projects never share
/// one merely because they occupy the same row index.
pub(crate) fn project_row_id(path: &str) -> SharedString {
    SharedString::from(format!("home-project:{path}"))
}

/// File size of `path` as `1.2 MB` / `340 KB` / `12 B`; em dash when
/// the file cannot be statted. Resolved when the snapshot builds its
/// rows (legacy resolved it at view time), so render never stats.
pub(crate) fn file_size_display(path: &str) -> SharedString {
    match std::fs::metadata(path) {
        Ok(metadata) => SharedString::from(format_size(metadata.len())),
        Err(_) => "\u{2014}".into(),
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * KB;
    const GB: f64 = 1024.0 * MB;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// One project row's snapshot data, as retained by HomeView across
/// frames. All text is the snapshot's `SharedString`s, shared with
/// the frame's element tree. `series` is populated from the series
/// index even in the series-filtered view; the column itself is
/// hidden there (legacy parity: the filter already implies it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRowData {
    /// Absolute `.mmtl` path; the row's stable identity.
    pub path: SharedString,
    /// File stem for display (e.g. `tesies.mmtl`).
    pub name: SharedString,
    /// Preformatted file size (or the em dash when unstattable).
    pub size: SharedString,
    /// Series recorded for the path, `None` when standalone.
    pub series: Option<SharedString>,
    /// Preformatted relative last-opened text (`2 hours ago`).
    pub last_opened: SharedString,
}

/// Shared row click contract: HomeView supplies a handler per row
/// that captures the row's path and reports the intent (open,
/// remove, reveal, copy) to the entity that owns the command.
pub(crate) type RowClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Mouse-down report contract: HomeView supplies one handler per
/// row that feeds the press (with its platform click count) to
/// the shared counting helper in `interactions.rs`.
pub(crate) type RowMouseDownHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// The intent handlers HomeView hands to one row per frame. The
/// row only forwards events; every handler captures the row's
/// path and calls the HomeView method that owns the command.
pub(crate) struct ProjectRowHandlers {
    /// Left press classification (select vs. open) via the shared
    /// counting helper.
    pub on_mouse_down: RowMouseDownHandler,
    /// Context-menu Open (same command a double-click dispatches).
    pub on_open: RowClickHandler,
    /// Context-menu Remove from recents.
    pub on_remove: RowClickHandler,
    /// Context-menu Reveal in Explorer.
    pub on_reveal: RowClickHandler,
    /// Context-menu Copy path.
    pub on_copy: RowClickHandler,
}

/// A single truncating project row. Value-like: constructed from the
/// current snapshot row each render and discarded after the frame.
#[derive(IntoElement)]
pub(crate) struct ProjectRow {
    data: ProjectRowData,
    selected: bool,
    show_series: bool,
    series_cell: Option<Entity<SeriesCell>>,
    focus_handle: FocusHandle,
    handlers: ProjectRowHandlers,
}

impl ProjectRow {
    pub(crate) fn new(
        data: ProjectRowData,
        selected: bool,
        show_series: bool,
        series_cell: Option<Entity<SeriesCell>>,
        focus_handle: FocusHandle,
        handlers: ProjectRowHandlers,
    ) -> Self {
        Self {
            data,
            selected,
            show_series,
            series_cell,
            focus_handle,
            handlers,
        }
    }
}
impl RenderOnce for ProjectRow {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let secondary = panel_muted();
        let on_mouse_down = self.handlers.on_mouse_down.clone();
        let mut row = div()
            .id(project_row_id(&self.data.path))
            .track_focus(&self.focus_handle)
            .flex()
            .items_center()
            .gap(COLUMN_GAP)
            .px(ROW_PADDING_X)
            .py(ROW_PADDING_Y)
            .rounded(ROW_RADIUS)
            .text_size(TABLE_TEXT_SIZE)
            .text_color(panel_text())
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                on_mouse_down(event, window, cx)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(NAME_TEXT_SIZE)
                    .debug_selector(|| PROJECT_NAME_SELECTOR.to_string())
                    .child(self.data.name.clone()),
            )
            .child(
                div()
                    .w(SIZE_W)
                    .flex_shrink_0()
                    .truncate()
                    .text_color(secondary)
                    .child(self.data.size.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .flex_grow(2.)
                    .min_w_0()
                    .truncate()
                    .text_color(secondary)
                    .child(self.data.path.clone()),
            );
        if self.show_series {
            // The Series cell is the searchable reassignment dropdown
            // (HM-01, #333); the plain text is a fallback for callers
            // without a cell (the header keeps its label).
            let cell: AnyElement = match self.series_cell {
                Some(cell) => cell.into_any_element(),
                None => div()
                    .truncate()
                    .text_color(secondary)
                    .child(
                        self.data
                            .series
                            .clone()
                            .unwrap_or_else(|| "\u{2014}".into()),
                    )
                    .into_any_element(),
            };
            row = row.child(div().w(SERIES_W).flex_shrink_0().child(cell));
        }
        row = row.child(
            div()
                .w(LAST_OPENED_W)
                .flex_shrink_0()
                .truncate()
                .text_color(secondary)
                .child(self.data.last_opened.clone()),
        );
        if self.selected {
            row = row.bg(selected_bg());
        } else {
            row = row.hover(|style| style.bg(row_hover()));
        }
        if focused {
            // Visible keyboard focus (guide: render a visible
            // `focus_visible` state): a one-pixel ring in the panel
            // text color, readable on both the selected fill and the
            // transparent row.
            row = row.border_1().border_color(panel_text());
        }
        // Standard kit context menu (guide: compose from the
        // standard semantic component): right-click and Shift+F10
        // on the focused row open the same menu, and each item
        // dispatches its RowAction handler to HomeView.
        let on_open = self.handlers.on_open.clone();
        let on_remove = self.handlers.on_remove.clone();
        let on_reveal = self.handlers.on_reveal.clone();
        let on_copy = self.handlers.on_copy.clone();
        row.context_menu(move |menu, _window, _cx| {
            let mut menu = menu;
            for action in RowAction::all() {
                let handler = match action {
                    RowAction::Open => on_open.clone(),
                    RowAction::RemoveFromRecents => on_remove.clone(),
                    RowAction::RevealInExplorer => on_reveal.clone(),
                    RowAction::CopyPath => on_copy.clone(),
                };
                menu = menu.item(
                    PopupMenuItem::new(action.label())
                        .on_click(move |event, window, cx| handler(event, window, cx)),
                );
            }
            menu
        })
    }
}

/// The list header row: same column widths as `ProjectRow`, so the
/// labels line up with the cells without any measuring. The Series
/// column disappears in the series-filtered view, as in legacy.
#[derive(IntoElement)]
pub(crate) struct ProjectListHeader {
    show_series: bool,
}

impl ProjectListHeader {
    pub(crate) fn new(show_series: bool) -> Self {
        Self { show_series }
    }
}

impl RenderOnce for ProjectListHeader {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut header = div()
            .debug_selector(|| HOME_LIST_HEADER_SELECTOR.to_string())
            .flex()
            .items_center()
            .gap(COLUMN_GAP)
            .p(HEADER_PADDING)
            .rounded(HEADER_RADIUS)
            .bg(header_bg())
            .text_size(TABLE_TEXT_SIZE)
            .text_color(panel_text())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .debug_selector(|| HOME_HEADER_NAME_SELECTOR.to_string())
                    .child(HEADER_NAME),
            )
            .child(
                div()
                    .w(SIZE_W)
                    .flex_shrink_0()
                    .truncate()
                    .child(HEADER_SIZE),
            )
            .child(
                div()
                    .flex_1()
                    .flex_grow(2.)
                    .min_w_0()
                    .truncate()
                    .child(HEADER_PATH),
            );
        if self.show_series {
            header = header.child(
                div()
                    .w(SERIES_W)
                    .flex_shrink_0()
                    .truncate()
                    .child(HEADER_SERIES),
            );
        }
        header.child(
            div()
                .w(LAST_OPENED_W)
                .flex_shrink_0()
                .truncate()
                .child(HEADER_LAST_OPENED),
        )
    }
}

/// Empty state for the project list: the legacy hint for the active
/// sidebar selection, centered in the flexible list area.
#[derive(IntoElement)]
pub(crate) struct HomeEmptyState {
    message: SharedString,
}

impl HomeEmptyState {
    pub(crate) fn for_selection(selection: &HomeSelection) -> Self {
        let message = match selection {
            HomeSelection::Recent => EMPTY_RECENTS,
            HomeSelection::Series(_) => EMPTY_SERIES,
        };
        Self {
            message: message.into(),
        }
    }
}

impl RenderOnce for HomeEmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .text_size(design_rems(13.))
            .text_color(panel_muted())
            .child(self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EMPTY_RECENTS, EMPTY_SERIES, HEADER_LAST_OPENED, HEADER_NAME, HEADER_PATH, HEADER_SERIES,
        HEADER_SIZE, HomeEmptyState, file_size_display, format_size, project_row_id,
    };
    use crate::features::home::home_view::HomeSelection;

    #[test]
    fn row_id_is_stable_and_path_based() {
        // Identity follows the path, not the position: the same
        // project keeps its id across reorders/refreshes, and two
        // projects at the same index in different snapshots differ.
        let path = "C:/books/solo/ch1.mmtl";
        assert_eq!(project_row_id(path), project_row_id(path));
        assert_eq!(
            project_row_id(path).as_ref(),
            "home-project:C:/books/solo/ch1.mmtl"
        );
        assert_ne!(
            project_row_id(path),
            project_row_id("C:/books/solo/ch2.mmtl")
        );
    }

    #[test]
    fn empty_and_header_copy_matches_legacy() {
        assert_eq!(
            EMPTY_RECENTS,
            "No recent projects. Create or open one to begin."
        );
        assert_eq!(EMPTY_SERIES, "No projects in this series yet.");
        assert_eq!(
            (
                HEADER_NAME,
                HEADER_SIZE,
                HEADER_PATH,
                HEADER_SERIES,
                HEADER_LAST_OPENED
            ),
            ("Name", "Size", "Path", "Series", "Last Opened")
        );
    }

    #[test]
    fn missing_file_size_is_an_em_dash() {
        assert_eq!(
            file_size_display("definitely/not/a/real/project.mmtl").as_ref(),
            "\u{2014}"
        );
    }

    #[test]
    fn format_size_uses_legacy_units() {
        assert_eq!(format_size(12), "12 B");
        assert_eq!(format_size(340 * 1024), "340 KB");
        assert_eq!(format_size(1024 * 1024 + 1024 * 1024 / 5), "1.2 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn empty_state_message_follows_selection() {
        assert_eq!(
            HomeEmptyState::for_selection(&HomeSelection::Recent)
                .message
                .as_ref(),
            EMPTY_RECENTS
        );
        assert_eq!(
            HomeEmptyState::for_selection(&HomeSelection::Series("Solo".into()))
                .message
                .as_ref(),
            EMPTY_SERIES
        );
    }
}
