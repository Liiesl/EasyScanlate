//! Styling defaults and preset settings (issue #114, plan
//! section 8.5; legacy parity: the editor styling panel's
//! fields in ui/src/panel/styling.rs and its preset grid,
//! plus the settings crate's persisted preset store).
//!
//! What "styling defaults" are in current code (verified
//! against settings/src/lib.rs and model/src/style.rs):
//! there is no standalone persisted default-style field in
//! 'Settings'. A style is persisted only as the preset
//! slots in 'Settings::style_presets'
//! ('StylePresets': a 'Vec<Option<EntryStyle>>', five
//! filled built-ins plus three empty slots at factory
//! defaults), while entries with no stored override fall
//! back to 'EntryStyle::default()' in the model. Slot 0 of
//! the factory preset list is exactly that default style.
//! ('Settings::auto_style_detect' is styling-adjacent but
//! is the General tab's switch, #111; it is not duplicated
//! here.)
//!
//! This tab therefore edits the selected preset slot: the
//! retained entity holds a tab-local working copy of the
//! slot's 'EntryStyle' (or 'EntryStyle::default()' for an
//! empty slot), every control commits one field of that
//! copy, and the copy is written back to the same slot
//! through the one foreground write helper
//! ('write_settings', #119/P3-16: persist,
//! revision bump, notify/emit exactly once). Editing an
//! empty slot fills it. Only the edited field mutates, so
//! untouched fields of the stored preset -- including the
//! gradient fields below -- round-trip verbatim. The
//! registry descriptors are static 'fn(&Settings)' readers,
//! so they describe the default preset (slot 0, falling
//! back to 'EntryStyle::default()' when slot 0 is empty):
//! the slot the factory ships as the default style.
//!
//! Fields ported (legacy panel sections, minus gradients):
//! font, alignment, case, auto-size, bold/italic, size,
//! line height, letter spacing, fill (text) color, stroke
//! color + width, background color + corner radius, and
//! shadow enabled/color/direction/distance/feather.
//! Commit clamps match the legacy handlers in
//! src/app/styling.rs and the legacy panel ranges.
//!
//! Boundaries (not this tab):
//! - Gradient editing (text/stroke/background gradient
//!   stops, directions and angles) belongs to the shared
//!   custom color field / editor styling panel (#128,
//!   ADR-0001 D2/D5). This tab edits solid colors as
//!   validated hex text (the #111 aurora precedent) through
//!   the domain 'parse_hex_rgba'/'format_hex_rgba' types;
//!   stored gradient values on a preset are preserved
//!   untouched. No second StylingPanel is built here.
//! - System-font enumeration for the font picker is the
//!   editor panel's job (plan section 8.1/#128 family);
//!   this tab offers the bundled families plus any custom
//!   family already stored in the preset, so a legacy
//!   system-font preset round-trips its selection.
//! - Per-entry styling (applying a style to a selected
//!   entry) is the editor panel, out of scope here.
//! - Presets have no name in the domain type ('EntryStyle'
//!   has no name field and 'StylePresets' stores unnamed
//!   slots), so the legacy rename-less slot model ports
//!   as-is: slots are labelled "Preset N" (derived), and
//!   editing a slot is its replace operation. "Rename"
//!   has no persisted backing to port.
//!
//! Navigation mapping (the decision #110 left to #114):
//! the legacy settings sidebar has no Styling entry and
//! Appearance is owned by the General module (#111), so
//! this module stays registered by id with no navigation
//! tab of its own ('navigation_tabs' remains empty; the
//! registry's first-wins dispatch is unchanged). Because
//! the fields still need a reachable home, 'SettingsView'
//! renders this entity as a section on the Appearance page
//! below the General entity, and descriptor home tab is
//! therefore 'SettingsTab::Appearance'. No sidebar entry
//! is invented and no Appearance field is duplicated.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Window, div, px,
};

use easyscanlate_model::{
    BUNDLED_FONTS, DEFAULT_FONT_FAMILY, EntryStyle, TextAlign, format_hex_rgba, parse_hex_rgba,
};
use easyscanlate_settings::Settings;

use crate::settings_state::{SettingsState, SettingsStateEvent};

use super::super::navigation::SettingsTab;
use super::super::registry::{ControlKind, FieldDescriptor, FieldValidation, FieldValue};
use super::super::write::{SettingsWriteOutcome, write_settings};

/// Section heading.
pub(crate) const TAB_TITLE: &str = "Styling";
/// Section subtitle.
pub(crate) const TAB_SUBTITLE: &str =
    "Defaults for new text entries and your style presets";

/// Width of the select/number/color controls (OCR tab
/// precedent: a named constant, not a raw layout value
/// scattered through render).
const CONTROL_WIDTH: Pixels = px(176.);

/// The eight numeric style fields. The persisted
/// representation is the preset slot's 'EntryStyle'; this
/// enum is only the tab-local dispatch for reading,
/// writing, stepping, and bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumberField {
    FontSize,
    LineHeight,
    LetterSpacing,
    StrokeWidth,
    BgRadius,
    ShadowAngle,
    ShadowDistance,
    ShadowBlur,
}

impl NumberField {
    /// Every numeric field, in render order.
    const ALL: [Self; 8] = [
        Self::FontSize,
        Self::LineHeight,
        Self::LetterSpacing,
        Self::StrokeWidth,
        Self::BgRadius,
        Self::ShadowAngle,
        Self::ShadowDistance,
        Self::ShadowBlur,
    ];

    /// Legacy panel step (src/app/styling.rs handlers and
    /// ui/src/panel/styling.rs ranges).
    fn step(self) -> f64 {
        match self {
            Self::FontSize | Self::BgRadius | Self::ShadowAngle => 1.0,
            Self::LineHeight => 0.1,
            Self::LetterSpacing | Self::StrokeWidth | Self::ShadowDistance | Self::ShadowBlur => {
                0.5
            }
        }
    }

    /// Legacy commit bounds: panel ranges clamped by the
    /// handlers ('font_size.max(1.0)', line-height clamp,
    /// letter-spacing clamp, stroke/radius '.max(0.0)'
    /// with the panel's 50/100 maxima, shadow distance
    /// 0..=50, shadow blur 0..=20, angle normalized).
    fn bounds(self) -> (f32, f32) {
        match self {
            Self::FontSize => (1.0, 500.0),
            Self::LineHeight => (0.5, 3.0),
            Self::LetterSpacing => (0.0, 20.0),
            Self::StrokeWidth => (0.0, 50.0),
            Self::BgRadius => (0.0, 100.0),
            Self::ShadowAngle => (0.0, 360.0),
            Self::ShadowDistance => (0.0, 50.0),
            Self::ShadowBlur => (0.0, 20.0),
        }
    }

    /// The field's value in a style.
    fn value(self, style: &EntryStyle) -> f32 {
        match self {
            Self::FontSize => style.font_size,
            Self::LineHeight => style.line_height,
            Self::LetterSpacing => style.letter_spacing,
            Self::StrokeWidth => style.stroke_width,
            Self::BgRadius => style.bg_radius,
            Self::ShadowAngle => style.shadow_angle,
            Self::ShadowDistance => style.shadow_distance,
            Self::ShadowBlur => style.shadow_blur,
        }
    }

    /// Replace the field's value in a style.
    fn set(self, style: &mut EntryStyle, value: f32) {
        match self {
            Self::FontSize => style.font_size = value,
            Self::LineHeight => style.line_height = value,
            Self::LetterSpacing => style.letter_spacing = value,
            Self::StrokeWidth => style.stroke_width = value,
            Self::BgRadius => style.bg_radius = value,
            Self::ShadowAngle => style.shadow_angle = value,
            Self::ShadowDistance => style.shadow_distance = value,
            Self::ShadowBlur => style.shadow_blur = value,
        }
    }

    /// Placeholder text: the 'EntryStyle::default()' value
    /// (pinned against the model default by tests).
    fn placeholder(self) -> String {
        format_number_value(self.value(&EntryStyle::default()))
    }
}

/// The four solid color fields edited as validated hex
/// text until the shared custom color field (#128) lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorField {
    Text,
    Stroke,
    Bg,
    Shadow,
}

impl ColorField {
    /// Every color field, in render order.
    const ALL: [Self; 4] = [Self::Text, Self::Stroke, Self::Bg, Self::Shadow];

    /// The field's RGBA bytes in a style.
    fn value(self, style: &EntryStyle) -> [u8; 4] {
        match self {
            Self::Text => style.text_color,
            Self::Stroke => style.stroke_color,
            Self::Bg => style.bg_color,
            Self::Shadow => style.shadow_color,
        }
    }

    /// Replace the field's RGBA bytes in a style.
    fn set(self, style: &mut EntryStyle, value: [u8; 4]) {
        match self {
            Self::Text => style.text_color = value,
            Self::Stroke => style.stroke_color = value,
            Self::Bg => style.bg_color = value,
            Self::Shadow => style.shadow_color = value,
        }
    }
}

