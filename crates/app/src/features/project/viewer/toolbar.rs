//! The selected-entry toolbar (issue #146, plan 7.4):
//! the floating Rename/Delete bar over the selected
//! entry, as a value-like RenderOnce of real kit
//! Buttons hosted by the ViewerPanel (the mode-pill
//! pattern, #144). A third Revert button appears only
//! when the entry carries a view-quad override: Iced drew
//! that action as a canvas chip beside the rotate knob
//! (VW-06); the kit bar keeps it on the canvas with an
//! accessible name instead of leaving only the context
//! menu.
//!
//! Why real buttons over painted quads: the kit
//! Button owns its accessible name, tooltip, focus,
//! and activation contract (accessibility.md); the
//! painted element hit region (hit_test toolbar_rect,
//! #138) cannot announce or focus anything. The
//! panel positions this bar from the last prepaint's
//! published selected-entry bounds (ViewerState,
//! panel-relative) - the one-frame-lag rect plan 7.4
//! accepts for render-computed overlays.
//!
//! Visual parity (VW-13, issue #420): Iced draws the bar
//! as a 56x22 strip of two flush 28x22 chips - dark 70%
//! translucent fill, 4px radii, 12px Pencil/Trash2
//! glyphs, 5px below the entry - not text labels.
//! bootstrap registers AllAssets (the complete Lucide
//! catalog), so the chips carry the real icons; the
//! labels remain the accessible names and tooltips.
//! Revert (VW-06) appends a third flush chip.
//!
//! Focus contract: a button press focuses the
//! button; the panel handler restores the viewer
//! focus handle before returning (toolbar.rs
//! handler contract, wired in editor_view.rs), so
//! arrow/delete keys keep working after a click or
//! a keyboard activation. Delete applies through
//! the editor (ViewerPanelEvent); Rename opens the
//! inline editor (#145) on the panel directly, and
//! that session restores focus on close.

use std::rc::Rc;

use easyscanlate_model::{EntryId, InpaintId};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::{
    App, Bounds, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Rems, RenderOnce, Size, StatefulInteractiveElement as _, Styled, Window, div, point, px, rems,
};

use super::hit_test::TOOLBAR_GAP;
use crate::shell::theme::{design_rems, panel_bg, panel_hover, panel_pressed, viewer_chip_text};

/// Debug selector for the whole entry toolbar.
pub(crate) const ENTRY_TOOLBAR_SELECTOR: &str = "viewer-entry-toolbar";
/// Debug selector wrapping the Rename button.
pub(crate) const ENTRY_TOOLBAR_RENAME_SELECTOR: &str = "viewer-entry-toolbar-rename";
/// Debug selector wrapping the Delete button.
pub(crate) const ENTRY_TOOLBAR_DELETE_SELECTOR: &str = "viewer-entry-toolbar-delete";
/// Debug selector wrapping the Revert button.
pub(crate) const ENTRY_TOOLBAR_REVERT_SELECTOR: &str = "viewer-entry-toolbar-revert";

/// Width of one icon chip (legacy button_width: the 22px
/// toolbar height plus 6px of padding). The panel derives
/// the px size from the window rem, so the strip tracks
/// app zoom like the legacy scale.
pub(crate) const ENTRY_TOOLBAR_BUTTON_WIDTH: Rems = design_rems(28.0);
/// Entry toolbar height (legacy TOOLBAR_HEIGHT), shared by
/// the chips and the placement derivation.
pub(crate) const ENTRY_TOOLBAR_HEIGHT: Rems = design_rems(22.0);
/// Chip corner radius (legacy 4px rounded rectangle).
const ENTRY_TOOLBAR_RADIUS: Rems = design_rems(4.0);
/// Icon size inside a chip (legacy 12px glyph).
const ENTRY_TOOLBAR_ICON: Rems = design_rems(12.0);

