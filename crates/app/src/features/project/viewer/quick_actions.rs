//! Bottom-left viewer quick actions (P8 visual VW-05, issue
//! #412): the GPUI port of Iced's floating page nav
//! (ui/src/main_area/viewer/interaction.rs, constants.rs,
//! mod.rs draw_overlay_buttons).
//!
//! Legacy semantics kept exactly:
//!
//! - One 8px-gap column, 12px inset from the current pane's
//!   bottom-left: a 36px GoTop circle, the 84x32 Save chip
//!   (14px download icon + 12px label) and a 36px GoBottom
//!   circle, all on the dark 70% viewer chrome with the 82%
//!   hover fill (Iced TOOLBAR_BG/TOOLBAR_HOVER_BG, the same
//!   bytes the theme calls PANEL_BG/PANEL_HOVER).
//! - Up and Down jump to the content ends, not by a viewport
//!   page (legacy target 0 / content_height - viewport_height).
//! - Save opens the save/image split menu at the chip's right,
//!   not below it (kit Anchor::LeftCenter, the legacy
//!   SAVE_MENU_GAP beside the chip).
//! - No quick actions in a manual mode, and none over
//!   Compare's original pane: the column belongs to the
//!   current pane, which is the full viewport in View.
//!
//! A value-like RenderOnce (coding-guides: controlled
//! values): the hosting panel supplies the jump/menu
//! callbacks and the current-pane inset, and the component
//! owns no scroll or menu state. The panel places it, so the
//! same pure helpers ([current_pane_left], [visible_for])
//! decide where and whether it paints.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::h_flex;
use gpui_kit::{
    Anchor, App, Bounds, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, Rems, Styled as _, Window, div, px,
};

use super::super::commands::EditorViewMode;
use super::compare::{COMPARE_PANE_GAP, CompareConfig, PaneKind};
use crate::shell::theme::{
    design_rems, panel_bg, panel_hover, panel_pressed, viewer_chip_text,
};

/// Debug selector for the quick-action column.
pub const QUICK_ACTIONS_SELECTOR: &str = "viewer-quick-actions";
/// Debug selector wrapping the GoTop circle.
pub const QUICK_ACTIONS_TOP_SELECTOR: &str = "viewer-quick-actions-top";
/// Debug selector wrapping the Save chip.
pub const QUICK_ACTIONS_SAVE_SELECTOR: &str = "viewer-quick-actions-save";
/// Debug selector wrapping the GoBottom circle.
pub const QUICK_ACTIONS_BOTTOM_SELECTOR: &str = "viewer-quick-actions-bottom";

/// Inset from the current pane's left and bottom edges
/// (legacy OVERLAY_BTN_MARGIN).
pub const QUICK_ACTIONS_INSET: Rems = design_rems(12.0);
/// Gap between the stacked controls (legacy OVERLAY_BTN_GAP).
pub const QUICK_ACTIONS_GAP: Rems = design_rems(8.0);
/// Diameter of the Up/Down circles (legacy OVERLAY_CIRCLE_DIAMETER).
pub const QUICK_ACTIONS_CIRCLE: Rems = design_rems(36.0);
/// Save chip width (legacy OVERLAY_SAVE_WIDTH).
pub const QUICK_ACTIONS_SAVE_WIDTH: Rems = design_rems(84.0);
/// Save chip height (legacy OVERLAY_SAVE_HEIGHT).
pub const QUICK_ACTIONS_SAVE_HEIGHT: Rems = design_rems(32.0);
/// Save chip corner radius (legacy 8px rounded rectangle).
pub const QUICK_ACTIONS_SAVE_RADIUS: Rems = design_rems(8.0);
/// Icon size inside both control shapes (legacy 14px glyphs).
const QUICK_ACTIONS_ICON: Rems = design_rems(14.0);
/// Save label size (legacy 12px text).
const QUICK_ACTIONS_LABEL: Rems = design_rems(12.0);
/// Icon-to-label gap inside the Save chip (legacy 6px).
const QUICK_ACTIONS_ICON_GAP: Rems = design_rems(6.0);

/// Whether the quick-action column paints for a pane: a manual
/// mode hides it everywhere (legacy show_overlay_buttons false),
/// and Compare's original pane is a pure raster with no chrome.
pub fn visible_for(config: CompareConfig, pane: PaneKind) -> bool {
    !config.manual_active && pane == PaneKind::Current
}

/// Left edge of the current pane relative to the viewer origin. The
/// element publishes the current pane's bounds, not the full viewport
/// (element.rs measure_bounds), so View's pane starts at 0 and
/// Compare's pane starts after the equally wide original pane and the
/// legacy 2px split gap.
pub fn current_pane_left(pane_bounds: Bounds<Pixels>, mode: EditorViewMode) -> Pixels {
    match mode {
        EditorViewMode::View => px(0.0),
        EditorViewMode::Compare => pane_bounds.size.width + px(COMPARE_PANE_GAP),
    }
}

