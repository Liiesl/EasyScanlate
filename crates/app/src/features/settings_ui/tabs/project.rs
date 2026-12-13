//! Project settings tab (issue #261, plan section 8.5).
//!
//! The real body behind the Settings Project navigation tab:
//! the current project's series assignment and target
//! (selected) translation profile, ported from the legacy
//! Settings Project card (`ui/src/settings.rs`,
//! `project_cards`) and bound to the #121 `ProjectSettings`
//! snapshot/apply contract.
//!
//! Ownership: a retained entity like the other settings tab
//! modules. The tab never owns project state - it holds the
//! active project's `Entity<ProjectModel>` handle (the shell
//! hands it to `SettingsView::set_project` before opening the
//! dialog), the retained dropdown/Select/Input states, and the
//! model subscriptions. Every commit snapshots the model through
//! `ProjectSettings::from_model`, changes exactly one field,
//! and applies through `ProjectSettings::apply_to_model`, so
//! the model's own dirty + notify path remains the single
//! writer (series via the wrapper's dirty+notify path,
//! profile via the `ProfileSelected` event path).
//!
//! Series control (visual parity ST-20, `ui/src/settings.rs:1310-1398`):
//! the searchable dropdown offers "No series" (standalone) above a
//! "Series" group carrying every known series from the settings series
//! index plus the model's current series when it is not tracked yet.
//! The legacy "+ New series" footer opens the inline field that mirrors
//! the New Project picker (#108): blank and duplicate names surface an
//! error and keep the field open, and a new name is applied to the model
//! immediately. A series commit also retags the settings series index
//! (legacy `assign_project_series`), so Home's sidebar reflects the
//! assignment as soon as it is shown instead of waiting for the project
//! save. Target profile: a Select over the project's profiles by stable
//! `ProfileId`.
//!
//! With no active project (the title-bar Settings button on
//! Home) the tab renders the legacy empty state instead of
//! disabled controls. Programmatic Select/Input writes emit no
//! Confirm/commit events, so syncing from the model cannot loop
//! back into a write.

use std::rc::Rc;

use easyscanlate_model::{ProfileId, Profiles};
use gpui_kit::assets::IconName;
use gpui_kit::base::actions::Cancel;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{
    SearchableListDelegate, SearchableListItem,
};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::*;

use crate::features::project::model::ProjectModel;
use crate::features::project::project_settings::{ProjectSettings, project_title};

use super::super::card::{card, plain_separator};
use super::super::form::{field_row, helper_text};
use super::super::navigation::SettingsTab;
use super::super::registry::{ControlKind, FieldDescriptor, FieldValidation};
use crate::shell::theme::{TEXT_LABEL, design_rems};

/// Tab heading (navigation label, legacy wording).
pub(crate) const PROJECT_TAB_TITLE: &str = "Project";
/// Field descriptor owned by this tab (#356): the legacy
/// Project card is a single search unit gated on these terms
/// ('project_cards' in ui/src/settings.rs), so one descriptor
/// carries the whole card into global search.
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[FieldDescriptor {
    id: "project_series",
    label: "Series",
    tab: SettingsTab::Project,
    keywords: &["project", "series", "group", "sidebar"],
    control_kind: ControlKind::Select,
    validation: FieldValidation::None,
}];
/// Debug selector of the series dropdown wrapper.
pub(crate) const PROJECT_TAB_SERIES_SELECTOR: &str = "settings-project-series";
/// Debug selector of the dropdown's "+ New series" footer action.
pub(crate) const PROJECT_TAB_SERIES_CREATE_SELECTOR: &str =
    "settings-project-series-create";
/// Debug selector of the inline new-series row.
pub(crate) const PROJECT_TAB_SERIES_CREATE_ROW_SELECTOR: &str =
    "settings-project-series-create-row";
/// Debug selector of the target-profile Select wrapper.
pub(crate) const PROJECT_TAB_PROFILE_SELECTOR: &str = "settings-project-profile";
/// Debug selector of the no-project empty state.
pub(crate) const PROJECT_TAB_EMPTY_SELECTOR: &str = "settings-project-empty";
/// Debug selector of the save-state line.
pub(crate) const PROJECT_TAB_DIRTY_SELECTOR: &str = "settings-project-dirty";
/// Label of the standalone dropdown option (legacy wording).
const NO_SERIES_LABEL: &str = "No series";
/// Group label above the known series (legacy `MenuItem::Label`).
const SERIES_GROUP_LABEL: &str = "Series";
/// Debug selector of the drawn group header.
pub(crate) const PROJECT_TAB_SERIES_GROUP_SELECTOR: &str =
    "settings-project-series-group";
/// Debug selector prefix of one dropdown option row.
pub(crate) const PROJECT_TAB_SERIES_OPTION_PREFIX: &str =
    "settings-project-series-option:";
/// Blank label of the standalone section's invisible header twin: a
/// no-break space keeps the same line box as "Series" without
/// repeating the label to assistive technology.
const STANDALONE_HEADER_LABEL: &str = "\u{00A0}";
/// Dropdown footer action that opens the inline creator.
const CREATE_SERIES_LABEL: &str = "+ New series";
/// Legacy helper under the series row (`ui/src/settings.rs:1394`).
const SERIES_HELPER: &str =
    "Saved with your project when you save. The home sidebar updates right away.";
