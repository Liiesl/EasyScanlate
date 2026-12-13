//! Inpaint settings tab (issue #113, plan section 8.5).
//!
//! The real fields behind the #110 stub: two cards ported
//! from the legacy Inpaint tab in ui/src/settings.rs
//! ('inpaint_tab_filtered' / 'inpaint_cards', the duplicate
//! full-feature variants):
//!
//! - Auto-Inpaint: 'auto_inpaint' (Switch, immediate
//!   effect) and 'auto_inpaint_model' (Select). The legacy
//!   'Mixed (bg-aware)' option only exists while
//!   'auto_style_detect' is on; with it off, Mixed is
//!   excluded from the list, a stored Mixed displays as
//!   Telea, and the two legacy warning lines show. The
//!   stored value is never rewritten by display fallback
//!   (legacy parity; the engine resolves Mixed itself).
//! - Inpaint (Manual): 'inpaint_backend' (Select) and
//!   'inpaint_radius' (NumberInput). Radius only applies
//!   to Telea/Harmonic, so the input is disabled for the
//!   other backends (legacy always showed it enabled with
//!   an "Ignored by..." helper; the GPUI tab greys it out
//!   instead -- the backend-specific show/hide of the issue
//!   acceptance).
//!
//! Parity checklist against ui/src/settings.rs (inpaint
//! section) and the settings crate (settings/src/lib.rs):
//!
//! - 'auto_inpaint: bool' (default true) -- Switch. Yes.
//! - 'auto_inpaint_model: AutoInpaintModel' (default
//!   Mixed) -- Select over Telea/Harmonic/LaMa/AOT/Mixed
//!   with the auto_style_detect gate above. Yes.
//! - 'inpaint_backend: InpaintBackend' (default Harmonic)
//!   -- Select over Harmonic/Telea/LaMa/AOT/ShiftMap in
//!   legacy pick-list order. Yes.
//! - 'inpaint_radius: String' (default "5") -- NumberInput
//!   committed on blur/Enter. Yes.
//! - 'auto_style_detect: bool' is read (never written
//!   here) only to gate Mixed, exactly as the legacy card
//!   reads it; its own control belongs to the OCR/General
//!   tab issues.
//! - Issue scope words "workers", "patch size", and "mask
//!   expansion" have no settings backing: the settings
//!   crate contains no inpaint worker/patch/mask fields
//!   and the legacy tab has none either (verified by
//!   search). Sample radius is the patch-size analog and
//!   is ported above; nothing else exists to port, and no
//!   inpaint execution or model download lives here (out
//!   of scope per the issue).
//! - Feature gates: the legacy cards have styling/
//!   inpaint/segment cfg variants with a "not available in
//!   this build" placeholder. The GPUI binary has no such
//!   per-subsystem features (crates/app/Cargo.toml), and
//!   the settings fields are unconditional in the settings
//!   crate, so this tab always renders the full variant.
//!
//! Validation matches the legacy parsers: radius is parsed
//! at use as 'parse::<i32>().unwrap_or(5).max(1)'
//! (src/app/inpaint.rs, src/app/queue.rs), so commit
//! canonicalizes through the same parse -- a valid integer
//! clamps to >= 1 and anything else becomes "5". Legacy
//! persisted the raw string on every keystroke; here the
//! canonical value commits on blur/Enter (half-typed text
//! is never persisted mid-edit).
//!
//! Ownership (ADR-0001 D7, plan section 8.5): this is a
//! retained entity, not the #110 RenderOnce stub -- the
//! two SelectStates and the radius InputState are created
//! once in 'new' and survive re-renders. SettingsView
//! owns the one handle. Values live in the shell-owned
//! Entity<SettingsState>; every write goes through
//! 'SettingsState::update' (the #102 write path; adopting the
//! shared `write_settings` helper is still pending): one call persists once, notifies
//! the entity once, and emits Changed once. This tab
//! subscribes to Changed and syncs its controls from the
//! settings snapshot (skipping the radius input while it
//! is focused, so external sync never clobbers typing).
//!
//! Visual parity ST-17 (#370): the two Mixed warnings are the
//! legacy amber settings-card lines (`settings_warning`, rgb(240,
//! 200, 80)), not `danger` red. The first warning sits inline in
//! the model row after the picker and only while auto-inpaint is
//! on; the second is its own line below. The picker's item list is
//! rebuilt whenever the auto style detection gate changes, even
//! when the committed selection happens to stay the same, so a
//! stale list can never hide or offer Mixed after the gate flips.
//!
//! The #110 'InpaintTabStub' below is retained only so
//! tabs::render_stub_by_id stays uniform for the modules
//! that are still stubs; it constructs nothing and reads
//! nothing. SettingsView renders this entity directly for
//! the Inpaint tab.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState, NumberInput};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::*;

use easyscanlate_settings::{AutoInpaintModel, InpaintBackend};

use crate::settings_state::{SettingsState, SettingsStateEvent};

use super::super::card::{card, plain_separator};
use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches,
};
use crate::shell::theme::{TEXT_LABEL, settings_warning};

