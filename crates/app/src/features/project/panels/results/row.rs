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
//! Row content follows the legacy results row
//! (ui/src/panel/results.rs): Edit mode shows the selected
//! profile's name over the entry's display text (selected-
//! profile translation, OCR text as fallback); Translate mode
//! shows two labelled columns - base and target - with the
//! base translation (OCR fallback) on the left and the target
//! translation on the right, exactly like Iced's two BOX_BG
//! boxes. The panel snapshot resolves both sides so a base or
//! target picker change re-renders the list (issue RES-01);
//! the row remains read-only presentation plus selection and
//! activation reporting. The per-row delete/retranslate
//! buttons and the panel editor are later issues (#130 actions
//! bar; inline editing out of scope here). Profile/model
//! pickers and the translation bar are #126 and do not live
//! here.
//!
//! Heights are variable: the panel's VirtualList needs every
//! row height up front (gpui-guide/base/virtual-list.md), so
//! the snapshot estimates wrapped lines from the display text
//! and the panel converts the estimate to pixels against the
//! window rem size. The estimate is deliberately conservative
//! (few characters per line) so wrapped text fits; the row
//! clips any remainder inside its declared height. Translate
//! rows estimate from the taller of their two columns.

use std::rc::Rc;

use easyscanlate_model::EntryId;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use super::modes::ResultsPanelMode;

/// Conservative characters-per-line estimate for wrapped row
/// heights. Panel widths vary with the Dock layout, so the
/// estimate assumes a narrow panel: real text wraps sooner in
/// the estimate than on screen, never later.
const CHARS_PER_LINE: usize = 26;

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

/// Stable debug selector for the Edit-mode text box of a row.
pub(crate) fn entry_edit_text_selector(id: EntryId) -> String {
    format!("entry-text-{}", id.0)
}

/// Stable debug selector for the Translate-mode base box.
pub(crate) fn entry_base_selector(id: EntryId) -> String {
    format!("entry-base-{}", id.0)
}

/// Stable debug selector for the Translate-mode target box.
pub(crate) fn entry_target_selector(id: EntryId) -> String {
    format!("entry-target-{}", id.0)
}

/// Estimated wrapped line count of `text` at
/// CHARS_PER_LINE characters per line. Explicit newlines
/// always start a new line; empty text is one (empty) line.
pub(crate) fn estimated_text_lines(text: &str) -> usize {
    text.split('\n')
        .map(|segment| {
            let chars = segment.chars().count().max(1);
            chars.div_ceil(CHARS_PER_LINE)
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

/// One labelled side of a Translate-mode row: the profile
/// name shown above its text box (legacy base/target columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRowSide {
    pub(crate) name: SharedString,
    pub(crate) text: SharedString,
}

impl EntryRowSide {
    pub(crate) fn new(name: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
        }
    }

    fn lines(&self) -> usize {
        estimated_text_lines(self.text.as_str())
    }
}

/// One entry's snapshot row, retained by the panel across
/// frames. All text is `SharedString` (coding-guides: Own
/// persistent UI text with SharedString): cloning row data
/// for a frame does not copy the text bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRowData {
    /// Stable entry identity; the row's element-id key.
    pub(crate) id: EntryId,
    /// Selected profile name shown above the Edit-mode text.
    pub(crate) profile_name: SharedString,
    /// Edit-mode display text: selected-profile translation
    /// with OCR fallback, resolved by the panel snapshot.
    pub(crate) text: SharedString,
    /// Translate-mode base column (profile name + text).
    pub(crate) base: EntryRowSide,
    /// Translate-mode target column (profile name + text).
    pub(crate) target: EntryRowSide,
    /// Estimated wrapped lines of the Edit-mode text (see
    /// module docs).
    pub(crate) lines: usize,
    /// Estimated wrapped lines of the taller Translate-mode
    /// column.
    pub(crate) translate_lines: usize,
}

