//! Shell document tab bar chrome (issues #90/#122, plan sections
//! 4.3/8.2).
//!
//! Home is not a document tab (plan section 4.3): it is a distinct
//! entry beside the document chip strip - a button before the tabs,
//! visually separate (selected style when active, never a document
//! chip) and keyboard-distinct (Ctrl+1, while Ctrl+2..9 select
//! document tabs 1..8 through the one SelectTab action in
//! shell/commands.rs, bound in both the shell and editor key
//! contexts by #124/#122).
//!
//! Document tabs are the legacy 160x24 chips (SH-04): a
//! transparent inactive fill, a 0.70 panel fill when active, a
//! top-only 6px radius and 12px labels over the aurora, with
//! overflow handled three ways: the overflow menu button that
//! lists every tab, a fixed chip width with label truncation,
//! and the tracked scroll handle the shell retains so a clicked
//! tab can be revealed.
//! One tab renders per open document the shell owns (see
//! shell/mod.rs DocumentTab): the title is the project file
//! stem, a dirty dot sits before the close button, the close
//! button stops propagation so the click does not also select
//! the tab (per the kit tabs guide), and a right-click context
//! menu (Close / Close Others / Close All) dispatches stable-id
//! requests to the shell, which owns removal and the dirty
//! pending-close seam for P4-04 (#123).
//!
//! This module is chrome only: it holds no document state.
//! The shell passes render snapshots (stable id, title, dirty)
//! in and receives click/close requests out through handlers,
//! per the coding guides controlled-component rule.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::base::{Tab, Tabs};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::state::ActiveView;
use crate::shell::theme::{design_rems, hsla, panel_bg, panel_hover, panel_pressed};

/// Keyboard context of the shell chrome region that owns the tab actions.
pub(crate) const TAB_BAR_KEY_CONTEXT: &str = "ShellTabBar";

/// Fixed width of one chip. The legacy strip gave every tab the
/// same 160px width rather than sizing it to its label (SH-04).
pub(crate) const TAB_CHIP_WIDTH: Pixels = px(160.);
/// Fixed chip height (legacy 24px).
pub(crate) const TAB_CHIP_HEIGHT: Pixels = px(24.);
/// Top-only chip radius (legacy 6px; the bottom stays square).
const TAB_CHIP_RADIUS: Pixels = px(6.);
/// Gap between chips (legacy row spacing 4).
const TAB_CHIP_GAP: Pixels = px(4.);
/// Horizontal chip padding (legacy button padding 6).
const TAB_CHIP_PADDING_X: Pixels = px(6.);
/// Chip label size at the 12pt base (legacy `text(...).size(12)`).
const TAB_CHIP_TEXT_SIZE: Rems = design_rems(12.0);

/// Iced inactive hover fill: 8% white in dark mode (row hover).
const TAB_CHIP_HOVER_DARK_RGBA: [u8; 4] = [255, 255, 255, 20];
/// Iced inactive hover fill: 6% black in light mode.
const TAB_CHIP_HOVER_LIGHT_RGBA: [u8; 4] = [0, 0, 0, 15];
/// Iced inactive pressed fill: 12% white in dark mode.
const TAB_CHIP_PRESSED_DARK_RGBA: [u8; 4] = [255, 255, 255, 31];
/// Iced inactive pressed fill: 10% black in light mode.
const TAB_CHIP_PRESSED_LIGHT_RGBA: [u8; 4] = [0, 0, 0, 26];

/// Label of the pinned Home tab, matching the Iced title strip's
/// lowercase app tab.
const HOME_TAB_LABEL: &str = "easyscanlate";
/// Stable id of the New Tab button beside the document tabs.
const NEW_TAB_BUTTON_ID: &str = "shell-new-tab";
/// Stable id of the overflow menu button beside the document tabs.
const TAB_MENU_BUTTON_ID: &str = "shell-document-tabs-more";
/// Stable id of the chip scroll container (tabs are its children).
const TAB_SCROLL_ID: &str = "shell-document-tab-scroll";

/// Fill of a chip under the pointer: an active chip keeps the
/// legacy panel hover shade, an inactive chip takes the legacy
/// 8% white (dark) / 6% black (light) wash.
fn chip_hover_fill(active: bool, is_dark: bool) -> Hsla {
    if active {
        panel_hover()
    } else if is_dark {
        hsla(TAB_CHIP_HOVER_DARK_RGBA)
    } else {
        hsla(TAB_CHIP_HOVER_LIGHT_RGBA)
    }
}

/// Fill of a pressed chip (legacy pressed shades).
fn chip_pressed_fill(active: bool, is_dark: bool) -> Hsla {
    if active {
        panel_pressed()
    } else if is_dark {
        hsla(TAB_CHIP_PRESSED_DARK_RGBA)
    } else {
        hsla(TAB_CHIP_PRESSED_LIGHT_RGBA)
    }
}

