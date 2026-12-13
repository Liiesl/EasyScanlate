//! Native application menus (issue #124; guide: coding-guides
//! Events section, keybinding.md, component/menu.md).
//!
//! Structure: File / Edit / Run / View / Window, holding the
//! same typed Actions the key bindings and toolbar dispatch
//! (project_editor::* from features/project/commands.rs,
//! shell::* from shell/commands.rs), one Action per command.
//! Installed with cx.set_menus AFTER bind_keys: native menus
//! read the keymap at build time and bake each item shortcut
//! into the menu, so a binding registered afterwards would
//! never show next to its item (coding-guides rule).
//! AppShell::new binds first, then installs; refresh_menus in
//! shell/commands.rs reinstalls whenever the derived policies
//! change.
//!
//! Disabled and checked state come from the one policy
//! derivation (ProjectCommandPolicy for project commands,
//! ShellTabPolicy for tab commands): an item is disabled
//! exactly when its shortcut handler would decline the same
//! Action, and toggles/view/manual items are checked from the
//! same snapshot. No menu-local state exists here.
//!
//! The Window project entries are generated for the eight
//! Ctrl+2..9 document slots and disabled past the current
//! project count; since P4-03 (#122) that count is the real
//! open document tab count, fed through ShellTabPolicy
//! without changing this builder.

use gpui_kit::*;

use super::commands::{
    CloseAllTabs, CloseTab, NewTab, NextTab, PrevTab, SelectTab, ShellTabPolicy, TabSelect,
};
use crate::features::project::commands::{
    DeleteEntry, EditorViewMode, EnterManualInpaint, EnterManualOcr, ExportProject, ManualCancel,
    ManualStart, OpenProject, ProjectCommand, ProjectCommandPolicy, ReorderEntries,
    RetranslateEntry, RevertTransform, SaveProject, SetViewMode, StartOcr, StopOcr,
    ToggleInpaintLayer, ToggleOverlayText, Translate,
};
use crate::features::project::toolbar::ManualToolMode;

/// Install the native menu bar built from the current policies.
/// Call only after the key bindings are registered (see the
/// module docs); safe to call again whenever policies change.
pub(crate) fn install_menus(cx: &App, project: &ProjectCommandPolicy, tabs: &ShellTabPolicy) {
    cx.set_menus(menu_bar(project, tabs));
}

/// Build the whole menu bar as data. Pure over the two
/// policies, so tests assert structure, disabled state and
/// checked state without a window, and the shell reinstalls
/// identical structure whenever the policies move.
pub(crate) fn menu_bar(project: &ProjectCommandPolicy, tabs: &ShellTabPolicy) -> Vec<Menu> {
    vec![
        file_menu(project, tabs),
        edit_menu(project),
        run_menu(project),
        view_menu(project),
        window_menu(tabs),
    ]
}

fn item_enabled(project: &ProjectCommandPolicy, command: ProjectCommand) -> bool {
    project.is_enabled(command)
}

fn file_menu(project: &ProjectCommandPolicy, tabs: &ShellTabPolicy) -> Menu {
    Menu::new("File").items([
        MenuItem::action("Open Project...", OpenProject)
            .disabled(!item_enabled(project, ProjectCommand::OpenProject)),
        MenuItem::action("New Tab", NewTab).disabled(false),
        MenuItem::action("Close Tab", CloseTab).disabled(!tabs.can_close_tab),
        MenuItem::action("Close All Tabs", CloseAllTabs).disabled(!tabs.can_close_all_tabs),
        MenuItem::separator(),
        MenuItem::action("Save Project", SaveProject)
            .disabled(!item_enabled(project, ProjectCommand::SaveProject)),
        MenuItem::action("Export Project...", ExportProject)
            .disabled(!item_enabled(project, ProjectCommand::ExportProject)),
    ])
}

fn edit_menu(project: &ProjectCommandPolicy) -> Menu {
    Menu::new("Edit").items([
        MenuItem::action("Delete Entry", DeleteEntry)
            .disabled(!item_enabled(project, ProjectCommand::DeleteEntry)),
        MenuItem::action("Revert Transform", RevertTransform)
            .disabled(!item_enabled(project, ProjectCommand::RevertTransform)),
        MenuItem::separator(),
        MenuItem::action("Reorder Entries", ReorderEntries)
            .disabled(!item_enabled(project, ProjectCommand::ReorderEntries)),
    ])
}

