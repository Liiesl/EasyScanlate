//! Results panel modes and base/target selection state
//! (issue #126, plan sections 4.2 and 8.1).
//!
//! The translation panel slice lives on `Entity<ResultsPanel>`
//! (plan section 4.2 anti-god-entity guardrail): the panel
//! mode, `translate_lang`, and the base/target profile
//! selection are retained panel fields, never editor fields.
//! This module owns the mode type, the target-selection type
//! (mirroring the legacy `ui` types in `ui/src/event.rs`), the
//! segmented Edit/Translate switch, and the pure resolution
//! rules the legacy app applies when reading them
//! (`src/app/state.rs` getters, `src/app/translation.rs`
//! `handle_panel_mode`):
//!
//! - Base: the stored choice while it still exists, else the
//!   project's selected profile.
//! - Target: an `AutoPlaceholder("{Lang}(auto)")` resolves to
//!   the real profile of that name once one exists, as long
//!   as it is not the base profile.
//!
//! Switching modes never recreates the retained fields or
//! the picker states built from them, so per-mode state
//! (language, base, target) survives an Edit/Translate round
//! trip unchanged.

use std::rc::Rc;

use easyscanlate_model::{ProfileId, Profiles};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;

use crate::shell::segmented::SegmentedGroup;
use crate::shell::theme::design_rems;

/// The mode of the results panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ResultsPanelMode {
    /// Single profile per row, profile picker in the header,
    /// no translate bar (legacy Edit mode).
    #[default]
    Edit,
    /// Base vs target profile pickers and the translate bar
    /// (legacy Translate mode).
    Translate,
}

impl ResultsPanelMode {
    /// TabBar index of this mode in the segmented switch.
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Edit => 0,
            Self::Translate => 1,
        }
    }

    /// The status line a mode switch reports (legacy
    /// `handle_panel_mode` in `src/app/translation.rs`). Iced
    /// writes it on every switch, including a re-click of the
    /// active tab, so a re-pick also confirms the current mode.
    pub(crate) fn status_line(self) -> &'static str {
        match self {
            Self::Edit => "Edit mode: single profile.",
            Self::Translate => "Translate mode: base → target.",
        }
    }
}

/// The mode named by a segmented-switch tab index, if valid.
pub(crate) fn mode_for_index(ix: usize) -> Option<ResultsPanelMode> {
    match ix {
        0 => Some(ResultsPanelMode::Edit),
        1 => Some(ResultsPanelMode::Translate),
        _ => None,
    }
}

/// The virtual vs real target profile choice in translate
/// mode (legacy `TargetProfileSelection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TargetProfileSelection {
    /// An existing profile by id.
    Existing(ProfileId),
    /// Placeholder `"{Lang}(auto)"` for the current
    /// `translate_lang`; not yet created as a profile.
    AutoPlaceholder(String),
}

/// Placeholder name for the current language in translate
/// mode: `"{Lang}(auto)"` (legacy `target_placeholder_name`).
pub(crate) fn placeholder_name(lang: &str) -> String {
    format!("{lang}(auto)")
}

/// The default target selection for a language: the virtual
/// auto placeholder, created as a real profile only when a
/// translation run first writes into it (issue #133).
pub(crate) fn default_target(lang: &str) -> TargetProfileSelection {
    TargetProfileSelection::AutoPlaceholder(placeholder_name(lang))
}

/// Resolve the effective base profile: the stored choice
/// while that profile still exists, else the project's
/// selected profile (legacy `base_profile` getter).
pub(crate) fn resolve_base(stored: Option<ProfileId>, profiles: &Profiles) -> ProfileId {
    match stored {
        Some(id) if profiles.iter().any(|p| p.id == id) => id,
        _ => profiles.selected_id(),
    }
}

