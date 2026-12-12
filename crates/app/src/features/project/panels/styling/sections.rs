//! RenderOnce sections of the Styling panel (issue #127,
//! plan section 8.1): format/align toggles, typography
//! (auto-size, fixed size, caps, line height, letter
//! spacing), and the Fill / Stroke / Background / Shadow
//! color sections.
//!
//! Each section is a value-like `RenderOnce`: the panel
//! entity owns the working style copy, every retained
//! control state (`StyleControls`), and every subscription;
//! a section only renders the current snapshot and reports
//! clicks back to the panel entity (the results-row
//! handler precedent). Number and hex controls render
//! their retained `InputState`s directly, so typing,
//! stepping and focus survive every frame.
//!
//! Color rows are `StyleColorField`s (issue #128): a
//! swatch + value button opening the project-owned
//! custom picker popover (solid/gradient, hex, library,
//! recents, eyedropper; see `color_field.rs`). The
//! popover edits the same retained hex/angle states and
//! panel setters the interim hex rows used, so panel
//! state and commit logic are unchanged. Color values
//! round-trip through the pure model helpers
//! (`parse_hex_rgba` / `format_hex_rgba`); no picker
//! types live in the model.
//!
//! Legacy parity (`ui/src/panel/styling.rs`): bold/italic
//! toggles, four-way alignment (Left/Center/Right/
//! Circular), auto-size checkbox with the fixed-size input
//! inert while it is on, mutually exclusive AllCaps /
//! TitleCase toggles, and range/stepped number inputs
//! (ranges live on the retained states; clamping is
//! repeated in the panel setters). Deliberate deviations:
//! bold/italic are not gated on per-family face support
//! (GPUI shaping has no loaded-face inventory here; the
//! flags are stored and applied). The legacy "Inpaint
//! Background" split button is rendered here (issue #263)
//! over the #250 engine wiring: its action half starts the
//! bound entry's background stitch, and its caret menu
//! persists the default backend without starting a run.

use easyscanlate_model::{CapsMode, EntryStyle, TextAlign};
use easyscanlate_settings::InpaintBackend;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputState, NumberInput};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;

use super::StyleControls;
use super::StylingPanel;
use super::color_field::{ColorValue, StyleColorField, value_for_kind};

/// Muted section caption ("Fill", "Stroke", ...).
fn section_title(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(super::super::PANEL_LABEL_SIZE))
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

/// A captioned numeric input: the retained `InputState`
/// rendered as a small `NumberInput` (steppers, range
/// restriction, and in-progress text come from the
/// component; the panel holds only the f32 value).
#[derive(IntoElement)]
pub(crate) struct NumberField {
    label: SharedString,
    state: Entity<InputState>,
    enabled: bool,
    icon: Option<IconName>,
}

impl NumberField {
    pub(crate) fn new(
        label: impl Into<SharedString>,
        state: Entity<InputState>,
        enabled: bool,
    ) -> Self {
        Self {
            label: label.into(),
            state,
            enabled,
            icon: None,
        }
    }

    /// Muted leading glyph, matching the Iced number pills.
    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl RenderOnce for NumberField {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut input = NumberInput::new(&self.state)
            .small()
            .disabled(!self.enabled)
            .accessibility_label(self.label.clone());
        if let Some(icon) = self.icon {
            input = input.prefix(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(icon),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(self.label.clone()),
            )
            .child(input)
    }
}

/// A toggle button reporting to the panel entity. Options
/// are `Button`s with selected/disabled state (the shell
/// Home-entry pattern); the panel method runs inside the
/// entity update, so the click reads fresh state.
fn toggle_button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    enabled: bool,
    panel: Entity<StylingPanel>,
    on_toggle: impl Fn(&mut StylingPanel, &mut Context<StylingPanel>) + 'static,
) -> Button {
    Button::new(id)
        .small()
        .label(label)
        .selected(selected)
        .disabled(!enabled)
        .on_click(move |_event, _window, cx| {
            panel.update(cx, |this, cx| on_toggle(this, cx));
        })
}

/// Bold/italic toggles beside the four-way alignment
/// segments (legacy `format_align_row`).
#[derive(IntoElement)]
pub(crate) struct FormatAlignRow {
    style: EntryStyle,
    enabled: bool,
    panel: Entity<StylingPanel>,
}

impl FormatAlignRow {
    pub(crate) fn new(style: EntryStyle, enabled: bool, panel: Entity<StylingPanel>) -> Self {
        Self {
            style,
            enabled,
            panel,
        }
    }
}