fn run_menu(project: &ProjectCommandPolicy) -> Menu {
    Menu::new("Run").items([
        MenuItem::action("Start OCR", StartOcr)
            .disabled(!item_enabled(project, ProjectCommand::StartOcr)),
        MenuItem::action("Stop OCR", StopOcr)
            .disabled(!item_enabled(project, ProjectCommand::StopOcr)),
        MenuItem::separator(),
        MenuItem::action("Translate", Translate)
            .disabled(!item_enabled(project, ProjectCommand::Translate)),
        MenuItem::action("Retranslate Entry", RetranslateEntry)
            .disabled(!item_enabled(project, ProjectCommand::RetranslateEntry)),
    ])
}

fn view_menu(project: &ProjectCommandPolicy) -> Menu {
    Menu::new("View").items([
        MenuItem::action("Toggle Overlay Text", ToggleOverlayText)
            .checked(project.show_overlay_text())
            .disabled(!item_enabled(project, ProjectCommand::ToggleOverlayText)),
        MenuItem::action("Toggle Inpaint Layer", ToggleInpaintLayer)
            .checked(project.show_inpaint_layer())
            .disabled(!item_enabled(project, ProjectCommand::ToggleInpaintLayer)),
        MenuItem::separator(),
        MenuItem::action(
            "View Mode",
            SetViewMode {
                mode: EditorViewMode::View,
            },
        )
        .checked(project.view_mode() == EditorViewMode::View)
        .disabled(!item_enabled(project, ProjectCommand::SetViewMode)),
        MenuItem::action(
            "Compare Mode",
            SetViewMode {
                mode: EditorViewMode::Compare,
            },
        )
        .checked(project.view_mode() == EditorViewMode::Compare)
        .disabled(!item_enabled(project, ProjectCommand::SetViewMode)),
        MenuItem::separator(),
        MenuItem::action("Manual Inpaint", EnterManualInpaint)
            .checked(project.manual_mode() == ManualToolMode::Inpaint)
            .disabled(!item_enabled(project, ProjectCommand::EnterManualInpaint)),
        MenuItem::action("Manual OCR", EnterManualOcr)
            .checked(project.manual_mode() == ManualToolMode::Ocr)
            .disabled(!item_enabled(project, ProjectCommand::EnterManualOcr)),
        MenuItem::action("Manual Start", ManualStart)
            .disabled(!item_enabled(project, ProjectCommand::ManualStart)),
        MenuItem::action("Manual Cancel", ManualCancel)
            .disabled(!item_enabled(project, ProjectCommand::ManualCancel)),
    ])
}

