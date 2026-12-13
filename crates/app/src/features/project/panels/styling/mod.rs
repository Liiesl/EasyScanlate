//! StylingPanel: the retained entity behind the Styling
//! Dock panel (issue #127, plan sections 4.2/8.1;
//! ADR-0001 D4). This replaces the #120 placeholder body
//! in place: same entity role and stable persisted panel
//! name ("StylingPanel"), so layouts saved by the skeleton
//! restore into this real panel.
//!
//! Ownership (plan 4.2 anti-god-entity guardrail): the
//! panel owns the style working copy (`working` over the
//! bound entry), the last committed snapshot, the bound
//! entry id, every per-control retained state (one
//! `InputState` per number/hex field, one combobox for
//! fonts, scroll handles), and the preset slot list. The
//! editor keeps only the handle and forwards selection
//! changes; a later viewer reads the working copy through
//! the handle. Nothing here touches the legacy Iced tree.
//!
//! Commit contract (issue #127 scope): control edits
//! mutate only the working copy. The copy commits to the
//! bound entry — one `EntryStyleUpdated` model event via
//! `ProjectModel::set_entry_style` — when the selection
//! changes (the previous entry receives the edits, the
//! new entry's style loads into the working copy) or on an
//! explicit `commit` / preset apply. The panel notifies
//! its observers once per selection change. A commit
//! whose working copy equals the committed snapshot is a
//! silent no-op (no event, no dirty change). With no
//! entry bound the controls are inert, as in legacy.
//!
//! Save and close (issue #309): the editor commits this
//! working copy before every save, save-all, autosave and
//! close decision, and its dirty flag includes
//! `has_uncommitted_edits` until that commit lands, so an
//! edit made without a selection change can neither be left
//! out of the written `.mmtl` nor dropped by a clean-looking
//! close.
//!
//! External style changes to the bound entry (engine runs,
//! undo) are adopted on model observation: the committed
//! snapshot refreshes and the control states re-sync on
//! the next render (the render-time drift guard the
//! settings dialog uses). Our own commit echo compares
//! equal to the snapshot and is ignored.
//!
//! Rendering splits into `RenderOnce` sections
//! (`sections.rs`), the font picker (`font.rs`), the
//! preset strip (`presets.rs`), and the custom color
//! picker (`color_field.rs`, issue #128): each color
//! row is a `StyleColorField` whose closed pill edits
//! inline hex/alpha/angle and whose popover edits the
//! retained hex/angle states below through the same
//! setters, backed by the shared `ColorLibrary`. The
//! Background section also hosts the "Inpaint Background"
//! split control (issue #263): its action half reports a
//! start intent to the editor, and its backend menu
//! persists the default through the shell settings entity.

use easyscanlate_model::{
    CapsMode, EntryId, EntryStyle, TextAlign, format_hex_rgba, parse_hex_rgba,
};
use easyscanlate_settings::{InpaintBackend, StylePresets};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::ComboboxEvent;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::*;

use crate::features::project::color_library::ColorLibrary;
use crate::features::project::model::ProjectModel;
use crate::settings_state::SettingsState;
use crate::shell::theme::design_rems;

pub(crate) mod color_field;
pub(crate) mod font;
pub(crate) mod presets;
pub(crate) mod sections;

use super::{EDITOR_CARD_MARGIN, EDITOR_CARD_RADIUS};
use color_field::{ColorFieldStates, ColorPickerView};
use font::FontComboboxState;
pub(crate) use sections::ColorKind;
use sections::{
    ColorSection, FormatAlignRow, InpaintBackgroundControl, ShadowSection, TrailingNumber,
    TypographySection,
};

/// Stable persisted name of the Styling panel. Once
/// chosen, never change it: saved Dock layouts key on it
/// (owned by the panel now; editor_view re-exports it for
/// its seam).
pub(crate) const STYLING_PANEL_NAME: &str = "StylingPanel";
/// Debug selector for the Styling panel body.
pub(crate) const STYLING_PANEL_SELECTOR: &str = "project-editor-styling-panel";
/// Debug selector for the Styling page card (the rounded PANEL_BG box
/// inside the panel's 6px dock margin; ED-01 pins that it starts at the
/// card row, with no actions-row inset above it).
pub(crate) const STYLING_CARD_SELECTOR: &str = "project-editor-styling-card";
/// Debug selector for the Auto Detect button (issue #292).
pub(crate) const STYLING_AUTO_DETECT_SELECTOR: &str = "project-editor-styling-auto-detect";
/// Debug selector for the header Reset action (SP-11).
pub(crate) const STYLING_RESET_SELECTOR: &str = "project-editor-styling-reset";
/// Debug selector for the legacy footer hint (SP-11: iced draws it
/// under the preset strip whether or not an entry is selected).
pub(crate) const STYLING_HINT_SELECTOR: &str = "project-editor-styling-hint";
/// Empty-selection hint (legacy panel copy).
const NO_SELECTION_HINT: &str = "Select a text entry in the image to style it.";

/// Which gradient-capable color field a picker-gated
/// gradient handle source edits (the legacy StyleField
/// subset without Shadow). The editor maps it to the
/// viewer's GradientField.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GradientPickerField {
    Fill,
    Stroke,
    Background,
}

/// Picker-gated gradient handle snapshot (VW-12): the open
/// picker's field and the working angle/stops the viewer
/// paints. The event carries this snapshot so the editor
/// never reads the Styling panel from inside its own update
/// (a re-entrant entity borrow would panic).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GradientPickerSnapshot {
    pub(crate) entry: EntryId,
    pub(crate) field: GradientPickerField,
    pub(crate) angle: f32,
    pub(crate) color_a: [u8; 4],
    pub(crate) color_b: [u8; 4],
}

/// Semantic events the panel reports to its owner (the
/// editor), which owns the engine wiring and run entities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum StylingPanelEvent {
    /// The Inpaint Background action half was pressed with a
    /// bound entry and no busy run (issue #263).
    InpaintBackgroundRequested,
    /// The Auto Detect action was pressed with a bound entry
    /// and no busy run (issue #292). The editor owns the
    /// engine wiring and the StyleRun entity.
    AutoDetectRequested,
    /// A color picker opened/closed, or the open picker's
    /// working value changed (VW-12): the editor re-forwards
    /// this gated source to the viewer.
    PickerChanged(Option<GradientPickerSnapshot>),
}

/// Retained per-control states, created once in
/// `StylingPanel::new` and rendered by the sections.
/// Numbers are `NumberInput`s over these states; hex
/// colors are plain inputs over the same states.
#[derive(Clone)]
pub(crate) struct StyleControls {
    pub(crate) font_size: Entity<InputState>,
    pub(crate) line_height: Entity<InputState>,
    pub(crate) letter_spacing: Entity<InputState>,
    pub(crate) stroke_width: Entity<InputState>,
    pub(crate) bg_radius: Entity<InputState>,
    pub(crate) shadow_distance: Entity<InputState>,
    pub(crate) shadow_angle: Entity<InputState>,
    pub(crate) shadow_blur: Entity<InputState>,
    pub(crate) gradient_angle: Entity<InputState>,
    pub(crate) stroke_gradient_angle: Entity<InputState>,
    pub(crate) bg_gradient_angle: Entity<InputState>,
    pub(crate) text_color: Entity<InputState>,
    pub(crate) gradient_a: Entity<InputState>,
    pub(crate) gradient_b: Entity<InputState>,
    pub(crate) stroke_color: Entity<InputState>,
    pub(crate) stroke_gradient_a: Entity<InputState>,
    pub(crate) stroke_gradient_b: Entity<InputState>,
    pub(crate) bg_color: Entity<InputState>,
    pub(crate) bg_gradient_a: Entity<InputState>,
    pub(crate) bg_gradient_b: Entity<InputState>,
    pub(crate) shadow_color: Entity<InputState>,
    /// Closed-field inline editors: RGB hex (alpha kept in the
    /// separate percent field), alpha percent, and separate
    /// gradient-angle states (the popover keeps its own).
    pub(crate) text_hex_inline: Entity<InputState>,
    pub(crate) stroke_hex_inline: Entity<InputState>,
    pub(crate) bg_hex_inline: Entity<InputState>,
    pub(crate) shadow_hex_inline: Entity<InputState>,
    pub(crate) text_alpha: Entity<InputState>,
    pub(crate) stroke_alpha: Entity<InputState>,
    pub(crate) bg_alpha: Entity<InputState>,
    pub(crate) shadow_alpha: Entity<InputState>,
    /// Closed-field angle editors (separate from the popover's
    /// retained angle states so one state never backs two
    /// rendered number inputs).
    pub(crate) text_angle_inline: Entity<InputState>,
    pub(crate) stroke_angle_inline: Entity<InputState>,
    pub(crate) bg_angle_inline: Entity<InputState>,
    pub(crate) font_combobox: Entity<FontComboboxState>,
}

/// Which numeric field a number-input change targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumberField {
    FontSize,
    LineHeight,
    LetterSpacing,
    StrokeWidth,
    BgRadius,
    ShadowDistance,
    ShadowAngle,
    ShadowBlur,
    GradientAngle,
    StrokeGradientAngle,
    BgGradientAngle,
    AlphaText,
    AlphaStroke,
    AlphaBackground,
    AlphaShadow,
}

/// Which hex color field a hex-input change targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HexField {
    TextColor,
    GradientA,
    GradientB,
    StrokeColor,
    StrokeGradientA,
    StrokeGradientB,
    BgColor,
    BgGradientA,
    BgGradientB,
    ShadowColor,
}

/// Format an f32 for a retained number state: integral
/// values without a fraction (`14`, not `14.0`), others
/// trimmed to at most three decimals. Matches the legacy
/// number inputs' display.
fn fmt_num(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    if value == value.trunc() && value.abs() < 1_000_000.0 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Normalize a degree angle into `0..360` (legacy
/// `normalize_angle` parity for shadow/gradient angles).
fn normalize_angle(angle: f32) -> f32 {
    angle.rem_euclid(360.0)
}

/// Alpha byte -> displayed percent (legacy `alpha_pct`:
/// rounded to a whole point). The separate inline percent
/// field owns alpha, so the inline hex shows RGB only.
fn alpha_pct(alpha: u8) -> u8 {
    (f32::from(alpha) / 2.55).round().clamp(0.0, 100.0) as u8
}

/// Inline closed-field hex text: `RRGGBB` without `#` and
/// without alpha, matching the legacy pill. Alpha lives in
/// the separate percent field.
fn inline_hex_text(rgba: [u8; 4]) -> String {
    format!("{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2])
}

/// Alpha byte of `kind`'s solid color.
fn color_alpha(kind: ColorKind, style: &EntryStyle) -> u8 {
    StylingPanel::solid_color(kind, style)[3]
}

/// Current bytes of one retained hex field (the inline
/// RGB field only reads its solid variants, but the
/// helper stays exhaustive for the shared field enum).
fn hex_field_color(style: &EntryStyle, field: HexField) -> [u8; 4] {
    match field {
        HexField::TextColor => style.text_color,
        HexField::GradientA => style.gradient_a,
        HexField::GradientB => style.gradient_b,
        HexField::StrokeColor => style.stroke_color,
        HexField::StrokeGradientA => style.stroke_gradient_a,
        HexField::StrokeGradientB => style.stroke_gradient_b,
        HexField::BgColor => style.bg_color,
        HexField::BgGradientA => style.bg_gradient_a,
        HexField::BgGradientB => style.bg_gradient_b,
        HexField::ShadowColor => style.shadow_color,
    }
}

fn number_state(
    window: &mut Window,
    cx: &mut Context<StylingPanel>,
    value: f32,
    min: f32,
    max: f32,
    step: f64,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(fmt_num(value))
            .step(step)
            .min(f64::from(min))
            .max(f64::from(max))
    })
}

fn hex_state(
    window: &mut Window,
    cx: &mut Context<StylingPanel>,
    color: [u8; 4],
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(format_hex_rgba(color)))
}

