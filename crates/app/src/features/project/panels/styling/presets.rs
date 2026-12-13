//! Style preset grid for the Styling panel (issue #127):
//! a horizontally scrollable strip of preset tiles below
//! the sections, mirroring the legacy panel
//! (`ui/src/panel/styling.rs` presets grid).
//!
//! Tiles: a filled slot shows the preset's background over
//! the shared transparency checkerboard with "Aa" in its
//! text color (bold/italic carried by the font style); an
//! empty slot is a muted tile; a trailing
//! "+" tile captures the current working style. Left click
//! applies a preset to the bound entry (disabled while
//! nothing is bound); clicking a tile's menu affordance
//! (right click, or a plain click on an empty slot) opens
//! the per-slot actions the panel renders under the grid:
//! replace with the current style, or remove the preset.
//!
//! The slot list itself is the settings store's
//! `StylePresets` (persisted per user in settings, five
//! built-in styles plus empty slots on first run); the
//! panel entity owns add/replace/remove/apply and the
//! write-through persistence. This module is only the
//! RenderOnce strip.

use easyscanlate_model::EntryStyle;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use crate::shell::theme::design_rems;
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

/// Tile side in pixels (legacy reduced 56pt square).
const TILE_SIDE: f32 = 36.0;

/// Stable debug selector for one preset tile, by slot index.
pub(crate) fn preset_tile_selector(index: usize) -> String {
    format!("styling-preset-{index}")
}

/// Side of one transparency-checkerboard tile, in pixels
/// (the legacy preset underlay used an 8px bitmap checker).
const CHECKER_TILE: f32 = 8.0;
/// The legacy checkerboard pair (`CHECKER_LIGHT` /
/// `CHECKER_DARK` in `ui/src/panel/styling.rs`, named in the
/// iced picker's style comments as `#E6E6E6` / `#C8C8C8`).
const CHECKER_LIGHT: [u8; 4] = [230, 230, 230, 255];
const CHECKER_DARK: [u8; 4] = [200, 200, 200, 255];

/// Transparency checkerboard behind a semi-transparent color
/// fill (library/recents swatches, picker previews and preset
/// tiles). GPUI's `checkerboard` paints only the alternating
/// cells, so the light tile is a solid base and the dark tile
/// is the pattern layer on top (legacy even cells were light).
pub(crate) fn checkerboard_layer(selector: String) -> impl IntoElement {
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .size_full()
        .bg(rgba_to_hsla(CHECKER_LIGHT))
        .child(
            div()
                .absolute()
                .size_full()
                .bg(checkerboard(rgba_to_hsla(CHECKER_DARK), CHECKER_TILE)),
        )
}

/// RGBA bytes to a GPUI color, at the UI boundary (the
/// domain style stays plain bytes in the model crate).
pub(crate) fn rgba_to_hsla(rgba: [u8; 4]) -> Hsla {
    Rgba {
        r: f32::from(rgba[0]) / 255.0,
        g: f32::from(rgba[1]) / 255.0,
        b: f32::from(rgba[2]) / 255.0,
        a: f32::from(rgba[3]) / 255.0,
    }
    .into()
}

/// The preset strip: value-like (RenderOnce), built from
/// the panel's slot snapshot each frame. Clicks report to
/// the panel entity, which alone decides what they mean
/// (apply / add / slot menu), keeping this strip stateless.
#[derive(IntoElement)]
pub(crate) struct PresetsGrid {
    presets: Vec<Option<EntryStyle>>,
    can_apply: bool,
    menu_index: Option<usize>,
    panel: Entity<super::StylingPanel>,
    scroll_handle: ScrollHandle,
}

impl PresetsGrid {
    pub(crate) fn new(
        presets: Vec<Option<EntryStyle>>,
        can_apply: bool,
        menu_index: Option<usize>,
        panel: Entity<super::StylingPanel>,
        scroll_handle: ScrollHandle,
    ) -> Self {
        Self {
            presets,
            can_apply,
            menu_index,
            panel,
            scroll_handle,
        }
    }

