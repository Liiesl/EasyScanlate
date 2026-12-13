//! Aurora theme sync: settings -> semantic theme tokens (plan section 10.1, guide: coding-guides
//! Theme and styling).
//!
//! This module is the single source of truth that turns the persisted aurora settings (color, blob
//! count, dark/light, schema) and `ui_font_size` into GPUI component theme tokens. It ports the
//! pure color math from the legacy Iced code:
//!
//! - `ui/src/background.rs`: `AuroraSchema`, HSV helpers,
//! `generate_aurora_palette` hue offsets and saturation/value clamps, and the base-color derivation
//! from `generate_aurora_rgba` (dark: value scaled to 20%; light: saturation scaled to 10%, value
//! 250). Blob x/y placement is deliberately not ported: it belongs to the aurora backdrop element,
//! which is out of scope for P1-06.
//! - `ui/src/accent.rs`: brightened-hue accent (keep the aurora hue,
//! boost saturation/value), hover lighten/darken, the achromatic fallback accent, the progress
//! track (12% white/black over the base), and the slate label grays.
//! - `ui/src/scale.rs`: the `ui_font_size` clamp range (8..=30,
//! default 12). The P1-03 bootstrap stub clamped only a minimum of 1; this module replaces that
//! stub rule with the legacy range so a stored 0 cannot collapse the rem scale and parity with the
//! Iced scaling holds.
//!
//! Token mapping (legacy derivation -> semantic role):
//!
//! | Derivation | Tokens |
//! | --- | --- |
//! | aurora base color | `background`, `tab_bar`, `title_bar` |
//! | base blended toward accent | `group_box`, `sidebar`, `status_bar`, `tab_active` |
//! | base blended further toward accent | `accent`, `sidebar_accent` (kit hover-surface roles) |
//! | aurora accent | `primary` family, `button_primary` family, `ring`, `caret`, `link` family, `progress_bar`, `slider_bar`, `sidebar_primary` |
//! | accent hover / active | `primary_hover` / `primary_active` (+ button/link counterparts) |
//! | aurora palette blobs | `chart_1`..=`chart_5` |
//! | track blend (12% over base) | `muted` |
//! | slate label gray | `muted_foreground` |
//! | aurora accent at 35% alpha | `selection` (text selection) |
//!
//! Everything else (foreground, borders, danger/success/info/warning, secondary, popover, table,
//! ...) keeps the stock GPUI light/dark palette for the active mode, matching the legacy Iced theme
//! which started from `Palette::DARK`/`Palette::LIGHT` and only overrode the aurora-derived roles.
//! The dialog `overlay` scrim is the one non-aurora role this module also sets: the stock kit depth
//! (20% dark / 5% light) is too faint behind a popup panel, so [`dialog_overlay`] owns the darker
//! app scrim.
//!
//! Starting each sync from the stock palette also makes re-syncs idempotent: no stale aurora tint
//! survives a color, schema, or mode change.
//!
//! Raw color bytes appear only in this token-definition module (guide rule: raw colors are
//! acceptable inside the theme definition itself); shell feature code reads semantic tokens via
//! `cx.theme()` only.
//!
//! The theme base font is the application zoom control (guide: coding-guides "Base font is the
//! application zoom control"): the component Root plugin copies `theme.font_size` into the window
//! rem size before rendering, so setting `font_size` here re-scales every rem-based helper (`p_2`,
//! `gap_3`, `text_sm`, ...) with no per-view scaling math. This replaces legacy `scale::s(x)`.
//!
//! All edits go through `Theme::update` only (guide rule), which reconciles `colors`/`tokens` and
//! the Base projection and refreshes every window. A mode switch goes through `Theme::change` first
//! and the aurora colors are applied in a second `Theme::update`, because `change` reloads the
//! registered stock theme for the mode (kit `Theme::update` docs).

use std::cell::Cell;

use easyscanlate_settings::BackgroundStyle;
use gpui_kit::component::{Theme, ThemeColor, ThemeMode, ThemeToken, scroll::ScrollbarMode};
use gpui_kit::*;

/// Legacy `scale.rs` bounds for `ui_font_size`.
pub const MIN_FONT_SIZE: u32 = 8;
pub const MAX_FONT_SIZE: u32 = 30;
pub const DEFAULT_FONT_SIZE: u32 = 12;

/// Default aurora color bytes ("#3b0600", legacy QSettings default).
const DEFAULT_AURORA_COLOR: [u8; 4] = [0x3b, 0x06, 0x00, 255];

// ---------------------------------------------------------------------------
// Iced panel palette
// ---------------------------------------------------------------------------
//
// The legacy Iced screens paint every card, button and table row from
// these constants (ui/src/panel/mod.rs, ui/src/segmented.rs,
// ui/src/home.rs) on top of the aurora backdrop. The GPUI port used
// aurora-tinted surfaces instead, which turned the sidebars/cards red
// and the selected row muddy. These helpers are the single definition
// site for that fixed palette; feature code reads them, never raw
// bytes.

/// Iced `PANEL_BG`: rgba(34, 36, 44, 0.70).
const PANEL_BG_RGBA: [u8; 4] = [34, 36, 44, 178];
/// Iced panel hover: rgba(46, 48, 62, 0.82).
const PANEL_HOVER_RGBA: [u8; 4] = [46, 48, 62, 209];
/// Iced panel pressed: rgba(55, 57, 72, 0.87).
const PANEL_PRESSED_RGBA: [u8; 4] = [55, 57, 72, 222];
/// Iced selected nav/row: rgba(52, 58, 76, 0.90).
const SELECTED_BG_RGBA: [u8; 4] = [52, 58, 76, 230];
/// Iced table header: rgba(60, 60, 65, 0.90).
const HEADER_BG_RGBA: [u8; 4] = [60, 60, 65, 230];
/// Iced New Project summary card: rgba(52, 54, 68, 0.55).
const SUMMARY_BG_RGBA: [u8; 4] = [52, 54, 68, 140];
/// Iced `TEXT_MAIN`: #f3f4f6.
const PANEL_TEXT_RGBA: [u8; 4] = [243, 244, 246, 255];
/// Iced `MUTED_FG`: #999999.
const PANEL_MUTED_RGBA: [u8; 4] = [153, 153, 153, 255];
/// Iced `BORDER`: #32323e.
const PANEL_BORDER_RGBA: [u8; 4] = [50, 50, 62, 255];
/// Iced inactive tab text in dark mode: #dcdce1.
const TAB_INACTIVE_RGBA: [u8; 4] = [220, 220, 225, 255];
/// Iced inactive tab text in light mode: #28282d (the light strip is near-white; the dark-mode gray
/// would be ≈1.1:1).
const TAB_INACTIVE_LIGHT_RGBA: [u8; 4] = [40, 40, 45, 255];
/// Iced hover fill for transparent rows: 8% white.
const ROW_HOVER_RGBA: [u8; 4] = [255, 255, 255, 20];
/// Iced 4% white inset fill (update-card notes well).
const WELL_BG_RGBA: [u8; 4] = [255, 255, 255, 10];
/// Iced manual-mode banner border: rgba(80, 85, 110, 0.6).
const MANUAL_BANNER_BORDER_RGBA: [u8; 4] = [80, 85, 110, 153];
/// Iced manual-mode banner instruction text: rgb(160, 165, 180).
const MANUAL_BANNER_MUTED_RGBA: [u8; 4] = [160, 165, 180, 255];
/// Legacy viewer resize-handle fill (Iced `HANDLE_FILL`): solid white, so a handle reads over any
/// page art; only its frame takes the brand accent.
const HANDLE_FILL_RGBA: [u8; 4] = [255, 255, 255, 255];
/// Legacy manual OCR marquee (Iced `OCR_STROKE`, its `OCR_FILL` the same bytes at 16%). Inpaint
/// instead follows the aurora brand accent.
const OCR_MARQUEE_RGBA: [u8; 4] = [120, 220, 120, 255];
/// Legacy viewer canvas snap / Shift axis-lock guide (Iced `ALIGN_GUIDE`): the Figma-style pink
/// smart-guide line, fixed rather than theme-derived (VW-07).
const ALIGN_GUIDE_RGBA: [u8; 4] = [255, 45, 120, 255];
/// Legacy viewer quick-action foreground (Iced `TOOLBAR_FG`): the icon and label ink on the dark
/// Save chip. Its background and hover fill are the byte-identical `PANEL_BG`/`PANEL_HOVER` above
/// (`TOOLBAR_BG`/`TOOLBAR_HOVER_BG`), so the chip reads on the page in both theme modes (VW-05).
const VIEWER_CHIP_TEXT_RGBA: [u8; 4] = [215, 220, 235, 255];

