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
//! Color rows are `StyleColorField`s (issues #128,
//! SP-01): an inline-editable pill (swatch, RGB hex,
//! alpha percent, gradient angle) whose swatch opens the
//! project-owned custom picker popover (solid/gradient,
//! hex, library, recents, eyedropper; see
//! `color_field.rs`). Both edit the working copy through
//! the same panel setters (with separate retained text
//! states), so panel state and commit logic are unchanged.
//! Color values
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
//! repeated in the panel setters). Bold/italic are gated on
//! the bundled family's faces (SP-09, the settings page's
//! inventory), with the legacy exclusive switcher; system
//! families stay optimistic because GPUI exposes no face
//! list for them. The legacy "Inpaint
//! Background" split button is rendered here (issue #263)
//! over the #250 engine wiring: its action half starts the
//! bound entry's background stitch, and its caret menu
//! persists the default backend without starting a run.

use easyscanlate_model::{CapsMode, EntryStyle, TextAlign};
use easyscanlate_settings::InpaintBackend;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, DropdownButton};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputState, NumberInput};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;

use crate::fonts::{entry_font_family, font_support};
use crate::shell::segmented::{SegmentedGroup, segment_button};
use crate::shell::theme::design_rems;
use super::StyleControls;
use super::StylingPanel;
use super::color_field::{ColorValue, StyleColorField, value_for_kind};

/// Muted section caption ("Fill", "Stroke", ...).
fn section_title(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(super::super::PANEL_LABEL_SIZE)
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
                    .text_size(design_rems(10.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(self.label.clone()),
            )
            .child(input)
    }
}

/// TH-04 selectors for the three Iced segmented groups in the
/// styling controls (bold/italic, alignment, AllCaps/TitleCase).
pub(crate) const STYLING_FORMAT_GROUP_SELECTOR: &str = "styling-format-segment-group";
pub(crate) const STYLING_ALIGN_GROUP_SELECTOR: &str = "styling-align-segment-group";
pub(crate) const STYLING_CASE_GROUP_SELECTOR: &str = "styling-case-segment-group";

/// SP-09 interaction selectors for the bold/italic segments: the
/// disabled-face state must block the click while the stored flag
/// stays selected.
pub(crate) const STYLING_BOLD_SLOT_SELECTOR: &str = "styling-bold-slot";
pub(crate) const STYLING_ITALIC_SLOT_SELECTOR: &str = "styling-italic-slot";

