//! One inpaint layer row of the Layers panel (issue #129, plan
//! section 8.1): a RenderOnce value keyed by the stable
//! InpaintId.
//!
//! The retained panel entity owns the row snapshot, the
//! selection, the visibility toggle, and the size table; each
//! frame it hands the current row data to a fresh LayerRow and
//! discards it (gpui-guide coding-guides: RenderOnce for
//! value-like elements). The row itself owns no state beyond
//! the press, delete, and repaint handlers the panel
//! supplies: clicks report back to the panel entity, which
//! alone decides what a press means and performs the model
//! mutation (or forwards the repaint intent to its owner).
//!
//! Stable identity (issue #129 acceptance, guide: Stable
//! identity): the element id is the ("layer-row", InpaintId)
//! pair - never the list index and never the displayOrdinal -
//! so reordering, sibling deletes, or renumbering after an
//! edit keep a row's identity, and the panel selection keeps
//! pointing at its InpaintId. The debug selector mirrors the
//! same stable key for tests. The title ordinal ("Inpaint 2")
//! is display-only text recomputed per snapshot (the legacy
//! panel's per-image numbering); it is never identity.
//!
//! Row content is the legacy layers slice (ui/src/panel/
//! inpaint.rs): the patch crop when the editor supplies the
//! runtime PageCache layer (LY-01; a model-only patch keeps
//! the legacy empty placeholder), the "Inpaint N" title, the
//! "image • WxH @ X,Y" subtitle, and - only while selected -
//! the Delete and Repaint actions. Repaint reports intent to
//! the panel (LayersPanelEvent::RepaintRequested); the editor
//! owns the engine wiring and the InpaintRun. Repaint dims
//! and disables while a bulk run owns the project, the legacy
//! enabled state (issue #293). The eye in the legacy
//! row only reflected the panel-global show/hide state; here
//! the same panel-global visibility dims the thumbnail and
//! title, and the header switch is the one toggle
//! (controlled value, coding-guides).
//!
//! Text wrapping (LY-08, #405): the legacy row lets the
//! title/subtitle wrap to the width left by the actions
//! instead of truncating them. The VirtualList needs each
//! row's height up front (gpui-guide/base/virtual-list.md),
//! so the panel measures the wrapped line counts at the
//! row's real width with the same text system the row lays
//! out with, exactly like the Results rows (#377): a narrow
//! Dock or a long page name grows the row instead of
//! clipping the text. The text keeps Iced's default
//! `LineHeight::Relative(1.3)`, so the 3.5 rem card rhythm
//! and the measured wrapped lines use the same leading. An
//! unselected row keeps Iced's trailing ellipsis affordance,
//! and selecting it swaps that icon for the Delete/Repaint
//! actions.

use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{ImageId, InpaintId};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use gpui_kit::{ObjectFit, RenderImage};

use crate::shell::theme::design_rems;

/// Press report contract: the panel supplies one handler per
/// row (capturing the row's InpaintId and the panel entity)
/// that forwards the mouse-down to the panel's selection
/// logic. The row decides nothing about what a press means.
pub(crate) type LayerMouseDownHandler =
    Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Delete report contract: the panel supplies one handler per
/// selected row that forwards the button click to the panel's
/// model-backed delete. The row decides nothing about what a
/// press means.
pub(crate) type LayerDeleteHandler =
    Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Repaint report contract: the panel supplies one handler per
/// selected row that forwards the button click to the panel's
/// run-backed repaint request. The row decides nothing about
/// what a press means.
pub(crate) type LayerRepaintHandler =
    Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Minimum row height in rem units (see row_height). A row
/// with one-line title and subtitle keeps the Iced card
/// rhythm; a row whose text wraps grows past it.
const ROW_HEIGHT_REM: f32 = 3.5;

