//! Series cell for a Home row (P8 visual HM-01, issue #333).
//!
//! Legacy parity: Iced rendered the Series column as a searchable
//! dropdown ("No series", every known series, a "+ New series"
//! footer) and opened an inline name editor under the row for the
//! footer action. This module owns the per-row dropdown state; the
//! Home entity owns the assignment itself (settings index, snapshot
//! refresh, and the inline editor), so the cell never writes project
//! state directly.
//!
//! Ownership: one retained [`SeriesCell`] entity per visible Recent
//! row, created by [`HomeView`](super::home_view::HomeView) on the
//! first frame the row appears and pruned when the row leaves the
//! list. The combobox state and its subscription live here for the
//! entity's lifetime; render only reads them (coding guides:
//! entity/render docs). The closed trigger is plain truncated text,
//! matching the legacy cell at rest; hover/open brighten it.

use gpui_kit::component::IndexPath;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::{TestSupportExt as _, *};

use super::home_view::HomeView;
use crate::shell::theme::{panel_muted, panel_text, row_hover};

/// Label of the standalone dropdown option (legacy wording).
pub(crate) const NO_SERIES_LABEL: &str = "No series";
/// Label of the dropdown's create footer (legacy wording).
pub(crate) const NEW_SERIES_LABEL: &str = "+ New series";
/// Placeholder/closed-cell text for a standalone project.
pub(crate) const NO_SERIES_CELL: &str = "\u{2014}";
/// Width of the dropdown popup (the legacy menu is compact).
const MENU_WIDTH: Pixels = px(220.);
/// Legacy menu max height (advanced_dropdown `menu_max_height(240)`).
const MENU_MAX_HEIGHT: Pixels = px(240.);

/// One series dropdown option: `None` = standalone ("No series"),
/// `Some(name)` = a known series. Same shape as the New Project
/// picker's option, local so Home does not depend on that module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesOption {
    name: Option<SharedString>,
}

impl SeriesOption {
    fn standalone() -> Self {
        Self { name: None }
    }

    fn named(name: SharedString) -> Self {
        Self { name: Some(name) }
    }
}

impl SearchableListItem for SeriesOption {
    type Value = Option<SharedString>;

    fn title(&self) -> SharedString {
        match &self.name {
            Some(name) => name.clone(),
            None => SharedString::from(NO_SERIES_LABEL),
        }
    }

    fn value(&self) -> &Option<SharedString> {
        &self.name
    }
}

/// The flat option list: standalone first, then every known series
/// (first-seen order), then the row's current series when the index
/// does not know it yet so the selection can resolve.
fn series_items(names: &[SharedString], current: Option<&SharedString>) -> Vec<SeriesOption> {
    let mut items = Vec::with_capacity(names.len() + 2);
    items.push(SeriesOption::standalone());
    for name in names {
        if !items
            .iter()
            .any(|item| item.name.as_ref() == Some(name))
        {
            items.push(SeriesOption::named(name.clone()));
        }
    }
    if let Some(name) = current
        && !items.iter().any(|item| item.name.as_ref() == Some(name))
    {
        items.push(SeriesOption::named(name.clone()));
    }
    items
}

fn selected_index(items: &[SeriesOption], current: Option<&SharedString>) -> usize {
    items
        .iter()
        .position(|item| item.name.as_ref() == current)
        .unwrap_or(0)
}

/// Debug selector of one row's series cell (stable, path-keyed).
pub(crate) fn series_cell_selector(path: &str) -> SharedString {
    SharedString::from(format!("home-series-cell:{path}"))
}

/// Retained series cell for one Recent row. See the module docs.
pub(crate) struct SeriesCell {
    path: SharedString,
    current: Option<SharedString>,
    items: Vec<SeriesOption>,
    combobox: Entity<ComboboxState<SearchableVec<SeriesOption>>>,
    home: WeakEntity<HomeView>,
    _subscription: Subscription,
}