/// Canonical display text for a style number: integers
/// without a fraction, everything else via the f32
/// shortest form the legacy handlers persisted.
fn format_number_value(value: f32) -> String {
    if value.fract() == 0.0 && value.is_finite() && value.abs() < 1_000_000_000.0 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

/// Parse-on-commit for one numeric field: trimmed finite
/// f32, clamped (angle normalized) to the legacy bounds.
/// 'None' means unparseable: write nothing, revert.
fn canonical_number(field: NumberField, raw: &str) -> Option<f32> {
    let parsed: f32 = raw.trim().parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    if field == NumberField::ShadowAngle {
        return Some(parsed.rem_euclid(360.0));
    }
    let (min, max) = field.bounds();
    Some(parsed.clamp(min, max))
}

/// Parse-on-commit for a color field through the domain
/// hex parser: any accepted spelling (short/long hex,
/// optional '#', or the "None" transparent sentinel)
/// becomes canonical RGBA bytes.
fn canonical_color(raw: &str) -> Option<[u8; 4]> {
    parse_hex_rgba(raw)
}

/// The stored caps mode as offered by the picker: the
/// legacy 'SmallCaps' value renders as uppercase, so it
/// displays (and re-commits) as 'AllCaps' (model parity).
fn effective_caps(caps: easyscanlate_model::CapsMode) -> easyscanlate_model::CapsMode {
    match caps {
        easyscanlate_model::CapsMode::SmallCaps => easyscanlate_model::CapsMode::AllCaps,
        other => other,
    }
}

/// Font families offered by the picker: the bundled
/// families in model order, plus the preset's own family
/// when it is a custom (system) font not in that list, so
/// a legacy preset's selection round-trips.
fn font_options_for(family: Option<&str>) -> Vec<String> {
    let mut options: Vec<String> = BUNDLED_FONTS.iter().map(|family| family.to_string()).collect();
    if let Some(family) = family {
        let family = family.trim();
        if !family.is_empty()
            && !options.iter().any(|option| option.eq_ignore_ascii_case(family))
        {
            options.push(family.to_string());
        }
    }
    options
}

/// The family the picker displays for a style: the stored
/// family, or the model default when unset (the model's
/// 'None' means "app default overlay font").
fn display_font_family(style: &EntryStyle) -> String {
    match style.font_family.as_deref().map(str::trim) {
        Some(family) if !family.is_empty() => family.to_string(),
        _ => DEFAULT_FONT_FAMILY.to_string(),
    }
}

/// Derived slot label. Presets are unnamed in the domain
/// type, so the slot number is the name.
fn preset_label(index: usize, filled: bool) -> String {
    if filled {
        format!("Preset {}", index + 1)
    } else {
        format!("Preset {} (empty)", index + 1)
    }
}

/// One preset dropdown option (slot index + derived label).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PresetOption {
    index: usize,
    label: String,
}

fn preset_options_for(slots: &[Option<EntryStyle>]) -> Vec<PresetOption> {
    slots
        .iter()
        .enumerate()
        .map(|(index, slot)| PresetOption {
            index,
            label: preset_label(index, slot.is_some()),
        })
        .collect()
}

/// One font dropdown option. Local wrapper for the kit
/// item trait (orphan rules; OCR-tab precedent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontOption {
    family: String,
}

impl SearchableListItem for FontOption {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.family.clone())
    }

    fn value(&self) -> &String {
        &self.family
    }
}

/// One alignment dropdown option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AlignOption(TextAlign);

impl SearchableListItem for AlignOption {
    type Value = TextAlign;

    fn title(&self) -> SharedString {
        SharedString::from(self.0.label())
    }

    fn value(&self) -> &TextAlign {
        &self.0
    }
}

/// Alignment options in the model's label order.
fn align_options() -> Vec<AlignOption> {
    TextAlign::LABELS
        .iter()
        .map(|label| AlignOption(TextAlign::from_label(label)))
        .collect()
}

/// One caps dropdown option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CapsOption(easyscanlate_model::CapsMode);

impl SearchableListItem for CapsOption {
    type Value = easyscanlate_model::CapsMode;

    fn title(&self) -> SharedString {
        SharedString::from(self.0.label())
    }

    fn value(&self) -> &easyscanlate_model::CapsMode {
        &self.0
    }
}

/// Caps modes offered by the picker, in legacy order.
/// 'SmallCaps' is a legacy loaded value only (see
/// 'effective_caps'); the model does not offer it in new
/// picks.
fn caps_options() -> Vec<CapsOption> {
    use easyscanlate_model::CapsMode;
    [CapsMode::None, CapsMode::AllCaps, CapsMode::TitleCase]
        .into_iter()
        .map(CapsOption)
        .collect()
}

/// One preset dropdown option extracted for the kit trait.
impl SearchableListItem for PresetOption {
    type Value = usize;

    fn title(&self) -> SharedString {
        SharedString::from(self.label.clone())
    }

    fn value(&self) -> &usize {
        &self.index
    }
}

/// The default preset the registry descriptors summarize:
/// slot 0 when filled, else the model fallback style
/// entries without an override already use.
fn default_preset_style(settings: &Settings) -> EntryStyle {
    settings.style_presets.get(0).unwrap_or_default()
}

fn filled_preset_count(settings: &Settings) -> usize {
    settings
        .style_presets
        .as_slice()
        .iter()
        .filter(|slot| slot.is_some())
        .count()
}

// Descriptor value accessors: static readers over the
// default preset (see module docs).

fn font_family_value(settings: &Settings) -> FieldValue {
    FieldValue::Choice(display_font_family(&default_preset_style(settings)))
}

fn text_align_value(settings: &Settings) -> FieldValue {
    FieldValue::Choice(default_preset_style(settings).text_align.label().to_string())
}

fn caps_value(settings: &Settings) -> FieldValue {
    FieldValue::Choice(effective_caps(default_preset_style(settings).caps).label().to_string())
}

fn auto_size_value(settings: &Settings) -> FieldValue {
    FieldValue::Bool(default_preset_style(settings).auto_size)
}

fn bold_value(settings: &Settings) -> FieldValue {
    FieldValue::Bool(default_preset_style(settings).bold)
}

fn italic_value(settings: &Settings) -> FieldValue {
    FieldValue::Bool(default_preset_style(settings).italic)
}

fn font_size_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).font_size))
}

fn line_height_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).line_height))
}

fn letter_spacing_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).letter_spacing))
}

fn text_color_value(settings: &Settings) -> FieldValue {
    FieldValue::Text(format_hex_rgba(default_preset_style(settings).text_color))
}

fn stroke_color_value(settings: &Settings) -> FieldValue {
    FieldValue::Text(format_hex_rgba(default_preset_style(settings).stroke_color))
}

fn stroke_width_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).stroke_width))
}

fn bg_color_value(settings: &Settings) -> FieldValue {
    FieldValue::Text(format_hex_rgba(default_preset_style(settings).bg_color))
}

fn bg_radius_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).bg_radius))
}

fn shadow_enabled_value(settings: &Settings) -> FieldValue {
    FieldValue::Bool(default_preset_style(settings).shadow_enabled)
}

fn shadow_color_value(settings: &Settings) -> FieldValue {
    FieldValue::Text(format_hex_rgba(default_preset_style(settings).shadow_color))
}

fn shadow_angle_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).shadow_angle))
}

fn shadow_distance_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).shadow_distance))
}

fn shadow_blur_value(settings: &Settings) -> FieldValue {
    FieldValue::Number(f64::from(default_preset_style(settings).shadow_blur))
}

fn preset_value(settings: &Settings) -> FieldValue {
    FieldValue::Choice(preset_label(0, settings.style_presets.get(0).is_some()))
}

fn preset_count_value(settings: &Settings) -> FieldValue {
    let count = filled_preset_count(settings);
    FieldValue::Choice(if count == 1 {
        "1 preset".to_string()
    } else {
        format!("{count} presets")
    })
}