/// Row vertical padding at the 12pt design size: Iced
/// `scale::s(6.0)`.
const ROW_PAD_Y: f32 = 6.0;
/// Row horizontal padding at the 12pt design size: Iced
/// `scale::s(8.0)`.
const ROW_PAD_X: f32 = 8.0;
/// Eye column width: Iced `scale::s(16.0)`.
const EYE_WIDTH: f32 = 16.0;
/// Gap between row children: Iced `row.spacing(scale::s(8.0))`.
const ROW_GAP: f32 = 8.0;
/// Title type role: Iced `scale::s(11.0)`.
const TITLE_SIZE: f32 = 11.0;
/// Subtitle type role: Iced `scale::s(10.0)`.
const SUBTITLE_SIZE: f32 = 10.0;
/// Gap between the title and subtitle lines: Iced
/// `column.spacing(scale::s(1.0))`.
const TITLE_GAP: f32 = 1.0;
/// Line height of the title/subtitle: Iced's default
/// `LineHeight::Relative(1.3)` (iced_core::text). The row's
/// 3.5 rem card rhythm was authored against this leading, so
/// the wrapped-line measurement and the painted text share it.
const TEXT_LINE_HEIGHT: f32 = 1.3;
/// Unselected-row ellipsis icon: Iced
/// `scale::s(14.0)` (`Icon::EllipsisVertical`).
const ELLIPSIS_SIZE: f32 = 14.0;
/// Edge of one selected-row action button: the kit's xsmall
/// icon button is `size_5()`, i.e. 1.25 rem. The measurement
/// below reserves the same width the Delete/Repaint wrappers
/// occupy, so a selected row wraps exactly where it paints.
const ACTION_BUTTON_REMS: f32 = 1.25;

/// Thumbnail edge at the 12pt design size: Iced
/// `scale::s(28.0)` (ui/src/panel/inpaint.rs:126).
const THUMB_EDGE_PX: f32 = 28.0;
/// Thumbnail corner radius at the design size: Iced
/// `scale::s(3.0)`.
const THUMB_RADIUS_PX: f32 = 3.0;
/// Backing behind the runtime crop: Iced
/// `Color::from_rgba8(20, 20, 25, 0.9)`.
const THUMB_IMAGE_BG: [u8; 4] = [20, 20, 25, 230];
/// Thumbnail border: Iced rgba(255, 255, 255, 0.18).
const THUMB_BORDER: [u8; 4] = [255, 255, 255, 46];
/// Model-only placeholder backing while the layer is shown:
/// Iced rgba(90, 110, 140, 0.85).
const THUMB_PLACEHOLDER_BG: [u8; 4] = [90, 110, 140, 217];
/// Model-only placeholder backing while the layer is hidden:
/// Iced rgba(48, 48, 54, 0.6).
const THUMB_PLACEHOLDER_HIDDEN_BG: [u8; 4] = [48, 48, 54, 153];
/// Crop opacity while the panel-global layer is hidden. Iced
/// dims the preview itself to 0.45; the backing and border
/// stay opaque (ui/src/panel/inpaint.rs:113-130).
const THUMB_HIDDEN_OPACITY: f32 = 0.45;

/// Opacity of the runtime crop for the current visible state
/// (Iced 1.0 / 0.45).
pub(crate) fn thumbnail_opacity(visible: bool) -> f32 {
    if visible { 1.0 } else { THUMB_HIDDEN_OPACITY }
}

/// Stable debug selector for a row, derived from its
/// InpaintId exactly like the element id: two snapshots that
/// move the same patch keep the same selector.
pub(crate) fn layer_row_selector(id: InpaintId) -> String {
    format!("layer-row-{}", id.0)
}

/// Stable debug selector for a row's title text, derived from
/// the same InpaintId. Tests measure the line box to prove the
/// type tracks the rem base (LY-07).
pub(crate) fn layer_title_selector(id: InpaintId) -> String {
    format!("layer-title-{}", id.0)
}

/// Stable debug selector for a row's subtitle text.
pub(crate) fn layer_subtitle_selector(id: InpaintId) -> String {
    format!("layer-subtitle-{}", id.0)
}

/// Stable debug selector for an unselected row's trailing
/// ellipsis affordance (Iced's `Icon::EllipsisVertical`;
/// LY-08).
pub(crate) fn layer_ellipsis_selector(id: InpaintId) -> String {
    format!("layer-ellipsis-{}", id.0)
}

/// Stable debug selector for a row's Delete button wrapper,
/// derived from the same InpaintId.
pub(crate) fn layer_delete_selector(id: InpaintId) -> String {
    format!("layer-delete-{}", id.0)
}

