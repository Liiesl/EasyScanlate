//! Shell document tab bar chrome (issues #90/#122, plan sections
//! 4.3/8.2).
//!
//! Home is not a document tab (plan section 4.3): it is a distinct
//! entry beside the folder tab bar - a button before the tabs,
//! visually separate (selected style when active, never a folder
//! tab) and keyboard-distinct (Ctrl+1, while Ctrl+2..9 select
//! document tabs 1..8 through the one SelectTab action in
//! shell/commands.rs, bound in both the shell and editor key
//! contexts by #124/#122).
//!
//! Document tabs are folder tabs with overflow handled three
//! ways: the overflow menu button (.menu(true)), a maximum tab
//! width with label truncation, and the tracked scroll handle
//! the shell retains so keyboard selection can be revealed.
//! One tab renders per open document the shell owns (see
//! shell/mod.rs DocumentTab): the title is the project file
//! stem, a dot prefix marks the dirty state, a suffix close
//! button (stopping propagation so the click does not also
//! select the tab, per the kit tabs guide) and a right-click
//! context menu (Close / Close Others / Close All) dispatch
//! stable-id requests to the shell, which owns removal and
//! the dirty pending-close seam for P4-04 (#123).
//!
//! This module is chrome only: it holds no document state.
//! The shell passes render snapshots (stable id, title, dirty)
//! in and receives click/close requests out through handlers,
//! per the coding guides controlled-component rule.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;

use super::state::ActiveView;

/// Keyboard context of the shell chrome region that owns the tab actions.
pub(crate) const TAB_BAR_KEY_CONTEXT: &str = "ShellTabBar";

/// Maximum width of one document tab; longer labels truncate with an
/// ellipsis (kit TabBar behavior for label-bearing tabs) and the overflow
/// menu keeps the full label. A physical tab-width boundary, following
/// the kit tabs guide example for the max-width cap.
pub(crate) const MAX_TAB_WIDTH: Pixels = px(160.);

/// Label of the pinned Home tab, matching the Iced title strip's
/// lowercase app tab.
const HOME_TAB_LABEL: &str = "easyscanlate";
/// Width of the pinned Home tab (legacy chip width).
const HOME_TAB_WIDTH: Pixels = px(160.);
/// Stable id of the New Tab button beside the document tabs.
const NEW_TAB_BUTTON_ID: &str = "shell-new-tab";

/// Debug selector for the whole chrome row (Home entry plus tab bar).
pub(crate) const TAB_BAR_SELECTOR: &str = "shell-tab-bar";
/// Debug selector wrapping the Home entry button.
pub(crate) const HOME_ENTRY_SELECTOR: &str = "shell-home-entry";

/// Stable identity of one open document tab, assigned by the shell
/// when the tab is created and never reused for a different
/// document. Close requests carry this id (not a positional index)
/// so a menu built for one render cannot close the wrong tab
/// after the list shifts underneath it. Debug selectors derive
/// from it, so they stay stable as tabs open, close, and reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct DocumentTabId(pub(crate) u64);

/// Debug selector for a document tab by stable id, e.g. the
/// third document ever opened is "shell-document-tab-3".
pub(crate) fn document_tab_selector(id: DocumentTabId) -> String {
    format!("shell-document-tab-{}", id.0)
}

/// Debug selector for a document tab close button by stable id.
pub(crate) fn document_tab_close_selector(id: DocumentTabId) -> String {
    format!("shell-document-tab-close-{}", id.0)
}

/// Debug selector for a dirty document tab dirty dot by stable
/// id. Absent from the tree when the document is clean.
pub(crate) fn document_tab_dirty_selector(id: DocumentTabId) -> String {
    format!("shell-document-tab-dirty-{}", id.0)
}

/// One document tab as the chrome renders it: a snapshot taken by
/// the shell from the tab model (title from its .mmtl path, dirty
/// from its dirty flag) at render time. The bar only displays
/// snapshots; the live model behind each id belongs to the shell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DocumentTabSnapshot {
    id: DocumentTabId,
    title: SharedString,
    dirty: bool,
}

impl DocumentTabSnapshot {
    pub(crate) fn new(id: DocumentTabId, title: SharedString, dirty: bool) -> Self {
        Self { id, title, dirty }
    }

    pub(crate) fn id(&self) -> DocumentTabId {
        self.id
    }