/// The three legacy overlay controls, in Iced's column order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    GoTop,
    Save,
    GoBottom,
}

impl QuickAction {
    /// Column order, top to bottom (legacy OverlayButton::column).
    pub const ALL: [Self; 3] = [Self::GoTop, Self::Save, Self::GoBottom];

    /// Debug selector wrapping this control.
    pub fn selector(self) -> &'static str {
        match self {
            Self::GoTop => QUICK_ACTIONS_TOP_SELECTOR,
            Self::Save => QUICK_ACTIONS_SAVE_SELECTOR,
            Self::GoBottom => QUICK_ACTIONS_BOTTOM_SELECTOR,
        }
    }

    /// Accessible name (the legacy controls were icon-only).
    pub fn label(self) -> &'static str {
        match self {
            Self::GoTop => "Go to top",
            Self::Save => "Save menu",
            Self::GoBottom => "Go to bottom",
        }
    }
}

/// The bottom-left column: Up, Save (menu trigger), Down. The
/// caller positions the column over the current pane and gates
/// it with [visible_for].
#[derive(IntoElement)]
pub struct QuickActions {
    on_go_top: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    on_go_bottom: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    save_menu: Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>,
}

impl QuickActions {
    pub fn new(
        on_go_top: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        on_go_bottom: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        save_menu: Rc<
            dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
        >,
    ) -> Self {
        Self {
            on_go_top,
            on_go_bottom,
            save_menu,
        }
    }

    /// One circular icon button on the dark viewer chrome.
    fn circle(
        id: &'static str,
        selector: &'static str,
        icon: IconName,
        action: QuickAction,
        rem: Pixels,
        handler: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        cx: &App,
    ) -> impl IntoElement {
        let side = QUICK_ACTIONS_CIRCLE.to_pixels(rem);
        Button::new(id)
            .custom(chip_variant(cx))
            .accessibility_label(action.label())
            .tooltip(action.label())
            .on_click(move |event, window, cx| handler(event, window, cx))
            .w(QUICK_ACTIONS_CIRCLE)
            .h(QUICK_ACTIONS_CIRCLE)
            .flex_none()
            .rounded(px(f32::from(side) / 2.0))
            .bg(panel_bg())
            .debug_selector(move || selector.to_string())
            .child(
                Icon::new(icon)
                    .size(QUICK_ACTIONS_ICON)
                    .text_color(viewer_chip_text()),
            )
    }
}

/// The kit custom variant carries the legacy hover/active fills:
/// the ghost variant's own hover is the 8% row wash, which would
/// wash the dark chip out instead of lightening it.
fn chip_variant(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .foreground(viewer_chip_text())
        .hover(panel_hover())
        .active(panel_pressed())
}

impl RenderOnce for QuickActions {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rem = window.rem_size();

        let top = Self::circle(
            "viewer-quick-actions-top",
            QUICK_ACTIONS_TOP_SELECTOR,
            IconName::ArrowUp,
            QuickAction::GoTop,
            rem,
            self.on_go_top,
            cx,
        );
        let bottom = Self::circle(
            "viewer-quick-actions-bottom",
            QUICK_ACTIONS_BOTTOM_SELECTOR,
            IconName::ArrowDown,
            QuickAction::GoBottom,
            rem,
            self.on_go_bottom,
            cx,
        );

        let menu = self.save_menu;
        let save = Button::new("viewer-quick-actions-save")
            .custom(chip_variant(cx))
            .accessibility_label(QuickAction::Save.label())
            .tooltip(QuickAction::Save.label())
            .w(QUICK_ACTIONS_SAVE_WIDTH)
            .h(QUICK_ACTIONS_SAVE_HEIGHT)
            .flex_none()
            .rounded(QUICK_ACTIONS_SAVE_RADIUS.to_pixels(rem))
            .bg(panel_bg())
            .debug_selector(|| QUICK_ACTIONS_SAVE_SELECTOR.to_string())
            .child(
                h_flex()
                    .items_center()
                    .gap(QUICK_ACTIONS_ICON_GAP)
                    .child(
                        Icon::new(IconName::Download)
                            .size(QUICK_ACTIONS_ICON)
                            .text_color(viewer_chip_text()),
                    )
                    .child(
                        div()
                            .text_size(QUICK_ACTIONS_LABEL)
                            .text_color(viewer_chip_text())
                            .child("Save"),
                    ),
            )
            .dropdown_menu_with_anchor(Anchor::LeftCenter, move |menu_builder, window, cx| {
                menu(menu_builder, window, cx)
            });

        div()
            .debug_selector(|| QUICK_ACTIONS_SELECTOR.to_string())
            .flex()
            .flex_col()
            .gap(QUICK_ACTIONS_GAP)
            .child(top)
            .child(save)
            .child(bottom)
    }
}