/// Tab heading (legacy card title).
pub(crate) const TAB_TITLE: &str = "Inpaint";
/// Debug selector for the auto-model row (ST-17 layout test).
const AUTO_MODEL_ROW_SELECTOR: &str = "inpaint-auto-model-row";
/// Debug selector for the auto-model picker trigger.
const AUTO_MODEL_SELECT_SELECTOR: &str = "inpaint-auto-model-select";
/// Debug selector for the inline Mixed warning (ST-17).
const MIXED_WARNING_INLINE_SELECTOR: &str = "inpaint-mixed-inline";
/// Debug selector for the standalone Mixed warning (ST-17).
const MIXED_WARNING_HINT_SELECTOR: &str = "inpaint-mixed-hint";
/// Debug selector for the manual card's item separator.
const MANUAL_SEPARATOR_SELECTOR: &str = "inpaint-manual-separator";
/// Auto card heading (legacy wording).
const AUTO_CARD_TITLE: &str = "Auto-Inpaint";
/// Auto card subtitle (legacy full-feature wording).
const AUTO_CARD_SUBTITLE: &str = "Runs after OCR, choosing a method for each background";
/// 'auto_inpaint' control label (legacy wording).
const AUTO_INPAINT_LABEL: &str = "Auto-inpaint backgrounds";
/// 'auto_inpaint_model' row label (legacy wording).
const AUTO_MODEL_LABEL: &str = "Auto inpaint model";
/// Auto card helper (legacy wording).
const AUTO_HELPER: &str = "Solid backgrounds keep their color, gradients are filled with Harmonic, and artwork with LaMa. The Mixed option needs auto style detection switched on.";
/// Auto card footer helper (legacy wording).
const AUTO_RUNS_HELPER: &str = "Runs once after OCR finishes, as long as the toggles above are on.";
/// Legacy warning shown when auto-inpaint is on, the
/// stored model is Mixed, and style detection is off.
const MIXED_WARNING_INLINE: &str =
    "Mixed isn't available yet \u{2014} using Harmonic instead.";
/// Legacy warning shown whenever the stored model is
/// Mixed while style detection is off.
const MIXED_WARNING_HINT: &str = "Choose Telea, Harmonic, LaMa or AOT while auto style detection is off \u{2014} Mixed falls back to Harmonic on its own.";
/// Manual card heading (legacy wording).
const MANUAL_CARD_TITLE: &str = "Inpaint (Manual)";
/// Manual card subtitle (legacy wording).
const MANUAL_CARD_SUBTITLE: &str = "The method behind the manual touch-up brush";
/// 'inpaint_backend' row label (legacy wording).
const BACKEND_LABEL: &str = "Backend";
/// Per-backend helper lines (legacy wording, in order).
const BACKEND_HELPERS: [&str; 5] = [
    "Harmonic \u{2014} fast and model-free; best for smooth or gradient backgrounds.",
    "Telea \u{2014} fast; best for thin to medium patches on semi-detailed art.",
    "LaMa \u{2014} highest quality; runs a neural model.",
    "AOT-GAN \u{2014} similar quality to LaMa, 2\u{2013}4\u{00d7} faster.",
    "ShiftMap \u{2014} rebuilds textures; slower and runs on your CPU.",
];
/// 'inpaint_radius' row label (legacy wording).
const RADIUS_LABEL: &str = "Sample radius";
/// Radius helper (legacy wording; also explains the
/// disabled state for non-Telea/Harmonic backends).
const RADIUS_HELPER: &str = "How many pixels around the mask Telea and Harmonic sample. Larger values smooth more but soften the image. Ignored by LaMa, AOT and ShiftMap.";

/// Legacy radius parse, verbatim: the value inpainting
/// uses is 'parse::<i32>().unwrap_or(5).max(1)' wherever
/// the stored string is consumed (src/app/inpaint.rs).
/// No upper clamp exists in the legacy parsers.
fn parse_radius(text: &str) -> i32 {
    text.parse::<i32>().unwrap_or(5).max(1)
}

/// Canonical stored form of a radius edit: the legacy
/// parse above, stringified. Committing canonicalizes
/// what the user typed (NumberInput already restricts
/// typing to numeric text; the parse keeps the stored
/// value inside the legacy-consumed domain).
fn canonical_radius(text: &str) -> String {
    parse_radius(text).to_string()
}

/// Whether the sample radius applies to 'backend'. Only
/// Telea and Harmonic sample around the mask; LaMa, AOT
/// and ShiftMap ignore it (legacy helper text), so the
/// GPUI control is disabled for them.
fn radius_applies(backend: InpaintBackend) -> bool {
    matches!(backend, InpaintBackend::Telea | InpaintBackend::Harmonic)
}

/// Auto models offered in the picker. Legacy parity: the
/// full list (including Mixed) only while auto style
/// detection is on; without it, Mixed is not offered.
fn available_auto_models(auto_style_detect: bool) -> Vec<AutoModelOption> {
    let mut models = vec![
        AutoModelOption(AutoInpaintModel::Telea),
        AutoModelOption(AutoInpaintModel::Harmonic),
        AutoModelOption(AutoInpaintModel::Lama),
        AutoModelOption(AutoInpaintModel::Aot),
    ];
    if auto_style_detect {
        models.push(AutoModelOption(AutoInpaintModel::Mixed));
    }
    models
}

/// The model the picker displays for a stored value:
/// legacy falls back to Telea when the stored model is
/// Mixed but Mixed is unavailable (style detection off).
/// Display only -- the stored value is left untouched.
fn effective_auto_model(model: AutoInpaintModel, auto_style_detect: bool) -> AutoInpaintModel {
    if model == AutoInpaintModel::Mixed && !auto_style_detect {
        AutoInpaintModel::Telea
    } else {
        model
    }
}

