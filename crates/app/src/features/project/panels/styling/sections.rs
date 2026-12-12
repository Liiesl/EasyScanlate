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
//! Color rows are the interim hex seam for issue #128:
//! solid hex text (plus, when the gradient toggle is on,
//! start/end hex and an angle number) edits the same
//! working-copy fields the custom `StyleColorField`
//! will own. Swapping the row body for the #128 picker
//! touches only `HexField`/`ColorSection` rendering, not
//! panel state or commit logic. Color values round-trip
//! through the pure model helpers (`parse_hex_rgba` /
//! `format_hex_rgba`); no picker types live in the model.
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
//! flags are stored and applied), and the legacy
//! "Inpaint Background" split button is not rendered
//! (inpaint runs are the Actions issues' scope, #124).

use easyscanlate_model::{CapsMode, EntryStyle, TextAlign};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, NumberInput};
use gpui_kit::*;

use super::StyleControls;
use super::StylingPanel;
use super::presets::rgba_to_hsla;

/// Muted section caption ("Fill", "Stroke", ...).
fn section_title(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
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
        }
    }
}

impl RenderOnce for NumberField {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.label.clone()),
            )
            .child(
                NumberInput::new(&self.state)
                    .small()
                    .disabled(!self.enabled)
                    .accessibility_label(self.label.clone()),
            )
    }
}

/// One hex color row: a swatch of the current value beside
/// its retained text input. The interim color field for
/// #128 (see module docs): typing a valid hex (or "None"
/// for transparent) live-updates the working copy through
/// the panel's subscription.
#[derive(IntoElement)]
pub(crate) struct HexField {
    label: Option<SharedString>,
    state: Entity<InputState>,
    color: [u8; 4],
    enabled: bool,
}

impl HexField {
    pub(crate) fn new(
        label: Option<SharedString>,
        state: Entity<InputState>,
        color: [u8; 4],
        enabled: bool,
    ) -> Self {
        Self {
            label,
            state,
            color,
            enabled,
        }
    }
}

impl RenderOnce for HexField {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex_none()
                    .rounded(px(4.0))
                    .bg(rgba_to_hsla(self.color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.state).small().disabled(!self.enabled)),
            );
        if let Some(label) = self.label {
            row = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(row);
        }
        row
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
        let align_button = |id: &'static str,
                             label: &'static str,
                             align: TextAlign,
                             active: bool,
                             panel: Entity<StylingPanel>| {
            div().flex_1().min_w_0().child(
                toggle_button(id, label, active, self.enabled, panel, move |this, cx| {
                    this.set_text_align(align, cx);
                })
                .w_full(),
            )
        };
        div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    toggle_button(
                        "styling-bold",
                        "Bold",
                        self.style.bold,
                        self.enabled,
                        self.panel.clone(),
                        |this, cx| this.toggle_bold(cx),
                    )
                    .w_full(),
                ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    toggle_button(
                        "styling-italic",
                        "Italic",
                        self.style.italic,
                        self.enabled,
                        self.panel.clone(),
                        |this, cx| this.toggle_italic(cx),
                    )
                    .w_full(),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .flex_1()
                    .child(align_button(
                        "styling-align-left",
                        "Left",
                        TextAlign::Left,
                        self.style.text_align == TextAlign::Left,
                        self.panel.clone(),
                    ))
                    .child(align_button(
                        "styling-align-center",
                        "Center",
                        TextAlign::Center,
                        self.style.text_align == TextAlign::Center,
                        self.panel.clone(),
                    ))
                    .child(align_button(
                        "styling-align-right",
                        "Right",
                        TextAlign::Right,
                        self.style.text_align == TextAlign::Right,
                        self.panel.clone(),
                    ))
                    .child(align_button(
                        "styling-align-circular",
                        "Circular",
                        TextAlign::Circular,
                        self.style.text_align == TextAlign::Circular,
                        self.panel.clone(),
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
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Size",
                            self.controls.font_size.clone(),
                            size_enabled,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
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
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Line height",
                            self.controls.line_height.clone(),
                            self.enabled,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Letter spacing",
                            self.controls.letter_spacing.clone(),
                            self.enabled,
                        )),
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
}