    pub(crate) fn title(&self) -> &SharedString {
        &self.title
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.dirty
    }
}

/// Pure chrome selection: which entry of the tab row is active.
/// Home is a selection of its own, never a document index, so the
/// Ctrl+1 mapping cannot shift when documents open and close.
/// Project indices are positions in the shell document tab
/// list (Ctrl+2 is Project(0), ..., Ctrl+9 is Project(7) - see
/// tab_select_for_number in shell/commands.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellTabSelection {
    /// The Home entry is active.
    Home,
    /// The document tab at this index is active.
    Project(usize),
    /// No entry is active (the onboarding gate is showing).
    None,
}

impl ShellTabSelection {
    /// Selection for the hosted view plus the shell-retained active
    /// document index. The onboarding gate selects nothing: it is
    /// blocking full-window content, not Home and not a document.
    /// An editor view with no document selected yet (boot fallback)
    /// also selects no document tab.
    pub(crate) fn for_active_view(view: ActiveView, active_project_ix: Option<usize>) -> Self {
        match view {
            ActiveView::Home => Self::Home,
            ActiveView::Editor => active_project_ix.map_or(Self::None, Self::Project),
            ActiveView::Onboarding => Self::None,
        }
    }

    /// Selection requested by clicking tab-bar tab ix;
    /// out-of-range indices select nothing.
    pub(crate) fn project_for_tab_index(ix: usize, tab_count: usize) -> Option<Self> {
        if ix < tab_count {
            Some(Self::Project(ix))
        } else {
            None
        }
    }

    /// Tab-bar index of this selection, for TabBar selected_index.
    /// Home and None select no document tab.
    pub(crate) fn tab_index(self) -> Option<usize> {
        match self {
            Self::Project(ix) => Some(ix),
            Self::Home | Self::None => None,
        }
    }

    pub(crate) fn is_home(self) -> bool {
        matches!(self, Self::Home)
    }
}

type HomeClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type TabClickHandler = Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;
type CloseTabHandler = Rc<dyn Fn(&DocumentTabId, &mut Window, &mut App) + 'static>;

/// The shell chrome row: Home entry plus the folder document tab
/// bar.
///
/// Value-like (RenderOnce): controlled selection and tab snapshots
/// in from the shell, click and close requests out through the
/// handlers - the shell owns the state, per the coding guides
/// controlled-component rule.
#[derive(IntoElement)]
pub(crate) struct ShellTabBar {
    selection: ShellTabSelection,
    document_tabs: Vec<DocumentTabSnapshot>,
    scroll_handle: ScrollHandle,
    on_home_click: Option<HomeClickHandler>,
    on_new_tab: Option<HomeClickHandler>,
    on_tab_click: Option<TabClickHandler>,
    on_close_tab: Option<CloseTabHandler>,
    on_close_others: Option<CloseTabHandler>,
    on_close_all: Option<HomeClickHandler>,
}

impl ShellTabBar {
    pub(crate) fn new(selection: ShellTabSelection, scroll_handle: ScrollHandle) -> Self {
        Self {
            selection,
            document_tabs: Vec::new(),
            scroll_handle,
            on_home_click: None,
            on_new_tab: None,
            on_tab_click: None,
            on_close_tab: None,
            on_close_others: None,
            on_close_all: None,
        }
    }

    /// The document tabs to render, in display order: one per open
    /// document, with the selection index counting only these.
    pub(crate) fn tabs(mut self, document_tabs: Vec<DocumentTabSnapshot>) -> Self {
        self.document_tabs = document_tabs;
        self
    }