/// One manual-backend dropdown option. Wrapper type so
/// the settings enum can satisfy the kit item trait
/// locally (orphan rule; SeriesOption precedent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackendOption(InpaintBackend);

impl SearchableListItem for BackendOption {
    type Value = InpaintBackend;

    fn title(&self) -> SharedString {
        SharedString::from(self.0.to_string())
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

/// One auto-model dropdown option (see BackendOption).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AutoModelOption(AutoInpaintModel);

impl SearchableListItem for AutoModelOption {
    type Value = AutoInpaintModel;

    fn title(&self) -> SharedString {
        SharedString::from(self.0.to_string())
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

/// Manual backends in legacy pick-list order.
fn backend_options() -> Vec<BackendOption> {
    vec![
        BackendOption(InpaintBackend::Harmonic),
        BackendOption(InpaintBackend::Telea),
        BackendOption(InpaintBackend::Lama),
        BackendOption(InpaintBackend::Aot),
        BackendOption(InpaintBackend::ShiftMap),
    ]
}

/// Field descriptors owned by this tab, in render order
/// (auto card, then manual card -- legacy order).
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "auto_inpaint",
        label: "Auto-inpaint backgrounds",
        tab: SettingsTab::Inpaint,
        keywords: &[
            "inpaint",
            "auto",
            "automation",
            "bg",
            "background",
            "backgrounds",
            "pipeline",
        ],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "auto_inpaint_model",
        label: "Auto inpaint model",
        tab: SettingsTab::Inpaint,
        keywords: &[
            "inpaint",
            "auto",
            "model",
            "mixed",
            "telea",
            "harmonic",
            "lama",
            "aot",
            "pipeline",
            "artwork",
            "gradient",
            "solid",
        ],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "inpaint_backend",
        label: "Backend",
        tab: SettingsTab::Inpaint,
        keywords: &[
            "inpaint",
            "backend",
            "manual",
            "brush",
            "telea",
            "harmonic",
            "lama",
            "aot",
            "shiftmap",
            "laplace",
            "poisson",
        ],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "inpaint_radius",
        label: "Sample radius",
        tab: SettingsTab::Inpaint,
        keywords: &["inpaint", "radius", "manual", "brush", "telea", "harmonic", "patch"],
        control_kind: ControlKind::NumberInput,
        // Legacy-consumed domain of parse_radius: an
        // i32 of at least 1 (unparseable text reads as 5).
        validation: FieldValidation::Range {
            min: 1.0,
            max: 2_147_483_647.0,
        },
    },
];

/// Retained Inpaint tab entity: the backend and
/// auto-model SelectStates plus the radius InputState,
/// created once in 'new'. Owned by SettingsView (one
/// handle, created with the shell); rendering reads the
/// settings snapshot and these retained controls only.
pub(crate) struct InpaintTab {
    settings: Entity<SettingsState>,
    /// Global-search filter (#355); `None` renders both
    /// cards, `Some(query)` only the matching card.
    search_filter: Option<String>,
    backend_select: Entity<SelectState<Vec<BackendOption>>>,
    auto_model_select: Entity<SelectState<Vec<AutoModelOption>>>,
    /// The options last handed to the auto-model picker. Compared
    /// on every settings sync so a change to the auto style
    /// detection gate rebuilds the list even when the committed
    /// selection stays the same (ST-17).
    synced_auto_models: Vec<AutoModelOption>,
    radius_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl InpaintTab {
    /// Create the tab once from the shell-owned settings
    /// entity. Initial control values come from the
    /// current settings snapshot; later external changes
    /// arrive through the Changed subscription.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let (initial_backend, initial_model, initial_style, initial_radius) = {
            let snapshot = settings.read(cx).settings();
            (
                snapshot.inpaint_backend,
                snapshot.auto_inpaint_model,
                snapshot.auto_style_detect,
                snapshot.inpaint_radius.clone(),
            )
        };

        let backends = backend_options();
        let backend_index = backends
            .iter()
            .position(|option| option.0 == initial_backend)
            .unwrap_or(0);
        let backend_select = cx.new(|cx| {
            SelectState::new(
                backends,
                Some(IndexPath::new(backend_index)),
                window,
                cx,
            )
        });

        let auto_models = available_auto_models(initial_style);
        let effective = effective_auto_model(initial_model, initial_style);
        let auto_index = auto_models
            .iter()
            .position(|option| option.0 == effective)
            .unwrap_or(0);
        let auto_model_select = cx.new(|cx| {
            SelectState::new(
                auto_models.clone(),
                Some(IndexPath::new(auto_index)),
                window,
                cx,
            )
        });

        let radius_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("5")
                .default_value(SharedString::from(initial_radius))
                .min(1.0)
                .step(1.0)
        });