/// Which surface treatment the palette helpers should produce for this UI thread. Set by
/// `apply_aurora_theme`; the palette helpers below are context-free and are also called directly
/// by feature views, so they read this thread-local instead of taking a context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SurfaceMode {
    #[default]
    Aurora,
    /// Dark Mica: the material is close to the dark panel palette, so surfaces can drop further.
    MicaDark,
    /// Light Mica: the panels are dark cards on a light backdrop, so keep more body for contrast.
    MicaLight,
}

impl SurfaceMode {
    fn is_mica(self) -> bool {
        self != Self::Aurora
    }

    fn alpha(self, alpha: u8) -> u8 {
        match self {
            Self::Aurora => alpha,
            Self::MicaDark => ((alpha as u16 * 2) / 3) as u8,
            Self::MicaLight => ((alpha as u16 * 7) / 8) as u8,
        }
    }
}

thread_local! {
    static SURFACE_MODE: Cell<SurfaceMode> = const { Cell::new(SurfaceMode::Aurora) };
}

/// A surface color: the legacy bytes in Aurora, the same hue at a reduced alpha under Mica.
fn surface_color(rgba: [u8; 4], mode: SurfaceMode) -> Hsla {
    hsla([rgba[0], rgba[1], rgba[2], mode.alpha(rgba[3])])
}

fn surface(rgba: [u8; 4]) -> Hsla {
    surface_color(rgba, SURFACE_MODE.with(|mode| mode.get()))
}

/// Card/sidebar surface over the aurora backdrop.
pub fn panel_bg() -> Hsla {
    surface(PANEL_BG_RGBA)
}

/// New Project source summary card surface.
pub fn summary_bg() -> Hsla {
    surface(SUMMARY_BG_RGBA)
}

/// Iced `INPUT_BG`: #141419, the unfilled input/segmented surface (ui/src/segmented.rs:19). The
/// Original language pills sit on it until selected (NP-05).
const INPUT_BG_RGBA: [u8; 4] = [20, 20, 25, 255];
/// Iced active language pill: rgba(90, 60, 160, 0.25). The legacy pills tint toward a fixed purple
/// accent rather than the aurora brand, so the active fill is a token of its own (NP-05).
const LANGUAGE_PILL_ACTIVE_RGBA: [u8; 4] = [90, 60, 160, 64];

/// Unfilled input/segmented fill.
pub fn input_bg() -> Hsla {
    surface(INPUT_BG_RGBA)
}

/// Active Original language pill fill (Iced lang_pill, NP-05).
pub fn language_pill_active_bg() -> Hsla {
    hsla(LANGUAGE_PILL_ACTIVE_RGBA)
}

/// Raised button fill (legacy `button_style` hover/active family).
pub fn panel_hover() -> Hsla {
    surface(PANEL_HOVER_RGBA)
}

/// Pressed button fill.
pub fn panel_pressed() -> Hsla {
    surface(PANEL_PRESSED_RGBA)
}

/// Selected sidebar item / table row.
pub fn selected_bg() -> Hsla {
    surface(SELECTED_BG_RGBA)
}

/// Table header bar.
pub fn header_bg() -> Hsla {
    surface(HEADER_BG_RGBA)
}

/// Primary text on a panel.
pub fn panel_text() -> Hsla {
    hsla(PANEL_TEXT_RGBA)
}

/// Secondary text on a panel.
pub fn panel_muted() -> Hsla {
    hsla(PANEL_MUTED_RGBA)
}

/// Panel border / separator.
pub fn panel_border() -> Hsla {
    hsla(PANEL_BORDER_RGBA)
}

/// Preset-tile border at rest (Iced `square_tile`, #5A5A5A: ui/src/panel/styling.rs:801-806).
const PRESET_TILE_BORDER_RGBA: [u8; 4] = [90, 90, 90, 255];
/// Preset-tile border while hovered or pressed (#E6E6E6, the checkerboard's light cell).
const PRESET_TILE_BORDER_HOVER_RGBA: [u8; 4] = [230, 230, 230, 255];

/// Styling preset tile hairline at rest.
pub fn preset_tile_border() -> Hsla {
    hsla(PRESET_TILE_BORDER_RGBA)
}

/// Styling preset tile hairline while hovered, pressed or with its context menu open (legacy
/// `Status::Hovered | Pressed`).
pub fn preset_tile_border_hover() -> Hsla {
    hsla(PRESET_TILE_BORDER_HOVER_RGBA)
}

/// Iced loading/export splash dim: 45% black over the covered area (`src/app/view.rs` used the same
/// alpha for the title strip and the content card backdrop).
const SPLASH_DIM_RGBA: [u8; 4] = [0, 0, 0, 115];

/// Blocking dim behind the project-open splash card.
pub fn splash_dim() -> Hsla {
    hsla(SPLASH_DIM_RGBA)
}

/// Dialog backdrop alpha (black): 35% in dark mode, 12% in light mode.
///
/// The kit's stock `overlay` role is 20%/5%; that is too faint over the aurora backdrop and the
/// fixed panel palette, so the non-panel area around a popup reads as live instead of blocked.
/// Both values stay black so the aurora tint underneath keeps its hue while only the depth changes.
const DIALOG_OVERLAY_ALPHA_DARK: u8 = 89;
const DIALOG_OVERLAY_ALPHA_LIGHT: u8 = 31;

/// Alpha byte of the black scrim behind app dialogs, by mode.
pub const fn dialog_overlay_alpha(is_dark: bool) -> u8 {
    if is_dark {
        DIALOG_OVERLAY_ALPHA_DARK
    } else {
        DIALOG_OVERLAY_ALPHA_LIGHT
    }
}

/// Black scrim behind app dialogs (the `overlay` theme role the Root paints).
pub fn dialog_overlay(is_dark: bool) -> Hsla {
    hsla([0, 0, 0, dialog_overlay_alpha(is_dark)])
}

/// Iced loading splash status text: rgb(148, 163, 184).
const SPLASH_STATUS_RGBA: [u8; 4] = [148, 163, 184, 255];
/// Iced loading splash failed status: rgb(240, 200, 80).
const SPLASH_WARNING_RGBA: [u8; 4] = [240, 200, 80, 255];

/// Cycling status line on the project-open splash card.
pub fn splash_status_text() -> Hsla {
    hsla(SPLASH_STATUS_RGBA)
}

/// Failed status line on the project-open splash card.
pub fn splash_warning() -> Hsla {
    hsla(SPLASH_WARNING_RGBA)
}

/// Iced settings-card warning line (`ui/src/settings.rs:517-521`): rgb(240, 200, 80) (visual parity
/// ST-17, #370). The Inpaint card used this amber for its two Mixed-option warnings; the GPUI port
/// had painted them with the red `danger` role.
const SETTINGS_WARNING_RGBA: [u8; 4] = [240, 200, 80, 255];

/// Amber warning line inside a settings card.
pub fn settings_warning() -> Hsla {
    hsla(SETTINGS_WARNING_RGBA)
}

/// Iced export overlay destination line: rgb(100, 116, 139).
const EXPORT_FOLDER_RGBA: [u8; 4] = [100, 116, 139, 255];

/// Destination folder line on the export progress overlay.
pub fn export_folder_text() -> Hsla {
    hsla(EXPORT_FOLDER_RGBA)
}

/// Manual-mode banner border (the lighter legacy card edge).
pub fn manual_banner_border() -> Hsla {
    hsla(MANUAL_BANNER_BORDER_RGBA)
}

/// Manual-mode banner instruction text.
pub fn manual_banner_muted() -> Hsla {
    hsla(MANUAL_BANNER_MUTED_RGBA)
}

/// Selected-entry resize handle centre (legacy viewer `HANDLE_FILL`). The frame around it is the
/// semantic `primary` brand accent, never the `accent` row-hover wash (VW-03).
pub fn handle_fill() -> Hsla {
    hsla(HANDLE_FILL_RGBA)
}

/// Manual OCR marquee colour (legacy `OCR_STROKE`; the fill paints the same colour at 16%). Inpaint
/// uses the brand accent instead, keeping the legacy blue/green mode coding.
pub fn ocr_marquee() -> Hsla {
    hsla(OCR_MARQUEE_RGBA)
}

/// Canvas snap and Shift axis-lock guide line (legacy `ALIGN_GUIDE`): the one fixed pink
/// smart-guide tone in both theme modes.
pub fn align_guide() -> Hsla {
    hsla(ALIGN_GUIDE_RGBA)
}