impl SeriesCell {
    pub(crate) fn new(
        path: SharedString,
        current: Option<SharedString>,
        names: Vec<SharedString>,
        home: WeakEntity<HomeView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = series_items(&names, current.as_ref());
        let selected = selected_index(&items, current.as_ref());
        let combobox = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(items.clone()),
                vec![IndexPath::new(selected)],
                window,
                cx,
            )
            .searchable(true)
        });
        let subscription = cx.subscribe_in(
            &combobox,
            window,
            |this, _state, event, window, cx| {
                if let ComboboxEvent::Change(values) = event
                    && let Some(series) = values.first().cloned()
                    && let Some(home) = this.home.upgrade()
                {
                    let path = this.path.clone();
                    home.update(cx, |home, cx| {
                        home.apply_series_choice(path, series, window, cx);
                    });
                }
            },
        );
        Self {
            path,
            current,
            items,
            combobox,
            home,
            _subscription: subscription,
        }
    }

    /// Align the dropdown with the snapshot: rebuild items when the
    /// known series list changed and move the committed selection to
    /// the row's actual series. Called from HomeView's render before
    /// the row is built; programmatic selection emits no Change.
    pub(crate) fn sync(
        &mut self,
        current: Option<SharedString>,
        names: &[SharedString],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = series_items(names, current.as_ref());
        if items != self.items {
            self.combobox.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(items.clone()), window, cx);
            });
            self.items = items;
        }
        if current != self.current {
            self.combobox.update(cx, |state, cx| {
                state.set_selected_values(&[current.clone()], window, cx);
            });
            self.current = current;
        }
    }

}

impl Render for SeriesCell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let selector = series_cell_selector(self.path.as_ref());
        let path = self.path.clone();
        let home = self.home.clone();
        let create_id =
            SharedString::from(format!("home-series-create:{}", self.path.as_ref()));
        div()
            .test_support()
            .debug_selector(move || selector.to_string())
            .w_full()
            .min_w_0()
            .rounded(px(4.))
            .hover(|style| style.bg(row_hover()))
            .child(
                Combobox::new(&self.combobox)
                    .placeholder(NO_SERIES_CELL)
                    .search_placeholder("Search series...")
                    .appearance(false)
                    .menu_width(MENU_WIDTH)
                    .menu_max_h(MENU_MAX_HEIGHT)
                    .render_trigger(|trigger, _window, _cx| {
                        let label = trigger
                            .selection()
                            .first()
                            .map(|(_index, item)| item.title())
                            .unwrap_or_else(|| SharedString::from(NO_SERIES_CELL));
                        div()
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if trigger.is_open() {
                                panel_text()
                            } else {
                                panel_muted()
                            })
                            .child(label)
                    })
                    .footer(move |_window, _cx| {
                        let home = home.clone();
                        let path = path.clone();
                        Button::new(create_id.clone())
                            .ghost()
                            .label(NEW_SERIES_LABEL)
                            .w_full()
                            .on_click(move |_event, window, cx| {
                                if let Some(home) = home.upgrade() {
                                    let path = path.clone();
                                    home.update(cx, |home, cx| {
                                        home.start_series_creation(path, window, cx);
                                    });
                                }
                            })
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NEW_SERIES_LABEL, NO_SERIES_CELL, NO_SERIES_LABEL, SeriesOption, series_cell_selector,
        series_items,
    };
    use gpui_kit::SharedString;

    #[test]
    fn option_copy_and_order_match_legacy() {
        let names = [
            SharedString::from("B Series"),
            SharedString::from("A Series"),
        ];
        let items = series_items(&names, Some(&SharedString::from("A Series")));
        let labels: Vec<&str> = items
            .iter()
            .map(|item| if item.value().is_some() { "series" } else { "standalone" })
            .collect();
        assert_eq!(labels, ["standalone", "series", "series"]);
        assert_eq!(items[0].title().as_ref(), NO_SERIES_LABEL);
        assert_eq!(NEW_SERIES_LABEL, "+ New series");
        assert_eq!(NO_SERIES_CELL, "\u{2014}");
    }

    #[test]
    fn current_series_not_in_the_index_still_resolves() {
        let items = series_items(&[], Some(&SharedString::from("Fresh")));
        assert_eq!(items.len(), 2);
        assert_eq!(items[1], SeriesOption::named("Fresh".into()));
    }

    #[test]
    fn cell_selector_is_path_keyed() {
        assert_eq!(
            series_cell_selector("C:/books/solo.mmtl").as_ref(),
            "home-series-cell:C:/books/solo.mmtl"
        );
        assert_ne!(
            series_cell_selector("C:/books/a.mmtl"),
            series_cell_selector("C:/books/b.mmtl")
        );
    }
}
