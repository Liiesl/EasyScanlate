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
//! registry descriptors are static search metadata only
//! (#302); the entity's controls render and edit the default
//! preset (slot 0, falling back to 'EntryStyle::default()'
//! when slot 0 is empty), the slot the factory ships as the
//! default style.
//!
//! Fields ported (legacy panel sections): font, alignment,
//! case, auto-size, bold/italic, size, line height, letter
//! spacing, fill (text) color or gradient, stroke color or
//! gradient + width, background color or gradient + corner
//! radius, and shadow enabled/color/direction/distance/
//! feather. Commit clamps match the legacy handlers in
//! src/app/styling.rs and the legacy panel ranges.
//!
//! Control parity with the Iced editor panel (ST-18):
//! - Every color is a swatch + full picker (kit ColorPicker
//!   popover) plus the validated hex entry.
//! - Fill, stroke and background have a Gradient switch and
//!   start/end picker fields with the angle, so a gradient
//!   preset edits and displays its gradient instead of the
//!   unused solid colour. Solid values round-trip untouched
//!   while the gradient is on, and the Shadow stays
//!   solid-only (legacy parity).
//! - The font picker lists Featured bundled families and all
//!   installed system families, previewing every family row
//!   in its own face; a stored family missing from the live
//!   list stays selectable.
//! - Bold/Italic are gated on the bundled family's faces
//!   (cosmic-text's database, the face inventory the
//!   renderer uses) and act as an exclusive switcher when
//!   the family has Bold + Italic but no BoldItalic face.
//!   System families report full support optimistically:
//!   GPUI's text system exposes family names but no face
//!   inventory, so their missing faces cannot be detected
//!   (recorded as an accepted deviation in the P8 audit).
//! - Alignment and case are four- and two-way segmented
//!   buttons; presets render as swatch tiles (solid or
//!   gradient bubble with the preset's "Aa") instead of a
//!   dropdown.
//!
//! Boundaries (not this tab):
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

use std::collections::HashMap;
use std::sync::OnceLock;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::color_picker::{
    ColorPicker, ColorPickerEvent, ColorPickerState, ColorSelect,
};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App, AppContext as _, Background, Context, Entity, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Rgba, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, linear_color_stop,
    linear_gradient, px,
};

use easyscanlate_model::{
    ALL_FONTS_LABEL, BUNDLED_FONTS, CapsMode, DEFAULT_FONT_FAMILY, EntryStyle,
    FEATURED_FONTS_LABEL, TextAlign, format_hex_rgba, parse_hex_rgba, partition_featured_fonts,
};

use crate::settings_state::{SettingsState, SettingsStateEvent};

use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches,
};
use super::super::card::{card, plain_separator};
use super::super::write::{SettingsWriteOutcome, write_settings};
use crate::shell::theme::{TEXT_LABEL, TEXT_SMALL};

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
    TextGradientAngle,
    StrokeWidth,
    StrokeGradientAngle,
    BgRadius,
    BgGradientAngle,
    ShadowAngle,
    ShadowDistance,
    ShadowBlur,
}

impl NumberField {
    /// Every numeric field, in render order.
    const ALL: [Self; 11] = [
        Self::FontSize,
        Self::LineHeight,
        Self::LetterSpacing,
        Self::TextGradientAngle,
        Self::StrokeWidth,
        Self::StrokeGradientAngle,
        Self::BgRadius,
        Self::BgGradientAngle,
        Self::ShadowAngle,
        Self::ShadowDistance,
        Self::ShadowBlur,
    ];

    /// Legacy panel step (src/app/styling.rs handlers and
    /// ui/src/panel/styling.rs ranges).
    fn step(self) -> f64 {
        match self {
            Self::FontSize
            | Self::BgRadius
            | Self::ShadowAngle
            | Self::TextGradientAngle
            | Self::StrokeGradientAngle
            | Self::BgGradientAngle => 1.0,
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
            Self::TextGradientAngle | Self::StrokeGradientAngle | Self::BgGradientAngle => {
                (0.0, 360.0)
            }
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
            Self::TextGradientAngle => style.gradient_angle,
            Self::StrokeWidth => style.stroke_width,
            Self::StrokeGradientAngle => style.stroke_gradient_angle,
            Self::BgRadius => style.bg_radius,
            Self::BgGradientAngle => style.bg_gradient_angle,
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
            Self::TextGradientAngle => style.gradient_angle = value,
            Self::StrokeWidth => style.stroke_width = value,
            Self::StrokeGradientAngle => style.stroke_gradient_angle = value,
            Self::BgRadius => style.bg_radius = value,
            Self::BgGradientAngle => style.bg_gradient_angle = value,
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

/// The four color fields. Text, stroke and background carry a
/// two-stop gradient mode; shadows are solid-only.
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

    /// The gradient-capable fields, in render order
    /// (shadows are solid-only, legacy parity).
    const GRADIENT: [Self; 3] = [Self::Text, Self::Stroke, Self::Bg];

    /// Stable id fragment for debug selectors and control ids.
    fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Stroke => "stroke",
            Self::Bg => "bg",
            Self::Shadow => "shadow",
        }
    }

    /// Whether this field has a stored gradient mode.
    fn gradient_capable(self) -> bool {
        !matches!(self, Self::Shadow)
    }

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

    /// Whether the style draws this field as a gradient.
    fn gradient(self, style: &EntryStyle) -> bool {
        match self {
            Self::Text => style.text_gradient,
            Self::Stroke => style.stroke_gradient,
            Self::Bg => style.bg_gradient,
            Self::Shadow => false,
        }
    }

    /// Toggle the gradient mode (shadows ignore it).
    fn set_gradient(self, style: &mut EntryStyle, enabled: bool) {
        match self {
            Self::Text => style.text_gradient = enabled,
            Self::Stroke => style.stroke_gradient = enabled,
            Self::Bg => style.bg_gradient = enabled,
            Self::Shadow => {}
        }
    }

    /// One gradient stop's RGBA bytes.
    fn gradient_stop(self, style: &EntryStyle, stop: GradientStop) -> [u8; 4] {
        match (self, stop) {
            (Self::Text, GradientStop::Start) => style.gradient_a,
            (Self::Text, GradientStop::End) => style.gradient_b,
            (Self::Stroke, GradientStop::Start) => style.stroke_gradient_a,
            (Self::Stroke, GradientStop::End) => style.stroke_gradient_b,
            (Self::Bg, GradientStop::Start) => style.bg_gradient_a,
            (Self::Bg, GradientStop::End) => style.bg_gradient_b,
            (Self::Shadow, _) => self.value(style),
        }
    }