/// Stable debug selector for the Delete button element itself
/// (inside the wrapper), so fill gates read the chip's own
/// painted bounds (LY-09).
pub(crate) fn layer_delete_chip_selector(id: InpaintId) -> String {
    format!("layer-delete-chip-{}", id.0)
}

/// Stable debug selector for a row's Repaint button wrapper,
/// derived from the same InpaintId.
pub(crate) fn layer_repaint_selector(id: InpaintId) -> String {
    format!("layer-repaint-{}", id.0)
}

/// Stable debug selector for the runtime crop inside a row
/// thumbnail. Test-only visibility: the production row always
/// paints the crop when the PageCache has a matching layer.
pub(crate) fn layer_thumb_image_selector(id: InpaintId) -> String {
    format!("layer-thumb-image-{}", id.0)
}

/// Stable debug selector for the model-only placeholder tile
/// (no runtime pixels yet).
pub(crate) fn layer_thumb_placeholder_selector(id: InpaintId) -> String {
    format!("layer-thumb-placeholder-{}", id.0)
}

/// Colour of a layer row's title. Iced paints the title with a
/// fixed light gray on every row (ui/src/panel/inpaint.rs:231);
/// the panel-global visibility dims it, and selecting a row
/// changes only the row surface, never the label. The render
/// and the TH-06 test read this one function, so no selection
/// branch can reappear here.
pub(crate) fn layer_title_color(theme: &Theme, visible: bool) -> Hsla {
    if visible {
        theme.foreground
    } else {
        theme.muted_foreground
    }
}

/// Colour of a layer row's subtitle: Iced's `MUTED_FG` on every
/// row, selected or not (ui/src/panel/inpaint.rs:242).
pub(crate) fn layer_subtitle_color(theme: &Theme) -> Hsla {
    theme.muted_foreground
}

/// A design size in pixels at the window's current rem size
/// (Iced `scale::s(base) = base * font_size / 12`).
fn design_px(base: f32, rem: Pixels) -> Pixels {
    design_rems(base).to_pixels(rem)
}

/// Line height GPUI gives text at `font_size` with the row's
/// `TEXT_LINE_HEIGHT` refinement, converted exactly like the
/// text element's measurement (gpui `TextMeasure`): the
/// relative leading against the font size, pixel-snapped
/// against the window scale factor.
fn text_line_height(font_size: Pixels, window: &Window) -> Pixels {
    window.pixel_snap(font_size * TEXT_LINE_HEIGHT)
}

/// Wrapped line count of `text` at `font_size`, wrapping at
/// `width` exactly like the row's text element (normal white
/// space). Explicit newlines always start a new line; empty
/// text is one (empty) line. Shaping failures fall back to the
/// explicit newline count, which never overflows a row.
fn wrapped_line_count(
    window: &mut Window,
    text: &str,
    font_size: Pixels,
    width: Pixels,
) -> usize {
    let style = window.text_style();
    let run = style.to_run(text.len());
    window
        .text_system()
        .shape_text(SharedString::from(text), font_size, &[run], Some(width), None)
        .map(|lines| {
            lines
                .iter()
                .map(|line| line.wrap_boundaries().len() + 1)
                .sum::<usize>()
                .max(1)
        })
        .unwrap_or_else(|_| text.split('\n').count().max(1))
}

/// Width left for the title/subtitle column at `list_width`:
/// the row's horizontal padding, eye, thumbnail, trailing
/// actions, and the children gaps subtracted, mirroring the
/// element tree in `LayerRow::render`. Selected rows carry two
/// xsmall action buttons where unselected rows carry the 14px
/// ellipsis, so the same patch wraps differently once selected -
/// exactly like the legacy row, whose action group takes the
/// space of the ellipsis.
fn text_width(list_width: Pixels, rem: Pixels, selected: bool) -> Pixels {
    let gaps = if selected { 4.0 } else { 3.0 };
    let actions = if selected {
        rems(ACTION_BUTTON_REMS).to_pixels(rem) * 2.0
    } else {
        design_px(ELLIPSIS_SIZE, rem)
    };
    (list_width
        - design_px(ROW_PAD_X, rem) * 2.0
        - design_px(EYE_WIDTH, rem)
        - design_px(THUMB_EDGE_PX, rem)
        - actions
        - design_px(ROW_GAP, rem) * gaps)
        .max(px(1.0))
}