    /// Request handler for the Home entry.
    pub(crate) fn on_home_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_home_click = Some(Rc::new(handler));
        self
    }

    /// Request handler for the New Tab button beside the document tabs.
    pub(crate) fn on_new_tab<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_new_tab = Some(Rc::new(handler));
        self
    }

    /// Request handler for a document tab click; receives the
    /// tab-bar index, mapped to a selection by the shell.
    pub(crate) fn on_tab_click<F>(mut self, handler: F) -> Self
    where
        F: Fn(&usize, &mut Window, &mut App) + 'static,
    {
        self.on_tab_click = Some(Rc::new(handler));
        self
    }

    /// Request handler for a tab close button and its context
    /// menu Close item; receives the tab stable id.
    pub(crate) fn on_close_tab<F>(mut self, handler: F) -> Self
    where
        F: Fn(&DocumentTabId, &mut Window, &mut App) + 'static,
    {
        self.on_close_tab = Some(Rc::new(handler));
        self
    }

    /// Request handler for the context menu Close Others item;
    /// receives the kept tab stable id.
    pub(crate) fn on_close_others<F>(mut self, handler: F) -> Self
    where
        F: Fn(&DocumentTabId, &mut Window, &mut App) + 'static,
    {
        self.on_close_others = Some(Rc::new(handler));
        self
    }

    /// Request handler for the context menu Close All item.
    pub(crate) fn on_close_all<F>(mut self, handler: F) -> Self
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        self.on_close_all = Some(Rc::new(handler));
        self
    }

    /// The pinned Home tab: the Iced title strip's leftmost
    /// `easyscanlate` chip, with the app mark and no close button.
    fn render_home_tab(&self) -> Tab {
        let mut tab = Tab::new()
            .aria_label("Home (Ctrl+1)")
            .label(HOME_TAB_LABEL)
            .prefix(
                div()
                    .debug_selector(|| HOME_ENTRY_SELECTOR.to_string())
                    .child(Icon::new(IconName::FileText).with_size(px(14.))),
            )
            .w(HOME_TAB_WIDTH);
        if let Some(handler) = self.on_home_click.clone() {
            tab = tab.on_click(move |event, window, cx| handler(event, window, cx));
        }
        tab
    }

    fn render_document_tabs(&self, dirty_dot_color: Hsla) -> impl IntoElement {
        let mut bar = TabBar::new("shell-document-tabs")
            .folder()
            .small()
            .menu(true)
            .max_width(MAX_TAB_WIDTH)
            .track_scroll(&self.scroll_handle);
        // TabBar indices include the pinned Home tab: Home is 0 and
        // document i is i + 1.
        let selected_index = if self.selection.is_home() {
            Some(0)
        } else {
            self.selection.tab_index().map(|ix| ix + 1)
        };
        if let Some(ix) = selected_index {
            bar = bar.selected_index(ix);
        }
        // Context menu (Close / Close Others / Close All): built
        // for the tab under the pointer by index, then mapped to
        // that tab stable id at render time so the request
        // cannot land on a shifted tab. The Home tab has no close
        // actions, so index 0 returns the menu untouched.
        if self.on_close_tab.is_some()
            || self.on_close_others.is_some()
            || self.on_close_all.is_some()
        {
            let ids: Vec<DocumentTabId> =
                self.document_tabs.iter().map(|snapshot| snapshot.id()).collect();
            let on_close_tab = self.on_close_tab.clone();
            let on_close_others = self.on_close_others.clone();
            let on_close_all = self.on_close_all.clone();
            let tab_count = self.document_tabs.len();
            bar = bar.context_menu(move |ix, menu, _window, _cx| {
                let mut menu = menu;
                if ix == 0 {
                    return menu;
                }
                let Some(id) = ids.get(ix - 1).copied() else {
                    return menu;
                };
                if let Some(handler) = on_close_tab.clone() {
                    menu = menu.item(
                        PopupMenuItem::new("Close").on_click(
                            move |_event, window, cx| handler(&id, window, cx),
                        ),
                    );
                }
                if let Some(handler) = on_close_others.clone() {
                    menu = menu.item(
                        PopupMenuItem::new("Close Others")
                            .disabled(tab_count <= 1)
                            .on_click(move |_event, window, cx| handler(&id, window, cx)),
                    );
                }
                if let Some(handler) = on_close_all.clone() {
                    menu = menu.item(
                        PopupMenuItem::new("Close All")
                            .disabled(tab_count == 0)
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    );
                }
                menu
            });
        }
        let on_close_tab = self.on_close_tab.clone();
        let on_tab_click = self.on_tab_click.clone();
        let mut tabs: Vec<Tab> = Vec::with_capacity(self.document_tabs.len() + 1);
        tabs.push(self.render_home_tab());
        for (ix, snapshot) in self.document_tabs.iter().enumerate() {
            let id = snapshot.id();
            let title = snapshot.title().clone();
            // Carry the title as the tab label, not only as a child:
            // the kit overflow menu reads Tab.label and renders
            // "Unnamed" for label-less tabs (SH-03 / #440). With a
            // capped width the kit ellipsizes the label itself, so the
            // old truncating child stays gone and the debug selector
            // moves to the tab root.
            let mut tab = Tab::new()
                .aria_label(title.clone())
                .label(title)
                .w(MAX_TAB_WIDTH)
                .debug_selector(move || document_tab_selector(id));
            if let Some(handler) = on_tab_click.clone() {
                tab = tab.on_click(move |_event, window, cx| handler(&ix, window, cx));
            }
            if snapshot.is_dirty() {
                tab = tab.prefix(
                    div()
                        .debug_selector(move || document_tab_dirty_selector(id))
                        .w(px(8.))
                        .h(px(8.))
                        .rounded(px(4.))
                        .bg(dirty_dot_color),
                );
            }
            if let Some(handler) = on_close_tab.clone() {
                let close_selector = document_tab_close_selector(id);
                tab = tab.suffix(
                    div()
                        .debug_selector(move || close_selector)
                        .child(
                            Button::new(format!("shell-document-tab-close-{}", id.0))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("Close tab")
                                .on_click(move |_event, window, cx| {
                                    // Keep the click from also
                                    // selecting the tab being
                                    // closed (kit tabs guide).
                                    cx.stop_propagation();
                                    handler(&id, window, cx);
                                }),
                        ),
                );
            }
            tabs.push(tab);
        }
        bar.children(tabs)
    }
}

