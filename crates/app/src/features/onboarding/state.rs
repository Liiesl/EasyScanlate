//! Onboarding wizard state machine: pure step/preference rules
//! (issue #118, plan section 8.5).
//!
//! This module owns no GPUI state. `OnboardingView` (mod.rs)
//! retains one `OnboardingStep` and delegates every transition
//! rule here so the machine is testable without a window: step
//! order and navigation clamps, the models gate, the font-size
//! clamp (legacy parity), and the automation-preference writes.
//! Persisting a preference or the completion flag goes through
//! the shell-owned `Entity<SettingsState>` write-through store
//! (ADR-0001 D7); the pure mutators here only shape the
//! `Settings` value that store commits.

/// One wizard step, in legacy Iced order: welcome, models,
/// preferences, translation, done (ui/src/onboarding.rs:1119-1124,
/// src/app/onboarding.rs:191-200). The Stepper in mod.rs renders
/// these in the same order and drives its selected index from
/// `index`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OnboardingStep {
    /// Landing copy: what setup will do.
    Welcome,
    /// Mandatory model downloads (blocking gate).
    Models,
    /// Appearance + automation preferences.
    Preferences,
    /// Optional translation-provider connect (skippable).
    Translation,
    /// Completion summary; Finish persists the completion flag.
    Done,
}

impl OnboardingStep {
    /// Every step in wizard order.
    pub(crate) const ALL: [Self; 5] = [
        Self::Welcome,
        Self::Models,
        Self::Preferences,
        Self::Translation,
        Self::Done,
    ];

    /// Zero-based position, the Stepper selected index.
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// Short Stepper label: the single owner of the step names
    /// `OnboardingView` renders in its Stepper.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Models => "Models",
            Self::Preferences => "Preferences",
            Self::Translation => "Translation",
            Self::Done => "Done",
        }
    }

    /// Primary navigation button label for this step.
    pub(crate) fn next_label(self) -> &'static str {
        match self {
            Self::Welcome => "Get started",
            Self::Done => "Finish",
            _ => "Next",
        }
    }

    /// The step after this one, clamped at Done (finishing is
    /// handled by the view, not a step advance).
    pub(crate) fn next(self) -> Self {
        Self::ALL[(self.index() + 1).min(Self::ALL.len() - 1)]
    }

    /// The step before this one, clamped at Welcome.
    pub(crate) fn previous(self) -> Self {
        Self::ALL[self.index().saturating_sub(1)]
    }

    /// Whether Back is offered: every step except the first and
    /// the terminal Done step (legacy parity).
    pub(crate) fn can_go_back(self) -> bool {
        !matches!(self, Self::Welcome | Self::Done)
    }

    /// Whether advancing past this step is allowed. The models
    /// step is blocking (legacy parity): it requires every
    /// mandatory model downloaded. All other steps advance
    /// freely; the translation step is additionally skippable
    /// without this gate.
    pub(crate) fn can_advance(self, models_all_done: bool) -> bool {
        match self {
            Self::Models => models_all_done,
            _ => true,
        }
    }
}

/// Legacy font-size bounds for the preferences step stepper.
pub(crate) const MIN_FONT_SIZE: u32 = 8;
/// Legacy font-size bounds for the preferences step stepper.
pub(crate) const MAX_FONT_SIZE: u32 = 30;

/// The next font size for the preferences stepper: +/- one
/// point, clamped to the legacy 8..=30 range.
pub(crate) fn next_font_size(current: u32, increase: bool) -> u32 {
    let next = if increase {
        current.saturating_add(1)
    } else {
        current.saturating_sub(1)
    };
    next.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// One automation preference collected on the preferences step
/// (legacy onboarding parity: style detection, SFX filter,
/// auto-inpaint). Pure read/write over the settings value; the
/// view persists through the settings entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutoPreference {
    /// Auto-detect entry styles right after OCR.
    StyleDetection,
    /// Auto-filter SFX outside speech balloons.
    SfxFilter,
    /// Auto-inpaint gradient/artwork backgrounds.
    AutoInpaint,
}

impl AutoPreference {
    /// Every automation preference in step display order.
    pub(crate) const ALL: [Self; 3] = [Self::StyleDetection, Self::SfxFilter, Self::AutoInpaint];

    /// Switch label (legacy onboarding wording).
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::StyleDetection => "Auto-detect entry styles",
            Self::SfxFilter => "Auto-filter SFX",
            Self::AutoInpaint => "Auto-inpaint backgrounds",
        }
    }

    /// Switch helper text (legacy onboarding wording).
    pub(crate) fn helper(self) -> &'static str {
        match self {
            Self::StyleDetection => {
                "Automatically identifies the style of each new entry right after OCR."
            }
            Self::SfxFilter => {
                "Hides sound effects outside speech balloons so only dialogue is translated."
            }
            Self::AutoInpaint => {
                "Automatically inpaints gradient and artwork backgrounds after OCR."
            }
        }
    }

    /// Stable element id for this preference's switch.
    pub(crate) fn selector(self) -> &'static str {
        match self {
            Self::StyleDetection => "onboarding-auto-style",
            Self::SfxFilter => "onboarding-auto-sfx",
            Self::AutoInpaint => "onboarding-auto-inpaint",
        }
    }

    /// Current value in the settings snapshot.
    pub(crate) fn read(self, settings: &easyscanlate_settings::Settings) -> bool {
        match self {
            Self::StyleDetection => settings.auto_style_detect,
            Self::SfxFilter => settings.auto_sfx_filter,
            Self::AutoInpaint => settings.auto_inpaint,
        }
    }

    /// Write the value into the settings snapshot to persist.
    pub(crate) fn apply(self, settings: &mut easyscanlate_settings::Settings, value: bool) {
        match self {
            Self::StyleDetection => settings.auto_style_detect = value,
            Self::SfxFilter => settings.auto_sfx_filter = value,
            Self::AutoInpaint => settings.auto_inpaint = value,
        }
    }
}

