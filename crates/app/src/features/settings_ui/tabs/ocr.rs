//! OCR settings tab (issue #112, plan sections 8.5 and 10.3).
//!
//! Serves the OCR navigation tab. This replaces the #110
//! stub with the real controls for every OCR setting in
//! the legacy Iced OCR card (ui/src/settings.rs
//! 'ocr_tab_filtered'/'ocr_cards'), in legacy order:
//!
//! | Legacy label | Settings field | Control |
//! | --- | --- | --- |
//! | Language | 'ocr_language' | Select |
//! | Detection workers | 'ocr_workers' | NumberInput |
//! | Min confidence | 'ocr_text_score' | NumberInput |
//! | Min text height | 'ocr_min_text_height' | NumberInput |
//! | Max text height | 'ocr_max_text_height' | NumberInput |
//! | Merge threshold | 'ocr_merge_threshold' | NumberInput |
//! | Max side length | 'ocr_max_side_len' | NumberInput |
//!
//! Parity notes (checked against the settings crate and
//! the legacy card; there are no other OCR fields):
//!
//! - No provider/model, preprocessing toggle, or switch
//!   fields exist in the legacy OCR card or in 'Settings'
//!   for OCR -- language selects the recognition model
//!   family internally (Korean dedicated model vs shared
//!   multilingual PP-OCRv6 for Chinese/Japanese), and
//!   model management is #117, not this tab. Nothing is
//!   invented here for those scope words.
//! - The six numeric settings are persisted as raw
//!   strings ('Settings' docs: half-typed values survive
//!   editing). Per plan section 10.3 the NumberInput
//!   component state holds the in-progress text instead,
//!   and this tab parses on commit. The stored strings
//!   stay strings, so defaults and values persisted by
//!   the legacy UI round-trip through the engine parsers
//!   exactly as before.
//! - Defaults (Settings::default): language Korean,
//!   workers "2", text score "0.7", min height "10", max
//!   height "100", merge "0.5", max side "2000". The
//!   engine-parser fallbacks for unparseable stored
//!   strings differ for two fields and are pinned in
//!   tests: text score falls back to 0.5 (not the 0.7
//!   default) and merge to 0.4 (not 0.5).
//!
//! Commit semantics (Blur or Enter in a number field;
//! Confirm for the language select):
//!
//! - Parse with the same types as the legacy engine
//!   parsers (usize workers, f32 score/heights/merge,
//!   u32 max side), trimmed.
//! - Clamp to the documented/engine bounds the parsers
//!   already apply: workers >= 1 ('.max(1)' at use),
//!   heights >= 0 (bbox filter), merge 0.0..=2.0
//!   ('MergeConfig::from_threshold' clamp), text score
//!   0.0..=1.0 (the range documented on the settings
//!   field and in the legacy helper text). Unbounded
//!   above otherwise; no tighter invented ranges.
//! - Persist the canonical string through the
//!   shell-owned 'Entity<SettingsState>' exactly once
//!   per changed commit ('SettingsState::update'
//!   writes through the store, bumps the revision, and
//!   notifies/emits once; #119 later formalizes this
//!   local write path). A commit that changes nothing
//!   writes nothing and notifies nothing.
//! - Unparseable text (empty mid-edit, "2.5" for
//!   workers, a non-finite float) writes nothing and
//!   reverts the field display to the persisted value.
//!   Legacy wrote every keystroke raw and let the
//!   engine fall back at OCR start; the visible revert
//!   is the deliberate plan-section-10.3 deviation.
//!
//! Build feature gate (ST-16, #446): the tab asks the
//! shared availability matrix (#267) whether this build
//! links the OCR subsystem. With the `ocr` feature off
//! (crates/app/Cargo.toml) -- the `test-ui` lean build --
//! it renders the legacy card header/helper instead of
//! the live fields: title "OCR Engine", subtitle "Not
//! available in this build", and "This build was made
//! without OCR support, so these settings are
//! unavailable." The switch is the same FeatureSet the
//! project commands gate on, not a second cfg check.
//!
//! Ownership: 'OcrTab' is a retained entity owned by
//! 'SettingsView' (constructed once there, like the
//! search input and the New Project series picker), so
//! the six 'InputState's and the 'SelectState' are
//! created exactly once in 'new' from the persisted
//! snapshot and survive re-renders, tab switches, and
//! dialog reopen cycles. It holds only a clone of the
//! shell-owned settings handle (ADR-0001 D7); it never
//! reads the static store directly and never starts
//! OCR. Its descriptors below are search metadata only
//! (#302); the controls read and commit the persisted
//! strings through the entity's parsers.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, InputState, NumberInput};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Rems, SharedString, Styled as _, Subscription, Window,
    div, px,
};

use easyscanlate_settings::{OcrLanguage, Settings};

use crate::features::project::runs::availability::{FeatureSet, Subsystem, availability};
use crate::settings_state::SettingsState;

use super::super::card::{card, plain_separator};
use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches,
};
use crate::shell::theme::{TEXT_LABEL, design_rems};

/// Tab heading (legacy card header).
pub(crate) const TAB_TITLE: &str = "OCR";
/// Card subtitle (legacy wording): edits apply on the
/// next OCR run, never mid-run.
pub(crate) const TAB_SUBTITLE: &str = "Applies the next time you run OCR";
/// Card subtitle in a build without the `ocr` feature
/// (legacy `#[cfg(not(feature = "ocr"))]` card).
pub(crate) const UNAVAILABLE_SUBTITLE: &str = "Not available in this build";
/// Helper line in a build without the `ocr` feature
/// (legacy wording verbatim).
pub(crate) const UNAVAILABLE_HELPER: &str =
    "This build was made without OCR support, so these settings are unavailable.";
