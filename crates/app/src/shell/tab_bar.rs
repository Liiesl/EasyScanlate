//! Shell document tab bar chrome (issue #90, plan sections 4.3/8.2).
//!
//! Home is not a document tab (plan section 4.3): it is a distinct entry
//! beside the folder tab bar - a button before the tabs, visually
//! separate (selected style when active, never a folder tab) and
//! keyboard-distinct (Ctrl+1, while Ctrl+2/Ctrl+3 select the placeholder
//! document tabs and the tabs themselves keep the kit roving-focus
//! keyboard model). The document tabs are folder tabs with overflow
//! handled three ways: the overflow menu button (.menu(true)), a maximum
//! tab width with label truncation, and the tracked scroll handle the
//! shell retains so keyboard selection can be revealed.
//!
//! No document tab state lives here: the labels below are static
//! placeholders under the shell, and real document tabs (open, close,
//! dirty state) are owned by P4-03. There are deliberately no close
//! buttons - tab close behavior is out of scope for this issue. The
//! per-placeholder unit actions are a placeholder-era shortcut shape;
//! plan section 5.2 consolidates them into one TabSelect action with a
//! Home/Project payload when real project tabs land.

use std::rc::Rc;

use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;

use super::state::ActiveView;

/// Keyboard context of the shell chrome region that owns the tab actions.
pub(crate) const TAB_BAR_KEY_CONTEXT: &str = "ShellTabBar";

/// Key binding for the Home entry. Distinct from every document-tab key.
pub(crate) const KEY_SELECT_HOME: &str = "ctrl+1";
/// Key binding for the first placeholder document tab (plan section 4.3
/// mapping: Ctrl+2..9 are project tabs 1..8 once placeholders are real).
pub(crate) const KEY_SELECT_FIRST_PLACEHOLDER_TAB: &str = "ctrl+2";
/// Key binding for the second placeholder document tab.
pub(crate) const KEY_SELECT_SECOND_PLACEHOLDER_TAB: &str = "ctrl+3";

/// Maximum width of one document tab; longer labels truncate with an
/// ellipsis (kit TabBar behavior for label-bearing tabs) and the overflow
/// menu keeps the full label. A physical tab-width boundary, following
/// the kit tabs guide example for the max-width cap.
pub(crate) const MAX_TAB_WIDTH: Pixels = px(160.);

/// Placeholder document tabs in display order. Static chrome data only:
/// document tab state is P4-03, and the shell keeps just the selected
/// placeholder index (see shell/tab_bar selection in mod.rs).
pub(crate) const PLACEHOLDER_TABS: [&str; 2] =
    ["Untitled project.mmtl", "test-ui fake project.mmtl"];

/// Debug selector for the whole chrome row (Home entry plus tab bar).
pub(crate) const TAB_BAR_SELECTOR: &str = "shell-tab-bar";
/// Debug selector wrapping the Home entry button.
pub(crate) const HOME_ENTRY_SELECTOR: &str = "shell-home-entry";

/// Debug selector for a placeholder tab by index, e.g.
/// "shell-placeholder-tab-0" for the first placeholder tab.
pub(crate) fn placeholder_tab_selector(ix: usize) -> String {
    format!("shell-placeholder-tab-{ix}")
}

actions!(
    shell_tab_bar,
    [
        SelectHomeTab,
        SelectFirstPlaceholderTab,
        SelectSecondPlaceholderTab
    ]
);

/// Pure chrome selection: which entry of the tab row is active. Home is
/// a selection of its own, never a placeholder index, so the Ctrl+1
/// mapping cannot shift when placeholders become real project tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellTabSelection {
    /// The Home entry is active.
    Home,
    /// The placeholder document tab at this index is active.
    Placeholder(usize),
    /// No entry is active (the onboarding gate is showing).
    None,
}

impl ShellTabSelection {
    /// Selection for the hosted view plus the shell-retained placeholder
    /// tab index. The onboarding gate selects nothing: it is blocking
    /// full-window content, not Home and not a document.
    pub(crate) fn for_active_view(view: ActiveView, placeholder_ix: usize) -> Self {
        match view {
            ActiveView::Home => Self::Home,
            ActiveView::Editor => Self::Placeholder(placeholder_ix.min(PLACEHOLDER_TABS.len() - 1)),
            ActiveView::Onboarding => Self::None,
        }
    }

    /// Selection requested by clicking tab-bar tab `ix`. The bar holds
    /// only placeholder tabs, so tab indices are placeholder indices;
    /// out-of-range indices select nothing.
    pub(crate) fn placeholder_for_tab_index(ix: usize) -> Option<Self> {
        PLACEHOLDER_TABS.get(ix).map(|_| Self::Placeholder(ix))
    }

    /// Tab-bar index of this selection, for TabBar selected_index.
    /// Home and None select no document tab.
    pub(crate) fn tab_index(self) -> Option<usize> {
        match self {
            Self::Placeholder(ix) => Some(ix),
            Self::Home | Self::None => None,
        }
    }

    pub(crate) fn is_home(self) -> bool {
        matches!(self, Self::Home)
    }
}