/// One legacy chip: fixed 160x24, top-only 6px radius, transparent
/// while inactive and the 0.70 panel fill while active. Hover and
/// pressed shades are the Iced button states; the label size is
/// the legacy 12px design role so it zooms with `ui_font_size`.
fn chip(
    id: impl Into<ElementId>,
    active: bool,
    is_dark: bool,
    text_color: Hsla,
    active_text_color: Hsla,
    ring_color: Hsla,
) -> Tab {
    Tab::new(id)
        .selected(active)
        .flex_shrink_0()
        .w(TAB_CHIP_WIDTH)
        .h(TAB_CHIP_HEIGHT)
        .px(TAB_CHIP_PADDING_X)
        .rounded_tl(TAB_CHIP_RADIUS)
        .rounded_tr(TAB_CHIP_RADIUS)
        .text_size(TAB_CHIP_TEXT_SIZE)
        .text_color(if active {
            active_text_color
        } else {
            text_color
        })
        .bg(if active {
            panel_bg()
        } else {
            transparent_white()
        })
        .hover(move |style| style.bg(chip_hover_fill(active, is_dark)))
        .active(move |style| style.bg(chip_pressed_fill(active, is_dark)))
        // Keyboard focus (the list roves it with the arrow keys) gets
        // the theme ring, inset so the chip neither shifts nor clips.
        .focus_visible(move |style| {
            style.shadow(vec![BoxShadow {
                color: ring_color,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(1.),
                inset: true,
            }])
        })
}

/// Debug selector for the whole chrome row (Home entry plus tab bar).
pub(crate) const TAB_BAR_SELECTOR: &str = "shell-tab-bar";
/// Debug selector wrapping the Home entry button.
pub(crate) const HOME_ENTRY_SELECTOR: &str = "shell-home-entry";
/// Debug selector of the Home chip's app mark (SH-10).
pub(crate) const HOME_ICON_SELECTOR: &str = "shell-home-app-icon";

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

    /// Tab index of this selection. Home and None select no
    /// document tab.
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

/// The legacy title strip's Home app mark: the same bundled
/// `assets/app_icon.ico` bytes Iced decoded for the chip
/// (`ui/src/chrome/tabs.rs:174-181`), decoded once through GPUI's
/// image path instead of the document glyph the port substituted
/// (SH-10). The image keeps the icon's own pixels, like Iced's
/// `iced::widget::image`; the chip draws it at 14x14.
fn home_app_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Ico,
            include_bytes!("../../../../assets/app_icon.ico").to_vec(),
        ))
    }))
}

type HomeClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type TabClickHandler = Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;
type CloseTabHandler = Rc<dyn Fn(&DocumentTabId, &mut Window, &mut App) + 'static>;

