//! Series assignment picker for the New Project dialog (issue
//! #108, plan section 8.4).
//!
//! Ownership: [`SeriesPicker`] is a retained entity owned by
//! `super::dialog::NewProjectDialog`. It owns the series
//! `ComboboxState`, the inline new-series `InputState`, and the
//! picker-local creating/error state. Rendering only reads those
//! handles; no entity is recreated per frame (coding guides:
//! entity/render docs).
//!
//! Legacy parity (`ui/src/new_project.rs`, `src/app/new_project.rs`
//! series handlers, unified by the settings series service in
//! issue #100):
//!
//! - The dropdown always offers "No series" (standalone) plus
//!   every known series; picking one selects it as the pending
//!   series for the not-yet-created project.
//! - NP-06: the section starts collapsed behind a divider and a
//!   muted "+ Add to a series" toggle. Expanding (or any existing
//!   selection) draws the searchable dropdown
//!   (ui/src/new_project.rs:423-525).
//! - "+ New series" lives in the dropdown footer, not below the
//!   trigger: it closes the menu and opens an inline name field
//!   with Add/Cancel. Add trims through the service and selects the
//!   new name; Cancel discards the typed name and keeps the
//!   previous selection.
//! - Blank means standalone everywhere, and case is preserved
//!   and significant (`Solo` and `solo` are different series).
//!   All of that lives in `easyscanlate_settings::series`
//!   (`normalize_series` / `create_series_name`); this module
//!   never trims series names locally. The only comparison here
//!   is the exact-match duplicate check against the known list,
//!   applied to names the service already normalized.
//!
//! Deliberate deviations, surfaced per the issue scope
//! ("surface conflicts and invalid names"): a blank Add and an
//! Add naming an already-known series keep the inline field
//! open with an error instead of silently closing (legacy blank
//! Add kept the previous selection and closed). No index write
//! happens here: a project does not exist yet, so the pending
//! selection is resolved for the dialog's create request and
//! recorded only when the created project is touched in the
//! index (settings series module docs).

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div, px,
};
use crate::shell::theme::{TEXT_LABEL, design_rems, panel_border, panel_muted};

/// Label of the standalone dropdown option (legacy `SeriesOption`
/// display for `None`).
const NO_SERIES_LABEL: &str = "No series";

/// Collapsed-section toggle (legacy `new_project.rs:502-518`).
const ADD_TO_SERIES_LABEL: &str = "+ Add to a series";

/// Footer action label, inside the dropdown (legacy `Footer::new`).
const CREATE_SERIES_LABEL: &str = "+ New series";

/// Debug selector of the section divider (NP-06).
pub(crate) const SERIES_DIVIDER_SELECTOR: &str = "new-project-series-divider";
/// Debug selector of the collapsed "+ Add to a series" toggle (NP-06).
pub(crate) const SERIES_ADD_SELECTOR: &str = "new-project-series-add";
/// Debug selector of the expanded searchable picker (NP-06).
pub(crate) const SERIES_PICKER_SELECTOR: &str = "new-project-series-picker";
/// Debug selector of the dropdown's "+ New series" footer action (NP-06).
pub(crate) const SERIES_CREATE_SELECTOR: &str = "new-project-series-create";
/// Debug selector of the inline new-series name row (NP-06).
pub(crate) const SERIES_CREATE_ROW_SELECTOR: &str = "new-project-series-create-row";

/// One series dropdown option: `None` = standalone ("No
/// series"), `Some(name)` = a known series. Mirrors the legacy
/// Iced `SeriesOption` in `ui/src/new_project.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesOption {
    pub(crate) name: Option<String>,
}

impl SeriesOption {
    fn standalone() -> Self {
        Self { name: None }
    }

    fn named(name: String) -> Self {
        Self { name: Some(name) }
    }
}

impl SearchableListItem for SeriesOption {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        match &self.name {
            Some(name) => SharedString::from(name.clone()),
            None => SharedString::from(NO_SERIES_LABEL),
        }
    }

    fn value(&self) -> &Option<String> {
        &self.name
    }
}

/// The picker's combobox state type: searchable list of series
/// options (standalone first, then known series).
type SeriesComboboxState = ComboboxState<SearchableVec<SeriesOption>>;