impl RenderOnce for ShellTabBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dirty_dot_color = cx.theme().primary;
        let mut plus = Button::new(NEW_TAB_BUTTON_ID)
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .tooltip("New tab");
        if let Some(handler) = self.on_new_tab.clone() {
            plus = plus.on_click(move |event, window, cx| handler(event, window, cx));
        }
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .debug_selector(|| TAB_BAR_SELECTOR.to_string())
            .child(self.render_document_tabs(dirty_dot_color))
            .child(div().flex_shrink_0().child(plus))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DocumentTabId, DocumentTabSnapshot, ShellTabSelection, document_tab_close_selector,
        document_tab_dirty_selector, document_tab_selector,
    };
    use crate::shell::state::ActiveView;

    #[test]
    fn selection_follows_the_active_view() {
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Home, Some(2)),
            ShellTabSelection::Home
        );
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Editor, Some(1)),
            ShellTabSelection::Project(1)
        );
        // Editor with no document selected (boot fallback) selects
        // no document tab instead of inventing an index.
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Editor, None),
            ShellTabSelection::None
        );
        assert_eq!(
            ShellTabSelection::for_active_view(ActiveView::Onboarding, Some(0)),
            ShellTabSelection::None
        );
    }

    #[test]
    fn tab_index_round_trips_project_selections_only() {
        for ix in 0..8 {
            let selection = ShellTabSelection::project_for_tab_index(ix, 8)
                .expect("every in-range index maps to a selection");
            assert_eq!(selection.tab_index(), Some(ix));
        }
        assert_eq!(ShellTabSelection::project_for_tab_index(8, 8), None);
        // Home is never a document tab index: the Ctrl+1 entry cannot
        // shift project indices no matter how many tabs are open.
        assert_eq!(ShellTabSelection::Home.tab_index(), None);
        assert_eq!(ShellTabSelection::None.tab_index(), None);
        assert!(ShellTabSelection::Home.is_home());
        assert!(!ShellTabSelection::Project(0).is_home());
    }

    #[test]
    fn selectors_derive_from_the_stable_tab_id() {
        // Stable identity, not position: selectors are unchanged
        // when earlier tabs close and indices shift.
        let id = DocumentTabId(7);
        assert_eq!(document_tab_selector(id), "shell-document-tab-7");
        assert_eq!(
            document_tab_close_selector(id),
            "shell-document-tab-close-7"
        );
        assert_eq!(
            document_tab_dirty_selector(id),
            "shell-document-tab-dirty-7"
        );
        assert_ne!(document_tab_selector(id), document_tab_close_selector(id));
    }

    #[test]
    fn snapshot_keeps_id_title_and_dirty_together() {
        let tab = DocumentTabSnapshot::new(
            DocumentTabId(3),
            gpui_kit::SharedString::from("chapter-1"),
            true,
        );
        assert_eq!(tab.id(), DocumentTabId(3));
        assert_eq!(tab.title().as_ref(), "chapter-1");
        assert!(tab.is_dirty());
    }
}
