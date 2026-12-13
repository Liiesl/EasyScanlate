//! The editor dock's bare chrome (ED-03 / #376).
//!
//! The Iced editor put its floating cards straight on the window: the
//! pane grid's 12px `GAP` and 10px `OUTER_PADDING` were transparent,
//! so the aurora showed between and around the cards
//! (`ui/src/layout.rs:25-31`; `ui/src/shell/mod.rs:174-178`). The kit
//! `DockSkin` paints a background on two chrome layers the Iced layout
//! never had: every split container with `theme.tab_bar` (kit
//! `dock.rs`, `split_frame`) and every tab-group frame with
//! `theme.background` (kit `tab_panel.rs:773-776`). Both tokens map to
//! the opaque aurora base (`shell/theme.rs`), so only the editor root's
//! 4px frame stayed transparent over the backdrop.
//!
//! The panels already draw their own rounded `panel_bg` cards inside
//! their slots (Results/Layers/Styling/Viewer), so this wrapper forwards
//! the whole kit skin and clears exactly those two backgrounds. The
//! kit's split-divider line stays hidden
//! (`set_split_divider_line_visible(false)` at construction), and the
//! cards' 6px dock margin supplies the 12px gutter (Iced `GAP`).

use std::rc::Rc;
use std::sync::Arc;

#[cfg(test)]
use gpui_kit::Fill;
use gpui_kit::base::ResizeHandleContext;
use gpui_kit::component::dock::{
    BasePanelView, DockArea, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DropIndicator,
    NodeId, PanelState, TabGroupContext, TabGroupRenderer,
};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Axis, Div, Entity, InteractiveElement as _, Pixels,
    SharedString, Stateful, Styled as _, Window, div, transparent_black,
};

/// Debug selector for a dock slot's bare tab-group frame: the slot edge
/// the panel's 6px card margin is measured from.
pub(crate) const EDITOR_GUTTER_SELECTOR: &str = "project-editor-dock-gutter";

/// The editor's dock skin: the kit `DockSkin` with its two chrome
/// backgrounds cleared, so the window aurora shows through the 12px
/// gutters between the floating cards (ED-03).
pub(crate) struct AuroraDockSkin {
    kit: Rc<DockSkin>,
    /// Test-only: how the chrome frames actually came out.
    #[cfg(test)]
    frames: Rc<FrameProbe>,
}

impl AuroraDockSkin {
    /// Build the editor's DockArea with this skin. Returns the area, the
    /// skin (the test probe lives on it), and the kit handle whose
    /// settings the editor tunes.
    pub(crate) fn dock_area(
        id: impl Into<SharedString>,
        version: Option<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<DockArea>, Rc<Self>, Rc<DockSkin>) {
        let mut built = None;
        let area = cx.new(|cx| {
            let kit = DockSkin::new(cx);
            let skin = Rc::new(Self {
                kit: kit.clone(),
                #[cfg(test)]
                frames: Rc::new(FrameProbe::default()),
            });
            built = Some((skin.clone(), kit));
            DockArea::new(id, version, window, cx).with_renderer(skin)
        });
        let (skin, kit) = built.expect("DockSkin::new ran inside the constructor");
        (area, skin, kit)
    }

    /// Test-only: `(bare, opaque)` chrome frames drawn so far.
    #[cfg(test)]
    pub(crate) fn gutter_frames(&self) -> (usize, usize) {
        (self.frames.bare.get(), self.frames.opaque.get())
    }
}

/// Clear the background a kit chrome layer paints: both layers fill with
/// the opaque aurora base, which would hide the backdrop behind the
/// cards' gutters.
fn clear_background(frame: Stateful<Div>) -> Stateful<Div> {
    frame.bg(transparent_black())
}

impl DockAreaRenderer for AuroraDockSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.kit.frame(window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let frame = clear_background(self.kit.split_frame(node, axis, window, cx));
        #[cfg(test)]
        let mut frame = frame;
        #[cfg(test)]
        self.frames.record(&mut frame);
        frame
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.kit.center_frame(window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.kit.render_split_handle(handle, window, cx)
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.kit.closed_dock_extent(placement)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.kit.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.kit.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(AuroraTabGroup {
            kit: self.kit.tab_group_renderer(),
            #[cfg(test)]
            frames: self.frames.clone(),
        })
    }
}

/// The kit tab group with a bare frame (ED-03). Everything else - the
/// tab bar, the content region, the drop indicator - is the kit's.
struct AuroraTabGroup {
    kit: Rc<dyn TabGroupRenderer>,
    #[cfg(test)]
    frames: Rc<FrameProbe>,
}

impl AuroraTabGroup {
    fn bare(&self, frame: Stateful<Div>) -> Stateful<Div> {
        let frame = clear_background(frame);
        #[cfg(test)]
        let mut frame = frame;
        #[cfg(test)]
        self.frames.record(&mut frame);
        frame
    }
}

impl TabGroupRenderer for AuroraTabGroup {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.bare(
            self.kit
                .frame(group, window, cx)
                .debug_selector(|| EDITOR_GUTTER_SELECTOR.to_string()),
        )
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.kit.content_frame(group, window, cx)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.kit.render_tab_bar(group, window, cx)
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.kit.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.kit.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.kit.render_empty(group, window, cx)
    }
}

/// Test-only tally of the chrome frames each render clears.
#[cfg(test)]
#[derive(Default)]
struct FrameProbe {
    /// Frames whose resolved background is fully transparent.
    bare: std::cell::Cell<usize>,
    /// Frames that still carry a background (the kit's opaque fill).
    opaque: std::cell::Cell<usize>,
}

#[cfg(test)]
impl FrameProbe {
    /// Record what one drawn frame actually carries after clearing: this
    /// reads the style refinement the element paints with, not the value
    /// the skin meant to set.
    fn record(&self, frame: &mut Stateful<Div>) {
        let bare = frame
            .interactivity()
            .base_style
            .background
            .as_ref()
            .is_some_and(|fill| *fill == Fill::from(transparent_black()));
        if bare {
            self.bare.set(self.bare.get() + 1);
        } else {
            self.opaque.set(self.opaque.get() + 1);
        }
    }
}