/// Viewer quick-action icon/label ink (legacy `TOOLBAR_FG`). The chip surface reuses
/// `panel_bg`/`panel_hover`, which carry those legacy bytes.
pub fn viewer_chip_text() -> Hsla {
    hsla(VIEWER_CHIP_TEXT_RGBA)
}

/// Transparent row hover fill.
pub fn row_hover() -> Hsla {
    hsla(ROW_HOVER_RGBA)
}

/// Inset well over a card (Iced 4% white fill).
pub fn notes_well_bg() -> Hsla {
    hsla(WELL_BG_RGBA)
}

/// Iced inner card fill: 6% white (ui/src/onboarding.rs:20, ui/src/settings.rs:41).
const INNER_CARD_BG_RGBA: [u8; 4] = [255, 255, 255, 15];
/// Iced inner card border and section rule: 8% white (ui/src/onboarding.rs:21,44-50).
const INNER_CARD_BORDER_RGBA: [u8; 4] = [255, 255, 255, 20];

/// Inner card surface on top of a panel (legacy onboarding `card_style`).
pub fn inner_card_bg() -> Hsla {
    hsla(INNER_CARD_BG_RGBA)
}

/// Inner card hairline border and heading rule (legacy onboarding `card_style` / `item_separator`).
pub fn inner_card_border() -> Hsla {
    hsla(INNER_CARD_BORDER_RGBA)
}

/// Shaded input box inside a results row (Iced `BOX_BG`).
const PANEL_FIELD_BG_RGBA: [u8; 4] = [28, 30, 38, 255];
/// Inner layers-list inset (Iced `INNER_BG`, 0.24).
const LAYER_INNER_BG_RGBA: [u8; 4] = [34, 36, 44, 61];
/// Unselected layer row (Iced `ROW_BG`, 0.48).
const LAYER_ROW_BG_RGBA: [u8; 4] = [34, 36, 44, 122];
/// Layer row while the panel-global layer is hidden (Iced `ROW_BG_DIMMED`, 0.26).
const LAYER_ROW_DIMMED_RGBA: [u8; 4] = [34, 36, 44, 66];
/// Selected layer row (Iced `SELECTED_BG`, 0.70).
const LAYER_SELECTED_BG_RGBA: [u8; 4] = [52, 58, 76, 178];

/// Results row's inner text box.
pub fn panel_field_bg() -> Hsla {
    surface(PANEL_FIELD_BG_RGBA)
}

/// Layers list inset behind the rows.
pub fn layer_inner_bg() -> Hsla {
    surface(LAYER_INNER_BG_RGBA)
}

/// Unselected inpaint-layer row.
pub fn layer_row_bg() -> Hsla {
    surface(LAYER_ROW_BG_RGBA)
}

/// Inpaint-layer row while its layer is globally hidden.
pub fn layer_row_dimmed() -> Hsla {
    surface(LAYER_ROW_DIMMED_RGBA)
}

/// Selected inpaint-layer row.
pub fn layer_selected_bg() -> Hsla {
    surface(LAYER_SELECTED_BG_RGBA)
}

/// Achromatic fallback accents (legacy `accent.rs`): sky blue in dark mode, darkened sky in light
/// mode.
const FALLBACK_ACCENT_DARK: [u8; 4] = [92, 190, 255, 255];
const FALLBACK_ACCENT_LIGHT: [u8; 4] = [2, 132, 199, 255];

/// Ink used for text on the accent when the accent is bright (legacy loading-pair void edge bytes).
const ACCENT_INK: [u8; 4] = [17, 24, 39, 255];
const ACCENT_PAPER: [u8; 4] = [255, 255, 255, 255];

/// Clamp a stored `ui_font_size` to the legacy usable range.
pub fn clamped_font_size(value: u32) -> u32 {
    value.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// Iced `scale::s(base)` as a rem length. Iced design sizes are authored at the 12pt default
/// (`DEFAULT_FONT_SIZE`), and the component Root copies `theme.font_size` into the window rem size,
/// so `base / 12` rem resolves to `base` px at the default zoom and scales linearly with
/// `ui_font_size` - the same relationship as `base * font_size / 12` in the legacy scale module.
/// Use this for ported Iced sizes instead of a literal `px(...)`.
pub const fn design_rems(base: f32) -> Rems {
    rems(base / DEFAULT_FONT_SIZE as f32)
}

/// Iced's 11px label/helper role (`scale::s(11)`). The kit's `text_sm()` is Tailwind's 0.875rem,
/// which resolves to 10.5px at the port's 12pt base - below the 11-13px Iced used for labels.
/// Ported UI uses this role instead of the kit helper.
pub const TEXT_LABEL: Rems = design_rems(11.0);

/// Iced's 10px small/caption role (`scale::s(10)`). The kit's `text_xs()` is Tailwind's 0.75rem,
/// which resolves to 9px at the port's 12pt base - below Iced's small text. Ported UI uses this
/// role instead of the kit helper.
pub const TEXT_SMALL: Rems = design_rems(10.0);

/// Aurora color-theory schema (legacy `background.rs` `AuroraSchema`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuroraSchema {
    Vibrant,
    #[default]
    Analogous,
    Contrast,
    Neon,
}

impl AuroraSchema {
    /// Map a persisted schema index (0..=3, wraps modulo 4 like legacy).
    pub fn from_index(index: u8) -> Self {
        match index % 4 {
            0 => Self::Vibrant,
            1 => Self::Analogous,
            2 => Self::Contrast,
            _ => Self::Neon,
        }
    }
}

/// Snapshot of every setting that feeds the theme. Compared by value so the settings observer can
/// apply a sync only when something changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuroraSettings {
    /// Main aurora color as RGBA bytes parsed from the stored hex string.
    pub color: [u8; 4],
    /// Blob count, clamped to 1..=5.
    pub blob_count: u8,
    /// Dark (true) or light (false) aurora mode; also the theme mode.
    pub is_dark: bool,
    pub schema: AuroraSchema,
    /// Background material behind the app; Mica only renders on Windows (see
    /// [`BackgroundStyle::effective`]).
    pub background_style: BackgroundStyle,
    /// Raw stored `ui_font_size`; clamped at apply time.
    pub ui_font_size: u32,
}

impl Default for AuroraSettings {
    fn default() -> Self {
        Self {
            color: DEFAULT_AURORA_COLOR,
            blob_count: 2,
            is_dark: true,
            schema: AuroraSchema::Analogous,
            background_style: BackgroundStyle::Aurora,
            ui_font_size: DEFAULT_FONT_SIZE,
        }
    }
}

impl AuroraSettings {
    /// Read the theme-relevant fields from the shared settings store.
    pub fn from_store() -> Self {
        easyscanlate_settings::get(|s| Self {
            color: parse_hex_color(&s.aurora_color).unwrap_or(DEFAULT_AURORA_COLOR),
            blob_count: s.aurora_blob_count.clamp(1, 5),
            is_dark: s.aurora_is_dark,
            schema: AuroraSchema::from_index(s.aurora_schema),
            background_style: s.background_style.effective(),
            ui_font_size: s.ui_font_size,
        })
    }

    /// Whether this snapshot paints the Windows Mica backdrop instead of the aurora raster.
    /// Off Windows a stored Mica style has already fallen back to Aurora.
    pub fn is_mica(&self) -> bool {
        self.background_style.effective() == BackgroundStyle::Mica
    }

    /// The GPUI component theme mode for this snapshot.
    pub fn theme_mode(&self) -> ThemeMode {
        if self.is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }
}