/// Legacy no-project copy (`ui/src/settings.rs:1317`).
const NO_PROJECT_HELPER: &str =
    "Open or create a project first, then you can assign it to a series.";

/// One series dropdown option: `None` = standalone ("No
/// series"), `Some(name)` = a known series. Same shape as the
/// New Project picker's option, local so this tab owns no
/// dependency on the home feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesOption {
    name: Option<String>,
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

    fn render(&self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let selector =
            format!("{}{}", PROJECT_TAB_SERIES_OPTION_PREFIX, self.title());
        div()
            .debug_selector(move || selector.clone())
            .child(self.title())
    }

    fn value(&self) -> &Option<String> {
        &self.name
    }
}

/// One target-profile dropdown option: the profile's stable id
/// plus its display name (the project results picker's shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileOption {
    id: ProfileId,
    name: SharedString,
}

impl SearchableListItem for ProfileOption {
    type Value = ProfileId;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &ProfileId {
        &self.id
    }
}

/// Distinct non-empty series names from the tracked index,
/// first-seen order (the index is most-recent first).
fn known_series_names() -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut names = Vec::new();
    for item in easyscanlate_settings::series::list_series() {
        if let Some(name) = item.series
            && seen.insert(name.clone())
        {
            names.push(name);
        }
    }
    names
}

/// Dropdown items: standalone first, then the known series,
/// then the model's current series when the index does not
/// know it yet (a name applied in this session enters the index
/// only when the project is saved).
fn series_options(available: &[String], current: Option<&str>) -> Vec<SeriesOption> {
    let mut items = Vec::with_capacity(available.len() + 2);
    items.push(SeriesOption::standalone());
    for name in available {
        items.push(SeriesOption::named(name.clone()));
    }
    if let Some(name) = current.filter(|name| !name.trim().is_empty())
        && !available.iter().any(|known| known == name)
    {
        items.push(SeriesOption::named(name.to_string()));
    }
    items
}

/// Split the dropdown options into Iced's two sections: the
/// standalone "No series" row and the known names under the "Series"
/// label (`ui/src/settings.rs:1320-1346`).
fn series_parts(
    available: &[String],
    current: Option<&str>,
) -> (SeriesOption, Vec<SeriesOption>) {
    let mut options = series_options(available, current).into_iter();
    let standalone = options
        .next()
        .unwrap_or_else(SeriesOption::standalone);
    (standalone, options.collect())
}

