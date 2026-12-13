//! General + Appearance settings tab (issue #111, plan section 8.5; legacy parity: the General and
//! Appearance sections of ui/src/settings.rs).
//!
//! This module serves two navigation tabs in one retained entity (\`GeneralTab\`): General
//! (automation toggles, autosave) and Appearance (theme mode, UI font size, aurora color/blob
//! count/schema, plus the Windows-only Mica window material). It replaces the
//! #110 RenderOnce stub wholesale: the fields need retained component state (a
//! NumberInput \`InputState\` for font size, \`InputState\`s for the aurora hex color and the
//! autosave interval) and subscriptions, so per the coding guides this is an entity-backed
//! \`Render\` view created once by \`SettingsView\` and told which section to show on tab switches
//! -- never recreated by render.
//!
//! Write path (single, per ADR-0001 D7 / #102 / #119): every control commits through
//! \`write_settings\` (features/settings_ui/write.rs) on the shell-owned \`Entity<SettingsState>\`
//! handle -- persist to the settings store, swap the in-memory value, bump the revision, notify and
//! emit \`Changed\` exactly once per coherent edit, and write nothing for a no-op edit. The local
//! \`apply\` funnel below only adapts that outcome to this tab's error field. Theme/zoom
//! application is deliberately NOT done here: the shell already observes the settings entity (and
//! polls the store each render), and its settings observer is the single theme-sync path (#91,
//! shell/settings_observer.rs + shell/theme.rs). Because \`update\` persists through the store
//! first, appearance edits apply live through that path with no direct \`Theme::update\` from this
//! tab and no restart.
//!
//! Boundaries (not this tab, by sibling ownership):
//! - \`ocr_language\` is the OCR tab (#112).
//! - \`auto_check_updates\` is the Updates tab (#116, served
//! by advanced.rs); legacy also places it there.
//! - The Setup Wizard replay card (ST-13) resets the stored
//! completion flag through the same write funnel and emits `GeneralTabEvent::OnboardingReplay`;
//! SettingsView closes itself and the shell restarts the retained wizard.
//! - The aurora color is edited as validated hex text (the
//! legacy hex row) plus the legacy 180x180 hue wheel (aurora_wheel.rs), which writes the same
//! setting on press and drag.
//! - Styling defaults/presets are #114; this module does not
//! claim the styling navigation mapping.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
};

use easyscanlate_app_kit::theme::{
    AuroraSchema, AuroraSettings, MAX_FONT_SIZE, MIN_FONT_SIZE, clamped_font_size, design_rems,
    parse_hex_color,
};
use easyscanlate_settings::BackgroundStyle;
use easyscanlate_settings_state::SettingsState;

use super::super::card::{card, plain_separator};
use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches, matches_query,
};
use super::aurora_wheel::{AuroraWheel, wheel_size};
use easyscanlate_app_kit::theme::{TEXT_LABEL, TEXT_SMALL};
use easyscanlate_settings_state::{SettingsWriteOutcome, write_settings};

/// Autosave interval bounds (legacy \`autosave_interval_number\`: 15..=600 seconds, stepping 15).
pub const AUTOSAVE_MIN_SECS: u64 = 15;
/// See \`AUTOSAVE_MIN_SECS\`.
pub const AUTOSAVE_MAX_SECS: u64 = 600;

/// Aurora schema labels in persisted-index order (legacy \`AuroraSchema\` 0=Vibrant, 1=Analogous,
/// 2=Contrast, 3=Neon).
pub const AURORA_SCHEMA_LABELS: [&str; 4] = ["Vibrant", "Analogous", "Contrast", "Neon"];

/// Help & Support destinations (legacy ui/src/settings.rs constants, verbatim).
const DOCS_URL: &str = "https://docs.easyscanlate.site/workflow/your-first-project/";
const FEATURE_URL: &str =
    "https://github.com/Liiesl/EasyScanlate/issues/new?template=feature_request.yml";
const BUG_URL: &str = "https://github.com/Liiesl/EasyScanlate/issues/new?template=bug_report.yml";

/// Debug selectors of the General/Appearance cards (visual parity ST-07: every legacy card is one
/// measured surface).
const AUTOMATION_CARD_SELECTOR: &str = "general-automation-card";
const AUTOSAVE_CARD_SELECTOR: &str = "general-autosave-card";
const HELP_CARD_SELECTOR: &str = "general-help-card";
const FONT_CARD_SELECTOR: &str = "general-font-card";
const AURORA_CARD_SELECTOR: &str = "general-aurora-card";

/// Debug selector of the Setup Wizard replay card (ST-13; legacy `ui/src/settings.rs:1019-1035`).
pub const SETUP_WIZARD_CARD_SELECTOR: &str = "general-setup-wizard";
/// Debug selector / element id of its "Start setup again…" button (legacy
/// `UiEvent::OnboardingReplay`).
pub const SETUP_WIZARD_BUTTON_SELECTOR: &str = "general-setup-replay";

/// Global-search terms of the Setup Wizard card, joined the way Iced's `matches_any` did (the card
/// is chrome, so no field descriptor carries them).
const SETUP_WIZARD_SEARCH_TERMS: &str = "onboarding setup wizard replay general";

/// Whether the Setup Wizard card survives a global query (legacy `matches_any(query,
/// &["onboarding", "setup", "wizard", "replay", "general"])`): the module-level matcher
/// `tabs::REGISTERED_TABS` consults when no descriptor matches.
pub fn extra_search_matches(query: &str) -> bool {
    matches_query(query, SETUP_WIZARD_SEARCH_TERMS)
}

/// Clamp a persisted aurora schema index to a label (legacy \`from_index\` wraps modulo 4).
pub fn aurora_schema_label(index: u8) -> &'static str {
    AURORA_SCHEMA_LABELS[(index % 4) as usize]
}

/// Legacy blob-count caption: 1 is a solid color, otherwise "N · {schema}".
pub fn aurora_blob_label(count: u8, schema: u8) -> String {
    let count = count.clamp(1, 5);
    if count == 1 {
        "Solid".to_string()
    } else {
        format!("{} · {}", count, aurora_schema_label(schema))
    }
}

/// Parse a UI-font-size edit the way the legacy NumberInput did: trim, parse a number, round to the
/// integer step and clamp to the 8..=30 range. \`None\` for non-numeric text (the caller keeps the
/// stored value).
pub fn parse_font_size(text: &str) -> Option<u32> {
    let parsed: f64 = text.trim().parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    Some(clamped_font_size(parsed.round() as u32))
}

/// Parse an autosave-interval edit: trim, parse as u64, clamp to the legacy 15..=600 range.
/// \`None\` for non-numeric text (the caller keeps the stored value and shows an error).
pub fn parse_autosave_interval_secs(text: &str) -> Option<u64> {
    let parsed: u64 = text.trim().parse().ok()?;
    Some(parsed.clamp(AUTOSAVE_MIN_SECS, AUTOSAVE_MAX_SECS))
}

/// Validate an aurora hex-color edit the way the legacy hex row did (commit only when
/// \`AuroraConfig::from_hex\` parses): returns the trimmed text to persist when valid.
pub fn normalized_aurora_color(text: &str) -> Option<String> {
    let trimmed = text.trim();
    parse_hex_color(trimmed).map(|_| trimmed.to_string())
}

