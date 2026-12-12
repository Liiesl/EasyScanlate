//! One entry row of the Results panel (issue #125, plan
//! section 8.1): a RenderOnce value keyed by the stable
//! EntryId.
//!
//! The retained panel entity owns the row snapshot, the
//! selection, and the size table; each frame it hands the
//! current row data to a fresh EntryRow and discards it
//! (gpui-guide coding-guides: RenderOnce for value-like
//! elements). The row itself owns no state beyond the press
//! handler the panel supplies: clicks report back to the
//! panel entity, which alone decides what a press means.
//!
//! Stable identity (issue #125 acceptance, guide: Stable
//! identity): the element id is the ("entry-row", EntryId)
//! pair - never the list index - so reordering or refreshing
//! the model keeps a row's identity and the selection
//! pointing at its EntryId. The debug selector mirrors the
//! same stable key for tests.
//!
//! Row content is mode-specific, mirroring the legacy results
//! row (ui/src/panel/results.rs): Edit mode shows the selected
//! profile's name over the entry's display text (selected-
//! profile translation, OCR text fallback - resolved by the
//! panel snapshot through Project::display_text), while
//! Translate mode shows the base and target profiles side by
//! side as two labelled text boxes, so a translation stays
//! visible against its source (RES-01, #380). The per-row
//! delete/retranslate buttons stay beside the columns; this
//! row is read-only presentation plus selection and activation
//! reporting. Profile/model pickers and the translation bar
//! live in the panel, not here.
//!
//! Heights are variable: the panel's VirtualList needs every
//! row height up front (gpui-guide/base/virtual-list.md), so
//! the snapshot estimates wrapped lines from the tallest text
//! column (the display text in Edit, base/target in Translate)
//! and the panel converts the estimate to pixels against the
//! window rem size. The estimate is deliberately conservative
//! (few characters per line) so wrapped text fits; the row
//! clips any remainder inside its declared height.

use std::rc::Rc;

use easyscanlate_model::EntryId;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::shell::theme::design_rems;

/// Conservative characters-per-line estimate for wrapped row
/// heights. Panel widths vary with the Dock layout, so the
/// estimate assumes a narrow panel: real text wraps sooner in
/// the estimate than on screen, never later.
const CHARS_PER_LINE: usize = 26;

/// Translate-mode rows split the content width between the
/// base and target columns, so each column wraps sooner than
/// a full-width Edit row. Half the full-row estimate keeps
/// wrapped text inside the declared height.
const COLUMN_CHARS_PER_LINE: usize = CHARS_PER_LINE / 2;

/// Press report contract: the panel supplies one handler per
/// row (capturing the row's EntryId and the panel entity)
/// that forwards the mouse-down to the panel's selection and
/// activation logic. The row decides nothing about what a
/// press means.
pub(crate) type EntryMouseDownHandler =
    Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Per-row retranslate button contract (the panel's payload + run
/// seam owns what a click means).
pub(crate) type EntryRetranslateHandler =
    Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Per-row delete button contract.
pub(crate) type EntryDeleteHandler =
    Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Stable debug selector for a row, derived from its
/// EntryId exactly like the element id: two snapshots that
/// move the same entry keep the same selector.
pub(crate) fn entry_row_selector(id: EntryId) -> String {
    format!("entry-row-{}", id.0)
}

/// Stable debug selector for the Translate-mode base column
/// of a row: the profile label plus its text box.
pub(crate) fn entry_base_column_selector(id: EntryId) -> String {
    format!("entry-base-{}", id.0)
}

/// Stable debug selector for the Translate-mode target column
/// of a row: the profile label plus its text box.
pub(crate) fn entry_target_column_selector(id: EntryId) -> String {
    format!("entry-target-{}", id.0)
}

/// Estimated wrapped line count of `text` at
/// CHARS_PER_LINE characters per line. Explicit newlines
/// always start a new line; empty text is one (empty) line.
pub(crate) fn estimated_text_lines(text: &str) -> usize {
    estimated_lines(text, CHARS_PER_LINE)
}

/// Estimated wrapped line count of one Translate-mode column,
/// which is about half the row width.
fn estimated_column_lines(text: &str) -> usize {
    estimated_lines(text, COLUMN_CHARS_PER_LINE)
}

fn estimated_lines(text: &str, chars_per_line: usize) -> usize {
    text.split('\n')
        .map(|segment| {
            let chars = segment.chars().count().max(1);
            chars.div_ceil(chars_per_line)
        })
        .sum()
}

/// Row height for `lines` estimated text lines at the given
/// rem size. The Iced row is an outer 12px-radius card with 14px
/// vertical padding around a label plus a 6px-padded inner text box;
/// at the 12px base font that fixed chrome is 4.5rem, and each text
/// line adds 1.25rem. Keyed by `rem` so application zoom re-measures
/// instead of clipping (coding-guides: cached layout must include
/// window.rem_size() in its key).
pub(crate) fn row_height(lines: usize, rem: Pixels) -> Pixels {
    let rem = f32::from(rem);
    let lines = lines.max(1) as f32;
    px(rem * (4.5 + lines * 1.25))
}

/// One labelled text column of a Translate-mode row: the
/// profile's name above an input-like box holding that
/// profile's text for the entry (the legacy base/target
/// `input_box` pair).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRowColumn {
    pub(crate) name: SharedString,
    pub(crate) text: SharedString,
}

