//! Picker items and option building for the results panel
//! controls (issue #126, plan section 8.1: profile/model
//! pickers as `Select`/`Combobox` with stable model IDs).
//!
//! This module owns the dropdown item types and the pure
//! builders that turn project profiles and translation
//! session model groups into them, mirroring the legacy
//! results header/bar option construction
//! (`ui/src/panel/results.rs`): the Edit-mode profile list,
//! the base list (all profiles), the target list (all
//! profiles except the base, plus the virtual
//! `"{Lang}(auto)"` placeholder while no real profile carries
//! that name), and the merged provider/model groups of the
//! translate bar. Retained picker state (`SelectState` /
//! `ComboboxState` entities) is built and held by the panel
//! entity in `mod.rs`; the builders here are pure so the
//! option rules are testable without a window.
//!
//! Identity is by stable value, never by position: profile
//! options carry their `ProfileId`, target options their
//! `TargetProfileSelection`, and model options the
//! `(provider id, model id)` pair the session selects by.
//! Display text is `SharedString` retained in the item
//! (coding guides: own persistent UI text with SharedString);
//! picker selection therefore survives list rebuilds by
//! value through the kit's `set_items`/`set_selected_*` APIs.

use easyscanlate_model::{ProfileId, Profiles};
use easyscanlate_translation_session::ModelGroup;
use gpui_kit::component::IndexPath;
use gpui_kit::component::combobox::ComboboxState;
use gpui_kit::component::searchable_list::{
    SearchableGroup, SearchableListItem, SearchableVec,
};
use gpui_kit::component::select::SelectState;
use gpui_kit::SharedString;

use super::modes::TargetProfileSelection;

/// Target languages offered in the translate bar. Mirrors
/// `easyscanlate_translation::LANGUAGES` (the pure service's
/// list, `translation/src/lib.rs`): the app crate reaches the
/// translation catalog only through the translation-session
/// entity, which does not re-export the list, so the picker
/// carries the same values until a shared seam exists. The
/// first entry is the default `translate_lang` (legacy tab
/// default).
pub(crate) const LANGUAGES: [&str; 13] = [
    "English",
    "Korean",
    "Japanese",
    "Chinese (Simplified)",
    "Chinese (Traditional)",
    "Spanish",
    "French",
    "German",
    "Italian",
    "Portuguese",
    "Russian",
    "Thai",
    "Vietnamese",
];

/// One profile dropdown option: the profile's stable id plus
/// its display name (legacy `ProfileOption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileOption {
    pub(crate) id: ProfileId,
    pub(crate) name: SharedString,
}

impl SearchableListItem for ProfileOption {
    type Value = ProfileId;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

/// One target-profile dropdown option: the selection it
/// commits (an existing profile or the virtual placeholder)
/// plus its label (legacy `TargetPickOption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetOption {
    pub(crate) selection: TargetProfileSelection,
    pub(crate) label: SharedString,
}

impl SearchableListItem for TargetOption {
    type Value = TargetProfileSelection;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.selection
    }
}

/// The stable identity a model option commits: the provider
/// id plus the model wire id. This is the pair the shared
/// `Entity<TranslationSession>::select_model` takes, so a
/// merged-picker choice lands on the session unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelValue {
    pub(crate) provider_id: String,
    pub(crate) model_id: String,
}

impl ModelValue {
    pub(crate) fn new(provider_id: impl Into<String>, model_id: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
        }
    }
}

/// One entry of the merged model dropdown of the translate
/// bar: provider ids/names plus the model wire id and its
/// display name (legacy `ModelOption`). The closed picker
/// reads `{provider}:{display name}`; selection still
/// commits the stable `(provider id, model id)` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelOption {
    pub(crate) value: ModelValue,
    pub(crate) provider_name: SharedString,
    pub(crate) model_name: SharedString,
}

impl ModelOption {
    pub(crate) fn new(
        provider_id: String,
        provider_name: SharedString,
        model_id: String,
        model_name: SharedString,
    ) -> Self {
        Self {
            value: ModelValue::new(provider_id, model_id),
            provider_name,
            model_name,
        }
    }
}

impl SearchableListItem for ModelOption {
    type Value = ModelValue;

    fn title(&self) -> SharedString {
        SharedString::from(format!("{}:{}", self.provider_name, self.model_name))
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let query = query.to_lowercase();
        self.provider_name.to_lowercase().contains(&query)
            || self.model_name.to_lowercase().contains(&query)
            || self.value.provider_id.to_lowercase().contains(&query)
            || self.value.model_id.to_lowercase().contains(&query)
    }
}