/// The shell chrome row: Home chip plus the document chip strip.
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

    /// The pinned Home chip: the Iced title strip's leftmost
    /// `easyscanlate` entry, with the app mark and no close button.
    fn render_home_chip(&self, is_dark: bool, cx: &App) -> Tab {
        let mut home = chip(
            "shell-home-tab",
            self.selection.is_home(),
            is_dark,
            cx.theme().tab_foreground,
            cx.theme().tab_active_foreground,
            cx.theme().ring,
        )
        .accessibility_label("Home (Ctrl+1)")
        .debug_selector(|| HOME_ENTRY_SELECTOR.to_string())
        .gap(px(6.))
        .justify_start()
        .child(
            div()
                .debug_selector(|| HOME_ICON_SELECTOR.to_string())
                .flex_shrink_0()
                .w(px(14.))
                .h(px(14.))
                .child(img(home_app_icon()).w(px(14.)).h(px(14.))),
        )
        .child(div().min_w_0().truncate().child(HOME_TAB_LABEL));
        if let Some(handler) = self.on_home_click.clone() {
            let scroll_handle = self.scroll_handle.clone();
            home = home.on_click(move |event, window, cx| {
                scroll_handle.scroll_to_item(0);
                handler(event, window, cx);
            });
        }
        home
    }

    /// One document chip: fixed legacy geometry, the dirty dot just
    /// before the close button (the legacy title-then-dot ordering),
    /// the title as the SH-03 accessibility/overflow label, and the
    /// close-others/close-all context menu.
    fn render_document_chip(
        &self,
        ix: usize,
        snapshot: &DocumentTabSnapshot,
        is_dark: bool,
        cx: &App,
    ) -> AnyElement {
        let id = snapshot.id();
        let title = snapshot.title().clone();
        let selected = self.selection.tab_index() == Some(ix);
        let mut tab = chip(
            document_tab_selector(id),
            selected,
            is_dark,
            cx.theme().tab_foreground,
            cx.theme().tab_active_foreground,
            cx.theme().ring,
        )
        .accessibility_label(title.clone())
        .debug_selector(move || document_tab_selector(id))
        .gap(px(4.))
        .justify_start()
        .child(div().flex_1().min_w_0().truncate().child(title));

        if snapshot.is_dirty() {
            tab = tab.child(
                div()
                    .debug_selector(move || document_tab_dirty_selector(id))
                    .flex_shrink_0()
                    .w(px(8.))
                    .h(px(8.))
                    .rounded_full()
                    .bg(cx.theme().primary),
            );
        }
        if let Some(handler) = self.on_close_tab.clone() {
            let close_selector = document_tab_close_selector(id);
            tab = tab.child(
                div()
                    .debug_selector(move || close_selector)
                    .flex_shrink_0()
                    .child(
                        Button::new(format!("shell-document-tab-close-{}", id.0))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("Close tab")
                            .on_click(move |_event, window, cx| {
                                // Keep the click from also selecting
                                // the tab being closed (kit tabs guide).
                                cx.stop_propagation();
                                handler(&id, window, cx);
                            }),
                    ),
            );
        }
        if let Some(handler) = self.on_tab_click.clone() {
            let scroll_handle = self.scroll_handle.clone();
            let scroll_ix = ix + 1;
            tab = tab.on_click(move |event, window, cx| {
                scroll_handle.scroll_to_item(scroll_ix);
                handler(&ix, window, cx);
            });
        }
        if self.on_close_tab.is_some()
            || self.on_close_others.is_some()
            || self.on_close_all.is_some()
        {
            let tab_count = self.document_tabs.len();
            let on_close_tab = self.on_close_tab.clone();
            let on_close_others = self.on_close_others.clone();
            let on_close_all = self.on_close_all.clone();
            tab.context_menu(move |mut menu, _window, _cx| {
                if let Some(handler) = on_close_tab.clone() {
                    menu = menu.item(
                        PopupMenuItem::new("Close")
                            .on_click(move |_event, window, cx| handler(&id, window, cx)),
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
            })
            .into_any_element()
        } else {
            tab.into_any_element()
        }
    }

    /// The tab strip body: the Home chip, one chip per document, and
    /// the horizontal scroll container the shell's handle tracks.
    /// `Tabs` supplies the ARIA tab-list semantics and roving
    /// keyboard focus; the chips are the visual presentation.
    fn render_document_tabs(&self, cx: &App) -> impl IntoElement {
        let is_dark = cx.theme().mode.is_dark();
        let mut chips: Vec<AnyElement> = Vec::with_capacity(self.document_tabs.len() + 1);
        chips.push(self.render_home_chip(is_dark, cx).into_any_element());
        for (ix, snapshot) in self.document_tabs.iter().enumerate() {
            chips.push(self.render_document_chip(ix, snapshot, is_dark, cx));
        }
        Tabs::new("shell-document-tabs")
            .flex()
            .items_center()
            .h_full()
            .min_w_0()
            .child(
                div()
                    .id(TAB_SCROLL_ID)
                    .flex()
                    .items_center()
                    .gap(TAB_CHIP_GAP)
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle)
                    .children(chips),
            )
    }

    /// The overflow menu listing every entry, named from the tab
    /// titles (SH-03 / #440) and checked on the current selection.
    fn render_overflow_menu(&self) -> impl IntoElement {
        let snapshots = self.document_tabs.clone();
        let selection = self.selection;
        let scroll_handle = self.scroll_handle.clone();
        let home_handler = self.on_home_click.clone();
        let tab_handler = self.on_tab_click.clone();
        Button::new(TAB_MENU_BUTTON_ID)
            .xsmall()
            .ghost()
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _window, _cx| {
                menu = menu.scrollable(true);
                let mut home_item = PopupMenuItem::new(HOME_TAB_LABEL).checked(selection.is_home());
                if let Some(handler) = home_handler.clone() {
                    let scroll_handle = scroll_handle.clone();
                    home_item = home_item.on_click(move |event, window, cx| {
                        scroll_handle.scroll_to_item(0);
                        handler(event, window, cx);
                    });
                }
                menu = menu.item(home_item);
                for (ix, snapshot) in snapshots.iter().enumerate() {
                    let mut item = PopupMenuItem::new(snapshot.title().clone())
                        .checked(selection == ShellTabSelection::Project(ix));
                    if let Some(handler) = tab_handler.clone() {
                        let scroll_handle = scroll_handle.clone();
                        item = item.on_click(move |_event, window, cx| {
                            scroll_handle.scroll_to_item(ix + 1);
                            handler(&ix, window, cx);
                        });
                    }
                    menu = menu.item(item);
                }
                menu
            })
    }
}

impl RenderOnce for ShellTabBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut plus = Button::new(NEW_TAB_BUTTON_ID)
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .tooltip("New tab");
        if let Some(handler) = self.on_new_tab.clone() {
            plus = plus.on_click(move |event, window, cx| handler(event, window, cx));
        }
        let more = self.render_overflow_menu();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .debug_selector(|| TAB_BAR_SELECTOR.to_string())
            .child(self.render_document_tabs(cx))
            .child(div().flex_shrink_0().child(more))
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