/// The shell chrome row: Home entry plus the folder document tab bar.
///
/// Value-like (RenderOnce): controlled selection in from the shell, click
/// requests out through the two handlers - the shell owns the state, per
/// the coding guides controlled-component rule.
#[derive(IntoElement)]
pub(crate) struct ShellTabBar {
    selection: ShellTabSelection,
    scroll_handle: ScrollHandle,
    on_home_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
    on_tab_click: Option<Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>>,
}

impl ShellTabBar {
    pub(crate) fn new(selection: ShellTabSelection, scroll_handle: ScrollHandle) -> Self {
        Self {
            selection,
            scroll_handle,
            on_home_click: None,
            on_tab_click: None,
        }
    }

    /// Request handler for the Home entry.
    pub(crate) fn on_home_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_home_click = Some(Rc::new(handler));
        self
    }

    /// Request handler for a placeholder tab click; receives the tab-bar
    /// index, mapped to a selection by the shell.
    pub(crate) fn on_tab_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&usize, &mut Window, &mut App) + 'static,
    {
        self.on_tab_click = Some(Rc::new(handler));
        self
    }

    fn render_home_entry(&self) -> impl IntoElement {
        let mut home = Button::new("shell-home-entry")
            .label("Home")
            .small()
            .tooltip("Home (Ctrl+1)");
        home = if self.selection.is_home() {
            home.selected(true)
        } else {
            home.ghost()
        };
        if let Some(handler) = self.on_home_click.clone() {
            home = home.on_click(move |event, window, cx| handler(event, window, cx));
        }
        div()
            .debug_selector(|| HOME_ENTRY_SELECTOR.to_string())
            .child(home)
    }

    fn render_document_tabs(&self) -> impl IntoElement {
        let mut bar = TabBar::new("shell-document-tabs")
            .folder()
            .small()
            .menu(true)
            .max_width(MAX_TAB_WIDTH)
            .track_scroll(&self.scroll_handle);
        if let Some(ix) = self.selection.tab_index() {
            bar = bar.selected_index(ix);
        }
        if let Some(handler) = self.on_tab_click.clone() {
            bar = bar.on_click(move |ix, window, cx| handler(ix, window, cx));
        }
        bar.children(PLACEHOLDER_TABS.into_iter().enumerate().map(|(ix, label)| {
            Tab::new().aria_label(label).child(
                div()
                    .truncate()
                    .debug_selector(move || placeholder_tab_selector(ix))
                    .child(SharedString::from(label)),
            )
        }))
    }
}

impl RenderOnce for ShellTabBar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .debug_selector(|| TAB_BAR_SELECTOR.to_string())
            .child(self.render_home_entry())
            .child(self.render_document_tabs())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KEY_SELECT_FIRST_PLACEHOLDER_TAB, KEY_SELECT_HOME, KEY_SELECT_SECOND_PLACEHOLDER_TAB,
        PLACEHOLDER_TABS, ShellTabSelection,
    };
    use crate::shell::state::ActiveView;

    #[test]
    fn placeholder_tabs_are_non_empty_and_unique() {
        assert!(!PLACEHOLDER_TABS.is_empty());
        for (ix, label) in PLACEHOLDER_TABS.iter().enumerate() {
            assert!(!label.trim().is_empty(), "placeholder tab {ix} label");
            assert!(
                !PLACEHOLDER_TABS[..ix].contains(label),
                "placeholder tab {ix} duplicates an earlier label"
            );
        }
    }

    #[test]
    fn selection_follows_the_active_view() {
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Home, 0),
            ShellTabSelection::Home
        );
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Editor, 1),
            ShellTabSelection::Placeholder(1)
        );
        // A stale index past the placeholders clamps to the last tab
        // instead of selecting nothing while the editor is showing.
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Editor, usize::MAX),
            ShellTabSelection::Placeholder(PLACEHOLDER_TABS.len() - 1)
        );
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Onboarding, 0),
            ShellTabSelection::None
        );
    }

    #[test]
    fn tab_index_round_trips_placeholder_selections_only() {
        for ix in 0..PLACEHOLDER_TABS.len() {
            let selection = ShellTabSelection::placeholder_for_tab_index(ix)
                .expect("every placeholder index maps to a selection");
            assert_eq!(selection.tab_index(), Some(ix));
        }
        assert_eq!(
            ShellTabSelection::placeholder_for_tab_index(PLACEHOLDER_TABS.len()),
            None
        );
        // Home is never a document tab index: the Ctrl+1 entry cannot
        // shift placeholder indices.
        assert_eq!(ShellTabSelection::Home.tab_index(), None);
        assert_eq!(ShellTabSelection::None.tab_index(), None);
        assert!(ShellTabSelection::Home.is_home());
        assert!(!ShellTabSelection::Placeholder(0).is_home());
    }

    #[test]
    fn home_key_is_distinct_from_placeholder_tab_keys() {
        // Plan section 4.3 mapping: Ctrl+1 is Home, Ctrl+2.. are tabs.
        assert_eq!(KEY_SELECT_HOME, "ctrl+1");
        assert_eq!(KEY_SELECT_FIRST_PLACEHOLDER_TAB, "ctrl+2");
        assert_eq!(KEY_SELECT_SECOND_PLACEHOLDER_TAB, "ctrl+3");
        assert_ne!(KEY_SELECT_HOME, KEY_SELECT_FIRST_PLACEHOLDER_TAB);
    }
}