impl RenderOnce for FormatAlignRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // Iced format row: a wide B|I pill, then a separate four-cell
        // icon group (left/center/right/circular). Text labels made the
        // old GPUI row overflow ("Cen…", "Circ…"); icons keep each
        // cell compact and legible.
        let icon_button = |id: &'static str,
                           icon: IconName,
                           tooltip: &'static str,
                           active: bool,
                           panel: Entity<StylingPanel>,
                           set: fn(&mut StylingPanel, &mut Context<StylingPanel>)| {
            div().flex_1().min_w_0().child(
                Button::new(id)
                    .small()
                    .icon(icon)
                    .tooltip(tooltip)
                    .accessibility_label(tooltip)
                    .selected(active)
                    .disabled(!self.enabled)
                    .text_color(if active {
                        _cx.theme().primary
                    } else {
                        _cx.theme().foreground
                    })
                    .on_click(move |_event, _window, cx| {
                        panel.update(cx, |this, cx| set(this, cx));
                    })
                    .w_full(),
            )
        };
        let text_button = |id: &'static str,
                           label: &'static str,
                           tooltip: &'static str,
                           active: bool,
                           panel: Entity<StylingPanel>,
                           set: fn(&mut StylingPanel, &mut Context<StylingPanel>)| {
            div().flex_1().min_w_0().child(
                Button::new(id)
                    .small()
                    .label(label)
                    .tooltip(tooltip)
                    .accessibility_label(tooltip)
                    .selected(active)
                    .disabled(!self.enabled)
                    .text_color(if active {
                        _cx.theme().primary
                    } else {
                        _cx.theme().foreground
                    })
                    .on_click(move |_event, _window, cx| {
                        panel.update(cx, |this, cx| set(this, cx));
                    })
                    .w_full(),
            )
        };
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w_0()
                    .child(text_button(
                        "styling-bold",
                        "B",
                        "Bold",
                        self.style.bold,
                        self.panel.clone(),
                        |this, cx| this.toggle_bold(cx),
                    ))
                    .child(text_button(
                        "styling-italic",
                        "I",
                        "Italic",
                        self.style.italic,
                        self.panel.clone(),
                        |this, cx| this.toggle_italic(cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w_0()
                    .child(icon_button(
                        "styling-align-left",
                        IconName::TextAlignStart,
                        "Left",
                        self.style.text_align == TextAlign::Left,
                        self.panel.clone(),
                        |this, cx| this.set_text_align(TextAlign::Left, cx),
                    ))
                    .child(icon_button(
                        "styling-align-center",
                        IconName::TextAlignCenter,
                        "Center",
                        self.style.text_align == TextAlign::Center,
                        self.panel.clone(),
                        |this, cx| this.set_text_align(TextAlign::Center, cx),
                    ))
                    .child(icon_button(
                        "styling-align-right",
                        IconName::TextAlignEnd,
                        "Right",
                        self.style.text_align == TextAlign::Right,
                        self.panel.clone(),
                        |this, cx| this.set_text_align(TextAlign::Right, cx),
                    ))
                    .child(icon_button(
                        "styling-align-circular",
                        IconName::Circle,
                        "Circular",
                        self.style.text_align == TextAlign::Circular,
                        self.panel.clone(),
                        |this, cx| this.set_text_align(TextAlign::Circular, cx),
                    )),
            )
    }
}

/// Typography controls (legacy `typography_section`):
/// auto-size checkbox, fixed size (inert while auto-size
/// fits the box), AllCaps/TitleCase toggles, line height,
/// and letter spacing.
#[derive(IntoElement)]
pub(crate) struct TypographySection {
    style: EntryStyle,
    controls: StyleControls,
    enabled: bool,
    panel: Entity<StylingPanel>,
}

impl TypographySection {
    pub(crate) fn new(
        style: EntryStyle,
        controls: StyleControls,
        enabled: bool,
        panel: Entity<StylingPanel>,
    ) -> Self {
        Self {
            style,
            controls,
            enabled,
            panel,
        }
    }
}

