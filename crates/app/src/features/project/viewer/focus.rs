//! Viewer keyboard focus (issue #146, plan 7.2/7.4;
//! guide: focus.md, keybinding.md, action.md): the
//! retained ViewerPanel FocusHandle tracked on the
//! panel root, the "Viewer" key context carried by
//! that same region, and the viewer-local commands the
//! project_editor action set does not already own: the
//! arrow nudge of the selected entry (#146) and the
//! Escape drag cancel (#307, eligible only while a drag
//! machine owns the gesture).
//!
//! Delete, revert, and the view-mode switches stay
//! the existing project_editor Actions (commands.rs,
//! #124): their handlers live on the ProjectEditor
//! root region, an ancestor of the viewer panel in
//! the dispatch path, so dispatching them while the
//! viewer holds focus reaches exactly those handlers
//! - no parallel action system is introduced here.
//! This module owns only the context name, the nudge
//! Action and its pure quad maths, the context-menu
//! target resolution, and the focus-visible/restore
//! helpers the panel wiring shares.
//!
//! Focus contract (acceptance): the panel handle is
//! a Tab stop; mouse presses inside the panel focus
//! it through the tracked root; toolbar buttons and
//! menus restore it on dismiss/activation (the panel
//! wiring in editor_view.rs); a keyboard-reached
//! focus draws the panel ring (is_focus_visible),
//! a pointer click does not.

use easyscanlate_model::{EntryId, Quad};
use gpui_kit::{Action, App, FocusHandle, Window};

use super::input::HitRegion;

/// Key context carried by the focused viewer region.
/// Bindings registered for this context (arrows,
/// delete; commands.rs bind_keys) are eligible only
/// while focus is inside the viewer panel; the
/// handler-less declaration sits on the same tracked
/// panel root the ProjectEditor handlers ancestor.
pub(crate) const VIEWER_KEY_CONTEXT: &str = "Viewer";

/// The same viewer context plus the drag=active fact, declared by the panel root
/// while any drag machine owns the gesture (#307). The Escape binding's predicate
/// requires that fact, so an idle viewer never shadows the Escape handling of an
/// open menu, the inline editor, or an ancestor.
pub(crate) const VIEWER_DRAG_KEY_CONTEXT: &str = "Viewer drag=active";

/// Binding predicate for the Escape drag cancel: the Viewer context (an ancestor
/// or the panel root) and the drag=active fact on that same focused region.
pub(crate) const VIEWER_DRAG_ACTIVE_PREDICATE: &str = "Viewer && drag == active";

/// Image-space nudge distance for one arrow press.
/// Image px (not window px) so the step is the same
/// at every zoom, like the #141 drag commits.
pub(crate) const NUDGE_STEP: f32 = 1.0;
/// Image-space nudge distance for Shift+arrow.
pub(crate) const NUDGE_LARGE_STEP: f32 = 10.0;

/// Escape while a viewer drag is in flight (#307):
/// the panel cancels the machine that owns the
/// gesture (move/resize, transform, or manual
/// marquee), so the later release cannot commit and
/// the live preview clears. Unit Action: the handler
/// reads the in-flight machine from the retained
/// viewer state; the binding is eligible only while
/// the root declares VIEWER_DRAG_KEY_CONTEXT, so an
/// idle viewer leaves Escape to overlays and
/// ancestors.
#[derive(Action, Clone, PartialEq, Debug)]
#[action(namespace = viewer_focus, no_json)]
pub(crate) struct CancelDrag;

/// Arrow-key nudge of the selected entry, in image
/// px. Data-carrying Action (dx/dy are the command
/// input, baked by the binding; the handler reads
/// the current selection from its owner). Not
/// JSON-constructible: no user keymap payload names
/// a pixel delta.
#[derive(Action, Clone, PartialEq, Debug)]
#[action(namespace = viewer_focus, no_json)]
pub(crate) struct NudgeSelection {
    pub(crate) dx: f32,
    pub(crate) dy: f32,
}