/// Retained series picker entity: combobox selection plus the
/// inline create-series flow. Created once by the dialog's
/// owner in `SeriesPicker::new`; the known-series list is
/// caller-supplied (the owner feeds it from the settings series
/// service, `series_names()`) and refreshed with
/// [`SeriesPicker::set_available_series`].
pub(crate) struct SeriesPicker {
    combobox: Entity<SeriesComboboxState>,
    create_input: Entity<InputState>,
    /// Known series names offered in the dropdown, normalized
    /// by the settings service at the source.
    available: Vec<String>,
    /// Name created through the inline flow in this dialog
    /// session. It joins the dropdown immediately so it can be
    /// re-selected and duplicate-checked before any index
    /// write exists (the project is not created yet).
    pending_created: Option<String>,
    /// Whether the collapsed "+ Add to a series" section has been
    /// expanded (NP-06, legacy `NewProjectState::series_open`).
    open: bool,
    creating: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl SeriesPicker {
    /// Create the picker once. `available_series` is the known
    /// series list (see the struct docs); the initial selection
    /// is standalone ("No series"), as in the legacy dialog.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        available_series: Vec<String>,
    ) -> Self {
        let items = Self::build_items(&available_series, &None, &None);
        let combobox = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(items),
                vec![IndexPath::new(0)],
                window,
                cx,
            )
            .searchable(true)
        });
        let create_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("New series name...")
        });
        let mut subscriptions = Vec::with_capacity(2);
        subscriptions.push(cx.subscribe_in(
            &combobox,
            window,
            move |this, _state, event, window, cx| {
                if let ComboboxEvent::Change(_values) = event {
                    this.apply_selection(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &create_input,
            window,
            move |this, _state, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm_create(window, cx),
                InputEvent::Change => this.clear_error(cx),
                _ => {}
            },
        ));
        Self {
            combobox,
            create_input,
            available: available_series,
            pending_created: None,
            open: false,
            creating: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    /// The combobox state handle (rendering reads it here).
    #[cfg(test)]
    pub(crate) fn combobox(&self) -> &Entity<SeriesComboboxState> {
        &self.combobox
    }

    /// The retained inline new-series name input handle.
    #[cfg(test)]
    pub(crate) fn create_input(&self) -> &Entity<InputState> {
        &self.create_input
    }

    /// Whether the inline create field is currently shown.
    #[cfg(test)]
    pub(crate) fn is_creating(&self) -> bool {
        self.creating
    }

    /// Whether the section draws the picker: expanded by the user,
    /// or already carrying a selection (NP-06, legacy
    /// `series_open || series.is_some()`).
    pub(crate) fn is_expanded(&self, cx: &App) -> bool {
        self.open || self.selected_series(cx).is_some()
    }

    /// Expand the collapsed section (legacy
    /// `NewProjectSeriesToggle`, NP-06). The combobox trigger takes
    /// focus so the keyboard can open the searchable menu directly.
    fn expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.combobox.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Reset the section for a fresh dialog opening: legacy
    /// `NewProjectState` starts with `series_open: false` and no
    /// in-flight creator (NP-06). The pending selection is retained,
    /// as it always was in the port.
    pub(crate) fn reset_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.open || self.creating || self.error.is_some();
        self.open = false;
        self.creating = false;
        self.error = None;
        self.clear_create_input(window, cx);
        if changed {
            cx.notify();
        }
    }

    /// Current picker error (blank or duplicate new-series
    /// name), if any. The dialog mirrors this into its series
    /// field error on submit so the error blocks creation.
    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// The pending series for the create request, resolved
    /// through the settings series service: `None` means
    /// standalone (blank always does), case preserved.
    pub(crate) fn selected_series(&self, cx: &App) -> Option<String> {
        let raw = self.combobox.read(cx).selected_value();
        easyscanlate_settings::series::normalize_series(raw.flatten())
    }

    /// Replace the known series list (owner refresh when the
    /// series index changes). The current selection is
    /// preserved by value; a pending-created or otherwise
    /// not-yet-listed selection stays in the dropdown. Notifies
    /// once when the list actually changes.
    pub(crate) fn set_available_series(
        &mut self,
        available: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if available == self.available {
            return;
        }
        let selected = self.selected_series(cx);
        self.available = available;
        let items = Self::build_items(&self.available, &self.pending_created, &selected);
        self.combobox.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
            state.set_selected_values(&[selected.clone()], window, cx);
        });
        cx.notify();
    }

    /// Select a series programmatically (pending value for the
    /// not-yet-created project; `None` = standalone). The name
    /// is normalized through the settings service first. Also
    /// the shared path behind inline-create confirmation.
    #[cfg(test)]
    pub(crate) fn select_series(
        &mut self,
        series: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let normalized = easyscanlate_settings::series::normalize_series(series);
        self.combobox.update(cx, |state, cx| {
            state.set_selected_values(&[normalized], window, cx);
        });
        self.close_creator(window, cx);
    }

    /// Open the inline new-series field with an empty draft
    /// (legacy `handle_series_create_start`), then focus it.
    pub(crate) fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        self.creating = true;
        // The creator only exists inside the expanded section.
        self.open = true;
        self.error = None;
        self.clear_create_input(window, cx);
        cx.notify();
        self.focus_create_input(window, cx);
    }

    /// Confirm the inline new-series name: normalize through
    /// the settings service, then select it as pending. A blank
    /// name or an already-known series surfaces an error and
    /// keeps the field open with the previous selection intact.
    pub(crate) fn confirm_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating {
            return;
        }
        let draft = self.create_input.read(cx).value().to_string();
        let Some(name) = easyscanlate_settings::series::create_series_name(&draft) else {
            self.set_error(SharedString::from("Enter a new series name."), cx);
            self.focus_create_input(window, cx);
            return;
        };
        if self.is_known_series(&name) {
            let message = format!(
                "A series named \u{201c}{name}\u{201d} already exists. \
                 Select it from the list instead."
            );
            self.set_error(SharedString::from(message), cx);
            self.focus_create_input(window, cx);
            return;
        }
        self.pending_created = Some(name.clone());
        let items = Self::build_items(&self.available, &self.pending_created, &Some(name.clone()));
        self.combobox.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
            state.set_selected_values(&[Some(name)], window, cx);
        });
        self.creating = false;
        self.error = None;
        self.clear_create_input(window, cx);
        cx.notify();
    }

    /// Cancel the inline create flow: discard the draft and
    /// error, keep the previous selection (legacy
    /// `handle_series_cancel`).
    pub(crate) fn cancel_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating && self.error.is_none() {
            return;
        }
        self.creating = false;
        self.error = None;
        self.clear_create_input(window, cx);
        cx.notify();
    }

    /// Focus the control that owns series errors: the inline
    /// name field while creating, otherwise the combobox
    /// trigger. The dialog calls this after a blocked submit.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.creating {
            self.create_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        } else {
            self.combobox.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    /// Dropdown items: standalone first, then the known series,
    /// then a pending-created or preserved selection that is
    /// not known yet (so `set_selected_values` can resolve it).
    fn build_items(
        available: &[String],
        pending_created: &Option<String>,
        selected: &Option<String>,
    ) -> Vec<SeriesOption> {
        let mut items = Vec::with_capacity(available.len() + 2);
        items.push(SeriesOption::standalone());
        for name in available {
            items.push(SeriesOption::named(name.clone()));
        }
        if let Some(name) = pending_created
            && !available.contains(name)
        {
            items.push(SeriesOption::named(name.clone()));
        }
        if let Some(name) = selected
            && !available.contains(name)
            && pending_created.as_ref() != Some(name)
        {
            items.push(SeriesOption::named(name.clone()));
        }
        items
    }

    /// Exact-match membership in the known list. `name` must
    /// already be service-normalized (callers pass
    /// `create_series_name` output); case is significant, per
    /// the settings service.
    fn is_known_series(&self, name: &str) -> bool {
        self.available.iter().any(|known| known == name)
            || self.pending_created.as_deref() == Some(name)
    }

    /// Combobox `Change` handler body. The combobox state has
    /// already committed the new selection when it emits, so
    /// only the legacy select side effects remain here: close
    /// the inline creator and discard its draft/error.
    fn apply_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_creator(window, cx);
    }

    /// Close the inline creator without changing the selection.
    /// Notifies only when picker state actually changed.
    fn close_creator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.creating || self.error.is_some();
        self.creating = false;
        self.error = None;
        self.clear_create_input(window, cx);
        if changed {
            cx.notify();
        }
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            self.error = None;
            cx.notify();
        }
    }

    fn set_error(&mut self, error: SharedString, cx: &mut Context<Self>) {
        if self.error.as_ref() != Some(&error) {
            self.error = Some(error);
            cx.notify();
        }
    }

    fn clear_create_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
    }

    fn focus_create_input(&self, window: &mut Window, cx: &mut App) {
        self.create_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }
}