fn window_menu(tabs: &ShellTabPolicy) -> Menu {
    let mut items = vec![
        MenuItem::action("Next Tab", NextTab),
        MenuItem::action("Previous Tab", PrevTab),
        MenuItem::separator(),
        MenuItem::action(
            "Home",
            SelectTab {
                selection: TabSelect::Home,
            },
        ),
    ];
    // ctrl+2..9 slots: eight document positions, disabled past
    // the current project count (open document tabs, P4-03).
    for ix in 0..8 {
        items.push(
            MenuItem::action(
                format!("Project {}", ix + 1),
                SelectTab {
                    selection: TabSelect::Project(ix),
                },
            )
            .disabled(!tabs.can_open_project_tab(ix)),
        );
    }
    Menu::new("Window").items(items)
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Menu, MenuItem, TestAppContext};

    use super::{install_menus, menu_bar};
    use crate::bootstrap::init_app;
    use crate::features::project::commands::{
        EditorViewMode, ProjectCommandPolicy, ProjectCommandSnapshot,
    };
    use crate::features::project::runs::availability::FeatureSet;
    use crate::features::project::toolbar::ManualToolMode;
    use crate::shell::commands::ShellTabPolicy;

    fn item<'a>(menus: &'a [Menu], menu_name: &str, label: &str) -> &'a MenuItem {
        let menu = menus
            .iter()
            .find(|m| m.name.as_ref() == menu_name)
            .expect("menu exists");
        menu.items
            .iter()
            .find(|item| match item {
                MenuItem::Action { name, .. } => name.as_ref() == label,
                _ => false,
            })
            .unwrap_or_else(|| panic!("{menu_name} has {label}"))
    }

    fn disabled(menus: &[Menu], menu_name: &str, label: &str) -> bool {
        item(menus, menu_name, label).is_disabled()
    }

    fn checked(menus: &[Menu], menu_name: &str, label: &str) -> bool {
        item(menus, menu_name, label).is_checked()
    }

    fn empty_policies() -> (ProjectCommandPolicy, ShellTabPolicy) {
        (ProjectCommandPolicy::default(), ShellTabPolicy::default())
    }

    /// Structure and the empty-state policy: File/Edit/Run/View/
    /// Window in order, Save disabled with no project, Open
    /// always enabled, Window project slots disabled past the
    /// project count - the same derivations the handlers use.
    #[test]
    fn menu_bar_structure_and_empty_policy() {
        let (project, tabs) = empty_policies();
        let menus = menu_bar(&project, &tabs);
        let names: Vec<&str> = menus.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(names, vec!["File", "Edit", "Run", "View", "Window"]);

        assert!(disabled(&menus, "File", "Save Project"));
        assert!(!disabled(&menus, "File", "Open Project..."));
        assert!(disabled(&menus, "File", "Close Tab"));
        assert!(disabled(&menus, "Run", "Start OCR"));
        assert!(disabled(&menus, "Run", "Stop OCR"));
        assert!(disabled(&menus, "Window", "Project 1"));
        assert!(!disabled(&menus, "Window", "Home"));
        assert!(!disabled(&menus, "Window", "Next Tab"));
    }

    /// A loaded, selected, transformed snapshot enables the
    /// entry commands, and the View checks follow the snapshot
    /// toggles/mode exactly.
    #[test]
    fn menu_bar_reflects_the_project_policy() {
        let project = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            has_images: true,
            has_visible_entries: true,
            has_selection: true,
            selection_has_transform: true,
            show_overlay_text: true,
            show_inpaint_layer: false,
            view_mode: EditorViewMode::Compare,
            features: FeatureSet::ALL_ON,
            ..ProjectCommandSnapshot::default()
        });
        let tabs = ShellTabPolicy {
            can_close_tab: true,
            can_close_all_tabs: true,
            project_tab_count: 2,
        };
        let menus = menu_bar(&project, &tabs);

        assert!(!disabled(&menus, "File", "Save Project"));
        assert!(!disabled(&menus, "File", "Close Tab"));
        assert!(!disabled(&menus, "Edit", "Delete Entry"));
        assert!(!disabled(&menus, "Edit", "Revert Transform"));
        assert!(!disabled(&menus, "Run", "Translate"));
        assert!(!disabled(&menus, "Run", "Retranslate Entry"));
        assert!(disabled(&menus, "Run", "Stop OCR"));

        assert!(checked(&menus, "View", "Toggle Overlay Text"));
        assert!(!checked(&menus, "View", "Toggle Inpaint Layer"));
        assert!(!checked(&menus, "View", "View Mode"));
        assert!(checked(&menus, "View", "Compare Mode"));
        assert!(disabled(&menus, "View", "Manual Start"));

        assert!(!disabled(&menus, "Window", "Project 1"));
        assert!(!disabled(&menus, "Window", "Project 2"));
        assert!(disabled(&menus, "Window", "Project 3"));
    }

    /// Manual-mode snapshot: mode switches lock, the active
    /// manual item checks, Manual Start/Cancel enable.
    #[test]
    fn menu_bar_reflects_manual_mode() {
        let project = ProjectCommandPolicy::from_snapshot(ProjectCommandSnapshot {
            has_images: true,
            manual_mode: ManualToolMode::Ocr,
            features: FeatureSet::ALL_ON,
            ..ProjectCommandSnapshot::default()
        });
        let menus = menu_bar(&project, &ShellTabPolicy::default());

        assert!(disabled(&menus, "View", "View Mode"));
        assert!(checked(&menus, "View", "Manual OCR"));
        assert!(!checked(&menus, "View", "Manual Inpaint"));
        assert!(!disabled(&menus, "View", "Manual Start"));
        assert!(!disabled(&menus, "View", "Manual Cancel"));
    }

    /// Installing on a real App context (after init) does not
    /// panic on the test platform; the builder assertions above
    /// carry the content checks.
    #[gpui_kit::test]
    fn install_menus_smoke(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (project, tabs) = empty_policies();
        cx.update(|cx| install_menus(cx, &project, &tabs));
    }
}