/// Shift the quad by (dx, dy) image px, preserving
/// point order and shape exactly. A non-finite delta
/// is a no-op (bad binding payloads must not corrupt
/// the committed quad); point coordinates themselves
/// are the model's and pass through untouched apart
/// from the translation.
pub(crate) fn nudged_quad(quad: Quad, dx: f32, dy: f32) -> Quad {
    if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
        return quad;
    }
    Quad {
        points: quad.points.map(|[x, y]| [x + dx, y + dy]),
    }
}

/// The entry a context menu opened at the pointer
/// targets: the entry under the pointer (body,
/// handle, or its toolbar) when one resolves,
/// otherwise the current selection (the Shift+F10
/// keyboard case, where no pointer position names
/// an entry). Pure over the resolved hit region so
/// the precedence is testable apart from the menu.
pub(crate) fn context_target(
    hover: Option<HitRegion>,
    selected: Option<EntryId>,
) -> Option<EntryId> {
    match hover {
        Some(
            HitRegion::Entry { id, .. }
            | HitRegion::ResizeHandle { id, .. }
            | HitRegion::ToolbarButton { id, .. },
        ) => Some(id),
        _ => selected,
    }
}

/// Whether the viewer should draw its keyboard
/// focus ring now: the handle holds exact focus
/// and the last input was the keyboard (guide:
/// a click focuses without a ring). Pointer focus
/// still routes keys; it just stays visually quiet,
/// matching the kit Button precedent.
pub(crate) fn is_focus_visible(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

/// Return focus to the viewer handle (toolbar
/// activation, menu dismiss): the one restore seam
/// so every chrome surface agrees on the target.
pub(crate) fn restore_focus(handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    handle.focus(window, cx);
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, Quad};

    use super::{context_target, nudged_quad};
    use crate::features::project::viewer::hit_test::ResizeHandle;
    use crate::features::project::viewer::input::HitRegion;

    fn quad() -> Quad {
        Quad {
            points: [[10.0, 20.0], [30.0, 20.0], [30.0, 40.0], [10.0, 40.0]],
        }
    }

    #[test]
    fn nudge_shifts_every_point_and_preserves_shape() {
        // One arrow press right: +1 image px on x.
        assert_eq!(
            nudged_quad(quad(), 1.0, 0.0).points,
            [[11.0, 20.0], [31.0, 20.0], [31.0, 40.0], [11.0, 40.0]]
        );
        // Shift+up: -10 on y (image y grows downward).
        assert_eq!(
            nudged_quad(quad(), 0.0, -10.0).points,
            [[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]]
        );
    }

    #[test]
    fn nudge_zero_and_non_finite_deltas_are_noops() {
        assert_eq!(nudged_quad(quad(), 0.0, 0.0), quad());
        assert_eq!(nudged_quad(quad(), f32::NAN, 1.0), quad());
        assert_eq!(nudged_quad(quad(), 1.0, f32::INFINITY), quad());
    }

    #[test]
    fn context_target_prefers_the_hovered_entry_else_the_selection() {
        let id = EntryId(7);
        let selected = Some(EntryId(3));
        // Body, handle, and toolbar hits all name
        // their entry over the selection.
        assert_eq!(
            context_target(Some(HitRegion::Entry { page_index: 0, id }), selected),
            Some(id)
        );
        assert_eq!(
            context_target(
                Some(HitRegion::ResizeHandle {
                    page_index: 0,
                    id,
                    handle: ResizeHandle::NW,
                }),
                selected
            ),
            Some(id)
        );
        assert_eq!(
            context_target(
                Some(HitRegion::ToolbarButton {
                    page_index: 0,
                    id,
                    button: 0
                }),
                selected
            ),
            Some(id)
        );
        // Bare page/viewport/scrollbar hovers and no
        // hover at all fall back to the selection.
        assert_eq!(
            context_target(Some(HitRegion::Tile { page_index: 0 }), selected),
            selected
        );
        assert_eq!(
            context_target(Some(HitRegion::Viewport), selected),
            selected
        );
        assert_eq!(
            context_target(Some(HitRegion::ScrollbarThumb), selected),
            selected
        );
        assert_eq!(context_target(None, selected), selected);
        assert_eq!(context_target(None, None), None);
    }
}