    /// Replace one gradient stop's RGBA bytes.
    fn set_gradient_stop(self, style: &mut EntryStyle, stop: GradientStop, value: [u8; 4]) {
        match (self, stop) {
            (Self::Text, GradientStop::Start) => style.gradient_a = value,
            (Self::Text, GradientStop::End) => style.gradient_b = value,
            (Self::Stroke, GradientStop::Start) => style.stroke_gradient_a = value,
            (Self::Stroke, GradientStop::End) => style.stroke_gradient_b = value,
            (Self::Bg, GradientStop::Start) => style.bg_gradient_a = value,
            (Self::Bg, GradientStop::End) => style.bg_gradient_b = value,
            (Self::Shadow, _) => {}
        }
    }

    /// The gradient angle in degrees.
    fn gradient_angle(self, style: &EntryStyle) -> f32 {
        match self {
            Self::Text => style.gradient_angle,
            Self::Stroke => style.stroke_gradient_angle,
            Self::Bg => style.bg_gradient_angle,
            Self::Shadow => 0.0,
        }
    }

    /// The numeric field editing this field's gradient angle.
    fn gradient_angle_field(self) -> Option<NumberField> {
        match self {
            Self::Text => Some(NumberField::TextGradientAngle),
            Self::Stroke => Some(NumberField::StrokeGradientAngle),
            Self::Bg => Some(NumberField::BgGradientAngle),
            Self::Shadow => None,
        }
    }

}

/// One end of a two-stop gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GradientStop {
    Start,
    End,
}

impl GradientStop {
    const ALL: [Self; 2] = [Self::Start, Self::End];
}

/// The value a retained color picker edits: a solid field
/// or one gradient stop of a gradient-capable field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerTarget {
    Solid(ColorField),
    Gradient(ColorField, GradientStop),
}

impl PickerTarget {
    fn value(self, style: &EntryStyle) -> [u8; 4] {
        match self {
            Self::Solid(field) => field.value(style),
            Self::Gradient(field, stop) => field.gradient_stop(style, stop),
        }
    }

    fn set(self, style: &mut EntryStyle, value: [u8; 4]) {
        match self {
            Self::Solid(field) => field.set(style, value),
            Self::Gradient(field, stop) => field.set_gradient_stop(style, stop, value),
        }
    }

}

/// Convert domain RGBA bytes to a GPUI color at the UI boundary.
fn rgba_to_hsla([r, g, b, a]: [u8; 4]) -> Hsla {
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
    .into()
}

/// Convert a picked GPUI color back to domain RGBA bytes.
fn hsla_to_rgba(color: Hsla) -> [u8; 4] {
    let rgba: Rgba = color.into();
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b),
        channel(rgba.a),
    ]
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
    if matches!(
        field,
        NumberField::ShadowAngle
            | NumberField::TextGradientAngle
            | NumberField::StrokeGradientAngle
            | NumberField::BgGradientAngle
    ) {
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

/// All font families the text system can resolve, with the
/// bundled families guaranteed present (they are registered
/// before the first window).
fn installed_font_families(cx: &App) -> Vec<String> {
    let mut families = cx.text_system().all_font_names();
    for bundled in BUNDLED_FONTS {
        if !families
            .iter()
            .any(|family| family.eq_ignore_ascii_case(bundled))
        {
            families.push((*bundled).to_string());
        }
    }
    families.sort_unstable();
    families.dedup();
    families
}

/// Picker items: the Featured group in bundled order, then
/// All fonts deduped against it. A stored family missing
/// from the live list (not yet loaded, or removed from the
/// system) stays selectable in All fonts. Group headers are
/// non-interactive rows; every family row previews in its
/// own face through the item trait's row renderer.
fn font_items(installed: &[String], current: Option<&str>) -> Vec<FontOption> {
    let (featured_ix, rest_ix) = partition_featured_fonts(installed);
    let mut featured: Vec<String> = featured_ix
        .iter()
        .map(|&index| installed[index].clone())
        .collect();
    let mut rest: Vec<String> = rest_ix
        .iter()
        .map(|&index| installed[index].clone())
        .collect();
    if let Some(current) = current.map(str::trim)
        && !current.is_empty()
        && !installed
            .iter()
            .any(|family| family.eq_ignore_ascii_case(current))
        && !featured
            .iter()
            .any(|family| family.eq_ignore_ascii_case(current))
        && !rest
            .iter()
            .any(|family| family.eq_ignore_ascii_case(current))
    {
        rest.push(current.to_string());
    }
    featured.dedup();

    let mut items = Vec::with_capacity(2 + featured.len() + rest.len());
    items.push(FontOption::header(FEATURED_FONTS_LABEL));
    items.extend(featured.into_iter().map(FontOption::family));
    items.push(FontOption::header(ALL_FONTS_LABEL));
    items.extend(rest.into_iter().map(FontOption::family));
    items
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

/// Face availability for the family the style actually renders in
/// (an unset family resolves to the model default).
fn style_font_support(style: &EntryStyle) -> FontSupport {
    let family = display_font_family(style);
    font_support(Some(family.as_str()))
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

/// One font dropdown row: a non-selectable group header or
/// a family whose row previews in its own face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontOption {
    family: String,
    header: bool,
}

impl FontOption {
    fn header(label: &str) -> Self {
        Self {
            family: label.to_string(),
            header: true,
        }
    }

    fn family(family: String) -> Self {
        Self {
            family,
            header: false,
        }
    }

    /// The dropdown row: a muted group header, or the family name
    /// previewed in its own face.
    fn row(&self, cx: &App) -> gpui_kit::Div {
        if self.header {
            div()
                .text_size(TEXT_SMALL)
                .text_color(cx.theme().muted_foreground)
                .child(self.title())
        } else {
            div()
                .font_family(SharedString::from(self.family.clone()))
                .child(self.title())
        }
    }
}

impl SearchableListItem for FontOption {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.family.clone())
    }

    fn value(&self) -> &String {
        &self.family
    }

    fn disabled(&self) -> bool {
        self.header
    }

    fn matches(&self, query: &str) -> bool {
        if self.header {
            query.trim().is_empty()
        } else {
            self.family
                .to_lowercase()
                .contains(&query.to_lowercase())
        }
    }

    fn render(&self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.row(cx)
    }

    fn render_highlighted(
        &self,
        _query: &str,
        _window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        self.row(cx)
    }
}

/// Per-family Bold/Italic face availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontSupport {
    has_bold: bool,
    has_italic: bool,
    has_bold_italic: bool,
}

impl FontSupport {
    fn full() -> Self {
        Self {
            has_bold: true,
            has_italic: true,
            has_bold_italic: true,
        }
    }

    /// True when Bold and Italic exist separately but no combined
    /// BoldItalic face exists: the two toggles act as an exclusive
    /// switcher (enabling one clears the other), legacy parity.
    fn is_exclusive(self) -> bool {
        self.has_bold && self.has_italic && !self.has_bold_italic
    }
}