/// Debug selector for the unavailable helper line.
pub(crate) const UNAVAILABLE_HELPER_SELECTOR: &str = "ocr-unavailable-helper";

/// Width of the number/select controls (legacy fixed
/// 80px text fields were narrow; the GPUI controls get
/// a readable column). A named constant like the
/// settings dialog sizes in view.rs.
const CONTROL_WIDTH: Pixels = px(176.);
/// Legacy fixed 160px label column (`field_row`,
/// ui/src/settings.rs:408-416); design rems so the
/// column scales with `ui_font_size`.
const LABEL_WIDTH: Rems = design_rems(160.);
/// Legacy 8px gap between the label column and the
/// control (`row.spacing(scale::s(8.0))`).
const ROW_GAP: Rems = design_rems(8.);

/// Recognition languages in legacy pick-list order.
const LANGUAGES: [OcrLanguage; 3] = [
    OcrLanguage::Korean,
    OcrLanguage::Chinese,
    OcrLanguage::Japanese,
];

/// One language dropdown option, mirroring the legacy
/// 'OcrLanguage' pick list. A local wrapper because the
/// orphan rules bar implementing the kit's
/// 'SearchableListItem' for the settings crate's enum
/// (series-picker precedent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OcrLanguageOption {
    language: OcrLanguage,
}

impl SearchableListItem for OcrLanguageOption {
    type Value = OcrLanguage;

    fn title(&self) -> SharedString {
        SharedString::from(self.language.to_string())
    }

    fn value(&self) -> &OcrLanguage {
        &self.language
    }
}

/// The language select's state type.
type LanguageSelectState = SelectState<SearchableVec<OcrLanguageOption>>;

/// Dropdown row for 'language' in 'LANGUAGES'.
fn language_row(language: OcrLanguage) -> usize {
    match language {
        OcrLanguage::Korean => 0,
        OcrLanguage::Chinese => 1,
        OcrLanguage::Japanese => 2,
    }
}

/// The six numeric OCR fields. The persisted
/// representation stays the raw settings string; this
/// enum is only the tab-local dispatch for reading,
/// writing, stepping, and bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumberField {
    /// 'ocr_workers' (usize at use, max(1)).
    Workers,
    /// 'ocr_text_score' (f32 at use, documented 0.0..=1.0).
    TextScore,
    /// 'ocr_min_text_height' (f32 at use, >= 0).
    MinTextHeight,
    /// 'ocr_max_text_height' (f32 at use, >= 0).
    MaxTextHeight,
    /// 'ocr_merge_threshold' (f32 at use, clamped 0.0..=2.0).
    MergeThreshold,
    /// 'ocr_max_side_len' (u32 at use).
    MaxSideLength,
}

impl NumberField {
    /// Every numeric field, in legacy card order.
    const ALL: [Self; 6] = [
        Self::Workers,
        Self::TextScore,
        Self::MinTextHeight,
        Self::MaxTextHeight,
        Self::MergeThreshold,
        Self::MaxSideLength,
    ];

    /// The registry descriptor id this control edits
    /// (search-filter gating, #355).
    fn descriptor_id(self) -> &'static str {
        match self {
            Self::Workers => "ocr_workers",
            Self::TextScore => "ocr_text_score",
            Self::MinTextHeight => "ocr_min_text_height",
            Self::MaxTextHeight => "ocr_max_text_height",
            Self::MergeThreshold => "ocr_merge_threshold",
            Self::MaxSideLength => "ocr_max_side_len",
        }
    }

    /// The persisted raw string for this field.
    fn persisted(self, settings: &Settings) -> &str {
        match self {
            Self::Workers => &settings.ocr_workers,
            Self::TextScore => &settings.ocr_text_score,
            Self::MinTextHeight => &settings.ocr_min_text_height,
            Self::MaxTextHeight => &settings.ocr_max_text_height,
            Self::MergeThreshold => &settings.ocr_merge_threshold,
            Self::MaxSideLength => &settings.ocr_max_side_len,
        }
    }

    /// Replace the persisted raw string for this field.
    fn set_persisted(self, settings: &mut Settings, value: String) {
        match self {
            Self::Workers => settings.ocr_workers = value,
            Self::TextScore => settings.ocr_text_score = value,
            Self::MinTextHeight => settings.ocr_min_text_height = value,
            Self::MaxTextHeight => settings.ocr_max_text_height = value,
            Self::MergeThreshold => settings.ocr_merge_threshold = value,
            Self::MaxSideLength => settings.ocr_max_side_len = value,
        }
    }

    /// Legacy placeholder text (the settings default for
    /// the field; pinned against 'Settings::default()'
    /// by the descriptor tests).
    fn placeholder(self) -> &'static str {
        match self {
            Self::Workers => "2",
            Self::TextScore => "0.7",
            Self::MinTextHeight => "10",
            Self::MaxTextHeight => "100",
            Self::MergeThreshold => "0.5",
            Self::MaxSideLength => "2000",
        }
    }

    /// Stepper increment for the NumberInput buttons and
    /// arrow keys. Legacy text fields had no stepper;
    /// these are the smallest useful UI steps per kind.
    fn step(self) -> f64 {
        match self {
            Self::Workers | Self::MinTextHeight | Self::MaxTextHeight => 1.0,
            Self::TextScore => 0.05,
            Self::MergeThreshold => 0.1,
            Self::MaxSideLength => 100.0,
        }
    }

    /// Lower commit/step bound (see module docs), if any.
    fn min(self) -> Option<f64> {
        match self {
            Self::Workers => Some(1.0),
            Self::TextScore
            | Self::MinTextHeight
            | Self::MaxTextHeight
            | Self::MergeThreshold
            | Self::MaxSideLength => Some(0.0),
        }
    }

    /// Upper commit/step bound (documented ranges only),
    /// if any.
    fn max(self) -> Option<f64> {
        match self {
            Self::Workers
            | Self::MinTextHeight
            | Self::MaxTextHeight
            | Self::MaxSideLength => None,
            Self::TextScore => Some(1.0),
            Self::MergeThreshold => Some(2.0),
        }
    }
}