/// Resolve the effective target selection for display and
/// dispatch: an auto placeholder whose named profile now
/// exists (and is not the base) resolves to that profile;
/// anything else reads as stored (legacy `target_profile`
/// getter).
pub(crate) fn resolve_target(
    stored: &TargetProfileSelection,
    profiles: &Profiles,
    base: ProfileId,
) -> TargetProfileSelection {
    if let TargetProfileSelection::AutoPlaceholder(name) = stored
        && let Some(id) = profiles.find_by_name(name)
        && id != base
    {
        return TargetProfileSelection::Existing(id);
    }
    stored.clone()
}

/// Normalize the stored target when entering translate mode
/// (legacy `handle_panel_mode`): resolve a matured
/// placeholder to its real profile, and fall back to the
/// current language's placeholder when the stored target is
/// the base profile itself.
pub(crate) fn normalized_target_for_translate(
    stored: &TargetProfileSelection,
    profiles: &Profiles,
    base: ProfileId,
    lang: &str,
) -> TargetProfileSelection {
    let resolved = resolve_target(stored, profiles, base);
    if resolved == TargetProfileSelection::Existing(base) {
        default_target(lang)
    } else {
        resolved
    }
}

/// Debug selector for the mode switch.
pub(crate) const MODE_SWITCH_SELECTOR: &str = "results-mode-switch";
/// Debug selector for the bordered segmented well in the switch.
pub(crate) const MODE_SWITCH_GROUP_SELECTOR: &str = "results-mode-switch-group";
/// Legacy switcher width (`ui/src/panel/results.rs`: `scale::s(180)`).
pub(crate) const MODE_SWITCH_WIDTH: Rems = design_rems(180.0);

/// Segmented Edit/Translate switch: a value-like `RenderOnce`
/// built from the panel's current mode each frame (plan
/// section 8.1: segmented `TabBar`/`ToggleGroup`). Clicks
/// report the requested mode to the panel, which alone
/// decides what a switch means.
#[derive(IntoElement)]
pub(crate) struct ModeSwitch {
    mode: ResultsPanelMode,
    on_mode_change: Rc<dyn Fn(ResultsPanelMode, &mut Window, &mut App) + 'static>,
}

impl ModeSwitch {
    pub(crate) fn new(
        mode: ResultsPanelMode,
        on_mode_change: Rc<dyn Fn(ResultsPanelMode, &mut Window, &mut App) + 'static>,
    ) -> Self {
        Self {
            mode,
            on_mode_change,
        }
    }
}