/// The bar's footprint: one flush chip per visible button
/// (Revert only for a view-quad override), the legacy 56px
/// Rename/Delete strip or its 84px three-chip form.
pub(crate) fn entry_toolbar_width(show_revert: bool) -> Rems {
    let count = if show_revert { 3.0 } else { 2.0 };
    rems(ENTRY_TOOLBAR_BUTTON_WIDTH.0 * count)
}

/// One entry-toolbar command. Declaration order is
/// the legacy toolbar_buttons() order (Rename,
/// Delete - motion.rs), followed by the canvas Revert
/// action Iced drew beside the rotate knob (VW-06).
/// The painted 56px hit region (#138) still sequences
/// only Rename/Delete (index 0/1); Revert is a real kit
/// button whose clicks report through its own handler,
/// never through that strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryToolbarButton {
    Rename,
    Delete,
    Revert,
}

impl EntryToolbarButton {
    /// Every button, left to right.
    pub(crate) const ALL: [Self; 3] = [Self::Rename, Self::Delete, Self::Revert];

    /// The button at a painted hit-region index
    /// (#138 toolbar sequencing), if valid.
    pub(crate) fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// Painted hit-region index (legacy order).
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Rename => 0,
            Self::Delete => 1,
            Self::Revert => 2,
        }
    }

    /// Accessible name and tooltip: the chip is icon-only,
    /// but the control must still announce its action.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::Delete => "Delete",
            Self::Revert => "Revert",
        }
    }

    /// Chip glyph (legacy toolbar_buttons Pencil/Trash2, and
    /// the VW-06 canvas Revert Undo2). The shared Lucide
    /// catalog ships Trash rather than the legacy Trash2 name.
    pub(crate) fn icon(self) -> IconName {
        match self {
            Self::Rename => IconName::Pencil,
            Self::Delete => IconName::Trash,
            Self::Revert => IconName::Undo2,
        }
    }

    /// Debug selector wrapping this button.
    pub(crate) fn selector(self) -> &'static str {
        match self {
            Self::Rename => ENTRY_TOOLBAR_RENAME_SELECTOR,
            Self::Delete => ENTRY_TOOLBAR_DELETE_SELECTOR,
            Self::Revert => ENTRY_TOOLBAR_REVERT_SELECTOR,
        }
    }
}

/// Panel-relative origin for the toolbar bar: centred
/// on the entry horizontally (clamped inside the
/// viewport width), below the entry when the bar
/// fits there, above it otherwise (the legacy
/// toolbar_rect placement, generalised from the
/// 56px icon strip to the bar size the panel
/// actually renders). Entry bounds and viewport are
/// panel-relative; the result is the absolute
/// positioning origin inside the panel.
pub(crate) fn placement(
    entry_bounds: Bounds<Pixels>,
    viewport_size: Size<Pixels>,
    bar_size: Size<Pixels>,
) -> Point<Pixels> {
    let viewport_width = f32::from(viewport_size.width);
    let viewport_height = f32::from(viewport_size.height);
    let bar_width = f32::from(bar_size.width);
    let bar_height = f32::from(bar_size.height);
    let x = (f32::from(entry_bounds.origin.x + entry_bounds.size.width / 2.0) - bar_width / 2.0)
        .clamp(0.0, (viewport_width - bar_width).max(0.0));
    let below = f32::from(entry_bounds.origin.y + entry_bounds.size.height) + TOOLBAR_GAP;
    let y = if below + bar_height <= viewport_height {
        below
    } else {
        (f32::from(entry_bounds.origin.y) - bar_height - TOOLBAR_GAP).max(0.0)
    };
    point(px(x), px(y))
}

/// The floating entry toolbar: a value-like
/// RenderOnce built per frame by the hosting panel
/// when an entry is selected and its published
/// bounds are known. Clicks report the button to
/// the panel handler, which owns the model effect
/// and the focus restore.
#[derive(IntoElement)]
pub(crate) struct EntryToolbar {
    entry: EntryId,
    show_revert: bool,
    on_action: Option<Rc<dyn Fn(EntryToolbarButton, &mut Window, &mut App) + 'static>>,
}