/// Height of one row at `list_width`: the row's vertical
/// padding plus the taller of the text column and the
/// thumbnail, never below the 3.5 rem card rhythm. The title
/// and subtitle line counts are measured by the same text
/// system at the same width the row paints with (LY-08, #405;
/// the Results row measurement, #377), so wrapped text grows
/// the row instead of truncating. The panel keys its size-table
/// cache by row count, rem size, measured list width, and the
/// selection (action widths), so a Dock resize, zoom, or
/// selection re-measures instead of clipping.
pub(crate) fn row_height(
    window: &mut Window,
    data: &LayerRowData,
    list_width: Pixels,
    selected: bool,
) -> Pixels {
    let rem = window.rem_size();
    let title_size = design_px(TITLE_SIZE, rem);
    let subtitle_size = design_px(SUBTITLE_SIZE, rem);
    let title_line_height = text_line_height(title_size, window);
    let subtitle_line_height = text_line_height(subtitle_size, window);
    let width = text_width(list_width, rem, selected);
    let title_lines = wrapped_line_count(window, data.title.as_str(), title_size, width);
    let subtitle_lines =
        wrapped_line_count(window, data.subtitle.as_str(), subtitle_size, width);
    let text_height = title_line_height * title_lines as f32
        + design_px(TITLE_GAP, rem)
        + subtitle_line_height * subtitle_lines as f32;
    let content_height = text_height.max(design_px(THUMB_EDGE_PX, rem));
    (design_px(ROW_PAD_Y, rem) * 2.0 + content_height)
        .max(px(f32::from(rem) * ROW_HEIGHT_REM))
}

/// One patch's snapshot row, retained by the panel across
/// frames. All text is SharedString (coding-guides: Own
/// persistent UI text with SharedString): cloning row data
/// for a frame does not copy the text bytes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LayerRowData {
    /// Stable patch identity; the row's element-id key.
    pub(crate) id: InpaintId,
    /// Owning page, used to group the flat patch list under the
    /// Iced per-image headers and to find the page's runtime
    /// inpaint layers.
    pub(crate) image_id: ImageId,
    /// File name of the owning page (header label).
    pub(crate) image_name: SharedString,
    /// Display title, the legacy per-image ordinal label
    /// ("Inpaint 2"). Recomputed per snapshot; never identity.
    pub(crate) title: SharedString,
    /// Display subtitle: "{image}  •  {w}x{h}  @ {x},{y}" in
    /// the legacy format (the multiplication sign is U+00D7,
    /// the separator U+2022), from the patch bounds.
    pub(crate) subtitle: SharedString,
    /// Pixel bounds [x, y, w, h] in image coordinates. Pairs the
    /// model patch with its runtime PageCache layer, whose
    /// bounds are the cache's layer key.
    pub(crate) bounds: [f32; 4],
}

impl LayerRowData {
    /// Build one snapshot row from the patch's stable id, its
    /// 1-based ordinal within its image, the image file name,
    /// and its pixel bounds [x, y, w, h].
    #[cfg(test)]
    pub(crate) fn new(
        id: InpaintId,
        ordinal: usize,
        image_name: String,
        bounds: [f32; 4],
    ) -> Self {
        Self::with_image(id, ordinal, ImageId(0), image_name, bounds)
    }

    /// Snapshot constructor used by the panel: keeps the owning page
    /// id so the list can render the Iced per-image section headers.
    pub(crate) fn with_image(
        id: InpaintId,
        ordinal: usize,
        image_id: ImageId,
        image_name: String,
        bounds: [f32; 4],
    ) -> Self {
        let [x, y, w, h] = bounds;
        Self {
            id,
            image_id,
            image_name: SharedString::from(image_name.clone()),
            title: SharedString::from(format!("Inpaint  {ordinal}")),
            subtitle: SharedString::from(format!(
                "{image_name}  \u{2022}  {w:.0}\u{d7}{h:.0}  @ {x:.0},{y:.0}"
            )),
            bounds,
        }
    }
}