impl ColorKind {
    fn title(self) -> &'static str {
        match self {
            ColorKind::Fill => "Fill",
            ColorKind::Stroke => "Stroke",
            ColorKind::Background => "Background",
        }
    }

    fn gradient_enabled(self, style: &EntryStyle) -> bool {
        match self {
            ColorKind::Fill => style.text_gradient,
            ColorKind::Stroke => style.stroke_gradient,
            ColorKind::Background => style.bg_gradient,
        }
    }

    fn colors(self, style: &EntryStyle) -> ([u8; 4], [u8; 4], [u8; 4]) {
        match self {
            ColorKind::Fill => (style.text_color, style.gradient_a, style.gradient_b),
            ColorKind::Stroke => {
                (style.stroke_color, style.stroke_gradient_a, style.stroke_gradient_b)
            }
            ColorKind::Background => {
                (style.bg_color, style.bg_gradient_a, style.bg_gradient_b)
            }
        }
    }

}

/// A trailing number input beside the color row
/// (stroke width, background corner radius).
pub(crate) struct TrailingNumber {
    pub(crate) label: SharedString,
    pub(crate) state: Entity<InputState>,
}

/// Fill / Stroke / Background section: solid hex, or a
/// gradient (start/end hex + angle) behind its toggle.
/// Enabling the gradient seeds both stops from the solid
/// color (legacy picker tab-change parity).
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

    fn hex_states(&self) -> (Entity<InputState>, Entity<InputState>, Entity<InputState>) {
        match self.kind {
            ColorKind::Fill => (
                self.controls.text_color.clone(),
                self.controls.gradient_a.clone(),
                self.controls.gradient_b.clone(),
            ),
            ColorKind::Stroke => (
                self.controls.stroke_color.clone(),
                self.controls.stroke_gradient_a.clone(),
                self.controls.stroke_gradient_b.clone(),
            ),
            ColorKind::Background => (
                self.controls.bg_color.clone(),
                self.controls.bg_gradient_a.clone(),
                self.controls.bg_gradient_b.clone(),
            ),
        }
    }

    fn angle_state(&self) -> Entity<InputState> {
        match self.kind {
            ColorKind::Fill => self.controls.gradient_angle.clone(),
            ColorKind::Stroke => self.controls.stroke_gradient_angle.clone(),
            ColorKind::Background => self.controls.bg_gradient_angle.clone(),
        }
    }
}

impl RenderOnce for ColorSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (solid, grad_a, grad_b) = self.kind.colors(&self.style);
        let gradient = self.kind.gradient_enabled(&self.style);
        let (solid_state, a_state, b_state) = self.hex_states();
        let kind = self.kind;
        let panel = self.panel.clone();
        let mut color_area = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new(match kind {
                            ColorKind::Fill => "styling-fill-gradient",
                            ColorKind::Stroke => "styling-stroke-gradient",
                            ColorKind::Background => "styling-bg-gradient",
                        })
                        .label("Gradient")
                        .checked(gradient)
                        .disabled(!self.enabled)
                        .on_change(move |checked, _window, cx| {
                            panel.update(cx, |this, cx| match kind {
                                ColorKind::Fill => this.set_fill_gradient(*checked, cx),
                                ColorKind::Stroke => this.set_stroke_gradient(*checked, cx),
                                ColorKind::Background => this.set_bg_gradient(*checked, cx),
                            });
                        }),
                    ),
            );
        if gradient {
            color_area = color_area
                .child(
                    div().flex_1().min_w_0().child(HexField::new(
                        Some(SharedString::from("Start")),
                        a_state,
                        grad_a,
                        self.enabled,
                    )),
                )
                .child(
                    div().flex_1().min_w_0().child(HexField::new(
                        Some(SharedString::from("End")),
                        b_state,
                        grad_b,
                        self.enabled,
                    )),
                )
                .child(
                    div().flex_1().min_w_0().child(NumberField::new(
                        "Angle",
                        self.angle_state(),
                        self.enabled,
                    )),
                );
        } else {
            color_area = color_area.child(
                div().flex_1().min_w_0().child(HexField::new(
                    None,
                    solid_state,
                    solid,
                    self.enabled,
                )),
            );
        }
        let mut body_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap_2()
            .child(div().flex_1().min_w_0().child(color_area));
        if let Some(trailing) = self.trailing {
            // Trailing number appended beside the color
            // (stroke width / background corner radius).
            body_row = body_row.child(
                div().flex_1().min_w_0().child(NumberField::new(
                    trailing.label,
                    trailing.state,
                    self.enabled,
                )),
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
                    .child(div().flex_1().min_w_0().child(HexField::new(
                        None,
                        self.controls.shadow_color.clone(),
                        self.style.shadow_color,
                        self.enabled,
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
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Distance",
                            self.controls.shadow_distance.clone(),
                            self.enabled,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Direction",
                            self.controls.shadow_angle.clone(),
                            self.enabled,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(NumberField::new(
                            "Feather",
                            self.controls.shadow_blur.clone(),
                            self.enabled,
                        )),
                    ),
            )
    }
}