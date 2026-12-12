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
//! dialog), the retained Select/Input states, and the model
//! subscriptions. Every commit snapshots the model through
//! `ProjectSettings::from_model`, changes exactly one field,
//! and applies through `ProjectSettings::apply_to_model`, so
//! the model's own dirty + notify path remains the single
//! writer (series via the wrapper's dirty+notify path,
//! profile via the `ProfileSelected` event path).
//!
//! Series control: the dropdown offers "No series" (standalone)
//! plus every known series from the settings series index, plus
//! the model's current series when it is not tracked yet. A
//! "+ New series" inline field mirrors the New Project picker
//! (#108): blank and duplicate names surface an error and keep
//! the field open, and a new name is applied to the model
//! immediately (it enters the index when the project is saved,
//! through the existing io `record_opened` path). Target
//! profile: a Select over the project's profiles by stable
//! `ProfileId`.
//!
//! With no active project (the title-bar Settings button on
//! Home) the tab renders the legacy empty state instead of
//! disabled controls. Programmatic Select/Input writes emit no
//! Confirm/commit events, so syncing from the model cannot loop
//! back into a write.

use easyscanlate_model::{ProfileId, Profiles};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::*;

use crate::features::project::model::ProjectModel;
use crate::features::project::project_settings::{ProjectSettings, project_title};

use super::super::navigation::SettingsTab;
use super::super::registry::{ControlKind, FieldDescriptor, FieldValidation};

/// Tab heading (navigation label, legacy wording).
pub(crate) const PROJECT_TAB_TITLE: &str = "Project";
/// Debug selector of the series Select wrapper.
pub(crate) const PROJECT_TAB_SERIES_SELECTOR: &str = "settings-project-series";
/// Debug selector of the target-profile Select wrapper.
pub(crate) const PROJECT_TAB_PROFILE_SELECTOR: &str = "settings-project-profile";
/// Debug selector of the no-project empty state.
pub(crate) const PROJECT_TAB_EMPTY_SELECTOR: &str = "settings-project-empty";
/// Debug selector of the save-state line.
pub(crate) const PROJECT_TAB_DIRTY_SELECTOR: &str = "settings-project-dirty";
/// Label of the standalone dropdown option (legacy wording).
const NO_SERIES_LABEL: &str = "No series";

/// Field descriptors owned by this tab (ST-02): the legacy
/// `project_cards` search vocabulary, so "project", "series",
/// "group" and "sidebar" find the Project tab like they did
/// in Iced. Metadata only (#302): the tab renders from the
/// project model, never from these entries.
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "project_series",
        label: "Series",
        tab: SettingsTab::Project,
        keywords: &[
            "project",
            "series",
            "group",
            "grouping",
            "sidebar",
            "home",
            "assign",
            "assignment",
            "standalone",
            "new series",
        ],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "project_target_profile",
        label: "Target profile",
        tab: SettingsTab::Project,
        keywords: &[
            "project",
            "target",
            "profile",
            "translation",
            "selected",
            "default",
            "current",
        ],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
    },
];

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
    series_select: Entity<SelectState<SearchableVec<SeriesOption>>>,
    profile_select: Entity<SelectState<Vec<ProfileOption>>>,
    /// Retained inline new-series name field.
    create_input: Entity<InputState>,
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
    /// Control subscriptions (series/profile Confirm, inline
    /// input events); retained for the entity's lifetime.
    _select_subscriptions: Vec<Subscription>,
    _input_subscription: Subscription,
}

