//! Shell document-tab commands (issues #124/#122, plan
//! sections 4.3 and 5.2; guide: action.md, keybinding.md).
//!
//! The tab commands are shell-owned: the shell owns the
//! document tab list and the active selection (plan section
//! 4.3), so NewTab / CloseTab / CloseAllTabs / NextTab /
//! PrevTab / SelectTab are defined here and handled on the
//! shell root region. One Action per command: tab-bar
//! buttons, context menus, native menus and key bindings all
//! dispatch the same typed value.
//!
//! SelectTab carries a TabSelect payload instead of a bare
//! index so the Ctrl+1 mapping cannot shift: ctrl+1 is Home,
//! ctrl+2..9 are project tabs 1..8 (plan section 4.3 explicit
//! mapping), bound in both the editor and shell chrome key
//! contexts since P4-03 consolidated the #90 placeholder
//! actions into this one action.
//!
//! P4-03 (#122) lands the real document tabs behind these
//! actions: Select/Next/Prev move across the shell document
//! list, NewTab creates an untitled tab, and CloseTab /
//! CloseAllTabs run the shell close methods (clean tabs
//! remove; dirty closes block into the close guard -
//! 'close_pending' in close_guard.rs - and the P4-04 (#123)
//! confirm dialog names its 'targets'; save/close execution
//! stays there). The #124 ShellTabRequest recording
//! seam is retired by that landing. The handlers live here
//! in an inherent AppShell impl; shell/mod.rs owns the tab
//! state and methods, and wires the listeners.

use gpui_kit::*;

use super::AppShell;
use super::state::ActiveView;
use super::tab_bar::TAB_BAR_KEY_CONTEXT;
use crate::features::home::home_view::HOME_KEY_CONTEXT;
use crate::features::project::commands::{
    KEY_OPEN_PROJECT, OpenProject, PROJECT_EDITOR_KEY_CONTEXT, ProjectCommandPolicy,
};

/// Ctrl+T (legacy new-tab parity).
pub(crate) const KEY_NEW_TAB: &str = "ctrl-t";
/// Ctrl+W (legacy close-tab parity).
pub(crate) const KEY_CLOSE_TAB: &str = "ctrl-w";
/// Ctrl+Shift+W (legacy close-all-tabs parity).
pub(crate) const KEY_CLOSE_ALL_TABS: &str = "ctrl-shift-w";
/// Ctrl+Tab (legacy next-tab parity).
pub(crate) const KEY_NEXT_TAB: &str = "ctrl-tab";
/// Ctrl+Shift+Tab (legacy previous-tab parity).
pub(crate) const KEY_PREV_TAB: &str = "ctrl-shift-tab";

actions!(shell, [NewTab, CloseTab, CloseAllTabs, NextTab, PrevTab]);

/// What a SelectTab dispatch asks to show. Home is a selection
/// of its own, never a project index offset (plan section 4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabSelect {
    /// The Home surface (ctrl+1).
    Home,
    /// The project tab at this zero-based document index
    /// (ctrl+2 is Project(0), ..., ctrl+9 is Project(7)).
    Project(usize),
}

/// Map a Ctrl+number chord number to its selection: 1 is Home,
/// 2..=9 are projects 1..8. Numbers outside 1..=9 select
/// nothing. Pure, so the keymap table and the tests share the
/// one mapping.
pub(crate) fn tab_select_for_number(number: usize) -> Option<TabSelect> {
    match number {
        1 => Some(TabSelect::Home),
        2..=9 => Some(TabSelect::Project(number - 2)),
        _ => None,
    }
}

/// Select a document tab or Home. Data-carrying Action: the
/// caller (binding, tab bar, menu) names the target, the shell
/// owns the current selection. Not JSON-constructible for the
/// same reason as SetViewMode: typed dispatch only.
#[derive(Action, Clone, PartialEq, Debug)]
#[action(namespace = shell, no_json)]
pub(crate) struct SelectTab {
    pub(crate) selection: TabSelect,
}