/// A single layer row. Value-like: constructed from the
/// current snapshot row each render and discarded after the
/// frame.
#[derive(IntoElement)]
pub(crate) struct LayerRow {
    data: LayerRowData,
    selected: bool,
    visible: bool,
    /// Runtime patch crop from the viewer's PageCache, when the
    /// panel has one for this patch. None keeps the legacy
    /// model-only placeholder tile.
    thumbnail: Option<Arc<RenderImage>>,
    /// Bulk-run gate pushed by the panel (legacy bulk_busy).
    busy: bool,
    height: Pixels,
    on_mouse_down: LayerMouseDownHandler,
    on_delete: LayerDeleteHandler,
    on_repaint: LayerRepaintHandler,
}

impl LayerRow {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        data: LayerRowData,
        selected: bool,
        visible: bool,
        thumbnail: Option<Arc<RenderImage>>,
        height: Pixels,
        on_mouse_down: LayerMouseDownHandler,
        on_delete: LayerDeleteHandler,
        on_repaint: LayerRepaintHandler,
    ) -> Self {
        Self {
            data,
            selected,
            visible,
            thumbnail,
            busy: false,
            height,
            on_mouse_down,
            on_delete,
            on_repaint,
        }
    }

    /// Gate the selected row's Repaint action on the panel's
    /// bulk-busy mirror (legacy: disabled, tooltip "Busy").
    pub(crate) fn bulk_busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

