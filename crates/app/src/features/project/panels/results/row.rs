//! One entry row of the Results panel (issue #125, plan
//! section 8.1): a RenderOnce value keyed by the stable
//! EntryId.
//!
//! The retained panel entity owns the row snapshot, the
//! selection, and the size table; each frame it hands the
//! current row data to a fresh EntryRow and discards it
//! (gpui-guide coding-guides: RenderOnce for value-like
//! elements). The row itself owns no state beyond the
//! handlers the panel supplies: clicks report back to the
//! panel entity, which alone decides what a press means. The
//! Edit-mode current box also carries the legacy single-press
//! edit handler, so one click starts the panel editor like
//! Iced's `PanelEntryEdit` (RES-07, #384); the rest of the
//! row still only selects.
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
//! Heights are content-driven: the panel's VirtualList needs
//! every row height up front (gpui-guide/base/virtual-list.md),
//! so each row is measured against the same text system the
//! row is laid out with - the wrapped line count at the row's
//! real pixel width and the line heights of the row's own text
//! styles (issue #377). No character-count estimate remains:
//! CJK text, a zoomed rem size, and a narrow Dock width all
//! wrap exactly where the measured layout wraps, so a row is
//! as tall as its content and long text can never clip into
//! the next row. The list spaces rows by LIST_GAP (Iced's 8px
//! results list spacing); the panel reads row_height and
//! row_gap when it builds the size table.

use std::rc::Rc;

use easyscanlate_model::EntryId;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::shell::theme::design_rems;

// Row layout metrics, in the Iced design coordinate system
// (12px = 1 rem; see design_rems). The render code and the
// height measurement below both read these, so a styling
// change cannot desynchronise the size table from the row.

/// Horizontal padding inside the row card (Iced
/// ROW_PADDING left/right).
const ROW_PAD_X: f32 = 16.0;
/// Vertical padding inside the row card (Iced
/// ROW_PADDING top/bottom).
const ROW_PAD_Y: f32 = 14.0;
/// Gap between a row's text content and its action buttons.
const CONTENT_GAP: f32 = 8.0;
/// Gap between the profile label and its shaded text box (Iced's
/// 2px column spacing, scale::s(2.0)).
const COLUMN_GAP: f32 = 2.0;
/// Padding inside the shaded text box.
const BOX_PAD: f32 = 6.0;
/// Profile label font size.
const LABEL_SIZE: f32 = 10.0;
/// Entry text font size.
const TEXT_SIZE: f32 = 12.0;
/// Side of one square row action button.
const BUTTON_SIZE: f32 = 24.0;
/// Gap between the two row action buttons.
const BUTTON_GAP: f32 = 4.0;
/// Gap between Translate mode's base and target columns.
const TRANSLATE_COLUMN_GAP: f32 = 8.0;
/// Gap between list rows (Iced results list spacing, 8px).
pub(crate) const LIST_GAP: f32 = 8.0;

/// Press report contract: the panel supplies one handler per
/// row (capturing the row's EntryId and the panel entity)
/// that forwards the mouse-down to the panel's selection and
/// activation logic. The row decides nothing about what a
/// press means.
pub(crate) type EntryMouseDownHandler =
    Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Edit report contract for the Edit-mode current box: the