/// Parse a stored hex color ("#rrggbb" or "#rrggbbaa") like the legacy `AuroraConfig::from_hex`.
/// Returns None for malformed input.
pub fn parse_hex_color(input: &str) -> Option<[u8; 4]> {
    let s = input.trim().trim_start_matches('#');
    let byte = |range: std::ops::Range<usize>| u8::from_str_radix(&s[range], 16).ok();
    match s.len() {
        6 => Some([byte(0..2)?, byte(2..4)?, byte(4..6)?, 255]),
        8 => Some([byte(0..2)?, byte(2..4)?, byte(4..6)?, byte(6..8)?]),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// HSV helpers (ports of the legacy background.rs conversions, on bytes)
// ---------------------------------------------------------------------------

/// Convert RGB bytes to HSV ints: h 0..359 (-1 if achromatic), s/v 0..255.
pub fn color_to_hsv(color: [u8; 4]) -> (i32, u8, u8) {
    let r = color[0] as f32 / 255.0;
    let g = color[1] as f32 / 255.0;
    let b = color[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let v = (max * 255.0).round().clamp(0.0, 255.0) as u8;
    let s = if max == 0.0 {
        0
    } else {
        ((delta / max) * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let h = if delta == 0.0 {
        -1
    } else {
        let h_deg = if max == r {
            60.0 * (((g - b) / delta) % 6.0)
        } else if max == g {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        let mut h = h_deg as i32 % 360;
        if h < 0 {
            h += 360;
        }
        h
    };
    (h, s, v)
}

/// Convert HSV ints (h degrees, s/v 0..255) to opaque RGB bytes.
pub fn hsv_to_color(h: i32, s: u8, v: u8) -> [u8; 4] {
    if s == 0 {
        return [v, v, v, 255];
    }
    let h_norm = (h % 360) as f32 / 60.0;
    let s_norm = s as f32 / 255.0;
    let v_norm = v as f32 / 255.0;
    let i = h_norm.floor() as i32;
    let f = h_norm - i as f32;
    let p = v_norm * (1.0 - s_norm);
    let q = v_norm * (1.0 - s_norm * f);
    let t = v_norm * (1.0 - s_norm * (1.0 - f));
    let (r, g, b) = match i % 6 {
        0 => (v_norm, t, p),
        1 => (q, v_norm, p),
        2 => (p, v_norm, t),
        3 => (p, q, v_norm),
        4 => (t, p, v_norm),
        _ => (v_norm, p, q),
    };
    let byte = |c: f32| (c * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(r), byte(g), byte(b), 255]
}

// ---------------------------------------------------------------------------
// Aurora palette + accent derivations (byte domain, legacy parity)
// ---------------------------------------------------------------------------

/// Port of legacy `generate_aurora_palette`: hue offsets per schema and the dark/light
/// saturation+value clamps. Returns one color per blob; placement stays with the future backdrop
/// element (out of scope here).
pub fn generate_aurora_palette(
    main_color: [u8; 4],
    count: usize,
    is_dark_mode: bool,
    schema: AuroraSchema,
) -> Vec<[u8; 4]> {
    let count = count.clamp(1, 5);
    let (h_raw, s_raw, v_raw) = color_to_hsv(main_color);
    let h = if h_raw == -1 { 0 } else { h_raw };
    let s = s_raw as i32;
    let v = v_raw as i32;

    let offsets: Vec<i32> = match schema {
        AuroraSchema::Vibrant | AuroraSchema::Analogous => {
            let step = if schema == AuroraSchema::Vibrant {
                40
            } else {
                20
            };
            (0..count)
                .map(|i| {
                    if i == 0 {
                        0
                    } else {
                        let mut shift = ((i + 1).div_ceil(2) as i32) * step;
                        if i % 2 == 0 {
                            shift = -shift;
                        }
                        shift
                    }
                })
                .collect()
        }
        AuroraSchema::Contrast => match count {
            2 => vec![0, 180],
            3 => vec![0, 120, 240],
            4 => vec![0, 90, 180, 270],
            _ => (0..count).map(|i| i as i32 * 72).collect(),
        },
        AuroraSchema::Neon => (0..count).map(|i| i as i32 * 70).collect(),
    };

    offsets
        .into_iter()
        .enumerate()
        .map(|(i, shift)| {
            let new_h = (h + shift).rem_euclid(360);
            let (new_s, new_v) = if is_dark_mode {
                let base_v = if i > 0 { v + 20 } else { v };
                (s as f32, base_v.min(115) as f32)
            } else {
                let nv = (v as f32).min(230.0);
                let mut ns = (s as f32).max(100.0);
                if schema == AuroraSchema::Neon && i > 0 {
                    ns = ns.min(225.0) + 30.0;
                    ns = ns.min(255.0);
                }
                (ns, nv)
            };
            hsv_to_color(new_h, new_s as u8, new_v as u8)
        })
        .collect()
}

/// Port of the base fill in legacy `generate_aurora_rgba`: the flat color under the blobs. Dark
/// dims the main color (value * 0.2); light washes it out (saturation * 0.1, value 250). Used as
/// the opaque `background` token until the backdrop element lands.
pub fn aurora_base_color(main_color: [u8; 4], is_dark: bool) -> [u8; 4] {
    let (h_raw, s_raw, v_raw) = color_to_hsv(main_color);
    let hue = if h_raw == -1 { 0 } else { h_raw };
    if is_dark {
        hsv_to_color(hue, s_raw, (v_raw as f32 * 0.2).round() as u8)
    } else {
        let ns = (s_raw as f32 * 0.1).round() as u8;
        hsv_to_color(hue, ns, 250)
    }
}

/// Port of legacy `aurora_accent`: brightened-hue accent. Achromatic auroras (no hue, or saturation
/// < 15) fall back to sky blue, darkened in light mode for contrast.
pub fn aurora_accent_color(main_color: [u8; 4], is_dark: bool) -> [u8; 4] {
    let (h_raw, s_raw, _) = color_to_hsv(main_color);
    if h_raw == -1 || s_raw < 15 {
        return if is_dark {
            FALLBACK_ACCENT_DARK
        } else {
            FALLBACK_ACCENT_LIGHT
        };
    }
    if is_dark {
        hsv_to_color(h_raw, s_raw.max(180), 242)
    } else {
        hsv_to_color(h_raw, s_raw.max(170), 175)
    }
}

/// Port of legacy `aurora_accent_hover`: lighten in dark mode, darken in light mode.
pub fn aurora_accent_hover_color(main_color: [u8; 4], is_dark: bool) -> [u8; 4] {
    let accent = aurora_accent_color(main_color, is_dark);
    if is_dark {
        lighten(accent, 0.12)
    } else {
        darken(accent, 0.10)
    }
}

/// Pressed/active variant derived from the hover color (no legacy source; kit needs a distinct
/// active role): one more small darken step from hover in both modes.
pub fn aurora_accent_active_color(main_color: [u8; 4], is_dark: bool) -> [u8; 4] {
    darken(aurora_accent_hover_color(main_color, is_dark), 0.08)
}

/// Port of legacy `aurora_track` composited over the base color: 12% white in dark mode, 12% black
/// in light mode.
pub fn aurora_track_color(base: [u8; 4], is_dark: bool) -> [u8; 4] {
    if is_dark {
        blend(base, [255, 255, 255, 255], 0.12)
    } else {
        blend(base, [0, 0, 0, 255], 0.12)
    }
}

/// Port of legacy `aurora_label` (slate-400 / slate-600 grays).
pub fn aurora_label_color(is_dark: bool) -> [u8; 4] {
    if is_dark {
        [148, 163, 184, 255]
    } else {
        [71, 85, 105, 255]
    }
}

fn lighten(color: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let channel = |c: u8| {
        let c = c as f32 / 255.0;
        ((c + (1.0 - c) * t) * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [channel(color[0]), channel(color[1]), channel(color[2]), 255]
}

fn darken(color: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let channel = |c: u8| {
        let c = c as f32 / 255.0;
        (c * (1.0 - t) * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [channel(color[0]), channel(color[1]), channel(color[2]), 255]
}

/// Linear blend of two opaque colors (alpha forced opaque).
fn blend(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| {
        let x = x as f32;
        let y = y as f32;
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u8
    };
    [
        channel(a[0], b[0]),
        channel(a[1], b[1]),
        channel(a[2], b[2]),
        255,
    ]
}

/// Text color that stays legible on the accent fill.
fn on_accent_color(accent: [u8; 4]) -> [u8; 4] {
    let luminance = 0.2126 * (accent[0] as f32 / 255.0)
        + 0.7152 * (accent[1] as f32 / 255.0)
        + 0.0722 * (accent[2] as f32 / 255.0);
    if luminance > 0.55 {
        ACCENT_INK
    } else {
        ACCENT_PAPER
    }
}

/// Convert derived RGB bytes to a theme `Hsla`. This helper is the only color-construction site for
/// the aurora tokens.
pub fn hsla(color: [u8; 4]) -> Hsla {
    Rgba {
        r: color[0] as f32 / 255.0,
        g: color[1] as f32 / 255.0,
        b: color[2] as f32 / 255.0,
        a: color[3] as f32 / 255.0,
    }
    .into()
}

/// Alpha byte for the text-selection wash: Iced's `accent_translucent(0.35)`
/// (ui/src/panel/results.rs:112, ui/src/main_area/edit.rs:104), 89/255 ≈ 0.35.
const TEXT_SELECTION_ALPHA: u8 = 89;

/// Text selection fill: the aurora accent at 35% alpha. Unlike `selected_bg` (the opaque
/// selected-row slate), a text selection must tint the glyphs underneath it, exactly like Iced's
/// `text_editor::Style.selection` (RES-08,
/// #385).
fn text_selection(accent: [u8; 4]) -> Hsla {
    hsla([accent[0], accent[1], accent[2], TEXT_SELECTION_ALPHA])
}

// ---------------------------------------------------------------------------
// Theme application
// ---------------------------------------------------------------------------

/// Shared component surface alpha under Mica: dialogs, sheets and accordions keep their hue but
/// let the material show through. Dark Mica can be more transparent because the dark panels already
/// sit close to the material; light Mica keeps more body so the dark cards stay readable.
const MICA_DARK_COMPONENT_ALPHA: f32 = 0.55;
const MICA_LIGHT_COMPONENT_ALPHA: f32 = 0.78;
/// Popover/menu surface alpha under Mica: a little more body so text menus stay crisp.
const MICA_DARK_POPOVER_ALPHA: f32 = 0.68;
const MICA_LIGHT_POPOVER_ALPHA: f32 = 0.88;

fn mica_component_alpha(is_dark: bool) -> f32 {
    if is_dark {
        MICA_DARK_COMPONENT_ALPHA
    } else {
        MICA_LIGHT_COMPONENT_ALPHA
    }
}

fn mica_popover_alpha(is_dark: bool) -> f32 {
    if is_dark {
        MICA_DARK_POPOVER_ALPHA
    } else {
        MICA_LIGHT_POPOVER_ALPHA
    }
}

fn mica_component_token(base: Hsla, is_dark: bool) -> ThemeToken {
    ThemeToken::new(base, base.opacity(mica_component_alpha(is_dark)).into())
}

/// The window surface fill for a background style. Aurora paints the opaque aurora base under the
/// cached raster; Mica leaves the Root frame transparent so DWM's material shows through, while
/// component surfaces keep their own Mica-tinted theme tokens.
fn window_surface_fill_for(base: Hsla, material: BackgroundStyle) -> Fill {
    if material.effective() == BackgroundStyle::Mica {
        transparent_black().into()
    } else {
        base.into()
    }
}

/// The window surface fill for the current material. The shell root paints this, and the Root
/// surface plugin applies the same transparent fill in Mica mode. Component surfaces keep using
/// `Theme::tokens`.
pub fn window_surface_fill(cx: &App) -> Fill {
    window_surface_fill_for(Theme::global(cx).background, window_material(cx))
}

/// The material behind the app, mirrored from the last applied settings snapshot. Kept outside the
/// component `Theme` so the Root frame can be fully transparent in Mica while component surfaces
/// keep their own Mica-tinted (not fully transparent) theme tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WindowMaterial(BackgroundStyle);

impl Global for WindowMaterial {}

fn window_material(cx: &App) -> BackgroundStyle {
    cx.try_global::<WindowMaterial>()
        .map_or(BackgroundStyle::Aurora, |material| material.0.effective())
}

/// The kit Root's surface plugin. `gpui_component::WindowState` registers first during
/// `gpui_kit::init` and styles the Root with `tokens.background`; when Mica is active this later
/// plugin overrides that one frame fill, leaving every other component surface untouched.
pub struct RootSurfacePlugin;

impl Render for RootSurfacePlugin {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // No overlay: the plugin exists for its surface style.
        div()
    }
}

impl gpui_kit::base::RootPlugin for RootSurfacePlugin {
    fn style(&self, surface: &mut Stateful<Div>, _window: &mut Window, cx: &mut App) {
        // Aurora keeps the component WindowState fill (the opaque base).
        if window_material(cx) == BackgroundStyle::Mica {
            // `surface` is borrowed mutably here, so edit its refinement directly
            // instead of the consuming `Styled::bg` builder method.
            surface.style().background = Some(transparent_black().into());
        }
    }

    fn has_open_layers(&self, _cx: &App) -> bool {
        false
    }
}

/// Register the Root surface override. Call after `gpui_kit::init`, which registers the component
/// window-state plugin this one intentionally styles over.
pub fn register_root_surface(cx: &mut App) {
    gpui_kit::base::Root::register_plugin::<RootSurfacePlugin>(cx, |_window, _cx| {
        RootSurfacePlugin
    });
}

/// Platform window composition for a background style. Mica is Windows 11 only; every other
/// platform (and the Aurora style) keeps the opaque client surface the aurora raster needs.
pub fn window_background_appearance(style: BackgroundStyle) -> WindowBackgroundAppearance {
    match style.effective() {
        BackgroundStyle::Mica => WindowBackgroundAppearance::MicaBackdrop,
        BackgroundStyle::Aurora => WindowBackgroundAppearance::Opaque,
    }
}

/// Write one aurora snapshot into a theme value. Mode must already match (see `sync_theme`): this
/// function only edits colors and the base font size. It resets to the stock palette for the mode
/// first, then applies the aurora-derived roles from the module mapping table.
pub fn apply_aurora_theme(theme: &mut Theme, settings: &AuroraSettings) {
    // Context-free palette helpers (panel_bg and friends) read this on the UI thread.
    let surface_mode = if settings.is_mica() {
        if settings.is_dark {
            SurfaceMode::MicaDark
        } else {
            SurfaceMode::MicaLight
        }
    } else {
        SurfaceMode::Aurora
    };
    SURFACE_MODE.with(|mode| mode.set(surface_mode));
    let stock = if settings.is_dark {
        ThemeColor::dark()
    } else {
        ThemeColor::light()
    };
    theme.colors = *stock;
    // Popup panels fade in over a scrim the app owns: the stock kit overlay is
    // too faint around a dialog, so every Root-hosted dialog gets this depth.
    theme.overlay = dialog_overlay(settings.is_dark);

    let blobs = generate_aurora_palette(
        settings.color,
        settings.blob_count as usize,
        settings.is_dark,
        settings.schema,
    );
    let base = aurora_base_color(settings.color, settings.is_dark);
    let accent = aurora_accent_color(settings.color, settings.is_dark);
    let hover = aurora_accent_hover_color(settings.color, settings.is_dark);
    let active = aurora_accent_active_color(settings.color, settings.is_dark);
    let on_accent = hsla(on_accent_color(accent));
    let base_h = hsla(base);
    let accent_h = hsla(accent);

    // Surfaces over the aurora backdrop: the fixed Iced panel palette,
    // not aurora-tinted cards. Only the backdrop and the title strip
    // carry the aurora base.
    theme.background = base_h;
    // Kit component surfaces (dialogs, sheets, accordions, menus) sit above the Root frame. In
    // Mica mode they keep the aurora base hue with a translucent background; Aurora stays opaque.
    if settings.is_mica() {
        theme.tokens.background = mica_component_token(base_h, settings.is_dark);
        theme.popover = base_h.opacity(mica_popover_alpha(settings.is_dark));
        theme.accordion = base_h.opacity(mica_component_alpha(settings.is_dark));
    } else {
        theme.tokens.background = ThemeToken::new(base_h, base_h.into());
    }
    theme.group_box = panel_bg();
    theme.sidebar = panel_bg();
    theme.status_bar = panel_bg();
    theme.tab_active = panel_bg();
    theme.tab_bar = base_h;
    theme.title_bar = base_h;
    theme.title_bar_border = base_h;
    theme.group_box_foreground = panel_text();
    theme.sidebar_foreground = panel_text();
    theme.sidebar_border = panel_border();
    theme.sidebar_accent = selected_bg();
    theme.sidebar_accent_foreground = panel_text();
    // Text selection is the 35% accent wash Iced gave its
    // editors, not the opaque selected-row slate: the selected
    // row supplies its own `selected_bg` background (RES-08,
    // #385).
    theme.selection = text_selection(accent);

    // Neutral hover/selected roles now read as the Iced slate fills.
    // This is the 8% row-hover wash, not the brand accent: viewer chrome
    // (selection outline, handles, rotate decor, gradient hover, inline
    // editor, inpaint marquee) reads `primary` (VW-03).
    theme.accent = row_hover();
    theme.accent_foreground = panel_text();

    // Button family: legacy panel::button_style (panel fill, lighter
    // hover/pressed, white text).
    theme.button = panel_bg();
    theme.button_hover = panel_hover();
    theme.button_active = panel_pressed();
    theme.button_foreground = panel_text();
    theme.secondary = panel_hover();
    theme.secondary_hover = panel_hover();
    theme.secondary_active = panel_pressed();
    theme.secondary_foreground = panel_text();
    theme.border = panel_border();

    // Table/list roles used by the home surface.
    theme.table = panel_bg();
    theme.table_head = header_bg();
    theme.table_head_foreground = panel_text();
    theme.table_hover = row_hover();
    theme.table_active = selected_bg();
    theme.table_active_border = panel_bg();
    theme.table_row_border = panel_bg();
    theme.table_even = panel_bg();
    theme.colors.list = panel_bg();
    theme.list_hover = row_hover();
    theme.list_active = selected_bg();
    theme.list_active_border = panel_bg();
    theme.list_head = header_bg();

    // Tab strip: inactive text keeps the legacy per-mode branch
    // (#dcdce1 dark / #28282d light) so it stays readable on the
    // near-white light strip; active is main text.
    theme.tab_foreground = hsla(if settings.is_dark {
        TAB_INACTIVE_RGBA
    } else {
        TAB_INACTIVE_LIGHT_RGBA
    });
    theme.tab_active_foreground = panel_text();

    // Brand accent family.
    theme.primary = accent_h;
    theme.primary_hover = hsla(hover);
    theme.primary_active = hsla(active);
    theme.primary_foreground = on_accent;
    theme.button_primary = accent_h;
    theme.button_primary_hover = hsla(hover);
    theme.button_primary_active = hsla(active);
    theme.button_primary_foreground = on_accent;
    theme.sidebar_primary = selected_bg();
    theme.sidebar_primary_foreground = panel_text();
    theme.link = accent_h;
    theme.link_hover = hsla(hover);
    theme.link_active = hsla(active);
    theme.ring = accent_h;
    theme.caret = accent_h;
    theme.progress_bar = accent_h;
    theme.slider_bar = accent_h;

    // Palette blobs as chart series colors.
    if let Some(first) = blobs.first() {
        theme.chart_1 = hsla(*first);
    }
    if let Some(second) = blobs.get(1) {
        theme.chart_2 = hsla(*second);
    }
    if let Some(third) = blobs.get(2) {
        theme.chart_3 = hsla(*third);
    }
    if let Some(fourth) = blobs.get(3) {
        theme.chart_4 = hsla(*fourth);
    }
    if let Some(fifth) = blobs.get(4) {
        theme.chart_5 = hsla(*fifth);
    }

    // Muted track + labels.
    theme.muted = hsla(aurora_track_color(base, settings.is_dark));
    theme.muted_foreground = hsla(aurora_label_color(settings.is_dark));

    // TH-05 (#438): Iced wrapped every scroll area in its styled
    // `scrollable`, so the bar was visible at rest (`ui/src/scroll.rs`).
    // The kit default only reveals it while scrolling, which left the
    // Home list/sidebar, the Settings body and the editor panels
    // disagreeing about the affordance. One shared mode keeps every
    // overlay bar visible whenever its viewport overflows.
    theme.scrollbar_mode = ScrollbarMode::Always;

    // Rem zoom anchor: the Root plugin copies this into the window rem
    // size, so every rem helper re-scales from this one value.
    theme.font_size = px(clamped_font_size(settings.ui_font_size) as f32);
}

/// Apply an explicit snapshot through `Theme::update` only. If the mode differs, `Theme::change`
/// loads the stock registered theme first and the aurora colors land in a second update (kit rule:
/// a mode load in the same closure would overwrite color edits). Returns the snapshot that was
/// applied.
pub fn sync_theme(cx: &mut App, settings: &AuroraSettings) -> AuroraSettings {
    // Mirror the material beside the theme: the Root surface plugin and the shell root read it,
    // while component surfaces continue to read their own `Theme` tokens.
    cx.set_global(WindowMaterial(settings.background_style.effective()));
    let desired_mode = settings.theme_mode();
    if Theme::global(cx).mode != desired_mode {
        Theme::change(desired_mode, None, cx);
    }
    Theme::update(cx, |theme| apply_aurora_theme(theme, settings));
    *settings
}

/// Read the settings store and apply it as the global theme. Called once at bootstrap before the
/// first view (replaces the P1-03 stub in `crate::bootstrap`, which now delegates here) and by the
/// settings observer whenever the snapshot changes.
pub fn sync_theme_from_settings(cx: &mut App) -> AuroraSettings {
    let settings = AuroraSettings::from_store();
    sync_theme(cx, &settings)
}

#[cfg(test)]
mod tests {
    // Explicit imports only: the parent module's gpui_kit glob would
    // bring GPUI's `test` macro into scope and shadow Rust's #[test],
    // recursing during expansion (kit lib.rs test-support note).
    use gpui_kit::component::Theme;
    use gpui_kit::component::scroll::Scrollbar;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Background, Context, Fill, InteractiveElement as _, IntoElement, Modifiers,
        ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
        TestAppContext, VisualTestContext, Window, WindowBackgroundAppearance, div, point, px,
        size, transparent_black,
    };

    use crate::theme::{
        AuroraSchema, AuroraSettings, FALLBACK_ACCENT_DARK, FALLBACK_ACCENT_LIGHT,
        INNER_CARD_BG_RGBA, INNER_CARD_BORDER_RGBA, INPUT_BG_RGBA, MICA_DARK_COMPONENT_ALPHA,
        MICA_LIGHT_COMPONENT_ALPHA, SurfaceMode, TAB_INACTIVE_LIGHT_RGBA, TAB_INACTIVE_RGBA,
        TEXT_LABEL, TEXT_SMALL, aurora_accent_color, aurora_accent_hover_color, aurora_base_color,
        aurora_label_color, clamped_font_size, color_to_hsv, design_rems, dialog_overlay,
        dialog_overlay_alpha, generate_aurora_palette, hsla, hsv_to_color, input_bg,
        mica_component_token, parse_hex_color, row_hover, surface_color, sync_theme,
        text_selection, window_background_appearance, window_material, window_surface_fill_for,
    };

    fn luminance(color: [u8; 4]) -> f32 {
        0.2126 * (color[0] as f32 / 255.0)
            + 0.7152 * (color[1] as f32 / 255.0)
            + 0.0722 * (color[2] as f32 / 255.0)
    }

    /// WCAG relative luminance for an opaque color.
    fn relative_luminance(color: [u8; 4]) -> f32 {
        let channel = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2])
    }

    /// WCAG contrast ratio between two opaque colors.
    fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
        let (a, b) = (relative_luminance(a), relative_luminance(b));
        let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn default_matches_legacy_aurora_config() {
        let settings = AuroraSettings::default();
        assert_eq!(settings.color, [0x3b, 0x06, 0x00, 255]);
        assert_eq!(settings.blob_count, 2);
        assert!(settings.is_dark);
        assert_eq!(settings.schema, AuroraSchema::Analogous);
        assert_eq!(settings.ui_font_size, 12);
    }

    /// The dialog scrim is the app's depth, not the kit stock 20%/5%: popups must dim the
    /// non-panel area in both modes, and the splash/export overlays keep their own 45%.
    #[test]
    fn dialog_scrim_pins_the_app_depth() {
        assert_eq!(dialog_overlay_alpha(true), 89, "35% black dark-mode scrim");
        assert_eq!(
            dialog_overlay_alpha(false),
            31,
            "12% black light-mode scrim"
        );
        assert!((dialog_overlay(true).a - 89.0 / 255.0).abs() < 0.005);
        assert!((dialog_overlay(false).a - 31.0 / 255.0).abs() < 0.005);
    }

    /// Acceptance (ON-04, #350): the inner card keeps the legacy 6% white fill and 8% white
    /// border/rule (ui/src/onboarding.rs:20-21,44-54).
    #[test]
    fn inner_card_tokens_match_legacy_alphas() {
        assert_eq!(
            INNER_CARD_BG_RGBA,
            [255, 255, 255, 15],
            "6% white card fill"
        );
        assert_eq!(
            INNER_CARD_BORDER_RGBA,
            [255, 255, 255, 20],
            "8% white card border and heading rule"
        );
    }

    /// TH-04: the segmented pill's well keeps Iced's `INPUT_BG` (#141419) on top of the #32323e
    /// group border.
    #[test]
    fn segmented_group_tokens_match_legacy_input_well() {
        assert_eq!(INPUT_BG_RGBA, [20, 20, 25, 255]);
        assert_eq!(input_bg(), hsla([20, 20, 25, 255]));
    }

    #[test]
    fn design_rems_reproduce_legacy_scale() {
        // Iced `scale::s(base) = base * font_size / 12`; a design rem
        // is `base / 12` and one rem is the base font in px.
        for rem in [12.0f32, 14.0, 18.0, 24.0] {
            for base in [9.0f32, 10.0, 11.0, 12.0, 13.0, 22.0] {
                let scaled = design_rems(base).0 * rem;
                assert!(
                    (scaled - base * rem / 12.0).abs() < 1e-4,
                    "base {base} at rem {rem}: {scaled}"
                );
            }
            assert_eq!(design_rems(12.0).0, 1.0);
        }
    }

    /// TH-03: the app's label/small roles are Iced's design sizes, not the kit's Tailwind ratios.
    /// At the 12pt base they are 11px and 10px; the kit helpers would be 10.5px and 9px.
    #[test]
    fn iced_type_roles_match_legacy_label_and_small_sizes() {
        for rem in [12.0f32, 14.0, 18.0, 24.0] {
            let label = TEXT_LABEL.0 * rem;
            let small = TEXT_SMALL.0 * rem;
            assert!(
                (label - 11.0 * rem / 12.0).abs() < 1e-4,
                "label at rem {rem}: {label}"
            );
            assert!(
                (small - 10.0 * rem / 12.0).abs() < 1e-4,
                "small at rem {rem}: {small}"
            );
        }
    }

    struct TypeRoleProbe;

    impl gpui_kit::Render for TypeRoleProbe {
        fn render(
            &mut self,
            _window: &mut gpui_kit::Window,
            _cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            div().child(
                div()
                    .debug_selector(|| "th03-type-label".to_string())
                    .text_size(TEXT_LABEL)
                    .child("Section label"),
            )
        }
    }

    /// TH-03 interaction gate: a label painted with the Iced role has a line box at the 12pt base
    /// and doubles with the 24pt zoom, proving the role stays on the rem anchor rather than a
    /// literal px.
    #[gpui_kit::test]
    fn iced_type_role_renders_at_default_and_tracks_zoom(cx: &mut TestAppContext) {
        cx.update(crate::init_app);
        let (_view, vcx) = cx.add_window_view(|_window, _cx| TypeRoleProbe);
        let height_at = |vcx: &mut VisualTestContext, rem: f32| {
            vcx.update(|window, _cx| window.set_rem_size(px(rem)));
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
            f32::from(
                vcx.debug_bounds("th03-type-label")
                    .expect("type-role label is drawn")
                    .size
                    .height,
            )
        };
        let base = height_at(vcx, 12.0);
        let zoomed = height_at(vcx, 24.0);
        assert!(base > 0.0, "label has a line box: {base}");
        assert!(
            (zoomed / base - 2.0).abs() < 0.05,
            "24px base font should double the label box: {zoomed} vs {base}"
        );
    }

    #[test]
    fn font_size_clamps_to_legacy_range() {
        assert_eq!(clamped_font_size(0), 8);
        assert_eq!(clamped_font_size(14), 14);
        assert_eq!(clamped_font_size(18), 18);
        assert_eq!(clamped_font_size(24), 24);
        assert_eq!(clamped_font_size(99), 30);
    }

    #[test]
    fn hex_parse_round_trips_and_rejects_malformed() {
        assert_eq!(parse_hex_color("#3b0600"), Some([0x3b, 0x06, 0x00, 255]));
        assert_eq!(parse_hex_color("3B060080"), Some([0x3b, 0x06, 0x00, 0x80]));
        assert_eq!(parse_hex_color("#xyz"), None);
        assert_eq!(parse_hex_color(""), None);
        assert_eq!(parse_hex_color("#12345g"), None);
    }

    #[test]
    fn hsv_round_trip_matches_legacy() {
        let color = [59, 6, 0, 255];
        let (h, s, v) = color_to_hsv(color);
        assert_eq!(hsv_to_color(h, s, v), color);
        // Achromatic reports hue -1 like the legacy conversion.
        let (h, s, _) = color_to_hsv([128, 128, 128, 255]);
        assert_eq!(h, -1);
        assert_eq!(s, 0);
    }

    #[test]
    fn palette_count_schema_offsets_and_dark_clamp() {
        let main = [0x3b, 0x06, 0x00, 255];
        for count in 1..=5 {
            let blobs = generate_aurora_palette(main, count, true, AuroraSchema::Analogous);
            assert_eq!(blobs.len(), count);
        }
        // Schema offsets differ (legacy test).
        let other = [100, 50, 200, 255];
        let vibrant = generate_aurora_palette(other, 3, false, AuroraSchema::Vibrant);
        let contrast = generate_aurora_palette(other, 3, false, AuroraSchema::Contrast);
        let (h_vibrant, _, _) = color_to_hsv(vibrant[1]);
        let (h_contrast, _, _) = color_to_hsv(contrast[1]);
        assert_ne!(h_vibrant, h_contrast);
        // Dark-mode blobs keep value at or below the legacy 115 cap.
        for blob in generate_aurora_palette(other, 5, true, AuroraSchema::Neon) {
            let (_, _, v) = color_to_hsv(blob);
            assert!(v <= 115, "dark blob value {v} exceeds legacy cap");
        }
    }

    #[test]
    fn accent_preserves_hue_and_falls_back_when_achromatic() {
        let main = [59, 6, 0, 255];
        let (h_before, _, _) = color_to_hsv(main);
        let (h_after, _, _) = color_to_hsv(aurora_accent_color(main, true));
        // Legacy asserted exact hue equality on float colors; the
        // byte-domain port quantizes to 8-bit channels, which can
        // shift the recovered hue by one degree (5 vs 6 here). The
        // derivation keeps the hue sector; assert within that bound
        // (circularly) instead of exact equality.
        let diff = (h_before - h_after).abs();
        assert!(
            diff <= 1 || diff >= 359,
            "hue drifted {h_before} -> {h_after}"
        );

        let grey = [128, 128, 128, 255];
        assert_eq!(aurora_accent_color(grey, true), FALLBACK_ACCENT_DARK);
        assert_eq!(aurora_accent_color(grey, false), FALLBACK_ACCENT_LIGHT);
    }

    #[test]
    fn light_accent_and_base_are_darker_and_paler_than_dark() {
        let main = [100, 50, 200, 255];
        let dark_accent = aurora_accent_color(main, true);
        let light_accent = aurora_accent_color(main, false);
        assert!(luminance(light_accent) < luminance(dark_accent));

        // Dark base dims toward black; light base washes toward white.
        assert!(luminance(aurora_base_color(main, true)) < 0.2);
        assert!(luminance(aurora_base_color(main, false)) > 0.7);

        // Hover: lighter than accent in dark, darker in light.
        assert!(luminance(aurora_accent_hover_color(main, true)) > luminance(dark_accent));
        assert!(luminance(aurora_accent_hover_color(main, false)) < luminance(light_accent));
    }

    #[test]
    fn mica_surfaces_keep_their_hue_with_reduced_alpha() {
        // A panel byte fixture: legacy 70% slate.
        let rgba = [34, 36, 44, 178];
        let aurora = surface_color(rgba, SurfaceMode::Aurora);
        assert_eq!(aurora, hsla(rgba));

        let dark = surface_color(rgba, SurfaceMode::MicaDark);
        assert_eq!(
            (dark.h, dark.s, dark.l),
            (aurora.h, aurora.s, aurora.l),
            "Mica changes only the surface alpha"
        );
        assert!(
            dark.a < aurora.a * 0.75,
            "dark Mica panels are clearly more transparent: {} vs {}",
            dark.a,
            aurora.a
        );

        let light = surface_color(rgba, SurfaceMode::MicaLight);
        assert_eq!((light.h, light.s, light.l), (aurora.h, aurora.s, aurora.l));
        assert!(
            light.a < aurora.a && light.a > dark.a,
            "light Mica keeps more body for contrast: {} between {} and {}",
            light.a,
            dark.a,
            aurora.a
        );
        assert!(
            (light.a - aurora.a * 7.0 / 8.0).abs() < 0.005,
            "light Mica scales to 7/8 alpha: {}",
            light.a
        );

        let base = hsla([12, 20, 40, 255]);
        let dark_component = mica_component_token(base, true);
        assert_eq!(dark_component.color, base, "the semantic base stays opaque");
        assert_eq!(
            dark_component.background,
            Background::from(base.opacity(MICA_DARK_COMPONENT_ALPHA)),
            "dark dialogs/sheets read the more transparent component surface"
        );
        let light_component = mica_component_token(base, false);
        assert_eq!(
            light_component.background,
            Background::from(base.opacity(MICA_LIGHT_COMPONENT_ALPHA)),
            "light dialogs/sheets keep more body"
        );
    }

    #[test]
    fn window_surface_is_transparent_only_for_supported_mica() {
        use easyscanlate_settings::BackgroundStyle;

        let base = hsla([12, 20, 40, 255]);
        assert_eq!(
            window_surface_fill_for(base, BackgroundStyle::Aurora),
            Fill::from(base)
        );

        let mica = window_surface_fill_for(base, BackgroundStyle::Mica);
        if cfg!(windows) {
            assert_eq!(
                mica,
                Fill::from(transparent_black()),
                "Mica leaves the Root surface transparent"
            );
        } else {
            assert_eq!(
                mica,
                Fill::from(base),
                "off Windows Mica falls back to the opaque aurora base"
            );
        }
    }

    #[gpui_kit::test]
    fn sync_theme_mirrors_the_window_material(cx: &mut TestAppContext) {
        use easyscanlate_settings::BackgroundStyle;

        cx.update(|cx| gpui_kit::init(cx));
        let aurora = AuroraSettings {
            background_style: BackgroundStyle::Aurora,
            ..AuroraSettings::default()
        };
        let mica = AuroraSettings {
            background_style: BackgroundStyle::Mica,
            ..aurora
        };
        cx.update(|cx| {
            sync_theme(cx, &aurora);
            assert_eq!(window_material(cx), BackgroundStyle::Aurora);
            sync_theme(cx, &mica);
            let expected = if cfg!(windows) {
                BackgroundStyle::Mica
            } else {
                BackgroundStyle::Aurora
            };
            assert_eq!(window_material(cx), expected);
            // Restore the thread-local palette for the rest of this thread's work.
            sync_theme(cx, &aurora);
        });
    }

    #[test]
    fn mica_window_composition_is_windows_only() {
        use easyscanlate_settings::BackgroundStyle;

        let expected = if cfg!(windows) {
            WindowBackgroundAppearance::MicaBackdrop
        } else {
            WindowBackgroundAppearance::Opaque
        };
        assert_eq!(
            window_background_appearance(BackgroundStyle::Mica),
            expected
        );
        assert_eq!(
            window_background_appearance(BackgroundStyle::Aurora),
            WindowBackgroundAppearance::Opaque
        );
    }

    #[gpui_kit::test]
    fn theme_sync_applies_aurora_tokens_and_rem_zoom(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::init(cx));

        // (ui_font_size, is_dark): the three acceptance zoom sizes.
        for (size, is_dark) in [(14u32, true), (18u32, true), (24u32, false)] {
            let settings = AuroraSettings {
                color: [0x3b, 0x06, 0x00, 255],
                blob_count: 2,
                is_dark,
                schema: AuroraSchema::Analogous,
                background_style: easyscanlate_settings::BackgroundStyle::Aurora,
                ui_font_size: size,
            };
            cx.update(|cx| {
                sync_theme(cx, &settings);
                let theme = Theme::global(cx);

                // Rem zoom: font_size is the anchor the Root plugin
                // copies into window.rem_size() (coding-guides), and
                // the semantic typography token derives from it.
                assert_eq!(theme.font_size, px(size as f32));
                assert_eq!(theme.semantic_tokens().typography.md.size, px(size as f32));

                assert_eq!(theme.mode, settings.theme_mode());
                assert_eq!(
                    theme.background,
                    hsla(aurora_base_color(settings.color, is_dark))
                );
                // TH-02: inactive tab text keeps Iced's per-mode
                // branch. The light title strip is near-white, so
                // the dark-mode gray would be ≈1.1:1 there; assert
                // the token and the contrast on the strip.
                let tab_inactive = if is_dark {
                    TAB_INACTIVE_RGBA
                } else {
                    TAB_INACTIVE_LIGHT_RGBA
                };
                assert_eq!(theme.tab_foreground, hsla(tab_inactive));
                let base = aurora_base_color(settings.color, is_dark);
                assert!(
                    contrast_ratio(tab_inactive, base) >= 4.5,
                    "inactive tab contrast {:.2}:1 in {} mode",
                    contrast_ratio(tab_inactive, base),
                    if is_dark { "dark" } else { "light" }
                );
                let accent_bytes = aurora_accent_color(settings.color, is_dark);
                let accent = hsla(accent_bytes);
                assert_eq!(theme.primary, accent);
                assert_eq!(theme.progress_bar, accent);
                // RES-08: text selection is the 35% accent wash
                // Iced gave its editors (accent_translucent(0.35)),
                // not the opaque selected-row slate.
                assert_eq!(theme.selection, text_selection(accent_bytes));
                assert!(
                    (theme.selection.a - 0.35).abs() < 0.01,
                    "text selection is a 35% accent wash: {}",
                    theme.selection.a
                );
                // VW-03: `accent` is the 8% row-hover wash, not the
                // brand accent, so viewer chrome (selection outline,
                // handles, rotate decor, gradient hover, inline
                // editor, inpaint marquee) reads `primary`. The two
                // roles must stay distinct.
                assert_eq!(theme.accent, row_hover());
                assert_ne!(
                    theme.accent, accent,
                    "the hover wash must never stand in for the brand accent"
                );
                assert_eq!(theme.muted_foreground, hsla(aurora_label_color(is_dark)));
                // Theme::update reconciled colors into tokens.
                assert_eq!(theme.tokens.primary.color, accent);
                assert_eq!(theme.tokens.background.color, theme.background);
            });
        }
    }

    /// TH-05 fixture: an overflowing viewport with the shared kit scrollbar overlaid exactly like
    /// the Home list, Settings body and editor panels.
    const SCROLL_VIEWPORT_SELECTOR: &str = "th05-scroll-viewport";

    struct ScrollHost {
        scroll: ScrollHandle,
    }

    impl Render for ScrollHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("th05-scroll-viewport")
                        .debug_selector(|| SCROLL_VIEWPORT_SELECTOR.to_string())
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(div().h(px(2_400.)).w_full()),
                )
                .child(Scrollbar::vertical(&self.scroll))
        }
    }

    /// TH-05 visual gate (#438): Iced's styled scrollable kept its bar visible at rest, so the
    /// affordance looked the same on Home, Settings and the editor panels. The shared mode is
    /// Always, and an overflowing viewport therefore answers a track press before any scroll event
    /// (Scrolling/Hover modes only register it after activity).
    #[gpui_kit::test]
    fn scrollbar_is_visible_and_clickable_at_rest(cx: &mut TestAppContext) {
        cx.update(crate::init_app);
        cx.update(|cx| {
            assert_eq!(
                gpui_kit::base::Theme::global(cx).scrollbar.mode(),
                gpui_kit::base::ScrollbarMode::Always,
                "the synced theme must keep scrollbars visible at rest"
            );
        });

        // Both appearances keep the shared mode; a settings sync
        // reloads the stock theme before the aurora update.
        for is_dark in [true, false] {
            let settings = AuroraSettings {
                color: [0x3b, 0x06, 0x00, 255],
                blob_count: 2,
                is_dark,
                schema: AuroraSchema::Analogous,
                background_style: easyscanlate_settings::BackgroundStyle::Aurora,
                ui_font_size: 12,
            };
            cx.update(|cx| {
                sync_theme(cx, &settings);
                assert_eq!(
                    gpui_kit::base::Theme::global(cx).scrollbar.mode(),
                    gpui_kit::base::ScrollbarMode::Always,
                    "{} sync must keep the bar visible",
                    if is_dark { "dark" } else { "light" }
                );
            });
        }

        // Return to the default dark appearance before the fixture.
        cx.update(|cx| {
            sync_theme(cx, &AuroraSettings::default());
        });

        let (host, mut vcx) = cx.add_window_view(|_window, _cx| ScrollHost {
            scroll: ScrollHandle::new(),
        });
        vcx.simulate_resize(size(px(240.), px(160.)));
        for _ in 0..2 {
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
        }

        let viewport = vcx
            .debug_bounds(SCROLL_VIEWPORT_SELECTOR)
            .expect("the scroll viewport is drawn");
        assert!(
            host.read_with(&*vcx, |host, _cx| host.scroll.max_offset().y) > px(0.),
            "the TH-05 fixture must overflow its viewport"
        );

        // A press on the track only reaches the scroll viewport when
        // the bar is painted at rest.
        vcx.simulate_click(
            point(viewport.right() - px(8.), viewport.center().y),
            Modifiers::default(),
        );
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        let offset = host.read_with(&*vcx, |host, _cx| host.scroll.offset().y);
        assert!(
            offset < px(0.),
            "a track press must scroll the viewport at rest, got {offset:?}"
        );
    }
}