impl RenderOnce for LayerRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rem = f32::from(window.rem_size());
        let on_mouse_down = self.on_mouse_down.clone();
        let on_delete = self.on_delete.clone();
        let on_repaint = self.on_repaint.clone();
        let id = self.data.id;
        let selector = layer_row_selector(id);
        let delete_selector = layer_delete_selector(id);
        let delete_chip_selector = layer_delete_chip_selector(id);
        let repaint_selector = layer_repaint_selector(id);
        // TH-06 (#439): Iced keeps the title and subtitle on
        // their own roles when the row is selected; only the row
        // surface changes (ui/src/panel/inpaint.rs:231,242).
        let title_color = layer_title_color(theme, self.visible);
        let subtitle_color = layer_subtitle_color(theme);
        // Iced paints the actual patch crop (the runtime inpaint
        // layer's pixels) in a 28px, 3px-radius tile with a dark
        // backing and an 18% border; hidden dims the crop to 0.45.
        // A model-only patch (no runtime layer yet) keeps the
        // legacy blue-grey placeholder, empty of glyphs. Thumbnail
        // geometry follows Iced scale::s (rem/12), like the row
        // padding above.
        let thumb_edge = px(THUMB_EDGE_PX / 12.0 * rem);
        let thumb_radius = px(THUMB_RADIUS_PX / 12.0 * rem);
        let thumb_bg = if self.thumbnail.is_some() {
            crate::shell::theme::hsla(THUMB_IMAGE_BG)
        } else if self.visible {
            crate::shell::theme::hsla(THUMB_PLACEHOLDER_BG)
        } else {
            crate::shell::theme::hsla(THUMB_PLACEHOLDER_HIDDEN_BG)
        };
        let title_selector = layer_title_selector(id);
        let subtitle_selector = layer_subtitle_selector(id);
        let ellipsis_selector = layer_ellipsis_selector(id);
        let thumb_image_selector = layer_thumb_image_selector(id);
        let thumb_placeholder_selector = layer_thumb_placeholder_selector(id);
        let thumbnail = self.thumbnail;
        let thumb_content: AnyElement = match thumbnail {
            Some(image) => div()
                .debug_selector(move || thumb_image_selector.clone())
                .size_full()
                .rounded(thumb_radius)
                .overflow_hidden()
                .child(
                    img(image)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .opacity(thumbnail_opacity(self.visible)),
                )
                .into_any_element(),
            None => div()
                .debug_selector(move || thumb_placeholder_selector.clone())
                .size_full()
                .into_any_element(),
        };
        let row_bg = if self.selected {
            crate::shell::theme::layer_selected_bg()
        } else if self.visible {
            crate::shell::theme::layer_row_bg()
        } else {
            crate::shell::theme::layer_row_dimmed()
        };
        let mut row = div()
            .id(("layer-row", id.0))
            .debug_selector(move || selector.clone())
            .h(self.height)
            .w_full()
            .px(design_rems(8.0))
            .py(design_rems(6.0))
            .rounded(design_rems(6.0))
            .bg(row_bg)
            .flex()
            .items_center()
            .gap(design_rems(8.0))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                on_mouse_down(event, window, cx)
            })
            .child(
                div()
                    .w(design_rems(16.0))
                    .flex_none()
                    .text_size(design_rems(12.0))
                    .text_color(if self.visible {
                        theme.muted_foreground
                    } else {
                        theme.border
                    })
                    .child(if self.visible {
                        IconName::Image
                    } else {
                        IconName::ImageOff
                    }),
            )
            .child(
                div()
                    .w(thumb_edge)
                    .h(thumb_edge)
                    .flex_none()
                    .rounded(thumb_radius)
                    .bg(thumb_bg)
                    .border_1()
                    .border_color(crate::shell::theme::hsla(THUMB_BORDER))
                    .overflow_hidden()
                    .child(thumb_content),
            )
            // Iced sets the title/subtitle at scale::s(11)/s(10);
            // design rems keep the type in step with the 3.5 rem
            // card at every ui_font_size (LY-07).
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(design_rems(1.0))
                    .child(
                        div()
                            .debug_selector(move || title_selector.clone())
                            .text_size(design_rems(TITLE_SIZE))
                            .line_height(relative(TEXT_LINE_HEIGHT))
                            .text_color(title_color)
                            .child(self.data.title.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || subtitle_selector.clone())
                            .text_size(design_rems(SUBTITLE_SIZE))
                            .line_height(relative(TEXT_LINE_HEIGHT))
                            .text_color(subtitle_color)
                            .child(self.data.subtitle.clone()),
                    ),
            );
        // Legacy parity: Delete and Repaint appear only on the
        // selected row, Delete first. Both wrappers carry stable
        // debug selectors (the settings-tab pattern) so tests
        // click the buttons by identity. Iced paints Delete with
        // the shared neutral panel-button chip
        // (ui/src/panel/mod.rs::button_style, used at
        // ui/src/panel/inpaint.rs:179-203), so the destructive
        // action is not a red danger button (LY-09). Repaint
        // disables and reports "Busy" while a bulk run owns the
        // project; the legacy tooltip swaps to the same word.
        if self.selected {
            row = row
                .child(
                    div()
                        .debug_selector(move || delete_selector.clone())
                        // The measured row reserves exactly this
                        // button's xsmall edge (ACTION_BUTTON_REMS);
                        // shrink-to-fit would invalidate the wrap.
                        .flex_none()
                        // The action owns presses inside it: keep the
                        // row's select/deselect toggle from seeing the
                        // press that activates Delete (the legacy row's
                        // buttons captured clicks before the outer
                        // mouse_area; #295).
                        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            Button::new(format!("layers-delete-{}", id.0))
                                .debug_selector(move || delete_chip_selector.clone())
                                .xsmall()
                                .icon(IconName::Trash)
                                .tooltip("Delete patch")
                                .accessibility_label("Delete patch")
                                .on_click(move |event, window, cx| {
                                    on_delete(event, window, cx);
                                }),
                        ),
                )
                .child(
                    div()
                        .debug_selector(move || repaint_selector.clone())
                        .flex_none()
                        // Same press ownership as Delete: activating
                        // Repaint must not toggle the row selection
                        // (the legacy buttons captured clicks before
                        // the outer mouse_area; #295).
                        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            Button::new(format!("layers-repaint-{}", id.0))
                                .ghost()
                                .xsmall()
                                .icon(IconName::RefreshCw)
                                .tooltip(if self.busy { "Busy" } else { "Repaint" })
                                .accessibility_label("Repaint patch")
                                .disabled(self.busy)
                                .on_click(move |event, window, cx| {
                                    on_repaint(event, window, cx);
                                }),
                        ),
                );
        } else {
            // Legacy unselected row: a muted EllipsisVertical
            // affordance takes the action slot (LY-08). Selecting
            // the row swaps it for Delete/Repaint, as in Iced.
            row = row.child(
                div()
                    .debug_selector(move || ellipsis_selector.clone())
                    .flex_none()
                    .w(design_rems(ELLIPSIS_SIZE))
                    .h(design_rems(ELLIPSIS_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(design_rems(ELLIPSIS_SIZE))
                    .text_color(theme.muted_foreground)
                    .child(IconName::EllipsisVertical),
            );
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::InpaintId;

    use super::{
        LayerRowData, THUMB_BORDER, THUMB_EDGE_PX, THUMB_IMAGE_BG, THUMB_PLACEHOLDER_BG,
        THUMB_PLACEHOLDER_HIDDEN_BG, THUMB_RADIUS_PX, layer_delete_chip_selector,
        layer_delete_selector, layer_ellipsis_selector, layer_repaint_selector,
        layer_row_selector, layer_subtitle_color, layer_title_color, row_height,
        thumbnail_opacity, wrapped_line_count,
    };
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{
        Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, div, px,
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

    #[test]
    fn title_and_subtitle_keep_the_legacy_formats() {
        let row = LayerRowData::new(InpaintId(7), 2, "page-01.png".to_string(), [10.0, 20.0, 30.0, 40.0]);
        assert_eq!(row.title.as_str(), "Inpaint  2");
        assert_eq!(
            row.subtitle.as_str(),
            "page-01.png  \u{2022}  30\u{d7}40  @ 10,20"
        );
        // Bounds render rounded like the legacy {:.0} format.
        let rounded = LayerRowData::new(
            InpaintId(8),
            1,
            "p.png".to_string(),
            [10.4, 20.6, 30.2, 39.8],
        );
        assert_eq!(
            rounded.subtitle.as_str(),
            "p.png  \u{2022}  30\u{d7}40  @ 10,21"
        );
        // The raw bounds stay available for the PageCache layer
        // lookup; only the display subtitle rounds.
        assert_eq!(row.bounds, [10.0, 20.0, 30.0, 40.0]);
        assert_eq!(rounded.bounds, [10.4, 20.6, 30.2, 39.8]);
    }

    /// LY-01: pin the Iced layer-row thumbnail values the row
    /// paints (ui/src/panel/inpaint.rs:113-163). The render test
    /// in layers/mod.rs covers the actual crop/placeholder swap;
    /// this pins the design constants and the hidden opacity.
    #[test]
    fn thumbnail_style_matches_the_iced_layer_row() {
        assert_eq!(THUMB_EDGE_PX, 28.0);
        assert_eq!(THUMB_RADIUS_PX, 3.0);
        assert_eq!(THUMB_IMAGE_BG, [20, 20, 25, 230], "rgba(20,20,25,0.9)");
        assert_eq!(
            THUMB_BORDER,
            [255, 255, 255, 46],
            "rgba(255,255,255,0.18)"
        );
        assert_eq!(
            THUMB_PLACEHOLDER_BG,
            [90, 110, 140, 217],
            "rgba(90,110,140,0.85)"
        );
        assert_eq!(
            THUMB_PLACEHOLDER_HIDDEN_BG,
            [48, 48, 54, 153],
            "rgba(48,48,54,0.6)"
        );
        assert_eq!(thumbnail_opacity(true), 1.0);
        assert!(
            (thumbnail_opacity(false) - 0.45).abs() < f32::EPSILON,
            "hidden crop dims to 0.45"
        );
    }

    /// LY-08 (#405): wrapping is measured by the text system at
    /// the row's real width, so a long title/subtitle grows the
    /// card exactly like the legacy row instead of truncating.
    #[gpui_kit::test]
    fn row_height_measures_wrapped_text_at_the_list_width(cx: &mut TestAppContext) {
        let mut vcx = host(cx);
        vcx.update(|window, _cx| {
            window.set_rem_size(px(12.0));
            let short = LayerRowData::new(
                InpaintId(1),
                1,
                "p.png".to_string(),
                [0.0, 0.0, 1.0, 1.0],
            );
            let long = LayerRowData::new(
                InpaintId(2),
                1,
                "a very long scan name that must wrap ".repeat(3),
                [0.0, 0.0, 1.0, 1.0],
            );
            // A one-line row keeps at least the 3.5 rem card
            // rhythm (GPUI's default line box needs a little
            // more, exactly as the row paints).
            let wide = px(600.0);
            let short_wide = row_height(window, &short, wide, false);
            assert!(
                f32::from(short_wide) >= 42.0 - 0.01,
                "at least 3.5 rem at the 12px base: {short_wide}"
            );
            // The long subtitle wraps and the row grows.
            let long_wide = row_height(window, &long, wide, false);
            assert!(
                f32::from(long_wide) > f32::from(short_wide) + 1.0,
                "the wrapped row is taller: {long_wide} vs {short_wide}"
            );
            // A narrow list wraps sooner than a wide one.
            let narrow = px(160.0);
            let long_narrow = row_height(window, &long, narrow, false);
            assert!(
                f32::from(long_narrow) > f32::from(long_wide),
                "the narrow row wraps more: {long_narrow} vs {long_wide}"
            );
            // Selected rows reserve two xsmall buttons instead of
            // the ellipsis, so their text column is narrower.
            let short_narrow_unselected = row_height(window, &short, narrow, false);
            let short_narrow_selected = row_height(window, &short, narrow, true);
            assert!(
                f32::from(short_narrow_selected) >= f32::from(short_narrow_unselected),
                "the action row never measures shorter"
            );
            // The measurement is rem-keyed, like the panel cache.
            window.set_rem_size(px(24.0));
            let zoomed = row_height(window, &short, wide, false);
            assert!(
                (f32::from(zoomed) - 2.0 * f32::from(short_wide)).abs() <= 1.0,
                "24px base doubles the 12px card: {zoomed} vs {short_wide}"
            );
        });
    }

    /// TH-06 (#439): Iced paints the layer row's title with its
    /// fixed light gray and the subtitle with `MUTED_FG` on every
    /// row; selecting a row changes only its surface
    /// (ui/src/panel/inpaint.rs:231,242). The colour helpers take
    /// no selection, and they resolve to the Iced roles, so a
    /// selected row cannot brighten either label.
    #[gpui_kit::test]
    fn selected_rows_keep_the_iced_label_roles(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        cx.update(|cx| {
            let theme = cx.theme();
            assert_eq!(
                layer_title_color(theme, true),
                theme.foreground,
                "a visible title keeps the default text role"
            );
            assert_eq!(
                layer_title_color(theme, false),
                theme.muted_foreground,
                "a hidden layer dims its title"
            );
            assert_eq!(
                layer_subtitle_color(theme),
                theme.muted_foreground,
                "the subtitle stays MUTED_FG on the selected row"
            );
            assert_ne!(
                layer_subtitle_color(theme),
                theme.accent_foreground,
                "selection must not brighten the subtitle"
            );
        });
    }

    /// The wrapping measure counts soft wraps and explicit
    /// newlines; empty text is still one line.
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

    #[test]
    fn row_identity_is_the_inpaint_id_not_the_position() {
        // The same patch keeps its selectors wherever it sits;
        // distinct patches never share one - the acceptance
        // "no index-based ElementIds" at the key level. The
        // sibling-delete ordinal renumber changes the title,
        // never the key.
        assert_eq!(layer_row_selector(InpaintId(7)), "layer-row-7");
        assert_eq!(layer_delete_selector(InpaintId(7)), "layer-delete-7");
        assert_eq!(
            layer_delete_chip_selector(InpaintId(7)),
            "layer-delete-chip-7"
        );
        assert_eq!(layer_repaint_selector(InpaintId(7)), "layer-repaint-7");
        assert_eq!(
            layer_ellipsis_selector(InpaintId(7)),
            "layer-ellipsis-7"
        );
        assert_eq!(
            layer_row_selector(InpaintId(7)),
            layer_row_selector(InpaintId(7))
        );
        assert_ne!(
            layer_row_selector(InpaintId(7)),
            layer_row_selector(InpaintId(8))
        );
        let before = LayerRowData::new(InpaintId(7), 3, "p.png".to_string(), [0.0, 0.0, 1.0, 1.0]);
        let after = LayerRowData::new(InpaintId(7), 1, "p.png".to_string(), [0.0, 0.0, 1.0, 1.0]);
        assert_ne!(before.title, after.title, "ordinal display renumbers");
        assert_eq!(before.id, after.id, "identity does not");
    }
}