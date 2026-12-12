//! Home Series table cell: the searchable series dropdown with a
//! "+ New series" footer (HM-01, #333; plan section 8.4).
//!
//! Legacy parity (`ui/src/home.rs::series_dropdown_cell`): the Iced
//! cell was a text-looking dropdown whose menu offered "No series",
//! every known series, and a footer that starts the inline new-series
//! editor under the row. This module owns the retained combobox state
//! for one row (an entity, because the popup's open and selection
//! state must survive frames); HomeView owns one per visible row and
//! reacts to [`SeriesCellEvent`].
//!
//! Presentation follows the legacy closed cell: muted text at rest,
//! a subtle fill and main text on hover or while the menu is open, and
//! an em dash for a standalone project. Identity is the project path,
//! never the row position, so a refreshed snapshot keeps the cell and
//! its menu on the same project.

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::button::Button;
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::{IndexPath, Sizable as _, Size};
use gpui_kit::*;

use crate::shell::theme::{design_rems, panel_muted, panel_text, row_hover};

/// Label of the standalone dropdown option (legacy `HomeSeriesOption`
/// display for `None` in the menu).
pub(crate) const NO_SERIES_LABEL: &str = "No series";
/// Footer action that starts the inline new-series editor.
pub(crate) const CREATE_SERIES_LABEL: &str = "+ New series";
/// Debug selector of the footer action (tests click it).
pub(crate) const CREATE_SERIES_SELECTOR: &str = "home-series-create";
/// Closed-cell placeholder for a standalone project (legacy em dash).
pub(crate) const SERIES_PLACEHOLDER: &str = "\u{2014}";
/// Search placeholder inside the dropdown.
const SEARCH_PLACEHOLDER: &str = "Search series\u{2026}";

/// Stable element id of one row's series cell, derived from the
/// project path (the row's identity, like `rows::project_row_id`).
pub(crate) fn series_cell_selector(path: &str) -> String {
    format!("home-series-cell:{path}")
}

/// One series dropdown option: `None` = standalone ("No series"),
/// `Some(name)` = a known series. Mirrors the legacy Iced
/// `HomeSeriesOption`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesOption {
    name: Option<String>,
}

impl SearchableListItem for SeriesOption {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        match &self.name {
            Some(name) => SharedString::from(name.clone()),
            None => SharedString::from(NO_SERIES_LABEL),
        }
    }

    fn value(&self) -> &Self::Value {
        &self.name
    }
}

/// The cell's combobox state: a searchable list of series options
/// (standalone first, then the known series).
type SeriesComboboxState = ComboboxState<SearchableVec<SeriesOption>>;

/// What one cell reports to its owner. The cell owns no index or
/// snapshot state: HomeView applies the change and owns persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SeriesCellEvent {
    /// The user picked a series (`None` = "No series"). `series` is
    /// the raw option value; HomeView normalizes it through the
    /// settings series service before applying.
    Changed {
        path: SharedString,
        series: Option<String>,
    },
    /// The user picked the "+ New series" footer: HomeView opens the
    /// inline editor under this row.
    CreateRequested { path: SharedString },
}

/// One retained row cell. Constructed once per visible project path and
/// reused across frames so an open menu and its search text survive
/// re-renders.
pub(crate) struct SeriesCell {
    path: SharedString,
    combobox: Entity<SeriesComboboxState>,
    /// Known series names currently offered, service-normalized at the
    /// source (HomeSnapshot::series_names).
    available: Vec<String>,
    /// The selection the cell last rendered, used to skip no-op syncs.
    selected: Option<String>,
    _subscription: Subscription,
}

impl EventEmitter<SeriesCellEvent> for SeriesCell {}

impl SeriesCell {
    /// Create the cell once for `path` with the row's current series and
    /// the snapshot's known series list. Selecting any option emits
    /// [`SeriesCellEvent::Changed`]; the footer emits
    /// [`SeriesCellEvent::CreateRequested`].
    pub(crate) fn new(
        path: SharedString,
        current: Option<String>,
        available: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = build_items(&available, &current);
        let selected_ix = items
            .iter()
            .position(|option| option.name == current)
            .unwrap_or(0);
        let combobox = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(items),
                vec![IndexPath::new(selected_ix)],
                window,
                cx,
            )
            .searchable(true)
        });
        let event_path = path.clone();
        let subscription = cx.subscribe_in(
            &combobox,
            window,
            move |this, _state, event, _window, cx| {
                // Change fires only when the selection actually changes;
                // Confirm also fires on every dismissal, so it is not a
                // change signal.
                if let ComboboxEvent::Change(values) = event {
                    let series = values.first().cloned().flatten();
                    if series != this.selected {
                        this.selected = series.clone();
                        cx.emit(SeriesCellEvent::Changed {
                            path: event_path.clone(),
                            series,
                        });
                    }
                }
            },
        );
        Self {
            path,
            combobox,
            available,
            selected: current,
            _subscription: subscription,
        }
    }

    /// Bring the cell in line with the current snapshot row and series
    /// list. No-op when both already match, so render cannot churn the
    /// combobox state. Replacing the items preserves the closed cell's
    /// selection by value and never emits a change event.
    pub(crate) fn sync(
        &mut self,
        current: Option<String>,
        available: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected == current && self.available == available {
            return;
        }
        self.selected = current.clone();
        self.available = available;
        let items = build_items(&self.available, &current);
        self.combobox.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
            state.set_selected_values(&[current], window, cx);
        });
    }
}