impl EntryToolbar {
    pub(crate) fn new(entry: EntryId) -> Self {
        Self {
            entry,
            show_revert: false,
            on_action: None,
        }
    }

    /// Show the Revert button. The host sets this from the
    /// entry's view-quad override: Iced drew the chip only
    /// while a transform could be reverted (VW-06).
    pub(crate) fn show_revert(mut self, show: bool) -> Self {
        self.show_revert = show;
        self
    }

    /// Intent handler for either button. The handler
    /// must restore viewer focus before returning
    /// (the toolbar focus contract above).
    pub(crate) fn on_action<F>(mut self, handler: F) -> Self
    where
        F: Fn(EntryToolbarButton, &mut Window, &mut App) + 'static,
    {
        self.on_action = Some(Rc::new(handler));
        self
    }

    fn render_button(
        self_button: EntryToolbarButton,
        entry: EntryId,
        handler: Option<Rc<dyn Fn(EntryToolbarButton, &mut Window, &mut App) + 'static>>,
        rem: Pixels,
        cx: &App,
    ) -> Div {
        let id = match self_button {
            EntryToolbarButton::Rename => "viewer-entry-rename",
            EntryToolbarButton::Delete => "viewer-entry-delete",
            EntryToolbarButton::Revert => "viewer-entry-revert",
        };
        let button_id = gpui_kit::SharedString::from(format!("{id}-{}", entry.0));
        let radius = ENTRY_TOOLBAR_RADIUS.to_pixels(rem);
        let mut button = Button::new(button_id)
            .custom(chip_variant(cx))
            .accessibility_label(self_button.label())
            .tooltip(self_button.label())
            .w(ENTRY_TOOLBAR_BUTTON_WIDTH)
            .h(ENTRY_TOOLBAR_HEIGHT)
            // Iced's action chips are icon-only squares with no
            // padding; the kit's default horizontal padding would
            // clip the 12px glyph in a 28px chip.
            .px(px(0.0))
            .flex_none()
            .rounded(px(f32::from(radius)))
            .bg(panel_bg())
            .child(
                Icon::new(self_button.icon())
                    .size(ENTRY_TOOLBAR_ICON)
                    .text_color(viewer_chip_text()),
            );
        if let Some(handler) = handler {
            button = button.on_click(move |_event, window, cx| handler(self_button, window, cx));
        }
        div()
            .debug_selector(move || self_button.selector().to_string())
            .child(button)
    }
}

/// The kit custom variant carries the legacy chip fills: the
/// ghost variant's own hover is the 8% row wash, which would
/// wash the dark chip out instead of lightening it.
fn chip_variant(cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .foreground(viewer_chip_text())
        .hover(panel_hover())
        .active(panel_pressed())
}

impl RenderOnce for EntryToolbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handler = self.on_action.clone();
        let show_revert = self.show_revert;
        let rem = window.rem_size();
        h_flex()
            .debug_selector(|| ENTRY_TOOLBAR_SELECTOR.to_string())
            .children(
                EntryToolbarButton::ALL
                    .into_iter()
                    .filter(move |button| *button != EntryToolbarButton::Revert || show_revert)
                    .map(|button| {
                        Self::render_button(button, self.entry, handler.clone(), rem, cx)
                    }),
            )
    }
}

/// Debug selector for the whole selected-patch toolbar.
pub(crate) const PATCH_TOOLBAR_SELECTOR: &str = "viewer-patch-toolbar";
/// Debug selector wrapping the patch toolbar's Delete button.
pub(crate) const PATCH_TOOLBAR_DELETE_SELECTOR: &str = "viewer-patch-toolbar-delete";
/// Debug selector wrapping the patch toolbar's Repaint button.
pub(crate) const PATCH_TOOLBAR_REPAINT_SELECTOR: &str = "viewer-patch-toolbar-repaint";