/// Iced's group header: a 1px rule above a muted 11px label.
fn series_group_header(label: impl Into<SharedString>, cx: &App) -> Div {
    let label: SharedString = label.into();
    div()
        .flex()
        .flex_col()
        .gap(design_rems(2.))
        .py(design_rems(2.))
        .child(plain_separator())
        .child(
            div()
                .px(design_rems(8.))
                .text_size(design_rems(11.))
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
}

/// The series dropdown's two-section delegate (`ui/src/settings.rs:1320-1346`):
/// section 0 carries the standalone "No series" row, section 1 the
/// known names under Iced's "Series" separator/label. The kit measures
/// one section-header height from section 0, so section 0's header is
/// an invisible twin of the visible "Series" header: the measurement
/// matches, but "No series" stays unlabeled. Sections stay stable
/// while a search filters rows, so the label never moves to section 0.
#[derive(Debug, Clone)]
pub(crate) struct SeriesGroups {
    standalone: SeriesOption,
    named: Vec<SeriesOption>,
    standalone_visible: bool,
    named_visible: Vec<SeriesOption>,
}

impl SeriesGroups {
    fn new(available: &[String], current: Option<&str>) -> Self {
        let (standalone, named) = series_parts(available, current);
        Self {
            standalone,
            named_visible: named.clone(),
            named,
            standalone_visible: true,
        }
    }

    fn has_named(&self) -> bool {
        !self.named.is_empty()
    }
}

impl SearchableListDelegate for SeriesGroups {
    type Item = SeriesOption;

    fn sections_count(&self, _: &App) -> usize {
        if self.has_named() {
            2
        } else {
            1
        }
    }

    fn items_count(&self, section: usize) -> usize {
        match section {
            0 if self.standalone_visible => 1,
            1 => self.named_visible.len(),
            _ => 0,
        }
    }

    fn item(&self, ix: IndexPath) -> Option<&Self::Item> {
        match ix.section {
            0 if ix.row == 0 && self.standalone_visible => Some(&self.standalone),
            1 => self.named_visible.get(ix.row),
            _ => None,
        }
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Self::Item: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        if self.standalone_visible && self.standalone.value() == value {
            return Some(IndexPath::new(0));
        }
        self.named_visible
            .iter()
            .position(|item| item.value() == value)
            .map(|row| IndexPath::default().section(1).row(row))
    }

    fn perform_search(
        &mut self,
        query: &str,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<()> {
        let query = query.trim();
        self.standalone_visible = query.is_empty() || self.standalone.matches(query);
        self.named_visible = self
            .named
            .iter()
            .filter(|item| item.matches(query))
            .cloned()
            .collect();
        Task::ready(())
    }

    fn render_section_header(
        &self,
        section: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        // One section means standalone only: no divider/label.
        if !self.has_named() {
            return None;
        }
        if section == 0 {
            // No named rows means no divider/label below; the
            // standalone section then needs no header space at all.
            if self.named_visible.is_empty() {
                return None;
            }
            Some(
                series_group_header(STANDALONE_HEADER_LABEL, cx)
                    .opacity(0.)
                    .into_any_element(),
            )
        } else {
            Some(
                series_group_header(SERIES_GROUP_LABEL, cx)
                    .debug_selector(|| {
                        PROJECT_TAB_SERIES_GROUP_SELECTOR.to_string()
                    })
                    .into_any_element(),
            )
        }
    }
}

/// Retained state type of the series dropdown.
pub(crate) type SeriesComboboxState = ComboboxState<SeriesGroups>;

/// Writer behind a series commit: retags the settings series index
/// (legacy `assign_project_series`) in production; tests inject a
/// normalize-only seam so they never write the real index (the Home
/// Series cell's seam, HM-01).
type SeriesAssigner = Rc<dyn Fn(&str, Option<String>) -> Option<String>>;

fn settings_series_assigner() -> SeriesAssigner {
    Rc::new(|path, series| easyscanlate_settings::series::assign_series(path, series))
}

/// Every profile as a dropdown option, in project order.
fn profile_options(profiles: &Profiles) -> Vec<ProfileOption> {
    profiles
        .iter()
        .map(|profile| ProfileOption {
            id: profile.id,
            name: SharedString::from(profile.name.clone()),
        })
        .collect()
}

/// Retained Project settings tab entity. Created once by
/// SettingsView; the shell supplies the active project model
/// through `set_project` before each opening.
pub(crate) struct ProjectTab {
    /// The active project, or `None` on Home (no project).
    /// Weak so a closed document tab's model is not kept alive
    /// by this app-lifetime dialog entity.
    model: Option<WeakEntity<ProjectModel>>,
    series_combobox: Entity<SeriesComboboxState>,
    profile_select: Entity<SelectState<Vec<ProfileOption>>>,
    /// Retained inline new-series name field.
    create_input: Entity<InputState>,
    /// Series index writer behind a commit (settings service in
    /// production; a normalize-only seam in tests).
    series_assigner: SeriesAssigner,
    /// Known series names from the settings index, refreshed
    /// when the tab is pointed at a project and after a create.
    available_series: Vec<String>,
    /// Snapshot keys for the drift guards (write only when the
    /// underlying list or committed value actually differs).
    synced_series: Vec<SeriesOption>,
    synced_profiles: Vec<ProfileOption>,
    creating: bool,
    create_error: Option<SharedString>,
    /// Per-project subscription (the model observer); replaced
    /// when `set_project` swaps the model.
    model_subscriptions: Vec<Subscription>,
    /// Control subscriptions (series Change, profile Confirm,
    /// inline input events); retained for the entity's lifetime.
    _select_subscriptions: Vec<Subscription>,
    _input_subscription: Subscription,
}

impl ProjectTab {
    /// Create the tab once. The series dropdown starts standalone
    /// ("No series"), the profile Select empty; a project arrives
    /// through `set_project`.
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let series_combobox: Entity<SeriesComboboxState> = cx.new(|cx| {
            ComboboxState::new(
                SeriesGroups::new(&[], None),
                vec![IndexPath::new(0)],
                window,
                cx,
            )
            .searchable(true)
        });
        let profile_select: Entity<SelectState<Vec<ProfileOption>>> = cx.new(|cx| {
            SelectState::new(Vec::<ProfileOption>::new(), None, window, cx)
        });
        let create_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("New series name...")
        });
        let input_subscription = cx.subscribe_in(
            &create_input,
            window,
            |this, _state, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm_create(window, cx),
                InputEvent::Change => this.clear_create_error(cx),
                _ => {}
            },
        );
        let mut select_subscriptions = Vec::new();
        select_subscriptions.push(cx.subscribe_in(
            &series_combobox,
            window,
            |_this, _state, event, window, cx| {
                // Change fires only when the pick actually moved;
                // Confirm also fires on every menu dismissal. The
                // combobox is mid-update when Change fires, so the
                // commit (which re-syncs the same entity) is
                // deferred past that update.
                if let ComboboxEvent::Change(values) = event {
                    let series = values.first().cloned().flatten();
                    cx.defer_in(window, move |this, window, cx| {
                        let _ = this.select_series(series, window, cx);
                    });
                }
            },
        ));
        select_subscriptions.push(cx.subscribe_in(
            &profile_select,
            window,
            |this, _state, event, window, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.select_profile(*id, window, cx);
                }
            },
        ));
        Self {
            model: None,
            series_combobox,
            profile_select,
            create_input,
            series_assigner: settings_series_assigner(),
            available_series: Vec::new(),
            synced_series: Vec::new(),
            synced_profiles: Vec::new(),
            creating: false,
            create_error: None,
            model_subscriptions: Vec::new(),
            _select_subscriptions: select_subscriptions,
            _input_subscription: input_subscription,
        }
    }

    /// Point the tab at the active project (`None` on Home),
    /// refreshing the known series list and the retained
    /// controls. Called by SettingsView before the dialog
    /// opens; subscriptions from the previous project are
    /// dropped here.
    pub(crate) fn set_project(
        &mut self,
        model: Option<Entity<ProjectModel>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model = model.map(|model| model.downgrade());
        self.creating = false;
        self.create_error = None;
        self.model_subscriptions.clear();
        self.available_series = known_series_names();
        if let Some(model) = self.upgrade_model() {
            let subscription = cx.observe_in(&model, window, |this, _model, window, cx| {
                this.sync_from_model(window, cx);
                cx.notify();
            });
            self.model_subscriptions.push(subscription);
        }
        self.rebuild_series_items(window, cx);
        self.sync_from_model(window, cx);
        cx.notify();
    }

    fn upgrade_model(&self) -> Option<Entity<ProjectModel>> {
        self.model.as_ref().and_then(WeakEntity::upgrade)
    }

    /// Retained series dropdown handle.
    #[cfg(test)]
    pub(crate) fn series_combobox(&self) -> &Entity<SeriesComboboxState> {
        &self.series_combobox
    }

    /// Retained target-profile select handle.
    #[cfg(test)]
    pub(crate) fn profile_select(&self) -> &Entity<SelectState<Vec<ProfileOption>>> {
        &self.profile_select
    }

    /// Apply one snapshot edit through the #121 contract: the
    /// model stays the single writer and flips dirty only on a
    /// real change.
    fn apply_settings(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ProjectSettings),
    ) -> bool {
        let Some(model) = self.upgrade_model() else {
            return false;
        };
        let changed = model.update(cx, |model, cx| {
            let mut settings = ProjectSettings::from_model(model);
            change(&mut settings);
            settings.apply_to_model(model, cx)
        });
        if changed {
            cx.notify();
        }
        changed
    }

    /// Series pick commit: normalize through the settings
    /// service, apply, retag the series index, close the inline
    /// creator, and keep the dropdown selection aligned with the
    /// model.
    pub(crate) fn select_series(
        &mut self,
        series: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let series = easyscanlate_settings::series::normalize_series(series);
        let stored = series.clone();
        let changed = self.apply_settings(cx, move |settings| settings.series = stored);
        self.retag_series_index(series, cx);
        self.close_creator(window, cx);
        self.rebuild_series_items(window, cx);
        cx.notify();
        changed
    }

    /// Legacy `assign_project_series` (`src/app/settings.rs`): a
    /// committed series retags the settings series index right away,
    /// so Home's sidebar shows the assignment on its next activation
    /// instead of waiting for the project save. Untitled projects have
    /// no index entry yet (legacy guarded on the path).
    fn retag_series_index(&self, series: Option<String>, cx: &App) {
        let Some(model) = self.upgrade_model() else {
            return;
        };
        let path = model
            .read(cx)
            .mmtl_path()
            .map(|path| path.to_string_lossy().into_owned());
        if let Some(path) = path {
            let _ = (self.series_assigner)(&path, series);
        }
    }

    /// Target-profile pick commit. The #121 contract guards
    /// against re-selecting the current id (which would flip
    /// dirty spuriously).
    pub(crate) fn select_profile(
        &mut self,
        id: ProfileId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self.apply_settings(cx, move |settings| settings.target_profile = id);
        self.sync_from_model(window, cx);
        cx.notify();
        changed
    }

    /// Open the inline new-series field with an empty draft
    /// (legacy "+ New series"), then focus it.
    pub(crate) fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.upgrade_model().is_none() || self.creating {
            return;
        }
        self.creating = true;
        self.create_error = None;
        self.create_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
        self.focus_create_input(window, cx);
    }

    /// Confirm the inline new-series name: normalize through
    /// the settings service, then apply it to the model. A
    /// blank or already-known name keeps the field open with an
    /// error and does not touch the project.
    pub(crate) fn confirm_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating {
            return;
        }
        let draft = self.create_input.read(cx).value().to_string();
        let Some(name) = easyscanlate_settings::series::create_series_name(&draft) else {
            self.set_create_error(
                SharedString::from("Enter a new series name."),
                window,
                cx,
            );
            return;
        };
        if self.is_known_series(&name, cx) {
            let message = format!(
                "A series named \u{201c}{name}\u{201d} already exists. Select it \
                 from the list instead."
            );
            self.set_create_error(SharedString::from(message), window, cx);
            return;
        }
        self.creating = false;
        self.create_error = None;
        self.create_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        // Keep the name in this session's dropdown until the
        // index learns it on save (the New Project picker's
        // pending-created rule).
        if !self.available_series.iter().any(|known| known == &name) {
            self.available_series.push(name.clone());
        }
        self.select_series(Some(name), window, cx);
    }

    /// Cancel the inline create flow, keeping the current
    /// selection.
    pub(crate) fn cancel_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating && self.create_error.is_none() {
            return;
        }
        self.close_creator(window, cx);
        cx.notify();
    }

    /// Exact-match membership among tracked and current names
    /// (case significant, per the settings service).
    fn is_known_series(&self, name: &str, cx: &App) -> bool {
        if self.available_series.iter().any(|known| known == name) {
            return true;
        }
        self.upgrade_model().is_some_and(|model| {
            model
                .read(cx)
                .project()
                .series()
                .is_some_and(|current| current == name)
        })
    }

    fn close_creator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = false;
        self.create_error = None;
        self.create_input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn set_create_error(
        &mut self,
        error: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_error = Some(error);
        cx.notify();
        self.focus_create_input(window, cx);
    }

    fn clear_create_error(&mut self, cx: &mut Context<Self>) {
        if self.create_error.is_some() {
            self.create_error = None;
            cx.notify();
        }
    }

    fn focus_create_input(&self, window: &mut Window, cx: &mut App) {
        self.create_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }

    /// Rebuild the series items from the cached known names
    /// plus the model's current series, preserving the
    /// selection by value.
    fn rebuild_series_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.upgrade_model();
        let current = model.as_ref().and_then(|model| {
            model.read(cx).project().series().map(str::to_owned)
        });
        let has_model = model.is_some();
        let options = series_options(&self.available_series, current.as_deref());
        if options != self.synced_series {
            let items =
                SeriesGroups::new(&self.available_series, current.as_deref());
            self.synced_series = options;
            self.series_combobox.update(cx, |state, cx| {
                state.set_items(items, window, cx);
                if has_model {
                    // Re-resolve the value against the new
                    // sections (the old index path may have moved).
                    state.set_selected_values(&[current.clone()], window, cx);
                }
            });
        } else if has_model
            && self.series_combobox.read(cx).selected_value() != Some(current.clone())
        {
            self.series_combobox.update(cx, |state, cx| {
                state.set_selected_values(&[current.clone()], window, cx);
            });
        }
    }

    /// Align the retained controls with the model by value
    /// (profile list, series selection). Programmatic sets emit
    /// no Confirm/commit events, so this cannot loop into a
    /// write.
    fn sync_from_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.upgrade_model() else {
            return;
        };
        self.rebuild_series_items(window, cx);
        let (profiles, selected_id) = {
            let state = model.read(cx);
            (
                profile_options(&state.project().profiles),
                state.project().profiles.selected_id(),
            )
        };
        if profiles != self.synced_profiles {
            self.profile_select.update(cx, |state, cx| {
                state.set_items(profiles.clone(), window, cx);
            });
            self.synced_profiles = profiles;
        }
        if self.profile_select.read(cx).selected_value() != Some(&selected_id) {
            self.profile_select.update(cx, |state, cx| {
                state.set_selected_value(&selected_id, window, cx);
            });
        }
    }
}