/// Field descriptors owned by this tab, in render order
/// (typography, fill/stroke, background, shadow, presets).
/// Home tab is Appearance: 'SettingsView' hosts this
/// section on the Appearance page (see module docs).
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "style_font_family",
        label: "Font",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "font", "family", "typeface", "default"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
        value_accessor: font_family_value,
    },
    FieldDescriptor {
        id: "style_text_align",
        label: "Alignment",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "align", "alignment", "circular", "center", "left", "right"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
        value_accessor: text_align_value,
    },
    FieldDescriptor {
        id: "style_caps",
        label: "Case",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "caps", "case", "uppercase", "allcaps", "titlecase"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
        value_accessor: caps_value,
    },
    FieldDescriptor {
        id: "style_auto_size",
        label: "Auto size",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "auto", "size", "fit", "automatic"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: auto_size_value,
    },
    FieldDescriptor {
        id: "style_bold",
        label: "Bold",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "bold", "weight"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: bold_value,
    },
    FieldDescriptor {
        id: "style_italic",
        label: "Italic",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "italic", "slant"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: italic_value,
    },
    FieldDescriptor {
        id: "style_font_size",
        label: "Size",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "font", "size", "fixed", "pixels"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 1.0, max: 500.0 },
        value_accessor: font_size_value,
    },
    FieldDescriptor {
        id: "style_line_height",
        label: "Line height",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "line", "height", "spacing", "leading"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.5, max: 3.0 },
        value_accessor: line_height_value,
    },
    FieldDescriptor {
        id: "style_letter_spacing",
        label: "Letter spacing",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "letter", "spacing", "tracking", "glyph"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 20.0 },
        value_accessor: letter_spacing_value,
    },
    FieldDescriptor {
        id: "style_text_color",
        label: "Fill color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
        value_accessor: text_color_value,
    },
    FieldDescriptor {
        id: "style_stroke_color",
        label: "Stroke color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
        value_accessor: stroke_color_value,
    },
    FieldDescriptor {
        id: "style_stroke_width",
        label: "Stroke width",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "width", "thickness"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 50.0 },
        value_accessor: stroke_width_value,
    },
    FieldDescriptor {
        id: "style_bg_color",
        label: "Background color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "color", "hex", "bubble"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
        value_accessor: bg_color_value,
    },
    FieldDescriptor {
        id: "style_bg_radius",
        label: "Corner radius",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "corner", "radius", "rounded"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 100.0 },
        value_accessor: bg_radius_value,
    },
    FieldDescriptor {
        id: "style_shadow_enabled",
        label: "Shadow",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "enabled", "drop"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: shadow_enabled_value,
    },
    FieldDescriptor {
        id: "style_shadow_color",
        label: "Shadow color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
        value_accessor: shadow_color_value,
    },
    FieldDescriptor {
        id: "style_shadow_angle",
        label: "Shadow direction",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "direction", "angle", "degrees"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 360.0 },
        value_accessor: shadow_angle_value,
    },
    FieldDescriptor {
        id: "style_shadow_distance",
        label: "Shadow distance",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "distance", "offset"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 50.0 },
        value_accessor: shadow_distance_value,
    },
    FieldDescriptor {
        id: "style_shadow_blur",
        label: "Shadow feather",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "feather", "blur", "softness"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 20.0 },
        value_accessor: shadow_blur_value,
    },
    FieldDescriptor {
        id: "style_preset",
        label: "Preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "slot", "saved"],
        control_kind: ControlKind::Select,
        validation: FieldValidation::None,
        value_accessor: preset_value,
    },
    FieldDescriptor {
        id: "style_preset_add",
        label: "Add preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "add", "save", "new", "plus"],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
        value_accessor: preset_count_value,
    },
    FieldDescriptor {
        id: "style_preset_remove",
        label: "Remove preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "remove", "delete", "clear", "empty"],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
        value_accessor: preset_count_value,
    },
];

/// Create one numeric field's retained InputState,
/// seeded with its working value and configured with the
/// field stepper/bounds.
fn number_input(
    window: &mut Window,
    cx: &mut Context<StylingTab>,
    field: NumberField,
    value: f32,
) -> Entity<InputState> {
    let (min, max) = field.bounds();
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(format_number_value(value))
            .placeholder(field.placeholder())
            .step(field.step())
            .min(f64::from(min))
            .max(f64::from(max))
    })
}

/// Create one color field's retained InputState, seeded
/// with the canonical hex text for its RGBA bytes.
fn color_input(
    window: &mut Window,
    cx: &mut Context<StylingTab>,
    field: ColorField,
    value: [u8; 4],
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(format_hex_rgba(value))
            .placeholder(format_hex_rgba(field.value(&EntryStyle::default())))
    })
}

fn input_is_focused(input: &Entity<InputState>, window: &mut Window, cx: &App) -> bool {
    input.read(cx).focus_handle(cx).is_focused(window)
}