/// Bold/Italic availability for a family. The bundled faces are
/// scanned once with cosmic-text's font database (the same data the
/// renderer uses). System families have no face inventory exposed by
/// GPUI's text system, so they report full support optimistically
/// (legacy behavior for not-yet-loaded families).
fn font_support(family: Option<&str>) -> FontSupport {
    let Some(family) = family.map(str::trim).filter(|family| !family.is_empty()) else {
        return FontSupport::full();
    };
    bundled_font_support(family).unwrap_or_else(FontSupport::full)
}

fn bundled_font_support(family: &str) -> Option<FontSupport> {
    use cosmic_text::fontdb::{Database, Style};

    static SUPPORT: OnceLock<HashMap<String, FontSupport>> = OnceLock::new();
    let support = SUPPORT.get_or_init(|| {
        let mut database = Database::new();
        for bytes in crate::fonts::BUNDLED_FONT_FACES {
            database.load_font_data(bytes.to_vec());
        }
        let mut support: HashMap<String, FontSupport> = HashMap::new();
        for face in database.faces() {
            let bold = face.weight.0 >= 600;
            let italic = matches!(face.style, Style::Italic | Style::Oblique);
            for (name, _) in &face.families {
                let entry = support
                    .entry(name.to_lowercase())
                    .or_insert(FontSupport {
                        has_bold: false,
                        has_italic: false,
                        has_bold_italic: false,
                    });
                entry.has_bold |= bold;
                entry.has_italic |= italic;
                entry.has_bold_italic |= bold && italic;
            }
        }
        support
    });
    support.get(&family.to_lowercase()).copied()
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
    },
    FieldDescriptor {
        id: "style_text_align",
        label: "Alignment",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "align", "alignment", "circular", "center", "left", "right"],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_caps",
        label: "Case",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "caps", "case", "uppercase", "allcaps", "titlecase"],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_auto_size",
        label: "Auto size",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "auto", "size", "fit", "automatic"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_bold",
        label: "Bold",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "bold", "weight"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_italic",
        label: "Italic",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "italic", "slant"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_font_size",
        label: "Size",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "font", "size", "fixed", "pixels"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 1.0, max: 500.0 },
    },
    FieldDescriptor {
        id: "style_line_height",
        label: "Line height",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "line", "height", "spacing", "leading"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.5, max: 3.0 },
    },
    FieldDescriptor {
        id: "style_letter_spacing",
        label: "Letter spacing",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "letter", "spacing", "tracking", "glyph"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 20.0 },
    },
    FieldDescriptor {
        id: "style_text_gradient",
        label: "Fill gradient",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "gradient", "two", "color"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_text_color",
        label: "Fill color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_text_gradient_a",
        label: "Fill gradient start",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "gradient", "start", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_text_gradient_b",
        label: "Fill gradient end",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "gradient", "end", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_text_gradient_angle",
        label: "Fill gradient angle",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "fill", "text", "gradient", "angle", "direction"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 360.0 },
    },
    FieldDescriptor {
        id: "style_stroke_gradient",
        label: "Stroke gradient",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "gradient", "two", "color"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_stroke_color",
        label: "Stroke color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_stroke_gradient_a",
        label: "Stroke gradient start",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "gradient", "start", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_stroke_gradient_b",
        label: "Stroke gradient end",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "gradient", "end", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_stroke_gradient_angle",
        label: "Stroke gradient angle",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "gradient", "angle", "direction"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 360.0 },
    },
    FieldDescriptor {
        id: "style_stroke_width",
        label: "Stroke width",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "stroke", "outline", "width", "thickness"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 50.0 },
    },
    FieldDescriptor {
        id: "style_bg_gradient",
        label: "Background gradient",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "bubble", "gradient", "two", "color"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_bg_color",
        label: "Background color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "color", "hex", "bubble"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_bg_gradient_a",
        label: "Background gradient start",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "bubble", "gradient", "start", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_bg_gradient_b",
        label: "Background gradient end",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "bubble", "gradient", "end", "color"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_bg_gradient_angle",
        label: "Background gradient angle",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "bg", "bubble", "gradient", "angle", "direction"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 360.0 },
    },
    FieldDescriptor {
        id: "style_bg_radius",
        label: "Corner radius",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "background", "corner", "radius", "rounded"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 100.0 },
    },
    FieldDescriptor {
        id: "style_shadow_enabled",
        label: "Shadow",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "enabled", "drop"],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_shadow_color",
        label: "Shadow color",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "color", "hex"],
        control_kind: ControlKind::ColorField,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "style_shadow_angle",
        label: "Shadow direction",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "direction", "angle", "degrees"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 360.0 },
    },
    FieldDescriptor {
        id: "style_shadow_distance",
        label: "Shadow distance",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "distance", "offset"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 50.0 },
    },
    FieldDescriptor {
        id: "style_shadow_blur",
        label: "Shadow feather",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "shadow", "feather", "blur", "softness"],
        control_kind: ControlKind::NumberInput,
        validation: FieldValidation::Range { min: 0.0, max: 20.0 },
    },
    FieldDescriptor {
        id: "style_preset",
        label: "Preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "slot", "saved"],
        control_kind: ControlKind::RadioGroup,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_preset_add",
        label: "Add preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "add", "save", "new", "plus"],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "style_preset_remove",
        label: "Remove preset",
        tab: SettingsTab::Appearance,
        keywords: &["styling", "style", "preset", "remove", "delete", "clear", "empty"],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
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

/// Create one retained color picker for a solid field or gradient
/// stop, seeded with the working copy's current bytes.
fn color_picker(
    window: &mut Window,
    cx: &mut Context<StylingTab>,
    target: PickerTarget,
    style: &EntryStyle,
) -> Entity<ColorPickerState> {
    let value = rgba_to_hsla(target.value(style));
    cx.new(|cx| ColorPickerState::new(window, cx).default_value(value))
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
    /// Global-search filter (#355); `None` renders the full
    /// section, `Some(query)` only the matching cards.
    search_filter: Option<String>,
    font_select: Entity<SelectState<SearchableVec<FontOption>>>,
    /// Retained pickers for every solid color and gradient stop.
    pickers: Vec<(PickerTarget, Entity<ColorPickerState>)>,
    font_size_input: Entity<InputState>,
    line_height_input: Entity<InputState>,
    letter_spacing_input: Entity<InputState>,
    text_gradient_angle_input: Entity<InputState>,
    stroke_width_input: Entity<InputState>,
    stroke_gradient_angle_input: Entity<InputState>,
    bg_radius_input: Entity<InputState>,
    bg_gradient_angle_input: Entity<InputState>,
    shadow_angle_input: Entity<InputState>,
    shadow_distance_input: Entity<InputState>,
    shadow_blur_input: Entity<InputState>,
    text_color_input: Entity<InputState>,
    stroke_color_input: Entity<InputState>,
    bg_color_input: Entity<InputState>,
    shadow_color_input: Entity<InputState>,
    /// Font families currently loaded into the select
    /// (rebuilt when a custom family appears).
    installed_fonts: Vec<String>,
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

        let installed_fonts = installed_font_families(cx);
        let display_family = display_font_family(&working);
        let items = font_items(&installed_fonts, Some(display_family.as_str()));
        let font_row = items
            .iter()
            .position(|item| !item.header && item.family == display_family)
            .unwrap_or(0);
        let font_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(items),
                Some(IndexPath::new(font_row)),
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
        let text_gradient_angle_input = number_input(
            window,
            cx,
            NumberField::TextGradientAngle,
            working.gradient_angle,
        );
        let stroke_width_input =
            number_input(window, cx, NumberField::StrokeWidth, working.stroke_width);
        let stroke_gradient_angle_input = number_input(
            window,
            cx,
            NumberField::StrokeGradientAngle,
            working.stroke_gradient_angle,
        );
        let bg_radius_input = number_input(window, cx, NumberField::BgRadius, working.bg_radius);
        let bg_gradient_angle_input = number_input(
            window,
            cx,
            NumberField::BgGradientAngle,
            working.bg_gradient_angle,
        );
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

        let mut pickers = Vec::with_capacity(10);
        for field in ColorField::ALL {
            let target = PickerTarget::Solid(field);
            pickers.push((target, color_picker(window, cx, target, &working)));
            if ColorField::GRADIENT.contains(&field) {
                for stop in GradientStop::ALL {
                    let target = PickerTarget::Gradient(field, stop);
                    pickers.push((target, color_picker(window, cx, target, &working)));
                }
            }
        }

        let mut subscriptions = Vec::with_capacity(27);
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
        for field in NumberField::ALL {
            let input = match field {
                NumberField::FontSize => font_size_input.clone(),
                NumberField::LineHeight => line_height_input.clone(),
                NumberField::LetterSpacing => letter_spacing_input.clone(),
                NumberField::TextGradientAngle => text_gradient_angle_input.clone(),
                NumberField::StrokeWidth => stroke_width_input.clone(),
                NumberField::StrokeGradientAngle => stroke_gradient_angle_input.clone(),
                NumberField::BgRadius => bg_radius_input.clone(),
                NumberField::BgGradientAngle => bg_gradient_angle_input.clone(),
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
        for (target, picker) in &pickers {
            let target = *target;
            subscriptions.push(cx.subscribe_in(
                picker,
                window,
                move |this, _state, event: &ColorPickerEvent, window, cx| {
                    if let ColorPickerEvent::Change(Some(color)) = event {
                        this.apply_picker_color(target, *color, window, cx);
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
            search_filter: None,
            font_select,
            pickers,
            font_size_input,
            line_height_input,
            letter_spacing_input,
            text_gradient_angle_input,
            stroke_width_input,
            stroke_gradient_angle_input,
            bg_radius_input,
            bg_gradient_angle_input,
            shadow_angle_input,
            shadow_distance_input,
            shadow_blur_input,
            text_color_input,
            stroke_color_input,
            bg_color_input,
            shadow_color_input,
            installed_fonts,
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
            NumberField::TextGradientAngle => &self.text_gradient_angle_input,
            NumberField::StrokeWidth => &self.stroke_width_input,
            NumberField::StrokeGradientAngle => &self.stroke_gradient_angle_input,
            NumberField::BgRadius => &self.bg_radius_input,
            NumberField::BgGradientAngle => &self.bg_gradient_angle_input,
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
        if self
            .installed_fonts
            .iter()
            .any(|option| option.eq_ignore_ascii_case(family))
        {
            return;
        }
        self.installed_fonts.push(family.to_string());
        self.installed_fonts.sort_unstable();
        self.installed_fonts.dedup();
        let items = font_items(&self.installed_fonts, Some(family));
        self.font_select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
        });
    }

    /// The retained picker for 'target'.
    fn picker_for(&self, target: PickerTarget) -> &Entity<ColorPickerState> {
        &self
            .pickers
            .iter()
            .find(|(candidate, _)| *candidate == target)
            .expect("every color target has a retained picker")
            .1
    }

    /// Reseed every retained picker from the working copy.
    fn seed_pickers(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (target, picker) in &self.pickers {
            let bytes = target.value(&self.working);
            let current = picker.read(cx).value().map(hsla_to_rgba);
            if current != Some(bytes) {
                picker.update(cx, |state, cx| {
                    state.set_value(rgba_to_hsla(bytes), window, cx);
                });
            }
        }
    }

    /// Reseed every retained control from the working
    /// copy. With 'force', every text is overwritten
    /// (preset switches); without it, a focused text
    /// input keeps its in-progress draft (the settings
    /// sync path; blur commits the draft afterwards).
    fn seed_controls(&mut self, window: &mut Window, cx: &mut Context<Self>, force: bool) {
        let display_family = display_font_family(&self.working);
        self.ensure_font_options(window, cx, &display_family);
        // Use the installed family's canonical casing so a stored
        // case-variant still selects its row.
        let selected_family = self
            .installed_fonts
            .iter()
            .find(|family| family.eq_ignore_ascii_case(&display_family))
            .cloned()
            .unwrap_or(display_family);
        if self.font_select.read(cx).selected_value().cloned() != Some(selected_family.clone()) {
            let family = selected_family;
            self.font_select.update(cx, |state, cx| {
                state.set_selected_value(&family, window, cx);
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
        self.seed_pickers(window, cx);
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

    /// Alignment segmented handler (see 'select_font').
    pub(crate) fn select_text_align(
        &mut self,
        align: TextAlign,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_working(cx, |style| style.text_align = align)
    }

    /// Case segmented handler (see 'select_font'). The
    /// legacy stored 'SmallCaps' re-commits as 'AllCaps'
    /// when the user picks a case (see 'effective_caps').
    pub(crate) fn select_caps(
        &mut self,
        caps: CapsMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_working(cx, |style| style.caps = caps)
    }

    /// Auto-size switch handler.
    pub(crate) fn set_auto_size(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        self.apply_working(cx, |style| style.auto_size = value)
    }

    /// Bold switch handler. Families with Bold + Italic but no
    /// combined BoldItalic face act as an exclusive switcher.
    pub(crate) fn set_bold(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        let clear_italic = value && style_font_support(&self.working).is_exclusive();
        self.apply_working(cx, |style| {
            style.bold = value;
            if clear_italic {
                style.italic = false;
            }
        })
    }

    /// Italic switch handler (see 'set_bold').
    pub(crate) fn set_italic(&mut self, value: bool, cx: &mut Context<Self>) -> bool {
        let clear_bold = value && style_font_support(&self.working).is_exclusive();
        self.apply_working(cx, |style| {
            style.italic = value;
            if clear_bold {
                style.bold = false;
            }
        })
    }

    /// Gradient-mode switch handler (solid-only Shadow ignores it).
    pub(crate) fn set_gradient(
        &mut self,
        field: ColorField,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_working(cx, |style| field.set_gradient(style, enabled))
    }

    /// Apply a picked color to a solid field or gradient stop and
    /// persist it once. A failed write resets the picker to the
    /// stored value so the control never claims the change.
    fn apply_picker_color(
        &mut self,
        target: PickerTarget,
        color: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = self.working.clone();
        let value = hsla_to_rgba(color);
        let ok = self.apply_working(cx, |style| target.set(style, value));
        if let PickerTarget::Solid(field) = target {
            let stored = field.value(&self.working);
            let input = self.color_input_for(field).clone();
            self.set_input_text(&input, format_hex_rgba(stored), window, cx);
        }
        if !ok {
            let picker = self.picker_for(target).clone();
            let stored = rgba_to_hsla(target.value(&previous));
            picker.update(cx, |state, cx| state.set_value(stored, window, cx));
        }
        ok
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
                    self.seed_pickers(window, cx);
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

    fn switch_row<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        help: impl Into<SharedString>,
        checked: bool,
        enabled: bool,
        apply: F,
    ) -> impl IntoElement
    where
        F: Fn(&mut Self, bool, &mut Context<Self>) -> bool + 'static,
    {
        let help: SharedString = help.into();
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
                            .disabled(!enabled)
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
                    .child(help),
            )
    }

    /// Muted caption above a paired control.
    fn caption(&self, label: &'static str, cx: &App) -> impl IntoElement {
        div()
            .text_size(TEXT_SMALL)
            .text_color(cx.theme().muted_foreground)
            .child(label)
    }

    /// One row of visible choice segments with a label and helper.
    fn choice_row(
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
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(helper),
            )
    }

    fn align_button(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        icon: IconName,
        tooltip: &'static str,
        align: TextAlign,
    ) -> Button {
        Button::new(id)
            .small()
            .icon(icon)
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .selected(self.working.text_align == align)
            .flex_1()
            .on_click(cx.listener(move |this, _event, window, cx| {
                this.select_text_align(align, window, cx);
            }))
    }

    fn caps_button(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        tooltip: &'static str,
        caps: CapsMode,
    ) -> Button {
        Button::new(id)
            .small()
            .label(label)
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .selected(effective_caps(self.working.caps) == caps)
            .flex_1()
            .on_click(cx.listener(move |this, _event, window, cx| {
                let next = if effective_caps(this.working.caps) == caps {
                    CapsMode::None
                } else {
                    caps
                };
                this.select_caps(next, window, cx);
            }))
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
                    .text_size(TEXT_SMALL)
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
            NumberField::TextGradientAngle => (
                "Fill gradient angle",
                "Gradient direction in degrees (0-360; 90 is left to right).",
            ),
            NumberField::StrokeWidth => (
                "Stroke width",
                "Stroke thickness in image pixels (0-50; 0 disables the stroke).",
            ),
            NumberField::StrokeGradientAngle => (
                "Stroke gradient angle",
                "Gradient direction in degrees (0-360; 90 is left to right).",
            ),
            NumberField::BgRadius => (
                "Corner radius",
                "Background corner radius in image pixels (0-100).",
            ),
            NumberField::BgGradientAngle => (
                "Background gradient angle",
                "Gradient direction in degrees (0-360; 90 is left to right).",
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
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(helper.to_string()),
            )
    }

    /// One color row: label + helper, a swatch picker with the
    /// editable hex field (or the gradient preview while a gradient
    /// is on), and, for gradient-capable fields, the Gradient switch
    /// plus the stop/angle editor. The solid value is preserved and
    /// hidden while the gradient is active, so a gradient preset no
    /// longer displays its unused solid colour.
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
        let gradient = field.gradient(&self.working);
        let control: AnyElement = if gradient {
            let selector = format!("styling-{}-gradient-preview", field.id());
            div()
                .debug_selector(move || selector.clone())
                .child(self.gradient_swatch(field, cx))
                .into_any_element()
        } else {
            let selector = format!("styling-{}-swatch", field.id());
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap_2()
                .child(
                    ColorPicker::new(self.picker_for(PickerTarget::Solid(field)))
                        .small()
                        .accessibility_label(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(self.color_input_for(field)).small()),
                )
                .into_any_element()
        };

        let mut root = div()
            .flex()
            .flex_col()
            .gap_2()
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
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(helper.to_string()),
            );
        if field.gradient_capable() {
            let switch_id = SharedString::from(format!("styling-{}-gradient", field.id()));
            let hint = if gradient {
                "Two-stop gradient. Switch off to edit the solid colour."
            } else {
                "Switch on to edit a two-stop gradient."
            };
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Switch::new(switch_id)
                            .checked(gradient)
                            .label("Gradient")
                            .on_change(cx.listener(move |this, next, _window, cx| {
                                this.set_gradient(field, *next, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(TEXT_SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child(hint),
                    ),
            );
            if gradient {
                root = root.child(self.gradient_editor(field, cx));
            }
        }
        root
    }

    /// The two-stop gradient preview strip (start -> end at the
    /// stored angle).
    fn gradient_swatch(&self, field: ColorField, cx: &App) -> impl IntoElement {
        let start = field.gradient_stop(&self.working, GradientStop::Start);
        let end = field.gradient_stop(&self.working, GradientStop::End);
        let angle = field.gradient_angle(&self.working);
        div()
            .h(px(24.0))
            .w_full()
            .rounded(px(4.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(linear_gradient(
                angle,
                linear_color_stop(rgba_to_hsla(start), 0.0),
                linear_color_stop(rgba_to_hsla(end), 1.0),
            ))
    }

    /// Start/end picker fields plus the gradient angle.
    fn gradient_editor(&self, field: ColorField, cx: &mut Context<Self>) -> impl IntoElement {
        let field_id = field.id();
        let start_target = PickerTarget::Gradient(field, GradientStop::Start);
        let end_target = PickerTarget::Gradient(field, GradientStop::End);
        let angle_field = field
            .gradient_angle_field()
            .expect("gradient-capable field has an angle");
        let start_selector = format!("styling-{field_id}-gradient-start");
        let end_selector = format!("styling-{field_id}-gradient-end");
        let angle_selector = format!("styling-{field_id}-gradient-angle");
        div()
            .flex()
            .flex_row()
            .gap_3()
            .items_end()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .debug_selector(move || start_selector.clone())
                    .child(self.caption("Start", cx))
                    .child(
                        ColorSelect::new(self.picker_for(start_target))
                            .small()
                            .accessibility_label(format!("{field_id} gradient start")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .debug_selector(move || end_selector.clone())
                    .child(self.caption("End", cx))
                    .child(
                        ColorSelect::new(self.picker_for(end_target))
                            .small()
                            .accessibility_label(format!("{field_id} gradient end")),
                    ),
            )
            .child(
                div()
                    .w(px(88.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .debug_selector(move || angle_selector.clone())
                    .child(self.caption("Angle", cx))
                    .child(
                        NumberInput::new(self.input_for(angle_field))
                            .small()
                            .accessibility_label("Gradient angle"),
                    ),
            )
    }

    /// One preset swatch: the slot's bubble (solid or gradient) with
    /// "Aa" in its text colour, outlined when selected. Clicking
    /// selects the slot for editing (it does not apply it to entries).
    fn preset_tile(
        &self,
        index: usize,
        slot: &Option<EntryStyle>,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filled = slot.is_some();
        let style = slot.clone().unwrap_or_default();
        let background: Background = if filled && style.bg_gradient {
            linear_gradient(
                style.bg_gradient_angle,
                linear_color_stop(rgba_to_hsla(style.bg_gradient_a), 0.0),
                linear_color_stop(rgba_to_hsla(style.bg_gradient_b), 1.0),
            )
        } else if filled {
            rgba_to_hsla(style.bg_color).into()
        } else {
            cx.theme().muted.into()
        };
        let glyph_color = if filled {
            rgba_to_hsla(if style.text_gradient {
                style.gradient_a
            } else {
                style.text_color
            })
        } else {
            cx.theme().muted_foreground
        };
        let border = if selected {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        let family = crate::fonts::entry_font_family(&style).to_string();
        let glyph = if filled { "Aa" } else { "\u{00B7}" };
        div()
            .id(("styling-preset-tile", index))
            .debug_selector(move || format!("styling-preset-tile-{index}"))
            .w(px(44.0))
            .h(px(44.0))
            .flex_none()
            .rounded(px(6.0))
            .bg(background)
            .border_2()
            .border_color(border)
            .text_color(glyph_color)
            .font_family(SharedString::from(family))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _event, window, cx| {
                this.select_preset(index, window, cx);
            }))
            .child(div().text_size(TEXT_LABEL).child(glyph))
    }

    fn render_presets_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let add_bg = cx.theme().muted;
        let slots = self
            .settings
            .read(cx)
            .settings()
            .style_presets
            .as_slice()
            .to_vec();
        let selected = self.selected_preset;
        let mut tiles: Vec<AnyElement> = Vec::with_capacity(slots.len() + 1);
        for (index, slot) in slots.iter().enumerate() {
            tiles.push(
                self.preset_tile(index, slot, selected == index, cx)
                    .into_any_element(),
            );
        }
        tiles.push(
            div()
                .id("styling-preset-add-tile")
                .debug_selector(|| "styling-preset-add-tile".to_string())
                .w(px(44.0))
                .h(px(44.0))
                .flex_none()
                .rounded(px(6.0))
                .bg(add_bg)
                .text_color(muted)
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _event, window, cx| {
                    this.add_preset(window, cx);
                }))
                .child(div().text_size(TEXT_LABEL).child("+"))
                .into_any_element(),
        );
        // Two rows of columns, matching the editor's preset strip.
        let mut columns: Vec<AnyElement> = Vec::with_capacity(tiles.len().div_ceil(2));
        while !tiles.is_empty() {
            let top = tiles.remove(0);
            let bottom = if tiles.is_empty() {
                div().w(px(44.0)).h(px(44.0)).into_any_element()
            } else {
                tiles.remove(0)
            };
            columns.push(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(4.0))
                    .child(top)
                    .child(bottom)
                    .into_any_element(),
            );
        }
        let selected_label = preset_label(
            selected,
            slots
                .get(selected)
                .is_some_and(|slot| slot.is_some()),
        );
        card(
            "styling-presets-card",
            IconName::Star,
            "Presets",
            "Saved styles you can apply from the editor",
            cx,
        )
        .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .children(columns),
            )
            .child(plain_separator())
            .child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(muted)
                    .child(format!("Editing {selected_label}")),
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
                    .text_size(TEXT_SMALL)
                    .text_color(muted)
                    .child(
                        "Click a swatch to edit that slot; editing an empty slot fills it. \
                         Preset 1 starts as the app default style. Presets are unnamed \
                         slots, so the slot number is the name.",
                    ),
            )
    }

    fn render_typography_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let auto_size = self.working.auto_size;
        let bold = self.working.bold;
        let italic = self.working.italic;
        let support = style_font_support(&self.working);
        let family = display_font_family(&self.working);
        let bold_help = if support.has_bold {
            "Draw the text bold.".to_string()
        } else {
            format!("{family} has no bold face; the stored value is kept.")
        };
        let italic_help = if support.has_italic {
            "Draw the text italic.".to_string()
        } else {
            format!("{family} has no italic face; the stored value is kept.")
        };
        let align_buttons = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(self.align_button(
                cx,
                "styling-align-left",
                IconName::TextAlignStart,
                "Left",
                TextAlign::Left,
            ))
            .child(self.align_button(
                cx,
                "styling-align-center",
                IconName::TextAlignCenter,
                "Center",
                TextAlign::Center,
            ))
            .child(self.align_button(
                cx,
                "styling-align-right",
                IconName::TextAlignEnd,
                "Right",
                TextAlign::Right,
            ))
            .child(self.align_button(
                cx,
                "styling-align-circular",
                IconName::Circle,
                "Circular",
                TextAlign::Circular,
            ));
        let caps_buttons = div()
            .flex()
            .flex_row()
            .gap_1()
            .child(self.caps_button(
                cx,
                "styling-caps-all",
                "AA",
                "All caps",
                CapsMode::AllCaps,
            ))
            .child(self.caps_button(
                cx,
                "styling-caps-title",
                "Aa",
                "Title case",
                CapsMode::TitleCase,
            ));
        card(
            "styling-typography-card",
            IconName::Type,
            "Typography",
            "Font, alignment, case and spacing",
            cx,
        )
        .child(self.select_row(
                cx,
                "Font",
                "Featured bundled families and all installed system fonts, previewed in their own face.",
                Select::new(&self.font_select)
                    .small()
                    .accessibility_label("Font"),
            ))
            .child(plain_separator())
            .child(self.choice_row(
                cx,
                "Alignment",
                "Circular lays text along the bubble's ellipse; Left, Center and Right align straight.",
                align_buttons,
            ))
            .child(plain_separator())
            .child(self.choice_row(
                cx,
                "Case",
                "Transforms the text before layout; click the active mode again to clear it.",
                caps_buttons,
            ))
            .child(plain_separator())
            .child(self.switch_row(
                cx,
                "styling-auto-size",
                "Auto size",
                "Fit the text to its box automatically. The fixed Size below is used only while this is off.",
                auto_size,
                true,
                Self::set_auto_size,
            ))
            .child(plain_separator())
            .child(self.switch_row(
                cx,
                "styling-bold",
                "Bold",
                bold_help,
                bold,
                support.has_bold,
                Self::set_bold,
            ))
            .child(plain_separator())
            .child(self.switch_row(
                cx,
                "styling-italic",
                "Italic",
                italic_help,
                italic,
                support.has_italic,
                Self::set_italic,
            ))
            .child(plain_separator())
            .child(self.number_row(NumberField::FontSize, cx))
            .child(plain_separator())
            .child(self.number_row(NumberField::LineHeight, cx))
            .child(plain_separator())
            .child(self.number_row(NumberField::LetterSpacing, cx))
    }

    fn render_fill_stroke_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card(
            "styling-fill-stroke-card",
            IconName::Pencil,
            "Fill & Stroke",
            "Text fill and outline",
            cx,
        )
        .child(self.color_row(ColorField::Text, cx))
        .child(plain_separator())
        .child(self.color_row(ColorField::Stroke, cx))
        .child(plain_separator())
        .child(self.number_row(NumberField::StrokeWidth, cx))
    }

    fn render_background_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        card(
            "styling-background-card",
            IconName::Image,
            "Background",
            "Bubble fill and corner radius",
            cx,
        )
        .child(self.color_row(ColorField::Bg, cx))
        .child(plain_separator())
        .child(self.number_row(NumberField::BgRadius, cx))
            .child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        "Gradients are edited here; a preset with a gradient keeps its \
                         solid colour untouched while the gradient is on.",
                    ),
            )
    }

    fn render_shadow_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.working.shadow_enabled;
        card(
            "styling-shadow-card",
            IconName::SquareRoundCorner,
            "Shadow",
            "Drop shadow for the text",
            cx,
        )
        .child(self.switch_row(
                cx,
                "styling-shadow-enabled",
                "Enabled",
                "Draw a drop shadow behind the text.",
                enabled,
                true,
                Self::set_shadow_enabled,
            ))
            .child(plain_separator())
            .child(self.color_row(ColorField::Shadow, cx))
            .child(plain_separator())
            .child(self.number_row(NumberField::ShadowAngle, cx))
            .child(plain_separator())
            .child(self.number_row(NumberField::ShadowDistance, cx))
            .child(plain_separator())
            .child(self.number_row(NumberField::ShadowBlur, cx))
    }
}