impl ProjectTab {
    /// Create the tab once. Selects start empty; a project
    /// arrives through `set_project`.
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let series_select: Entity<SelectState<SearchableVec<SeriesOption>>> = cx.new(|cx| {
            SelectState::new(
                SearchableVec::<SeriesOption>::new(Vec::new()),
                None,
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
            &series_select,
            window,
            |this, _state, event, window, cx| {
                if let SelectEvent::Confirm(Some(series)) = event {
                    let series = series.clone();
                    this.select_series(series, window, cx);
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
            series_select,
            profile_select,
            create_input,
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

    /// Retained series select handle.
    #[cfg(test)]
    pub(crate) fn series_select(
        &self,
    ) -> &Entity<SelectState<SearchableVec<SeriesOption>>> {
        &self.series_select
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
    /// service, apply, close the inline creator, and keep the
    /// dropdown selection aligned with the model.
    pub(crate) fn select_series(
        &mut self,
        series: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let series = easyscanlate_settings::series::normalize_series(series);
        let stored = series.clone();
        let changed = self.apply_settings(cx, move |settings| settings.series = stored);
        self.close_creator(window, cx);
        self.rebuild_series_items(window, cx);
        cx.notify();
        changed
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
        let options = series_options(&self.available_series, current.as_deref());
        if options != self.synced_series {
            let items = SearchableVec::new(options.clone());
            self.series_select.update(cx, |state, cx| {
                state.set_items(items, window, cx);
            });
            self.synced_series = options;
        }
        if model.is_some()
            && self.series_select.read(cx).selected_value() != Some(&current)
        {
            self.series_select.update(cx, |state, cx| {
                state.set_selected_value(&current, window, cx);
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
                div()
                    .debug_selector(|| PROJECT_TAB_EMPTY_SELECTOR.to_string())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_base().child("No project open"))
                    .child(div().text_sm().text_color(muted).child(
                        "Open or create a project first, then you can assign it \
                         to a series and choose its target profile.",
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
        root = root.child(div().text_sm().text_color(muted).child(title));

        let mut series_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_base().child("Series"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| PROJECT_TAB_SERIES_SELECTOR.to_string())
                            .child(
                                Select::new(&self.series_select)
                                    .placeholder(NO_SERIES_LABEL)
                                    .accessibility_label("Series")
                                    .w_full(),
                            ),
                    )
                    .child(
                        Button::new("settings-project-new-series")
                            .ghost()
                            .label("+ New series")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.start_create(window, cx);
                            })),
                    ),
            )
            .child(div().text_sm().text_color(muted).child(
                "Group this project with others on the home screen. Saved \
                 with your project when you save.",
            ));
        if self.creating {
            let mut create_row = div()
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
                    .child(div().text_sm().text_color(danger).child(error));
            }
            series_card = series_card.child(create_row);
        }
        root = root.child(series_card);

        root = root.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_base().child("Target profile"))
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
                .child(div().text_sm().text_color(muted).child(
                    "The profile that receives new translations. Saved with \
                     your project when you save.",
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
                .text_sm()
                .text_color(color)
                .child(label),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::Project;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};

    use crate::features::project::io::{
        InpaintSavePayload, load_project_from_disk, save_project_to_disk,
    };
    use crate::features::project::model::ProjectModel;

    use super::{
        DESCRIPTORS, PROJECT_TAB_EMPTY_SELECTOR, ProjectTab, profile_options, series_options,
    };
    use crate::features::settings_ui::navigation::SettingsTab;

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-project-tab-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// ST-02 (#356): the Project tab contributes descriptors
    /// so the legacy `project_cards` vocabulary (project,
    /// series, group, sidebar) finds it in global search.
    #[test]
    fn descriptors_cover_the_legacy_project_card_vocabulary() {
        let ids: Vec<&str> = DESCRIPTORS.iter().map(|field| field.id).collect();
        assert_eq!(ids, ["project_series", "project_target_profile"]);
        for field in DESCRIPTORS {
            assert_eq!(field.tab, SettingsTab::Project);
        }
        for term in ["project", "series", "group", "sidebar"] {
            assert!(
                DESCRIPTORS.iter().any(|field| field.matches_query(term)),
                "{term} must find the Project tab"
            );
        }
        assert!(DESCRIPTORS[0].matches_query("new series"));
        assert!(DESCRIPTORS[1].matches_query("target profile"));
        assert!(!DESCRIPTORS[0].matches_query("inpaint radius"));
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
                tab.series_select()
                    .read(cx)
                    .selected_value()
                    .cloned()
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
                tab.series_select()
                    .read(cx)
                    .selected_value()
                    .cloned()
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