impl RenderOnce for TypographySection {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let panel = self.panel.clone();
        let size_enabled = self.enabled && !self.style.auto_size;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Checkbox::new("styling-auto-size")
                                .label("Auto size")
                                .checked(self.style.auto_size)
                                .disabled(!self.enabled)
                                .on_change(move |checked, _window, cx| {
                                    panel.update(cx, |this, cx| {
                                        this.set_auto_size(*checked, cx);
                                    });
                                }),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Size",
                                self.controls.font_size.clone(),
                                size_enabled,
                            )
                            .icon(IconName::Type),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(_cx.theme().muted_foreground)
                                        .child("Case"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap_1()
                                        .child(
                                            toggle_button(
                                                "styling-caps-all",
                                                "AA",
                                                self.style.caps == CapsMode::AllCaps,
                                                self.enabled,
                                                self.panel.clone(),
                                                |this, cx| this.toggle_caps(CapsMode::AllCaps, cx),
                                            )
                                            .flex_1(),
                                        )
                                        .child(
                                            toggle_button(
                                                "styling-caps-title",
                                                "Aa",
                                                self.style.caps == CapsMode::TitleCase,
                                                self.enabled,
                                                self.panel.clone(),
                                                |this, cx| {
                                                    this.toggle_caps(CapsMode::TitleCase, cx)
                                                },
                                            )
                                            .flex_1(),
                                        ),
                                ),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Line height",
                                self.controls.line_height.clone(),
                                self.enabled,
                            )
                            .icon(IconName::TextAlignCenter),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Letter spacing",
                                self.controls.letter_spacing.clone(),
                                self.enabled,
                            )
                            .icon(IconName::Minus),
                        ),
                    ),
            )
    }
}

/// Which color section a `ColorSection` renders. The
/// three gradient-capable fields share one body; only the
/// working-copy slots (and the panel setters) differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorKind {
    Fill,
    Stroke,
    Background,
    Shadow,
}

impl ColorKind {
    fn title(self) -> &'static str {
        match self {
            ColorKind::Fill => "Fill",
            ColorKind::Stroke => "Stroke",
            ColorKind::Background => "Background",
            ColorKind::Shadow => "Shadow",
        }
    }

    fn gradient_enabled(self, style: &EntryStyle) -> bool {
        match self {
            ColorKind::Fill => style.text_gradient,
            ColorKind::Stroke => style.stroke_gradient,
            ColorKind::Background => style.bg_gradient,
            ColorKind::Shadow => false,
        }
    }

    /// Stable index into the panel's per-kind picker
    /// array and the color-field element ids.
    pub(crate) fn ix(self) -> usize {
        match self {
            ColorKind::Fill => 0,
            ColorKind::Stroke => 1,
            ColorKind::Background => 2,
            ColorKind::Shadow => 3,
        }
    }
}

/// A trailing number input beside the color row
/// (stroke width, background corner radius).
pub(crate) struct TrailingNumber {
    pub(crate) label: SharedString,
    pub(crate) state: Entity<InputState>,
}

/// Fill / Stroke / Background section: a
/// `StyleColorField` (solid, or a two-stop gradient
/// with angle when the toggle is on) beside its
/// gradient checkbox. Enabling the gradient seeds both
/// stops from the solid color (legacy picker
/// tab-change parity, in the panel setter).
#[derive(IntoElement)]
pub(crate) struct ColorSection {
    kind: ColorKind,
    style: EntryStyle,
    controls: StyleControls,
    enabled: bool,
    panel: Entity<StylingPanel>,
    trailing: Option<TrailingNumber>,
}

impl ColorSection {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kind: ColorKind,
        style: EntryStyle,
        controls: StyleControls,
        enabled: bool,
        panel: Entity<StylingPanel>,
        trailing: Option<TrailingNumber>,
    ) -> Self {
        Self {
            kind,
            style,
            controls,
            enabled,
            panel,
            trailing,
        }
    }
}

impl RenderOnce for ColorSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kind = self.kind;
        let panel = self.panel.clone();
        let value = value_for_kind(kind, &self.style);
        let picker = panel.read(cx).color_picker(kind);
        // Iced has no separate Gradient checkbox: the unified
        // swatch/hex/alpha field opens the picker, whose Solid|Gradient
        // tabs switch the representation.
        let color_area = div()
            .flex_1()
            .min_w_0()
            .child(StyleColorField::new(
                kind,
                None,
                value,
                self.enabled,
                picker,
            ));
        let mut body_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap_2()
            .child(color_area);
        if let Some(trailing) = self.trailing {
            // Trailing number appended beside the color
            // (stroke width / background corner radius).
            body_row = body_row.child(
                div().flex_1().min_w_0().child(
                    NumberField::new(trailing.label, trailing.state, self.enabled).icon(match kind {
                        ColorKind::Background => IconName::SquareRoundCorner,
                        _ => IconName::Minus,
                    }),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title(kind.title(), cx))
            .child(body_row)
    }
}

/// Shadow section (legacy `shadow_section`): enabled
/// toggle, solid hex color, and distance / direction /
/// feather numbers. Shadows are solid-only (no gradient
/// state, legacy parity).
#[derive(IntoElement)]
pub(crate) struct ShadowSection {
    style: EntryStyle,
    controls: StyleControls,
    enabled: bool,
    panel: Entity<StylingPanel>,
}