impl Render for SeriesCell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        let selector = series_cell_selector(path.as_ref());
        let element_id = SharedString::from(selector.clone());
        let create_id = SharedString::from(format!("home-series-create:{path}"));
        let weak = cx.entity().downgrade();
        // The footer closure receives only `App`, so it re-enters this
        // cell through a weak handle to emit the semantic request.
        let footer = move |_window: &mut Window, _cx: &mut App| -> AnyElement {
            let weak = weak.clone();
            Button::new(create_id.clone())
                .label(CREATE_SERIES_LABEL)
                .w_full()
                .debug_selector(|| CREATE_SERIES_SELECTOR.to_string())
                .on_click(
                    move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                        // Close the menu first (deferred), then ask Home
                        // to open the inline editor: Home defers its
                        // input focus after this close, so the trigger's
                        // focus restoration cannot steal it.
                        window.dispatch_action(Box::new(Cancel), cx);
                        _ = weak.update(cx, |this, cx| {
                            cx.emit(SeriesCellEvent::CreateRequested {
                                path: this.path.clone(),
                            });
                        });
                    },
                )
                .into_any_element()
        };
        div()
            .id(element_id)
            .debug_selector(move || selector.clone())
            .w_full()
            // The cell is its own control: a press must not also count
            // toward the row's select/double-click-open helper.
            .on_mouse_down(
                MouseButton::Left,
                |_event: &MouseDownEvent, _window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                },
            )
            .child(
                Combobox::new(&self.combobox)
                    .appearance(false)
                    .with_size(Size::Small)
                    .w_full()
                    .menu_width(design_rems(240.))
                    .search_placeholder(SEARCH_PLACEHOLDER)
                    .render_trigger(|trigger, _window, _cx| {
                        let label: SharedString = trigger
                            .selection()
                            .first()
                            .and_then(|(_, option)| option.name.clone())
                            .map(SharedString::from)
                            .unwrap_or_else(|| SharedString::from(SERIES_PLACEHOLDER));
                        let mut cell = div()
                            .w_full()
                            .truncate()
                            .text_size(design_rems(12.))
                            .text_color(panel_muted())
                            .child(label);
                        if trigger.is_open() {
                            cell = cell.bg(row_hover()).text_color(panel_text());
                        } else {
                            cell =
                                cell.hover(|style| style.bg(row_hover()).text_color(panel_text()));
                        }
                        cell
                    })
                    .footer(footer),
            )
    }
}

/// Dropdown items: standalone first, then the known series, then the
/// current series when the snapshot list has not caught up yet (so the
/// closed cell can always resolve its selection by value).
fn build_items(available: &[String], current: &Option<String>) -> Vec<SeriesOption> {
    let mut items = Vec::with_capacity(available.len() + 2);
    items.push(SeriesOption { name: None });
    for name in available {
        items.push(SeriesOption {
            name: Some(name.clone()),
        });
    }
    if let Some(name) = current
        && !available.contains(name)
    {
        items.push(SeriesOption {
            name: Some(name.clone()),
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::searchable_list::SearchableListItem as _;

    use super::{
        CREATE_SERIES_LABEL, NO_SERIES_LABEL, SERIES_PLACEHOLDER, SeriesOption, build_items,
        series_cell_selector,
    };

    #[test]
    fn items_offer_standalone_then_names_and_keep_an_unknown_selection() {
        let items = build_items(&["Solo".to_string(), "Bar".to_string()], &None);
        let names: Vec<Option<&str>> = items.iter().map(|option| option.name.as_deref()).collect();
        assert_eq!(names, [None, Some("Solo"), Some("Bar")]);

        // A selection the known list no longer carries stays resolvable.
        let items = build_items(&["Solo".to_string()], &Some("Elsewhere".to_string()));
        assert_eq!(
            items.last().map(|option| option.name.as_deref()),
            Some(Some("Elsewhere"))
        );
        // The known list already containing the selection adds no duplicate.
        let items = build_items(&["Solo".to_string()], &Some("Solo".to_string()));
        assert_eq!(
            items
                .iter()
                .filter(|option| option.name.as_deref() == Some("Solo"))
                .count(),
            1
        );
    }

    #[test]
    fn labels_match_the_legacy_cell() {
        assert_eq!(NO_SERIES_LABEL, "No series");
        assert_eq!(CREATE_SERIES_LABEL, "+ New series");
        assert_eq!(SERIES_PLACEHOLDER, "\u{2014}");
        assert_eq!(SeriesOption { name: None }.title().as_ref(), "No series");
        assert_eq!(
            SeriesOption {
                name: Some("Solo".to_string())
            }
            .title()
            .as_ref(),
            "Solo"
        );
    }

    #[test]
    fn selector_is_path_based() {
        assert_eq!(
            series_cell_selector("C:/books/solo.mmtl"),
            "home-series-cell:C:/books/solo.mmtl"
        );
        assert_ne!(
            series_cell_selector("C:/books/solo.mmtl"),
            series_cell_selector("C:/books/other.mmtl")
        );
    }
}