impl Render for StylingTab {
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
        if self.search_matches(&["style_preset", "style_preset_add", "style_preset_remove"]) {
            body = body.child(self.render_presets_card(cx));
        }
        if self.search_matches(&[
            "style_font_family",
            "style_text_align",
            "style_caps",
            "style_auto_size",
            "style_bold",
            "style_italic",
            "style_font_size",
            "style_line_height",
            "style_letter_spacing",
        ]) {
            body = body.child(self.render_typography_card(cx));
        }
        if self.search_matches(&[
            "style_text_gradient",
            "style_text_color",
            "style_text_gradient_a",
            "style_text_gradient_b",
            "style_text_gradient_angle",
            "style_stroke_gradient",
            "style_stroke_color",
            "style_stroke_gradient_a",
            "style_stroke_gradient_b",
            "style_stroke_gradient_angle",
            "style_stroke_width",
        ]) {
            body = body.child(self.render_fill_stroke_card(cx));
        }
        if self.search_matches(&[
            "style_bg_gradient",
            "style_bg_color",
            "style_bg_gradient_a",
            "style_bg_gradient_b",
            "style_bg_gradient_angle",
            "style_bg_radius",
        ]) {
            body = body.child(self.render_background_card(cx));
        }
        if self.search_matches(&[
            "style_shadow_enabled",
            "style_shadow_color",
            "style_shadow_angle",
            "style_shadow_distance",
            "style_shadow_blur",
        ]) {
            body = body.child(self.render_shadow_card(cx));
        }
        if let Some(error) = &self.write_error {
            body = body.child(
                div()
                    .text_size(TEXT_LABEL)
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
    use easyscanlate_settings::{Settings, StylePresets};

    use super::super::super::registry::filter_fields;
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
                "style_text_gradient",
                "style_text_color",
                "style_text_gradient_a",
                "style_text_gradient_b",
                "style_text_gradient_angle",
                "style_stroke_gradient",
                "style_stroke_color",
                "style_stroke_gradient_a",
                "style_stroke_gradient_b",
                "style_stroke_gradient_angle",
                "style_stroke_width",
                "style_bg_gradient",
                "style_bg_color",
                "style_bg_gradient_a",
                "style_bg_gradient_b",
                "style_bg_gradient_angle",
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
        let descriptor = |id: &str| {
            DESCRIPTORS
                .iter()
                .find(|field| field.id == id)
                .unwrap_or_else(|| panic!("missing descriptor {id}"))
        };
        assert_eq!(descriptor("style_font_family").control_kind, ControlKind::Select);
        assert_eq!(descriptor("style_text_align").control_kind, ControlKind::RadioGroup);
        assert_eq!(descriptor("style_caps").control_kind, ControlKind::RadioGroup);
        assert_eq!(descriptor("style_auto_size").control_kind, ControlKind::Switch);
        assert_eq!(descriptor("style_text_gradient").control_kind, ControlKind::Switch);
        assert_eq!(descriptor("style_text_color").control_kind, ControlKind::ColorField);
        assert_eq!(
            descriptor("style_text_gradient_angle").control_kind,
            ControlKind::NumberInput
        );
        assert_eq!(descriptor("style_preset").control_kind, ControlKind::RadioGroup);
        assert_eq!(descriptor("style_preset_add").control_kind, ControlKind::Action);
        assert_eq!(
            descriptor("style_font_size").validation,
            FieldValidation::Range { min: 1.0, max: 500.0 }
        );
        assert_eq!(
            descriptor("style_line_height").validation,
            FieldValidation::Range { min: 0.5, max: 3.0 }
        );
        assert_eq!(
            descriptor("style_bg_gradient_angle").validation,
            FieldValidation::Range { min: 0.0, max: 360.0 }
        );
        assert_eq!(
            descriptor("style_text_color").validation,
            FieldValidation::NonEmpty
        );
    }

    #[test]
    fn number_field_placeholders_match_entry_style_default() {
        // #302 removed the descriptor value readers; the
        // entity renders and starts from these model
        // defaults.
        for field in NumberField::ALL {
            assert_eq!(
                field.placeholder(),
                format_number_value(field.value(&EntryStyle::default())),
                "{field:?} placeholder is the model default"
            );
        }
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
            found("gradient angle").len(),
            3,
            "each gradient-capable kind exposes its angle"
        );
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
        let mut installed: Vec<String> = BUNDLED_FONTS
            .iter()
            .map(|family| (*family).to_string())
            .collect();
        installed.push("Arial".to_string());
        let items = font_items(&installed, None);
        assert!(items[0].header, "Featured header first");
        assert_eq!(items[0].family, FEATURED_FONTS_LABEL);
        assert!(!items[1].header, "featured family follows its header");
        assert_eq!(items[1].family, easyscanlate_model::DEFAULT_FONT_FAMILY);
        let all = items
            .iter()
            .position(|item| item.header && item.family == ALL_FONTS_LABEL)
            .expect("All fonts header");
        assert_eq!(items[all + 1].family, "Arial");
        assert!(items[all + 1].family != items[1].family);
        let with_custom = font_items(&installed, Some("Komika Custom"));
        assert_eq!(
            with_custom.last().map(|item| item.family.as_str()),
            Some("Komika Custom"),
            "an unlisted stored family stays selectable"
        );
        let with_bundled = font_items(&installed, Some("anime ace"));
        assert!(
            !with_bundled
                .iter()
                .any(|item| item.family == "anime ace" && !item.header),
            "case variant of a listed family is not duplicated"
        );
        let unset = EntryStyle {
            font_family: None,
            ..EntryStyle::default()
        };
        assert_eq!(display_font_family(&unset), "Anime Ace");
        assert_eq!(effective_caps(CapsMode::SmallCaps), CapsMode::AllCaps);
        assert_eq!(effective_caps(CapsMode::TitleCase), CapsMode::TitleCase);
    }