/// Parse-on-commit for one numeric field: the trimmed
/// text parsed with the legacy engine type and clamped
/// to the field bounds, returned as the canonical
/// string to persist. 'None' means unparseable (or
/// non-finite): the caller writes nothing and reverts
/// the display to the persisted value.
fn resolve_commit(field: NumberField, raw: &str) -> Option<String> {
    let text = raw.trim();
    match field {
        NumberField::Workers => text
            .parse::<usize>()
            .ok()
            .map(|workers| workers.max(1).to_string()),
        NumberField::TextScore => parse_finite(text)
            .map(|score| score.clamp(0.0, 1.0).to_string()),
        NumberField::MinTextHeight | NumberField::MaxTextHeight => {
            parse_finite(text).map(|height| height.max(0.0).to_string())
        }
        NumberField::MergeThreshold => {
            parse_finite(text).map(|threshold| threshold.clamp(0.0, 2.0).to_string())
        }
        NumberField::MaxSideLength => {
            text.parse::<u32>().ok().map(|side| side.to_string())
        }
    }
}

/// Parse a finite f32 (legacy float fields). Rejects
/// "inf"/"NaN" spellings the parser would otherwise
/// accept: the merge parser treats non-finite as its
/// fallback and the other parsers would propagate it.
fn parse_finite(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|value| value.is_finite())
}

/// Field descriptors owned by this tab, in legacy card
/// order. Keyword lists carry the legacy
/// 'matches_any' search terms verbatim (plus the field
/// ids and labels, which the registry matches too).
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "ocr_language",
        label: "Language",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "language", "korean", "chinese", "japanese", "recognition", "engine"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "ocr_workers",
        label: "Detection workers",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "workers", "parallel", "detection", "engine"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 1.0, max: f64::INFINITY },
    },
    FieldDescriptor {
        id: "ocr_text_score",
        label: "Min confidence",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "tuning", "confidence", "recognition", "score", "threshold"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 1.0 },
    },
    FieldDescriptor {
        id: "ocr_min_text_height",
        label: "Min text height",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "height", "bbox", "minimum", "min", "text"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: f64::INFINITY },
    },
    FieldDescriptor {
        id: "ocr_max_text_height",
        label: "Max text height",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "height", "bbox", "maximum", "max", "text"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: f64::INFINITY },
    },
    FieldDescriptor {
        id: "ocr_merge_threshold",
        label: "Merge threshold",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "merge", "distance", "threshold", "gap"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 2.0 },
    },
    FieldDescriptor {
        id: "ocr_max_side_len",
        label: "Max side length",
        tab: SettingsTab::Ocr,
        keywords: &["ocr", "side", "len", "max", "resize", "length", "image"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: f64::INFINITY },
    },
];

/// Create one numeric field's retained InputState,
/// seeded with its persisted string and configured
/// with the field stepper/bounds.
fn number_input(
    window: &mut Window,
    cx: &mut Context<OcrTab>,
    field: NumberField,
    persisted: &str,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut state = InputState::new(window, cx)
            .default_value(persisted.to_string())
            .placeholder(field.placeholder())
            .step(field.step());
        if let Some(min) = field.min() {
            state = state.min(min);
        }
        if let Some(max) = field.max() {
            state = state.max(max);
        }
        state
    })
}

