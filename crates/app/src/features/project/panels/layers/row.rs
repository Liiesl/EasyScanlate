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
//! inpaint.rs): the eye, the 28px patch crop (or the legacy
//! muted placeholder when the PageCache holds no runtime pixels
//! for the patch), the "Inpaint N" title, the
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
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::{ObjectFit, RenderImage, StyledImage as _, img};
use gpui_kit::*;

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

/// Stable debug selector for a row, derived from its
/// InpaintId exactly like the element id: two snapshots that
/// move the same patch keep the same selector.
pub(crate) fn layer_row_selector(id: InpaintId) -> String {
    format!("layer-row-{}", id.0)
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

/// Stable debug selector for a row's actual patch crop (LY-01).
/// Painted only when the PageCache holds runtime pixels for the
/// patch; model-only rows paint the muted placeholder instead.
pub(crate) fn layer_crop_selector(id: InpaintId) -> String {
    format!("layer-crop-{}", id.0)
}

/// Stable debug selector for the placeholder tile a row paints
/// when it has no runtime pixels.
pub(crate) fn layer_thumb_placeholder_selector(id: InpaintId) -> String {
    format!("layer-thumb-placeholder-{}", id.0)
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
    /// Iced per-image headers.
    pub(crate) image_id: ImageId,
    /// Exact patch bounds [x, y, w, h]. The PageCache layer is
    /// paired to this row by bounds (layers carry no InpaintId),
    /// the same association the save payload resolves by.
    pub(crate) bounds: [f32; 4],
    /// File name of the owning page (header label).
    pub(crate) image_name: SharedString,
    /// Display title, the legacy per-image ordinal label
    /// ("Inpaint 2"). Recomputed per snapshot; never identity.
    pub(crate) title: SharedString,
    /// Display subtitle: "{image}  •  {w}x{h}  @ {x},{y}" in
    /// the legacy format (the multiplication sign is U+00D7,
    /// the separator U+2022), from the patch bounds.
    pub(crate) subtitle: SharedString,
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
            bounds,
            image_name: SharedString::from(image_name.clone()),
            title: SharedString::from(format!("Inpaint  {ordinal}")),
            subtitle: SharedString::from(format!(
                "{image_name}  \u{2022}  {w:.0}\u{d7}{h:.0}  @ {x:.0},{y:.0}"
            )),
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
    /// Bulk-run gate pushed by the panel (legacy bulk_busy).
    busy: bool,
    /// The patch's actual crop from the PageCache, when the
    /// cache holds runtime pixels for it (LY-01). None paints
    /// the legacy muted placeholder tile.
    thumbnail: Option<Arc<RenderImage>>,
    height: Pixels,
    on_mouse_down: LayerMouseDownHandler,
    on_delete: LayerDeleteHandler,
    on_repaint: LayerRepaintHandler,
}

impl LayerRow {
    pub(crate) fn new(
        data: LayerRowData,
        selected: bool,
        visible: bool,
        height: Pixels,
        on_mouse_down: LayerMouseDownHandler,
        on_delete: LayerDeleteHandler,
        on_repaint: LayerRepaintHandler,
    ) -> Self {
        Self {
            data,
            selected,
            visible,
            busy: false,
            thumbnail: None,
            height,
            on_mouse_down,
            on_delete,
            on_repaint,
        }
    }

    /// Attach the patch's real crop pixels for this frame
    /// (LY-01). None keeps the legacy placeholder tile for
    /// model-only patches.
    pub(crate) fn thumbnail(mut self, thumbnail: Option<Arc<RenderImage>>) -> Self {
        self.thumbnail = thumbnail;
        self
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
        let title_color = if self.selected {
            theme.accent_foreground
        } else if self.visible {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        let subtitle_color = if self.selected {
            theme.accent_foreground
        } else {
            theme.muted_foreground
        };
        // LY-01: the thumbnail is the patch's actual crop when the
        // PageCache holds runtime pixels (Iced painted the layer
        // handle); model-only patches keep Iced's muted placeholder
        // tile - no glyph. Both wear the 3px radius, 18% border,
        // dark backing and 0.45 hidden-layer opacity of the legacy
        // row. Layers carry no InpaintId, so the panel pairs them
        // to rows by bounds (the save payload's rule).
        let crop_selector = layer_crop_selector(id);
        let placeholder_selector = layer_thumb_placeholder_selector(id);
        let thumb_border = crate::shell::theme::hsla([255, 255, 255, 46]);
        let thumb = match self.thumbnail.clone() {
            Some(image) => {
                let mut crop = img(image)
                    .w(px(28.0))
                    .h(px(28.0))
                    .object_fit(ObjectFit::Fill);
                if !self.visible {
                    crop = crop.opacity(0.45);
                }
                div()
                    .debug_selector(move || crop_selector.clone())
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_none()
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(thumb_border)
                    .bg(crate::shell::theme::hsla([20, 20, 25, 230]))
                    .child(crop)
            }
            None => div()
                .debug_selector(move || placeholder_selector.clone())
                .w(px(28.0))
                .h(px(28.0))
                .flex_none()
                .rounded(px(3.0))
                .border_1()
                .border_color(thumb_border)
                .bg(if self.visible {
                    crate::shell::theme::hsla([90, 110, 140, 217])
                } else {
                    crate::shell::theme::hsla([48, 48, 54, 153])
                }),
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
            .px(px(8.0 / 12.0 * rem))
            .py(px(6.0 / 12.0 * rem))
            .rounded(px(6.0))
            .bg(row_bg)
            .flex()
            .items_center()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                on_mouse_down(event, window, cx)
            })
            .child(
                div()
                    .w(px(16.0))
                    .flex_none()
                    .text_size(px(12.0))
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
            .child(thumb)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(title_color)
                            .truncate()
                            .child(self.data.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(subtitle_color)
                            .truncate()
                            .child(self.data.subtitle.clone()),
                    ),
            );
        if self.selected {
            row = row.text_color(theme.accent_foreground);
        }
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
        LayerRowData, layer_delete_selector, layer_repaint_selector, layer_row_selector,
        row_height,
    };
    use gpui_kit::{Pixels, px};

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