/// Retained Styling section entity: the preset/font/
/// alignment/case selects, eight number inputs, four hex
/// color inputs, and the working style copy they edit.
/// Created once by 'SettingsView'; rendering only reads
/// the handles and the working copy.
pub(crate) struct StylingTab {
    settings: Entity<SettingsState>,
    /// Tab-local working copy of the selected slot's
    /// style (or the model default for an empty slot).
    working: EntryStyle,
    /// Selected preset slot index (tab-local; the stored
    /// format persists no selection).
    selected_preset: usize,
    font_select: Entity<SelectState<SearchableVec<FontOption>>>,
    align_select: Entity<SelectState<Vec<AlignOption>>>,
    caps_select: Entity<SelectState<Vec<CapsOption>>>,
    preset_select: Entity<SelectState<Vec<PresetOption>>>,
    font_size_input: Entity<InputState>,
    line_height_input: Entity<InputState>,
    letter_spacing_input: Entity<InputState>,
    stroke_width_input: Entity<InputState>,
    bg_radius_input: Entity<InputState>,
    shadow_angle_input: Entity<InputState>,
    shadow_distance_input: Entity<InputState>,
    shadow_blur_input: Entity<InputState>,
    text_color_input: Entity<InputState>,
    stroke_color_input: Entity<InputState>,
    bg_color_input: Entity<InputState>,
    shadow_color_input: Entity<InputState>,
    /// Font families currently loaded into the select
    /// (rebuilt when a custom family appears).
    font_options: Vec<String>,
    /// Preset options currently loaded into the select
    /// (rebuilt when slots change shape).
    preset_options: Vec<PresetOption>,
    write_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl StylingTab {
    /// Create the section once, seeding every control
    /// from preset slot 0 (the default preset) of the
    /// shell-owned settings snapshot.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
    ) -> Self {
        let snapshot = settings.read(cx).settings().clone();
        let slots: Vec<Option<EntryStyle>> = snapshot.style_presets.as_slice().to_vec();
        let working = slots
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        let selected_preset = 0usize;

        let font_options = font_options_for(working.font_family.as_deref());
        let display_family = display_font_family(&working);
        let font_row = font_options
            .iter()
            .position(|family| family == &display_family)
            .unwrap_or(0);
        let font_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    font_options
                        .iter()
                        .map(|family| FontOption {
                            family: family.clone(),
                        })
                        .collect::<Vec<FontOption>>(),
                ),
                Some(IndexPath::new(font_row)),
                window,
                cx,
            )
        });

        let align_opts = align_options();
        let align_row = align_opts
            .iter()
            .position(|option| option.0 == working.text_align)
            .unwrap_or(0);
        let align_select = cx.new(|cx| {
            SelectState::new(align_opts, Some(IndexPath::new(align_row)), window, cx)
        });

        let caps_opts = caps_options();
        let effective = effective_caps(working.caps);
        let caps_row = caps_opts
            .iter()
            .position(|option| option.0 == effective)
            .unwrap_or(0);
        let caps_select =
            cx.new(|cx| SelectState::new(caps_opts, Some(IndexPath::new(caps_row)), window, cx));

        let preset_options = preset_options_for(&slots);
        let preset_row = (!preset_options.is_empty()).then_some(selected_preset);
        let preset_select = cx.new(|cx| {
            SelectState::new(
                preset_options.clone(),
                preset_row.map(IndexPath::new),
                window,
                cx,
            )
        });

        let font_size_input = number_input(window, cx, NumberField::FontSize, working.font_size);
        let line_height_input =
            number_input(window, cx, NumberField::LineHeight, working.line_height);
        let letter_spacing_input = number_input(
            window,
            cx,
            NumberField::LetterSpacing,
            working.letter_spacing,
        );
        let stroke_width_input =
            number_input(window, cx, NumberField::StrokeWidth, working.stroke_width);
        let bg_radius_input = number_input(window, cx, NumberField::BgRadius, working.bg_radius);
        let shadow_angle_input =
            number_input(window, cx, NumberField::ShadowAngle, working.shadow_angle);
        let shadow_distance_input =
            number_input(window, cx, NumberField::ShadowDistance, working.shadow_distance);
        let shadow_blur_input =
            number_input(window, cx, NumberField::ShadowBlur, working.shadow_blur);
        let text_color_input = color_input(window, cx, ColorField::Text, working.text_color);
        let stroke_color_input = color_input(window, cx, ColorField::Stroke, working.stroke_color);
        let bg_color_input = color_input(window, cx, ColorField::Bg, working.bg_color);
        let shadow_color_input =
            color_input(window, cx, ColorField::Shadow, working.shadow_color);

        let mut subscriptions = Vec::with_capacity(17);
        subscriptions.push(cx.subscribe_in(
            &font_select,
            window,
            |this, _state, event: &SelectEvent<SearchableVec<FontOption>>, window, cx| {
                let SelectEvent::Confirm(value) = event;
                if let Some(family) = value {
                    this.select_font(family.clone(), window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &align_select,
            window,
            |this, _state, event: &SelectEvent<Vec<AlignOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(align)) = event {
                    let align = *align;
                    this.select_text_align(align, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &caps_select,
            window,
            |this, _state, event: &SelectEvent<Vec<CapsOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(caps)) = event {
                    let caps = *caps;
                    this.select_caps(caps, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &preset_select,
            window,
            |this, _state, event: &SelectEvent<Vec<PresetOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(index)) = event {
                    let index = *index;
                    this.select_preset(index, window, cx);
                }
            },
        ));
        for field in NumberField::ALL {
            let input = match field {
                NumberField::FontSize => font_size_input.clone(),
                NumberField::LineHeight => line_height_input.clone(),
                NumberField::LetterSpacing => letter_spacing_input.clone(),
                NumberField::StrokeWidth => stroke_width_input.clone(),
                NumberField::BgRadius => bg_radius_input.clone(),
                NumberField::ShadowAngle => shadow_angle_input.clone(),
                NumberField::ShadowDistance => shadow_distance_input.clone(),
                NumberField::ShadowBlur => shadow_blur_input.clone(),
            };
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, _state, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        this.commit_number(field, window, cx);
                    }
                },
            ));
        }
        for field in ColorField::ALL {
            let input = match field {
                ColorField::Text => text_color_input.clone(),
                ColorField::Stroke => stroke_color_input.clone(),
                ColorField::Bg => bg_color_input.clone(),
                ColorField::Shadow => shadow_color_input.clone(),
            };
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, _state, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        this.commit_color(field, window, cx);
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &settings,
            window,
            |this, _state, event: &SettingsStateEvent, window, cx| {
                if matches!(event, SettingsStateEvent::Changed { .. }) {
                    this.sync_from_settings(window, cx);
                }
            },
        ));

        Self {
            settings,
            working,
            selected_preset,
            font_select,
            align_select,
            caps_select,
            preset_select,
            font_size_input,
            line_height_input,
            letter_spacing_input,
            stroke_width_input,
            bg_radius_input,
            shadow_angle_input,
            shadow_distance_input,
            shadow_blur_input,
            text_color_input,
            stroke_color_input,
            bg_color_input,
            shadow_color_input,
            font_options,
            preset_options,
            write_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// The shell-owned settings entity this section
    /// commits through.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// The tab-local working copy of the selected slot.
    #[cfg(test)]
    pub(crate) fn working_style(&self) -> &EntryStyle {
        &self.working
    }

    /// The selected preset slot index.
    #[cfg(test)]
    pub(crate) fn selected_preset(&self) -> usize {
        self.selected_preset
    }

    /// The retained font select state handle.
    #[cfg(test)]
    pub(crate) fn font_state(&self) -> &Entity<SelectState<SearchableVec<FontOption>>> {
        &self.font_select
    }

    /// The retained number input handle for 'field'.
    pub(crate) fn input_for(&self, field: NumberField) -> &Entity<InputState> {
        match field {
            NumberField::FontSize => &self.font_size_input,
            NumberField::LineHeight => &self.line_height_input,
            NumberField::LetterSpacing => &self.letter_spacing_input,
            NumberField::StrokeWidth => &self.stroke_width_input,
            NumberField::BgRadius => &self.bg_radius_input,
            NumberField::ShadowAngle => &self.shadow_angle_input,
            NumberField::ShadowDistance => &self.shadow_distance_input,
            NumberField::ShadowBlur => &self.shadow_blur_input,
        }
    }

    /// The retained hex input handle for 'field'.
    pub(crate) fn color_input_for(&self, field: ColorField) -> &Entity<InputState> {
        match field {
            ColorField::Text => &self.text_color_input,
            ColorField::Stroke => &self.stroke_color_input,
            ColorField::Bg => &self.bg_color_input,
            ColorField::Shadow => &self.shadow_color_input,
        }
    }

    /// Persist the working copy into the selected slot
    /// through the settings write helper (#119): one call
    /// persists once and notifies/emits once. Returns
    /// whether the write persisted (an unchanged persisted
    /// form counts as persisted: the copy already matches
    /// the store).
    fn persist_working(&mut self, cx: &mut Context<Self>) -> bool {
        let index = self.selected_preset;
        let style = self.working.clone();
        match write_settings(&self.settings, cx, |s| {
            s.style_presets.replace(index, style)
        }) {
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

    /// Mutate the working copy and persist it to the
    /// selected slot, restoring the previous copy when
    /// the write fails (the entity never claims a change
    /// the store did not accept). A mutation that leaves
    /// the copy unchanged writes nothing.
    fn apply_working(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut EntryStyle),
    ) -> bool {
        let previous = self.working.clone();
        mutate(&mut self.working);
        if self.working == previous {
            return true;
        }
        if self.persist_working(cx) {
            true
        } else {
            self.working = previous;
            cx.notify();
            false
        }
    }

    /// Set an input's text without committing (the
    /// resulting Change event is ignored by the commit
    /// subscriptions, so this cannot loop).
    fn set_input_text(
        &self,
        input: &Entity<InputState>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |state, cx| state.set_value(text, window, cx));
    }

    /// Rebuild the font select items when 'family' is not
    /// among them (a custom family from a stored preset),
    /// so the selection can always be shown truthfully.
    fn ensure_font_options(&mut self, window: &mut Window, cx: &mut Context<Self>, family: &str) {
        if self.font_options.iter().any(|option| option == family) {
            return;
        }
        let options = font_options_for(Some(family));
        self.font_options.clone_from(&options);
        let items: Vec<FontOption> = options
            .into_iter()
            .map(|family| FontOption { family })
            .collect();
        self.font_select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
        });
    }

    /// Rebuild the preset select items when the slot
    /// shape changed, keeping the selection on the
    /// selected slot.
    fn refresh_preset_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = {
            let slots = self.settings.read(cx).settings().style_presets.as_slice();
            preset_options_for(slots)
        };
        if options != self.preset_options {
            self.preset_options.clone_from(&options);
            self.preset_select.update(cx, |state, cx| {
                state.set_items(options, window, cx);
            });
        }
        let selected = self.selected_preset;
        if self.preset_select.read(cx).selected_value().copied() != Some(selected) {
            self.preset_select.update(cx, |state, cx| {
                state.set_selected_value(&selected, window, cx);
            });
        }
    }

    /// Reseed every retained control from the working
    /// copy. With 'force', every text is overwritten
    /// (preset switches); without it, a focused text
    /// input keeps its in-progress draft (the settings
    /// sync path; blur commits the draft afterwards).
    fn seed_controls(&mut self, window: &mut Window, cx: &mut Context<Self>, force: bool) {
        let selected = self.selected_preset;
        if self.preset_select.read(cx).selected_value().copied() != Some(selected) {
            self.preset_select.update(cx, |state, cx| {
                state.set_selected_value(&selected, window, cx);
            });
        }
        let display_family = display_font_family(&self.working);
        self.ensure_font_options(window, cx, &display_family);
        if self.font_select.read(cx).selected_value().cloned() != Some(display_family.clone()) {
            let family = display_family.clone();
            self.font_select.update(cx, |state, cx| {
                state.set_selected_value(&family, window, cx);
            });
        }
        let align = self.working.text_align;
        if self.align_select.read(cx).selected_value().copied() != Some(align) {
            self.align_select.update(cx, |state, cx| {
                state.set_selected_value(&align, window, cx);
            });
        }
        let caps = effective_caps(self.working.caps);
        if self.caps_select.read(cx).selected_value().copied() != Some(caps) {
            self.caps_select.update(cx, |state, cx| {
                state.set_selected_value(&caps, window, cx);
            });
        }
        for field in NumberField::ALL {
            let input = self.input_for(field).clone();
            if !force && input_is_focused(&input, window, cx) {
                continue;
            }
            let text = format_number_value(field.value(&self.working));
            if input.read(cx).value().to_string() != text {
                self.set_input_text(&input, text, window, cx);
            }
        }
        for field in ColorField::ALL {
            let input = self.color_input_for(field).clone();
            if !force && input_is_focused(&input, window, cx) {
                continue;
            }
            let text = format_hex_rgba(field.value(&self.working));
            if input.read(cx).value().to_string() != text {
                self.set_input_text(&input, text, window, cx);
            }
        }
    }

    /// Reload the working copy and controls from the
    /// stored presets after an external 'Changed' (the
    /// editor panel writes presets too). Programmatic
    /// sets emit no Confirm/commit events, so this
    /// cannot loop into writes; focused inputs keep
    /// their draft text.
    fn sync_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slots: Vec<Option<EntryStyle>> = self
            .settings
            .read(cx)
            .settings()
            .style_presets
            .as_slice()
            .to_vec();
        if slots.is_empty() {
            self.selected_preset = 0;
            self.working = EntryStyle::default();
        } else {
            if self.selected_preset >= slots.len() {
                self.selected_preset = slots.len() - 1;
            }
            self.working = slots
                .get(self.selected_preset)
                .cloned()
                .flatten()
                .unwrap_or_default();
        }
        let options = preset_options_for(&slots);
        if options != self.preset_options {
            self.preset_options.clone_from(&options);
            self.preset_select.update(cx, |state, cx| {
                state.set_items(options, window, cx);
            });
        }
        self.seed_controls(window, cx, false);
        cx.notify();
    }

    /// Select a preset slot (Confirm handler and test
    /// seam): load its style (or the model default for an
    /// empty slot) and reseed every control. Selection is
    /// tab-local state; nothing is persisted.
    pub(crate) fn select_preset(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (clamped, stored) = {
            let presets = &self.settings.read(cx).settings().style_presets;
            let clamped = if presets.len() == 0 {
                0
            } else {
                index.min(presets.len() - 1)
            };
            (clamped, presets.get(clamped).unwrap_or_default())
        };
        self.selected_preset = clamped;
        self.working = stored;
        self.seed_controls(window, cx, true);
        cx.notify();
    }

    /// Add the working style as a new preset (button
    /// handler and test seam): fills the first empty
    /// slot or appends, then selects the new slot. One
    /// persisted write.
    pub(crate) fn add_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let target = {
            let slots = self.settings.read(cx).settings().style_presets.as_slice();
            slots.iter().position(|slot| slot.is_none()).unwrap_or(slots.len())
        };
        let style = self.working.clone();
        let result = write_settings(&self.settings, cx, |s| s.style_presets.add(style));
        match result {
            SettingsWriteOutcome::Written { .. } | SettingsWriteOutcome::Unchanged => {
                self.selected_preset = target;
                self.write_error = None;
                self.refresh_preset_options(window, cx);
                self.seed_controls(window, cx, true);
                cx.notify();
                true
            }
            SettingsWriteOutcome::Failed { error } => {
                self.write_error = Some(error);
                cx.notify();
                false
            }
        }
    }

    /// Remove the selected preset (button handler and
    /// test seam): empties the slot and resets the
    /// working copy to the model default. Removing an
    /// already-empty slot writes nothing. One persisted
    /// write when a preset was present.
    pub(crate) fn remove_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let filled = {
            let slots = self.settings.read(cx).settings().style_presets.as_slice();
            slots
                .get(self.selected_preset)
                .map(|slot| slot.is_some())
                .unwrap_or(false)
        };
        if !filled {
            return true;
        }
        let index = self.selected_preset;
        let result = write_settings(&self.settings, cx, |s| s.style_presets.remove(index));
        match result {
            SettingsWriteOutcome::Written { .. } | SettingsWriteOutcome::Unchanged => {
                self.working = EntryStyle::default();
                self.write_error = None;
                self.refresh_preset_options(window, cx);
                self.seed_controls(window, cx, true);
                cx.notify();
                true
            }
            SettingsWriteOutcome::Failed { error } => {
                self.write_error = Some(error);
                cx.notify();
                false
            }
        }
    }

    /// Font select handler: persist the chosen family
    /// into the selected slot; on failure the select is
    /// put back on the stored family.
    pub(crate) fn select_font(
        &mut self,
        family: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_font_options(window, cx, &family);
        let ok = self.apply_working(cx, |style| {
            style.font_family = Some(family.clone());
        });
        if !ok {
            let display = display_font_family(&self.working);
            self.font_select.update(cx, |state, cx| {
                state.set_selected_value(&display, window, cx);
            });
        }
        ok
    }

    /// Alignment select handler (see 'select_font').
    pub(crate) fn select_text_align(
        &mut self,
        align: TextAlign,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ok = self.apply_working(cx, |style| style.text_align = align);
        if !ok {
            let stored = self.working.text_align;
            self.align_select.update(cx, |state, cx| {
                state.set_selected_value(&stored, window, cx);
            });
        }
        ok
    }

    /// Case select handler (see 'select_font'). The
    /// legacy stored 'SmallCaps' re-commits as 'AllCaps'
    /// when the user picks a case (see 'effective_caps').
    pub(crate) fn select_caps(
        &mut self,
        caps: easyscanlate_model::CapsMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ok = self.apply_working(cx, |style| style.caps = caps);
        if !ok {
            let stored = effective_caps(self.working.caps);
            self.caps_select.update(cx, |state, cx| {
                state.set_selected_value(&stored, window, cx);
            });
        }
        ok
    }

    /// Auto-size switch handler.
    pub(crate) fn set_auto_size(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply_working(cx, |style| style.auto_size = value)
    }

    /// Bold switch handler.
    pub(crate) fn set_bold(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply_working(cx, |style| style.bold = value)
    }

    /// Italic switch handler.
    pub(crate) fn set_italic(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply_working(cx, |style| style.italic = value)
    }

    /// Shadow switch handler.
    pub(crate) fn set_shadow_enabled(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply_working(cx, |style| style.shadow_enabled = value)
    }

    /// Commit one numeric field (Blur/Enter handler and
    /// test seam): parse and clamp the in-progress text,
    /// persist a changed value exactly once, and normalize
    /// the display to the canonical (or, when
    /// unparseable, reverted working) string.
    pub(crate) fn commit_number(
        &mut self,
        field: NumberField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.input_for(field).clone();
        let raw = input.read(cx).value().to_string();
        let current = field.value(&self.working);
        match canonical_number(field, &raw) {
            Some(value) if value != current => {
                let previous = self.working.clone();
                field.set(&mut self.working, value);
                if self.persist_working(cx) {
                    self.set_input_text(&input, format_number_value(value), window, cx);
                } else {
                    self.working = previous;
                    self.set_input_text(&input, format_number_value(current), window, cx);
                }
                cx.notify();
            }
            Some(value) => {
                let canonical = format_number_value(value);
                if raw.trim() != canonical {
                    self.set_input_text(&input, canonical, window, cx);
                    cx.notify();
                }
            }
            None => {
                self.set_input_text(&input, format_number_value(current), window, cx);
                cx.notify();
            }
        }
    }

    /// Commit one color field (Blur/Enter handler and
    /// test seam): parse through the domain hex parser,
    /// persist changed bytes exactly once, normalize the
    /// display to the canonical hex (or revert when
    /// unparseable).
    pub(crate) fn commit_color(
        &mut self,
        field: ColorField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.color_input_for(field).clone();
        let raw = input.read(cx).value().to_string();
        let current = field.value(&self.working);
        match canonical_color(&raw) {
            Some(value) if value != current => {
                let previous = self.working.clone();
                field.set(&mut self.working, value);
                if self.persist_working(cx) {
                    self.set_input_text(&input, format_hex_rgba(value), window, cx);
                } else {
                    self.working = previous;
                    self.set_input_text(&input, format_hex_rgba(current), window, cx);
                }
                cx.notify();
            }
            Some(value) => {
                let canonical = format_hex_rgba(value);
                if raw.trim() != canonical {
                    self.set_input_text(&input, canonical, window, cx);
                    cx.notify();
                }
            }
            None => {
                self.set_input_text(&input, format_hex_rgba(current), window, cx);
                cx.notify();
            }
        }
    }

    fn card(&self, cx: &mut App, title: &'static str, subtitle: &'static str) -> gpui_kit::Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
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
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(help.to_string()),
            )
    }

    /// One select row: label + helper with the select on
    /// the right (OCR-tab precedent).
    fn select_row(
        &self,
        cx: &mut Context<Self>,
        label: &'static str,
        helper: &'static str,
        control: impl IntoElement,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().child(label))
                    .child(div().w(CONTROL_WIDTH).child(control)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(helper.to_string()),
            )
    }

    /// One numeric row: label + helper with the
    /// NumberInput on the right.
    fn number_row(&self, field: NumberField, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, helper) = match field {
            NumberField::FontSize => (
                "Size",
                "Fixed text size in image pixels (1-500). Only used while Auto size is off.",
            ),
            NumberField::LineHeight => {
                ("Line height", "Relative line-height multiplier (0.5-3.0).")
            }
            NumberField::LetterSpacing => (
                "Letter spacing",
                "Extra space between glyphs in image pixels (0-20).",
            ),
            NumberField::StrokeWidth => (
                "Stroke width",
                "Stroke thickness in image pixels (0-50; 0 disables the stroke).",
            ),
            NumberField::BgRadius => (
                "Corner radius",
                "Background corner radius in image pixels (0-100).",
            ),
            NumberField::ShadowAngle => {
                ("Shadow direction", "Direction in degrees (0-360).")
            }
            NumberField::ShadowDistance => {
                ("Shadow distance", "Offset distance in image pixels (0-50).")
            }
            NumberField::ShadowBlur => (
                "Shadow feather",
                "Feather/blur radius in image pixels (0-20; 0 is a hard shadow).",
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().child(label))
                    .child(
                        div().w(CONTROL_WIDTH).child(
                            NumberInput::new(self.input_for(field))
                                .small()
                                .accessibility_label(label),
                        ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(helper.to_string()),
            )
    }

    /// One hex color row: label + helper with the hex
    /// input on the right. The visual picker is the
    /// shared custom color field (#128); until it lands
    /// these rows edit the domain hex form directly.
    fn color_row(&self, field: ColorField, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, helper) = match field {
            ColorField::Text => ("Fill color", "Solid text fill as hex (e.g. #000000) or None."),
            ColorField::Stroke => {
                ("Stroke color", "Outline color as hex (e.g. #000000) or None.")
            }
            ColorField::Bg => {
                ("Background color", "Bubble background as hex (e.g. #FFFFFF) or None.")
            }
            ColorField::Shadow => (
                "Shadow color",
                "Shadow color as hex with alpha (e.g. #000000BF) or None.",
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().child(label))
                    .child(div().w(CONTROL_WIDTH).child(Input::new(self.color_input_for(field)))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(helper.to_string()),
            )
    }

    fn render_presets_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        self.card(cx, "Presets", "Saved styles you can apply from the editor")
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().child("Preset"))
                    .child(
                        div().w(CONTROL_WIDTH).child(
                            Select::new(&self.preset_select)
                                .small()
                                .accessibility_label("Preset"),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .debug_selector(|| "styling-preset-add".to_string())
                            .child(
                                Button::new("styling-preset-add")
                                    .label("Add preset")
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.add_preset(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .debug_selector(|| "styling-preset-remove".to_string())
                            .child(
                                Button::new("styling-preset-remove")
                                    .label("Remove preset")
                                    .on_click(cx.listener(|this, _event, window, cx| {
                                        this.remove_preset(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        "Edits save to the selected slot; editing an empty slot fills it. \
                         Preset 1 starts as the app default style. Presets are unnamed \
                         slots, so the slot number is the name.",
                    ),
            )
    }

    fn render_typography_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let auto_size = self.working.auto_size;
        let bold = self.working.bold;
        let italic = self.working.italic;
        self.card(cx, "Typography", "Font, alignment, case and spacing")
            .child(self.select_row(
                cx,
                "Font",
                "Bundled families, plus any custom family already stored in this preset.",
                Select::new(&self.font_select)
                    .small()
                    .accessibility_label("Font"),
            ))
            .child(self.select_row(
                cx,
                "Alignment",
                "Circular lays text along the bubble's ellipse; Left, Center and Right align straight.",
                Select::new(&self.align_select)
                    .small()
                    .accessibility_label("Alignment"),
            ))
            .child(self.select_row(
                cx,
                "Case",
                "Transforms the text before layout.",
                Select::new(&self.caps_select)
                    .small()
                    .accessibility_label("Case"),
            ))
            .child(self.switch_row(
                cx,
                "styling-auto-size",
                "Auto size",
                "Fit the text to its box automatically. The fixed Size below is used only while this is off.",
                auto_size,
                Self::set_auto_size,
            ))
            .child(self.switch_row(
                cx,
                "styling-bold",
                "Bold",
                "Draw the text bold.",
                bold,
                Self::set_bold,
            ))
            .child(self.switch_row(
                cx,
                "styling-italic",
                "Italic",
                "Draw the text italic.",
                italic,
                Self::set_italic,
            ))
            .child(self.number_row(NumberField::FontSize, cx))
            .child(self.number_row(NumberField::LineHeight, cx))
            .child(self.number_row(NumberField::LetterSpacing, cx))
    }

    fn render_fill_stroke_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.card(cx, "Fill & Stroke", "Text fill and outline")
            .child(self.color_row(ColorField::Text, cx))
            .child(self.color_row(ColorField::Stroke, cx))
            .child(self.number_row(NumberField::StrokeWidth, cx))
    }

    fn render_background_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.card(cx, "Background", "Bubble fill and corner radius")
            .child(self.color_row(ColorField::Bg, cx))
            .child(self.number_row(NumberField::BgRadius, cx))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        "Gradient backgrounds are edited from the editor's styling panel; \
                         colors saved here keep any gradient settings untouched.",
                    ),
            )
    }

    fn render_shadow_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.working.shadow_enabled;
        self.card(cx, "Shadow", "Drop shadow for the text")
            .child(self.switch_row(
                cx,
                "styling-shadow-enabled",
                "Enabled",
                "Draw a drop shadow behind the text.",
                enabled,
                Self::set_shadow_enabled,
            ))
            .child(self.color_row(ColorField::Shadow, cx))
            .child(self.number_row(NumberField::ShadowAngle, cx))
            .child(self.number_row(NumberField::ShadowDistance, cx))
            .child(self.number_row(NumberField::ShadowBlur, cx))
    }
}