/// Retained `Select` state over profile options (the Edit
/// header picker and the translate-mode base picker share
/// the item type and differ only in which id they commit).
pub(crate) type ProfileSelectState = SelectState<SearchableVec<ProfileOption>>;
/// Retained `Select` state over target options.
pub(crate) type TargetSelectState = SelectState<SearchableVec<TargetOption>>;
/// Retained `Select` state over target languages.
pub(crate) type LangSelectState = SelectState<SearchableVec<SharedString>>;
/// Retained grouped `Combobox` state over the merged
/// provider/model groups.
pub(crate) type ModelComboboxState =
    ComboboxState<SearchableVec<SearchableGroup<ModelOption>>>;

/// Every profile as a dropdown option, in project order.
pub(crate) fn profile_options(profiles: &Profiles) -> Vec<ProfileOption> {
    profiles
        .iter()
        .map(|profile| ProfileOption {
            id: profile.id,
            name: SharedString::from(profile.name.clone()),
        })
        .collect()
}


/// Target options (legacy `translate_profile_pickers`): every
/// profile except the base, plus the virtual
/// `"{Lang}(auto)"` placeholder while no real profile carries
/// that name and the name is not the base profile's name.
/// When a real placeholder-named profile exists it is already
/// in the list as an `Existing` option and no virtual entry
/// is added.
pub(crate) fn target_options(
    profiles: &Profiles,
    base: Option<ProfileId>,
    placeholder: &str,
) -> Vec<TargetOption> {
    let mut options: Vec<TargetOption> = profiles
        .iter()
        .filter(|profile| Some(profile.id) != base)
        .map(|profile| TargetOption {
            selection: TargetProfileSelection::Existing(profile.id),
            label: SharedString::from(profile.name.clone()),
        })
        .collect();
    let placeholder_exists = profiles.iter().any(|p| p.name == placeholder);
    if !placeholder_exists {
        let base_name = base.and_then(|bid| {
            profiles
                .iter()
                .find(|p| p.id == bid)
                .map(|p| p.name.clone())
        });
        if base_name.as_deref() != Some(placeholder) {
            options.push(TargetOption {
                selection: TargetProfileSelection::AutoPlaceholder(placeholder.to_string()),
                label: SharedString::from(placeholder.to_string()),
            });
        }
    }
    options
}

/// The session's model groups as combobox sections: one
/// group per provider with its models as options, empty
/// groups skipped (a provider with no visible models offers
/// nothing to pick). Group order and option order follow the
/// session catalog exactly.
pub(crate) fn model_option_groups(
    groups: &[ModelGroup],
) -> Vec<SearchableGroup<ModelOption>> {
    groups
        .iter()
        .filter(|(_, _, models)| !models.is_empty())
        .map(|(provider_id, provider_name, models)| {
            SearchableGroup::new(SharedString::from(provider_name.clone())).items(
                models.iter().map(|(model_id, model_name)| {
                    ModelOption::new(
                        provider_id.clone(),
                        SharedString::from(provider_name.clone()),
                        model_id.clone(),
                        SharedString::from(model_name.clone()),
                    )
                }),
            )
        })
        .collect()
}

/// The grouped index path of `value` in `groups` (section =
/// group position, row = model position), for seeding or
/// re-syncing the combobox selection by stable value.
pub(crate) fn model_selected_index(
    groups: &[ModelGroup],
    value: &ModelValue,
) -> Option<IndexPath> {
    // Empty groups are skipped by `model_option_groups`, so
    // section positions count only groups that produced a
    // section; mirror that filter here.
    let mut section_ix = 0usize;
    for (provider_id, _, models) in groups {
        if models.is_empty() {
            continue;
        }
        for (row_ix, (model_id, _)) in models.iter().enumerate() {
            if *provider_id == value.provider_id && *model_id == value.model_id {
                return Some(IndexPath::default().section(section_ix).row(row_ix));
            }
        }
        section_ix += 1;
    }
    None
}