impl EntryRowColumn {
    pub(crate) fn new(name: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
        }
    }
}

/// Mode-specific row content: Edit shows one profile column,
/// Translate shows the base and target columns side by side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EntryRowContent {
    Edit {
        /// Selected profile name shown above the text.
        profile_name: SharedString,
        /// Display text: selected-profile translation with OCR
        /// fallback, resolved by the panel snapshot.
        text: SharedString,
    },
    Translate {
        base: EntryRowColumn,
        target: EntryRowColumn,
    },
}

/// One entry's snapshot row, retained by the panel across
/// frames. All text is `SharedString` (coding-guides: Own
/// persistent UI text with SharedString): cloning row data
/// for a frame does not copy the text bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRowData {
    /// Stable entry identity; the row's element-id key.
    pub(crate) id: EntryId,
    /// Mode-specific content; see `EntryRowContent`.
    pub(crate) content: EntryRowContent,
    /// Estimated wrapped lines of the tallest text column
    /// (see module docs).
    pub(crate) lines: usize,
}

impl EntryRowData {
    pub(crate) fn edit(
        id: EntryId,
        profile_name: SharedString,
        text: impl Into<SharedString>,
    ) -> Self {
        let text: SharedString = text.into();
        let lines = estimated_text_lines(text.as_str());
        Self {
            id,
            content: EntryRowContent::Edit { profile_name, text },
            lines,
        }
    }

    pub(crate) fn translate(id: EntryId, base: EntryRowColumn, target: EntryRowColumn) -> Self {
        let lines = estimated_column_lines(base.text.as_str())
            .max(estimated_column_lines(target.text.as_str()));
        Self {
            id,
            content: EntryRowContent::Translate { base, target },
            lines,
        }
    }

    /// Edit-mode display text, the inline editor's seed.
    pub(crate) fn edit_text(&self) -> Option<&SharedString> {
        match &self.content {
            EntryRowContent::Edit { text, .. } => Some(text),
            EntryRowContent::Translate { .. } => None,
        }
    }

    /// Edit-mode profile label.
    pub(crate) fn edit_profile_name(&self) -> Option<&SharedString> {
        match &self.content {
            EntryRowContent::Edit { profile_name, .. } => Some(profile_name),
            EntryRowContent::Translate { .. } => None,
        }
    }

    /// Translate-mode base/target columns.
    #[cfg(test)]
    pub(crate) fn translate_columns(&self) -> Option<(&EntryRowColumn, &EntryRowColumn)> {
        match &self.content {
            EntryRowContent::Translate { base, target } => Some((base, target)),
            EntryRowContent::Edit { .. } => None,
        }
    }
}

/// A single results row. Value-like: constructed from the
/// current snapshot row each render and discarded after the
/// frame.
#[derive(IntoElement)]
pub(crate) struct EntryRow {
    data: EntryRowData,
    selected: bool,
    height: Pixels,
    on_mouse_down: EntryMouseDownHandler,
    on_retranslate: EntryRetranslateHandler,
    on_delete: EntryDeleteHandler,
    retranslate_enabled: bool,
}

impl EntryRow {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        data: EntryRowData,
        selected: bool,
        height: Pixels,
        on_mouse_down: EntryMouseDownHandler,
        on_retranslate: EntryRetranslateHandler,
        on_delete: EntryDeleteHandler,
        retranslate_enabled: bool,
    ) -> Self {
        Self {
            data,
            selected,
            height,
            on_mouse_down,
            on_retranslate,
            on_delete,
            retranslate_enabled,
        }
    }
}