/// Selected-patch toolbar width in rem (two labelled small
/// buttons; the panel derives the px width from the window rem
/// size so placement tracks app zoom).
pub(crate) const PATCH_TOOLBAR_WIDTH_REM: f32 = 10.0;
/// Selected-patch toolbar height in rem (the small button
/// height; placement reads the same derivation).
pub(crate) const PATCH_TOOLBAR_HEIGHT_REM: f32 = 2.0;

/// One selected-patch command. Declaration order is the legacy
/// inpaint_toolbar_buttons() order (Delete, Repaint - motion.rs
/// and event.rs InpaintToolbarAction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PatchToolbarButton {
    Delete,
    Repaint,
}

impl PatchToolbarButton {
    /// Both buttons, left to right (legacy order).
    pub(crate) const ALL: [Self; 2] = [Self::Delete, Self::Repaint];

    /// Visible label; also the accessible name.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Delete => "Delete",
            Self::Repaint => "Repaint",
        }
    }

    /// Debug selector wrapping this button.
    pub(crate) fn selector(self) -> &'static str {
        match self {
            Self::Delete => PATCH_TOOLBAR_DELETE_SELECTOR,
            Self::Repaint => PATCH_TOOLBAR_REPAINT_SELECTOR,
        }
    }
}

/// The floating selected-patch toolbar (LY-02): the legacy
/// Delete/Repaint pair (ui/src/main_area/viewer/draw.rs
/// draw_inpaint_decorations) as real kit buttons, positioned by
/// the hosting panel from the current render's patch rect. The
/// panel handler owns the model effect and restores viewer focus.
#[derive(IntoElement)]
pub(crate) struct PatchToolbar {
    patch: InpaintId,
    on_action: Option<Rc<dyn Fn(PatchToolbarButton, &mut Window, &mut App) + 'static>>,
}

impl PatchToolbar {
    pub(crate) fn new(patch: InpaintId) -> Self {
        Self {
            patch,
            on_action: None,
        }
    }

    /// Intent handler for either button. The handler must
    /// restore viewer focus before returning (the toolbar focus
    /// contract above).
    pub(crate) fn on_action<F>(mut self, handler: F) -> Self
    where
        F: Fn(PatchToolbarButton, &mut Window, &mut App) + 'static,
    {
        self.on_action = Some(Rc::new(handler));
        self
    }

    fn render_button(
        button: PatchToolbarButton,
        patch: InpaintId,
        handler: Option<Rc<dyn Fn(PatchToolbarButton, &mut Window, &mut App) + 'static>>,
    ) -> Div {
        let id = match button {
            PatchToolbarButton::Delete => "viewer-patch-delete",
            PatchToolbarButton::Repaint => "viewer-patch-repaint",
        };
        let button_id = gpui_kit::SharedString::from(format!("{id}-{}", patch.0));
        let mut element = Button::new(button_id)
            .ghost()
            .small()
            .label(button.label())
            .tooltip(button.label());
        if let Some(handler) = handler {
            element = element.on_click(move |_event, window, cx| handler(button, window, cx));
        }
        div()
            .debug_selector(move || button.selector().to_string())
            .child(element)
    }
}