fn inline_hex_state(
    window: &mut Window,
    cx: &mut Context<StylingPanel>,
    color: [u8; 4],
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(inline_hex_text(color)))
}

fn set_input_text(state: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.set_value(text, window, cx);
    });
}

/// The Styling panel entity: retained inspector state
/// over the shared ProjectModel.
pub(crate) struct StylingPanel {
    model: Entity<ProjectModel>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    preset_scroll_handle: ScrollHandle,
    controls: StyleControls,
    /// Working copy of the bound entry's style (or the
    /// default style while nothing is bound). Control
    /// edits land here only; see the module commit contract.
    working: EntryStyle,
    /// Last committed snapshot for the bound entry: the
    /// style the model held when the binding loaded (or
    /// the last commit wrote). `working != committed` is
    /// the uncommitted-edits flag.
    committed: EntryStyle,
    /// Bound entry by stable id (selection is reported by
    /// the Results panel through the editor).
    bound_entry: Option<EntryId>,
    /// Color field whose picker popover is open (legacy
    /// `style_picker`), None when all are closed (VW-12).
    /// The viewer paints that field's gradient-angle pair
    /// only while this is Some and the field is a gradient.
    open_picker: Option<ColorKind>,
    /// Render-time sync request: control states are stale
    /// relative to `working` (selection load, preset
    /// apply, external change) and re-sync on next render.
    needs_sync: bool,
    /// Sorted/deduped font families the combobox currently
    /// lists; the render drift guard rebuilds the items
    /// when the text system list changes (fonts loaded
    /// after construction).
    fonts_cache: Vec<String>,
    /// Preset slots, loaded from and persisted to the
    /// settings store's `style_presets`.
    presets: StylePresets,
    /// Slot whose context menu is open; the tile keeps iced's
    /// pressed border while the kit popup overlay is up (SP-10).
    preset_menu_index: Option<usize>,
    /// Dismiss subscription for the open slot context menu: an
    /// outside click, Escape or item activation clears the slot.
    /// Held only to keep the observer alive (the next menu replaces
    /// it and the entity release drops it).
    _preset_menu_subscription: Option<Subscription>,
    /// Inpaint Background control state (issue #263), pushed
    /// by the editor before it renders the dock: the default
    /// backend and whether a bulk run gates the action. The
    /// same bulk flag gates Auto Detect (#292).
    inpaint_backend: InpaintBackend,
    inpaint_busy: bool,
    /// Shell settings entity for persisting the backend menu
    /// selection (None on standalone panels, which fall back
    /// to the process-wide settings store).
    settings: Option<Entity<SettingsState>>,
    /// One retained custom color picker per color field
    /// (Fill/Stroke/Background/Shadow by ColorKind::ix),
    /// created once in new over the shared library.
    /// The pickers hold weak back-references to this
    /// panel, so this strong ownership cannot cycle.
    color_pickers: [Entity<ColorPickerView>; 4],
    _subscriptions: Vec<Subscription>,
}

