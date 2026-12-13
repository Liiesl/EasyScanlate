//! Style preset grid for the Styling panel (issue #127):
//! a horizontally scrollable strip of preset tiles below
//! the sections, mirroring the legacy panel
//! (`ui/src/panel/styling.rs` presets grid).
//!
//! Tiles keep iced's layered look: a filled slot shows the
//! preset's background over the shared transparency
//! checkerboard with an "Aa" in its text colour and its
//! bold/italic face; an empty slot is the checkerboard with
//! a muted ring; a trailing "+" tile captures the current
//! working style. Every tile draws iced's 1px border, which
//! brightens on hover/press (and while its menu is open).
//! Left click applies a preset to the bound entry (disabled
//! while nothing is bound); an empty slot is inert to a left
//! click, as iced's `empty_square` was. Right click on a slot
//! opens the kit context menu - replacing the style or
//! removing the preset - as an overlay: it does not move the
//! grid and dismisses on an outside click, Escape or item
//! activation (SP-10).
//!
//! The slot list itself is the settings store's
//! `StylePresets` (persisted per user in settings, five
//! built-in styles plus empty slots on first run); the
//! panel entity owns add/replace/remove/apply and the
//! write-through persistence. This module is only the
//! RenderOnce strip.

use easyscanlate_model::EntryStyle;
// The full Lucide catalog; the component crate's curated `IconName` has no
// plain circle for the empty scroll hint.
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use crate::features::project::viewer::text::gpui_font_for;
use crate::shell::theme::design_rems;
use crate::shell::theme::{preset_tile_border, preset_tile_border_hover};

/// Tile side in pixels (legacy reduced 56pt square).
const TILE_SIDE: f32 = 36.0;
/// Tile corner radius (legacy `PRESET_RADIUS`).
const TILE_RADIUS: f32 = 5.0;
/// "Aa" size as a fraction of the tile side (legacy
/// `PRESET_SIDE * 0.36`).
const GLYPH_SCALE: f32 = 0.36;
/// Empty-slot ring size (legacy `Icon::Ellipse` at 30%).
const EMPTY_GLYPH_SCALE: f32 = 0.3;
/// "+" size (legacy `Icon::Plus` at 50%).
const ADD_GLYPH_SCALE: f32 = 0.5;

/// Context-menu labels (legacy `preset_menu`).
const MENU_REPLACE: &str = "Replace with current style";
const MENU_REMOVE: &str = "Remove preset";

/// Height reserved under the two tile rows for the horizontal
/// scrollbar (legacy `presets_grid` reserved
/// `scale::s(PRESET_SIDE * 2 + 4 + 10)` for iced's embedded bar).
const SCROLLBAR_GUTTER: f32 = 10.0;

