//! Shell document-tab commands (issue #124, plan sections 4.3
//! and 5.2; guide: action.md, keybinding.md).
//!
//! The tab commands are shell-owned: the shell owns the
//! document tab list and the active selection (plan section
//! 4.3), so NewTab / CloseTab / CloseAllTabs / NextTab /
//! PrevTab / SelectTab are defined here and handled on the
//! shell root region, next to the pre-existing placeholder
//! tab-bar actions (#90). One Action per command: tab-bar
//! buttons, context menus, native menus and key bindings all
//! dispatch the same typed value.
//!
//! SelectTab carries a TabSelect payload instead of a bare
//! index so the Ctrl+1 mapping cannot shift when Home stops
//! being a pseudo-tab: ctrl+1 is Home, ctrl+2..9 are project
//! tabs 1..8 (plan section 4.3 explicit mapping).
//!
//! Real document tabs are P4-03 and close/save semantics are
//! P4-04; until they land, SelectTab / NextTab / PrevTab apply
//! to the placeholder tab state the shell already owns
//! (select_home / select_placeholder_tab), while NewTab /
//! CloseTab / CloseAllTabs are recorded as ShellTabRequest
//! for that consumer - the same retained-request seam shape
//! as opened_project_path (P4-01). The handlers live here in
//! an inherent AppShell impl; shell/mod.rs only declares the
//! retained fields, subscribes, and wires the listeners.

use gpui_kit::*;

use super::AppShell;
use super::state::ActiveView;
use super::tab_bar::{PLACEHOLDER_TABS, TAB_BAR_KEY_CONTEXT};
use crate::features::project::commands::{PROJECT_EDITOR_KEY_CONTEXT, ProjectCommandPolicy};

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

/// A tab command the placeholder-era shell cannot execute yet,
/// retained for the P4-03/P4-04 consumer. Select/Next/Prev are
/// not recorded: they already apply to placeholder state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellTabRequest {
    NewTab,
    CloseTab,
    CloseAllTabs,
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
    /// Derive from the shell placeholder-era tab state: the
    /// gated active view decides closability and the static
    /// placeholder list decides the selectable project count.
    /// P4-03 replaces the count source with real document tabs
    /// without changing this policy shape.
    pub(crate) fn from_shell(shell: &AppShell) -> Self {
        let can_close = matches!(shell.gated_active_view(), ActiveView::Editor);
        Self {
            can_close_tab: can_close,
            can_close_all_tabs: can_close,
            project_tab_count: PLACEHOLDER_TABS.len(),
        }
    }

    /// Whether document index ix names a selectable project tab.
    pub(crate) fn can_open_project_tab(&self, ix: usize) -> bool {
        ix < self.project_tab_count
    }
}

/// Register the shell tab-command key bindings. Tab management
/// chords bind in both the ProjectEditor context (the focused
/// editor) and the ShellTabBar context (shell chrome, legacy
/// global-shortcut parity); SelectTab numbers bind only in the
/// editor context, because the chrome context already owns
/// ctrl+1..3 for the placeholder actions (#90) and the deeper
/// editor context wins precedence while the editor is focused.
/// Call before any set_menus (keybinding.md). Production calls
/// this once from AppShell::new.
pub(crate) fn bind_keys(cx: &mut App) {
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
            cx.bind_keys([KeyBinding::new(
                key,
                SelectTab { selection },
                Some(PROJECT_EDITOR_KEY_CONTEXT),
            )]);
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
        let project: ProjectCommandPolicy = self.project_editor.read(cx).command_policy(cx);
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_tab_command = Some(ShellTabRequest::NewTab);
        cx.notify();
    }

    pub(crate) fn on_action_close_tab(
        &mut self,
        _: &CloseTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ShellTabPolicy::from_shell(self).can_close_tab {
            cx.propagate();
            return;
        }
        self.pending_tab_command = Some(ShellTabRequest::CloseTab);
        cx.notify();
    }

    pub(crate) fn on_action_close_all_tabs(
        &mut self,
        _: &CloseAllTabs,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ShellTabPolicy::from_shell(self).can_close_all_tabs {
            cx.propagate();
            return;
        }
        self.pending_tab_command = Some(ShellTabRequest::CloseAllTabs);
        cx.notify();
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
            TabSelect::Project(ix) => self.select_placeholder_tab(ix, cx),
        }
    }

    /// Cycle Home -> placeholder projects in display order,
    /// computed from the raw active view and retained index
    /// (not the onboarding-gated selection, so cycling is
    /// deterministic pre-onboarding too). P4-03 replaces the
    /// virtual list with real document tabs.
    fn cycle_tab_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let total = 1 + PLACEHOLDER_TABS.len();
        let position = match self.active_view() {
            ActiveView::Editor => 1 + self.placeholder_tab_ix(),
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
            self.select_placeholder_tab(next - 1, cx);
        }
    }
}