        let mut subscriptions = Vec::with_capacity(4);
        subscriptions.push(cx.subscribe_in(
            &backend_select,
            window,
            |this, _state, event, window, cx| {
                if let SelectEvent::Confirm(Some(backend)) = event {
                    let backend = *backend;
                    this.select_backend(backend, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &auto_model_select,
            window,
            |this, _state, event, window, cx| {
                if let SelectEvent::Confirm(Some(model)) = event {
                    let model = *model;
                    this.select_auto_model(model, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &radius_input,
            window,
            |this, _state, event, window, cx| match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.commit_radius(window, cx)
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &settings,
            window,
            |this, _state, event, window, cx| {
                if matches!(event, SettingsStateEvent::Changed { .. }) {
                    this.sync_from_settings(window, cx);
                    cx.notify();
                }
            },
        ));

        Self {
            settings,
            search_filter: None,
            backend_select,
            auto_model_select,
            synced_auto_models: auto_models,
            radius_input,
            _subscriptions: subscriptions,
        }
    }

    /// Apply the global-search filter (#355) before a render.
    /// Notify-free by design: the owning SettingsView renders
    /// this entity in the same frame.
    pub(crate) fn set_search_filter(&mut self, query: Option<String>) {
        self.search_filter = query;
    }

    /// Whether at least one of `ids` survives the active
    /// search filter; without one every card stays visible.
    fn search_matches(&self, ids: &[&str]) -> bool {
        match &self.search_filter {
            Some(query) => any_field_matches(ids, query),
            None => true,
        }
    }

    /// Retained backend select handle.
    #[cfg(test)]
    pub(crate) fn backend_select(&self) -> &Entity<SelectState<Vec<BackendOption>>> {
        &self.backend_select
    }

    /// Retained auto-model select handle.
    #[cfg(test)]
    pub(crate) fn auto_model_select(&self) -> &Entity<SelectState<Vec<AutoModelOption>>> {
        &self.auto_model_select
    }

    /// The auto-model options the picker currently holds. Lets the
    /// ST-17 sync test observe the list itself, not just the
    /// committed selection.
    #[cfg(test)]
    pub(crate) fn auto_model_options(&self) -> &[AutoModelOption] {
        &self.synced_auto_models
    }

    /// Retained radius input handle.
    #[cfg(test)]
    pub(crate) fn radius_input(&self) -> &Entity<InputState> {
        &self.radius_input
    }

    /// Write through the settings entity: one update
    /// call persists once and notifies once. On failure
    /// the entity value is unchanged (SettingsState
    /// contract), so re-sync the controls to the stored
    /// values instead of showing an unsaved pick.
    fn write_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) {
        let result = self
            .settings
            .update(cx, |state, cx| state.update(f, cx));
        if let Err(error) = result {
            eprintln!("[settings] inpaint setting not saved: {error}");
            self.sync_from_settings(window, cx);
        }
    }

    /// Switch handler: persist 'auto_inpaint'. A
    /// no-change request (already the stored value) does
    /// not persist or notify.
    pub(crate) fn set_auto_inpaint(
        &mut self,
        value: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.read(cx).settings().auto_inpaint == value {
            return;
        }
        self.write_settings(window, cx, |settings| settings.auto_inpaint = value);
    }

    /// Backend select handler: persist 'inpaint_backend'.
    pub(crate) fn select_backend(
        &mut self,
        backend: InpaintBackend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.read(cx).settings().inpaint_backend == backend {
            return;
        }
        self.write_settings(window, cx, |settings| settings.inpaint_backend = backend);
    }

    /// Auto-model select handler: persist
    /// 'auto_inpaint_model' exactly as picked.
    pub(crate) fn select_auto_model(
        &mut self,
        model: AutoInpaintModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.read(cx).settings().auto_inpaint_model == model {
            return;
        }
        self.write_settings(window, cx, |settings| {
            settings.auto_inpaint_model = model
        });
    }

    /// Radius commit (blur/Enter): canonicalize through
    /// the legacy parse and persist if the stored value
    /// changes; the input text is reset to the canonical
    /// form. Inapplicable backends never commit.
    pub(crate) fn commit_radius(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.settings.read(cx).settings().inpaint_backend;
        if !radius_applies(backend) {
            return;
        }
        let text = self.radius_input.read(cx).value().to_string();
        let canonical = canonical_radius(&text);
        if canonical != self.settings.read(cx).settings().inpaint_radius {
            let stored = canonical.clone();
            self.write_settings(window, cx, |settings| settings.inpaint_radius = stored);
        }
        if text != canonical {
            self.radius_input
                .update(cx, |input, cx| input.set_value(canonical, window, cx));
        }
    }

    /// Rebuild control values from the settings
    /// snapshot. Programmatic Select/Input sets emit no
    /// Confirm/commit events, so this cannot loop into
    /// writes. The radius text is left alone while the
    /// input is focused (mid-edit text wins; blur will
    /// commit it).
    fn sync_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (backend, model, auto_style, radius) = {
            let snapshot = self.settings.read(cx).settings();
            (
                snapshot.inpaint_backend,
                snapshot.auto_inpaint_model,
                snapshot.auto_style_detect,
                snapshot.inpaint_radius.clone(),
            )
        };

        if self.backend_select.read(cx).selected_value() != Some(&backend) {
            self.backend_select.update(cx, |state, cx| {
                state.set_selected_value(&backend, window, cx);
            });
        }

        // Rebuild the item list whenever the style-detection gate
        // changes, independent of the committed selection: the
        // selection can already equal the effective value while the
        // available options are still stale (ST-17). The kit's
        // `set_items` keeps a selection that the new list still
        // holds by value and drops one it does not.
        let items = available_auto_models(auto_style);
        if items != self.synced_auto_models {
            let replacement = items.clone();
            self.auto_model_select.update(cx, |state, cx| {
                state.set_items(replacement, window, cx);
            });
            self.synced_auto_models = items;
        }
        let effective = effective_auto_model(model, auto_style);
        if self.auto_model_select.read(cx).selected_value() != Some(&effective) {
            self.auto_model_select.update(cx, |state, cx| {
                state.set_selected_value(&effective, window, cx);
            });
        }

        let radius_focused = self
            .radius_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if !radius_focused && self.radius_input.read(cx).value().to_string() != radius {
            self.radius_input
                .update(cx, |input, cx| input.set_value(radius, window, cx));
        }
    }

}

impl Render for InpaintTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (auto_inpaint, auto_model, backend, auto_style) = {
            let snapshot = self.settings.read(cx).settings();
            (
                snapshot.auto_inpaint,
                snapshot.auto_inpaint_model,
                snapshot.inpaint_backend,
                snapshot.auto_style_detect,
            )
        };
        let muted = cx.theme().muted_foreground;
        let warning = settings_warning();
        let searching = self.search_filter.is_some();

        let mut auto_card = card(
            "inpaint-auto-card",
            IconName::Sparkles,
            AUTO_CARD_TITLE,
            AUTO_CARD_SUBTITLE,
            cx,
        )
        .child(
                Switch::new("inpaint-auto-inpaint")
                    .label(AUTO_INPAINT_LABEL)
                    .checked(auto_inpaint)
                    .on_change(cx.listener(|this, checked, window, cx| {
                        this.set_auto_inpaint(*checked, window, cx);
                    })),
            )
            .child(div().text_size(TEXT_LABEL).text_color(muted).child(AUTO_HELPER))
            .child({
                // Legacy draws the first warning inline in the model
                // row, after the picker, and only while auto-inpaint
                // is on (ui/src/settings.rs:2161-2185).
                let mut row = div()
                    .debug_selector(|| AUTO_MODEL_ROW_SELECTOR.to_string())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(TEXT_LABEL).child(AUTO_MODEL_LABEL))
                    .child(
                        div()
                            .debug_selector(|| AUTO_MODEL_SELECT_SELECTOR.to_string())
                            .child(
                                Select::new(&self.auto_model_select)
                                    .accessibility_label(AUTO_MODEL_LABEL)
                                    .w(px(240.)),
                            ),
                    );
                if auto_inpaint && auto_model == AutoInpaintModel::Mixed && !auto_style {
                    row = row.child(
                        div()
                            .debug_selector(|| MIXED_WARNING_INLINE_SELECTOR.to_string())
                            .text_size(TEXT_LABEL)
                            .text_color(warning)
                            .child(MIXED_WARNING_INLINE),
                    );
                }
                row
            });
        if auto_model == AutoInpaintModel::Mixed && !auto_style {
            auto_card = auto_card.child(
                div()
                    .debug_selector(|| MIXED_WARNING_HINT_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(warning)
                    .child(MIXED_WARNING_HINT),
            );
        }
        auto_card = auto_card.child(div().text_size(TEXT_LABEL).text_color(muted).child(AUTO_RUNS_HELPER));

        let mut manual_card = card(
            "inpaint-manual-card",
            IconName::Brush,
            MANUAL_CARD_TITLE,
            MANUAL_CARD_SUBTITLE,
            cx,
        )
        .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(TEXT_LABEL).child(BACKEND_LABEL))
                    .child(
                        Select::new(&self.backend_select)
                            .accessibility_label(BACKEND_LABEL)
                            .w(px(280.)),
                    ),
            );
        for helper in BACKEND_HELPERS {
            manual_card =
                manual_card.child(div().text_size(TEXT_LABEL).text_color(muted).child(helper));
        }
        manual_card = manual_card
            .child(
                plain_separator()
                    .debug_selector(|| MANUAL_SEPARATOR_SELECTOR.to_string()),
            )
            .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_size(TEXT_LABEL).child(RADIUS_LABEL))
                .child(div().w(px(140.)).child(
                    NumberInput::new(&self.radius_input)
                        .accessibility_label(RADIUS_LABEL)
                        .disabled(!radius_applies(backend)),
                )),
        );
        manual_card =
            manual_card.child(div().text_size(TEXT_LABEL).text_color(muted).child(RADIUS_HELPER));

        let mut body = div().flex().flex_col().gap_4();
        if !searching {
            body = body.child(div().text_xl().child(TAB_TITLE));
        }
        if self.search_matches(&["auto_inpaint", "auto_inpaint_model"]) {
            body = body.child(auto_card);
        }
        if self.search_matches(&["inpaint_backend", "inpaint_radius"]) {
            body = body.child(manual_card);
        }
        body
    }
}