impl RenderOnce for ModeSwitch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handler = self.on_mode_change.clone();
        let active_ix = self.mode.index();
        let active = cx.theme().primary;
        let idle = cx.theme().foreground;
        let tab_label = |ix: usize, icon: IconName, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(design_rems(12.0))
                .text_color(if ix == active_ix { active } else { idle })
                .child(icon)
                .child(label)
        };
        div()
            .debug_selector(|| MODE_SWITCH_SELECTOR.to_string())
            .w(MODE_SWITCH_WIDTH)
            .child(
                SegmentedGroup::new()
                    .debug_selector(MODE_SWITCH_GROUP_SELECTOR)
                    .child(
                        TabBar::new("results-mode-switch")
                            .w_full()
                            // Iced's icon+label segment is the compact
                            // 4px-padding cell, not the 8px text pill.
                            .small()
                            .segmented()
                            // The shared well is the only group surface
                            // (legacy segmented_group), so the bar is
                            // transparent inside it.
                            .bg(cx.theme().transparent)
                            .px(px(0.0))
                            .last_empty_space(div())
                            .selected_index(active_ix)
                            .on_click(move |ix, window, cx| {
                                if let Some(mode) = mode_for_index(*ix) {
                                    handler(mode, window, cx);
                                }
                            })
                            .child(
                                Tab::new()
                                    .flex_1()
                                    .aria_label("Edit")
                                    .child(tab_label(0, IconName::Pencil, "Edit")),
                            )
                            .child(
                                Tab::new()
                                    .flex_1()
                                    .aria_label("Translate")
                                    .child(tab_label(1, IconName::Languages, "Translate")),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::Profiles;

    use super::{
        ResultsPanelMode, TargetProfileSelection, default_target, mode_for_index,
        normalized_target_for_translate, placeholder_name, resolve_base, resolve_target,
    };

    fn profiles() -> Profiles {
        let mut profiles = Profiles::default();
        profiles.add("Korean");
        profiles
    }

    #[test]
    fn mode_index_round_trips_and_rejects_unknown_tabs() {
        assert_eq!(ResultsPanelMode::Edit.index(), 0);
        assert_eq!(ResultsPanelMode::Translate.index(), 1);
        assert_eq!(mode_for_index(0), Some(ResultsPanelMode::Edit));
        assert_eq!(mode_for_index(1), Some(ResultsPanelMode::Translate));
        assert_eq!(mode_for_index(2), None);
        assert_eq!(ResultsPanelMode::default(), ResultsPanelMode::Edit);
    }

    #[test]
    fn mode_status_lines_match_the_legacy_wording() {
        assert_eq!(
            ResultsPanelMode::Edit.status_line(),
            "Edit mode: single profile."
        );
        assert_eq!(
            ResultsPanelMode::Translate.status_line(),
            "Translate mode: base → target."
        );
    }

    #[test]
    fn placeholder_name_is_lang_auto() {
        assert_eq!(placeholder_name("Korean"), "Korean(auto)");
        assert_eq!(
            default_target("Korean"),
            TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string())
        );
    }

    #[test]
    fn resolve_base_keeps_a_valid_stored_choice_and_falls_back() {
        let profiles = profiles();
        let korean = profiles.iter().nth(1).expect("Korean profile").id;
        assert_eq!(resolve_base(Some(korean), &profiles), korean);
        assert_eq!(resolve_base(None, &profiles), profiles.selected_id());
        // A stale stored id (deleted profile) falls back too.
        assert_eq!(
            resolve_base(Some(easyscanlate_model::ProfileId(999)), &profiles),
            profiles.selected_id()
        );
    }

    #[test]
    fn resolve_target_matures_placeholder_only_when_not_base() {
        let mut profiles = profiles();
        let auto = profiles.add("Korean(auto)");
        let korean = profiles.iter().nth(1).expect("Korean profile").id;
        let base = profiles.selected_id();
        let stored = TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string());

        assert_eq!(
            resolve_target(&stored, &profiles, base),
            TargetProfileSelection::Existing(auto),
            "existing placeholder profile resolves to Existing"
        );
        assert_eq!(
            resolve_target(&stored, &profiles, auto),
            stored,
            "placeholder equal to the base stays virtual"
        );
        // Existing selections pass through untouched.
        assert_eq!(
            resolve_target(&TargetProfileSelection::Existing(korean), &profiles, base),
            TargetProfileSelection::Existing(korean)
        );
        // A placeholder with no real profile stays virtual.
        let missing = TargetProfileSelection::AutoPlaceholder("Japanese(auto)".to_string());
        assert_eq!(resolve_target(&missing, &profiles, base), missing);
        let _ = &mut profiles;
    }

    #[test]
    fn normalized_target_falls_back_to_placeholder_when_it_is_the_base() {
        let mut profiles = profiles();
        let auto = profiles.add("Korean(auto)");
        assert_eq!(
            normalized_target_for_translate(
                &TargetProfileSelection::Existing(auto),
                &profiles,
                auto,
                "Korean",
            ),
            default_target("Korean"),
            "target == base becomes the language placeholder"
        );
        assert_eq!(
            normalized_target_for_translate(
                &TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string()),
                &profiles,
                profiles.selected_id(),
                "Korean",
            ),
            TargetProfileSelection::Existing(auto),
            "a matured placeholder normalizes to its profile"
        );
    }
}