impl RenderOnce for EntryRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let on_mouse_down = self.on_mouse_down.clone();
        let on_retranslate = self.on_retranslate.clone();
        let on_delete = self.on_delete.clone();
        let id = self.data.id;
        let selector = entry_row_selector(id);
        let label_color = if self.selected {
            theme.accent_foreground
        } else {
            theme.muted_foreground
        };
        let text_color = if self.selected {
            theme.accent_foreground
        } else {
            theme.foreground
        };
        let background = if self.selected {
            crate::shell::theme::selected_bg()
        } else {
            crate::shell::theme::panel_bg()
        };
        let mut retranslate = Button::new(("entry-retranslate", id.0))
            .small()
            .icon(IconName::RefreshCw)
            .tooltip("Retranslate")
            .accessibility_label("Retranslate entry")
            .disabled(!self.retranslate_enabled)
            .w(design_rems(24.0))
            .h(design_rems(24.0));
        retranslate = retranslate.on_click(move |event, window, cx| {
            on_retranslate(event, window, cx);
        });
        let delete = Button::new(("entry-delete", id.0))
            .small()
            .icon(IconName::Trash)
            .tooltip("Delete entry")
            .accessibility_label("Delete entry")
            .on_click(move |event, window, cx| {
                on_delete(event, window, cx);
            })
            .w(design_rems(24.0))
            .h(design_rems(24.0));
        let text_box = |text: SharedString| {
            div()
                .bg(crate::shell::theme::panel_field_bg())
                .rounded(design_rems(4.0))
                .p(design_rems(6.0))
                .text_size(design_rems(12.0))
                .text_color(text_color)
                .min_w_0()
                .overflow_hidden()
                .child(text)
        };
        let column = |name: SharedString, text: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(design_rems(4.0))
                .child(
                    div()
                        .text_size(design_rems(10.0))
                        .text_color(label_color)
                        .child(name),
                )
                .child(text_box(text))
        };
        let content = match &self.data.content {
            EntryRowContent::Edit { profile_name, text } => {
                column(profile_name.clone(), text.clone())
            }
            EntryRowContent::Translate { base, target } => {
                let base_selector = entry_base_column_selector(id);
                let target_selector = entry_target_column_selector(id);
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .gap(design_rems(8.0))
                    .child(
                        column(base.name.clone(), base.text.clone())
                            .debug_selector(move || base_selector.clone()),
                    )
                    .child(
                        column(target.name.clone(), target.text.clone())
                            .debug_selector(move || target_selector.clone()),
                    )
            }
        };
        let mut row = div()
            .id(("entry-row", id.0))
            .debug_selector(move || selector.clone())
            .h(self.height)
            .w_full()
            .px(design_rems(16.0))
            .py(design_rems(14.0))
            .rounded(design_rems(12.0))
            .bg(background)
            .flex()
            .flex_row()
            .items_center()
            .gap(design_rems(8.0))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                on_mouse_down(event, window, cx)
            })
            .child(content)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(design_rems(4.0))
                    .child(retranslate)
                    .child(delete),
            );
        if self.selected {
            row = row.text_color(theme.accent_foreground);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::EntryId;

    use super::{
        EntryRowColumn, EntryRowData, estimated_text_lines, entry_row_selector, row_height,
    };
    use gpui_kit::{Pixels, px};

    #[test]
    fn line_estimate_counts_wrapping_and_newlines() {
        assert_eq!(estimated_text_lines(""), 1);
        assert_eq!(estimated_text_lines("short"), 1);
        assert_eq!(estimated_text_lines("a\nb"), 2);
        assert_eq!(estimated_text_lines("a\n\nb"), 3);
        // 27 chars at 26 per line wraps to two lines.
        assert_eq!(estimated_text_lines(&"x".repeat(27)), 2);
        assert_eq!(estimated_text_lines(&"x".repeat(52)), 2);
        assert_eq!(estimated_text_lines(&"x".repeat(53)), 3);
    }

    #[test]
    fn translate_row_lines_cover_the_taller_column() {
        // Each Translate-mode column is about half a row wide,
        // so the estimate wraps at 13 characters.
        let base = EntryRowColumn::new("Default", "x".repeat(14));
        let target = EntryRowColumn::new("Target", "short");
        let data = EntryRowData::translate(EntryId(3), base, target);
        assert_eq!(data.lines, 2, "the base column wraps to two lines");
        assert!(data.translate_columns().is_some());
        assert!(data.edit_text().is_none());
    }

    #[test]
    fn row_height_grows_with_lines_and_rem() {
        let rem = px(16.);
        let one: Pixels = row_height(1, rem);
        let two: Pixels = row_height(2, rem);
        assert!(f32::from(two) > f32::from(one), "more lines, taller row");
        // One extra text line is 1.25 rem.
        assert!((f32::from(two) - f32::from(one) - 20.0).abs() < 0.01);
        let zoomed: Pixels = row_height(1, px(20.));
        assert!(
            f32::from(zoomed) > f32::from(one),
            "zoomed rem re-measures taller"
        );
    }

    #[test]
    fn row_identity_is_the_entry_id_not_the_position() {
        // The same entry keeps its selector wherever it sits;
        // distinct entries never share one - the acceptance
        // "no index-based ElementIds" at the key level.
        assert_eq!(entry_row_selector(EntryId(7)), "entry-row-7");
        assert_eq!(entry_row_selector(EntryId(7)), entry_row_selector(EntryId(7)));
        assert_ne!(entry_row_selector(EntryId(7)), entry_row_selector(EntryId(8)));
    }
}