#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::{
        AppShell, NextTab, SelectTab, ShellTabPolicy, ShellTabRequest, TabSelect,
        tab_select_for_number,
    };
    use crate::bootstrap::init_app;
    use crate::preflight::PreflightOutcome;
    use crate::shell::state::ActiveView;

    fn startup() -> PreflightOutcome {
        PreflightOutcome { initial_mmtl_path: None, ipc_listener: None }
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
        let policy = ShellTabPolicy { can_close_tab: false, can_close_all_tabs: false, project_tab_count: 2 };
        assert!(policy.can_open_project_tab(0));
        assert!(policy.can_open_project_tab(1));
        assert!(!policy.can_open_project_tab(2));
        assert!(!policy.can_open_project_tab(7));
    }

    /// Dispatch SelectTab through the shell focus handle - the
    /// same route a key binding takes when the editor region is
    /// focused (the handler is this shell root) - and assert the
    /// placeholder selection moves for Project and Home alike.
    #[gpui_kit::test]
    fn select_tab_dispatch_moves_the_shell_selection(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        cx.update(|window, cx| {
            shell_focus.dispatch_action(&SelectTab { selection: TabSelect::Project(1) }, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |s, _cx| s.active_view()), ActiveView::Editor);
        assert_eq!(shell.read_with(cx, |s, _cx| s.placeholder_tab_ix()), 1);

        cx.update(|window, cx| {
            shell_focus.dispatch_action(&SelectTab { selection: TabSelect::Home }, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |s, _cx| s.active_view()), ActiveView::Home);
    }

    /// NextTab cycles Home -> project 1 -> project 2 -> Home over
    /// the placeholder-era virtual tab list.
    #[gpui_kit::test]
    fn next_tab_cycles_through_home_and_placeholder_tabs(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());

        for expected in [
            (ActiveView::Editor, 0),
            (ActiveView::Editor, 1),
            (ActiveView::Home, 1),
        ] {
            cx.update(|window, cx| shell_focus.dispatch_action(&NextTab, window, cx));
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |s, _cx| s.active_view()), expected.0);
            assert_eq!(shell.read_with(cx, |s, _cx| s.placeholder_tab_ix()), expected.1);
        }
    }

    /// Acceptance: shortcuts work from the chrome focus path too -
    /// Ctrl+T simulated as a keystroke with the shell root focused
    /// reaches the NewTab handler, which records the request for
    /// the P4-03 consumer.
    #[gpui_kit::test]
    fn ctrl_t_from_shell_focus_records_new_tab_request(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx.add_window_view(|window, cx| AppShell::new(window, cx, startup()));
        cx.update(|window, cx| window.render_frame(cx));
        let shell_focus = shell.read_with(cx, |shell, _cx| shell.shell_focus.clone());
        cx.update(|window, cx| shell_focus.focus(window, cx));

        cx.simulate_keystrokes("ctrl-t");
        cx.run_until_parked();

        assert_eq!(
            shell.read_with(cx, |s, _cx| s.pending_tab_command().copied()),
            Some(ShellTabRequest::NewTab)
        );
    }
}