impl RenderOnce for PatchToolbar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let handler = self.on_action.clone();
        h_flex()
            .debug_selector(|| PATCH_TOOLBAR_SELECTOR.to_string())
            .gap_1()
            .children(
                PatchToolbarButton::ALL
                    .into_iter()
                    .map(|button| Self::render_button(button, self.patch, handler.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use easyscanlate_model::{EntryId, InpaintId};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Bounds, Context, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px, size,
    };

    use super::{
        ENTRY_TOOLBAR_BUTTON_WIDTH, ENTRY_TOOLBAR_DELETE_SELECTOR, ENTRY_TOOLBAR_HEIGHT,
        ENTRY_TOOLBAR_RENAME_SELECTOR, ENTRY_TOOLBAR_REVERT_SELECTOR, ENTRY_TOOLBAR_SELECTOR,
        EntryToolbar, EntryToolbarButton, PATCH_TOOLBAR_DELETE_SELECTOR,
        PATCH_TOOLBAR_REPAINT_SELECTOR, PATCH_TOOLBAR_SELECTOR, PatchToolbar, PatchToolbarButton,
        entry_toolbar_width, placement,
    };
    use crate::bootstrap::init_app;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.05
    }

    #[test]
    fn button_indices_match_the_painted_hit_region_order() {
        // Legacy toolbar_buttons(): Rename then Delete;
        // the #138 index resolver sequences the same. The
        // Revert action (VW-06) sits after them: the painted
        // 56px strip cannot produce index 2, so it never
        // aliases a legacy toolbar cell.
        assert_eq!(
            EntryToolbarButton::from_index(0),
            Some(EntryToolbarButton::Rename)
        );
        assert_eq!(
            EntryToolbarButton::from_index(1),
            Some(EntryToolbarButton::Delete)
        );
        assert_eq!(
            EntryToolbarButton::from_index(2),
            Some(EntryToolbarButton::Revert)
        );
        assert_eq!(EntryToolbarButton::from_index(3), None);
        assert_eq!(EntryToolbarButton::Rename.index(), 0);
        assert_eq!(EntryToolbarButton::Delete.index(), 1);
        assert_eq!(EntryToolbarButton::Revert.index(), 2);
        assert_eq!(EntryToolbarButton::Rename.label(), "Rename");
        assert_eq!(EntryToolbarButton::Delete.label(), "Delete");
        assert_eq!(EntryToolbarButton::Revert.label(), "Revert");
    }

    #[test]
    fn placement_centres_below_and_flips_above() {
        let viewport = size(px(400.0), px(300.0));
        let bar = size(px(160.0), px(32.0));
        // Mid entry: centred (200-80=120), below at
        // 100+50+5=155.
        assert_eq!(
            placement(bounds(100.0, 100.0, 200.0, 50.0), viewport, bar),
            point(px(120.0), px(155.0))
        );
        // Entry at the viewport bottom: 260+50+5+32
        // does not fit, so the bar flips above at
        // 260-32-5=223.
        assert_eq!(
            placement(bounds(100.0, 260.0, 200.0, 50.0), viewport, bar),
            point(px(120.0), px(223.0))
        );
        // Entry at the left edge: x clamps to 0.
        assert_eq!(
            placement(bounds(0.0, 100.0, 40.0, 50.0), viewport, bar).x,
            px(0.0)
        );
    }

    struct ToolbarHost {
        recorded: Rc<RefCell<Vec<EntryToolbarButton>>>,
        show_revert: bool,
    }

    impl Render for ToolbarHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let recorded = self.recorded.clone();
            div()
                .relative()
                .w(px(360.0))
                .h(px(120.0))
                // The panel positions the bar in an absolute
                // container; the host mirrors that so the bar
                // shrink-wraps its chips like production.
                .child(
                    div().absolute().left(px(0.0)).top(px(0.0)).child(
                        EntryToolbar::new(EntryId(9))
                            .show_revert(self.show_revert)
                            .on_action(move |button, _window, _cx| {
                                recorded.borrow_mut().push(button);
                            }),
                    ),
                )
        }
    }

    fn click_button(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("button is drawn");
        let target = bounds.center();
        cx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    }

    /// Acceptance (LY-02 visual): the patch toolbar draws
    /// its Delete/Repaint pair and both report through real
    /// pointer clicks in legacy order.
    #[gpui_kit::test]
    fn patch_toolbar_reports_delete_and_repaint(cx: &mut TestAppContext) {
        struct PatchHost {
            recorded: Rc<RefCell<Vec<PatchToolbarButton>>>,
        }

        impl Render for PatchHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let recorded = self.recorded.clone();
                div()
                    .w(px(360.0))
                    .h(px(120.0))
                    .child(PatchToolbar::new(InpaintId(9)).on_action(
                        move |button, _window, _cx| {
                            recorded.borrow_mut().push(button);
                        },
                    ))
            }
        }

        cx.update(init_app);
        let recorded: Rc<RefCell<Vec<PatchToolbarButton>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| PatchHost {
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds(PATCH_TOOLBAR_SELECTOR).is_some(),
            "the selected-patch toolbar is drawn"
        );

        click_button(vcx, PATCH_TOOLBAR_DELETE_SELECTOR);
        click_button(vcx, PATCH_TOOLBAR_REPAINT_SELECTOR);
        vcx.run_until_parked();
        assert_eq!(
            recorded.borrow().as_slice(),
            [PatchToolbarButton::Delete, PatchToolbarButton::Repaint]
        );
    }

    /// Acceptance (visual): both icon chips activate
    /// through real pointer clicks and report in legacy
    /// order.
    #[gpui_kit::test]
    fn toolbar_buttons_report_rename_and_delete(cx: &mut TestAppContext) {
        cx.update(init_app);
        let recorded: Rc<RefCell<Vec<EntryToolbarButton>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| ToolbarHost {
            recorded: host_recorded,
            show_revert: false,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        assert!(
            vcx.debug_bounds(ENTRY_TOOLBAR_REVERT_SELECTOR).is_none(),
            "no Revert button without a transform override"
        );
        click_button(vcx, ENTRY_TOOLBAR_RENAME_SELECTOR);
        click_button(vcx, ENTRY_TOOLBAR_DELETE_SELECTOR);
        vcx.run_until_parked();
        assert_eq!(
            recorded.borrow().as_slice(),
            [EntryToolbarButton::Rename, EntryToolbarButton::Delete]
        );
    }

    /// Acceptance (VW-13 visual): the entry bar is Iced's
    /// 56x22 icon strip - two flush 28x22 dark chips - not a
    /// text bar, and its footprint is exactly the legacy
    /// painted hit strip, so no invisible rect remains.
    #[gpui_kit::test]
    fn entry_toolbar_matches_the_legacy_icon_strip(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (_host, vcx) = cx.add_window_view(|_, _cx| ToolbarHost {
            recorded: Rc::new(RefCell::new(Vec::new())),
            show_revert: false,
        });
        // Production Root copies the theme base font (12pt) into
        // the window rem; the bare test host sets it explicitly.
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        for _ in 0..2 {
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
        }

        let bar = vcx
            .debug_bounds(ENTRY_TOOLBAR_SELECTOR)
            .expect("the entry toolbar draws");
        let rename = vcx
            .debug_bounds(ENTRY_TOOLBAR_RENAME_SELECTOR)
            .expect("Rename chip draws");
        let delete = vcx
            .debug_bounds(ENTRY_TOOLBAR_DELETE_SELECTOR)
            .expect("Delete chip draws");

        assert!(
            approx(f32::from(bar.size.width), 56.0) && approx(f32::from(bar.size.height), 22.0),
            "the legacy 56x22 strip: {:?}",
            bar.size
        );
        for (name, rect) in [("Rename", rename), ("Delete", delete)] {
            assert!(
                approx(f32::from(rect.size.width), 28.0)
                    && approx(f32::from(rect.size.height), 22.0),
                "{name} is a legacy 28x22 chip: {:?}",
                rect.size
            );
            assert!(
                approx(f32::from(rect.origin.y), f32::from(bar.origin.y)),
                "{name} fills the strip height"
            );
        }
        assert!(
            approx(f32::from(rename.origin.x), f32::from(bar.origin.x)),
            "Rename opens the strip"
        );
        assert!(
            approx(
                f32::from(delete.origin.x),
                f32::from(rename.origin.x + rename.size.width)
            ),
            "chips are flush, no gap: rename {:?}, delete {:?}",
            rename,
            delete
        );
        assert!(
            approx(
                f32::from(delete.origin.x + delete.size.width),
                f32::from(bar.origin.x + bar.size.width)
            ),
            "Delete closes the strip"
        );

        // The #138 painted hit strip is the bar's own footprint:
        // placement over the same entry/viewport lands on it, so
        // the legacy 56x22 rect is no longer an invisible ghost.
        let entry = bounds(100.0, 100.0, 200.0, 50.0);
        let viewport = bounds(0.0, 0.0, 400.0, 300.0);
        let strip = crate::features::project::viewer::hit_test::toolbar_rect(entry, viewport);
        let origin = placement(entry, viewport.size, bar.size);
        assert!(
            approx(f32::from(origin.x), f32::from(strip.origin.x))
                && approx(f32::from(origin.y), f32::from(strip.origin.y)),
            "the bar lands on the legacy strip: {origin:?} vs {:?}",
            strip.origin
        );
        assert!(
            approx(f32::from(bar.size.width), f32::from(strip.size.width))
                && approx(f32::from(bar.size.height), f32::from(strip.size.height)),
            "the bar is the legacy strip size: {:?} vs {:?}",
            bar.size,
            strip.size
        );

        // The panel derives placement from the same chip count:
        // the helper and the drawn strip agree at any zoom.
        let rem = vcx.update(|window, _cx| window.rem_size());
        assert!(
            approx(f32::from(ENTRY_TOOLBAR_BUTTON_WIDTH.to_pixels(rem)), 28.0)
                && approx(f32::from(ENTRY_TOOLBAR_HEIGHT.to_pixels(rem)), 22.0),
            "one design rem resolves to the legacy chip at the 12pt base"
        );
        assert!(approx(
            f32::from(entry_toolbar_width(false).to_pixels(rem)),
            f32::from(bar.size.width)
        ));
        assert!(approx(
            f32::from(entry_toolbar_width(true).to_pixels(rem)),
            84.0
        ));
    }

    /// Acceptance (VW-06): with a view-quad override the
    /// selected-entry bar carries a real Revert button (the
    /// on-canvas access Iced drew beside the rotate knob), and
    /// a pointer click reports it like the other actions.
    #[gpui_kit::test]
    fn toolbar_shows_and_reports_revert_for_a_transformed_entry(cx: &mut TestAppContext) {
        cx.update(init_app);
        let recorded: Rc<RefCell<Vec<EntryToolbarButton>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| ToolbarHost {
            recorded: host_recorded,
            show_revert: true,
        });
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();

        let bar = vcx
            .debug_bounds(ENTRY_TOOLBAR_SELECTOR)
            .expect("the entry toolbar draws");
        let delete = vcx
            .debug_bounds(ENTRY_TOOLBAR_DELETE_SELECTOR)
            .expect("Delete chip draws");
        let revert = vcx
            .debug_bounds(ENTRY_TOOLBAR_REVERT_SELECTOR)
            .expect("a transformed entry offers Revert on the canvas");
        assert!(
            approx(f32::from(bar.size.width), 84.0) && approx(f32::from(bar.size.height), 22.0),
            "Revert appends a third chip to the 56x22 strip: {:?}",
            bar.size
        );
        assert!(
            approx(f32::from(revert.size.width), 28.0)
                && approx(f32::from(revert.size.height), 22.0)
                && approx(
                    f32::from(revert.origin.x),
                    f32::from(delete.origin.x + delete.size.width)
                )
                && approx(
                    f32::from(revert.origin.x + revert.size.width),
                    f32::from(bar.origin.x + bar.size.width)
                ),
            "Revert is a flush 28x22 chip closing the strip: {revert:?}"
        );
        click_button(vcx, ENTRY_TOOLBAR_REVERT_SELECTOR);
        vcx.run_until_parked();
        assert_eq!(recorded.borrow().as_slice(), [EntryToolbarButton::Revert]);
    }
}