/// Value-like stub retained for the tabs::render_stub_by_id
/// dispatch seam (see module docs). SettingsView renders
/// the InpaintTab entity directly; this stub constructs
/// no retained state and reads no settings.
#[derive(IntoElement)]
pub(crate) struct InpaintTabStub;

impl InpaintTabStub {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for InpaintTabStub {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xl().child(TAB_TITLE))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().muted_foreground)
                    .child("Inpaint settings are edited on the Inpaint tab."),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};

    use easyscanlate_settings::{AutoInpaintModel, InpaintBackend};

    use crate::settings_state::SettingsState;

    use super::{
        AUTO_MODEL_ROW_SELECTOR, AUTO_MODEL_SELECT_SELECTOR, DESCRIPTORS, InpaintTab,
        MANUAL_SEPARATOR_SELECTOR, MIXED_WARNING_HINT_SELECTOR, MIXED_WARNING_INLINE_SELECTOR,
        available_auto_models, canonical_radius, effective_auto_model, parse_radius,
        radius_applies,
    };
    use crate::features::settings_ui::registry::{ControlKind, FieldValidation};

    fn custom_settings() -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            auto_inpaint: false,
            auto_inpaint_model: AutoInpaintModel::Mixed,
            inpaint_backend: InpaintBackend::Lama,
            inpaint_radius: "9".to_string(),
            auto_style_detect: false,
            ..easyscanlate_settings::Settings::default()
        }
    }

    #[test]
    fn descriptors_cover_every_legacy_inpaint_field_in_order() {
        // Parity checklist (module docs): exactly the four
        // fields the legacy tab writes, auto card first.
        let ids: Vec<&str> = DESCRIPTORS.iter().map(|field| field.id).collect();
        assert_eq!(
            ids,
            [
                "auto_inpaint",
                "auto_inpaint_model",
                "inpaint_backend",
                "inpaint_radius"
            ]
        );
        let labels: Vec<&str> = DESCRIPTORS.iter().map(|field| field.label).collect();
        assert_eq!(
            labels,
            [
                "Auto-inpaint backgrounds",
                "Auto inpaint model",
                "Backend",
                "Sample radius"
            ]
        );
        for field in DESCRIPTORS {
            assert_eq!(
                field.tab,
                crate::features::settings_ui::navigation::SettingsTab::Inpaint,
                "{} must belong to the Inpaint tab",
                field.id
            );
        }
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[1].control_kind, ControlKind::Select);
        assert_eq!(DESCRIPTORS[2].control_kind, ControlKind::Select);
        assert_eq!(DESCRIPTORS[3].control_kind, ControlKind::NumberInput);
    }

    #[test]
    fn radius_validation_and_keywords_match_legacy() {
        assert_eq!(
            DESCRIPTORS[3].validation,
            FieldValidation::Range {
                min: 1.0,
                max: 2_147_483_647.0,
            }
        );
        // Legacy search terms for the two cards still find
        // their fields (registry token matching).
        let by_id = |id: &str| DESCRIPTORS.iter().find(|field| field.id == id).unwrap();
        assert!(by_id("auto_inpaint_model").matches_query("mixed"));
        assert!(by_id("auto_inpaint_model").matches_query("pipeline artwork"));
        assert!(by_id("inpaint_backend").matches_query("shiftmap"));
        assert!(by_id("inpaint_backend").matches_query("brush"));
        assert!(by_id("inpaint_radius").matches_query("radius"));
        assert!(by_id("auto_inpaint").matches_query("automation"));
        assert!(!by_id("inpaint_radius").matches_query("mixed"));
    }

    #[test]
    fn radius_parse_matches_the_legacy_parser_verbatim() {
        // src/app/inpaint.rs: parse::<i32>().unwrap_or(5).max(1)
        assert_eq!(parse_radius("5"), 5);
        assert_eq!(parse_radius("7"), 7);
        assert_eq!(parse_radius("0"), 1);
        assert_eq!(parse_radius("-3"), 1);
        assert_eq!(parse_radius(""), 5);
        assert_eq!(parse_radius("abc"), 5);
        assert_eq!(parse_radius("3.5"), 5);
        assert_eq!(canonical_radius("0"), "1");
        assert_eq!(canonical_radius("junk"), "5");
        assert_eq!(canonical_radius("12"), "12");
    }

    #[test]
    fn radius_applies_only_to_telea_and_harmonic() {
        assert!(radius_applies(InpaintBackend::Telea));
        assert!(radius_applies(InpaintBackend::Harmonic));
        assert!(!radius_applies(InpaintBackend::Lama));
        assert!(!radius_applies(InpaintBackend::Aot));
        assert!(!radius_applies(InpaintBackend::ShiftMap));
    }

    #[test]
    fn mixed_availability_and_display_fallback_match_legacy() {
        let with_style: Vec<AutoInpaintModel> = available_auto_models(true)
            .iter()
            .map(|option| option.0)
            .collect();
        assert_eq!(
            with_style,
            [
                AutoInpaintModel::Telea,
                AutoInpaintModel::Harmonic,
                AutoInpaintModel::Lama,
                AutoInpaintModel::Aot,
                AutoInpaintModel::Mixed,
            ]
        );
        let without_style: Vec<AutoInpaintModel> = available_auto_models(false)
            .iter()
            .map(|option| option.0)
            .collect();
        assert_eq!(
            without_style,
            [
                AutoInpaintModel::Telea,
                AutoInpaintModel::Harmonic,
                AutoInpaintModel::Lama,
                AutoInpaintModel::Aot,
            ],
            "Mixed hidden while auto style detection is off"
        );
        assert_eq!(
            effective_auto_model(AutoInpaintModel::Mixed, false),
            AutoInpaintModel::Telea,
            "legacy display fallback"
        );
        assert_eq!(
            effective_auto_model(AutoInpaintModel::Mixed, true),
            AutoInpaintModel::Mixed
        );
        assert_eq!(
            effective_auto_model(AutoInpaintModel::Lama, false),
            AutoInpaintModel::Lama
        );
    }

    #[test]
    fn backend_options_match_legacy_pick_list_order() {
        let values: Vec<InpaintBackend> = super::backend_options()
            .iter()
            .map(|option| option.0)
            .collect();
        assert_eq!(
            values,
            [
                InpaintBackend::Harmonic,
                InpaintBackend::Telea,
                InpaintBackend::Lama,
                InpaintBackend::Aot,
                InpaintBackend::ShiftMap,
            ]
        );
    }

    #[gpui_kit::test]
    fn initial_controls_mirror_the_settings_snapshot(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let settings = cx.new(|_| SettingsState::new(custom_settings()));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            InpaintTab::new(window, cx, settings.clone())
        });

        // Lama backend selected; stored Mixed displays as
        // Telea while style detection is off; radius text
        // is the stored string verbatim.
        let initial = tab.read_with(vcx, |tab, cx| {
            (
                tab.backend_select().read(cx).selected_value().copied(),
                tab.auto_model_select().read(cx).selected_value().copied(),
                tab.radius_input().read(cx).value().to_string(),
            )
        });
        assert_eq!(initial.0, Some(InpaintBackend::Lama));
        assert_eq!(initial.1, Some(AutoInpaintModel::Telea));
        assert_eq!(initial.2, "9");
    }

    #[gpui_kit::test]
    fn handlers_persist_and_radius_commits_canonically(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let settings = cx.new(|_| SettingsState::new(custom_settings()));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            InpaintTab::new(window, cx, settings.clone())
        });

        // Auto-inpaint switch handler flips the stored
        // value exactly once; repeating the same value is
        // a no-op (no extra persist/notify).
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.set_auto_inpaint(true, window, cx));
        });
        assert!(settings.read_with(vcx, |state, _cx| state.settings().auto_inpaint));
        assert_eq!(settings.read_with(vcx, |state, _cx| state.revision()), 1);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.set_auto_inpaint(true, window, cx));
        });
        assert_eq!(
            settings.read_with(vcx, |state, _cx| state.revision()),
            1,
            "unchanged writes must not persist or notify again"
        );

        // Backend select handler persists the pick.
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_backend(InpaintBackend::Telea, window, cx));
        });
        assert_eq!(
            settings.read_with(vcx, |state, _cx| state.settings().inpaint_backend),
            InpaintBackend::Telea
        );

        // Radius commit canonicalizes "0" to the legacy
        // minimum "1" in both the store and the input.
        let radius_input = tab.read_with(vcx, |tab, _cx| tab.radius_input().clone());
        vcx.update(|window, cx| {
            radius_input.update(cx, |input, cx| input.set_value("0", window, cx));
        });
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.commit_radius(window, cx));
        });
        assert_eq!(
            settings.read_with(vcx, |state, _cx| state.settings().inpaint_radius.clone()),
            "1"
        );
        assert_eq!(
            radius_input.read_with(vcx, |input, _cx| input.value().to_string()),
            "1"
        );

        // (Unparseable-text fallback to "5" is pinned by
        // the pure canonical_radius tests: the NumberInput
        // itself rejects non-numeric text, so junk never
        // reaches commit_radius through the real control.)
        vcx.update(|window, cx| window.render_frame(cx));
    }

    #[gpui_kit::test]
    fn external_settings_changes_sync_the_controls(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let settings = cx.new(|_| SettingsState::new(custom_settings()));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            InpaintTab::new(window, cx, settings.clone())
        });

        let mut next = custom_settings();
        next.inpaint_backend = InpaintBackend::ShiftMap;
        next.auto_inpaint_model = AutoInpaintModel::Harmonic;
        next.inpaint_radius = "3".to_string();
        vcx.update(|_window, cx| {
            settings.update(cx, |state, cx| state.replace(next, cx));
        });
        vcx.run_until_parked();

        let synced = tab.read_with(vcx, |tab, cx| {
            (
                tab.backend_select().read(cx).selected_value().copied(),
                tab.auto_model_select().read(cx).selected_value().copied(),
                tab.radius_input().read(cx).value().to_string(),
            )
        });
        assert_eq!(synced.0, Some(InpaintBackend::ShiftMap));
        assert_eq!(synced.1, Some(AutoInpaintModel::Harmonic));
        assert_eq!(synced.2, "3");
    }

    /// ST-17 (#370): the picker's item list follows the auto style
    /// detection gate even when the committed model does not change.
    /// Previously the list was only replaced alongside a selection
    /// change, so Mixed could stay hidden after the gate turned on
    /// (or stay offered after it turned off).
    #[gpui_kit::test]
    fn auto_style_gate_rebuilds_the_model_list_without_a_selection_change(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let mut initial = custom_settings();
        initial.auto_inpaint_model = AutoInpaintModel::Lama;
        initial.auto_style_detect = false;
        let settings = cx.new(|_| SettingsState::new(initial));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            InpaintTab::new(window, cx, settings.clone())
        });

        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab
                .auto_model_options()
                .iter()
                .map(|option| option.0)
                .collect::<Vec<_>>()),
            [
                AutoInpaintModel::Telea,
                AutoInpaintModel::Harmonic,
                AutoInpaintModel::Lama,
                AutoInpaintModel::Aot,
            ],
            "Mixed is not offered while auto style detection is off"
        );

        // Gate turns on while the stored model stays Lama: the
        // selection does not change, but Mixed becomes available.
        let mut on = custom_settings();
        on.auto_inpaint_model = AutoInpaintModel::Lama;
        on.auto_style_detect = true;
        vcx.update(|_window, cx| {
            settings.update(cx, |state, cx| state.replace(on, cx));
        });
        vcx.run_until_parked();
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab
                .auto_model_options()
                .iter()
                .map(|option| option.0)
                .collect::<Vec<_>>()),
            [
                AutoInpaintModel::Telea,
                AutoInpaintModel::Harmonic,
                AutoInpaintModel::Lama,
                AutoInpaintModel::Aot,
                AutoInpaintModel::Mixed,
            ],
            "Mixed joins the list when the gate turns on"
        );
        assert_eq!(
            tab.read_with(vcx, |tab, cx| tab
                .auto_model_select()
                .read(cx)
                .selected_value()
                .copied()),
            Some(AutoInpaintModel::Lama),
            "an unchanged committed model keeps its selection"
        );

        // Gate turns off while Mixed is stored: Mixed leaves the
        // list and the select shows the legacy Telea fallback.
        let mut off = custom_settings();
        off.auto_inpaint = true;
        off.auto_inpaint_model = AutoInpaintModel::Mixed;
        off.auto_style_detect = false;
        vcx.update(|_window, cx| {
            settings.update(cx, |state, cx| state.replace(off, cx));
        });
        vcx.run_until_parked();
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab
                .auto_model_options()
                .iter()
                .map(|option| option.0)
                .collect::<Vec<_>>()),
            [
                AutoInpaintModel::Telea,
                AutoInpaintModel::Harmonic,
                AutoInpaintModel::Lama,
                AutoInpaintModel::Aot,
            ],
            "Mixed leaves the list when the gate turns off"
        );
        assert_eq!(
            tab.read_with(vcx, |tab, cx| tab
                .auto_model_select()
                .read(cx)
                .selected_value()
                .copied()),
            Some(AutoInpaintModel::Telea),
            "the stored Mixed value displays as Telea"
        );
    }

    /// ST-17 (#370): the two Mixed warnings are the legacy amber
    /// lines -- the first inline beside the picker while
    /// auto-inpaint is on, the second on its own line -- and the
    /// restored cards keep their header icon/title/subtitle and the
    /// manual item separator.
    #[gpui_kit::test]
    fn mixed_warnings_are_inline_and_cards_keep_their_chrome(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let mut initial = custom_settings();
        initial.auto_inpaint = true;
        initial.auto_inpaint_model = AutoInpaintModel::Mixed;
        initial.auto_style_detect = false;
        let settings = cx.new(|_| SettingsState::new(initial));
        let (_tab, vcx) = cx.add_window_view(|window, cx| {
            InpaintTab::new(window, cx, settings.clone())
        });
        vcx.update(|window, cx| window.render_frame(cx));

        for selector in [
            "inpaint-auto-card",
            "inpaint-auto-card-icon",
            "inpaint-auto-card-title",
            "inpaint-auto-card-subtitle",
            "inpaint-manual-card",
            "inpaint-manual-card-icon",
            "inpaint-manual-card-title",
            "inpaint-manual-card-subtitle",
            MANUAL_SEPARATOR_SELECTOR,
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "ST-17 card chrome {selector} must draw"
            );
        }

        let row = vcx
            .debug_bounds(AUTO_MODEL_ROW_SELECTOR)
            .expect("the auto-model row draws");
        let picker = vcx
            .debug_bounds(AUTO_MODEL_SELECT_SELECTOR)
            .expect("the auto-model picker draws");
        let inline = vcx
            .debug_bounds(MIXED_WARNING_INLINE_SELECTOR)
            .expect("the inline Mixed warning draws");
        let hint = vcx
            .debug_bounds(MIXED_WARNING_HINT_SELECTOR)
            .expect("the standalone Mixed warning draws");

        let picker_right = f32::from(picker.origin.x) + f32::from(picker.size.width);
        assert!(
            f32::from(inline.origin.x) >= picker_right,
            "the first warning follows the picker in the same row: {:?} vs {picker_right}",
            inline.origin
        );
        let picker_mid = f32::from(picker.origin.y) + f32::from(picker.size.height) / 2.0;
        let inline_mid = f32::from(inline.origin.y) + f32::from(inline.size.height) / 2.0;
        assert!(
            (inline_mid - picker_mid).abs() <= 1.5,
            "the first warning is centered with the picker: {inline_mid} vs {picker_mid}"
        );
        assert!(
            f32::from(hint.origin.y)
                >= f32::from(row.origin.y) + f32::from(row.size.height) - 1.0,
            "the second warning is its own line below the model row: {:?} vs {:?}",
            hint.origin,
            row.origin
        );

        // Auto-inpaint off: the inline warning disappears, the
        // standalone hint stays (the legacy condition reads the
        // stored model only).
        let mut off = custom_settings();
        off.auto_inpaint = false;
        off.auto_inpaint_model = AutoInpaintModel::Mixed;
        off.auto_style_detect = false;
        vcx.update(|_window, cx| {
            settings.update(cx, |state, cx| state.replace(off, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(MIXED_WARNING_INLINE_SELECTOR).is_none());
        assert!(vcx.debug_bounds(MIXED_WARNING_HINT_SELECTOR).is_some());

        // Style detection on: both warnings disappear.
        let mut detected = custom_settings();
        detected.auto_inpaint = true;
        detected.auto_inpaint_model = AutoInpaintModel::Mixed;
        detected.auto_style_detect = true;
        vcx.update(|_window, cx| {
            settings.update(cx, |state, cx| state.replace(detected, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(MIXED_WARNING_INLINE_SELECTOR).is_none());
        assert!(vcx.debug_bounds(MIXED_WARNING_HINT_SELECTOR).is_none());
    }
}