/// Whether `groups` contains `value` at all.
pub(crate) fn model_value_present(groups: &[ModelGroup], value: &ModelValue) -> bool {
    model_selected_index(groups, value).is_some()
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::ProfileId;
    use gpui_kit::component::searchable_list::SearchableListItem as _;

    use super::{
        LANGUAGES, ModelOption, ModelValue, model_option_groups, model_selected_index,
        profile_options, target_options,
    };
    use crate::features::project::panels::results::modes::TargetProfileSelection;

    fn profiles() -> easyscanlate_model::Profiles {
        let mut profiles = easyscanlate_model::Profiles::default();
        profiles.add("Korean");
        profiles.add("Japanese");
        profiles
    }

    #[test]
    fn profile_options_keep_project_order_and_ids() {
        let profiles = profiles();
        let options = profile_options(&profiles);
        let names: Vec<&str> = options.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, vec!["Default", "Korean", "Japanese"]);
        assert_eq!(options[0].id, ProfileId(0));
        assert_eq!(*options[1].value(), ProfileId(1));
    }

    #[test]
    fn target_options_exclude_the_base_and_append_the_virtual_placeholder() {
        let profiles = profiles();
        let base = profiles.selected_id();
        let options = target_options(&profiles, Some(base), "Korean(auto)");
        let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, vec!["Korean", "Japanese", "Korean(auto)"]);
        assert_eq!(
            options.last().expect("placeholder option").selection,
            TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string())
        );
        assert!(
            options
                .iter()
                .all(|o| o.selection != TargetProfileSelection::Existing(base)),
            "the base profile is never a target option"
        );
    }

    #[test]
    fn target_options_do_not_duplicate_an_existing_placeholder_profile() {
        let mut profiles = profiles();
        let auto = profiles.add("Korean(auto)");
        let options = target_options(&profiles, Some(profiles.selected_id()), "Korean(auto)");
        let virtual_count = options
            .iter()
            .filter(|o| {
                matches!(
                    o.selection,
                    TargetProfileSelection::AutoPlaceholder(_)
                )
            })
            .count();
        assert_eq!(virtual_count, 0, "a real placeholder profile replaces the virtual one");
        assert!(
            options
                .iter()
                .any(|o| o.selection == TargetProfileSelection::Existing(auto)),
            "the placeholder-named profile is offered as Existing"
        );
    }

    #[test]
    fn target_options_skip_the_placeholder_when_it_names_the_base() {
        // Base profile itself carries the placeholder name:
        // offering a second entry with the same label would
        // duplicate the row (legacy rule).
        let mut profiles = easyscanlate_model::Profiles::default();
        let base = profiles.add("Korean(auto)");
        profiles.add("Korean");
        let options = target_options(&profiles, Some(base), "Korean(auto)");
        assert!(
            options.iter().all(|o| o.label.as_str() != "Korean(auto)"),
            "no virtual placeholder duplicating the base name"
        );
    }

    fn groups() -> Vec<easyscanlate_translation_session::ModelGroup> {
        vec![
            (
                "deepseek".to_string(),
                "DeepSeek".to_string(),
                vec![
                    ("deepseek-chat".to_string(), "DeepSeek Chat".to_string()),
                    ("deepseek-reasoner".to_string(), "DeepSeek Reasoner".to_string()),
                ],
            ),
            ("empty".to_string(), "Empty".to_string(), vec![]),
            (
                "openai".to_string(),
                "OpenAI".to_string(),
                vec![("gpt-5".to_string(), "GPT-5".to_string())],
            ),
        ]
    }

    #[test]
    fn model_groups_become_sections_with_stable_value_ids() {
        let sections = model_option_groups(&groups());
        assert_eq!(sections.len(), 2, "the empty provider group is skipped");
        assert_eq!(sections[0].title.as_str(), "DeepSeek");
        let first = &sections[0].items[0];
        assert_eq!(
            first.value().clone(),
            ModelValue::new("deepseek", "deepseek-chat"),
            "selection commits the (provider, model) wire ids"
        );
        assert_eq!(first.title().as_str(), "DeepSeek:DeepSeek Chat");
        let _ = ModelOption::new(
            "p".to_string(),
            "P".into(),
            "m".to_string(),
            "M".into(),
        );
    }

    #[test]
    fn model_search_matches_names_and_wire_ids() {
        let sections = model_option_groups(&groups());
        let chat = &sections[0].items[0];
        assert!(chat.matches("deepseek"));
        assert!(chat.matches("CHAT"));
        assert!(chat.matches(""));
        assert!(!chat.matches("gpt"));
    }

    #[test]
    fn model_selected_index_addresses_grouped_rows() {
        let groups = groups();
        assert_eq!(
            model_selected_index(&groups, &ModelValue::new("deepseek", "deepseek-reasoner")),
            Some(gpui_kit::component::IndexPath::default().section(0).row(1))
        );
        // The empty group occupies no section, so OpenAI's
        // models start at section 1.
        assert_eq!(
            model_selected_index(&groups, &ModelValue::new("openai", "gpt-5")),
            Some(gpui_kit::component::IndexPath::default().section(1).row(0))
        );
        assert_eq!(
            model_selected_index(&groups, &ModelValue::new("openai", "missing")),
            None
        );
        assert!(super::model_value_present(
            &groups,
            &ModelValue::new("openai", "gpt-5")
        ));
    }

    #[test]
    fn languages_mirror_the_translation_service_list() {
        assert_eq!(LANGUAGES[0], "English");
        assert_eq!(LANGUAGES.len(), 13);
        assert!(LANGUAGES.contains(&"Korean"));
    }
}