/// Legacy face-availability tooltip (Iced `format_align_row`): explains
/// a missing Bold/Italic face, and notes when the stored (typically
/// auto-detected) flag stays selected on the disabled segment.
pub(crate) fn face_tooltip(face: &str, family: &str, stored: bool) -> String {
    if stored {
        format!("{face} not available in {family} — showing detected value")
    } else {
        format!("{face} not available in {family}")
    }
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Iced format row (ui/src/panel/styling.rs): a 1-portion
        // bordered B|I pill, then a 2-portion four-cell icon group
        // (left/center/right/circular). Text labels made the old GPUI
        // row overflow ("Cen…", "Circ…"); icons keep each cell compact
        // and legible. Both groups use the shared segmented well
        // (TH-04); text segments keep Iced's taller 8px padding.
        //
        // SP-09: per-family face availability (legacy font_support).
        // A family without a Bold/Italic face disables that segment and
        // explains the missing face on hover. The stored flag is kept,
        // so an auto-detected value stays accent-selected on the
        // disabled fill. Bundled families have an accurate inventory;
        // system families stay optimistic (see fonts::font_support).
        let family = entry_font_family(&self.style);
        let support = font_support(Some(family));
        let can_bold = self.enabled && support.has_bold;
        let can_italic = self.enabled && support.has_italic;
        let bold_tooltip = if self.enabled && !support.has_bold {
            face_tooltip("Bold", family, self.style.bold)
        } else {
            "Bold".to_string()
        };
        let italic_tooltip = if self.enabled && !support.has_italic {
            face_tooltip("Italic", family, self.style.italic)
        } else {
            "Italic".to_string()
        };
        let icon_button = |id: &'static str,
                           icon: IconName,
                           tooltip: &'static str,
                           active: bool,
                           panel: Entity<StylingPanel>,
                           set: fn(&mut StylingPanel, &mut Context<StylingPanel>)| {
            div().flex_1().min_w_0().child(
                segment_button(id, active, self.enabled, cx)
                    .icon(icon)
                    .tooltip(tooltip)
                    .accessibility_label(tooltip)
                    .on_click(move |_event, _window, cx| {
                        panel.update(cx, |this, cx| set(this, cx));
                    })
                    .w_full(),
            )
        };
        let text_button = |id: &'static str,
                           label: &'static str,
                           selector: &'static str,
                           tooltip: String,
                           active: bool,
                           enabled: bool,
                           panel: Entity<StylingPanel>,
                           set: fn(&mut StylingPanel, &mut Context<StylingPanel>)| {
            div()
                .flex_1()
                .min_w_0()
                .debug_selector(move || selector.to_string())
                .child(
                    segment_button(id, active, enabled, cx)
                        .h(design_rems(32.0))
                        .label(label)
                        .tooltip(tooltip.clone())
                        .accessibility_label(tooltip)
                        .on_click(move |_event, _window, cx| {
                            panel.update(cx, |this, cx| set(this, cx));
                        })
                        .w_full(),
                )
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(design_rems(8.0))
            .child(
                div().flex_1().min_w_0().child(
                    SegmentedGroup::new()
                        .debug_selector(STYLING_FORMAT_GROUP_SELECTOR)
                        .child(text_button(
                            "styling-bold",
                            "B",
                            STYLING_BOLD_SLOT_SELECTOR,
                            bold_tooltip,
                            self.style.bold,
                            can_bold,
                            self.panel.clone(),
                            |this, cx| this.toggle_bold(cx),
                        ))
                        .child(text_button(
                            "styling-italic",
                            "I",
                            STYLING_ITALIC_SLOT_SELECTOR,
                            italic_tooltip,
                            self.style.italic,
                            can_italic,
                            self.panel.clone(),
                            |this, cx| this.toggle_italic(cx),
                        )),
                ),
            )
            .child(
                div()
                    .flex_grow(2.0)
                    .flex_basis(px(0.0))
                    .min_w_0()
                    .child(
                        SegmentedGroup::new()
                            .debug_selector(STYLING_ALIGN_GROUP_SELECTOR)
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
                    ),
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let panel = self.panel.clone();
        let caps_all_panel = self.panel.clone();
        let caps_title_panel = self.panel.clone();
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
                                        .text_size(design_rems(10.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Case"),
                                )
                                .child(
                                    SegmentedGroup::new()
                                        .debug_selector(STYLING_CASE_GROUP_SELECTOR)
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                segment_button(
                                                    "styling-caps-all",
                                                    self.style.caps == CapsMode::AllCaps,
                                                    self.enabled,
                                                    cx,
                                                )
                                                .label("AA")
                                                .tooltip("All caps")
                                                .accessibility_label("All caps")
                                                .on_click(move |_event, _window, cx| {
                                                    caps_all_panel.update(cx, |this, cx| {
                                                        this.toggle_caps(CapsMode::AllCaps, cx)
                                                    });
                                                })
                                                .w_full(),
                                            ),
                                        )
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                segment_button(
                                                    "styling-caps-title",
                                                    self.style.caps == CapsMode::TitleCase,
                                                    self.enabled,
                                                    cx,
                                                )
                                                .label("Aa")
                                                .tooltip("Title case")
                                                .accessibility_label("Title case")
                                                .on_click(move |_event, _window, cx| {
                                                    caps_title_panel.update(cx, |this, cx| {
                                                        this.toggle_caps(CapsMode::TitleCase, cx)
                                                    });
                                                })
                                                .w_full(),
                                            ),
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
    enabled: bool,
    panel: Entity<StylingPanel>,
    trailing: Option<TrailingNumber>,
}

impl ColorSection {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kind: ColorKind,
        style: EntryStyle,
        enabled: bool,
        panel: Entity<StylingPanel>,
        trailing: Option<TrailingNumber>,
    ) -> Self {
        Self {
            kind,
            style,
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
                panel.clone(),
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
                        panel.clone(),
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