/// Iced row wrapped its text box in a press handler
/// (`UiEvent::PanelEntryEdit`), so one left press opens the
/// panel editor; the panel owns what the press means
/// (RES-07, #384). Translate mode's read-only boxes get no
/// such handler.
pub(crate) type EntryEditHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Per-row retranslate button contract (the panel's payload + run
/// seam owns what a click means).
pub(crate) type EntryRetranslateHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Per-row delete button contract.
pub(crate) type EntryDeleteHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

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

/// Stable debug selector for a row's text content (the Edit
/// column, or the base/target row in Translate mode). The
/// content is laid out at its natural height inside the row's
/// declared height, so a test can assert it never overflows.
pub(crate) fn entry_content_selector(id: EntryId) -> String {
    format!("entry-content-{}", id.0)
}

/// Stable debug selector for the Edit-mode current box (the
/// shaded text area the legacy current-box press opened the
/// editor from, RES-07 #384). It is separate from the column
/// selector so an interaction test can press the box without
/// touching the profile label above it.
pub(crate) fn entry_text_box_selector(id: EntryId) -> String {
    format!("entry-text-{}", id.0)
}

/// Stable debug selector for a row's profile label (the line
/// above the shaded text box). The Edit-mode column carries it so
/// the RES-08 layout test can pin Iced's 2px label-to-box gap
/// without measuring the whole content column.
pub(crate) fn entry_label_selector(id: EntryId) -> String {
    format!("entry-label-{}", id.0)
}

/// A design size in pixels at the window's current rem size.
pub(super) fn design_px(base: f32, rem: Pixels) -> Pixels {
    design_rems(base).to_pixels(rem)
}

/// The gap the list leaves between rows at `rem`.
pub(crate) fn row_gap(rem: Pixels) -> Pixels {
    design_px(LIST_GAP, rem)
}

/// Colour of a row's profile label: Iced paints it with `MUTED_FG`
/// whether or not the row is selected (`ui/src/panel/results.rs`),
/// so selection must never brighten it. Only the text inside the
/// box follows the selection. The render and the RES-08 test read
/// this one function (issue #385).
pub(super) fn profile_label_color(theme: &Theme) -> Hsla {
    theme.muted_foreground
}

/// Line height GPUI gives text at `font_size`, converted exactly
/// like the text element's measurement (gpui `TextMeasure`):
/// the style's line height against the font size, pixel-snapped
/// against the window scale factor.
pub(super) fn text_line_height(style: &TextStyle, font_size: Pixels, window: &Window) -> Pixels {
    window.pixel_snap(
        style
            .line_height
            .to_pixels(font_size.into(), window.rem_size()),
    )
}

/// Wrapped line count of `text` at `font_size`, wrapping at
/// `width` exactly like the row's text element (normal white
/// space). Explicit newlines always start a new line; empty
/// text is one (empty) line. Shaping failures fall back to the
/// explicit newline count, which never overflows a row.
pub(super) fn wrapped_line_count(
    window: &mut Window,
    text: &str,
    font_size: Pixels,
    width: Pixels,
) -> usize {
    let style = window.text_style();
    let run = style.to_run(text.len());
    window
        .text_system()
        .shape_text(
            SharedString::from(text),
            font_size,
            &[run],
            Some(width),
            None,
        )
        .map(|lines| {
            lines
                .iter()
                .map(|line| line.wrap_boundaries().len() + 1)
                .sum::<usize>()
                .max(1)
        })
        .unwrap_or_else(|_| text.split('\n').count().max(1))
}

/// Width of the text area shared by the row's content column and
/// its action buttons: the list width minus the row's own
/// paddings, the two buttons, and the gaps between them.
fn content_width(list_width: Pixels, rem: Pixels) -> Pixels {
    let chrome = ROW_PAD_X * 2.0 + BUTTON_SIZE * 2.0 + BUTTON_GAP + CONTENT_GAP;
    (list_width - design_px(chrome, rem)).max(px(0.0))
}

/// Inner (wrapping) width of the Edit-mode text box.
fn edit_column_width(list_width: Pixels, rem: Pixels) -> Pixels {
    content_width(list_width, rem)
}

/// Inner width of one Translate-mode column: the content area
/// split in two, minus the gap between them.
fn translate_column_width(list_width: Pixels, rem: Pixels) -> Pixels {
    let columns = content_width(list_width, rem) - design_px(TRANSLATE_COLUMN_GAP, rem);
    (columns * 0.5).max(px(1.0))
}

/// Height of one labelled text column: the profile label's
/// wrapped lines, the label-to-box gap, and the shaded box's
/// padding around the wrapped text lines.
#[allow(clippy::too_many_arguments)]
fn column_height(
    window: &mut Window,
    label_size: Pixels,
    label_line_height: Pixels,
    text_size: Pixels,
    text_line_height: Pixels,
    label: &str,
    text: &str,
    column_width: Pixels,
    rem: Pixels,
) -> Pixels {
    let box_pad = design_px(BOX_PAD, rem);
    let text_width = (column_width - box_pad * 2.0).max(px(1.0));
    let label_lines = wrapped_line_count(window, label, label_size, column_width.max(px(1.0)));
    let text_lines = wrapped_line_count(window, text, text_size, text_width);
    label_line_height * label_lines as f32
        + design_px(COLUMN_GAP, rem)
        + box_pad * 2.0
        + text_line_height * text_lines as f32
}

/// Exact laid-out height of one row at `list_width`: the row's
/// vertical padding plus the tallest column (the two Translate
/// columns share the row), measured from the row's own text
/// styles and the wrapped line counts at the real widths
/// (issue #377, replacing the 26-characters-per-line estimate).
pub(crate) fn row_height(window: &mut Window, data: &EntryRowData, list_width: Pixels) -> Pixels {
    let rem = window.rem_size();
    let style = window.text_style();
    let label_size = design_px(LABEL_SIZE, rem);
    let text_size = design_px(TEXT_SIZE, rem);
    let label_lh = text_line_height(&style, label_size, window);
    let text_lh = text_line_height(&style, text_size, window);
    let content_height = match &data.content {
        EntryRowContent::Edit { profile_name, text } => column_height(
            window,
            label_size,
            label_lh,
            text_size,
            text_lh,
            profile_name,
            text,
            edit_column_width(list_width, rem),
            rem,
        ),
        EntryRowContent::Translate { base, target } => {
            let width = translate_column_width(list_width, rem);
            let base = column_height(
                window, label_size, label_lh, text_size, text_lh, &base.name, &base.text, width,
                rem,
            );
            let target = column_height(
                window,
                label_size,
                label_lh,
                text_size,
                text_lh,
                &target.name,
                &target.text,
                width,
                rem,
            );
            base.max(target)
        }
    };
    design_px(ROW_PAD_Y, rem) * 2.0 + content_height.max(design_px(BUTTON_SIZE, rem))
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
}

impl EntryRowData {
    pub(crate) fn edit(
        id: EntryId,
        profile_name: SharedString,
        text: impl Into<SharedString>,
    ) -> Self {
        Self {
            id,
            content: EntryRowContent::Edit {
                profile_name,
                text: text.into(),
            },
        }
    }

    pub(crate) fn translate(id: EntryId, base: EntryRowColumn, target: EntryRowColumn) -> Self {
        Self {
            id,
            content: EntryRowContent::Translate { base, target },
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
    on_edit: EntryEditHandler,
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
        on_edit: EntryEditHandler,
        on_retranslate: EntryRetranslateHandler,
        on_delete: EntryDeleteHandler,
        retranslate_enabled: bool,
    ) -> Self {
        Self {
            data,
            selected,
            height,
            on_mouse_down,
            on_edit,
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
        let on_edit = self.on_edit.clone();
        let on_retranslate = self.on_retranslate.clone();
        let on_delete = self.on_delete.clone();
        let id = self.data.id;
        let selector = entry_row_selector(id);
        // Iced keeps the profile label MUTED_FG on the selected
        // row too; only the text inside the box brightens
        // (RES-08, #385).
        let label_color = profile_label_color(theme);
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
            .w(design_rems(BUTTON_SIZE))
            .h(design_rems(BUTTON_SIZE));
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
            .w(design_rems(BUTTON_SIZE))
            .h(design_rems(BUTTON_SIZE));
        let text_box = |text: SharedString| {
            div()
                .bg(crate::shell::theme::panel_field_bg())
                .rounded(design_rems(4.0))
                .p(design_rems(BOX_PAD))
                .text_size(design_rems(TEXT_SIZE))
                .text_color(text_color)
                .min_w_0()
                .overflow_hidden()
                .child(text)
        };
        let column = |name: SharedString, box_: Div, label_selector: Option<String>| {
            let mut label = div()
                .text_size(design_rems(LABEL_SIZE))
                .text_color(label_color)
                .child(name);
            if let Some(selector) = label_selector {
                label = label.debug_selector(move || selector.clone());
            }
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(design_rems(COLUMN_GAP))
                .child(label)
                .child(box_)
        };
        let content = match &self.data.content {
            EntryRowContent::Edit { profile_name, text } => {
                let content_selector = entry_content_selector(id);
                let box_selector = entry_text_box_selector(id);
                // The current box carries the legacy press handler
                // that opens the panel editor (RES-07, #384).
                let box_ = text_box(text.clone())
                    .debug_selector(move || box_selector.clone())
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        on_edit(event, window, cx)
                    });
                let label_selector = entry_label_selector(id);
                column(profile_name.clone(), box_, Some(label_selector))
                    .debug_selector(move || content_selector.clone())
            }
            EntryRowContent::Translate { base, target } => {
                let base_selector = entry_base_column_selector(id);
                let target_selector = entry_target_column_selector(id);
                let row_selector = entry_content_selector(id);
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .gap(design_rems(TRANSLATE_COLUMN_GAP))
                    .debug_selector(move || row_selector.clone())
                    .child(
                        column(base.name.clone(), text_box(base.text.clone()), None)
                            .debug_selector(move || base_selector.clone()),
                    )
                    .child(
                        column(target.name.clone(), text_box(target.text.clone()), None)
                            .debug_selector(move || target_selector.clone()),
                    )
            }
        };
        let mut row = div()
            .id(("entry-row", id.0))
            .debug_selector(move || selector.clone())
            .h(self.height)
            .w_full()
            .px(design_rems(ROW_PAD_X))
            .py(design_rems(ROW_PAD_Y))
            .rounded(design_rems(12.0))
            .bg(background)
            .flex()
            .flex_row()
            .items_center()
            .gap(design_rems(CONTENT_GAP))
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
                    .gap(design_rems(BUTTON_GAP))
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
    use std::rc::Rc;

    use easyscanlate_model::EntryId;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualTestContext, Window, div, px,
    };

    use super::{
        EntryDeleteHandler, EntryEditHandler, EntryMouseDownHandler, EntryRetranslateHandler,
        EntryRow, EntryRowColumn, EntryRowData, entry_content_selector, entry_label_selector,
        entry_row_selector, entry_text_box_selector, profile_label_color, row_height,
        wrapped_line_count,
    };

    /// Minimal host so a test owns a real window (text system and
    /// rem size); the row measurement is window-scoped.
    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn host(cx: &mut TestAppContext) -> VisualTestContext {
        let (_host, vcx) = cx.add_window_view(|_, _| Host);
        vcx.clone()
    }

    /// Draws one real EntryRow each frame, so layout tests measure
    /// the same element the panel paints.
    struct RowProbe {
        data: EntryRowData,
        selected: bool,
    }

    impl Render for RowProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let noop_mouse: EntryMouseDownHandler = Rc::new(|_, _, _| {});
            let noop_edit: EntryEditHandler = Rc::new(|_, _, _| {});
            let noop_retranslate: EntryRetranslateHandler = Rc::new(|_, _, _| {});
            let noop_delete: EntryDeleteHandler = Rc::new(|_, _, _| {});
            div().w(px(420.0)).child(EntryRow::new(
                self.data.clone(),
                self.selected,
                px(240.0),
                noop_mouse,
                noop_edit,
                noop_retranslate,
                noop_delete,
                false,
            ))
        }
    }

    /// `debug_bounds` needs a `'static` selector; row selectors are
    /// runtime strings, so tests leak one per assertion.
    fn leak(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    /// Issue #377: wrapping is measured by the text system at the
    /// real width, not guessed from a character count, and explicit
    /// newlines always break.
    #[gpui_kit::test]
    fn wrapped_line_count_measures_wrapping_and_newlines(cx: &mut TestAppContext) {
        let mut vcx = host(cx);
        vcx.update(|window, _cx| {
            window.set_rem_size(px(12.0));
            let size = px(12.0);
            let wide = px(600.0);
            assert_eq!(wrapped_line_count(window, "", size, wide), 1);
            assert_eq!(wrapped_line_count(window, "short", size, wide), 1);
            assert_eq!(wrapped_line_count(window, "a\nb", size, wide), 2);
            assert_eq!(wrapped_line_count(window, "a\n\nb", size, wide), 3);
            let narrow = px(40.0);
            assert!(
                wrapped_line_count(window, "wrapping text", size, narrow)
                    > wrapped_line_count(window, "wrapping text", size, wide),
                "narrow rows wrap sooner"
            );
        });
    }

    /// Issue #377: a row is as tall as its measured content, so a
    /// wrapped entry is taller than a one-line entry, the taller
    /// Translate column sets the row, and zoom re-measures.
    #[gpui_kit::test]
    fn row_height_follows_measured_content_and_rem(cx: &mut TestAppContext) {
        let mut vcx = host(cx);
        vcx.update(|window, _cx| {
            window.set_rem_size(px(12.0));
            let width = px(320.0);
            let short = EntryRowData::edit(EntryId(1), "Default".into(), "short");
            let long = EntryRowData::edit(EntryId(2), "Default".into(), "x".repeat(400));
            let short_height = row_height(window, &short, width);
            let long_height = row_height(window, &long, width);
            assert!(
                f32::from(long_height) > f32::from(short_height) + 1.0,
                "the wrapped row is taller: {long_height} vs {short_height}"
            );

            let base = EntryRowColumn::new("Default", "x".repeat(200));
            let target = EntryRowColumn::new("Target", "short");
            let translate = EntryRowData::translate(EntryId(3), base, target);
            let translate_height = row_height(window, &translate, width);
            assert!(
                f32::from(translate_height) > f32::from(short_height),
                "the taller Translate column sets the row"
            );
            assert!(translate.translate_columns().is_some());
            assert!(translate.edit_text().is_none());

            window.set_rem_size(px(24.0));
            let zoomed = row_height(window, &short, width);
            assert!(
                f32::from(zoomed) > f32::from(short_height),
                "zoomed rem re-measures taller"
            );
        });
    }

    /// RES-08 (#385): Iced spaced the profile label 2 design px
    /// above its shaded box (the column's `scale::s(2.0)` spacing,
    /// ui/src/panel/results.rs:186-201) and kept the label on
    /// MUTED_FG on the selected row too. The port used 4px and
    /// brightened the label with the selection. The drawn row keeps
    /// the 2px gap (rem-scaled) and selection never reaches the
    /// label colour.
    #[gpui_kit::test]
    fn profile_label_sits_two_px_above_its_box_and_stays_muted(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let data = EntryRowData::edit(EntryId(1), "Default".into(), "short");
        let (_probe, mut vcx) = cx.add_window_view(|_, _| RowProbe {
            data,
            selected: true,
        });
        let draw = |vcx: &mut VisualTestContext| {
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
        };
        let gap_at = |vcx: &mut VisualTestContext, rem: f32| {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            draw(vcx);
            draw(vcx);
            let label = vcx
                .debug_bounds(leak(entry_label_selector(EntryId(1))))
                .expect("profile label drawn");
            let box_ = vcx
                .debug_bounds(leak(entry_text_box_selector(EntryId(1))))
                .expect("text box drawn");
            f32::from(box_.top() - label.bottom())
        };
        let base = gap_at(&mut vcx, 12.0);
        assert!(
            (base - 2.0).abs() <= 0.5,
            "Iced's 2px label-to-box gap at the 12pt base: {base}"
        );
        let zoomed = gap_at(&mut vcx, 24.0);
        assert!(
            (zoomed - 4.0).abs() <= 0.5,
            "the label gap tracks the rem zoom: {zoomed}"
        );

        let (label, muted, bright) = cx.update(|cx| {
            let theme = cx.theme();
            (
                profile_label_color(theme),
                theme.muted_foreground,
                theme.accent_foreground,
            )
        });
        assert_eq!(label, muted, "the profile label keeps the muted role");
        assert_ne!(label, bright, "selection never brightens the label");
    }

    #[test]
    fn row_identity_is_the_entry_id_not_the_position() {
        // The same entry keeps its selector wherever it sits;
        // distinct entries never share one - the acceptance
        // "no index-based ElementIds" at the key level.
        assert_eq!(entry_row_selector(EntryId(7)), "entry-row-7");
        assert_eq!(
            entry_row_selector(EntryId(7)),
            entry_row_selector(EntryId(7))
        );
        assert_ne!(
            entry_row_selector(EntryId(7)),
            entry_row_selector(EntryId(8))
        );
    }

    #[test]
    fn content_selector_is_stable_per_entry() {
        assert_eq!(entry_content_selector(EntryId(7)), "entry-content-7");
        assert_ne!(
            entry_content_selector(EntryId(7)),
            entry_content_selector(EntryId(8))
        );
    }
}