impl Render for SeriesPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // NP-06 parity: Iced keeps the section behind a divider and a
        // muted "+ Add to a series" toggle until it is expanded or a
        // series is selected; only then does the searchable dropdown
        // appear (ui/src/new_project.rs:423-525).
        let divider = div()
            .id(SERIES_DIVIDER_SELECTOR)
            .debug_selector(|| SERIES_DIVIDER_SELECTOR.to_string())
            .h(px(1.))
            .w_full()
            .bg(panel_border());
        if !self.is_expanded(cx) {
            return div()
                .flex()
                .flex_col()
                .gap(design_rems(4.))
                .w_full()
                .child(divider)
                .child(
                    Button::new(SERIES_ADD_SELECTOR)
                        .debug_selector(|| SERIES_ADD_SELECTOR.to_string())
                        .ghost()
                        .small()
                        .compact()
                        .label(ADD_TO_SERIES_LABEL)
                        .w_full()
                        .justify_start()
                        .text_color(panel_muted())
                        .on_click(cx.listener(|this, _event, window, cx| {
                            this.expand(window, cx);
                        })),
                );
        }
        // The footer closure receives only `App`, so it re-enters the
        // picker through a weak handle (the HM-01 pattern). Closing the
        // menu first lets its deferred focus restore run before the
        // creator focuses its name input.
        let weak = cx.entity().downgrade();
        let footer = move |_window: &mut Window, _cx: &mut App| -> AnyElement {
            let weak = weak.clone();
            Button::new(SERIES_CREATE_SELECTOR)
                .debug_selector(|| SERIES_CREATE_SELECTOR.to_string())
                .ghost()
                .small()
                .label(CREATE_SERIES_LABEL)
                .w_full()
                .justify_start()
                .on_click(
                    move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                        window.dispatch_action(Box::new(Cancel), cx);
                        _ = weak.update(cx, |_this, cx| {
                            cx.defer_in(window, |this, window, cx| {
                                this.start_create(window, cx);
                            });
                        });
                    },
                )
                .into_any_element()
        };
        let mut picker = div()
            .flex()
            .flex_col()
            .gap(design_rems(8.))
            .w_full()
            .child(divider)
            .child(
                div()
                    .id(SERIES_PICKER_SELECTOR)
                    .debug_selector(|| SERIES_PICKER_SELECTOR.to_string())
                    .w_full()
                    .child(
                        Combobox::new(&self.combobox)
                            .placeholder(NO_SERIES_LABEL)
                            .search_placeholder("Search series...")
                            .w_full()
                            .footer(footer),
                    ),
            );
        if self.creating {
            picker = picker.child(
                div()
                    .id(SERIES_CREATE_ROW_SELECTOR)
                    .debug_selector(|| SERIES_CREATE_ROW_SELECTOR.to_string())
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.create_input)))
                    .child(
                        Button::new("new-series-add")
                            .primary()
                            .label("Add")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.confirm_create(window, cx);
                            })),
                    )
                    .child(
                        Button::new("new-series-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.cancel_create(window, cx);
                            })),
                    ),
            );
        }
        if let Some(error) = self.error.clone() {
            picker = picker.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().danger)
                    .child(error),
            );
        }
        picker
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px};

    use super::*;

    fn setup<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<SeriesPicker>, &'a mut VisualTestContext) {
        // Production init sequence first (kit init + settings +
        // theme sync), as in the dialog tests, so render can
        // read theme tokens.
        cx.update(crate::bootstrap::init_app);
        cx.add_window_view(|window, cx| {
            SeriesPicker::new(
                window,
                cx,
                vec!["Solo".to_string(), "Bar".to_string()],
            )
        })
    }

    fn selected(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) -> Option<String> {
        picker.read_with(cx, |picker, cx| picker.selected_series(cx))
    }

    fn creating(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) -> bool {
        picker.read_with(cx, |picker, _cx| picker.is_creating())
    }

    fn error(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) -> Option<String> {
        picker.read_with(cx, |picker, _cx| {
            picker.error().map(|error| error.to_string())
        })
    }

    fn create_text(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) -> String {
        let input = picker.read_with(cx, |picker, _cx| picker.create_input().clone());
        input.read_with(cx, |state, _cx| state.value().to_string())
    }

    fn set_create_text(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>, value: &str) {
        let input = picker.read_with(cx, |picker, _cx| picker.create_input().clone());
        let value = value.to_string();
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn select(
        cx: &mut VisualTestContext,
        picker: &Entity<SeriesPicker>,
        series: Option<String>,
    ) {
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.select_series(series, window, cx))
        });
    }

    fn start_create(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) {
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.start_create(window, cx))
        });
    }

    fn confirm_create(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) {
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.confirm_create(window, cx))
        });
    }

    fn cancel_create(cx: &mut VisualTestContext, picker: &Entity<SeriesPicker>) {
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.cancel_create(window, cx))
        });
    }

    /// Click the center of a debug-selector target (the Home tests'
    /// helper shape).
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} must be drawn"));
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    fn render(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    /// NP-06 parity: Iced starts the series section collapsed as
    /// "+ Add to a series"; expanding reveals the searchable dropdown,
    /// and "+ New series" lives in that dropdown's footer, not as a
    /// button under the trigger (ui/src/new_project.rs:423-525).
    #[gpui_kit::test]
    fn section_starts_collapsed_and_creates_from_the_dropdown_footer(
        cx: &mut TestAppContext,
    ) {
        let (picker, cx) = setup(cx);
        // The legacy section is rem-based like the rest of the form.
        cx.update(|window, _cx| window.set_rem_size(px(12.)));
        render(cx);

        // Collapsed: only the divider and the muted toggle exist. The
        // picker and the create action are not standalone controls.
        assert!(!picker.read_with(cx, |picker, cx| picker.is_expanded(cx)));
        let divider = cx
            .debug_bounds(SERIES_DIVIDER_SELECTOR)
            .expect("the section divider is painted");
        let add = cx
            .debug_bounds(SERIES_ADD_SELECTOR)
            .expect("the collapsed toggle is painted");
        assert!(
            add.top() > divider.bottom(),
            "the toggle follows the divider: {add:?} vs {divider:?}"
        );
        assert!(
            cx.debug_bounds(SERIES_PICKER_SELECTOR).is_none(),
            "the searchable picker stays hidden while collapsed"
        );
        assert!(
            cx.debug_bounds(SERIES_CREATE_SELECTOR).is_none(),
            "the create action is not drawn outside the dropdown"
        );

        // Expanding swaps the toggle for the searchable picker.
        click(cx, SERIES_ADD_SELECTOR);
        render(cx);
        assert!(picker.read_with(cx, |picker, cx| picker.is_expanded(cx)));
        assert!(
            cx.debug_bounds(SERIES_ADD_SELECTOR).is_none(),
            "the toggle gives way to the picker"
        );
        let trigger = cx
            .debug_bounds(SERIES_PICKER_SELECTOR)
            .expect("the expanded picker is painted");
        assert!(
            trigger.top() > divider.bottom(),
            "the picker follows the divider: {trigger:?} vs {divider:?}"
        );

        // The footer action appears only while the dropdown is open,
        // which proves it lives inside the menu rather than under it.
        assert!(cx.debug_bounds(SERIES_CREATE_SELECTOR).is_none());
        click(cx, SERIES_PICKER_SELECTOR);
        render(cx);
        assert!(
            cx.debug_bounds(SERIES_CREATE_SELECTOR).is_some(),
            "the dropdown footer carries the create action"
        );

        // The footer closes the menu and opens the inline creator.
        click(cx, SERIES_CREATE_SELECTOR);
        render(cx);
        assert!(
            picker.read_with(cx, |picker, _cx| picker.is_creating()),
            "the footer starts the inline creator"
        );
        assert!(
            cx.debug_bounds(SERIES_CREATE_ROW_SELECTOR).is_some(),
            "the inline name row is painted"
        );
        assert!(
            cx.debug_bounds(SERIES_CREATE_SELECTOR).is_none(),
            "the menu closes when the creator opens"
        );

        // Creating through the footer selects the new name and keeps
        // the section expanded, as Iced's `series.is_some()` branch.
        set_create_text(cx, &picker, "  Fresh  ");
        confirm_create(cx, &picker);
        render(cx);
        assert_eq!(selected(cx, &picker), Some("Fresh".to_string()));
        assert!(!picker.read_with(cx, |picker, _cx| picker.is_creating()));
        assert!(
            cx.debug_bounds(SERIES_PICKER_SELECTOR).is_some(),
            "a selected series keeps the picker visible"
        );
        assert!(
            cx.debug_bounds(SERIES_ADD_SELECTOR).is_none(),
            "the collapsed toggle never returns while a series is selected"
        );
    }

    #[gpui_kit::test]
    fn existing_series_selection_and_standalone(cx: &mut TestAppContext) {
        let (picker, cx) = setup(cx);
        assert_eq!(
            selected(cx, &picker),
            None,
            "default selection is standalone"
        );

        select(cx, &picker, Some("Solo".to_string()));
        assert_eq!(selected(cx, &picker), Some("Solo".to_string()));

        // Normalization is the settings service's: surrounding
        // whitespace is trimmed, case preserved.
        select(cx, &picker, Some("  Bar ".to_string()));
        assert_eq!(selected(cx, &picker), Some("Bar".to_string()));

        // The standalone option resolves back to None.
        select(cx, &picker, None);
        assert_eq!(selected(cx, &picker), None);
        select(cx, &picker, Some("   ".to_string()));
        assert_eq!(selected(cx, &picker), None, "blank means standalone");

        cx.update(|window, cx| window.render_frame(cx));
    }

    #[gpui_kit::test]
    fn new_series_creation_selects_the_pending_name(cx: &mut TestAppContext) {
        let (picker, cx) = setup(cx);
        start_create(cx, &picker);
        assert!(creating(cx, &picker));
        set_create_text(cx, &picker, "  Fresh  ");
        confirm_create(cx, &picker);

        assert_eq!(
            selected(cx, &picker),
            Some("Fresh".to_string()),
            "service-trimmed name becomes the pending selection"
        );
        assert!(!creating(cx, &picker), "creator closes after Add");
        assert_eq!(error(cx, &picker), None);
        assert_eq!(create_text(cx, &picker), "", "draft is cleared");

        cx.update(|window, cx| window.render_frame(cx));
    }

    #[gpui_kit::test]
    fn duplicate_and_blank_names_surface_errors_and_keep_selection(cx: &mut TestAppContext) {
        let (picker, cx) = setup(cx);
        select(cx, &picker, Some("Solo".to_string()));

        start_create(cx, &picker);
        set_create_text(cx, &picker, "Solo");
        confirm_create(cx, &picker);
        let message = error(cx, &picker).expect("duplicate must surface an error");
        assert!(message.contains("Solo"), "got: {message}");
        assert!(message.contains("already exists"), "got: {message}");
        assert!(creating(cx, &picker), "creator stays open on conflict");
        assert_eq!(
            selected(cx, &picker),
            Some("Solo".to_string()),
            "previous selection pointer is unchanged (coincidentally same \
             name, now reached via the known list, not the creator)"
        );

        // Case differs: the service treats `solo` as a distinct
        // series from `Solo`, so this Add succeeds.
        set_create_text(cx, &picker, "solo");
        confirm_create(cx, &picker);
        assert_eq!(error(cx, &picker), None);
        assert_eq!(selected(cx, &picker), Some("solo".to_string()));

        // Blank is invalid: error surfaces, creator stays open,
        // selection is untouched.
        start_create(cx, &picker);
        set_create_text(cx, &picker, "   ");
        confirm_create(cx, &picker);
        assert_eq!(
            error(cx, &picker).as_deref(),
            Some("Enter a new series name.")
        );
        assert!(creating(cx, &picker));
        assert_eq!(selected(cx, &picker), Some("solo".to_string()));
    }

    #[gpui_kit::test]
    fn cancel_create_keeps_the_previous_selection(cx: &mut TestAppContext) {
        let (picker, cx) = setup(cx);
        select(cx, &picker, Some("Solo".to_string()));

        start_create(cx, &picker);
        set_create_text(cx, &picker, "Bar 2");
        cancel_create(cx, &picker);

        assert!(!creating(cx, &picker));
        assert_eq!(error(cx, &picker), None);
        assert_eq!(create_text(cx, &picker), "", "draft is discarded");
        assert_eq!(
            selected(cx, &picker),
            Some("Solo".to_string()),
            "cancel keeps the previous selection (legacy parity)"
        );

        cx.update(|window, cx| window.render_frame(cx));
    }

    #[gpui_kit::test]
    fn picker_entities_survive_rerenders_without_resetting(cx: &mut TestAppContext) {
        let (picker, cx) = setup(cx);
        let ids_before = picker.read_with(cx, |picker, _cx| {
            (
                picker.combobox().entity_id(),
                picker.create_input().entity_id(),
            )
        });

        select(cx, &picker, Some("Solo".to_string()));
        start_create(cx, &picker);
        set_create_text(cx, &picker, "Fresh");
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| window.render_frame(cx));

        let ids_after = picker.read_with(cx, |picker, _cx| {
            (
                picker.combobox().entity_id(),
                picker.create_input().entity_id(),
            )
        });
        assert_eq!(ids_before, ids_after, "picker entities must not be recreated");
        assert_eq!(create_text(cx, &picker), "Fresh");
        assert_eq!(selected(cx, &picker), Some("Solo".to_string()));
    }
}