impl EntryRowData {
    pub(crate) fn new(
        id: EntryId,
        profile_name: SharedString,
        text: impl Into<SharedString>,
        base: EntryRowSide,
        target: EntryRowSide,
    ) -> Self {
        let text: SharedString = text.into();
        let lines = estimated_text_lines(text.as_str());
        let translate_lines = base.lines().max(target.lines()).max(1);
        Self {
            id,
            profile_name,
            text,
            base,
            target,
            lines,
            translate_lines,
        }
    }

    /// Estimated wrapped lines this row needs in `mode`.
    pub(crate) fn lines_for(&self, mode: ResultsPanelMode) -> usize {
        match mode {
            ResultsPanelMode::Edit => self.lines,
            ResultsPanelMode::Translate => self.translate_lines,
        }
    }
}

/// A single results row. Value-like: constructed from the
/// current snapshot row each render and discarded after the
/// frame.
#[derive(IntoElement)]
pub(crate) struct EntryRow {
    data: EntryRowData,
    mode: ResultsPanelMode,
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
        mode: ResultsPanelMode,
        selected: bool,
        height: Pixels,
        on_mouse_down: EntryMouseDownHandler,
        on_retranslate: EntryRetranslateHandler,
        on_delete: EntryDeleteHandler,
        retranslate_enabled: bool,
    ) -> Self {
        Self {
            data,
            mode,
            selected,
            height,
            on_mouse_down,
            on_retranslate,
            on_delete,
            retranslate_enabled,
        }
    }
}

/// One labelled column: the 10px profile name over the shaded
/// BOX_BG text box. The debug selector keys the box to the
/// stable row identity.
fn side_column(
    name: &SharedString,
    text: &SharedString,
    selector: String,
    label_color: Hsla,
    text_color: Hsla,
) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(label_color)
                .child(name.clone()),
        )
        .child(
            div()
                .debug_selector(move || selector)
                .bg(crate::shell::theme::panel_field_bg())
                .rounded(px(4.0))
                .p(px(6.0))
                .text_size(px(12.0))
                .text_color(text_color)
                .min_w_0()
                .overflow_hidden()
                .child(text.clone()),
        )
        .into_any_element()
}

impl RenderOnce for EntryRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rem = f32::from(window.rem_size());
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
            .w(px(24.0))
            .h(px(24.0));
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
            .w(px(24.0))
            .h(px(24.0));
        let content = match self.mode {
            ResultsPanelMode::Edit => side_column(
                &self.data.profile_name,
                &self.data.text,
                entry_edit_text_selector(id),
                label_color,
                text_color,
            ),
            ResultsPanelMode::Translate => div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap(px(8.0))
                .child(side_column(
                    &self.data.base.name,
                    &self.data.base.text,
                    entry_base_selector(id),
                    label_color,
                    text_color,
                ))
                .child(side_column(
                    &self.data.target.name,
                    &self.data.target.text,
                    entry_target_selector(id),
                    label_color,
                    text_color,
                ))
                .into_any_element(),
        };
        let mut row = div()
            .id(("entry-row", id.0))
            .debug_selector(move || selector.clone())
            .h(self.height)
            .w_full()
            .px(px(16.0 / 12.0 * rem))
            .py(px(14.0 / 12.0 * rem))
            .rounded(px(12.0))
            .bg(background)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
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
                    .gap(px(4.0))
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
        EntryRowSide, ResultsPanelMode, estimated_text_lines, entry_row_selector, row_height,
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

    #[test]
    fn translate_rows_measure_the_taller_of_the_two_columns() {
        let data = super::EntryRowData::new(
            EntryId(1),
            "Default".into(),
            "one line".to_string(),
            EntryRowSide::new("Korean", "a".repeat(27)),
            EntryRowSide::new("Japanese", "short"),
        );
        assert_eq!(data.lines_for(ResultsPanelMode::Edit), 1);
        assert_eq!(data.lines_for(ResultsPanelMode::Translate), 2);
    }
}