/// Enabled state for the tab commands, derived once from the
/// shell (the tab-side half of the one command policy; the
/// project half is ProjectCommandPolicy). Menus read both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellTabPolicy {
    /// A project tab is the active view, so it can be closed.
    pub can_close_tab: bool,
    /// Any project tab exists to close all of.
    pub can_close_all_tabs: bool,
    /// Number of selectable project tabs (document indices).
    pub project_tab_count: usize,
}

impl Default for ShellTabPolicy {
    /// Baseline before any shell exists: nothing to close, no
    /// project tabs. AppShell::new replaces it on construction.
    fn default() -> Self {
        Self {
            can_close_tab: false,
            can_close_all_tabs: false,
            project_tab_count: 0,
        }
    }
}

impl ShellTabPolicy {
    /// Derive from the shell document tab state (P4-03): the
    /// gated active view plus a selected document decides
    /// closability for Ctrl+W, and the open document count
    /// decides the selectable project slots (Ctrl+2..9 and
    /// the Window menu). The #124 policy shape is unchanged;
    /// only the count source moved from placeholders to the
    /// real document list.
    pub(crate) fn from_shell(shell: &AppShell) -> Self {
        let editing = matches!(shell.gated_active_view(), ActiveView::Editor);
        Self {
            can_close_tab: editing && shell.active_document_ix().is_some(),
            can_close_all_tabs: shell.document_tab_count() > 0,
            project_tab_count: shell.document_tab_count(),
        }
    }

    /// Whether document index ix names a selectable project tab.
    pub(crate) fn can_open_project_tab(&self, ix: usize) -> bool {
        ix < self.project_tab_count
    }
}

/// Register the shell tab-command key bindings. Tab management
/// chords and the SelectTab numbers bind in both the
/// ProjectEditor context (the focused editor) and the
/// ShellTabBar context (shell chrome, legacy global-shortcut
/// parity): since P4-03 the chrome context no longer owns
/// separate placeholder actions for ctrl+1..3, so the one
/// SelectTab mapping (ctrl+1 Home, ctrl+2..9 projects 1..8)
/// works from either focus path, with identical payloads
/// where both contexts match. Call before any set_menus
/// (keybinding.md). Production calls this once from
/// AppShell::new.
pub(crate) fn bind_keys(cx: &mut App) {
    // Open Project from Home (issue #252): the same typed Action the
    // editor binds under ProjectEditor. The Home binding serves focus
    // inside the Home surface; the shell-chrome binding serves Ctrl+O
    // while the tab bar or another chrome control holds focus and Home
    // is hosted. The editor's deeper ProjectEditor context keeps
    // precedence while an editor is focused (keybinding.md depth rule).
    cx.bind_keys([KeyBinding::new(
        KEY_OPEN_PROJECT,
        OpenProject,
        Some(HOME_KEY_CONTEXT),
    )]);
    cx.bind_keys([KeyBinding::new(
        KEY_OPEN_PROJECT,
        OpenProject,
        Some(TAB_BAR_KEY_CONTEXT),
    )]);
    for context in [PROJECT_EDITOR_KEY_CONTEXT, TAB_BAR_KEY_CONTEXT] {
        cx.bind_keys([
            KeyBinding::new(KEY_NEW_TAB, NewTab, Some(context)),
            KeyBinding::new(KEY_CLOSE_TAB, CloseTab, Some(context)),
            KeyBinding::new(KEY_CLOSE_ALL_TABS, CloseAllTabs, Some(context)),
            KeyBinding::new(KEY_NEXT_TAB, NextTab, Some(context)),
            KeyBinding::new(KEY_PREV_TAB, PrevTab, Some(context)),
        ]);
    }
    // The number-to-selection mapping lives in
    // tab_select_for_number; the chord strings stay literal
    // statics here (KeyBinding::new requires them reviewable).
    for context in [PROJECT_EDITOR_KEY_CONTEXT, TAB_BAR_KEY_CONTEXT] {
        for (number, key) in [
            (1, "ctrl-1"),
            (2, "ctrl-2"),
            (3, "ctrl-3"),
            (4, "ctrl-4"),
            (5, "ctrl-5"),
            (6, "ctrl-6"),
            (7, "ctrl-7"),
            (8, "ctrl-8"),
            (9, "ctrl-9"),
        ] {
            if let Some(selection) = tab_select_for_number(number) {
                cx.bind_keys([KeyBinding::new(key, SelectTab { selection }, Some(context))]);
            }
        }
    }
}

