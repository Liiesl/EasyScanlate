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
//! inpaint.rs): an eye-state thumbnail placeholder (the model
//! carries bounds only; runtime pixels belong to the Phase 5
//! PageCache, out of scope here), the "Inpaint N" title, the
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

use easyscanlate_model::{ImageId, InpaintId};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use crate::shell::scale::{self, TEXT_BODY, TEXT_LABEL, TEXT_SMALL};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LayerRowData {
    /// Stable patch identity; the row's element-id key.
    pub(crate) id: InpaintId,
    /// Owning page, used to group the flat patch list under the
    /// Iced per-image headers.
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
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
        // Model-only patches have no runtime pixels yet (the
        // Phase 5 PageCache owns those), so the thumbnail is the
        // legacy fallback: a blue-grey tile with the image glyph,
        // dimmed while the panel-global layer is hidden.
        let thumb_bg = if self.visible {
            crate::shell::theme::hsla([90, 110, 140, 217])
        } else {
            crate::shell::theme::hsla([48, 48, 54, 153])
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
            .px(scale::s(8.0))
            .py(scale::s(6.0))
            .rounded(scale::s(6.0))
            .bg(row_bg)
            .flex()
            .items_center()
            .gap(scale::s(8.0))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                on_mouse_down(event, window, cx)
            })
            .child(
                div()
                    .w(scale::s(16.0))
                    .flex_none()
                    .text_size(scale::s(TEXT_BODY))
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
                    .w(scale::s(28.0))
                    .h(scale::s(28.0))
                    .flex_none()
                    .rounded(scale::s(3.0))
                    .bg(thumb_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child(IconName::Image),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(scale::s(1.0))
                    .child(
                        div()
                            .text_size(scale::s(TEXT_LABEL))
                            .text_color(title_color)
                            .truncate()
                            .child(self.data.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(scale::s(TEXT_SMALL))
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