/// Mark the wizard complete in a settings value: the stored
/// flag plus the current wizard version, the pair the shell
/// gate reads (shell/mod.rs `is_onboarding_completed`). Only
/// the view's Finish action calls this, after its validation;
/// no intermediate step persists completion.
pub(crate) fn mark_completed(settings: &mut easyscanlate_settings::Settings) {
    settings.onboarding_completed = true;
    settings.onboarding_version = easyscanlate_settings::CURRENT_ONBOARDING_VERSION;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_in_legacy_order_with_clamped_navigation() {
        assert_eq!(OnboardingStep::ALL.len(), 5);
        assert_eq!(OnboardingStep::Welcome.index(), 0);
        assert_eq!(OnboardingStep::Done.index(), 4);
        assert_eq!(OnboardingStep::Welcome.next(), OnboardingStep::Models);
        assert_eq!(OnboardingStep::Models.next(), OnboardingStep::Preferences);
        assert_eq!(
            OnboardingStep::Preferences.next(),
            OnboardingStep::Translation
        );
        assert_eq!(OnboardingStep::Translation.next(), OnboardingStep::Done);
        assert_eq!(
            OnboardingStep::Done.next(),
            OnboardingStep::Done,
            "next clamps at Done"
        );
        assert_eq!(OnboardingStep::Done.previous(), OnboardingStep::Translation);
        assert_eq!(
            OnboardingStep::Welcome.previous(),
            OnboardingStep::Welcome,
            "previous clamps at Welcome"
        );
        assert!(!OnboardingStep::Welcome.can_go_back());
        assert!(OnboardingStep::Models.can_go_back());
        assert!(!OnboardingStep::Done.can_go_back());
        assert_eq!(OnboardingStep::Welcome.next_label(), "Get started");
        assert_eq!(OnboardingStep::Done.next_label(), "Finish");
        assert_eq!(OnboardingStep::Models.next_label(), "Next");
    }

    #[test]
    fn labels_pin_stepper_order_and_wording() {
        let labels: Vec<&str> = OnboardingStep::ALL
            .iter()
            .map(|step| step.label())
            .collect();
        assert_eq!(
            labels,
            ["Welcome", "Models", "Preferences", "Translation", "Done"],
            "the Stepper renders OnboardingStep::ALL labels in legacy Iced order"
        );
        for (index, step) in OnboardingStep::ALL.into_iter().enumerate() {
            assert_eq!(step.index(), index, "ALL order matches the Stepper index");
        }
    }

    #[test]
    fn only_the_models_step_is_gated() {
        for step in OnboardingStep::ALL {
            if step == OnboardingStep::Models {
                assert!(
                    !step.can_advance(false),
                    "models step blocks while downloads missing"
                );
                assert!(step.can_advance(true));
            } else {
                assert!(step.can_advance(false), "{step:?} must not gate on models");
            }
        }
    }

    #[test]
    fn font_size_steps_and_clamps_to_legacy_range() {
        assert_eq!(next_font_size(14, true), 15);
        assert_eq!(next_font_size(14, false), 13);
        assert_eq!(next_font_size(MAX_FONT_SIZE, true), MAX_FONT_SIZE);
        assert_eq!(next_font_size(MIN_FONT_SIZE, false), MIN_FONT_SIZE);
        assert_eq!(next_font_size(0, false), MIN_FONT_SIZE);
    }

    #[test]
    fn auto_preferences_read_and_apply_their_settings_fields() {
        let mut settings = easyscanlate_settings::Settings::default();
        for preference in AutoPreference::ALL {
            assert!(
                preference.read(&settings),
                "defaults are on: {}",
                preference.label()
            );
            preference.apply(&mut settings, false);
            assert!(!preference.read(&settings));
            preference.apply(&mut settings, true);
            assert!(preference.read(&settings));
        }
        // The three preferences are independent fields.
        AutoPreference::SfxFilter.apply(&mut settings, false);
        assert!(AutoPreference::StyleDetection.read(&settings));
        assert!(AutoPreference::AutoInpaint.read(&settings));
    }

    #[test]
    fn mark_completed_sets_flag_and_current_version() {
        let mut settings = easyscanlate_settings::Settings::default();
        assert!(!settings.onboarding_completed);
        mark_completed(&mut settings);
        assert!(settings.onboarding_completed);
        assert_eq!(
            settings.onboarding_version,
            easyscanlate_settings::CURRENT_ONBOARDING_VERSION
        );
    }
}