/// Field descriptors owned by this tab (General first, then Appearance, each in legacy card order).
/// Static search/render metadata only (#302); the entity below reads the shell settings snapshot
/// and renders the matching controlled components.
pub const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "auto_style_detect",
        label: "Auto-detect entry styles",
        tab: SettingsTab::General,
        keywords: &[
            "automation",
            "auto",
            "detect",
            "style",
            "classify",
            "onnx",
            "styling",
        ],
        control_kind: ControlKind::Checkbox,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "auto_sfx_filter",
        label: "Auto-filter SFX",
        tab: SettingsTab::General,
        keywords: &[
            "automation",
            "auto",
            "sfx",
            "filter",
            "balloon",
            "segment",
            "manga",
        ],
        control_kind: ControlKind::Checkbox,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "auto_inpaint",
        label: "Auto-inpaint backgrounds",
        tab: SettingsTab::General,
        keywords: &["automation", "auto", "inpaint", "background", "bg-aware"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "autosave_enabled",
        label: "Back up open projects automatically",
        tab: SettingsTab::General,
        keywords: &["autosave", "auto", "save", "backup", "recovery", "crash"],
        control_kind: ControlKind::Checkbox,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "autosave_interval_secs",
        label: "Autosave interval",
        tab: SettingsTab::General,
        keywords: &["autosave", "interval", "seconds", "backup", "recovery"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range {
            min: AUTOSAVE_MIN_SECS as f64,
            max: AUTOSAVE_MAX_SECS as f64,
        },
    },
    FieldDescriptor {
        id: "aurora_is_dark",
        label: "Theme mode",
        tab: SettingsTab::Appearance,
        keywords: &[
            "appearance",
            "theme",
            "mode",
            "light",
            "dark",
            "aurora",
            "background",
        ],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "ui_font_size",
        label: "UI Font Size",
        tab: SettingsTab::Appearance,
        keywords: &[
            "appearance",
            "interface",
            "font",
            "size",
            "scale",
            "zoom",
            "ui",
        ],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range {
            min: MIN_FONT_SIZE as f64,
            max: MAX_FONT_SIZE as f64,
        },
    },
    FieldDescriptor {
        id: "aurora_color",
        label: "Primary Color",
        tab: SettingsTab::Appearance,
        keywords: &[
            "appearance",
            "palette",
            "color",
            "primary",
            "hex",
            "aurora",
            "background",
        ],
        control_kind: ControlKind::TextInput,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "aurora_blob_count",
        label: "Aurora blobs",
        tab: SettingsTab::Appearance,
        keywords: &["appearance", "density", "blob", "count", "solid", "aurora"],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::Range { min: 1.0, max: 5.0 },
    },
    FieldDescriptor {
        id: "aurora_schema",
        label: "Color schema",
        tab: SettingsTab::Appearance,
        keywords: &[
            "appearance",
            "density",
            "schema",
            "vibrant",
            "analogous",
            "contrast",
            "neon",
            "aurora",
        ],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
    // Mica is Windows 11 only, so non-Windows builds do not register the
    // field: the Appearance card renders without a background-material row
    // and a search for `mica` has nothing to match.
    #[cfg(windows)]
    FieldDescriptor {
        id: "background_style",
        label: "Background material",
        tab: SettingsTab::Appearance,
        keywords: &[
            "appearance",
            "background",
            "aurora",
            "mica",
            "material",
            "transparent",
            "windows",
        ],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
];

/// Semantic events emitted by the General/Appearance tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneralTabEvent {
    /// The Setup Wizard card asked to replay onboarding (ST-13, legacy
    /// \`UiEvent::OnboardingReplay\`). The completion flag is already reset through the settings
    /// entity; the owner closes Settings and restarts the retained wizard.
    OnboardingReplay,
}

impl EventEmitter<GeneralTabEvent> for GeneralTab {}

/// Retained General/Appearance tab entity. Created once by \`SettingsView\` with the shell-owned
/// settings handle; owns the font-size, hex-color and autosave \`InputState\`s plus their
/// subscriptions for its whole lifetime (dialog close/reopen included).
pub struct GeneralTab {
    settings: Entity<SettingsState>,
    /// Section currently shown (General or Appearance); the view sets it on tab switches via
    /// \`show\`.
    section: SettingsTab,
    /// Active global-search filter (#355). The view sets it before rendering search results;
    /// \`None\` is the normal tab body. A \`Some\` query renders both sections with only the cards
    /// whose descriptors match, so search results are the real controls rather than an index.
    search_filter: Option<String>,
    font_input: Entity<InputState>,
    aurora_color_input: Entity<InputState>,
    autosave_input: Entity<InputState>,
    /// Shared with the frame's wheel element so a drag started on the wheel keeps picking across
    /// re-renders (the element itself is frame-local).
    wheel_dragging: Rc<Cell<bool>>,
    hex_error: Option<SharedString>,
    autosave_error: Option<SharedString>,
    write_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl GeneralTab {
    /// Create the tab entity once, seeding every retained control from the current settings value.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let initial = settings.read(cx).settings().clone();

        // ST-14: the legacy control was a typed/stepped
        // NumberInput over 8..=30 (step 1, Shift step 5), not a
        // slider. The kit input steps its own value and emits
        // Change; the subscription below persists it.
        let font_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(clamped_font_size(initial.ui_font_size).to_string())
                .placeholder(MIN_FONT_SIZE.to_string())
                .step(1.0)
                .min(MIN_FONT_SIZE as f64)
                .max(MAX_FONT_SIZE as f64)
        });

        let aurora_color_input = cx.new(|cx| InputState::new(window, cx).placeholder("#3b0600"));
        aurora_color_input.update(cx, |state, cx| {
            state.set_value(initial.aurora_color.clone(), window, cx)
        });

        let autosave_secs = initial
            .autosave_interval_secs
            .clamp(AUTOSAVE_MIN_SECS, AUTOSAVE_MAX_SECS);
        let autosave_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("60")
                .min(AUTOSAVE_MIN_SECS as f64)
                .max(AUTOSAVE_MAX_SECS as f64)
                .step(15.0)
        });
        autosave_input.update(cx, |state, cx| {
            state.set_value(autosave_secs.to_string(), window, cx)
        });

        let mut subscriptions = Vec::with_capacity(4);
        // Re-render from the settings value on every committed
        // edit (including this tab's own writes). The shell
        // separately observes the same entity for theme sync;
        // this observer only redraws the controlled fields.
        subscriptions.push(cx.observe(&settings, |_this, _settings, cx| {
            cx.notify();
        }));
        // Font size: the NumberInput steps itself (buttons,
        // Up/Down, wheel) and emits Change; typed text goes
        // through the same parse-and-clamp funnel as the legacy
        // widget.
        subscriptions.push(cx.subscribe_in(
            &font_input,
            window,
            |this, _state, event, _window, cx| match event {
                InputEvent::Change | InputEvent::PressEnter { .. } => {
                    this.commit_font_size_if_valid(cx);
                }
                _ => {}
            },
        ));
        // Hex color: legacy commits on input once the text
        // parses; Enter surfaces an error for invalid text.
        subscriptions.push(cx.subscribe_in(
            &aurora_color_input,
            window,
            |this, _state, event, _window, cx| match event {
                InputEvent::Change => {
                    this.commit_aurora_color_if_valid(cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_aurora_color(cx);
                }
                _ => {}
            },
        ));
        // Autosave interval: NumberInput step/typed commits
        // write the clamped value; Enter surfaces an error
        // for non-numeric text.
        subscriptions.push(cx.subscribe_in(
            &autosave_input,
            window,
            |this, _state, event, _window, cx| match event {
                InputEvent::Change => {
                    this.commit_autosave_if_valid(cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_autosave_interval(cx);
                }
                _ => {}
            },
        ));

        Self {
            settings,
            section: SettingsTab::General,
            search_filter: None,
            font_input,
            aurora_color_input,
            autosave_input,
            wheel_dragging: Rc::new(Cell::new(false)),
            hex_error: None,
            autosave_error: None,
            write_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// Section currently shown.
    #[cfg(test)]
    pub fn section(&self) -> SettingsTab {
        self.section
    }

    /// Apply the global-search filter (#355) before a render. Deliberately notify-free: the owning
    /// SettingsView is already rendering this entity in the same frame, and notifying from render
    /// would schedule a feedback loop.
    pub fn set_search_filter(&mut self, query: Option<String>) {
        self.search_filter = query;
    }

    /// Whether at least one of 'ids' survives the active search filter; every card stays visible
    /// without one.
    fn search_matches(&self, ids: &[&str]) -> bool {
        match &self.search_filter {
            Some(query) => any_field_matches(ids, query),
            None => true,
        }
    }

    /// Card-level keyword match for chrome that has no field descriptor (the Help & Support card;
    /// legacy parity).
    fn search_text_matches(&self, haystack: &str) -> bool {
        match &self.search_filter {
            Some(query) => matches_query(query, haystack),
            None => true,
        }
    }

    /// Retained aurora hex input state.
    #[cfg(test)]
    pub fn aurora_color_input(&self) -> &Entity<InputState> {
        &self.aurora_color_input
    }

    /// Retained autosave-interval input state.
    #[cfg(test)]
    pub fn autosave_input(&self) -> &Entity<InputState> {
        &self.autosave_input
    }

    /// Retained UI-font-size NumberInput state.
    #[cfg(test)]
    pub fn font_size_input(&self) -> &Entity<InputState> {
        &self.font_input
    }

    /// Show the General or Appearance section. Other tabs are ignored (the view renders this entity
    /// only for those two); a real change notifies exactly once.
    pub fn show(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if matches!(tab, SettingsTab::General | SettingsTab::Appearance) && tab != self.section {
            self.section = tab;
            cx.notify();
        }
    }

    /// The tab's one write funnel: delegate to the shared \`write_settings\` helper (#119: persist,
    /// swap, notify and emit once per coherent change; nothing for a no-op) and adapt its outcome
    /// to this tab's error field. Failures surface in the tab and leave the stored value untouched
    /// (the entity never claims a change the store did not accept).
    fn apply(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) -> bool {
        match write_settings(&self.settings, cx, mutate) {
            SettingsWriteOutcome::Written { .. } | SettingsWriteOutcome::Unchanged => {
                self.write_error = None;
                true
            }
            SettingsWriteOutcome::Failed { error } => {
                self.write_error = Some(error);
                cx.notify();
                false
            }
        }
    }

    /// Replay onboarding from the Setup Wizard card (ST-13): reset the persisted completion flag
    /// through the one write funnel (legacy \`reset_onboarding\`: flag false, version 0, so the
    /// next boot re-gates too), then ask the owner to close Settings and restart the wizard. A
    /// failed write changes nothing and shows the usual inline error; the owner is never asked to
    /// replay a flag the store rejected.
    pub fn replay_onboarding(&mut self, cx: &mut Context<Self>) -> bool {
        let written = self.apply(cx, |s| {
            s.onboarding_completed = false;
            s.onboarding_version = 0;
        });
        if written {
            cx.emit(GeneralTabEvent::OnboardingReplay);
        }
        written
    }

    pub fn set_auto_style_detect(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply(cx, |s| s.auto_style_detect = value)
    }

    pub fn set_auto_sfx_filter(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply(cx, |s| s.auto_sfx_filter = value)
    }

    pub fn set_auto_inpaint(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply(cx, |s| s.auto_inpaint = value)
    }

    pub fn set_autosave_enabled(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply(cx, |s| s.autosave_enabled = value)
    }

    /// Theme mode (aurora dark/light). The theme itself is applied by the shell observer on the
    /// resulting settings change -- this tab never touches the theme.
    pub fn set_theme_dark(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        if self.settings.read(cx).settings().aurora_is_dark == value {
            return true;
        }
        self.apply(cx, |s| s.aurora_is_dark = value)
    }

    /// Background material behind the app. Mica is Windows 11 only; off Windows the effective
    /// style falls back to Aurora, so the Windows-only control can never persist a dead value.
    pub fn set_background_style(&mut self, value: BackgroundStyle, cx: &mut Context<Self>) -> bool {
        let value = value.effective();
        if self.settings.read(cx).settings().background_style == value {
            return true;
        }
        self.apply(cx, |s| s.background_style = value)
    }

    /// UI font size / zoom, clamped to the legacy 8..=30 range (the shell observer turns the
    /// persisted value into the theme base font, which re-scales every rem helper).
    pub fn set_font_size(&mut self, value: u32, cx: &mut Context<Self>) -> bool {
        let value = clamped_font_size(value);
        if self.settings.read(cx).settings().ui_font_size == value {
            return true;
        }
        self.apply(cx, |s| s.ui_font_size = value)
    }

    /// Commit the font-size NumberInput from its current text (Change/Enter handler): parse, round
    /// and clamp through the legacy range, then persist a changed value once.
    pub fn commit_font_size_if_valid(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.font_input.read(cx).value();
        match parse_font_size(&text) {
            Some(value) => self.set_font_size(value, cx),
            None => false,
        }
    }

    /// Aurora blob count, clamped to the legacy 1..=5 range (1 = solid).
    pub fn set_aurora_blob_count(&mut self, value: u8, cx: &mut Context<Self>) -> bool {
        let value = value.clamp(1, 5);
        if self.settings.read(cx).settings().aurora_blob_count == value {
            return true;
        }
        self.apply(cx, |s| s.aurora_blob_count = value)
    }

    /// Aurora color-theory schema, stored modulo 4 like the legacy \`from_index\` wrap.
    pub fn set_aurora_schema(&mut self, value: u8, cx: &mut Context<Self>) -> bool {
        let value = value % 4;
        if self.settings.read(cx).settings().aurora_schema == value {
            return true;
        }
        self.apply(cx, |s| s.aurora_schema = value)
    }

    /// Commit the hex input if it currently parses (the per-keystroke path); clears a stale error.
    /// Invalid in-progress text writes nothing and shows no error.
    pub fn commit_aurora_color_if_valid(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.aurora_color_input.read(cx).value();
        match normalized_aurora_color(&text) {
            Some(color) if self.settings.read(cx).settings().aurora_color == color => {
                self.hex_error = None;
                true
            }
            Some(color) => {
                self.hex_error = None;
                self.apply(cx, |s| s.aurora_color = color)
            }
            None => {
                if self.hex_error.is_some() {
                    self.hex_error = None;
                    cx.notify();
                }
                false
            }
        }
    }

    /// Commit the hex input, surfacing an error when the text does not parse (the Enter path).
    pub fn commit_aurora_color(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.aurora_color_input.read(cx).value();
        match normalized_aurora_color(&text) {
            Some(color) if self.settings.read(cx).settings().aurora_color == color => {
                self.hex_error = None;
                true
            }
            Some(color) => {
                self.hex_error = None;
                self.apply(cx, |s| s.aurora_color = color)
            }
            None => {
                self.hex_error = Some(SharedString::from("Enter a hex color like #3b0600."));
                cx.notify();
                false
            }
        }
    }

    /// Apply a color picked on the Appearance hue wheel (legacy color_at_position wrote the store
    /// from the canvas): persist through the tab's one write funnel, then mirror the value into the
    /// retained hex input so the text field and wheel never disagree.
    pub fn pick_aurora_wheel_color(
        &mut self,
        rgba: [u8; 4],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let hex = format!("#{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2]);
        if self.settings.read(cx).settings().aurora_color == hex {
            self.hex_error = None;
            return true;
        }
        let stored = hex.clone();
        if !self.apply(cx, |s| s.aurora_color = stored) {
            return false;
        }
        self.hex_error = None;
        self.aurora_color_input.update(cx, |state, cx| {
            state.set_value(hex, window, cx);
        });
        true
    }

    /// Commit the autosave input if it currently parses (stepper / typed path), writing the clamped
    /// value.
    pub fn commit_autosave_if_valid(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.autosave_input.read(cx).value();
        match parse_autosave_interval_secs(&text) {
            Some(secs) if self.settings.read(cx).settings().autosave_interval_secs == secs => {
                self.autosave_error = None;
                true
            }
            Some(secs) => {
                self.autosave_error = None;
                self.apply(cx, |s| s.autosave_interval_secs = secs)
            }
            None => {
                if self.autosave_error.is_some() {
                    self.autosave_error = None;
                    cx.notify();
                }
                false
            }
        }
    }

    /// Commit the autosave input, surfacing an error when the text is not numeric (the Enter path).
    pub fn commit_autosave_interval(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.autosave_input.read(cx).value();
        match parse_autosave_interval_secs(&text) {
            Some(secs) if self.settings.read(cx).settings().autosave_interval_secs == secs => {
                self.autosave_error = None;
                true
            }
            Some(secs) => {
                self.autosave_error = None;
                self.apply(cx, |s| s.autosave_interval_secs = secs)
            }
            None => {
                self.autosave_error = Some(SharedString::from(
                    "Enter an interval between 15 and 600 seconds.",
                ));
                cx.notify();
                false
            }
        }
    }

    fn switch_row<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        help: &'static str,
        checked: bool,
        apply: F,
    ) -> impl IntoElement
    where
        F: Fn(&mut Self, bool, &mut Context<Self>) -> bool + 'static,
    {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .debug_selector(move || id.to_string())
                    .child(
                        Switch::new(id)
                            .checked(checked)
                            .label(label)
                            .on_change(cx.listener(move |this, next, _window, cx| {
                                apply(this, *next, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(help.to_string()),
            )
    }

    /// One independent boolean row: the legacy General card drew these with Iced \`checkbox\`, so
    /// they stay on \`Checkbox\` here (plan section 8.5 control vocabulary) while immediate-effect
    /// toggles keep \`Switch\`.
    fn checkbox_row<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        help: &'static str,
        checked: bool,
        apply: F,
    ) -> impl IntoElement
    where
        F: Fn(&mut Self, bool, &mut Context<Self>) -> bool + 'static,
    {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .debug_selector(move || id.to_string())
                    .child(
                        Checkbox::new(id)
                            .checked(checked)
                            .label(label)
                            .on_change(cx.listener(move |this, next, _window, cx| {
                                apply(this, *next, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(help.to_string()),
            )
    }

    fn render_general(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Copy the values out first: the read borrow must not
        // outlive the &mut cx switch/card calls below.
        let (auto_style_detect, auto_sfx_filter, auto_inpaint, autosave_enabled) = {
            let s = self.settings.read(cx).settings();
            (
                s.auto_style_detect,
                s.auto_sfx_filter,
                s.auto_inpaint,
                s.autosave_enabled,
            )
        };
        let muted = cx.theme().muted_foreground;
        let searching = self.search_filter.is_some();

        let automation = card(
            AUTOMATION_CARD_SELECTOR,
            IconName::Sparkles,
            "Automation",
            "Style & SFX filtering",
            cx,
        )
        .child(self.checkbox_row(
                cx,
                "general-auto-style-detect",
                "Auto-detect entry styles",
                "Automatically identifies the style of each new text entry right after OCR.",
                auto_style_detect,
                Self::set_auto_style_detect,
            ))
            .child(plain_separator())
            .child(self.checkbox_row(
                cx,
                "general-auto-sfx-filter",
                "Auto-filter SFX",
                "Hides sound effects that sit outside speech balloons so only dialogue gets translated. Sound effects drawn inside balloons are left alone.",
                auto_sfx_filter,
                Self::set_auto_sfx_filter,
            ))
            .child(plain_separator())
            .child(self.switch_row(
                cx,
                "general-auto-inpaint",
                "Auto-inpaint backgrounds",
                "Inpaints gradient and artwork bubble backgrounds automatically after style detection.",
                auto_inpaint,
                Self::set_auto_inpaint,
            ));

        let autosave = card(
            AUTOSAVE_CARD_SELECTOR,
            IconName::Download,
            "Autosave",
            "Recover your work after a crash",
            cx,
        )
        .child(self.checkbox_row(
                cx,
                "general-autosave-enabled",
                "Back up open projects automatically",
                "Saves a backup of your project and any unsaved inpaint layers while you work. Reopen the project later and we'll offer to restore it.",
                autosave_enabled,
                Self::set_autosave_enabled,
            ))
            .child(plain_separator())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Interval")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w_40().child(NumberInput::new(&self.autosave_input)))
                            .child(div().text_size(TEXT_LABEL).text_color(muted).child("seconds")),
                    )
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child(
                                "How often we save, in seconds (15-600). Projects without changes are skipped.",
                            ),
                    ),
            );

        let mut body = div().flex().flex_col().gap_3();
        if !searching {
            body = body.child(div().text_xl().child("General"));
        }
        if self.search_matches(&["auto_style_detect", "auto_sfx_filter", "auto_inpaint"]) {
            body = body.child(automation);
        }
        // Legacy order: the onboarding card sits between the
        // automation and autosave cards and follows the same
        // card-level search terms (\`matches_any\`).
        if self.search_text_matches(SETUP_WIZARD_SEARCH_TERMS) {
            body = body.child(self.render_setup_wizard_card(cx));
        }
        if self.search_matches(&["autosave_enabled", "autosave_interval_secs"]) {
            body = body.child(autosave);
        }
        if self.search_text_matches(
            "help support docs documentation manual guide workflow first project \
             feature request bug report",
        ) {
            body = body.child(self.render_help_card(cx));
        }
        if let Some(error) = &self.autosave_error {
            body = body.child(div().text_size(TEXT_LABEL).child(error.clone()));
        }
        if let Some(error) = &self.write_error {
            body = body.child(div().text_size(TEXT_LABEL).text_color(muted).child(
                SharedString::from(format!("Could not save settings: {error}")),
            ));
        }
        body
    }

    fn help_row(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        title: &'static str,
        detail: &'static str,
        button_label: &'static str,
        url: &'static str,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().flex().flex_col().flex_1().child(title).child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                ),
            )
            .child(Button::new(id).label(button_label).on_click(cx.listener(
                move |_this, _event, _window, _cx| {
                    let _ = open::that(url);
                },
            )))
    }

    /// Setup Wizard replay card (ST-13; legacy \`ui/src/settings.rs:1019-1035\`): the walkthrough
    /// copy plus the \`Start setup again…\` button that resets the completion flag
    /// (\`replay_onboarding\`).
    fn render_setup_wizard_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card(
            SETUP_WIZARD_CARD_SELECTOR,
            IconName::Sparkles,
            "Setup Wizard",
            "Replay the first-run walkthrough",
            cx,
        )
        .child(
            div()
                .text_size(TEXT_LABEL)
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Walk through setup again to reinstall models or change your \
                         preferences. The wizard waits until every required model is \
                         downloaded before you continue.",
                ),
        )
        .child(
            div().flex().child(
                Button::new(SETUP_WIZARD_BUTTON_SELECTOR)
                    .label("Start setup again\u{2026}")
                    .debug_selector(|| SETUP_WIZARD_BUTTON_SELECTOR.to_string())
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.replay_onboarding(cx);
                    })),
            ),
        )
    }

    fn render_help_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card(
            HELP_CARD_SELECTOR,
            IconName::Info,
            "Help & Support",
            "Docs, ideas & bug reports",
            cx,
        )
        .child(self.help_row(
            cx,
            "general-help-docs",
            "First-project guide",
            "New to EasyScanlate? Start here.",
            "Documentation",
            DOCS_URL,
        ))
        .child(plain_separator())
        .child(self.help_row(
            cx,
            "general-help-feature",
            "Request a feature",
            "Got an idea that would make EasyScanlate better?",
            "Request feature",
            FEATURE_URL,
        ))
        .child(plain_separator())
        .child(self.help_row(
            cx,
            "general-help-bug",
            "Report an issue",
            "Ran into something broken? Tell us about it.",
            "Report issue",
            BUG_URL,
        ))
    }

    fn render_appearance(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Copy the values out first (see render_general).
        let (is_dark, blob_count_raw, schema_raw, aurora_color, background_style) = {
            let s = self.settings.read(cx).settings();
            (
                s.aurora_is_dark,
                s.aurora_blob_count,
                s.aurora_schema,
                parse_hex_color(&s.aurora_color).unwrap_or(AuroraSettings::default().color),
                s.background_style.effective(),
            )
        };
        let blob_count = blob_count_raw.clamp(1, 5);
        let is_mica = background_style == BackgroundStyle::Mica;
        let muted = cx.theme().muted_foreground;
        // The wheel zooms with the UI font (legacy
        // scale::s(WHEEL_SIZE)); the raster cache keys on
        // the resolved pixel size.
        let wheel_px = wheel_size(window.rem_size());
        let searching = self.search_filter.is_some();

        // ST-14: legacy drew a typed/stepped NumberInput over
        // 8..=30 (step 1, Shift step 5), not a slider.
        let font_card = card(
            FONT_CARD_SELECTOR,
            IconName::Type,
            "UI Font Size",
            "Bigger text also scales spacing and corner rounding, so the layout stays balanced.",
            cx,
        )
        .child(
            div()
                .debug_selector(|| "general-font-size".to_string())
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .w(design_rems(90.0))
                        .child("Size"),
                )
                .child(
                    div().w(design_rems(150.0)).child(
                        NumberInput::new(&self.font_input).accessibility_label("UI font size"),
                    ),
                )
                .child(
                    div()
                        .text_size(TEXT_SMALL)
                        .text_color(muted)
                        .child(format!("Between {MIN_FONT_SIZE} and {MAX_FONT_SIZE}")),
                ),
        );

        // ST-14: legacy drew an equal-width segmented pill
        // (ui/src/segmented.rs), not a radio pair. The segmented
        // TabBar shares the full card row between Light and Dark.
        let theme_mode = TabBar::new("general-theme-mode")
            .segmented()
            .w_full()
            .selected_index(if is_dark { 1 } else { 0 })
            .on_click(cx.listener(|this, ix, _window, cx| {
                this.set_theme_dark(*ix == 1, cx);
            }))
            .child(
                Tab::new()
                    .debug_selector(|| "general-theme-light".to_string())
                    .aria_label("Light")
                    .label("Light")
                    .flex_1(),
            )
            .child(
                Tab::new()
                    .debug_selector(|| "general-theme-dark".to_string())
                    .aria_label("Dark")
                    .label("Dark")
                    .flex_1(),
            );

        let blob_options = ["Solid", "2", "3", "4", "5"];
        let mut blob_group = RadioGroup::horizontal("general-aurora-blobs")
            .selected_index(Some(usize::from(blob_count - 1)))
            .on_change(cx.listener(|this, ix, _window, cx| {
                this.set_aurora_blob_count((*ix + 1) as u8, cx);
            }));
        for (ix, label) in blob_options.iter().enumerate() {
            let id = match ix {
                0 => "general-blob-solid",
                1 => "general-blob-2",
                2 => "general-blob-3",
                3 => "general-blob-4",
                _ => "general-blob-5",
            };
            blob_group = blob_group.child(Radio::new(id).label(*label));
        }

        let mut schema_group = RadioGroup::horizontal("general-aurora-schema")
            .selected_index(Some(usize::from(schema_raw % 4)))
            .disabled(blob_count == 1)
            .on_change(cx.listener(|this, ix, _window, cx| {
                this.set_aurora_schema(*ix as u8, cx);
            }));
        for (ix, label) in AURORA_SCHEMA_LABELS.iter().enumerate() {
            let id = match ix {
                0 => "general-schema-vibrant",
                1 => "general-schema-analogous",
                2 => "general-schema-contrast",
                _ => "general-schema-neon",
            };
            schema_group = schema_group.child(Radio::new(id).label(*label));
        }

        // Windows 11 only: the material selector appears when this build can
        // ask DWM for Mica. Non-Windows builds render the aurora controls only
        // (and their descriptor slice omits background_style entirely).
        let background_mode = cfg!(windows).then(|| {
            TabBar::new("general-background-mode")
                .segmented()
                .w_full()
                .selected_index(if is_mica { 1 } else { 0 })
                .on_click(cx.listener(|this, ix, _window, cx| {
                    let style = if *ix == 1 {
                        BackgroundStyle::Mica
                    } else {
                        BackgroundStyle::Aurora
                    };
                    this.set_background_style(style, cx);
                }))
                .child(
                    Tab::new()
                        .debug_selector(|| "general-background-aurora".to_string())
                        .aria_label("Aurora")
                        .label("Aurora")
                        .flex_1(),
                )
                .child(
                    Tab::new()
                        .debug_selector(|| "general-background-mica".to_string())
                        .aria_label("Mica")
                        .label("Mica")
                        .flex_1(),
                )
        });

        let mut aurora_card = card(
            AURORA_CARD_SELECTOR,
            IconName::Palette,
            if is_mica {
                "Background"
            } else {
                "Aurora Background"
            },
            if is_mica {
                "The Windows 11 Mica material behind the app"
            } else {
                "The animated gradient behind the app"
            },
            cx,
        );
        if let Some(background_mode) = background_mode {
            aurora_card = aurora_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Background")
                    .child(
                        div()
                            .debug_selector(|| "general-background-mode".to_string())
                            .child(background_mode),
                    )
                    .child(
                        div().text_size(TEXT_SMALL).text_color(muted).child(if is_mica {
                            "Mica draws the window material; the accent color still themes the app."
                        } else {
                            "Aurora paints the generated gradient behind every view."
                        }),
                    ),
            );
        }
        aurora_card = aurora_card
            .child(
                div().flex().flex_col().gap_1().child("Theme mode").child(
                    div()
                        .debug_selector(|| "general-theme-mode".to_string())
                        .child(theme_mode),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child("Primary Color"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(|| "general-aurora-wheel".to_string())
                            .w(wheel_px)
                            .h(wheel_px)
                            .child(AuroraWheel {
                                color: aurora_color,
                                blob_count,
                                is_dark,
                                schema: AuroraSchema::from_index(schema_raw),
                                owner: cx.entity().downgrade(),
                                dragging: self.wheel_dragging.clone(),
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(div().w_40().child(Input::new(&self.aurora_color_input)))
                            .child(
                                div()
                                    .text_size(TEXT_LABEL)
                                    .text_color(muted)
                                    .child("Hex, e.g. #3b0600"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Blobs")
                    .child(blob_group)
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child(aurora_blob_label(blob_count_raw, schema_raw)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Color schema")
                    .child(schema_group)
                    .child(div().text_size(TEXT_SMALL).text_color(muted).child(
                        if blob_count == 1 {
                            "A single color - no moving blobs."
                        } else {
                            "Soft colored blobs blend into the background."
                        },
                    )),
            );

        let mut body = div().flex().flex_col().gap_3();
        if !searching {
            body = body.child(div().text_xl().child("Appearance"));
        }
        if self.search_matches(&["ui_font_size"]) {
            body = body.child(font_card);
        }
        if self.search_matches(&[
            "background_style",
            "aurora_is_dark",
            "aurora_color",
            "aurora_blob_count",
            "aurora_schema",
        ]) {
            body = body.child(aurora_card);
        }
        if let Some(error) = &self.hex_error {
            body = body.child(div().text_size(TEXT_LABEL).child(error.clone()));
        }
        if let Some(error) = &self.write_error {
            body = body.child(div().text_size(TEXT_LABEL).text_color(muted).child(
                SharedString::from(format!("Could not save settings: {error}")),
            ));
        }
        body
    }
}

impl Render for GeneralTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.search_filter.is_some() {
            // Global search (#355) shows both owned sections
            // together, each filtered to the cards whose
            // descriptors match, like Iced's concatenated
            // general/appearance card builders.
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(self.render_general(cx))
                .child(self.render_appearance(window, cx))
                .into_any_element();
        }
        match self.section {
            SettingsTab::Appearance => self.render_appearance(window, cx).into_any_element(),
            _ => self.render_general(cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::super::aurora_wheel;
    use super::*;
    use easyscanlate_app_kit::settings_observer::SettingsObserver;
    use easyscanlate_app_kit::theme::{AuroraSchema, AuroraSettings, parse_hex_color};
    use easyscanlate_settings_state::SettingsState;

    fn sample_settings() -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            auto_style_detect: false,
            auto_sfx_filter: false,
            auto_inpaint: false,
            autosave_enabled: false,
            autosave_interval_secs: 120,
            aurora_is_dark: false,
            ui_font_size: 18,
            aurora_color: "#112233".to_string(),
            aurora_blob_count: 4,
            aurora_schema: 2,
            ..easyscanlate_settings::Settings::default()
        }
    }

    /// Build the tab over a fresh entity seeded with \`sample\`. Returns the settings handle (for
    /// assertions) and the tab.
    fn setup<'a>(
        cx: &'a mut TestAppContext,
        sample: easyscanlate_settings::Settings,
    ) -> (
        Entity<SettingsState>,
        Entity<GeneralTab>,
        &'a mut VisualTestContext,
    ) {
        cx.update(easyscanlate_app_kit::init_app);
        let settings = cx.update(|cx| cx.new(|_| SettingsState::new(sample)));
        let settings_for_tab = settings.clone();
        let (tab, vcx) =
            cx.add_window_view(|window, cx| GeneralTab::new(window, cx, settings_for_tab));
        (settings, tab, vcx)
    }

    /// Restore the process-wide store the entity writes touched (SettingsState::update persists
    /// through it), so other tests in the binary see undisturbed settings.
    fn restore_store(
        cx: &mut VisualTestContext,
        settings: &Entity<SettingsState>,
        original: easyscanlate_settings::Settings,
    ) {
        settings.update(cx, |state, cx| {
            let _ = state.update(|s| *s = original, cx);
        });
    }

    fn stored(
        cx: &mut VisualTestContext,
        settings: &Entity<SettingsState>,
    ) -> easyscanlate_settings::Settings {
        settings.read_with(cx, |state, _cx| state.settings().clone())
    }

    fn revision(cx: &mut VisualTestContext, settings: &Entity<SettingsState>) -> u64 {
        settings.read_with(cx, |state, _cx| state.revision())
    }

    #[test]
    fn descriptors_cover_legacy_general_and_appearance_fields() {
        let ids: Vec<&str> = DESCRIPTORS.iter().map(|d| d.id).collect();
        #[allow(unused_mut)]
        let mut expected = vec![
            "auto_style_detect",
            "auto_sfx_filter",
            "auto_inpaint",
            "autosave_enabled",
            "autosave_interval_secs",
            "aurora_is_dark",
            "ui_font_size",
            "aurora_color",
            "aurora_blob_count",
            "aurora_schema",
        ];
        #[cfg(windows)]
        expected.push("background_style");
        assert_eq!(ids, expected);
        for descriptor in &DESCRIPTORS[..5] {
            assert_eq!(descriptor.tab, SettingsTab::General, "{}", descriptor.id);
        }
        for descriptor in &DESCRIPTORS[5..] {
            assert_eq!(descriptor.tab, SettingsTab::Appearance, "{}", descriptor.id);
        }

        // #302: descriptors are metadata only; the declared
        // bounds must match what the renderers and commit
        // handlers enforce (font NumberInput, autosave parser,
        // aurora blob picker).
        let by_id = |id: &str| DESCRIPTORS.iter().find(|d| d.id == id).unwrap();
        // #303: the three General booleans are independent
        // choices, so they declare the legacy checkbox kind.
        assert_eq!(
            by_id("auto_style_detect").control_kind,
            ControlKind::Checkbox
        );
        assert_eq!(by_id("auto_sfx_filter").control_kind, ControlKind::Checkbox);
        assert_eq!(
            by_id("autosave_enabled").control_kind,
            ControlKind::Checkbox
        );
        let font = by_id("ui_font_size");
        assert_eq!(font.control_kind, ControlKind::NumberInput);
        assert_eq!(
            font.validation,
            FieldValidation::Range {
                min: MIN_FONT_SIZE as f64,
                max: MAX_FONT_SIZE as f64,
            }
        );
        let autosave = by_id("autosave_interval_secs");
        assert_eq!(
            autosave.validation,
            FieldValidation::Range {
                min: AUTOSAVE_MIN_SECS as f64,
                max: AUTOSAVE_MAX_SECS as f64,
            }
        );
        let blobs = by_id("aurora_blob_count");
        assert_eq!(
            blobs.validation,
            FieldValidation::Range { min: 1.0, max: 5.0 }
        );
    }

    #[test]
    fn pure_commit_validation_matches_legacy_rules() {
        assert_eq!(parse_autosave_interval_secs("60"), Some(60));
        assert_eq!(parse_autosave_interval_secs(" 45 "), Some(45));
        assert_eq!(parse_autosave_interval_secs("1"), Some(15));
        assert_eq!(parse_autosave_interval_secs("9999"), Some(600));
        assert_eq!(parse_autosave_interval_secs("abc"), None);
        assert_eq!(parse_autosave_interval_secs(""), None);
        assert_eq!(parse_autosave_interval_secs("12.5"), None);

        assert_eq!(parse_font_size("8"), Some(8));
        assert_eq!(parse_font_size(" 24 "), Some(24));
        assert_eq!(parse_font_size("30"), Some(30));
        assert_eq!(parse_font_size("2"), Some(MIN_FONT_SIZE));
        assert_eq!(parse_font_size("99"), Some(MAX_FONT_SIZE));
        assert_eq!(parse_font_size("12.5"), Some(13));
        assert_eq!(parse_font_size("abc"), None);
        assert_eq!(parse_font_size(""), None);
        assert_eq!(parse_font_size("inf"), None);

        assert_eq!(
            normalized_aurora_color("#3b0600"),
            Some("#3b0600".to_string())
        );
        assert_eq!(
            normalized_aurora_color(" 3b0600 "),
            Some("3b0600".to_string())
        );
        assert_eq!(normalized_aurora_color("#xyz"), None);
        assert_eq!(normalized_aurora_color(""), None);
        assert_eq!(normalized_aurora_color("#12345"), None);

        assert_eq!(aurora_schema_label(0), "Vibrant");
        assert_eq!(aurora_schema_label(1), "Analogous");
        assert_eq!(aurora_schema_label(2), "Contrast");
        assert_eq!(aurora_schema_label(3), "Neon");
        assert_eq!(aurora_schema_label(5), "Analogous");
        assert_eq!(aurora_blob_label(1, 2), "Solid");
        assert_eq!(aurora_blob_label(3, 0), "3 · Vibrant");
        assert_eq!(aurora_blob_label(9, 1), "5 · Analogous");
    }

    #[gpui_kit::test]
    fn every_control_writes_through_the_settings_entity_once(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (settings, tab, vcx) = setup(cx, sample_settings());
        let mut expected_revision = 0u64;
        let mut check =
            |cx: &mut VisualTestContext,
             tab: &Entity<GeneralTab>,
             f: &dyn Fn(&mut GeneralTab, &mut Context<GeneralTab>) -> bool| {
                expected_revision += 1;
                assert!(tab.update(cx, |t, cx| f(t, cx)));
                assert_eq!(revision(cx, &settings), expected_revision);
                stored(cx, &settings)
            };

        let mut s = check(vcx, &tab, &|t, cx| t.set_auto_style_detect(true, cx));
        assert!(s.auto_style_detect);
        s = check(vcx, &tab, &|t, cx| t.set_auto_sfx_filter(true, cx));
        assert!(s.auto_sfx_filter);
        s = check(vcx, &tab, &|t, cx| t.set_auto_inpaint(true, cx));
        assert!(s.auto_inpaint);
        s = check(vcx, &tab, &|t, cx| t.set_autosave_enabled(true, cx));
        assert!(s.autosave_enabled);

        s = check(vcx, &tab, &|t, cx| t.set_theme_dark(true, cx));
        assert!(s.aurora_is_dark);
        s = check(vcx, &tab, &|t, cx| t.set_font_size(99, cx));
        assert_eq!(s.ui_font_size, MAX_FONT_SIZE);
        s = check(vcx, &tab, &|t, cx| t.set_font_size(2, cx));
        assert_eq!(s.ui_font_size, MIN_FONT_SIZE);
        s = check(vcx, &tab, &|t, cx| t.set_aurora_blob_count(9, cx));
        assert_eq!(s.aurora_blob_count, 5);
        s = check(vcx, &tab, &|t, cx| t.set_aurora_blob_count(0, cx));
        assert_eq!(s.aurora_blob_count, 1);
        s = check(vcx, &tab, &|t, cx| t.set_aurora_schema(7, cx));
        assert_eq!(s.aurora_schema, 3);

        // Mica exists only where DWM can draw it. Off Windows the
        // setter clamps back to Aurora and commits nothing.
        #[cfg(windows)]
        {
            s = check(vcx, &tab, &|t, cx| {
                t.set_background_style(BackgroundStyle::Mica, cx)
            });
            assert_eq!(s.background_style, BackgroundStyle::Mica);
            s = check(vcx, &tab, &|t, cx| {
                t.set_background_style(BackgroundStyle::Aurora, cx)
            });
            assert_eq!(s.background_style, BackgroundStyle::Aurora);
        }
        #[cfg(not(windows))]
        {
            assert!(tab.update(vcx, |t, cx| {
                t.set_background_style(BackgroundStyle::Mica, cx)
            }));
            assert_eq!(
                stored(vcx, &settings).background_style,
                BackgroundStyle::Aurora,
                "non-Windows builds must never persist a Mica background"
            );
        }

        restore_store(vcx, &settings, original);
    }

    #[gpui_kit::test]
    fn hex_and_autosave_inputs_commit_and_validate(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (settings, tab, vcx) = setup(cx, sample_settings());

        let hex_input = tab.read_with(vcx, |t, _cx| t.aurora_color_input().clone());
        vcx.update(|window, cx| {
            hex_input.update(cx, |state, cx| {
                state.set_value("#aabbcc".to_string(), window, cx)
            });
        });
        assert!(tab.update(vcx, |t, cx| t.commit_aurora_color_if_valid(cx)));
        assert_eq!(stored(vcx, &settings).aurora_color, "#aabbcc");

        vcx.update(|window, cx| {
            hex_input.update(cx, |state, cx| {
                state.set_value("not-a-color".to_string(), window, cx)
            });
        });
        assert!(!tab.update(vcx, |t, cx| t.commit_aurora_color(cx)));
        assert_eq!(stored(vcx, &settings).aurora_color, "#aabbcc");
        assert!(
            tab.read_with(vcx, |t, _cx| t.hex_error.clone())
                .is_some_and(|e| e.contains("hex color")),
            "invalid hex must surface an inline error"
        );

        let autosave_input = tab.read_with(vcx, |t, _cx| t.autosave_input().clone());
        vcx.update(|window, cx| {
            autosave_input.update(cx, |state, cx| {
                state.set_value("9999".to_string(), window, cx)
            });
        });
        assert!(tab.update(vcx, |t, cx| t.commit_autosave_if_valid(cx)));
        assert_eq!(stored(vcx, &settings).autosave_interval_secs, 600);

        vcx.update(|window, cx| {
            autosave_input.update(cx, |state, cx| state.set_value("".to_string(), window, cx));
        });
        assert!(!tab.update(vcx, |t, cx| t.commit_autosave_interval(cx)));
        assert_eq!(stored(vcx, &settings).autosave_interval_secs, 600);
        assert!(
            tab.read_with(vcx, |t, _cx| t.autosave_error.clone())
                .is_some_and(|e| e.contains("15 and 600")),
            "invalid interval must surface an inline error"
        );

        restore_store(vcx, &settings, original);
    }

    /// Appearance edits persist through the store and the shell's settings observer (the single
    /// theme-sync path,
    /// #91) applies them live -- no tab-side theme code.
    #[gpui_kit::test]
    fn appearance_edits_sync_theme_through_the_shell_observer(cx: &mut TestAppContext) {
        cx.update(easyscanlate_app_kit::init_app);
        let settings = cx.update(|cx| cx.new(|_| SettingsState::from_store()));
        let (tab, vcx) =
            cx.add_window_view(|window, cx| GeneralTab::new(window, cx, settings.clone()));
        let original = stored(vcx, &settings);

        let mut observer = SettingsObserver::new();
        let current_font = original.ui_font_size;
        let target_font = if current_font == 24 { 19 } else { 24 };
        let target_dark = !original.aurora_is_dark;

        assert!(tab.update(vcx, |t, cx| t.set_font_size(target_font, cx)));
        assert!(tab.update(vcx, |t, cx| t.set_theme_dark(target_dark, cx)));

        // Decode the observer snapshot from the tab's entity
        // value -- the same snapshot the shell observer derives
        // after a persisted edit. Decoding from the entity
        // (instead of polling the process-wide store) keeps
        // this assertion deterministic while sibling tests run
        // in parallel threads against that store.
        let snap_of = |s: &easyscanlate_settings::Settings| AuroraSettings {
            color: parse_hex_color(&s.aurora_color).unwrap_or(AuroraSettings::default().color),
            blob_count: s.aurora_blob_count.clamp(1, 5),
            is_dark: s.aurora_is_dark,
            schema: AuroraSchema::from_index(s.aurora_schema),
            background_style: s.background_style.effective(),
            ui_font_size: s.ui_font_size,
        };
        let edited = stored(vcx, &settings);
        let snap = snap_of(&edited);
        vcx.update(|_window, cx| {
            assert!(
                observer.sync_with(cx, &snap),
                "the tab edit must be applied by the shell observer"
            );
            let theme = gpui_kit::component::Theme::global(cx);
            assert_eq!(theme.font_size, gpui_kit::px(target_font as f32));
            assert_eq!(theme.mode.is_dark(), target_dark);
            assert!(
                !observer.sync_with(cx, &snap),
                "an unchanged snapshot must be a no-op"
            );
        });

        assert!(tab.update(vcx, |t, cx| t.set_font_size(original.ui_font_size, cx)));
        assert!(tab.update(vcx, |t, cx| t.set_theme_dark(original.aurora_is_dark, cx)));
        let restored = stored(vcx, &settings);
        let snap_restored = snap_of(&restored);
        vcx.update(|_window, cx| {
            observer.sync_with(cx, &snap_restored);
        });
    }

    /// End-to-end wiring smoke: clicking the autosave checkbox (rendered through the real listener)
    /// flips the persisted value; section switching only shows the two owned sections.
    #[gpui_kit::test]
    fn autosave_checkbox_click_and_section_switch(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (settings, tab, vcx) = setup(cx, sample_settings());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            tab.read_with(vcx, |t, _cx| t.section()),
            SettingsTab::General
        );

        let bounds = vcx
            .debug_bounds("general-autosave-enabled")
            .expect("autosave checkbox is drawn");
        // The wrapper row spans the card; click near its start
        // edge, where the checkbox indicator itself is.
        let click_point =
            gpui_kit::Point::new(bounds.origin.x + gpui_kit::px(12.), bounds.center().y);
        vcx.simulate_mouse_down(click_point, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(click_point, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            stored(vcx, &settings).autosave_enabled,
            "clicking the switch must persist the new value"
        );

        assert!(tab.update(vcx, |t, cx| {
            t.show(SettingsTab::Appearance, cx);
            true
        }));
        let _ = tab.update(vcx, |t, cx| t.show(SettingsTab::Ocr, cx));
        assert_eq!(
            tab.read_with(vcx, |t, _cx| t.section()),
            SettingsTab::Appearance
        );
        vcx.update(|window, cx| window.render_frame(cx));

        restore_store(vcx, &settings, original);
    }

    /// ST-14: the Appearance controls use the legacy control language -- an equal-width segmented
    /// Light/Dark pill instead of a radio pair, and a typed/stepped UI-font-size NumberInput over
    /// 8..=30 instead of a slider.
    #[gpui_kit::test]
    fn appearance_uses_segmented_theme_pill_and_font_size_number_input(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (settings, tab, vcx) = setup(cx, sample_settings());
        assert!(tab.update(vcx, |t, cx| {
            t.show(SettingsTab::Appearance, cx);
            true
        }));
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| window.render_frame(cx));

        // The background-material row exists only on Windows: elsewhere
        // Aurora is the only renderer, so there is no Mica setting at all.
        #[cfg(not(windows))]
        assert!(
            vcx.debug_bounds("general-background-mica").is_none(),
            "the Mica setting must not be rendered off Windows"
        );

        // Equal-width segments on one row (legacy
        // segmented_group), not two radio circles.
        let light = vcx
            .debug_bounds("general-theme-light")
            .expect("the Light segment is drawn");
        let dark = vcx
            .debug_bounds("general-theme-dark")
            .expect("the Dark segment is drawn");
        let width_delta = (f32::from(light.size.width) - f32::from(dark.size.width)).abs();
        assert!(
            width_delta < 0.5,
            "the theme pill shares its row equally: {width_delta}"
        );
        assert_eq!(
            f32::from(light.origin.y),
            f32::from(dark.origin.y),
            "both segments sit on the same row"
        );

        // Clicking a segment writes the persisted theme mode.
        let dark_center = dark.center();
        vcx.simulate_mouse_down(dark_center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(dark_center, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            stored(vcx, &settings).aurora_is_dark,
            "the Dark segment persists the theme mode"
        );

        let light_center = light.center();
        vcx.simulate_mouse_down(light_center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(light_center, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            !stored(vcx, &settings).aurora_is_dark,
            "the Light segment persists the theme mode"
        );

        // The font size is a NumberInput seeded from the stored
        // value; typed text commits through the same clamp the
        // legacy widget enforced.
        let input = tab.read_with(vcx, |t, _cx| t.font_size_input().clone());
        assert_eq!(input.read_with(vcx, |state, _cx| state.value()), "18");
        let set_text = |vcx: &mut VisualTestContext, text: &str| {
            let text = text.to_string();
            vcx.update(|window, cx| {
                input.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
            });
        };

        set_text(vcx, "24");
        assert!(tab.update(vcx, |t, cx| t.commit_font_size_if_valid(cx)));
        assert_eq!(stored(vcx, &settings).ui_font_size, 24);

        set_text(vcx, "99");
        assert!(tab.update(vcx, |t, cx| t.commit_font_size_if_valid(cx)));
        assert_eq!(
            stored(vcx, &settings).ui_font_size,
            MAX_FONT_SIZE,
            "out-of-range typed values clamp like the legacy range"
        );

        // The NumberInput mask rejects free text, so an empty
        // field is the invalid state the commit path sees.
        set_text(vcx, "");
        assert!(!tab.update(vcx, |t, cx| t.commit_font_size_if_valid(cx)));
        assert_eq!(
            stored(vcx, &settings).ui_font_size,
            MAX_FONT_SIZE,
            "invalid text keeps the stored size"
        );

        restore_store(vcx, &settings, original);
    }

    /// ST-11: the Appearance wheel is a live picker. A press and drag write the color under the
    /// pointer through the tab's settings funnel, and the retained hex field follows every pick.
    #[gpui_kit::test]
    fn aurora_wheel_press_and_drag_pick_visible_colors(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (settings, tab, vcx) = setup(cx, sample_settings());
        assert!(tab.update(vcx, |t, cx| {
            t.show(SettingsTab::Appearance, cx);
            true
        }));
        vcx.update(|window, cx| window.render_frame(cx));

        let bounds = vcx
            .debug_bounds("general-aurora-wheel")
            .expect("the Appearance hue wheel is drawn");
        let size = f32::from(bounds.size.width);
        assert!(size > 0.0);
        assert_eq!(
            size,
            f32::from(bounds.size.height),
            "the legacy wheel is square"
        );
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        assert!(
            (size - rem * 180.0 / 12.0).abs() < 0.5,
            "the wheel scales with the UI font: {size} at rem {rem}"
        );

        let point_at = |x: f32, y: f32| {
            gpui_kit::Point::new(
                bounds.origin.x + gpui_kit::px(x),
                bounds.origin.y + gpui_kit::px(y),
            )
        };
        let expected_at = |point: gpui_kit::Point<gpui_kit::Pixels>| {
            aurora_wheel::wheel_color_at(
                f32::from(point.x - bounds.origin.x),
                f32::from(point.y - bounds.origin.y),
                size,
                false,
            )
        };
        let hex = |rgba: [u8; 4]| format!("#{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2]);

        // Press near the top: the wheel's red hue.
        let top = point_at(size / 2.0, 8.0);
        let expected = hex(expected_at(top));
        assert_ne!(expected, "#112233");
        vcx.simulate_mouse_down(top, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(stored(vcx, &settings).aurora_color, expected);
        assert_eq!(
            tab.read_with(vcx, |t, cx| t.aurora_color_input().read(cx).value()),
            expected,
            "the retained hex field shows the wheel's pick"
        );

        // Drag to the right edge: the iced canvas's violet
        // hue. The live pick persists again without a new
        // press.
        let right = point_at(size - 8.0, size / 2.0);
        let dragged = hex(expected_at(right));
        assert_ne!(dragged, expected);
        vcx.simulate_mouse_move(right, Some(MouseButton::Left), Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(stored(vcx, &settings).aurora_color, dragged);
        assert_eq!(
            tab.read_with(vcx, |t, cx| t.aurora_color_input().read(cx).value()),
            dragged,
            "the hex field follows the drag"
        );
        vcx.simulate_mouse_up(right, MouseButton::Left, Modifiers::default());

        // After release a move no longer picks.
        vcx.simulate_mouse_move(top, Some(MouseButton::Left), Modifiers::default());
        assert_eq!(stored(vcx, &settings).aurora_color, dragged);

        restore_store(vcx, &settings, original);
    }

    /// ST-13: the Setup Wizard card's module-level search hook covers Iced's `matches_any`
    /// keywords, so the card stays reachable from global search.
    #[test]
    fn setup_wizard_extra_search_covers_legacy_keywords() {
        for query in [
            "onboarding",
            "setup",
            "wizard",
            "replay",
            "general",
            "Wizard",
        ] {
            assert!(extra_search_matches(query), "{query} must find the card");
        }
        assert!(
            extra_search_matches("   "),
            "a blank query matches everything"
        );
        assert!(!extra_search_matches("ocr"));
    }

    /// ST-13: the Setup Wizard card returns to General, follows the legacy search keywords, and its
    /// button resets the stored completion flag and asks the owner to replay.
    #[gpui_kit::test]
    fn setup_wizard_card_resets_completion_and_requests_replay(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        let original = easyscanlate_settings::get(|s| s.clone());
        let mut sample = sample_settings();
        sample.onboarding_completed = true;
        sample.onboarding_version = easyscanlate_settings::CURRENT_ONBOARDING_VERSION;
        let (settings, tab, vcx) = setup(cx, sample);

        let replays = Rc::new(Cell::new(0usize));
        let counter = replays.clone();
        let _subscription = vcx.update(|_window, cx| {
            cx.subscribe(&tab, move |_, _event: &GeneralTabEvent, _| {
                counter.set(counter.get() + 1);
            })
        });

        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(SETUP_WIZARD_CARD_SELECTOR).is_some(),
            "the Setup Wizard card draws on General"
        );

        // Legacy matches_any keywords keep the card searchable;
        // an unrelated query filters it out.
        tab.update(vcx, |tab, _cx| {
            tab.set_search_filter(Some("wizard".to_string()));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(SETUP_WIZARD_CARD_SELECTOR).is_some(),
            "the card matches its legacy search keywords"
        );
        tab.update(vcx, |tab, _cx| {
            tab.set_search_filter(Some("ocr".to_string()));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(SETUP_WIZARD_CARD_SELECTOR).is_none());

        tab.update(vcx, |tab, _cx| tab.set_search_filter(None));
        vcx.update(|window, cx| window.render_frame(cx));
        let bounds = vcx
            .debug_bounds(SETUP_WIZARD_BUTTON_SELECTOR)
            .expect("Start setup again is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));

        let stored = stored(vcx, &settings);
        assert!(
            !stored.onboarding_completed,
            "the card resets the completion flag"
        );
        assert_eq!(
            stored.onboarding_version, 0,
            "legacy reset_onboarding clears the stored version"
        );
        assert_eq!(
            replays.get(),
            1,
            "the owner is asked to replay exactly once"
        );

        restore_store(vcx, &settings, original);
    }
}