/// Retained OCR tab entity: the language select, the
/// six number inputs, and the settings handle they
/// commit through. Created once by 'SettingsView';
/// rendering only reads the handles.
pub(crate) struct OcrTab {
    settings: Entity<SettingsState>,
    /// This build's subsystem switches (#267). With `ocr`
    /// off the render is the legacy "Not available in this
    /// build" card, not the live fields (ST-16).
    features: FeatureSet,
    /// Global-search filter (#355); `None` renders the full
    /// tab body, `Some(query)` only the matching rows.
    search_filter: Option<String>,
    language: Entity<LanguageSelectState>,
    workers: Entity<InputState>,
    text_score: Entity<InputState>,
    min_text_height: Entity<InputState>,
    max_text_height: Entity<InputState>,
    merge_threshold: Entity<InputState>,
    max_side_length: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl OcrTab {
    /// Create the tab once, seeding every control from
    /// the current persisted settings snapshot (the
    /// shell-owned entity is the only settings source).
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let snapshot = settings.read(cx).settings().clone();
        let language = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    LANGUAGES
                        .into_iter()
                        .map(|language| OcrLanguageOption { language })
                        .collect::<Vec<OcrLanguageOption>>(),
                ),
                Some(IndexPath::new(language_row(snapshot.ocr_language))),
                window,
                cx,
            )
        });
        let workers = number_input(window, cx, NumberField::Workers, &snapshot.ocr_workers);
        let text_score = number_input(
            window,
            cx,
            NumberField::TextScore,
            &snapshot.ocr_text_score,
        );
        let min_text_height = number_input(
            window,
            cx,
            NumberField::MinTextHeight,
            &snapshot.ocr_min_text_height,
        );
        let max_text_height = number_input(
            window,
            cx,
            NumberField::MaxTextHeight,
            &snapshot.ocr_max_text_height,
        );
        let merge_threshold = number_input(
            window,
            cx,
            NumberField::MergeThreshold,
            &snapshot.ocr_merge_threshold,
        );
        let max_side_length = number_input(
            window,
            cx,
            NumberField::MaxSideLength,
            &snapshot.ocr_max_side_len,
        );

        let mut subscriptions = Vec::with_capacity(7);
        subscriptions.push(cx.subscribe_in(
            &language,
            window,
            |this, _state, event: &SelectEvent<SearchableVec<OcrLanguageOption>>, window, cx| {
                let SelectEvent::Confirm(value) = event;
                if let Some(language) = value {
                    this.select_language(*language, window, cx);
                }
            },
        ));
        for field in NumberField::ALL {
            let input = match field {
                NumberField::Workers => workers.clone(),
                NumberField::TextScore => text_score.clone(),
                NumberField::MinTextHeight => min_text_height.clone(),
                NumberField::MaxTextHeight => max_text_height.clone(),
                NumberField::MergeThreshold => merge_threshold.clone(),
                NumberField::MaxSideLength => max_side_length.clone(),
            };
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, _state, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        this.commit_field(field, window, cx);
                    }
                },
            ));
        }

        Self {
            settings,
            features: FeatureSet::current(),
            search_filter: None,
            language,
            workers,
            text_score,
            min_text_height,
            max_text_height,
            merge_threshold,
            max_side_length,
            _subscriptions: subscriptions,
        }
    }

    /// The shell-owned settings entity this tab commits
    /// through.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// Apply the global-search filter (#355) before a render.
    /// Notify-free by design: the owning SettingsView renders
    /// this entity in the same frame.
    pub(crate) fn set_search_filter(&mut self, query: Option<String>) {
        self.search_filter = query;
    }

    /// Replace the build switches. Production never calls
    /// this (features are compile-time); tests use it to
    /// render the `test-ui` lean build's unavailable card
    /// in the default-feature CI run.
    #[cfg(test)]
    pub(crate) fn set_features(&mut self, features: FeatureSet, cx: &mut Context<Self>) {
        self.features = features;
        cx.notify();
    }

    /// Whether the field `id` survives the active search
    /// filter; without one every row stays visible.
    fn search_matches(&self, id: &str) -> bool {
        match &self.search_filter {
            Some(query) => any_field_matches(&[id], query),
            None => true,
        }
    }

    /// The retained language select state handle.
    #[cfg(test)]
    pub(crate) fn language_state(&self) -> &Entity<LanguageSelectState> {
        &self.language
    }

    /// The retained number input handle for 'field'.
    pub(crate) fn input_for(&self, field: NumberField) -> &Entity<InputState> {
        match field {
            NumberField::Workers => &self.workers,
            NumberField::TextScore => &self.text_score,
            NumberField::MinTextHeight => &self.min_text_height,
            NumberField::MaxTextHeight => &self.max_text_height,
            NumberField::MergeThreshold => &self.merge_threshold,
            NumberField::MaxSideLength => &self.max_side_length,
        }
    }

    /// The currently persisted raw string for 'field',
    /// read fresh from the settings entity at commit
    /// time (never a construction-time copy).
    fn persisted_number(&self, cx: &App, field: NumberField) -> String {
        field.persisted(self.settings.read(cx).settings()).to_string()
    }

    /// Write one numeric field through the settings
    /// entity (persist, revision bump, one notify/emit
    /// inside 'SettingsState::update').
    fn write_number(
        &self,
        cx: &mut Context<Self>,
        field: NumberField,
        value: String,
    ) -> Result<(), String> {
        self.settings
            .update(cx, |state, cx| state.update(|s| field.set_persisted(s, value), cx))
    }

    /// Set a number input's text without committing.
    /// The resulting Change event is ignored by the
    /// commit subscription (commits happen on
    /// Blur/Enter only), so this cannot loop.
    fn set_input_text(
        &self,
        input: &Entity<InputState>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.to_string();
        input.update(cx, |state, cx| state.set_value(text, window, cx));
    }

    /// Commit one numeric field (Blur/Enter handler and
    /// the test seam): parse and clamp the in-progress
    /// text, persist a changed value exactly once, and
    /// normalize the display to the canonical (or, when
    /// unparseable, reverted persisted) string.
    pub(crate) fn commit_field(
        &mut self,
        field: NumberField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.input_for(field).clone();
        let raw = input.read(cx).value().to_string();
        let persisted = self.persisted_number(cx, field);
        match resolve_commit(field, &raw) {
            Some(canonical) if canonical != persisted => {
                if self.write_number(cx, field, canonical.clone()).is_ok() {
                    self.set_input_text(&input, &canonical, window, cx);
                } else {
                    // Persist failed: the entity value is
                    // unchanged, so revert the display.
                    self.set_input_text(&input, &persisted, window, cx);
                }
                cx.notify();
            }
            Some(_) => {
                // Same effective value (e.g. "0.70" over
                // persisted "0.7"): no write, no notify;
                // only normalize a cosmetically
                // different display.
                if raw.trim() != persisted {
                    self.set_input_text(&input, &persisted, window, cx);
                    cx.notify();
                }
            }
            None => {
                // Unparseable: write nothing, revert.
                self.set_input_text(&input, &persisted, window, cx);
                cx.notify();
            }
        }
    }

    /// Select a recognition language (Confirm handler
    /// and the test seam): sync the select, then persist
    /// through the settings entity exactly once when
    /// the value actually changes.
    pub(crate) fn select_language(
        &mut self,
        language: OcrLanguage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.read(cx).settings().ocr_language;
        self.language
            .update(cx, |state, cx| state.set_selected_value(&language, window, cx));
        if language == current {
            return;
        }
        let written = self.settings.update(cx, |state, cx| {
            state.update(|s| s.ocr_language = language, cx)
        });
        if written.is_err() {
            // Persist failed: entity unchanged, so put
            // the select back on the persisted value.
            self.language
                .update(cx, |state, cx| state.set_selected_value(&current, window, cx));
        }
    }

    /// Language row: the legacy 160px label column, then
    /// the select, with the helper line underneath (ST-16).
    fn render_language_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        field_row(
            "ocr_language",
            "Language",
            Select::new(&self.language)
                .small()
                .accessibility_label("Language"),
            "Korean uses its dedicated model; Chinese and Japanese share the multilingual PP-OCRv6 model.",
            cx,
        )
    }

    /// One numeric row: label + helper (legacy copy)
    /// with the NumberInput on the right.
    fn render_number_row(
        &self,
        field: NumberField,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (label, helper) = match field {
            NumberField::Workers => (
                "Detection workers",
                "How many regions we detect at once. 2 works fine even on a slow laptop.",
            ),
            NumberField::TextScore => (
                "Min confidence",
                "How sure OCR must be to keep a line (0.0\u{2013}1.0). Lower keeps more lines, including faint ones.",
            ),
            NumberField::MinTextHeight => (
                "Min text height",
                "Ignores text boxes shorter than this (in pixels).",
            ),
            NumberField::MaxTextHeight => (
                "Max text height",
                "Ignores text boxes taller than this (in pixels).",
            ),
            NumberField::MergeThreshold => (
                "Merge threshold",
                "How big a gap still counts as the same line, as a fraction of its height (0.5 = 50%).",
            ),
            NumberField::MaxSideLength => (
                "Max side length",
                "Images with a side longer than this (in pixels) are scaled down first. Larger values keep more detail but use more memory.",
            ),
        };
        field_row(
            field.descriptor_id(),
            label,
            NumberInput::new(self.input_for(field))
                .small()
                .accessibility_label(label),
            helper,
            cx,
        )
    }
}