impl Render for ProjectTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let danger = cx.theme().danger;
        let mut root = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().child(PROJECT_TAB_TITLE));

        let Some(model) = self.upgrade_model() else {
            return root.child(
                card(
                    "project-series-card",
                    IconName::Folder,
                    "Series",
                    "Group this project with others on the home screen",
                    cx,
                )
                .child(helper_text(
                    PROJECT_TAB_EMPTY_SELECTOR,
                    NO_PROJECT_HELPER,
                    cx,
                )),
            );
        };

        let (title, dirty, saved) = {
            let state = model.read(cx);
            (
                project_title(state.mmtl_path()),
                state.is_dirty(),
                state.mmtl_path().is_some(),
            )
        };
        root = root.child(div().text_size(TEXT_LABEL).text_color(muted).child(title));

        // The footer closure receives only `App`, so it re-enters the
        // tab through a weak handle (the HM-01 / NP-06 pattern).
        // Closing the menu first lets its deferred focus restore run
        // before the creator focuses its name input.
        let weak = cx.entity().downgrade();
        let footer = move |_window: &mut Window, _cx: &mut App| -> AnyElement {
            let weak = weak.clone();
            Button::new(PROJECT_TAB_SERIES_CREATE_SELECTOR)
                .debug_selector(|| PROJECT_TAB_SERIES_CREATE_SELECTOR.to_string())
                .ghost()
                .label(CREATE_SERIES_LABEL)
                .w_full()
                .justify_start()
                .on_click(move |_event, window, cx| {
                    window.dispatch_action(Box::new(Cancel), cx);
                    _ = weak.update(cx, |_this, cx| {
                        cx.defer_in(window, |this, window, cx| {
                            this.start_create(window, cx);
                        });
                    });
                })
                .into_any_element()
        };
        let mut series_card = card(
            "project-series-card",
            IconName::Folder,
            "Series",
            "Group this project with others on the home screen",
            cx,
        )
        .child(field_row(
            "project-series",
            "Series",
            div()
                .id("settings-project-series-control")
                .debug_selector(|| PROJECT_TAB_SERIES_SELECTOR.to_string())
                .aria_label("Series")
                .w_full()
                .child(
                    Combobox::new(&self.series_combobox)
                        .placeholder(NO_SERIES_LABEL)
                        .w_full()
                        .footer(footer),
                ),
        ))
        .child(helper_text("project-series-helper", SERIES_HELPER, cx));
        if self.creating {
            let mut create_row = div()
                .debug_selector(|| PROJECT_TAB_SERIES_CREATE_ROW_SELECTOR.to_string())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.create_input)))
                        .child(
                            Button::new("settings-project-new-series-add")
                                .primary()
                                .label("Add")
                                .on_click(cx.listener(|this, _event, window, cx| {
                                    this.confirm_create(window, cx);
                                })),
                        )
                        .child(
                            Button::new("settings-project-new-series-cancel")
                                .label("Cancel")
                                .on_click(cx.listener(|this, _event, window, cx| {
                                    this.cancel_create(window, cx);
                                })),
                        ),
                );
            if let Some(error) = self.create_error.clone() {
                create_row = create_row
                    .child(div().text_size(TEXT_LABEL).text_color(danger).child(error));
            }
            series_card = series_card.child(create_row);
        }
        root = root.child(series_card);

        root = root.child(
            card(
                "project-profile-card",
                IconName::Languages,
                "Target profile",
                "The profile that receives new translations",
                cx,
            )
                .child(
                    div()
                        .debug_selector(|| PROJECT_TAB_PROFILE_SELECTOR.to_string())
                        .child(
                            Select::new(&self.profile_select)
                                .placeholder("Select a profile...")
                                .accessibility_label("Target profile")
                                .w(px(280.)),
                        ),
                )
                .child(div().text_size(TEXT_LABEL).text_color(muted).child(
                    "Saved with your project when you save.",
                )),
        );

        let (label, color) = if dirty {
            (
                "Unsaved changes \u{2014} save the project to keep them.",
                warning,
            )
        } else if !saved {
            ("Not saved to a file yet.", muted)
        } else {
            ("All changes saved.", muted)
        };
        root.child(
            div()
                .debug_selector(|| PROJECT_TAB_DIRTY_SELECTOR.to_string())
                .text_size(TEXT_LABEL)
                .text_color(color)
                .child(label),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::Project;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
        px,
    };

    use crate::features::project::io::{
        InpaintSavePayload, load_project_from_disk, save_project_to_disk,
    };
    use crate::features::project::model::ProjectModel;

    use super::{
        ControlKind, DESCRIPTORS, FieldValidation, PROJECT_TAB_EMPTY_SELECTOR,
        PROJECT_TAB_SERIES_CREATE_ROW_SELECTOR, PROJECT_TAB_SERIES_CREATE_SELECTOR,
        PROJECT_TAB_SERIES_GROUP_SELECTOR, PROJECT_TAB_SERIES_SELECTOR, ProjectTab,
        SeriesAssigner, profile_options, series_options, series_parts,
    };
    use crate::features::settings_ui::navigation::SettingsTab;

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn descriptors_carry_the_legacy_project_search_terms() {
        // #356: the Project tab contributes its series card to
        // global search under the same terms Iced's
        // 'project_cards' gate uses.
        assert_eq!(DESCRIPTORS.len(), 1);
        assert_eq!(DESCRIPTORS[0].id, "project_series");
        assert_eq!(DESCRIPTORS[0].label, "Series");
        assert_eq!(DESCRIPTORS[0].tab, SettingsTab::Project);
        assert_eq!(
            DESCRIPTORS[0].keywords.to_vec(),
            ["project", "series", "group", "sidebar"]
        );
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::Select);
        assert_eq!(DESCRIPTORS[0].validation, FieldValidation::None);
        for term in ["project", "series", "group", "sidebar"] {
            assert!(
                DESCRIPTORS[0].matches_query(term),
                "{term} must find the project series card"
            );
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-project-tab-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Normalize-only series index seam: tests never write the real
    /// settings index (the Home Series cell's pattern, HM-01).
    fn no_write_assigner() -> SeriesAssigner {
        Rc::new(|_path: &str, series: Option<String>| {
            easyscanlate_settings::series::normalize_series(series)
        })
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

    /// One tab pointed at a saved project (optionally already in a
    /// series), with the no-write index seam.
    fn setup_tab<'a>(
        cx: &'a mut TestAppContext,
        series: Option<&str>,
    ) -> (
        Entity<ProjectTab>,
        Entity<ProjectModel>,
        &'a mut VisualTestContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let mut project = Project::new();
        project.set_series(series.map(str::to_owned));
        let model = cx.new(move |_| {
            ProjectModel::with_mmtl_path(project, PathBuf::from("chapter.mmtl"))
        });
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            let mut tab = ProjectTab::new(window, cx);
            tab.series_assigner = no_write_assigner();
            tab.set_project(Some(model.clone()), window, cx);
            // Keep the fixture independent of the machine's series
            // index: only the model's current series is offered.
            tab.available_series.clear();
            tab.rebuild_series_items(window, cx);
            tab
        });
        (tab, model, vcx)
    }

    #[test]
    fn series_options_offer_standalone_known_and_current_names() {
        let options = series_options(
            &["Solo Leveling".to_string(), "Bar".to_string()],
            Some("Solo Leveling"),
        );
        assert_eq!(options.len(), 3, "standalone + two known names");
        assert_eq!(options[0].name, None);
        assert_eq!(options[1].name.as_deref(), Some("Solo Leveling"));
        assert_eq!(options[2].name.as_deref(), Some("Bar"));

        let with_current = series_options(
            &["Bar".to_string()],
            Some("Solo Leveling"),
        );
        assert_eq!(
            with_current.last().and_then(|option| option.name.as_deref()),
            Some("Solo Leveling"),
            "an untracked current series stays selectable"
        );

        let blank = series_options(&[], Some("   "));
        assert_eq!(blank.len(), 1, "blank current means standalone only");
    }

    /// ST-20: the dropped Iced grouping is back -- the standalone
    /// "No series" row is its own section, and the known names form
    /// the "Series" section (the header the interaction test pins).
    #[test]
    fn series_parts_keep_standalone_and_named_sections_separate() {
        let (standalone, named) = series_parts(
            &["Solo Leveling".to_string(), "Bar".to_string()],
            None,
        );
        assert_eq!(standalone.name, None);
        let names: Vec<&str> = named
            .iter()
            .filter_map(|option| option.name.as_deref())
            .collect();
        assert_eq!(names, vec!["Solo Leveling", "Bar"]);

        let (standalone, named) = series_parts(&[], None);
        assert_eq!(standalone.name, None);
        assert!(
            named.is_empty(),
            "no Series section when the index has no names"
        );

        let (standalone, named) = series_parts(&[], Some("Solo Leveling"));
        assert_eq!(standalone.name, None);
        assert_eq!(
            named[0].name.as_deref(),
            Some("Solo Leveling"),
            "an untracked current series joins the Series section"
        );
    }

    #[test]
    fn profile_options_keep_project_order_and_ids() {
        let mut profiles = easyscanlate_model::Profiles::default();
        let en_id = profiles.add("EN");
        let jp_id = profiles.add("JP");
        let options = profile_options(&profiles);
        let names: Vec<&str> = options.iter().map(|option| option.name.as_str()).collect();
        assert_eq!(names, vec!["Default", "EN", "JP"]);
        assert_eq!(options[1].id, en_id);
        assert_eq!(options[2].id, jp_id);
    }

    /// Acceptance (CI): a series and target-profile change through
    /// the tab handlers marks the model dirty, and both values
    /// survive save -> load through the real `.mmtl` disk layer.
    #[gpui_kit::test]
    fn series_and_profile_changes_dirty_and_persist_across_save_reload(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let model = cx.new(|_| {
            ProjectModel::with_mmtl_path(Project::new(), PathBuf::from("chapter.mmtl"))
        });
        // A second profile to target; the setup ends clean, like
        // a loaded file.
        let target = model.update(cx, |model, cx| {
            let en_id = model.create_profile("EN", cx);
            model.mark_saved(PathBuf::from("chapter.mmtl"), cx);
            en_id
        });
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            let mut tab = ProjectTab::new(window, cx);
            tab.series_assigner = no_write_assigner();
            tab.set_project(Some(model.clone()), window, cx);
            tab
        });
        vcx.run_until_parked();
        assert!(
            !model.read_with(vcx, |model, _cx| model.is_dirty()),
            "setup ends clean"
        );
        let initial = tab.read_with(vcx, |tab, cx| {
            (
                tab.series_combobox()
                    .read(cx)
                    .selected_value()
                    .flatten(),
                tab.profile_select()
                    .read(cx)
                    .selected_value()
                    .copied(),
            )
        });
        assert_eq!(initial.0, None, "starts standalone");
        assert_eq!(initial.1, Some(easyscanlate_model::ProfileId(0)));

        // Change series through the tab handler.
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.select_series(Some("  Solo Leveling ".to_string()), window, cx)
            })
        });
        // Change target profile through the tab handler.
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_profile(target, window, cx))
        });
        vcx.run_until_parked();

        model.read_with(vcx, |model, _cx| {
            assert!(model.is_dirty(), "settings changes mark dirty");
            assert_eq!(model.project().series(), Some("Solo Leveling"));
            assert_eq!(model.project().profiles.selected_id(), target);
            assert_eq!(
                model.status().as_str(),
                easyscanlate_settings::series::assignment_label(Some("Solo Leveling")),
                "series change keeps the legacy status wording"
            );
        });
        let shown = tab.read_with(vcx, |tab, cx| {
            (
                tab.series_combobox()
                    .read(cx)
                    .selected_value()
                    .flatten(),
                tab.profile_select()
                    .read(cx)
                    .selected_value()
                    .copied(),
            )
        });
        assert_eq!(shown.0.as_deref(), Some("Solo Leveling"));
        assert_eq!(shown.1, Some(target));

        // Save through the real disk layer and reload: both
        // values persist.
        let dir = temp_dir("roundtrip");
        let dest = dir.join("chapter.mmtl");
        let project = model.read_with(vcx, |model, _cx| model.project().clone());
        save_project_to_disk(&project, &InpaintSavePayload::default(), &dest)
            .expect("save");
        let loaded = load_project_from_disk(&dest).expect("load");
        assert_eq!(loaded.project.series(), Some("Solo Leveling"));
        assert_eq!(loaded.project.profiles.selected_id(), target);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ST-20: "No series" and the "+ New series" footer live inside
    /// the dropdown, not beside the trigger, and the trigger fills
    /// the legacy form row's control slot (no inline button eats its
    /// width).
    #[gpui_kit::test]
    fn series_create_lives_in_the_dropdown_footer_and_the_trigger_fills_the_row(
        cx: &mut TestAppContext,
    ) {
        let (tab, _model, cx) = setup_tab(cx, Some("Solo Leveling"));
        cx.update(|window, _cx| window.set_rem_size(px(12.)));
        render(cx);

        // The trigger spans the field row's control slot (the legacy
        // 160px label spine + 8px gap are covered by form.rs).
        let slot = cx
            .debug_bounds("project-series-control")
            .expect("the field row control slot draws");
        let trigger = cx
            .debug_bounds(PROJECT_TAB_SERIES_SELECTOR)
            .expect("the series trigger draws");
        assert!(
            (f32::from(trigger.size.width) - f32::from(slot.size.width)).abs() <= 1.0,
            "the trigger fills the control slot: {:?} vs {:?}",
            trigger.size,
            slot.size
        );

        // The create action is not a standalone control.
        assert!(
            cx.debug_bounds(PROJECT_TAB_SERIES_CREATE_SELECTOR).is_none(),
            "the footer action is not drawn outside the dropdown"
        );
        click(cx, PROJECT_TAB_SERIES_SELECTOR);
        render(cx);
        assert!(
            cx.debug_bounds(PROJECT_TAB_SERIES_CREATE_SELECTOR).is_some(),
            "the dropdown footer carries + New series"
        );
        let header = cx
            .debug_bounds(PROJECT_TAB_SERIES_GROUP_SELECTOR)
            .expect("the Series group header draws");
        let option = cx
            .debug_bounds("settings-project-series-option:Solo Leveling")
            .expect("the known series row draws");
        assert!(
            header.bottom() <= option.top(),
            "the Series divider/label sits above its options: {header:?} vs {option:?}"
        );

        // The footer closes the menu and opens the inline creator.
        click(cx, PROJECT_TAB_SERIES_CREATE_SELECTOR);
        render(cx);
        assert!(
            tab.read_with(cx, |tab, _cx| tab.creating),
            "the footer starts the inline creator"
        );
        assert!(
            cx.debug_bounds(PROJECT_TAB_SERIES_CREATE_ROW_SELECTOR).is_some(),
            "the inline name row is painted"
        );
        assert!(
            cx.debug_bounds(PROJECT_TAB_SERIES_CREATE_SELECTOR).is_none(),
            "the menu closes when the creator opens"
        );
    }

    /// ST-20: a series commit retags the settings series index right
    /// away (legacy `assign_project_series`), so Home's sidebar sees
    /// the assignment without waiting for the project save. Untitled
    /// projects have no index row yet.
    #[gpui_kit::test]
    fn series_commit_retags_the_home_series_index(cx: &mut TestAppContext) {
        let (tab, _model, cx) = setup_tab(cx, None);
        let writes = Rc::new(RefCell::new(Vec::new()));
        let sink = writes.clone();
        tab.update(cx, move |tab, _cx| {
            tab.series_assigner = Rc::new(move |path: &str, series: Option<String>| {
                sink.borrow_mut()
                    .push((path.to_owned(), series.clone()));
                easyscanlate_settings::series::normalize_series(series)
            });
        });

        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.select_series(Some("  Solo Leveling ".to_string()), window, cx)
            })
        });
        assert_eq!(
            writes.borrow().clone(),
            vec![(
                "chapter.mmtl".to_string(),
                Some("Solo Leveling".to_string())
            )],
            "the commit retags the saved project's index row"
        );

        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_series(None, window, cx))
        });
        assert_eq!(
            writes.borrow().last().cloned(),
            Some(("chapter.mmtl".to_string(), None)),
            "standalone clears the index row too"
        );

        // Untitled projects have no path, so no index write.
        let untitled = cx.new(|_| ProjectModel::new(Project::new()));
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_project(Some(untitled.clone()), window, cx)
            });
        });
        let before = writes.borrow().len();
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.select_series(Some("Unsaved".to_string()), window, cx)
            })
        });
        assert_eq!(
            writes.borrow().len(),
            before,
            "an untitled project has no index row to retag"
        );
    }

    /// With no active project the tab draws the empty state
    /// (no disabled controls), and pointing it at a model swaps
    /// in the series and profile controls.
    #[gpui_kit::test]
    fn empty_state_and_control_swap(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        // Create the model before add_window_view: the returned
        // VisualTestContext keeps its mutable borrow of the test
        // context for its own lifetime.
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (tab, vcx) = cx.add_window_view(|window, cx| ProjectTab::new(window, cx));
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(PROJECT_TAB_EMPTY_SELECTOR).is_some(),
            "no model draws the empty state"
        );
        assert!(
            vcx.debug_bounds(super::PROJECT_TAB_SERIES_SELECTOR).is_none(),
            "no model draws no series control"
        );

        vcx.update(|window, cx| {
            // Keep the test's strong handle: the tab stores a weak
            // model reference so app-lifetime owners do not pin a
            // closed document tab's model.
            tab.update(cx, |tab, cx| tab.set_project(Some(model.clone()), window, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(super::PROJECT_TAB_SERIES_SELECTOR).is_some(),
            "a model draws the series control"
        );
        assert!(
            vcx.debug_bounds(super::PROJECT_TAB_PROFILE_SELECTOR).is_some(),
            "a model draws the target-profile control"
        );
        assert!(
            vcx.debug_bounds(PROJECT_TAB_EMPTY_SELECTOR).is_none(),
            "the empty state is gone once a project is set"
        );
    }
}