impl AppShell {
    /// Rebuild the native menus when the derived policies
    /// changed (project policy from the editor, tab policy
    /// from this shell). Called on editor changes and on view
    /// switches, so menu disabled/checked state always comes
    /// from the same derivations the shortcuts consult.
    pub(crate) fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        let project: ProjectCommandPolicy =
            self.active_project_editor().read(cx).command_policy(cx);
        let tabs = ShellTabPolicy::from_shell(self);
        let policies = (project, tabs);
        if self.installed_menu_policy != Some(policies) {
            super::menus::install_menus(cx, &policies.0, &policies.1);
            self.installed_menu_policy = Some(policies);
        }
    }

    pub(crate) fn on_action_new_tab(
        &mut self,
        _: &NewTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_document_tab(window, cx);
    }

    /// File > Open Project and Ctrl+O from Home chrome (issue #252):
    /// while Home is the hosted view the shell forwards the editor's
    /// shared `OpenProject` Action into Home's picker. The picker
    /// result travels back as `HomeEvent::OpenProject` and enters
    /// `open_document_path` as a new document tab. Any other view
    /// declines so the editor's own handler stays authoritative.
    pub(crate) fn on_action_open_project(
        &mut self,
        _: &OpenProject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.gated_active_view(), ActiveView::Home) {
            cx.propagate();
            return;
        }
        self.home_view
            .update(cx, |home, cx| home.request_open_project(cx));
    }

    pub(crate) fn on_action_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ShellTabPolicy::from_shell(self).can_close_tab {
            cx.propagate();
            return;
        }
        if let Some(id) = self
            .active_document_ix()
            .and_then(|ix| self.document_tab_id(ix))
        {
            self.close_document_tab(id, cx);
            self.open_close_dialog_now(window, cx);
        }
    }

    pub(crate) fn on_action_close_all_tabs(
        &mut self,
        _: &CloseAllTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ShellTabPolicy::from_shell(self).can_close_all_tabs {
            cx.propagate();
            return;
        }
        self.close_all_document_tabs(cx);
        self.open_close_dialog_now(window, cx);
    }

    pub(crate) fn on_action_next_tab(
        &mut self,
        _: &NextTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cycle_tab_selection(true, cx);
    }

    pub(crate) fn on_action_prev_tab(
        &mut self,
        _: &PrevTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cycle_tab_selection(false, cx);
    }

    pub(crate) fn on_action_select_tab(
        &mut self,
        action: &SelectTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action.selection {
            TabSelect::Home => self.select_home(cx),
            TabSelect::Project(ix) => self.select_document_tab(ix, cx),
        }
    }

    /// Cycle Home -> document projects in display order,
    /// computed from the raw active view and retained index
    /// (not the onboarding-gated selection, so cycling is
    /// deterministic pre-onboarding too). With no documents
    /// open, Home is the only entry and cycling stays there.
    fn cycle_tab_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.document_tab_count();
        if count == 0 {
            self.select_home(cx);
            return;
        }
        let total = 1 + count;
        let position = match self.active_view() {
            ActiveView::Editor => 1 + self.active_document_ix().unwrap_or(0),
            _ => 0,
        };
        let next = if forward {
            (position + 1) % total
        } else {
            (position + total - 1) % total
        };
        if next == 0 {
            self.select_home(cx);
        } else {
            self.select_document_tab(next - 1, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::{
        AppShell, NewTab, NextTab, SelectTab, ShellTabPolicy, TabSelect, tab_select_for_number,
    };
    use crate::bootstrap::init_app;
    use crate::preflight::PreflightOutcome;
    use crate::shell::state::ActiveView;

    fn startup() -> PreflightOutcome {
        PreflightOutcome {
            initial_mmtl_path: None,
            ipc_listener: None,
        }
    }

    /// Ctrl+1 is Home, ctrl+2..9 are projects 1..8, anything else
    /// selects nothing (plan section 4.3 explicit mapping).
    #[test]
    fn ctrl_number_mapping_is_explicit() {
        assert_eq!(tab_select_for_number(1), Some(TabSelect::Home));
        assert_eq!(tab_select_for_number(2), Some(TabSelect::Project(0)));
        assert_eq!(tab_select_for_number(9), Some(TabSelect::Project(7)));
        assert_eq!(tab_select_for_number(0), None);
        assert_eq!(tab_select_for_number(10), None);
    }

    #[test]
    fn tab_policy_counts_selectable_projects() {
        let policy = ShellTabPolicy {
            can_close_tab: false,
            can_close_all_tabs: false,
            project_tab_count: 2,
        };
        assert!(policy.can_open_project_tab(0));
        assert!(policy.can_open_project_tab(1));
        assert!(!policy.can_open_project_tab(2));
        assert!(!policy.can_open_project_tab(7));
    }

    /// Open count real document tabs through the NewTab action
    /// (the Ctrl+T path), rendering between creations so each
    /// editor mounts before the next is built.
    fn create_document_tabs(
        cx: &mut gpui_kit::VisualTestContext,
        shell_focus: &gpui_kit::FocusHandle,
        count: usize,
    ) {
        for _ in 0..count {
            cx.update(|window, cx| shell_focus.dispatch_action(&NewTab, window, cx));
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
        }
    }

    /// Dispatch SelectTab through the shell focus handle - the
    /// same route a key binding takes when the editor region is
    /// focused (the handler is this shell root) - and assert the
    /// selection moves across the real document tabs for Project
    /// and Home alike (P4-03, #122).
    #[gpui_kit::test]
    fn select_tab_dispatch_moves_the_shell_selection(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        create_document_tabs(cx, &shell_focus, 2);
        assert_eq!(shell.read_with(cx, |s, _cx| s.document_tab_count()), 2);
        // The newest tab is active after creation.
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_document_ix()),
            Some(1)
        );

        cx.update(|window, cx| {
            shell_focus.dispatch_action(
                &SelectTab {
                    selection: TabSelect::Project(0),
                },
                window,
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_view()),
            ActiveView::Editor
        );
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_document_ix()),
            Some(0)
        );

        cx.update(|window, cx| {
            shell_focus.dispatch_action(
                &SelectTab {
                    selection: TabSelect::Home,
                },
                window,
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_view()),
            ActiveView::Home
        );
        // The retained document selection survives the Home detour.
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_document_ix()),
            Some(0)
        );
    }

    /// NextTab cycles Home -> project 1 -> project 2 -> Home over
    /// the real document tab list (P4-03). Creation leaves the
    /// newest tab (project 2) active, so the cycle continues
    /// Home -> project 1 -> project 2 from there.
    #[gpui_kit::test]
    fn next_tab_cycles_through_home_and_document_tabs(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        create_document_tabs(cx, &shell_focus, 2);

        for expected in [
            (ActiveView::Home, Some(1)),
            (ActiveView::Editor, Some(0)),
            (ActiveView::Editor, Some(1)),
        ] {
            cx.update(|window, cx| shell_focus.dispatch_action(&NextTab, window, cx));
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |s, _cx| s.active_view()), expected.0);
            assert_eq!(
                shell.read_with(cx, |s, _cx| s.active_document_ix()),
                expected.1
            );
        }
    }

    /// Acceptance: shortcuts work from the chrome focus path too -
    /// Ctrl+T simulated as a keystroke with the shell root focused
    /// reaches the NewTab handler (bound in the ShellTabBar
    /// context) and creates the first real document tab, selected
    /// in the editor (P4-03, #122).
    #[gpui_kit::test]
    fn ctrl_t_from_shell_focus_creates_document_tab(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        cx.update(|window, cx| shell_focus.focus(window, cx));

        cx.simulate_keystrokes("ctrl-t");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        assert_eq!(shell.read_with(cx, |s, _cx| s.document_tab_count()), 1);
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_document_ix()),
            Some(0)
        );
        assert_eq!(
            shell.read_with(cx, |s, _cx| s.active_view()),
            ActiveView::Editor
        );
    }
}