    #[test]
    fn bundled_faces_gate_bold_and_italic_support() {
        let anime = bundled_font_support("Anime Ace").expect("bundled Anime Ace");
        assert!(anime.has_bold && anime.has_italic);
        assert!(
            anime.is_exclusive(),
            "Anime Ace has no combined BoldItalic face"
        );
        let augie = bundled_font_support("augie").expect("bundled augie");
        assert!(!augie.has_bold && !augie.has_italic);
        let boo = bundled_font_support("Komika Boo").expect("bundled Komika Boo");
        assert!(!boo.has_bold && !boo.has_italic);
        let fuzzy = bundled_font_support("Fuzzy Bubbles").expect("bundled Fuzzy Bubbles");
        assert!(fuzzy.has_bold && !fuzzy.has_italic);
        let hand = bundled_font_support("Komika Hand").expect("bundled Komika Hand");
        assert!(hand.has_bold && hand.has_italic && hand.has_bold_italic);
        assert!(!hand.is_exclusive());
        assert_eq!(font_support(Some("Arial")), FontSupport::full());
    }

    #[test]
    fn gradient_stop_helpers_round_trip_and_angles_normalize() {
        let mut style = EntryStyle::default();
        for field in ColorField::GRADIENT {
            assert!(!field.gradient(&style));
            field.set_gradient(&mut style, true);
            assert!(field.gradient(&style));
            for stop in GradientStop::ALL {
                let bytes = [10 + stop as u8, 20, 30, 255];
                field.set_gradient_stop(&mut style, stop, bytes);
                assert_eq!(field.gradient_stop(&style, stop), bytes);
            }
            field.set_gradient(&mut style, false);
        }
        assert_eq!(
            canonical_number(NumberField::TextGradientAngle, "370"),
            Some(10.0)
        );
        assert_eq!(
            canonical_number(NumberField::StrokeGradientAngle, "-90"),
            Some(270.0)
        );
        assert_eq!(
            canonical_number(NumberField::BgGradientAngle, "45"),
            Some(45.0)
        );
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
    fn gradient_mode_stops_and_angle_persist_one_write_each(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_gradient(ColorField::Text, true, cx);
            });
        });
        assert_eq!(
            persisted(vcx, &settings)
                .style_presets
                .get(0)
                .map(|style| style.text_gradient),
            Some(true)
        );
        assert_eq!(revision(vcx, &settings), 1);
        let picked = rgba_to_hsla([10, 20, 30, 255]);
        let expected = hsla_to_rgba(picked);
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.apply_picker_color(
                    PickerTarget::Gradient(ColorField::Text, GradientStop::Start),
                    picked,
                    window,
                    cx,
                );
            });
        });
        let stored = persisted(vcx, &settings);
        let stored = stored.style_presets.get(0).expect("slot 0");
        assert_eq!(stored.gradient_a, expected);
        assert_eq!(stored.text_color, [0, 0, 0, 255], "solid value untouched");
        assert_eq!(revision(vcx, &settings), 2);
        set_number_text(vcx, &tab, NumberField::TextGradientAngle, "90");
        commit_number(vcx, &tab, NumberField::TextGradientAngle);
        assert_eq!(
            persisted(vcx, &settings)
                .style_presets
                .get(0)
                .map(|style| style.gradient_angle),
            Some(90.0)
        );
        assert_eq!(revision(vcx, &settings), 3);
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_gradient(ColorField::Text, false, cx);
            });
        });
        assert_eq!(
            persisted(vcx, &settings)
                .style_presets
                .get(0)
                .map(|style| style.text_gradient),
            Some(false)
        );
        assert_eq!(revision(vcx, &settings), 4);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn bundled_only_families_disable_missing_faces_and_exclusive_toggles(cx: &mut TestAppContext) {
        let mut styled = EntryStyle::default();
        styled.font_family = Some("Anime Ace".to_string());
        let mut presets = StylePresets::default_presets();
        presets.replace(0, styled);
        let seed = Settings {
            style_presets: presets,
            ..Settings::default()
        };
        let (tab, settings, vcx) = setup(cx, seed);
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_italic(true, cx);
            });
        });
        assert!(tab.read_with(vcx, |tab, _cx| tab.working_style().italic));
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_bold(true, cx);
            });
        });
        let stored = tab.read_with(vcx, |tab, _cx| tab.working_style().clone());
        assert!(stored.bold);
        assert!(
            !stored.italic,
            "Anime Ace's exclusive Bold/Italic switcher clears Italic"
        );
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.select_font("augie".to_string(), window, cx);
            });
        });
        assert!(!font_support(Some("augie")).has_bold);
        restore_store(vcx, &settings, Settings::default());
    }

    #[gpui_kit::test]
    fn swatches_gradient_editor_and_preset_tiles_draw(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = setup(cx, Settings::default());
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds("styling-preset-tile-0").is_some(),
            "presets render as selectable swatches, not a dropdown"
        );
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_search_filter(Some("fill".to_string()));
                cx.notify();
            });
            window.render_frame(cx);
        });
        assert!(
            vcx.debug_bounds("styling-text-swatch").is_some(),
            "the solid field pairs its hex entry with a picker swatch"
        );
        assert!(
            vcx.debug_bounds("styling-text-gradient-preview").is_none()
        );
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_gradient(ColorField::Text, true, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds("styling-text-swatch").is_none());
        assert!(
            vcx.debug_bounds("styling-text-gradient-preview").is_some(),
            "a gradient preset shows its gradient, not the unused solid colour"
        );
        assert!(vcx.debug_bounds("styling-text-gradient-start").is_some());
        assert!(vcx.debug_bounds("styling-text-gradient-end").is_some());
        assert!(vcx.debug_bounds("styling-text-gradient-angle").is_some());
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