impl StylingPanel {
    /// Create the panel once: retained control states
    /// from the default style, subscriptions wired to the
    /// working-copy setters, presets loaded from settings.
    pub(crate) fn new(
        window: &mut Window,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let working = EntryStyle::default();
        let fonts = Self::installed_fonts(cx);
        let font_combobox = cx.new(|cx| {
            FontComboboxState::new(
                font::build_font_items(&fonts, working.font_family.as_deref()),
                vec![],
                window,
                cx,
            )
            .searchable(true)
        });
        if let Some(family) = working.font_family.clone() {
            font_combobox.update(cx, |state, cx| {
                state.set_selected_values(&[family], window, cx);
            });
        }
        let default = EntryStyle::default();
        let controls = StyleControls {
            font_size: number_state(window, cx, default.font_size, 1.0, 500.0, 1.0),
            line_height: number_state(window, cx, default.line_height, 0.5, 3.0, 0.1),
            letter_spacing: number_state(window, cx, default.letter_spacing, 0.0, 20.0, 0.5),
            stroke_width: number_state(window, cx, default.stroke_width, 0.0, 50.0, 0.5),
            bg_radius: number_state(window, cx, default.bg_radius, 0.0, 100.0, 1.0),
            shadow_distance: number_state(window, cx, default.shadow_distance, 0.0, 50.0, 0.5),
            shadow_angle: number_state(window, cx, default.shadow_angle, 0.0, 360.0, 1.0),
            shadow_blur: number_state(window, cx, default.shadow_blur, 0.0, 20.0, 0.5),
            gradient_angle: number_state(window, cx, default.gradient_angle, 0.0, 360.0, 1.0),
            stroke_gradient_angle: number_state(
                window,
                cx,
                default.stroke_gradient_angle,
                0.0,
                360.0,
                1.0,
            ),
            bg_gradient_angle: number_state(window, cx, default.bg_gradient_angle, 0.0, 360.0, 1.0),
            text_color: hex_state(window, cx, default.text_color),
            gradient_a: hex_state(window, cx, default.gradient_a),
            gradient_b: hex_state(window, cx, default.gradient_b),
            stroke_color: hex_state(window, cx, default.stroke_color),
            stroke_gradient_a: hex_state(window, cx, default.stroke_gradient_a),
            stroke_gradient_b: hex_state(window, cx, default.stroke_gradient_b),
            bg_color: hex_state(window, cx, default.bg_color),
            bg_gradient_a: hex_state(window, cx, default.bg_gradient_a),
            bg_gradient_b: hex_state(window, cx, default.bg_gradient_b),
            shadow_color: hex_state(window, cx, default.shadow_color),
            text_hex_inline: inline_hex_state(window, cx, default.text_color),
            stroke_hex_inline: inline_hex_state(window, cx, default.stroke_color),
            bg_hex_inline: inline_hex_state(window, cx, default.bg_color),
            shadow_hex_inline: inline_hex_state(window, cx, default.shadow_color),
            text_alpha: number_state(
                window,
                cx,
                f32::from(alpha_pct(default.text_color[3])),
                0.0,
                100.0,
                1.0,
            ),
            stroke_alpha: number_state(
                window,
                cx,
                f32::from(alpha_pct(default.stroke_color[3])),
                0.0,
                100.0,
                1.0,
            ),
            bg_alpha: number_state(
                window,
                cx,
                f32::from(alpha_pct(default.bg_color[3])),
                0.0,
                100.0,
                1.0,
            ),
            shadow_alpha: number_state(
                window,
                cx,
                f32::from(alpha_pct(default.shadow_color[3])),
                0.0,
                100.0,
                1.0,
            ),
            text_angle_inline: number_state(window, cx, default.gradient_angle, 0.0, 360.0, 1.0),
            stroke_angle_inline: number_state(
                window,
                cx,
                default.stroke_gradient_angle,
                0.0,
                360.0,
                1.0,
            ),
            bg_angle_inline: number_state(window, cx, default.bg_gradient_angle, 0.0, 360.0, 1.0),
            font_combobox,
        };

        // One retained picker per color field over the
        // shared library (created once here; the weak
        // self-reference avoids an ownership cycle). The
        // shadow picker is solid-only (angle_state: None).
        let color_library = ColorLibrary::shared(cx);
        let weak_panel = cx.weak_entity();
        let color_pickers = [
            cx.new(|cx| {
                ColorPickerView::new(
                    window,
                    cx,
                    weak_panel.clone(),
                    ColorKind::Fill,
                    color_library.clone(),
                    controls.text_color.clone(),
                    controls.gradient_a.clone(),
                    controls.gradient_b.clone(),
                    Some(controls.gradient_angle.clone()),
                )
            }),
            cx.new(|cx| {
                ColorPickerView::new(
                    window,
                    cx,
                    weak_panel.clone(),
                    ColorKind::Stroke,
                    color_library.clone(),
                    controls.stroke_color.clone(),
                    controls.stroke_gradient_a.clone(),
                    controls.stroke_gradient_b.clone(),
                    Some(controls.stroke_gradient_angle.clone()),
                )
            }),
            cx.new(|cx| {
                ColorPickerView::new(
                    window,
                    cx,
                    weak_panel.clone(),
                    ColorKind::Background,
                    color_library.clone(),
                    controls.bg_color.clone(),
                    controls.bg_gradient_a.clone(),
                    controls.bg_gradient_b.clone(),
                    Some(controls.bg_gradient_angle.clone()),
                )
            }),
            cx.new(|cx| {
                ColorPickerView::new(
                    window,
                    cx,
                    weak_panel.clone(),
                    ColorKind::Shadow,
                    color_library.clone(),
                    controls.shadow_color.clone(),
                    controls.shadow_color.clone(),
                    controls.shadow_color.clone(),
                    None,
                )
            }),
        ];

        let mut subscriptions: Vec<Subscription> = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &controls.font_combobox,
            window,
            |this, _state, event, _window, cx| {
                if let ComboboxEvent::Change(values) = event {
                    if let Some(name) = values.first() {
                        this.set_font_family(name.clone(), cx);
                    }
                }
            },
        ));
        macro_rules! number_subscription {
            ($field:expr, $state:expr) => {{
                let field = $field;
                let state = $state.clone();
                subscriptions.push(cx.subscribe_in(
                    &state,
                    window,
                    move |this, state, event, _window, cx| match event {
                        InputEvent::Change => {
                            let text = state.read(cx).value();
                            this.on_number_input(field, &text, cx);
                        }
                        InputEvent::Focus | InputEvent::Blur => cx.notify(),
                        InputEvent::PressEnter { .. } => {}
                    },
                ));
            }};
        }
        number_subscription!(NumberField::FontSize, controls.font_size);
        number_subscription!(NumberField::LineHeight, controls.line_height);
        number_subscription!(NumberField::LetterSpacing, controls.letter_spacing);
        number_subscription!(NumberField::StrokeWidth, controls.stroke_width);
        number_subscription!(NumberField::BgRadius, controls.bg_radius);
        number_subscription!(NumberField::ShadowDistance, controls.shadow_distance);
        number_subscription!(NumberField::ShadowAngle, controls.shadow_angle);
        number_subscription!(NumberField::ShadowBlur, controls.shadow_blur);
        number_subscription!(NumberField::GradientAngle, controls.gradient_angle);
        number_subscription!(
            NumberField::StrokeGradientAngle,
            controls.stroke_gradient_angle
        );
        number_subscription!(NumberField::BgGradientAngle, controls.bg_gradient_angle);
        number_subscription!(NumberField::AlphaText, controls.text_alpha);
        number_subscription!(NumberField::AlphaStroke, controls.stroke_alpha);
        number_subscription!(NumberField::AlphaBackground, controls.bg_alpha);
        number_subscription!(NumberField::AlphaShadow, controls.shadow_alpha);
        number_subscription!(NumberField::GradientAngle, controls.text_angle_inline);
        number_subscription!(
            NumberField::StrokeGradientAngle,
            controls.stroke_angle_inline
        );
        number_subscription!(NumberField::BgGradientAngle, controls.bg_angle_inline);
        macro_rules! hex_subscription {
            ($field:expr, $state:expr) => {{
                let field = $field;
                let state = $state.clone();
                subscriptions.push(cx.subscribe_in(
                    &state,
                    window,
                    move |this, state, event, _window, cx| match event {
                        InputEvent::Change => {
                            let text = state.read(cx).value();
                            this.apply_hex_input(field, &text, cx);
                        }
                        InputEvent::Focus | InputEvent::Blur => cx.notify(),
                        InputEvent::PressEnter { .. } => {}
                    },
                ));
            }};
        }
        macro_rules! inline_hex_subscription {
            ($field:expr, $state:expr) => {{
                let field = $field;
                let state = $state.clone();
                subscriptions.push(cx.subscribe_in(
                    &state,
                    window,
                    move |this, state, event, _window, cx| match event {
                        InputEvent::Change => {
                            let text = state.read(cx).value();
                            this.apply_inline_hex_input(field, &text, cx);
                        }
                        InputEvent::Focus | InputEvent::Blur => cx.notify(),
                        InputEvent::PressEnter { .. } => {}
                    },
                ));
            }};
        }
        hex_subscription!(HexField::TextColor, controls.text_color);
        hex_subscription!(HexField::GradientA, controls.gradient_a);
        hex_subscription!(HexField::GradientB, controls.gradient_b);
        hex_subscription!(HexField::StrokeColor, controls.stroke_color);
        hex_subscription!(HexField::StrokeGradientA, controls.stroke_gradient_a);
        hex_subscription!(HexField::StrokeGradientB, controls.stroke_gradient_b);
        hex_subscription!(HexField::BgColor, controls.bg_color);
        hex_subscription!(HexField::BgGradientA, controls.bg_gradient_a);
        hex_subscription!(HexField::BgGradientB, controls.bg_gradient_b);
        hex_subscription!(HexField::ShadowColor, controls.shadow_color);
        inline_hex_subscription!(HexField::TextColor, controls.text_hex_inline);
        inline_hex_subscription!(HexField::StrokeColor, controls.stroke_hex_inline);
        inline_hex_subscription!(HexField::BgColor, controls.bg_hex_inline);
        inline_hex_subscription!(HexField::ShadowColor, controls.shadow_hex_inline);

        let observed = cx.observe(&model, |this, model, cx| {
            this.on_model_changed(&model, cx);
            cx.notify();
        });
        subscriptions.push(observed);

        Self {
            model,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            preset_scroll_handle: ScrollHandle::new(),
            controls,
            working: working.clone(),
            committed: working,
            bound_entry: None,
            open_picker: None,
            needs_sync: false,
            fonts_cache: fonts,
            presets: easyscanlate_settings::get(|s| s.style_presets.clone()),
            preset_menu_index: None,
            _preset_menu_subscription: None,
            inpaint_backend: easyscanlate_settings::get(|s| s.inpaint_backend),
            inpaint_busy: false,
            settings: None,
            color_pickers,
            _subscriptions: subscriptions,
        }
    }

    /// The shared project model this panel edits.
    #[cfg(test)]
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The entry the working copy is bound to, if any.
    pub(crate) fn bound_entry(&self) -> Option<EntryId> {
        self.bound_entry
    }

    /// The color field whose picker popover is open, if any
    /// (legacy `style_picker`). The editor builds the
    /// viewer's gradient handle source from this field and
    /// the working copy (VW-12).
    pub(crate) fn open_picker(&self) -> Option<ColorKind> {
        self.open_picker
    }

    /// Record a picker popover open/close (VW-12, legacy
    /// `style_picker`). Opening a field makes it the one
    /// gradient handle source; closing it clears the source
    /// only while it is still the tracked field, so closing
    /// an older popover cannot hide the newer one's handles.
    pub(crate) fn set_picker_open(&mut self, kind: ColorKind, open: bool, cx: &mut Context<Self>) {
        let next = if open {
            Some(kind)
        } else if self.open_picker == Some(kind) {
            None
        } else {
            self.open_picker
        };
        if next != self.open_picker {
            self.open_picker = next;
            cx.notify();
            let snapshot = self.picker_snapshot();
            cx.emit(StylingPanelEvent::PickerChanged(snapshot));
        }
    }

    /// The viewer's gated source for the open picker, if the
    /// field is a gradient in the working copy (None on the
    /// Color tab, on Shadow, with no bound entry, or with no
    /// picker open).
    fn picker_snapshot(&self) -> Option<GradientPickerSnapshot> {
        let kind = self.open_picker?;
        let field = match kind {
            ColorKind::Fill => GradientPickerField::Fill,
            ColorKind::Stroke => GradientPickerField::Stroke,
            ColorKind::Background => GradientPickerField::Background,
            ColorKind::Shadow => return None,
        };
        let entry = self.bound_entry?;
        let (angle, color_a, color_b) = match kind {
            ColorKind::Fill if self.working.text_gradient => (
                self.working.gradient_angle,
                self.working.gradient_a,
                self.working.gradient_b,
            ),
            ColorKind::Stroke if self.working.stroke_gradient => (
                self.working.stroke_gradient_angle,
                self.working.stroke_gradient_a,
                self.working.stroke_gradient_b,
            ),
            ColorKind::Background if self.working.bg_gradient => (
                self.working.bg_gradient_angle,
                self.working.bg_gradient_a,
                self.working.bg_gradient_b,
            ),
            _ => return None,
        };
        Some(GradientPickerSnapshot {
            entry,
            field,
            angle,
            color_a,
            color_b,
        })
    }

    /// Replace the Inpaint Background control's pushed state.
    /// Called at the top of the editor render with the
    /// current backend and bulk-busy flag; never notifies
    /// because that render is already building this frame.
    pub(crate) fn set_inpaint_state(
        &mut self,
        backend: InpaintBackend,
        busy: bool,
        settings: Option<Entity<SettingsState>>,
    ) {
        self.inpaint_backend = backend;
        self.inpaint_busy = busy;
        self.settings = settings;
    }

    /// The default backend the split control's face names.
    pub(crate) fn inpaint_backend(&self) -> InpaintBackend {
        self.inpaint_backend
    }

    /// Whether a bulk run currently gates the Inpaint
    /// Background control (pushed by the editor).
    pub(crate) fn inpaint_busy(&self) -> bool {
        self.inpaint_busy
    }

    /// Whether the Inpaint Background action half can start:
    /// an entry must be bound and no bulk run may be in flight.
    pub(crate) fn can_inpaint_background(&self) -> bool {
        self.bound_entry.is_some() && !self.inpaint_busy
    }

    /// Inpaint Background press handler: gate on the bound
    /// entry and busy state, then report the intent to the
    /// editor, which owns the engine wiring and the run entity.
    pub(crate) fn request_inpaint_background(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.can_inpaint_background() {
            return false;
        }
        cx.emit(StylingPanelEvent::InpaintBackgroundRequested);
        true
    }

    /// Whether Auto Detect can start: an entry must be bound
    /// and no bulk run may be in flight (legacy header_row's
    /// can_auto = selected && !is_bulk_busy).
    pub(crate) fn can_auto_detect(&self) -> bool {
        self.bound_entry.is_some() && !self.inpaint_busy
    }

    /// Auto Detect press handler: gate on the bound entry and
    /// bulk-busy state, then report the intent to the editor,
    /// which owns the EngineWiring and the StyleRun entity.
    pub(crate) fn request_auto_detect(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.can_auto_detect() {
            return false;
        }
        cx.emit(StylingPanelEvent::AutoDetectRequested);
        true
    }

    /// Backend menu selection (legacy select-only): remember
    /// the backend and persist it, so the editor's next submit
    /// snapshot starts the chosen backend. Writes through the
    /// shell settings entity when bound; standalone panels
    /// fall back to the process-wide store.
    pub(crate) fn select_inpaint_backend(
        &mut self,
        backend: InpaintBackend,
        cx: &mut Context<Self>,
    ) {
        if self.inpaint_backend != backend {
            self.inpaint_backend = backend;
            cx.notify();
        }
        match &self.settings {
            Some(settings) => {
                let _ = crate::features::settings_ui::write::write_settings(settings, cx, |s| {
                    s.inpaint_backend = backend
                });
            }
            None => {
                let _ = easyscanlate_settings::modify(|s| s.inpaint_backend = backend);
            }
        }
    }

    /// The retained custom picker for one color field
    /// (created once in new; the sections render it
    /// inside the field's popover).
    pub(crate) fn color_picker(&self, kind: ColorKind) -> Entity<ColorPickerView> {
        self.color_pickers[kind.ix()].clone()
    }

    /// The retained closed-field editors for `kind`:
    /// inline RGB hex, alpha percent, and the gradient
    /// angle (separate from the picker's states; None for
    /// shadows).
    pub(crate) fn color_field_states(&self, kind: ColorKind) -> ColorFieldStates {
        match kind {
            ColorKind::Fill => ColorFieldStates {
                hex: self.controls.text_hex_inline.clone(),
                alpha: self.controls.text_alpha.clone(),
                angle: Some(self.controls.text_angle_inline.clone()),
            },
            ColorKind::Stroke => ColorFieldStates {
                hex: self.controls.stroke_hex_inline.clone(),
                alpha: self.controls.stroke_alpha.clone(),
                angle: Some(self.controls.stroke_angle_inline.clone()),
            },
            ColorKind::Background => ColorFieldStates {
                hex: self.controls.bg_hex_inline.clone(),
                alpha: self.controls.bg_alpha.clone(),
                angle: Some(self.controls.bg_angle_inline.clone()),
            },
            ColorKind::Shadow => ColorFieldStates {
                hex: self.controls.shadow_hex_inline.clone(),
                alpha: self.controls.shadow_alpha.clone(),
                angle: None,
            },
        }
    }

    /// Request a control re-sync on the next render
    /// (the picker calls this after discrete applies so
    /// retained hex/angle texts follow the working copy;
    /// the sync's Change echoes are absorbed by the
    /// setters' equality guards).
    pub(crate) fn request_control_sync(&mut self) {
        self.needs_sync = true;
    }

    /// The working style copy (uncommitted edits included).
    pub(crate) fn working_style(&self) -> &EntryStyle {
        &self.working
    }

    /// Whether the working copy differs from the bound
    /// entry's committed style. The editor routes this into
    /// its dirty/close-guard input and commits it before every
    /// save snapshot (issue #309).
    pub(crate) fn has_uncommitted_edits(&self) -> bool {
        self.bound_entry.is_some() && self.working != self.committed
    }

    /// Font families the text system currently sees,
    /// sorted and deduped for the pure partition.
    fn installed_fonts(cx: &App) -> Vec<String> {
        let mut names: Vec<String> = cx
            .text_system()
            .all_font_names()
            .iter()
            .map(|name| name.to_string())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Adopt an external style change to the bound entry
    /// (engine/undo): refresh the committed snapshot and
    /// the working copy, and request a control re-sync.
    /// Our own commit echo compares equal and is ignored.
    fn on_model_changed(&mut self, model: &Entity<ProjectModel>, cx: &mut Context<Self>) {
        let Some(entry) = self.bound_entry else {
            return;
        };
        let current = model.read(cx).project().entry_style(entry);
        if current == self.committed {
            return;
        }
        self.committed = current.clone();
        if current != self.working {
            self.working = current;
            self.needs_sync = true;
        }
    }

    /// Write the working copy to the bound entry when it
    /// has uncommitted edits: one model event (through
    /// `set_entry_style`), no panel notification of its
    /// own. Returns whether a commit landed.
    pub(crate) fn commit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.bound_entry else {
            return false;
        };
        if self.working == self.committed {
            return false;
        }
        let style = self.working.clone();
        self.model
            .update(cx, |model, cx| model.set_entry_style(entry, style, cx));
        self.committed = self.working.clone();
        true
    }

    /// Selection-change entry point (the editor forwards
    /// the Results panel's `SelectionChanged` here):
    /// commit the working copy to the previous entry,
    /// bind the new entry, load its style, and notify
    /// observers once. Re-selecting the bound entry is a
    /// silent no-op.
    pub(crate) fn on_selection_changed(
        &mut self,
        next: Option<EntryId>,
        cx: &mut Context<Self>,
    ) -> bool {
        if next == self.bound_entry {
            return false;
        }
        self.commit(cx);
        self.bound_entry = next;
        // A picker is per-entry chrome (legacy cleared
        // `style_picker` on selection); the popover may be
        // torn down with the panel's next render.
        self.open_picker = None;
        let style = next
            .map(|entry| self.model.read(cx).project().entry_style(entry))
            .unwrap_or_default();
        self.working = style.clone();
        self.committed = style;
        self.needs_sync = true;
        cx.notify();
        true
    }

    /// Apply one working-copy mutation: inert while no
    /// entry is bound (legacy parity), and notifies only
    /// when the copy actually changes. Equality guards
    /// also absorb the Change events the programmatic
    /// control sync emits.
    fn mutate_working(&mut self, apply: impl FnOnce(&mut EntryStyle), cx: &mut Context<Self>) {
        if self.bound_entry.is_none() {
            return;
        }
        let mut next = self.working.clone();
        apply(&mut next);
        if next != self.working {
            self.working = next;
            cx.notify();
            // The open picker owns the viewer's gradient
            // handle source (VW-12): a live tab/stop/angle
            // edit must reach the canvas even though the
            // model commit still waits for selection/OK.
            if self.open_picker.is_some() {
                let snapshot = self.picker_snapshot();
                cx.emit(StylingPanelEvent::PickerChanged(snapshot));
            }
        }
    }

    /// Number-input change: parse, then route to the
    /// field setter (which clamps, legacy parity).
    /// Unparseable in-progress text (`""`, `"-"`) leaves
    /// the working copy untouched.
    fn on_number_input(&mut self, field: NumberField, text: &str, cx: &mut Context<Self>) {
        let Ok(value) = text.trim().parse::<f32>() else {
            return;
        };
        match field {
            NumberField::FontSize => self.set_font_size(value, cx),
            NumberField::LineHeight => self.set_line_height(value, cx),
            NumberField::LetterSpacing => self.set_letter_spacing(value, cx),
            NumberField::StrokeWidth => self.set_stroke_width(value, cx),
            NumberField::BgRadius => self.set_bg_radius(value, cx),
            NumberField::ShadowDistance => self.set_shadow_distance(value, cx),
            NumberField::ShadowAngle => self.set_shadow_angle(value, cx),
            NumberField::ShadowBlur => self.set_shadow_blur(value, cx),
            NumberField::GradientAngle => self.set_gradient_angle(value, cx),
            NumberField::StrokeGradientAngle => self.set_stroke_gradient_angle(value, cx),
            NumberField::BgGradientAngle => self.set_bg_gradient_angle(value, cx),
            NumberField::AlphaText => self.set_color_alpha(ColorKind::Fill, value, cx),
            NumberField::AlphaStroke => self.set_color_alpha(ColorKind::Stroke, value, cx),
            NumberField::AlphaBackground => self.set_color_alpha(ColorKind::Background, value, cx),
            NumberField::AlphaShadow => self.set_color_alpha(ColorKind::Shadow, value, cx),
        }
    }

    /// Hex-input change: parse through the pure model
    /// helper (short/long forms, `"None"` sentinel) and
    /// store the bytes. Returns whether the text parsed;
    /// invalid text leaves the working copy untouched.
    pub(crate) fn apply_hex_input(
        &mut self,
        field: HexField,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rgba) = parse_hex_rgba(text) else {
            return false;
        };
        self.mutate_working(
            |style| match field {
                HexField::TextColor => style.text_color = rgba,
                HexField::GradientA => style.gradient_a = rgba,
                HexField::GradientB => style.gradient_b = rgba,
                HexField::StrokeColor => style.stroke_color = rgba,
                HexField::StrokeGradientA => style.stroke_gradient_a = rgba,
                HexField::StrokeGradientB => style.stroke_gradient_b = rgba,
                HexField::BgColor => style.bg_color = rgba,
                HexField::BgGradientA => style.bg_gradient_a = rgba,
                HexField::BgGradientB => style.bg_gradient_b = rgba,
                HexField::ShadowColor => style.shadow_color = rgba,
            },
            cx,
        );
        true
    }

    /// The solid color the closed field shows for `kind`
    /// (gradient stops live in the picker).
    fn solid_color(kind: ColorKind, style: &EntryStyle) -> [u8; 4] {
        match kind {
            ColorKind::Fill => style.text_color,
            ColorKind::Stroke => style.stroke_color,
            ColorKind::Background => style.bg_color,
            ColorKind::Shadow => style.shadow_color,
        }
    }

    /// Closed-field hex change: accept the legacy pill's
    /// RGB forms (3/6 digits, or `"None"`) and keep the
    /// field's current alpha, because the pill owns alpha
    /// in its separate percent field. Four/eight-digit
    /// input is an in-progress RGB entry, not an alpha
    /// edit, so it is ignored until a valid length is
    /// typed (Iced's parser accepts 3 or 6 only).
    pub(crate) fn apply_inline_hex_input(
        &mut self,
        field: HexField,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let trimmed = text.trim();
        let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
        let transparent = trimmed.eq_ignore_ascii_case("none");
        if !transparent && !matches!(digits.len(), 3 | 6) {
            return false;
        }
        let Some(mut rgba) = parse_hex_rgba(text) else {
            return false;
        };
        if !transparent {
            rgba[3] = hex_field_color(self.working_style(), field)[3];
        }
        self.mutate_working(
            |style| match field {
                HexField::TextColor => style.text_color = rgba,
                HexField::GradientA => style.gradient_a = rgba,
                HexField::GradientB => style.gradient_b = rgba,
                HexField::StrokeColor => style.stroke_color = rgba,
                HexField::StrokeGradientA => style.stroke_gradient_a = rgba,
                HexField::StrokeGradientB => style.stroke_gradient_b = rgba,
                HexField::BgColor => style.bg_color = rgba,
                HexField::BgGradientA => style.bg_gradient_a = rgba,
                HexField::BgGradientB => style.bg_gradient_b = rgba,
                HexField::ShadowColor => style.shadow_color = rgba,
            },
            cx,
        );
        true
    }

    /// Closed-field alpha percent: quantize to whole
    /// points (legacy `alpha_pct`) and store the matching
    /// byte. Programmatic control syncs use `set_value`,
    /// which emits no change event, so this only runs for
    /// a real edit.
    pub(crate) fn set_color_alpha(&mut self, kind: ColorKind, pct: f32, cx: &mut Context<Self>) {
        let pct = pct.round().clamp(0.0, 100.0) as u8;
        let alpha = (f32::from(pct) * 2.55).round().clamp(0.0, 255.0) as u8;
        self.mutate_working(
            |style| match kind {
                ColorKind::Fill => style.text_color[3] = alpha,
                ColorKind::Stroke => style.stroke_color[3] = alpha,
                ColorKind::Background => style.bg_color[3] = alpha,
                ColorKind::Shadow => style.shadow_color[3] = alpha,
            },
            cx,
        );
    }

    pub(crate) fn set_font_family(&mut self, name: String, cx: &mut Context<Self>) {
        self.mutate_working(|s| s.font_family = Some(name), cx);
    }

    /// Bold toggle (legacy `handle_bold`): enabling needs a Bold
    /// face; families with Bold + Italic but no combined BoldItalic
    /// face act as an exclusive switcher (enabling Bold clears
    /// Italic). Clearing is always allowed, and the stored flag is
    /// kept on unsupported families (the disabled segment stays
    /// selected, matching Iced's auto-detected value).
    pub(crate) fn toggle_bold(&mut self, cx: &mut Context<Self>) {
        let next = !self.working.bold;
        let support =
            crate::fonts::font_support(Some(crate::fonts::entry_font_family(&self.working)));
        if next && !support.has_bold {
            return;
        }
        let clear_italic = next && support.is_exclusive();
        self.mutate_working(
            |s| {
                s.bold = next;
                if clear_italic {
                    s.italic = false;
                }
            },
            cx,
        );
    }

    /// Italic toggle (see `toggle_bold`).
    pub(crate) fn toggle_italic(&mut self, cx: &mut Context<Self>) {
        let next = !self.working.italic;
        let support =
            crate::fonts::font_support(Some(crate::fonts::entry_font_family(&self.working)));
        if next && !support.has_italic {
            return;
        }
        let clear_bold = next && support.is_exclusive();
        self.mutate_working(
            |s| {
                s.italic = next;
                if clear_bold {
                    s.bold = false;
                }
            },
            cx,
        );
    }

    pub(crate) fn set_text_align(&mut self, align: TextAlign, cx: &mut Context<Self>) {
        self.mutate_working(|s| s.text_align = align, cx);
    }

    /// Caps toggle: selecting the active mode clears it
    /// to `None`; the two offered modes are mutually
    /// exclusive (legacy AA/Aa segments).
    pub(crate) fn toggle_caps(&mut self, mode: CapsMode, cx: &mut Context<Self>) {
        let next = if self.working.caps == mode {
            CapsMode::None
        } else {
            mode
        };
        self.mutate_working(|s| s.caps = next, cx);
    }

    pub(crate) fn set_auto_size(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.mutate_working(|s| s.auto_size = enabled, cx);
    }

    pub(crate) fn set_font_size(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(1.0, 500.0);
        self.mutate_working(|s| s.font_size = value, cx);
    }

    pub(crate) fn set_line_height(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.5, 3.0);
        self.mutate_working(|s| s.line_height = value, cx);
    }

    pub(crate) fn set_letter_spacing(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 20.0);
        self.mutate_working(|s| s.letter_spacing = value, cx);
    }

    pub(crate) fn set_stroke_width(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 50.0);
        self.mutate_working(|s| s.stroke_width = value, cx);
    }

    pub(crate) fn set_bg_radius(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 100.0);
        self.mutate_working(|s| s.bg_radius = value, cx);
    }

    pub(crate) fn set_shadow_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.mutate_working(|s| s.shadow_enabled = enabled, cx);
    }

    pub(crate) fn set_shadow_distance(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 50.0);
        self.mutate_working(|s| s.shadow_distance = value, cx);
    }

    pub(crate) fn set_shadow_angle(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = normalize_angle(value);
        self.mutate_working(|s| s.shadow_angle = value, cx);
    }

    pub(crate) fn set_shadow_blur(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = value.clamp(0.0, 20.0);
        self.mutate_working(|s| s.shadow_blur = value, cx);
    }

    pub(crate) fn set_gradient_angle(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = normalize_angle(value);
        self.mutate_working(|s| s.gradient_angle = value, cx);
    }

    pub(crate) fn set_stroke_gradient_angle(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = normalize_angle(value);
        self.mutate_working(|s| s.stroke_gradient_angle = value, cx);
    }

    pub(crate) fn set_bg_gradient_angle(&mut self, value: f32, cx: &mut Context<Self>) {
        let value = normalize_angle(value);
        self.mutate_working(|s| s.bg_gradient_angle = value, cx);
    }

    /// Live angle commit from the viewer's gradient handle
    /// (VW-12, legacy `handle_gradient_angle`): only the
    /// bound entry's gradient-enabled field accepts it, and
    /// the whole working copy commits so the picker's other
    /// live edits and the new angle land in one model event.
    /// The kit popover that gated the handle already closed
    /// on the canvas press that started the drag, so the
    /// gate here is the bound entry and its gradient field,
    /// not `open_picker`.
    pub(crate) fn apply_gradient_angle(
        &mut self,
        id: EntryId,
        kind: ColorKind,
        angle: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.bound_entry != Some(id) {
            return false;
        }
        let normalized = normalize_angle(angle);
        let mut next = self.working.clone();
        let current = match kind {
            ColorKind::Fill if next.text_gradient => next.gradient_angle,
            ColorKind::Stroke if next.stroke_gradient => next.stroke_gradient_angle,
            ColorKind::Background if next.bg_gradient => next.bg_gradient_angle,
            _ => return false,
        };
        if (normalize_angle(current) - normalized).abs() < 0.05 {
            return false;
        }
        match kind {
            ColorKind::Fill => next.gradient_angle = normalized,
            ColorKind::Stroke => next.stroke_gradient_angle = normalized,
            ColorKind::Background => next.bg_gradient_angle = normalized,
            ColorKind::Shadow => return false,
        }
        self.working = next;
        self.commit(cx);
        self.needs_sync = true;
        cx.notify();
        if self.open_picker.is_some() {
            let snapshot = self.picker_snapshot();
            cx.emit(StylingPanelEvent::PickerChanged(snapshot));
        }
        true
    }

    /// Fill gradient toggle: enabling seeds both stops
    /// from the solid text color when not already a
    /// gradient (legacy picker tab-change parity).
    pub(crate) fn set_fill_gradient(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.mutate_working(
            |s| {
                if enabled && !s.text_gradient {
                    s.gradient_a = s.text_color;
                    s.gradient_b = s.text_color;
                }
                s.text_gradient = enabled;
            },
            cx,
        );
    }

    pub(crate) fn set_stroke_gradient(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.mutate_working(
            |s| {
                if enabled && !s.stroke_gradient {
                    s.stroke_gradient_a = s.stroke_color;
                    s.stroke_gradient_b = s.stroke_color;
                }
                s.stroke_gradient = enabled;
            },
            cx,
        );
    }

    pub(crate) fn set_bg_gradient(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.mutate_working(
            |s| {
                if enabled && !s.bg_gradient {
                    s.bg_gradient_a = s.bg_color;
                    s.bg_gradient_b = s.bg_color;
                }
                s.bg_gradient = enabled;
            },
            cx,
        );
    }

    /// Every retained control text/selection mirrors the
    /// working copy. Called on the render-time drift
    /// guard; the Change events `set_value` emits are
    /// absorbed by the setters' equality guards.
    fn sync_controls(&self, window: &mut Window, cx: &mut App) {
        let style = &self.working;
        set_input_text(
            &self.controls.font_size,
            fmt_num(style.font_size),
            window,
            cx,
        );
        set_input_text(
            &self.controls.line_height,
            fmt_num(style.line_height),
            window,
            cx,
        );
        set_input_text(
            &self.controls.letter_spacing,
            fmt_num(style.letter_spacing),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_width,
            fmt_num(style.stroke_width),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_radius,
            fmt_num(style.bg_radius),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_distance,
            fmt_num(style.shadow_distance),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_angle,
            fmt_num(style.shadow_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_blur,
            fmt_num(style.shadow_blur),
            window,
            cx,
        );
        set_input_text(
            &self.controls.gradient_angle,
            fmt_num(style.gradient_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_gradient_angle,
            fmt_num(style.stroke_gradient_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_gradient_angle,
            fmt_num(style.bg_gradient_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.text_color,
            format_hex_rgba(style.text_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.gradient_a,
            format_hex_rgba(style.gradient_a),
            window,
            cx,
        );
        set_input_text(
            &self.controls.gradient_b,
            format_hex_rgba(style.gradient_b),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_color,
            format_hex_rgba(style.stroke_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_gradient_a,
            format_hex_rgba(style.stroke_gradient_a),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_gradient_b,
            format_hex_rgba(style.stroke_gradient_b),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_color,
            format_hex_rgba(style.bg_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_gradient_a,
            format_hex_rgba(style.bg_gradient_a),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_gradient_b,
            format_hex_rgba(style.bg_gradient_b),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_color,
            format_hex_rgba(style.shadow_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.text_hex_inline,
            inline_hex_text(style.text_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_hex_inline,
            inline_hex_text(style.stroke_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_hex_inline,
            inline_hex_text(style.bg_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_hex_inline,
            inline_hex_text(style.shadow_color),
            window,
            cx,
        );
        set_input_text(
            &self.controls.text_alpha,
            alpha_pct(style.text_color[3]).to_string(),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_alpha,
            alpha_pct(style.stroke_color[3]).to_string(),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_alpha,
            alpha_pct(style.bg_color[3]).to_string(),
            window,
            cx,
        );
        set_input_text(
            &self.controls.shadow_alpha,
            alpha_pct(style.shadow_color[3]).to_string(),
            window,
            cx,
        );
        set_input_text(
            &self.controls.text_angle_inline,
            fmt_num(style.gradient_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.stroke_angle_inline,
            fmt_num(style.stroke_gradient_angle),
            window,
            cx,
        );
        set_input_text(
            &self.controls.bg_angle_inline,
            fmt_num(style.bg_gradient_angle),
            window,
            cx,
        );
        if let Some(family) = style.font_family.clone() {
            self.controls.font_combobox.update(cx, |state, cx| {
                state.set_selected_values(&[family], window, cx);
            });
        }
    }

    /// Font-list drift guard: rebuild the combobox items
    /// (and re-select the working family) when the text
    /// system sees new families since construction.
    fn refresh_fonts(&mut self, window: &mut Window, cx: &mut App) {
        let installed = Self::installed_fonts(cx);
        if installed == self.fonts_cache {
            return;
        }
        let items = font::build_font_items(&installed, self.working.font_family.as_deref());
        let family = self.working.font_family.clone();
        self.controls.font_combobox.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            if let Some(family) = family {
                state.set_selected_values(&[family], window, cx);
            }
        });
        self.fonts_cache = installed;
    }

    /// Persist the preset slots to the settings store
    /// (write-through, legacy handler parity). Best-effort:
    /// a failed write keeps the in-memory slots and prints
    /// from inside the store.
    fn persist_presets(&self) {
        let presets = self.presets.clone();
        let _ = easyscanlate_settings::modify(|s| s.style_presets = presets);
    }

    /// Reset the bound entry's style to the default preset
    /// (the header Reset action): slot 0 is the settings
    /// store's default style, falling back to
    /// `EntryStyle::default()` when that slot is empty.
    /// Iced's header reset was a visual-only placeholder
    /// (`on_press_maybe(None)` rendered the button disabled);
    /// the port wires the same control and commits it like a
    /// preset apply (SP-11).
    pub(crate) fn reset_style(&mut self, cx: &mut Context<Self>) {
        if self.bound_entry.is_none() {
            return;
        }
        let style = self.presets.get(0).unwrap_or_default();
        if style != self.working {
            self.working = style;
            self.needs_sync = true;
        }
        self.commit(cx);
        cx.notify();
    }

    /// Apply preset `index` to the bound entry: load it
    /// into the working copy and commit immediately
    /// (legacy apply parity). Inert with no bound entry
    /// or an empty slot.
    pub(crate) fn apply_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.bound_entry.is_none() {
            return;
        }
        let Some(style) = self.presets.get(index) else {
            return;
        };
        if style != self.working {
            self.working = style;
            self.needs_sync = true;
        }
        self.commit(cx);
        cx.notify();
    }

    /// Capture the working style into the first empty
    /// preset slot, or append a new slot when none is
    /// empty (legacy add parity). Persists.
    pub(crate) fn add_preset_from_working(&mut self, cx: &mut Context<Self>) {
        self.presets.add(self.working.clone());
        self.persist_presets();
        cx.notify();
    }

    /// Replace slot `index` with the working style. Persists.
    pub(crate) fn replace_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        self.presets.replace(index, self.working.clone());
        self.preset_menu_index = None;
        self._preset_menu_subscription = None;
        self.persist_presets();
        cx.notify();
    }

    /// Empty slot `index`. Persists.
    pub(crate) fn remove_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        self.presets.remove(index);
        self.preset_menu_index = None;
        self._preset_menu_subscription = None;
        self.persist_presets();
        cx.notify();
    }

    /// A slot's context menu opened (SP-10): keep iced's pressed
    /// border on that tile and subscribe to the popup's dismissal,
    /// which is how an outside click, Escape or item activation
    /// clears the slot (the menu is an overlay, not an inline row).
    pub(crate) fn on_preset_menu_opened(
        &mut self,
        index: usize,
        popup: Entity<PopupMenu>,
        cx: &mut Context<Self>,
    ) {
        self.preset_menu_index = Some(index);
        self._preset_menu_subscription = Some(cx.subscribe(
            &popup,
            |this, _popup, _event: &DismissEvent, cx| {
                // The subscription stays until the next menu replaces
                // it; dropping it inside its own callback would mutate
                // the popup's observer list mid-dispatch.
                this.preset_menu_index = None;
                cx.notify();
            },
        ));
        cx.notify();
    }
}

impl EventEmitter<StylingPanelEvent> for StylingPanel {}
impl EventEmitter<PanelEvent> for StylingPanel {}

impl Focusable for StylingPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for StylingPanel {
    fn panel_name(&self) -> &'static str {
        STYLING_PANEL_NAME
    }
}

impl Panel for StylingPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Styling"))
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Styling")
    }

    /// The card itself carries the Typography header (with Auto
    /// Detect/reset), so no dock title row is drawn.
    fn title_bar(&self, _cx: &App) -> bool {
        false
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for StylingPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Drift guards first: fonts loaded after construction
        // rebuild the picker items, and a selection/external
        // load re-syncs every control text from the working
        // copy. Both read current authoritative state; the
        // common path is a single Vec compare.
        self.refresh_fonts(window, cx);
        if self.needs_sync {
            self.needs_sync = false;
            self.sync_controls(window, cx);
        }
        let enabled = self.bound_entry.is_some();
        let auto_enabled = self.can_auto_detect();
        let panel = cx.entity();
        let auto_panel = panel.clone();
        let reset_panel = panel.clone();
        let style = self.working.clone();
        let controls = self.controls.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(design_rems(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child("Typography"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .debug_selector(|| STYLING_AUTO_DETECT_SELECTOR.to_string())
                            .child(
                                Button::new("styling-auto-detect")
                                    .small()
                                    .icon(IconName::Sparkles)
                                    .label("Auto Detect")
                                    .tooltip("Auto detect style")
                                    .disabled(!auto_enabled)
                                    .on_click(move |_event, _window, cx| {
                                        auto_panel.update(cx, |this, cx| {
                                            this.request_auto_detect(cx);
                                        });
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| STYLING_RESET_SELECTOR.to_string())
                            .child(
                                Button::new("styling-reset")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RotateCcw)
                                    .tooltip("Reset style")
                                    .disabled(!enabled)
                                    .on_click(move |_event, _window, cx| {
                                        reset_panel.update(cx, |this, cx| this.reset_style(cx));
                                    }),
                            ),
                    ),
            )
            .child(font::FontField::new(
                controls.font_combobox.clone(),
                enabled,
            ))
            .child(FormatAlignRow::new(style.clone(), enabled, panel.clone()))
            .child(TypographySection::new(
                style.clone(),
                controls.clone(),
                enabled,
                panel.clone(),
            ))
            .child(ColorSection::new(
                ColorKind::Fill,
                style.clone(),
                enabled,
                panel.clone(),
                None,
            ))
            .child(ColorSection::new(
                ColorKind::Stroke,
                style.clone(),
                enabled,
                panel.clone(),
                Some(TrailingNumber {
                    label: SharedString::from("Width"),
                    state: controls.stroke_width.clone(),
                }),
            ))
            .child(div().flex().flex_col().gap_2().child(ShadowSection::new(
                style.clone(),
                controls.clone(),
                enabled,
                panel.clone(),
            )))
            .child(ColorSection::new(
                ColorKind::Background,
                style.clone(),
                enabled,
                panel.clone(),
                Some(TrailingNumber {
                    label: SharedString::from("Corner"),
                    state: controls.bg_radius.clone(),
                }),
            ))
            .child(InpaintBackgroundControl::new(
                self.inpaint_backend(),
                enabled,
                self.inpaint_busy(),
                panel.clone(),
            ))
            .child(presets::PresetsGrid::new(
                self.presets.as_slice().to_vec(),
                enabled,
                self.preset_menu_index,
                panel.clone(),
                self.preset_scroll_handle.clone(),
            ))
            // Iced's panel view draws the hint under the preset strip
            // unconditionally; only the controls gate on a selection.
            .child(
                div()
                    .debug_selector(|| STYLING_HINT_SELECTOR.to_string())
                    .text_size(design_rems(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(NO_SELECTION_HINT),
            );
        let card = div()
            .debug_selector(|| STYLING_CARD_SELECTOR.to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .rounded(px(EDITOR_CARD_RADIUS))
            .bg(crate::shell::theme::panel_bg())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("styling-panel-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(body),
                    )
                    .child(Scrollbar::vertical(&self.scroll_handle)),
            );
        div()
            .id(STYLING_PANEL_SELECTOR)
            .track_focus(&self.focus_handle)
            .debug_selector(|| STYLING_PANEL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .p(px(EDITOR_CARD_MARGIN))
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{
        EntrySource, EntryStyle, ImageId, ModelEvent, NewEntry, Project, Quad,
    };
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent,
        Subscription, TestAppContext, TextRun, VisualTestContext, font, hsla, point, px,
    };

    use easyscanlate_settings::InpaintBackend;

    use super::font::{STYLING_FONT_PICKER_SELECTOR, build_font_items};
    use super::presets::PRESETS_SCROLLBAR_SELECTOR;
    use super::sections::{
        STYLING_ALIGN_GROUP_SELECTOR, STYLING_BOLD_SLOT_SELECTOR, STYLING_CASE_GROUP_SELECTOR,
        STYLING_FORMAT_GROUP_SELECTOR, STYLING_ITALIC_SLOT_SELECTOR, face_tooltip,
    };
    use super::{
        ColorKind, HexField, NumberField, STYLING_HINT_SELECTOR, STYLING_PANEL_SELECTOR,
        STYLING_RESET_SELECTOR, StylingPanel, fmt_num, normalize_angle,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;
    use crate::settings_state::SettingsState;

    /// Model-event recorder: counts `EntryStyleUpdated`
    /// deliveries per entry id.
    struct StyleRecorder {
        style_updates: Vec<easyscanlate_model::EntryId>,
        _subscriptions: Vec<Subscription>,
    }

    impl StyleRecorder {
        fn new(model: &Entity<ProjectModel>, cx: &mut gpui_kit::Context<Self>) -> Self {
            let subscribed = cx.subscribe(model, |this, _model, event: &ModelEvent, _cx| {
                if let ModelEvent::EntryStyleUpdated { id } = event {
                    this.style_updates.push(*id);
                }
            });
            Self {
                style_updates: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    fn quad_at(y: f32) -> Quad {
        Quad {
            points: [[0.0, y], [10.0, y], [10.0, y + 10.0], [0.0, y + 10.0]],
        }
    }

    fn model_with_two_entries(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectModel>,
        ImageId,
        Vec<easyscanlate_model::EntryId>,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let entries = vec![
            NewEntry {
                source: EntrySource::AutoOcr,
                text: "alpha".to_string(),
                score: 0.9,
                quad: quad_at(0.0),
            },
            NewEntry {
                source: EntrySource::AutoOcr,
                text: "beta".to_string(),
                score: 0.9,
                quad: quad_at(20.0),
            },
        ];
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, entries, cx)
            })
            .expect("non-empty entry batch");
        (model, image_id, ids)
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<StylingPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|window, cx| StylingPanel::new(window, model, cx));
        (panel, vcx.clone())
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    fn recorder_on(cx: &mut TestAppContext, model: &Entity<ProjectModel>) -> Entity<StyleRecorder> {
        let model = model.clone();
        cx.new(move |cx| StyleRecorder::new(&model, cx))
    }

    fn style_updates(
        cx: &mut TestAppContext,
        recorder: &Entity<StyleRecorder>,
    ) -> Vec<easyscanlate_model::EntryId> {
        recorder.update(cx, |recorder, _cx| recorder.style_updates.clone())
    }

    fn entry_style(
        cx: &mut TestAppContext,
        model: &Entity<ProjectModel>,
        id: easyscanlate_model::EntryId,
    ) -> EntryStyle {
        model.update(cx, |model, _cx| model.project().entry_style(id))
    }

    /// Styling-panel event recorder: every semantic event the
    /// panel reports to its owner.
    struct StylingEventRecorder {
        events: Vec<super::StylingPanelEvent>,
        _subscription: Subscription,
    }

    impl StylingEventRecorder {
        fn new(panel: &Entity<StylingPanel>, cx: &mut gpui_kit::Context<Self>) -> Self {
            let subscription = cx.subscribe(
                panel,
                |this, _panel, event: &super::StylingPanelEvent, _cx| {
                    this.events.push(*event);
                },
            );
            Self {
                events: Vec::new(),
                _subscription: subscription,
            }
        }
    }

    fn styling_events(
        cx: &mut TestAppContext,
        recorder: &Entity<StylingEventRecorder>,
    ) -> Vec<super::StylingPanelEvent> {
        recorder.update(cx, |recorder, _cx| recorder.events.clone())
    }

    /// TH-04: the styling toggles sit in Iced's bordered segmented
    /// wells (bold/italic 1 portion, alignment 2 portions, caps under
    /// the Case caption) instead of floating button rows.
    #[gpui_kit::test]
    fn styling_toggles_use_the_bordered_segment_groups(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_two_entries(cx);
        let (_panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        let format = vcx
            .debug_bounds(STYLING_FORMAT_GROUP_SELECTOR)
            .expect("bold/italic segment group is drawn");
        let align = vcx
            .debug_bounds(STYLING_ALIGN_GROUP_SELECTOR)
            .expect("alignment segment group is drawn");
        let case = vcx
            .debug_bounds(STYLING_CASE_GROUP_SELECTOR)
            .expect("case segment group is drawn");
        for (name, bounds) in [("format", &format), ("alignment", &align), ("case", &case)] {
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{name} group well has a drawn surface: {bounds:?}"
            );
        }
        // Legacy FillPortion(1) / FillPortion(2) row.
        let ratio = f32::from(align.size.width) / f32::from(format.size.width);
        assert!(
            (ratio - 2.0).abs() < 0.2,
            "alignment group keeps the legacy 2x portion: {ratio}"
        );
    }

    /// SP-11: iced draws the empty-selection hint under the preset
    /// strip even while an entry is selected; only the controls gate
    /// on the binding.
    #[gpui_kit::test]
    fn styling_hint_stays_visible_with_a_selection(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(STYLING_HINT_SELECTOR).is_some(),
            "the hint is drawn with no selection"
        );
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(STYLING_HINT_SELECTOR).is_some(),
            "the hint stays drawn with a bound entry"
        );
    }

    /// SP-11: the header Reset applies the default preset (slot 0,
    /// factory `EntryStyle::default()`). Iced's header reset was a
    /// visual-only placeholder; the port wires the same control and
    /// commits it like a preset apply.
    #[gpui_kit::test]
    fn styling_reset_applies_the_default_preset(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        model.update(cx, |model, cx| {
            model.set_entry_style(
                ids[0],
                EntryStyle {
                    font_size: 12.0,
                    bold: false,
                    ..EntryStyle::default()
                },
                cx,
            );
        });
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        panel.update(cx, |panel, cx| {
            panel.set_font_size(42.0, cx);
            panel.toggle_bold(cx);
        });
        draw(&mut vcx);
        let reset = vcx
            .debug_bounds(STYLING_RESET_SELECTOR)
            .expect("the header reset is drawn");
        vcx.simulate_click(reset.center(), Modifiers::default());
        draw(&mut vcx);

        let expected = panel.update(cx, |panel, _cx| panel.presets.get(0).unwrap_or_default());
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            expected,
            "reset loads the default preset into the working copy"
        );
        assert_eq!(
            entry_style(cx, &model, ids[0]),
            expected,
            "reset commits the default style to the bound entry"
        );
    }

    /// SP-11: iced wraps the two-row preset grid in an embedded
    /// horizontal scrollable, so an overflowing strip keeps a visible
    /// horizontal scrollbar and scrolls.
    #[gpui_kit::test]
    fn preset_strip_keeps_a_horizontal_scrollbar(cx: &mut TestAppContext) {
        let (model, _image, _ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        assert!(
            vcx.debug_bounds(PRESETS_SCROLLBAR_SELECTOR).is_some(),
            "the strip mounts its horizontal scrollbar"
        );
        assert!(
            panel.update(cx, |panel, _cx| panel.preset_scroll_handle.max_offset().x) <= px(0.0),
            "the factory strip fits its panel"
        );

        // Force an overflow; keep the shared settings store untouched.
        let original = panel.update(cx, |panel, _cx| panel.presets.clone());
        panel.update(cx, |panel, _cx| {
            for _ in 0..200 {
                panel.presets.add(EntryStyle::default());
            }
        });
        draw(&mut vcx);
        assert!(
            panel.update(cx, |panel, _cx| panel.preset_scroll_handle.max_offset().x) > px(0.0),
            "the overflowing strip scrolls horizontally"
        );
        assert!(
            vcx.debug_bounds(PRESETS_SCROLLBAR_SELECTOR).is_some(),
            "the scrollbar overlay stays mounted over the overflowing strip"
        );
        panel.update(cx, |panel, _cx| panel.presets = original);
    }

    /// Acceptance: edits accumulate in the working copy
    /// and commit to the previous entry exactly once when
    /// the selection changes; the new entry's style loads.
    #[gpui_kit::test]
    fn selection_change_commits_working_copy_once_and_loads_next(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        // Distinct committed styles per entry.
        let first = EntryStyle {
            font_size: 22.0,
            ..EntryStyle::default()
        };
        let second = EntryStyle {
            font_size: 33.0,
            ..EntryStyle::default()
        };
        model.update(cx, |model, cx| {
            model.set_entry_style(ids[0], first.clone(), cx)
        });
        model.update(cx, |model, cx| {
            model.set_entry_style(ids[1], second.clone(), cx)
        });
        cx.run_until_parked();
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        // Bind the first entry: working copy loads its style.
        let changed = panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert!(changed);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            first
        );
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.bound_entry()),
            Some(ids[0])
        );

        // Edit the working copy: the model still holds the old style.
        panel.update(cx, |panel, cx| panel.set_font_size(48.0, cx));
        panel.update(cx, |panel, cx| panel.toggle_bold(cx));
        cx.run_until_parked();
        assert_eq!(entry_style(cx, &model, ids[0]), first);
        assert!(panel.update(cx, |panel, _cx| panel.has_uncommitted_edits()));

        // Selection change: exactly one commit event for the
        // first entry, and the working copy loads the second.
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[1]), cx));
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
        let mut expected_first = first.clone();
        expected_first.font_size = 48.0;
        expected_first.bold = true;
        assert_eq!(entry_style(cx, &model, ids[0]), expected_first);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            second
        );
        assert!(!panel.update(cx, |panel, _cx| panel.has_uncommitted_edits()));

        // Re-selecting the bound entry is a silent no-op.
        let again = panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[1]), cx));
        cx.run_until_parked();
        assert!(!again);
        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
    }

    /// Deselecting (None) commits the working copy to the
    /// last bound entry and resets to the default style.
    #[gpui_kit::test]
    fn deselection_commits_and_resets_to_default(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::LineHeight, "2.0", cx)
        });
        panel.update(cx, |panel, cx| panel.on_selection_changed(None, cx));
        cx.run_until_parked();

        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
        assert_eq!(entry_style(cx, &model, ids[0]).line_height, 2.0);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            EntryStyle::default()
        );
        assert_eq!(panel.update(cx, |panel, _cx| panel.bound_entry()), None);
    }

    /// A selection change with no edits emits nothing.
    #[gpui_kit::test]
    fn selection_change_without_edits_emits_nothing(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[1]), cx));
        cx.run_until_parked();
        assert!(style_updates(cx, &recorder).is_empty());
    }

    /// With no bound entry the controls are inert.
    #[gpui_kit::test]
    fn edits_without_selection_are_inert(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.set_font_size(99.0, cx));
        panel.update(cx, |panel, cx| panel.toggle_bold(cx));
        assert!(!panel.update(cx, |panel, cx| panel.commit(cx)));
        cx.run_until_parked();
        assert!(style_updates(cx, &recorder).is_empty());
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            EntryStyle::default()
        );
        // Binding loads the entry style, discarding the inert edits.
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[1]), cx));
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            EntryStyle::default()
        );
    }

    /// Acceptance (VW-12): a finished canvas gradient drag
    /// applies only to the bound entry's gradient-enabled
    /// field, normalizes the angle, and commits the whole
    /// working copy once (legacy handle_gradient_angle), so
    /// the picker's live edits and the angle land together.
    #[gpui_kit::test]
    fn gradient_angle_drag_commits_the_working_copy(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        panel.update(cx, |panel, cx| panel.set_fill_gradient(true, cx));
        cx.run_until_parked();

        // Another entry and a solid field are rejected without
        // a model event (legacy ignored both).
        assert!(!panel.update(cx, |panel, cx| {
            panel.apply_gradient_angle(ids[1], ColorKind::Fill, 90.0, cx)
        }));
        assert!(!panel.update(cx, |panel, cx| {
            panel.apply_gradient_angle(ids[0], ColorKind::Stroke, 90.0, cx)
        }));
        cx.run_until_parked();
        assert!(style_updates(cx, &recorder).is_empty());

        // Fill gradient: the normalized angle lands in the
        // working copy and the model in one commit.
        assert!(panel.update(cx, |panel, cx| {
            panel.apply_gradient_angle(ids[0], ColorKind::Fill, 450.0, cx)
        }));
        cx.run_until_parked();
        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
        let style = entry_style(cx, &model, ids[0]);
        assert!(
            style.text_gradient,
            "the drag keeps the picker's gradient mode"
        );
        assert!((style.gradient_angle - 90.0).abs() < f32::EPSILON);
        assert!(!panel.update(cx, |panel, _cx| panel.has_uncommitted_edits()));

        // Within the legacy 0.05-degree tolerance: silent.
        assert!(!panel.update(cx, |panel, cx| {
            panel.apply_gradient_angle(ids[0], ColorKind::Fill, 90.02, cx)
        }));
        cx.run_until_parked();
        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
    }

    /// Number parsing clamps to the legacy ranges; invalid
    /// in-progress text is ignored.
    #[gpui_kit::test]
    fn number_inputs_clamp_and_ignore_invalid_text(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));

        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::FontSize, "9999", cx)
        });
        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::LineHeight, "0.1", cx)
        });
        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::ShadowAngle, "450", cx)
        });
        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::FontSize, "-", cx)
        });
        panel.update(cx, |panel, cx| {
            panel.on_number_input(NumberField::FontSize, "", cx)
        });
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.font_size, 500.0);
        assert_eq!(working.line_height, 0.5);
        assert_eq!(working.shadow_angle, 90.0);
    }

    /// Hex inputs parse through the model helpers: valid
    /// forms (and "None") land, invalid text is ignored.
    #[gpui_kit::test]
    fn hex_inputs_parse_valid_and_ignore_invalid(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));

        let ok = panel.update(cx, |panel, cx| {
            panel.apply_hex_input(HexField::TextColor, "#FF8000", cx)
        });
        let bad = panel.update(cx, |panel, cx| {
            panel.apply_hex_input(HexField::TextColor, "#ZZZ", cx)
        });
        let none = panel.update(cx, |panel, cx| {
            panel.apply_hex_input(HexField::BgColor, "None", cx)
        });
        assert!(ok && none && !bad);
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert_eq!(working.text_color, [255, 128, 0, 255]);
        assert_eq!(working.bg_color, [0, 0, 0, 0]);
    }

    /// Presets: apply loads + commits immediately; add
    /// fills the first empty slot; remove empties a slot.
    #[gpui_kit::test]
    fn presets_apply_add_replace_remove(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let recorder = recorder_on(cx, &model);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        cx.run_until_parked();

        // The settings store seeds five built-in presets.
        let seeded = panel.update(cx, |panel, _cx| panel.presets.len());
        assert!(seeded >= 5, "expected built-in presets, got {seeded}");
        let preset1 = panel
            .update(cx, |panel, _cx| panel.presets.get(1))
            .expect("built-in preset 1");
        panel.update(cx, |panel, cx| panel.apply_preset(1, cx));
        cx.run_until_parked();
        assert_eq!(style_updates(cx, &recorder), vec![ids[0]]);
        assert_eq!(entry_style(cx, &model, ids[0]), preset1);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            preset1
        );

        // Add captures the working style into the first empty slot.
        let first_empty = panel
            .update(cx, |panel, _cx| {
                panel
                    .presets
                    .as_slice()
                    .iter()
                    .position(|slot| slot.is_none())
            })
            .expect("an empty slot exists after seeding");
        panel.update(cx, |panel, cx| panel.add_preset_from_working(cx));
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.presets.get(first_empty)),
            Some(preset1.clone())
        );

        // Replace overwrites a slot with the working style; remove empties it.
        panel.update(cx, |panel, cx| panel.set_font_size(61.0, cx));
        panel.update(cx, |panel, cx| panel.replace_preset(first_empty, cx));
        assert_eq!(
            panel.update(cx, |panel, _cx| panel
                .presets
                .get(first_empty)
                .map(|s| s.font_size)),
            Some(61.0)
        );
        panel.update(cx, |panel, cx| panel.remove_preset(first_empty, cx));
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.presets.get(first_empty)),
            None
        );
    }

    /// Acceptance (SP-10): a preset slot opens iced's right-click
    /// context menu as a kit overlay - the strip does not move, an
    /// empty slot stays inert to a left click, and an outside click
    /// dismisses the menu (the old inline action row never did).
    #[gpui_kit::test]
    fn preset_slot_menu_opens_as_an_overlay_and_dismisses_on_outside_click(
        cx: &mut TestAppContext,
    ) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        draw(&mut vcx);

        let right_click = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
            // The context-menu trigger opens when its hitbox is hovered,
            // so move the pointer there and paint the hit test first.
            vcx.simulate_mouse_move(at, None::<MouseButton>, Modifiers::default());
            draw(vcx);
            vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            vcx.run_until_parked();
            // The kit builds the menu in a deferred callback and paints
            // it on the following frame.
            draw(vcx);
            draw(vcx);
        };

        // The sections push the preset strip to the bottom of the panel
        // body; scroll it into the viewport so the tiles take the pointer.
        let panel_bounds = vcx
            .debug_bounds(STYLING_PANEL_SELECTOR)
            .expect("the panel is drawn");
        let wheel_at = point(panel_bounds.center().x, panel_bounds.bottom() - px(12.0));
        let mut tile = vcx
            .debug_bounds("styling-preset-0")
            .expect("preset tile is drawn");
        for _ in 0..3 {
            vcx.simulate_event(ScrollEvent {
                position: wheel_at,
                delta: ScrollDelta::Lines(point(0.0, -200.0)),
                ..Default::default()
            });
            draw(&mut vcx);
            tile = vcx
                .debug_bounds("styling-preset-0")
                .expect("preset tile is drawn");
            if panel_bounds.contains(&tile.center()) {
                break;
            }
        }
        assert!(
            panel_bounds.contains(&tile.center()),
            "the preset tile is scrolled into the panel: {tile:?} in {panel_bounds:?}"
        );
        let strip = vcx
            .debug_bounds("styling-presets-scroll")
            .expect("preset strip is drawn");
        right_click(&mut vcx, tile.center());
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.preset_menu_index),
            Some(0),
            "right click opens the slot's context menu"
        );
        assert_eq!(
            vcx.debug_bounds("styling-presets-scroll"),
            Some(strip),
            "the menu is an overlay: it does not move the preset strip"
        );
        assert_eq!(
            vcx.debug_bounds("styling-preset-0"),
            Some(tile),
            "nor the tile that owns it"
        );

        // An outside click dismisses the overlay (the old inline row
        // stayed up until Close). The panel's 6px dock margin is inert.
        let outside = panel_bounds.origin + point(px(2.0), px(2.0));
        vcx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
        draw(&mut vcx);
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.preset_menu_index),
            None,
            "an outside click dismisses the menu"
        );

        // Empty slots stay inert to a left click (legacy empty_square
        // had no press action) but still open the menu on right click.
        let saved = panel
            .update(cx, |panel, _cx| panel.presets.get(0))
            .expect("the seeded first slot is filled");
        panel.update(cx, |panel, cx| panel.remove_preset(0, cx));
        draw(&mut vcx);
        let empty_tile = vcx
            .debug_bounds("styling-preset-0")
            .expect("the emptied tile is drawn");
        let working = panel.update(cx, |panel, _cx| panel.working_style().clone());
        vcx.simulate_click(empty_tile.center(), Modifiers::default());
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.working_style().clone()),
            working,
            "a left click on an empty slot applies nothing"
        );
        right_click(&mut vcx, empty_tile.center());
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.preset_menu_index),
            Some(0),
            "the empty slot still offers its context menu"
        );

        // Restore the seeded first slot: the settings store is shared
        // with the other panel tests.
        panel.update(cx, |panel, _cx| {
            panel.presets.replace(0, saved);
            panel.persist_presets();
        });
    }

    /// Acceptance (#263): the Inpaint Background action half
    /// only reports a start intent with a bound entry, and the
    /// pushed busy state gates it until the run finishes.
    #[gpui_kit::test]
    fn inpaint_background_press_requires_selection_and_idle(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        let recorder = cx.new(|cx| StylingEventRecorder::new(&panel, cx));

        // No selection: the press is inert (legacy split control
        // fell back to a disabled button).
        assert!(!panel.update(cx, |panel, cx| panel.request_inpaint_background(cx)));
        assert!(styling_events(cx, &recorder).is_empty());

        // A bound entry with no busy run reports the intent once.
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        assert!(panel.update(cx, |panel, cx| panel.request_inpaint_background(cx)));
        assert_eq!(
            styling_events(cx, &recorder),
            vec![super::StylingPanelEvent::InpaintBackgroundRequested]
        );

        // Busy: the whole control is disabled until the run ends.
        panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(InpaintBackend::Harmonic, true, None);
        });
        assert!(!panel.update(cx, |panel, _cx| panel.can_inpaint_background()));
        assert!(!panel.update(cx, |panel, cx| panel.request_inpaint_background(cx)));
        assert_eq!(styling_events(cx, &recorder).len(), 1);

        // Idle again: the press resumes.
        panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(InpaintBackend::Harmonic, false, None);
        });
        assert!(panel.update(cx, |panel, cx| panel.request_inpaint_background(cx)));
        assert_eq!(styling_events(cx, &recorder).len(), 2);
    }

    /// Acceptance (#292): Auto Detect only reports a start
    /// intent with a bound entry, and the pushed bulk-busy
    /// state gates it until the run finishes.
    #[gpui_kit::test]
    fn auto_detect_press_requires_selection_and_idle(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);
        let recorder = cx.new(|cx| StylingEventRecorder::new(&panel, cx));

        // No selection: the press is inert like the legacy
        // disabled header action.
        assert!(!panel.update(cx, |panel, cx| panel.request_auto_detect(cx)));
        assert!(styling_events(cx, &recorder).is_empty());

        // A bound entry with no busy run reports the intent once.
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        assert!(panel.update(cx, |panel, cx| panel.request_auto_detect(cx)));
        assert_eq!(
            styling_events(cx, &recorder),
            vec![super::StylingPanelEvent::AutoDetectRequested]
        );

        // A bulk run gates the action (legacy is_bulk_busy).
        panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(InpaintBackend::Harmonic, true, None);
        });
        assert!(!panel.update(cx, |panel, _cx| panel.can_auto_detect()));
        assert!(!panel.update(cx, |panel, cx| panel.request_auto_detect(cx)));
        assert_eq!(styling_events(cx, &recorder).len(), 1);

        // Idle again: the press resumes.
        panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(InpaintBackend::Harmonic, false, None);
        });
        assert!(panel.update(cx, |panel, cx| panel.request_auto_detect(cx)));
        assert_eq!(styling_events(cx, &recorder).len(), 2);
    }

    /// Acceptance (#263): the backend menu is select-only and
    /// persists the chosen default through the shell settings
    /// entity; the face names the selected backend and the
    /// selection survives later renders.
    #[gpui_kit::test]
    fn inpaint_backend_menu_persists_selection(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        // Seed a known backend in the entity so the menu write
        // is observable regardless of the user's store value.
        let mut seeded = original.clone();
        seeded.inpaint_backend = InpaintBackend::Harmonic;
        let (model, _image, _ids) = model_with_two_entries(cx);
        let settings = cx.new(|_| SettingsState::new(seeded));
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        panel.update(cx, |panel, _cx| {
            panel.set_inpaint_state(InpaintBackend::Harmonic, false, Some(settings.clone()));
        });
        draw(&mut vcx);
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.inpaint_backend()),
            InpaintBackend::Harmonic
        );

        // Menu selection updates the face and the settings entity.
        panel.update(cx, |panel, cx| {
            panel.select_inpaint_backend(InpaintBackend::Lama, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.inpaint_backend()),
            InpaintBackend::Lama
        );
        assert_eq!(
            panel.read_with(cx, |panel, _cx| {
                super::sections::inpaint_face_label(panel.inpaint_backend())
            }),
            "Inpaint Background (LaMa)"
        );
        assert_eq!(
            settings.read_with(cx, |state, _cx| state.settings().inpaint_backend),
            InpaintBackend::Lama
        );
        assert_eq!(
            easyscanlate_settings::get(|s| s.inpaint_backend),
            InpaintBackend::Lama,
            "the menu selection reached the persisted store"
        );

        // Persists across a later render (the menu selection is
        // retained, not rebuilt from a stale snapshot).
        draw(&mut vcx);
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.inpaint_backend()),
            InpaintBackend::Lama
        );

        let _ = easyscanlate_settings::modify(|s| *s = original);
    }

    /// The split control's face spells every backend the way
    /// the legacy PanelBackend display did.
    #[test]
    fn inpaint_face_labels_match_legacy_backends() {
        use super::sections::inpaint_face_label;
        assert_eq!(
            inpaint_face_label(InpaintBackend::Harmonic),
            "Inpaint Background (Harmonic)"
        );
        assert_eq!(
            inpaint_face_label(InpaintBackend::Telea),
            "Inpaint Background (Telea)"
        );
        assert_eq!(
            inpaint_face_label(InpaintBackend::Lama),
            "Inpaint Background (LaMa)"
        );
        assert_eq!(
            inpaint_face_label(InpaintBackend::Aot),
            "Inpaint Background (AOT-GAN)"
        );
        assert_eq!(
            inpaint_face_label(InpaintBackend::ShiftMap),
            "Inpaint Background (ShiftMap)"
        );
    }

    #[test]
    fn fmt_num_and_normalize_angle_match_legacy_display() {
        assert_eq!(fmt_num(14.0), "14");
        assert_eq!(fmt_num(1.2), "1.2");
        assert_eq!(fmt_num(0.5), "0.5");
        assert_eq!(fmt_num(2.25), "2.25");
        assert_eq!(fmt_num(360.0), "360");
        assert_eq!(normalize_angle(450.0), 90.0);
        assert_eq!(normalize_angle(-90.0), 270.0);
        assert_eq!(normalize_angle(360.0), 0.0);
    }

    /// SP-09: the disabled segment explains the missing face with the
    /// legacy wording, including the stored auto-detected value.
    #[test]
    fn face_tooltips_match_the_legacy_wording() {
        assert_eq!(
            face_tooltip("Bold", "augie", false),
            "Bold not available in augie"
        );
        assert_eq!(
            face_tooltip("Italic", "augie", true),
            "Italic not available in augie — showing detected value"
        );
    }

    /// SP-09 interaction: bundled faces gate the Bold/Italic segments.
    /// Anime Ace has both faces but no BoldItalic, so it acts as an
    /// exclusive switcher; augie ships only a regular face, so its
    /// stored flags stay selected while the disabled segments ignore
    /// clicks (legacy `handle_bold`/`handle_italic`).
    #[gpui_kit::test]
    fn bold_italic_segments_gate_on_the_family_faces(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        draw(&mut vcx);

        let click = |vcx: &mut VisualTestContext, selector: &'static str| {
            let bounds = vcx.debug_bounds(selector).expect("segment is drawn");
            vcx.simulate_click(bounds.center(), Modifiers::default());
        };

        // Default family: Anime Ace has Bold and Italic but no
        // BoldItalic face, so enabling one clears the other.
        click(&mut vcx, STYLING_ITALIC_SLOT_SELECTOR);
        draw(&mut vcx);
        let style = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert!(style.italic && !style.bold, "italic enables alone");
        click(&mut vcx, STYLING_BOLD_SLOT_SELECTOR);
        draw(&mut vcx);
        let style = panel.update(cx, |panel, _cx| panel.working_style().clone());
        assert!(
            style.bold && !style.italic,
            "the exclusive switcher clears italic when bold turns on"
        );

        // augie has one regular face: the stored Bold stays
        // selected after the family switch, and both segments are
        // disabled (a click cannot enable the missing face).
        panel.update(cx, |panel, cx| {
            panel.set_font_family("augie".to_string(), cx)
        });
        draw(&mut vcx);
        assert!(
            panel.update(cx, |panel, _cx| panel.working_style().bold),
            "the auto-detected flag survives a switch to a family without Bold"
        );
        panel.update(cx, |panel, cx| panel.toggle_bold(cx));
        assert!(!panel.update(cx, |panel, _cx| panel.working_style().bold));
        click(&mut vcx, STYLING_BOLD_SLOT_SELECTOR);
        draw(&mut vcx);
        assert!(
            !panel.update(cx, |panel, _cx| panel.working_style().bold),
            "the disabled Bold segment refuses to enable the missing face"
        );
        click(&mut vcx, STYLING_ITALIC_SLOT_SELECTOR);
        draw(&mut vcx);
        assert!(
            !panel.update(cx, |panel, _cx| panel.working_style().italic),
            "the disabled Italic segment refuses to enable the missing face"
        );
    }

    /// SP-09 visual: each open picker row shapes its family name in
    /// that family's own face (the closed field keeps the UI font).
    /// The kit's searchable row hook makes this measurable: a preview
    /// row is as wide as the family-shaped title, which the bundled
    /// comic faces do not share with the UI font.
    #[gpui_kit::test]
    fn font_picker_rows_preview_each_family_in_its_own_face(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_two_entries(cx);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);
        panel.update(cx, |panel, cx| panel.on_selection_changed(Some(ids[0]), cx));
        draw(&mut vcx);

        // Shrink the picker to two families so both preview rows fit
        // in the popup viewport; the real featured list virtualizes the
        // rows below the selected family in a small test window.
        let items = build_font_items(&["Anime Ace".to_string(), "augie".to_string()], None);
        vcx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.controls.font_combobox.update(cx, |state, cx| {
                    state.set_items(items, window, cx);
                });
            });
        });
        draw(&mut vcx);

        let trigger = vcx
            .debug_bounds(STYLING_FONT_PICKER_SELECTOR)
            .expect("the font picker is drawn");
        vcx.simulate_click(trigger.center(), Modifiers::default());
        draw(&mut vcx);
        draw(&mut vcx);

        let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
        // The kit's searchable rows use text_sm for the medium size.
        let row_size = rem * 0.875;
        for (family, selector) in [
            ("Anime Ace", "styling-font-row-Anime Ace"),
            ("augie", "styling-font-row-augie"),
        ] {
            let row = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{family} preview row is drawn"));
            let expected = vcx.update(|window, _cx| {
                let run = TextRun {
                    len: family.len(),
                    font: font(family),
                    color: hsla(0.0, 0.0, 0.0, 1.0),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                f32::from(
                    window
                        .text_system()
                        .shape_line(family.into(), px(row_size), &[run], None)
                        .width(),
                )
            });
            let actual = f32::from(row.size.width);
            assert!(
                (actual - expected).abs() <= 1.5,
                "{family} row width {actual}px matches its own face ({expected}px)"
            );
        }
    }
}