    fn tile(&self, index: usize, slot: &Option<EntryStyle>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let selector = preset_tile_selector(index);
        let (background, glyph_color, glyph) = match slot {
            Some(style) => (
                rgba_to_hsla(style.bg_color),
                rgba_to_hsla(style.text_color),
                SharedString::from("Aa"),
            ),
            None => {
                let mut muted = theme.muted;
                muted.a = 0.35;
                (muted, theme.muted_foreground, SharedString::from("·"))
            }
        };
        let can_apply = self.can_apply;
        let filled = slot.is_some();
        let apply_panel = self.panel.clone();
        let menu_panel = self.panel.clone();
        let checker_selector = format!("{selector}-checker");
        div()
            .id(("styling-preset", index))
            .debug_selector(move || selector.clone())
            .relative()
            .overflow_hidden()
            .w(px(TILE_SIDE))
            .h(px(TILE_SIDE))
            .flex_none()
            .rounded(px(5.0))
            .text_color(glyph_color)
            .flex()
            .items_center()
            .justify_center()
            .child(checkerboard_layer(checker_selector))
            .child(div().absolute().size_full().bg(background))
            .on_click(move |_event, _window, cx| {
                apply_panel.update(cx, |this, cx| {
                    if filled && can_apply {
                        this.apply_preset(index, cx);
                    } else {
                        this.show_preset_menu(index, cx);
                    }
                });
            })
            .on_mouse_down(MouseButton::Right, move |_event, _window, cx| {
                menu_panel.update(cx, |this, cx| this.show_preset_menu(index, cx));
            })
            .child(div().text_size(TEXT_LABEL).child(glyph))
    }
}

impl RenderOnce for PresetsGrid {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mut tiles: Vec<AnyElement> = self
            .presets
            .iter()
            .enumerate()
            .map(|(index, slot)| self.tile(index, slot, cx).into_any_element())
            .collect();
        // The "+" add tile captures the current working style.
        let panel = self.panel.clone();
        tiles.push(
            div()
                .id("styling-preset-add")
                .debug_selector(|| "styling-preset-add".to_string())
                .w(px(TILE_SIDE))
                .h(px(TILE_SIDE))
                .flex_none()
                .rounded(px(5.0))
                .bg(theme.muted)
                .text_color(theme.muted_foreground)
                .flex()
                .items_center()
                .justify_center()
                .on_click(move |_event, _window, cx| {
                    panel.update(cx, |this, cx| this.add_preset_from_working(cx));
                })
                .child(div().text_size(TEXT_LABEL).child("+"))
                .into_any_element(),
        );
        // Iced lays the presets out as two rows of columns inside a
        // horizontal scroller (ui/src/panel/styling.rs presets_grid).
        // One long wrapping row overflowed the panel and clipped the
        // '+' tile.
        let mut columns: Vec<AnyElement> = Vec::with_capacity(tiles.len().div_ceil(2));
        while !tiles.is_empty() {
            let top = tiles.remove(0);
            let bottom = if tiles.is_empty() {
                div().w(px(TILE_SIDE)).h(px(TILE_SIDE)).into_any_element()
            } else {
                tiles.remove(0)
            };
            columns.push(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(4.0))
                    .child(top)
                    .child(bottom)
                    .into_any_element(),
            );
        }
        let mut root = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(design_rems(12.0))
                    .text_color(theme.muted_foreground)
                    .child("Presets"),
            )
            .child(
                div()
                    .id("styling-presets-scroll")
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle)
                    .children(columns),
            );
        if let Some(index) = self.menu_index {
            let replace_panel = self.panel.clone();
            let remove_panel = self.panel.clone();
            let close_panel = self.panel.clone();
            root = root.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(theme.muted_foreground)
                            .child(format!("Preset {}", index + 1)),
                    )
                    .child(
                        Button::new("styling-preset-replace")
                            .small()
                            .label("Replace with current style")
                            .on_click(move |_event, _window, cx| {
                                replace_panel
                                    .update(cx, |this, cx| this.replace_preset(index, cx));
                            }),
                    )
                    .child(
                        Button::new("styling-preset-remove")
                            .small()
                            .danger()
                            .label("Remove preset")
                            .disabled(
                                self.presets.get(index).is_none_or(Option::is_none),
                            )
                            .on_click(move |_event, _window, cx| {
                                remove_panel
                                    .update(cx, |this, cx| this.remove_preset(index, cx));
                            }),
                    )
                    .child(
                        Button::new("styling-preset-menu-close")
                            .small()
                            .ghost()
                            .label("Close")
                            .on_click(move |_event, _window, cx| {
                                close_panel
                                    .update(cx, |this, cx| this.hide_preset_menu(cx));
                            }),
                    ),
            );
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::preset_tile_selector;

    #[test]
    fn tile_selector_is_stable_by_index() {
        assert_eq!(preset_tile_selector(0), "styling-preset-0");
        assert_eq!(preset_tile_selector(7), preset_tile_selector(7));
        assert_ne!(preset_tile_selector(7), preset_tile_selector(8));
    }
}