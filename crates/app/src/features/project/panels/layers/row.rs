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

/// Uniform row height in rem units (see row_height).
const ROW_HEIGHT_REM: f32 = 3.5;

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

/// Stable debug selector for a row's Delete button wrapper,
/// derived from the same InpaintId.
pub(crate) fn layer_delete_selector(id: InpaintId) -> String {
    format!("layer-delete-{}", id.0)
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

/// Uniform row height at the given rem size: vertical padding
/// (py_2, 1 rem total) + title line (text_sm leading, 1.25 rem)
/// + gap_1 (0.25 rem) + subtitle line (text_xs leading, 1 rem)
/// = 3.5 rem. Keyed by `rem` so application zoom re-measures
/// instead of clipping (coding-guides: cached layout must
/// include window.rem_size() in its key).
pub(crate) fn row_height(rem: Pixels) -> Pixels {
    px(f32::from(rem) * ROW_HEIGHT_REM)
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
                            .text_size(design_rems(11.0))
                            .text_color(title_color)
                            .truncate()
                            .child(self.data.title.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || subtitle_selector.clone())
                            .text_size(design_rems(10.0))
                            .text_color(subtitle_color)
                            .truncate()
                            .child(self.data.subtitle.clone()),
                    ),
            );
        // Legacy parity: Delete and Repaint appear only on the
        // selected row, Delete first. Both wrappers carry stable
        // debug selectors (the settings-tab pattern) so tests
        // click the buttons by identity. Repaint disables and
        // reports "Busy" while a bulk run owns the project; the
        // legacy tooltip swaps to the same word.
        if self.selected {
            row = row
                .child(
                    div()
                        .debug_selector(move || delete_selector.clone())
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
                                .danger()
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
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::InpaintId;

    use super::{
        LayerRowData, THUMB_BORDER, THUMB_EDGE_PX, THUMB_IMAGE_BG, THUMB_PLACEHOLDER_BG,
        THUMB_PLACEHOLDER_HIDDEN_BG, THUMB_RADIUS_PX, layer_delete_selector,
        layer_repaint_selector, layer_row_selector, layer_subtitle_color, layer_title_color,
        row_height, thumbnail_opacity,
    };
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{Pixels, TestAppContext, px};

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

    #[test]
    fn row_height_scales_with_rem() {
        let rem = px(16.);
        let base: Pixels = row_height(rem);
        assert!((f32::from(base) - 56.0).abs() < 0.01, "3.5 rem at 16px");
        let zoomed: Pixels = row_height(px(20.));
        assert!(
            f32::from(zoomed) > f32::from(base),
            "zoomed rem re-measures taller"
        );
        assert!((f32::from(zoomed) - 70.0).abs() < 0.01);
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
        assert_eq!(layer_repaint_selector(InpaintId(7)), "layer-repaint-7");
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