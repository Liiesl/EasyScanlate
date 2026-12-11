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
//! Row interaction in this issue is selection only: a click reports
//! the row's path to HomeView, which records it as the selected path.
//! Double-click parsing, opening, and context menus are
//! `interactions.rs` in #105 (P3-02), which reuses these rows.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::home_view::HomeSelection;

/// Column labels, mirroring the legacy Home table header.
const HEADER_NAME: &str = "Name";
const HEADER_SIZE: &str = "Size";
const HEADER_PATH: &str = "Path";
const HEADER_SERIES: &str = "Series";
const HEADER_LAST_OPENED: &str = "Last Opened";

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
/// that captures the row's path and records it as the selection.
pub(crate) type RowClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A single truncating project row. Value-like: constructed from the
/// current snapshot row each render and discarded after the frame.
#[derive(IntoElement)]
pub(crate) struct ProjectRow {
    data: ProjectRowData,
    selected: bool,
    show_series: bool,
    on_click: RowClickHandler,
}

impl ProjectRow {
    pub(crate) fn new(
        data: ProjectRowData,
        selected: bool,
        show_series: bool,
        on_click: RowClickHandler,
    ) -> Self {
        Self {
            data,
            selected,
            show_series,
            on_click,
        }
    }
}

impl RenderOnce for ProjectRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let secondary = if self.selected {
            theme.accent_foreground
        } else {
            theme.muted_foreground
        };
        let on_click = self.on_click.clone();
        let mut row = div()
            .id(project_row_id(&self.data.path))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .text_sm()
            .on_click(move |event, window, cx| on_click(event, window, cx))
            .child(div().flex_1().min_w_0().truncate().child(self.data.name.clone()))
            .child(
                div()
                    .w_20()
                    .flex_shrink_0()
                    .truncate()
                    .text_color(secondary)
                    .child(self.data.size.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(secondary)
                    .child(self.data.path.clone()),
            );
        if self.show_series {
            row = row.child(
                div()
                    .w_32()
                    .flex_shrink_0()
                    .truncate()
                    .text_color(secondary)
                    .child(self.data.series.clone().unwrap_or_else(|| "\u{2014}".into())),
            );
        }
        row = row.child(
            div()
                .w_32()
                .flex_shrink_0()
                .truncate()
                .text_color(secondary)
                .child(self.data.last_opened.clone()),
        );
        if self.selected {
            row = row.bg(theme.accent).text_color(theme.accent_foreground);
        }
        row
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mut header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(HEADER_NAME))
            .child(div().w_20().flex_shrink_0().truncate().child(HEADER_SIZE))
            .child(div().flex_1().min_w_0().truncate().child(HEADER_PATH));
        if self.show_series {
            header = header.child(div().w_32().flex_shrink_0().truncate().child(HEADER_SERIES));
        }
        header.child(
            div()
                .w_32()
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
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
        assert_eq!(project_row_id(path).as_ref(), "home-project:C:/books/solo/ch1.mmtl");
        assert_ne!(project_row_id(path), project_row_id("C:/books/solo/ch2.mmtl"));
    }

    #[test]
    fn empty_and_header_copy_matches_legacy() {
        assert_eq!(EMPTY_RECENTS, "No recent projects. Create or open one to begin.");
        assert_eq!(EMPTY_SERIES, "No projects in this series yet.");
        assert_eq!(
            (HEADER_NAME, HEADER_SIZE, HEADER_PATH, HEADER_SERIES, HEADER_LAST_OPENED),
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
            HomeEmptyState::for_selection(&HomeSelection::Recent).message.as_ref(),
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