/// One legacy form row (`field_row`, ui/src/settings.rs:408-416):
/// a fixed 160px label column, the control immediately after it
/// with the legacy 8px gap, and the 11px helper line underneath.
/// The pre-ST-16 row pushed the control to the far right with
/// `flex_1`; the aligned label/control spine is what the Iced
/// card drew (ST-16; the cross-tab type pass is ST-08).
fn field_row(
    id: &'static str,
    label: &'static str,
    control: impl IntoElement,
    helper: &'static str,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let row_selector = format!("{id}-row");
    let label_selector = format!("{id}-label");
    let control_selector = format!("{id}-control");
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap(ROW_GAP)
                .debug_selector(move || row_selector.clone())
                .child(
                    div()
                        .flex_shrink_0()
                        .w(LABEL_WIDTH)
                        .debug_selector(move || label_selector.clone())
                        .child(label),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w(CONTROL_WIDTH)
                        .debug_selector(move || control_selector.clone())
                        .child(control),
                ),
        )
        .child(div().text_size(TEXT_LABEL).text_color(muted).child(helper))
}

impl Render for OcrTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let searching = self.search_filter.is_some();
        let mut body = div().flex().flex_col().gap_4();
        if !searching {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().child(TAB_TITLE))
                    .child(div().text_size(TEXT_LABEL).text_color(muted).child(TAB_SUBTITLE)),
            );
        }
        // ST-16: the legacy `#[cfg(not(feature = "ocr"))]` card.
        // A build without the OCR subsystem (the lean `test-ui`
        // build) reports it through the shared availability matrix
        // and draws the header/helper instead of dead controls.
        if !availability(self.features, Subsystem::Ocr).is_available() {
            return body.child(
                card(
                    "ocr-engine-card",
                    IconName::ScanSearch,
                    "OCR Engine",
                    UNAVAILABLE_SUBTITLE,
                    cx,
                )
                .child(
                    div()
                        .debug_selector(|| UNAVAILABLE_HELPER_SELECTOR.to_string())
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(UNAVAILABLE_HELPER),
                ),
            );
        }
        // Visual parity ST-07: the legacy OCR fields live in one
        // "OCR Engine" card with an accent ScanSearch icon and
        // item_separator rules between the rows.
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.search_matches("ocr_language") {
            rows.push(self.render_language_row(cx).into_any_element());
        }
        for field in NumberField::ALL {
            if self.search_matches(field.descriptor_id()) {
                rows.push(self.render_number_row(field, cx).into_any_element());
            }
        }
        let mut engine_card = card(
            "ocr-engine-card",
            IconName::ScanSearch,
            "OCR Engine",
            TAB_SUBTITLE,
            cx,
        );
        for (ix, row) in rows.into_iter().enumerate() {
            if ix > 0 {
                engine_card = engine_card.child(plain_separator());
            }
            engine_card = engine_card.child(row);
        }
        body.child(engine_card)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, VisualTestContext};

    use easyscanlate_settings::OcrLanguage;

    use super::super::super::registry::filter_fields;
    use super::*;

    fn ids() -> Vec<&'static str> {
        DESCRIPTORS.iter().map(|field| field.id).collect()
    }

    #[test]
    fn descriptors_cover_every_legacy_field_in_legacy_order() {
        // Parity checklist, enforced: the seven legacy
        // OCR fields, legacy labels/order, registry
        // home tab OCR, and the controls #112 renders.
        assert_eq!(TAB_TITLE, "OCR");
        assert_eq!(TAB_SUBTITLE, "Applies the next time you run OCR");
        assert_eq!(
            ids(),
            [
                "ocr_language",
                "ocr_workers",
                "ocr_text_score",
                "ocr_min_text_height",
                "ocr_max_text_height",
                "ocr_merge_threshold",
                "ocr_max_side_len",
            ]
        );
        let labels: Vec<&str> = DESCRIPTORS.iter().map(|field| field.label).collect();
        assert_eq!(
            labels,
            [
                "Language",
                "Detection workers",
                "Min confidence",
                "Min text height",
                "Max text height",
                "Merge threshold",
                "Max side length",
            ]
        );
        assert!(
            DESCRIPTORS.iter().all(|field| field.tab == SettingsTab::Ocr),
            "every OCR descriptor homes on the OCR tab"
        );
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::Select);
        assert!(
            DESCRIPTORS[1..]
                .iter()
                .all(|field| field.control_kind == ControlKind::NumberInput),
            "the six numeric fields are NumberInputs"
        );
        // Documented/parser bounds as declared ranges.
        assert_eq!(
            DESCRIPTORS[2].validation,
            FieldValidation::Range { min: 0.0, max: 1.0 }
        );
        assert_eq!(
            DESCRIPTORS[5].validation,
            FieldValidation::Range { min: 0.0, max: 2.0 }
        );
        assert_eq!(DESCRIPTORS[0].validation, FieldValidation::None);
    }

    #[test]
    fn number_field_placeholders_match_settings_defaults() {
        // Defaults round-trip: raw persisted strings equal
        // both the settings defaults and the legacy
        // placeholders. #302 removed the descriptor value
        // readers; the tab renders these persisted strings.
        let settings = Settings::default();
        for field in NumberField::ALL {
            assert_eq!(
                field.placeholder(),
                field.persisted(&settings),
                "{field:?} placeholder is the settings default",
            );
        }
        assert_eq!(settings.ocr_language, OcrLanguage::Korean);
    }

    #[test]
    fn descriptors_search_by_legacy_keywords() {
        let found = |query: &str| -> Vec<&'static str> {
            filter_fields(DESCRIPTORS, query)
                .into_iter()
                .map(|field| field.id)
                .collect()
        };
        assert_eq!(found(""), ids(), "blank query matches every OCR field");
        assert_eq!(found("korean"), ["ocr_language"]);
        assert_eq!(found("workers"), ["ocr_workers"]);
        assert_eq!(found("parallel"), ["ocr_workers"]);
        assert_eq!(found("confidence"), ["ocr_text_score"]);
        assert_eq!(found("min height"), ["ocr_min_text_height"]);
        assert_eq!(found("max height"), ["ocr_max_text_height"]);
        assert_eq!(found("merge gap"), ["ocr_merge_threshold"]);
        assert_eq!(found("max side resize"), ["ocr_max_side_len"]);
        assert!(found("font").is_empty(), "no OCR field matches other tabs' terms");
    }

    #[test]
    fn commit_validation_matches_legacy_parsers_and_documented_ranges() {
        let commit = |field: NumberField, raw: &str| resolve_commit(field, raw);

        // Workers: usize, trimmed on commit, floored at 1.
        assert_eq!(commit(NumberField::Workers, "3"), Some("3".to_string()));
        assert_eq!(commit(NumberField::Workers, " 3 "), Some("3".to_string()));
        assert_eq!(commit(NumberField::Workers, "0"), Some("1".to_string()));
        assert_eq!(commit(NumberField::Workers, "2.5"), None);
        assert_eq!(commit(NumberField::Workers, "-1"), None);
        assert_eq!(commit(NumberField::Workers, ""), None);
        assert_eq!(commit(NumberField::Workers, "abc"), None);

        // Text score: f32, documented 0.0..=1.0 clamp.
        assert_eq!(commit(NumberField::TextScore, "0.7"), Some("0.7".to_string()));
        assert_eq!(commit(NumberField::TextScore, "0.70"), Some("0.7".to_string()));
        assert_eq!(commit(NumberField::TextScore, "1.5"), Some("1".to_string()));
        assert_eq!(commit(NumberField::TextScore, "-0.2"), Some("0".to_string()));
        assert_eq!(commit(NumberField::TextScore, ""), None);
        assert_eq!(commit(NumberField::TextScore, "inf"), None);

        // Heights: f32 pixels, floored at 0, fractional ok.
        for field in [NumberField::MinTextHeight, NumberField::MaxTextHeight] {
            assert_eq!(commit(field, "10.5"), Some("10.5".to_string()));
            assert_eq!(commit(field, "-3"), Some("0".to_string()));
            assert_eq!(commit(field, "abc"), None);
        }

        // Merge: f32 ratio, parser clamp 0.0..=2.0.
        assert_eq!(commit(NumberField::MergeThreshold, "0.8"), Some("0.8".to_string()));
        assert_eq!(commit(NumberField::MergeThreshold, "2.7"), Some("2".to_string()));
        assert_eq!(commit(NumberField::MergeThreshold, "-1"), Some("0".to_string()));
        assert_eq!(commit(NumberField::MergeThreshold, "NaN"), None);

        // Max side: u32, unsigned only.
        assert_eq!(commit(NumberField::MaxSideLength, "3000"), Some("3000".to_string()));
        assert_eq!(commit(NumberField::MaxSideLength, "0"), Some("0".to_string()));
        assert_eq!(commit(NumberField::MaxSideLength, "-5"), None);
        assert_eq!(commit(NumberField::MaxSideLength, "12.5"), None);
    }

    #[test]
    fn language_rows_match_legacy_pick_list_order() {
        assert_eq!(language_row(OcrLanguage::Korean), 0);
        assert_eq!(language_row(OcrLanguage::Chinese), 1);
        assert_eq!(language_row(OcrLanguage::Japanese), 2);
        let titles: Vec<String> = LANGUAGES
            .into_iter()
            .map(|language| OcrLanguageOption { language }.title().to_string())
            .collect();
        assert_eq!(titles, ["Korean", "Chinese", "Japanese"]);
    }

    fn custom_settings() -> Settings {
        Settings {
            ocr_workers: "4".to_string(),
            ocr_text_score: "0.9".to_string(),
            ocr_min_text_height: "12".to_string(),
            ocr_max_text_height: "500".to_string(),
            ocr_merge_threshold: "0.8".to_string(),
            ocr_max_side_len: "3000".to_string(),
            ocr_language: OcrLanguage::Japanese,
            ..Settings::default()
        }
    }

    fn setup<'a>(
        cx: &'a mut TestAppContext,
        settings: Settings,
    ) -> (
        Entity<OcrTab>,
        Entity<SettingsState>,
        &'a mut VisualTestContext,
    ) {
        // Production init sequence first (kit init +
        // settings store + theme sync), as in the
        // series-picker tests, so render can read theme.
        cx.update(crate::bootstrap::init_app);
        let settings = cx.update(|cx| cx.new(|_| SettingsState::new(settings)));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            OcrTab::new(window, cx, settings.clone())
        });
        (tab, settings, vcx)
    }

    fn input_text(cx: &mut VisualTestContext, tab: &Entity<OcrTab>, field: NumberField) -> String {
        let input = tab.read_with(cx, |tab, _cx| tab.input_for(field).clone());
        input.read_with(cx, |state, _cx| state.value().to_string())
    }

    fn set_input_text(
        cx: &mut VisualTestContext,
        tab: &Entity<OcrTab>,
        field: NumberField,
        value: &str,
    ) {
        let input = tab.read_with(cx, |tab, _cx| tab.input_for(field).clone());
        let value = value.to_string();
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn commit(cx: &mut VisualTestContext, tab: &Entity<OcrTab>, field: NumberField) {
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.commit_field(field, window, cx))
        });
    }

    fn persisted(cx: &mut VisualTestContext, settings: &Entity<SettingsState>) -> Settings {
        settings.read_with(cx, |state, _cx| state.settings().clone())
    }

    fn revision(cx: &mut VisualTestContext, settings: &Entity<SettingsState>) -> u64 {
        settings.read_with(cx, |state, _cx| state.revision())
    }

    #[gpui_kit::test]
    fn tab_seeds_controls_from_persisted_settings(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, custom_settings());
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.settings().entity_id()),
            settings.entity_id(),
            "the tab commits through the handle it was constructed with",
        );
        assert_eq!(input_text(vcx, &tab, NumberField::Workers), "4");
        assert_eq!(input_text(vcx, &tab, NumberField::TextScore), "0.9");
        assert_eq!(input_text(vcx, &tab, NumberField::MinTextHeight), "12");
        assert_eq!(input_text(vcx, &tab, NumberField::MaxTextHeight), "500");
        assert_eq!(input_text(vcx, &tab, NumberField::MergeThreshold), "0.8");
        assert_eq!(input_text(vcx, &tab, NumberField::MaxSideLength), "3000");
        let selected = tab.read_with(vcx, |tab, cx| {
            tab.language_state()
                .read(cx)
                .selected_value()
                .copied()
        });
        assert_eq!(selected, Some(OcrLanguage::Japanese));
    }

    #[gpui_kit::test]
    fn in_progress_text_and_entities_survive_rerenders_without_writing(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, custom_settings());
        let ids_before = tab.read_with(vcx, |tab, _cx| {
            (
                tab.language_state().entity_id(),
                tab.input_for(NumberField::Workers).entity_id(),
                tab.input_for(NumberField::MaxSideLength).entity_id(),
            )
        });

        // Typing only changes the component state: no
        // settings write until commit (plan 10.3).
        set_input_text(vcx, &tab, NumberField::Workers, "7");
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| window.render_frame(cx));

        let ids_after = tab.read_with(vcx, |tab, _cx| {
            (
                tab.language_state().entity_id(),
                tab.input_for(NumberField::Workers).entity_id(),
                tab.input_for(NumberField::MaxSideLength).entity_id(),
            )
        });
        assert_eq!(ids_before, ids_after, "field entities must not be recreated");
        assert_eq!(input_text(vcx, &tab, NumberField::Workers), "7");
        assert_eq!(persisted(vcx, &settings).ocr_workers, "4", "draft must not persist");
        assert_eq!(revision(vcx, &settings), 0);
    }

    #[gpui_kit::test]
    fn commit_persists_once_clamps_and_reverts_invalid_text(cx: &mut TestAppContext) {
        // Base settings are the defaults apart from the
        // seeded workers value, so the store write this
        // commit performs leaves the process store at
        // defaults (restored explicitly at the end).
        let mut seed = Settings::default();
        seed.ocr_workers = "4".to_string();
        let (tab, settings, vcx) = setup(cx, seed);

        // Valid commit: clamped canonical persists,
        // revision bumps exactly once, display normalizes.
        set_input_text(vcx, &tab, NumberField::Workers, "0");
        commit(vcx, &tab, NumberField::Workers);
        assert_eq!(persisted(vcx, &settings).ocr_workers, "1");
        assert_eq!(input_text(vcx, &tab, NumberField::Workers), "1");
        assert_eq!(revision(vcx, &settings), 1, "one coherent write, one notify");

        // Re-commit of the same value writes nothing.
        commit(vcx, &tab, NumberField::Workers);
        assert_eq!(revision(vcx, &settings), 1);

        // Unparseable text: no write, display reverts to
        // the persisted value.
        set_input_text(vcx, &tab, NumberField::Workers, "abc");
        commit(vcx, &tab, NumberField::Workers);
        assert_eq!(persisted(vcx, &settings).ocr_workers, "1");
        assert_eq!(input_text(vcx, &tab, NumberField::Workers), "1");
        assert_eq!(revision(vcx, &settings), 1);

        // Out-of-range float clamps on commit.
        set_input_text(vcx, &tab, NumberField::TextScore, "1.5");
        commit(vcx, &tab, NumberField::TextScore);
        assert_eq!(persisted(vcx, &settings).ocr_text_score, "1");
        assert_eq!(revision(vcx, &settings), 2);

        // Restore the process store to defaults.
        set_input_text(vcx, &tab, NumberField::Workers, "2");
        commit(vcx, &tab, NumberField::Workers);
        set_input_text(vcx, &tab, NumberField::TextScore, "0.7");
        commit(vcx, &tab, NumberField::TextScore);
    }

    #[gpui_kit::test]
    fn language_selection_persists_once(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        let select = |vcx: &mut VisualTestContext, language: OcrLanguage| {
            vcx.update(|window, cx| {
                tab.update(cx, |tab, cx| tab.select_language(language, window, cx))
            });
        };

        select(vcx, OcrLanguage::Korean);
        assert_eq!(revision(vcx, &settings), 0, "same language writes nothing");

        select(vcx, OcrLanguage::Chinese);
        assert_eq!(persisted(vcx, &settings).ocr_language, OcrLanguage::Chinese);
        assert_eq!(revision(vcx, &settings), 1);
        let selected = tab.read_with(vcx, |tab, cx| {
            tab.language_state().read(cx).selected_value().copied()
        });
        assert_eq!(selected, Some(OcrLanguage::Chinese));

        // Restore the process store to the default.
        select(vcx, OcrLanguage::Korean);
        assert_eq!(persisted(vcx, &settings).ocr_language, OcrLanguage::Korean);
    }

    /// ST-16 (#446): the rows keep Iced's form spine -- a fixed
    /// 160px label column with the control immediately after it
    /// -- instead of a `flex_1` label and a far-right 176px
    /// control (ui/src/settings.rs:408-416).
    #[gpui_kit::test]
    fn form_rows_keep_the_legacy_label_column_and_left_control(cx: &mut TestAppContext) {
        let (_tab, _settings, vcx) = setup(cx, Settings::default());
        vcx.update(|window, cx| window.render_frame(cx));
        // Directly mounted tabs use GPUI's default rem, not the
        // app's 12pt Root; convert the 160px design column.
        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        let expected_label = rem * 160.0 / 12.0;
        for id in ["ocr_language", "ocr_workers", "ocr_max_side_len"] {
            let row_selector: &'static str =
                Box::leak(format!("{id}-row").into_boxed_str());
            let label_selector: &'static str =
                Box::leak(format!("{id}-label").into_boxed_str());
            let control_selector: &'static str =
                Box::leak(format!("{id}-control").into_boxed_str());
            let row = vcx
                .debug_bounds(row_selector)
                .unwrap_or_else(|| panic!("{id} form row is missing"));
            let label = vcx
                .debug_bounds(label_selector)
                .unwrap_or_else(|| panic!("{id} label column is missing"));
            let control = vcx
                .debug_bounds(control_selector)
                .unwrap_or_else(|| panic!("{id} control is missing"));
            assert!(
                (f32::from(label.size.width) - expected_label).abs() <= 1.0,
                "{id} label column is not the legacy 160px: {:?} vs {expected_label}",
                label.size
            );
            let label_right = f32::from(label.origin.x) + f32::from(label.size.width);
            let control_left = f32::from(control.origin.x);
            assert!(
                control_left >= label_right,
                "{id} control must follow the label column: {control_left} vs {label_right}"
            );
            let row_mid = f32::from(row.origin.x) + f32::from(row.size.width) / 2.0;
            assert!(
                control_left < row_mid,
                "{id} control is right-aligned again: {control_left} vs row middle {row_mid}"
            );
        }
    }

    /// ST-16 (#446): an OCR-off build draws the legacy
    /// "Not available in this build" card and no live rows; the
    /// normal build draws the rows and no placeholder.
    #[gpui_kit::test]
    fn ocr_off_build_draws_the_legacy_unavailable_card(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = setup(cx, Settings::default());
        let set_ocr = |vcx: &mut VisualTestContext, enabled: bool| {
            vcx.update(|_window, cx| {
                let mut features = FeatureSet::ALL_ON;
                features.ocr = enabled;
                tab.update(cx, |tab, cx| tab.set_features(features, cx));
            });
            vcx.update(|window, cx| window.render_frame(cx));
        };

        set_ocr(vcx, true);
        assert!(vcx.debug_bounds("ocr-engine-card").is_some());
        assert!(vcx.debug_bounds("ocr_language-row").is_some());
        assert!(vcx.debug_bounds(UNAVAILABLE_HELPER_SELECTOR).is_none());

        set_ocr(vcx, false);
        assert!(vcx.debug_bounds("ocr-engine-card").is_some());
        assert!(vcx.debug_bounds("ocr-engine-card-subtitle").is_some());
        assert!(vcx.debug_bounds(UNAVAILABLE_HELPER_SELECTOR).is_some());
        assert!(vcx.debug_bounds("ocr_language-row").is_none());
        assert!(vcx.debug_bounds("ocr_workers-row").is_none());
    }
}
