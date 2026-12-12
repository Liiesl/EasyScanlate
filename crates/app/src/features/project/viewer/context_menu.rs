//! Viewer context menus (issue #146, plan 7.4; guide:
//! component/menu.md): the entry context menu and
//! the save menu, built on the kit PopupMenu.
//!
//! One logical command, one dispatch (coding-guides):
//! every item carries the same project_editor Action
//! its toolbar button and key binding dispatch
//! (DeleteEntry, RevertTransform, SetViewMode,
//! ToggleOverlayText, ToggleInpaintLayer, SaveProject,
//! ExportProject - commands.rs, #124), fired through
//! the viewer focus handle set as the menu action
//! context, so shortcut hints resolve against the
//! viewer and the handler reached is the editor's.
//! Rename has no Action: its item calls the
//! panel's inline-editor opener (#145) through the
//! handler the panel supplies, instead of inventing
//! a command here.
//!
//! The builders are pure menu assembly over a
//! snapshot: the panel derives the snapshot from the
//! model + selection at render time (the render-time
//! snapshot the mode pill uses) and attaches the
//! entry menu with ContextMenuExt (right-click at
//! the pointer, Shift+F10 on the focused panel) and
//! the save menu with the dropdown split button.
//! A menu with this snapshot never acts on stale
//! policy: disabled items mirror ProjectCommandPolicy
//! for the commands they carry (selection for
//! Delete, a transform override for Revert, images
//! for Save/Export), and the handlers re-check the
//! policy when they run regardless.

use std::rc::Rc;

use easyscanlate_model::EntryId;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, FocusHandle, Window};

use super::super::commands::{
    DeleteEntry, EditorViewMode, ExportProject, RevertTransform, SaveProject, SetViewMode,
    ToggleInpaintLayer, ToggleOverlayText,
};
use super::focus::context_target;

/// What the entry context menu is built from: the
/// resolved target (hovered entry else selection,
/// focus::context_target), whether it carries a
/// transform override, and the presentation switches
/// the check items mirror. Derived by the panel at
/// render time from the model and its snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EntryMenuSnapshot {
    pub(crate) target: Option<EntryId>,
    pub(crate) target_has_transform: bool,
    pub(crate) view_mode: EditorViewMode,
    pub(crate) show_overlay_text: bool,
    pub(crate) show_inpaint_layer: bool,
}

impl EntryMenuSnapshot {
    /// Resolve the target from the live hover region
    /// and selection (the focus.rs precedence), so
    /// the panel passes raw inputs, not a pre-picked
    /// entry.
    pub(crate) fn new(
        hover: Option<super::input::HitRegion>,
        selected: Option<EntryId>,
        target_has_transform: bool,
        view_mode: EditorViewMode,
        show_overlay_text: bool,
        show_inpaint_layer: bool,
    ) -> Self {
        Self {
            target: context_target(hover, selected),
            target_has_transform,
            view_mode,
            show_overlay_text,
            show_inpaint_layer,
        }
    }

    fn has_target(&self) -> bool {
        self.target.is_some()
    }
}

/// Build the entry context menu on the kit PopupMenu
/// the trigger hands us. The on_rename handler
/// reports the Rename intent (and restores viewer
/// focus) - the inline-edit session itself is #145.
/// Disabled entry items stay visible so the menu
/// reads the same at the pointer and from Shift+F10.
pub(crate) fn entry_menu(
    menu: PopupMenu,
    snapshot: EntryMenuSnapshot,
    viewer_focus: FocusHandle,
    on_rename: Rc<dyn Fn(&mut Window, &mut App) + 'static>,
) -> PopupMenu {
    let has_target = snapshot.has_target();
    let rename = PopupMenuItem::new("Rename...")
        .disabled(!has_target)
        .on_click(move |_event, window, cx| on_rename(window, cx));
    menu.accessibility_label("Entry actions")
        .action_context(viewer_focus)
        .item(rename)
        .menu_with_disabled("Delete Entry", Box::new(DeleteEntry), !has_target)
        .menu_with_disabled(
            "Revert Transform",
            Box::new(RevertTransform),
            !snapshot.target_has_transform,
        )
        .separator()
        .menu_with_check(
            "View",
            snapshot.view_mode == EditorViewMode::View,
            Box::new(SetViewMode {
                mode: EditorViewMode::View,
            }),
        )
        .menu_with_check(
            "Compare",
            snapshot.view_mode == EditorViewMode::Compare,
            Box::new(SetViewMode {
                mode: EditorViewMode::Compare,
            }),
        )
        .separator()
        .menu_with_check(
            "Overlay Text",
            snapshot.show_overlay_text,
            Box::new(ToggleOverlayText),
        )
        .menu_with_check(
            "Inpaint Layer",
            snapshot.show_inpaint_layer,
            Box::new(ToggleInpaintLayer),
        )
}

/// Build the viewer save menu (legacy overlay Save
/// split menu: Save / Image, i.e. save the project /
/// export it). Both items dispatch their
/// project_editor Actions through the viewer focus;
/// disabled on an empty project, mirroring the
/// command policy.
pub(crate) fn save_menu(
    menu: PopupMenu,
    has_images: bool,
    viewer_focus: FocusHandle,
) -> PopupMenu {
    menu.accessibility_label("Save")
        .action_context(viewer_focus)
        .menu_with_disabled("Save Project", Box::new(SaveProject), !has_images)
        .menu_with_disabled("Export Project...", Box::new(ExportProject), !has_images)
}