impl ShadowSection {
    pub(crate) fn new(
        style: EntryStyle,
        controls: StyleControls,
        enabled: bool,
        panel: Entity<StylingPanel>,
    ) -> Self {
        Self {
            style,
            controls,
            enabled,
            panel,
        }
    }
}

impl RenderOnce for ShadowSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let panel = self.panel.clone();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Shadow", cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(StyleColorField::new(
                        ColorKind::Shadow,
                        None,
                        ColorValue::Solid(self.style.shadow_color),
                        self.enabled,
                        panel.read(cx).color_picker(ColorKind::Shadow),
                    )))
                    .child(
                        Checkbox::new("styling-shadow-enabled")
                            .label("Enabled")
                            .checked(self.style.shadow_enabled)
                            .disabled(!self.enabled)
                            .on_change(move |checked, _window, cx| {
                                panel.update(cx, |this, cx| {
                                    this.set_shadow_enabled(*checked, cx);
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Distance",
                                self.controls.shadow_distance.clone(),
                                self.enabled,
                            )
                            .icon(IconName::Move),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Direction",
                                self.controls.shadow_angle.clone(),
                                self.enabled,
                            )
                            .icon(IconName::Compass),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            NumberField::new(
                                "Feather",
                                self.controls.shadow_blur.clone(),
                                self.enabled,
                            )
                            .icon(IconName::Feather),
                        ),
                    ),
            )
    }
}

/// Legacy backend menu order (the Iced background section):
/// the five backends in the order that menu listed them.
const INPAINT_BACKEND_MENU: [InpaintBackend; 5] = [
    InpaintBackend::Harmonic,
    InpaintBackend::Telea,
    InpaintBackend::Lama,
    InpaintBackend::Aot,
    InpaintBackend::ShiftMap,
];

/// Short backend name used by the split control's face and
/// its menu rows (legacy PanelBackend display strings).
pub(crate) fn backend_short_name(backend: InpaintBackend) -> &'static str {
    match backend {
        InpaintBackend::Harmonic => "Harmonic",
        InpaintBackend::Telea => "Telea",
        InpaintBackend::Lama => "LaMa",
        InpaintBackend::Aot => "AOT-GAN",
        InpaintBackend::ShiftMap => "ShiftMap",
    }
}

/// Face text of the split control:
/// "Inpaint Background (<backend>)" (legacy PanelBackend).
pub(crate) fn inpaint_face_label(backend: InpaintBackend) -> String {
    format!("Inpaint Background ({})", backend_short_name(backend))
}

/// The "Inpaint Background (<backend>)" split control
/// (issue #263, legacy background section): the action half
/// reports a start intent for the bound entry; the caret half
/// opens a select-only backend menu that persists the default
/// (the next submit snapshot starts that backend). The whole
/// control is disabled with no selection or while a bulk run
/// owns the project (legacy fell back to an inert button;
/// DropdownButton supports a disabled state directly).
#[derive(IntoElement)]
pub(crate) struct InpaintBackgroundControl {
    backend: InpaintBackend,
    enabled: bool,
    busy: bool,
    panel: Entity<StylingPanel>,
}

impl InpaintBackgroundControl {
    pub(crate) fn new(
        backend: InpaintBackend,
        enabled: bool,
        busy: bool,
        panel: Entity<StylingPanel>,
    ) -> Self {
        Self {
            backend,
            enabled,
            busy,
            panel,
        }
    }
}

impl RenderOnce for InpaintBackgroundControl {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let panel = self.panel.clone();
        let menu_panel = self.panel.clone();
        let selected = self.backend;
        div().w_full().child(
            DropdownButton::new("styling-inpaint-background")
                .small()
                .disabled(!self.enabled || self.busy)
                .w_full()
                .button(
                    Button::new("styling-inpaint-background-action")
                        .small()
                        .icon(IconName::Eraser)
                        .label(inpaint_face_label(selected))
                        .tooltip("Inpaint background")
                        .flex_1()
                        .on_click(move |_event, _window, cx| {
                            panel.update(cx, |this, cx| {
                                this.request_inpaint_background(cx);
                            });
                        }),
                )
                .dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu.accessibility_label("Inpaint backend");
                    for backend in INPAINT_BACKEND_MENU {
                        let panel = menu_panel.clone();
                        menu = menu.item(
                            PopupMenuItem::new(backend_short_name(backend))
                                .icon(IconName::Eraser)
                                .checked(backend == selected)
                                .on_click(move |_event, _window, cx| {
                                    panel.update(cx, |this, cx| {
                                        this.select_inpaint_backend(backend, cx);
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
    }
}