impl Render for StylingTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().child(TAB_TITLE))
                    .child(div().text_sm().text_color(muted).child(TAB_SUBTITLE)),
            )
            .child(self.render_presets_card(cx))
            .child(self.render_typography_card(cx))
            .child(self.render_fill_stroke_card(cx))
            .child(self.render_background_card(cx))
            .child(self.render_shadow_card(cx));
        if let Some(error) = &self.write_error {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(SharedString::from(format!(
                        "Could not save settings: {error}"
                    ))),
            );
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, VisualTestContext};

    use easyscanlate_model::CapsMode;
    use easyscanlate_settings::StylePresets;

    use super::super::super::registry::{FieldValue, filter_fields};
    use super::*;

    fn ids() -> Vec<&'static str> {
        DESCRIPTORS.iter().map(|field| field.id).collect()
    }

    #[test]
    fn descriptors_cover_every_styling_default_in_render_order() {
        assert_eq!(TAB_TITLE, "Styling");
        assert_eq!(
            ids(),
            [
                "style_font_family",
                "style_text_align",
                "style_caps",
                "style_auto_size",
                "style_bold",
                "style_italic",
                "style_font_size",
                "style_line_height",
                "style_letter_spacing",
                "style_text_color",
                "style_stroke_color",
                "style_stroke_width",
                "style_bg_color",
                "style_bg_radius",
                "style_shadow_enabled",
                "style_shadow_color",
                "style_shadow_angle",
                "style_shadow_distance",
                "style_shadow_blur",
                "style_preset",
                "style_preset_add",
                "style_preset_remove",
            ]
        );
        assert!(
            DESCRIPTORS.iter().all(|field| field.tab == SettingsTab::Appearance),
            "every styling descriptor homes on Appearance"
        );
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::Select);
        assert_eq!(DESCRIPTORS[3].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[6].control_kind, ControlKind::NumberInput);
        assert_eq!(DESCRIPTORS[9].control_kind, ControlKind::ColorField);
        assert_eq!(DESCRIPTORS[20].control_kind, ControlKind::Action);
        assert_eq!(
            DESCRIPTORS[6].validation,
            FieldValidation::Range { min: 1.0, max: 500.0 }
        );
        assert_eq!(
            DESCRIPTORS[7].validation,
            FieldValidation::Range { min: 0.5, max: 3.0 }
        );
        assert_eq!(
            DESCRIPTORS[16].validation,
            FieldValidation::Range { min: 0.0, max: 360.0 }
        );
        assert_eq!(DESCRIPTORS[9].validation, FieldValidation::NonEmpty);
    }

    #[test]
    fn descriptor_values_match_entry_style_default() {
        let settings = Settings::default();
        let values: Vec<FieldValue> =
            DESCRIPTORS.iter().map(|field| field.value(&settings)).collect();
        assert_eq!(
            values,
            [
                FieldValue::Choice("Anime Ace".to_string()),
                FieldValue::Choice("Circular".to_string()),
                FieldValue::Choice("None".to_string()),
                FieldValue::Bool(true),
                FieldValue::Bool(false),
                FieldValue::Bool(false),
                FieldValue::Number(14.0),
                FieldValue::Number(f64::from(1.2f32)),
                FieldValue::Number(0.0),
                FieldValue::Text("#000000".to_string()),
                FieldValue::Text("#000000".to_string()),
                FieldValue::Number(0.0),
                FieldValue::Text("#FFFFFF".to_string()),
                FieldValue::Number(0.0),
                FieldValue::Bool(false),
                FieldValue::Text("#000000BF".to_string()),
                FieldValue::Number(135.0),
                FieldValue::Number(0.0),
                FieldValue::Number(0.0),
                FieldValue::Choice("Preset 1".to_string()),
                FieldValue::Choice("5 presets".to_string()),
                FieldValue::Choice("5 presets".to_string()),
            ]
        );
        for field in NumberField::ALL {
            assert_eq!(
                field.placeholder(),
                format_number_value(field.value(&EntryStyle::default())),
                "{field:?} placeholder is the model default"
            );
        }
    }

    #[test]
    fn descriptor_accessors_read_slot_zero_and_fall_back_to_default() {
        let mut custom = EntryStyle::default();
        custom.font_size = 22.0;
        custom.font_family = Some("Komika Boo".to_string());
        custom.caps = CapsMode::SmallCaps;
        let mut presets = StylePresets::default_presets();
        presets.replace(0, custom.clone());
        let mut later = EntryStyle::default();
        later.font_size = 30.0;
        presets.replace(1, later);
        let settings = Settings {
            style_presets: presets,
            ..Settings::default()
        };
        assert_eq!(DESCRIPTORS[6].value(&settings), FieldValue::Number(22.0));
        assert_eq!(
            DESCRIPTORS[0].value(&settings),
            FieldValue::Choice("Komika Boo".to_string())
        );
        assert_eq!(
            DESCRIPTORS[2].value(&settings),
            FieldValue::Choice("AllCaps".to_string())
        );

        let mut presets = StylePresets::default_presets();
        presets.remove(0);
        let settings = Settings {
            style_presets: presets,
            ..Settings::default()
        };
        assert_eq!(DESCRIPTORS[6].value(&settings), FieldValue::Number(14.0));
        assert_eq!(
            DESCRIPTORS[19].value(&settings),
            FieldValue::Choice("Preset 1 (empty)".to_string())
        );
        assert_eq!(
            DESCRIPTORS[20].value(&settings),
            FieldValue::Choice("4 presets".to_string())
        );
    }

    #[test]
    fn descriptors_search_by_legacy_keywords() {
        let found = |query: &str| -> Vec<&'static str> {
            filter_fields(DESCRIPTORS, query)
                .into_iter()
                .map(|field| field.id)
                .collect()
        };
        assert_eq!(found(""), ids(), "blank query matches every styling field");
        assert_eq!(found("font"), ["style_font_family", "style_font_size"]);
        assert_eq!(found("letter spacing"), ["style_letter_spacing"]);
        assert_eq!(found("shadow feather"), ["style_shadow_blur"]);
        assert_eq!(found("corner"), ["style_bg_radius"]);
        assert_eq!(found("stroke width"), ["style_stroke_width"]);
        assert_eq!(found("caps"), ["style_caps"]);
        assert_eq!(
            found("preset"),
            ["style_preset", "style_preset_add", "style_preset_remove"]
        );
        assert!(found("ocr").is_empty(), "no styling field matches other tabs terms");
    }

    #[test]
    fn commit_validation_numbers_match_legacy_clamps() {
        let commit = |field: NumberField, raw: &str| canonical_number(field, raw);
        assert_eq!(commit(NumberField::FontSize, "20"), Some(20.0));
        assert_eq!(commit(NumberField::FontSize, "0"), Some(1.0));
        assert_eq!(commit(NumberField::FontSize, "999"), Some(500.0));
        assert_eq!(commit(NumberField::FontSize, "abc"), None);
        assert_eq!(commit(NumberField::FontSize, ""), None);
        assert_eq!(commit(NumberField::LineHeight, "1.5"), Some(1.5));
        assert_eq!(commit(NumberField::LineHeight, "9"), Some(3.0));
        assert_eq!(commit(NumberField::LineHeight, "-1"), Some(0.5));
        assert_eq!(commit(NumberField::LetterSpacing, "-2"), Some(0.0));
        assert_eq!(commit(NumberField::LetterSpacing, "99"), Some(20.0));
        assert_eq!(commit(NumberField::LetterSpacing, "inf"), None);
        assert_eq!(commit(NumberField::StrokeWidth, "-1"), Some(0.0));
        assert_eq!(commit(NumberField::StrokeWidth, "99"), Some(50.0));
        assert_eq!(commit(NumberField::BgRadius, "999"), Some(100.0));
        assert_eq!(commit(NumberField::ShadowAngle, "370"), Some(10.0));
        assert_eq!(commit(NumberField::ShadowAngle, "-90"), Some(270.0));
        assert_eq!(commit(NumberField::ShadowAngle, "135"), Some(135.0));
        assert_eq!(commit(NumberField::ShadowDistance, "999"), Some(50.0));
        assert_eq!(commit(NumberField::ShadowBlur, "999"), Some(20.0));
        assert_eq!(commit(NumberField::ShadowBlur, "NaN"), None);
    }

    #[test]
    fn color_values_round_trip_through_domain_hex() {
        assert_eq!(canonical_color("#11223380"), Some([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(canonical_color("112233"), Some([0x11, 0x22, 0x33, 255]));
        assert_eq!(canonical_color("None"), Some([0, 0, 0, 0]));
        assert_eq!(canonical_color("#12"), None);
        assert_eq!(canonical_color(""), None);
        let style = EntryStyle::default();
        for field in ColorField::ALL {
            let bytes = field.value(&style);
            assert_eq!(parse_hex_rgba(&format_hex_rgba(bytes)), Some(bytes));
        }
        for bytes in [[255, 128, 0, 255], [0x12, 0x34, 0x56, 0x80], [0, 0, 0, 0]] {
            assert_eq!(parse_hex_rgba(&format_hex_rgba(bytes)), Some(bytes));
        }
    }

    #[test]
    fn preset_labels_font_options_and_caps_display() {
        assert_eq!(preset_label(0, true), "Preset 1");
        assert_eq!(preset_label(5, false), "Preset 6 (empty)");
        let bundled = font_options_for(None);
        assert_eq!(bundled.len(), BUNDLED_FONTS.len());
        assert_eq!(bundled[0], easyscanlate_model::DEFAULT_FONT_FAMILY);
        let with_custom = font_options_for(Some("Arial"));
        assert_eq!(with_custom.last().map(String::as_str), Some("Arial"));
        let with_bundled = font_options_for(Some("anime ace"));
        assert_eq!(with_bundled.len(), BUNDLED_FONTS.len());
        let unset = EntryStyle {
            font_family: None,
            ..EntryStyle::default()
        };
        assert_eq!(display_font_family(&unset), "Anime Ace");
        assert_eq!(effective_caps(CapsMode::SmallCaps), CapsMode::AllCaps);
        assert_eq!(effective_caps(CapsMode::TitleCase), CapsMode::TitleCase);
    }

    fn setup<'a>(
        cx: &'a mut TestAppContext,
        settings: Settings,
    ) -> (Entity<StylingTab>, Entity<SettingsState>, &'a mut VisualTestContext) {
        cx.update(crate::bootstrap::init_app);
        let settings = cx.update(|cx| cx.new(|_| SettingsState::new(settings)));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            StylingTab::new(window, cx, settings.clone())
        });
        (tab, settings, vcx)
    }

    fn restore_store(
        cx: &mut VisualTestContext,
        settings: &Entity<SettingsState>,
        original: Settings,
    ) {
        settings.update(cx, |state, cx| {
            let _ = state.update(|s| *s = original, cx);
        });
    }

    fn persisted(cx: &mut VisualTestContext, settings: &Entity<SettingsState>) -> Settings {
        settings.read_with(cx, |state, _cx| state.settings().clone())
    }

    fn revision(cx: &mut VisualTestContext, settings: &Entity<SettingsState>) -> u64 {
        settings.read_with(cx, |state, _cx| state.revision())
    }

    fn number_text(
        cx: &mut VisualTestContext,
        tab: &Entity<StylingTab>,
        field: NumberField,
    ) -> String {
        let input = tab.read_with(cx, |tab, _cx| tab.input_for(field).clone());
        input.read_with(cx, |state, _cx| state.value().to_string())
    }

    fn set_number_text(
        cx: &mut VisualTestContext,
        tab: &Entity<StylingTab>,
        field: NumberField,
        value: &str,
    ) {
        let input = tab.read_with(cx, |tab, _cx| tab.input_for(field).clone());
        let value = value.to_string();
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn commit_number(cx: &mut VisualTestContext, tab: &Entity<StylingTab>, field: NumberField) {
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.commit_number(field, window, cx))
        });
    }

    fn color_text(
        cx: &mut VisualTestContext,
        tab: &Entity<StylingTab>,
        field: ColorField,
    ) -> String {
        let input = tab.read_with(cx, |tab, _cx| tab.color_input_for(field).clone());
        input.read_with(cx, |state, _cx| state.value().to_string())
    }

    fn set_color_text(
        cx: &mut VisualTestContext,
        tab: &Entity<StylingTab>,
        field: ColorField,
        value: &str,
    ) {
        let input = tab.read_with(cx, |tab, _cx| tab.color_input_for(field).clone());
        let value = value.to_string();
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    fn commit_color(cx: &mut VisualTestContext, tab: &Entity<StylingTab>, field: ColorField) {
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.commit_color(field, window, cx))
        });
    }

    #[gpui_kit::test]
    fn tab_seeds_controls_from_default_preset(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.settings().entity_id()),
            settings.entity_id(),
            "the section commits through the handle it was constructed with"
        );
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.working_style().clone()),
            EntryStyle::default(),
            "slot 0 factory preset is the model default style"
        );
        assert_eq!(tab.read_with(vcx, |tab, _cx| tab.selected_preset()), 0);
        assert_eq!(number_text(vcx, &tab, NumberField::FontSize), "14");
        assert_eq!(number_text(vcx, &tab, NumberField::LineHeight), "1.2");
        assert_eq!(number_text(vcx, &tab, NumberField::ShadowAngle), "135");
        assert_eq!(color_text(vcx, &tab, ColorField::Text), "#000000");
        assert_eq!(color_text(vcx, &tab, ColorField::Bg), "#FFFFFF");
        assert_eq!(color_text(vcx, &tab, ColorField::Shadow), "#000000BF");
        let family = tab.read_with(vcx, |tab, cx| {
            tab.font_state().read(cx).selected_value().cloned()
        });
        assert_eq!(family, Some("Anime Ace".to_string()));
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn number_commit_persists_once_clamps_and_reverts_invalid(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        set_number_text(vcx, &tab, NumberField::FontSize, "0");
        commit_number(vcx, &tab, NumberField::FontSize);
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.font_size),
            Some(1.0)
        );
        assert_eq!(number_text(vcx, &tab, NumberField::FontSize), "1");
        assert_eq!(revision(vcx, &settings), 1, "one coherent write, one notify");
        commit_number(vcx, &tab, NumberField::FontSize);
        assert_eq!(revision(vcx, &settings), 1);
        set_number_text(vcx, &tab, NumberField::FontSize, "");
        commit_number(vcx, &tab, NumberField::FontSize);
        assert_eq!(revision(vcx, &settings), 1);
        assert_eq!(number_text(vcx, &tab, NumberField::FontSize), "1");
        set_number_text(vcx, &tab, NumberField::LineHeight, "9");
        commit_number(vcx, &tab, NumberField::LineHeight);
        assert_eq!(
            persisted(vcx, &settings)
                .style_presets
                .get(0)
                .map(|s| s.line_height),
            Some(3.0)
        );
        assert_eq!(revision(vcx, &settings), 2);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn color_commit_round_trips_domain_hex(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        set_color_text(vcx, &tab, ColorField::Text, "#11223380");
        commit_color(vcx, &tab, ColorField::Text);
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.text_color),
            Some([0x11, 0x22, 0x33, 0x80])
        );
        assert_eq!(color_text(vcx, &tab, ColorField::Text), "#11223380");
        assert_eq!(revision(vcx, &settings), 1);
        set_color_text(vcx, &tab, ColorField::Text, "None");
        commit_color(vcx, &tab, ColorField::Text);
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.text_color),
            Some([0, 0, 0, 0])
        );
        assert_eq!(revision(vcx, &settings), 2);
        set_color_text(vcx, &tab, ColorField::Text, "#12");
        commit_color(vcx, &tab, ColorField::Text);
        assert_eq!(revision(vcx, &settings), 2);
        assert_eq!(color_text(vcx, &tab, ColorField::Text), "None");
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn switches_and_selects_persist_once_to_selected_slot(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_bold(true, cx);
            });
        });
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.bold),
            Some(true)
        );
        assert_eq!(revision(vcx, &settings), 1);
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_bold(true, cx);
            });
        });
        assert_eq!(revision(vcx, &settings), 1);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_font("Komika Boo".to_string(), window, cx));
        });
        assert_eq!(
            persisted(vcx, &settings)
                .style_presets
                .get(0)
                .and_then(|s| s.font_family),
            Some("Komika Boo".to_string())
        );
        assert_eq!(revision(vcx, &settings), 2);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_text_align(TextAlign::Center, window, cx));
        });
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.text_align),
            Some(TextAlign::Center)
        );
        assert_eq!(revision(vcx, &settings), 3);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_caps(CapsMode::AllCaps, window, cx));
        });
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(0).map(|s| s.caps),
            Some(CapsMode::AllCaps)
        );
        assert_eq!(revision(vcx, &settings), 4);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn select_preset_loads_slot_and_edits_stay_in_slot(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_preset(1, window, cx));
        });
        assert_eq!(tab.read_with(vcx, |tab, _cx| tab.selected_preset()), 1);
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.working_style().bg_color),
            [0, 0, 0, 255]
        );
        assert_eq!(color_text(vcx, &tab, ColorField::Bg), "#000000");
        assert_eq!(revision(vcx, &settings), 0, "selection is tab-local, no write");
        set_number_text(vcx, &tab, NumberField::FontSize, "20");
        commit_number(vcx, &tab, NumberField::FontSize);
        let stored = persisted(vcx, &settings);
        assert_eq!(stored.style_presets.get(1).map(|s| s.font_size), Some(20.0));
        assert_eq!(
            stored.style_presets.get(0).map(|s| s.font_size),
            Some(14.0),
            "slot 0 untouched by a slot 1 edit"
        );
        assert_eq!(revision(vcx, &settings), 1);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn editing_an_empty_slot_fills_it(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        assert!(
            persisted(vcx, &settings).style_presets.get(5).is_none(),
            "factory slot 5 is empty"
        );
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.select_preset(5, window, cx));
        });
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.working_style().clone()),
            EntryStyle::default(),
            "an empty slot edits from the model default"
        );
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_italic(true, cx);
            });
        });
        let filled = persisted(vcx, &settings).style_presets.get(5).expect("slot filled");
        assert!(filled.italic);
        assert_eq!(filled.font_size, 14.0);
        assert_eq!(revision(vcx, &settings), 1);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn add_and_remove_preset_persist_once_each(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        let added = tab.read_with(vcx, |tab, _cx| tab.working_style().clone());
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.add_preset(window, cx);
            });
        });
        assert_eq!(tab.read_with(vcx, |tab, _cx| tab.selected_preset()), 5);
        assert_eq!(
            persisted(vcx, &settings).style_presets.get(5),
            Some(added.clone()),
            "the working style was saved into the first empty slot"
        );
        assert_eq!(revision(vcx, &settings), 1);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.remove_preset(window, cx);
            });
        });
        assert!(
            persisted(vcx, &settings).style_presets.get(5).is_none(),
            "remove empties the slot"
        );
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.working_style().clone()),
            EntryStyle::default()
        );
        assert_eq!(revision(vcx, &settings), 2);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.remove_preset(window, cx);
            });
        });
        assert_eq!(revision(vcx, &settings), 2);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn external_preset_change_syncs_controls_without_extra_write(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        settings.update(vcx, |state, cx| {
            let _ = state.update(
                |s| {
                    let mut style = s.style_presets.get(0).unwrap_or_default();
                    style.font_size = 22.0;
                    s.style_presets.replace(0, style);
                },
                cx,
            );
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(revision(vcx, &settings), 1, "sync must not write back");
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.working_style().font_size),
            22.0
        );
        assert_eq!(number_text(vcx, &tab, NumberField::FontSize), "22");
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn editing_a_preset_preserves_its_gradient_fields(cx: &mut TestAppContext) {
        let mut styled = EntryStyle::default();
        styled.text_gradient = true;
        styled.gradient_a = [10, 20, 30, 255];
        styled.gradient_b = [40, 50, 60, 255];
        styled.stroke_gradient = true;
        styled.stroke_gradient_b = [1, 2, 3, 4];
        styled.bg_gradient = true;
        styled.bg_gradient_a = [7, 8, 9, 255];
        let mut presets = StylePresets::default_presets();
        presets.replace(0, styled.clone());
        let seed = Settings {
            style_presets: presets,
            ..Settings::default()
        };
        let (tab, settings, vcx) = setup(cx, seed);
        set_number_text(vcx, &tab, NumberField::FontSize, "18");
        commit_number(vcx, &tab, NumberField::FontSize);
        let stored = persisted(vcx, &settings).style_presets.get(0).expect("slot 0");
        assert_eq!(stored.font_size, 18.0);
        assert_eq!(stored.text_gradient, styled.text_gradient);
        assert_eq!(stored.gradient_a, styled.gradient_a);
        assert_eq!(stored.gradient_b, styled.gradient_b);
        assert_eq!(stored.stroke_gradient, styled.stroke_gradient);
        assert_eq!(stored.stroke_gradient_b, styled.stroke_gradient_b);
        assert_eq!(stored.bg_gradient, styled.bg_gradient);
        assert_eq!(stored.bg_gradient_a, styled.bg_gradient_a);
        restore_store(vcx, &settings, Settings::default());
    }
}