/// Debug selector for the strip's horizontal scrollbar overlay
/// (SP-11: iced wraps the two-row grid in an embedded horizontal
/// scrollable, so its bar is visible whenever the presets overflow).
pub(crate) const PRESETS_SCROLLBAR_SELECTOR: &str = "styling-presets-scrollbar";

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
    /// Slot whose context menu is open (legacy pressed look
    /// and the test's dismissal check).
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

    /// One preset slot: iced's bordered square with the checkerboard
    /// underlay, the preset fill and its "Aa" (empty slots keep the
    /// checkerboard and a muted ring). Right click opens the slot menu.
    fn tile(&self, index: usize, slot: &Option<EntryStyle>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let selector = preset_tile_selector(index);
        let filled = slot.is_some();
        let open = self.menu_index == Some(index);
        let glyph_color = slot
            .as_ref()
            .map_or(theme.muted_foreground, |style| rgba_to_hsla(style.text_color));
        let fill = slot.as_ref().map(|style| rgba_to_hsla(style.bg_color));
        let glyph_font = slot.as_ref().map(|style| gpui_font_for(style, "Aa"));
        let can_apply = self.can_apply;
        let panel = self.panel.clone();
        let menu_panel = self.panel.downgrade();
        let border = if open {
            preset_tile_border_hover()
        } else {
            preset_tile_border()
        };
        let checker_selector = format!("{selector}-checker");

        // The underlay and fill fill the rounded tile (clipped by it);
        // the hairline is the last child painted, so the fill never
        // covers it (legacy drew both on one rounded button surface).
        let mut content = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .overflow_hidden()
            .rounded(px(TILE_RADIUS))
            .child(checkerboard_layer(checker_selector));
        if let Some(fill) = fill {
            content = content.child(div().absolute().size_full().bg(fill));
        }

        let glyph = match glyph_font {
            Some(font) => div()
                .font(font)
                .text_size(px(TILE_SIDE * GLYPH_SCALE))
                .text_color(glyph_color)
                .child("Aa")
                .into_any_element(),
            None => Icon::new(IconName::Circle)
                .with_size(px(TILE_SIDE * EMPTY_GLYPH_SCALE))
                .text_color(glyph_color)
                .into_any_element(),
        };

        // The hairline overlay is the pointer feedback surface (iced's
        // rest/hover/pressed border); the tile keeps the click and
        // context-menu trigger.
        let hairline = div()
            .id(("styling-preset-hairline", index))
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .rounded(px(TILE_RADIUS))
            .border_1()
            .border_color(border)
            .hover(|style| style.border_color(preset_tile_border_hover()))
            .active(|style| style.border_color(preset_tile_border_hover()));

        div()
            .id(("styling-preset", index))
            .debug_selector(move || selector.clone())
            .relative()
            .w(px(TILE_SIDE))
            .h(px(TILE_SIDE))
            .flex_none()
            .rounded(px(TILE_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .child(content)
            .child(glyph)
            .child(hairline)
            .on_click(move |_event, _window, cx| {
                if filled && can_apply {
                    panel.update(cx, |this, cx| this.apply_preset(index, cx));
                }
            })
            .context_menu(move |menu, _window, cx| {
                let popup = cx.entity();
                _ = menu_panel.update(cx, |this, cx| this.on_preset_menu_opened(index, popup, cx));
                let replace_panel = menu_panel.clone();
                let menu = menu.accessibility_label(format!("Preset {} actions", index + 1));
                let mut menu = menu.item(
                    PopupMenuItem::new(MENU_REPLACE).on_click(move |_event, _window, cx| {
                        replace_panel.update(cx, |this, cx| this.replace_preset(index, cx));
                    }),
                );
                if filled {
                    let remove_panel = menu_panel.clone();
                    menu = menu.item(
                        PopupMenuItem::new(MENU_REMOVE).on_click(move |_event, _window, cx| {
                            remove_panel.update(cx, |this, cx| this.remove_preset(index, cx));
                        }),
                    );
                }
                menu
            })
    }

    /// The "+" add tile: iced's plain fill with a muted plus.
    fn add_tile(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let panel = self.panel.clone();
        div()
            .id("styling-preset-add")
            .debug_selector(|| "styling-preset-add".to_string())
            .relative()
            .w(px(TILE_SIDE))
            .h(px(TILE_SIDE))
            .flex_none()
            .rounded(px(TILE_RADIUS))
            .bg(theme.muted)
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_event, _window, cx| {
                panel.update(cx, |this, cx| this.add_preset_from_working(cx));
            })
            .child(
                Icon::new(IconName::Plus)
                    .with_size(px(TILE_SIDE * ADD_GLYPH_SCALE))
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .id("styling-preset-add-hairline")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
                    .rounded(px(TILE_RADIUS))
                    .border_1()
                    .border_color(preset_tile_border())
                    .hover(|style| style.border_color(preset_tile_border_hover()))
                    .active(|style| style.border_color(preset_tile_border_hover())),
            )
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
        tiles.push(self.add_tile(cx).into_any_element());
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
        div()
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
                // Iced's `presets_grid` scrolls the two-row strip in an
                // embedded horizontal scrollable. The kit paints its
                // scrollbar as an overlay, so the strip reserves iced's
                // 10px gutter below the tiles and pins the bar there.
                div()
                    .relative()
                    .h(px(TILE_SIDE * 2.0 + 4.0 + SCROLLBAR_GUTTER))
                    .child(
                        div()
                            .id("styling-presets-scroll")
                            .debug_selector(|| "styling-presets-scroll".to_string())
                            .w_full()
                            .h(px(TILE_SIDE * 2.0 + 4.0))
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .overflow_x_scroll()
                            .track_scroll(&self.scroll_handle)
                            .children(columns),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .debug_selector(|| PRESETS_SCROLLBAR_SELECTOR.to_string())
                            .child(Scrollbar::horizontal(&self.scroll_handle)),
                    ),
            )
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
