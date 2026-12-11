use serde::{Deserialize, Serialize};

/// Per-entry text alignment mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextAlign {
    /// Manhwa-style bubble text: lines follow the ellipse chords of the box.
    Circular,
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub const LABELS: [&'static str; 4] = ["Circular", "Left", "Center", "Right"];

    pub fn label(self) -> &'static str {
        match self {
            TextAlign::Circular => "Circular",
            TextAlign::Left => "Left",
            TextAlign::Center => "Center",
            TextAlign::Right => "Right",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "Left" => TextAlign::Left,
            "Center" => TextAlign::Center,
            "Right" => TextAlign::Right,
            _ => TextAlign::Circular,
        }
    }
}

/// Direction of the two-color text gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextGradientDir {
    TopToBottom,
    BottomToTop,
    TopLeftToBottomRight,
    BottomRightToTopLeft,
    TopRightToBottomLeft,
    BottomLeftToTopRight,
    LeftToRight,
    RightToLeft,
}

impl TextGradientDir {
    pub const LABELS: [&'static str; 8] = [
        "Top → Bottom",
        "Bottom → Top",
        "Top-Left → Bottom-Right",
        "Bottom-Right → Top-Left",
        "Top-Right → Bottom-Left",
        "Bottom-Left → Top-Right",
        "Left → Right",
        "Right → Left",
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextGradientDir::TopToBottom => "Top → Bottom",
            TextGradientDir::BottomToTop => "Bottom → Top",
            TextGradientDir::TopLeftToBottomRight => "Top-Left → Bottom-Right",
            TextGradientDir::BottomRightToTopLeft => "Bottom-Right → Top-Left",
            TextGradientDir::TopRightToBottomLeft => "Top-Right → Bottom-Left",
            TextGradientDir::BottomLeftToTopRight => "Bottom-Left → Top-Right",
            TextGradientDir::LeftToRight => "Left → Right",
            TextGradientDir::RightToLeft => "Right → Left",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "Bottom → Top" => TextGradientDir::BottomToTop,
            "Top-Left → Bottom-Right" => TextGradientDir::TopLeftToBottomRight,
            "Bottom-Right → Top-Left" => TextGradientDir::BottomRightToTopLeft,
            "Top-Right → Bottom-Left" => TextGradientDir::TopRightToBottomLeft,
            "Bottom-Left → Top-Right" => TextGradientDir::BottomLeftToTopRight,
            "Left → Right" => TextGradientDir::LeftToRight,
            "Right → Left" => TextGradientDir::RightToLeft,
            _ => TextGradientDir::TopToBottom,
        }
    }
}

/// Bundled font families shipped with the app (embedded at compile time via
/// `include_bytes!` in the binary — no system install required, see
/// `src/main.rs` and `src/app.rs` merging).
pub const ANIME_ACE_FAMILY: &str = "Anime Ace";
pub const AUGIE_FAMILY: &str = "augie";
pub const FUZZY_BUBBLES_FAMILY: &str = "Fuzzy Bubbles";
pub const KOMIKA_BOO_FAMILY: &str = "Komika Boo";
pub const KOMIKA_HAND_FAMILY: &str = "Komika Hand";
pub const KOMIKA_JAM_FAMILY: &str = "Komika Jam";
pub const KOMIKA_SLICK_FAMILY: &str = "Komika Slick";
pub const KOMIKA_SLIM_FAMILY: &str = "Komika Slim";
pub const NANUM_PEN_FAMILY: &str = "Nanum Pen";
/// The default font family for new entries/presets. Always bundled.
pub const DEFAULT_FONT_FAMILY: &str = ANIME_ACE_FAMILY;
/// All families that are bundled in the binary (no install needed).
pub const BUNDLED_FONTS: &[&str] = &[
    ANIME_ACE_FAMILY,
    NANUM_PEN_FAMILY,
    AUGIE_FAMILY,
    FUZZY_BUBBLES_FAMILY,
    KOMIKA_BOO_FAMILY,
    KOMIKA_HAND_FAMILY,
    KOMIKA_JAM_FAMILY,
    KOMIKA_SLICK_FAMILY,
    KOMIKA_SLIM_FAMILY,
];

/// Caps transform applied to the entry text before layout and rendering.
/// `SmallCaps` is a legacy value that renders as uppercase (same as
/// `AllCaps`); it is kept only so old projects/MMTL files still load with
/// unchanged visuals and is no longer offered in the styling panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CapsMode {
    #[default]
    None,
    AllCaps,
    SmallCaps,
    TitleCase,
}

impl CapsMode {
    pub fn label(self) -> &'static str {
        match self {
            CapsMode::None => "None",
            CapsMode::AllCaps => "AllCaps",
            CapsMode::SmallCaps => "SmallCaps",
            CapsMode::TitleCase => "TitleCase",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "AllCaps" => CapsMode::AllCaps,
            "TitleCase" => CapsMode::TitleCase,
            // Legacy panel value: rendered as uppercase, so preserve visuals.
            "SmallCaps" => CapsMode::AllCaps,
            _ => CapsMode::None,
        }
    }
}

/// Capitalizes the first letter of each whitespace-separated word and
/// lowercases the rest, preserving the original whitespace.
pub fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut new_word = true;
    for c in text.chars() {
        if c.is_whitespace() {
            out.push(c);
            new_word = true;
        } else if new_word {
            for u in c.to_uppercase() {
                out.push(u);
            }
            new_word = false;
        } else {
            for l in c.to_lowercase() {
                out.push(l);
            }
        }
    }
    out
}

/// Applies the caps transform to display/measure text.
pub fn apply_caps(text: &str, caps: CapsMode) -> String {
    match caps {
        CapsMode::None => text.to_string(),
        CapsMode::AllCaps | CapsMode::SmallCaps => text.to_uppercase(),
        CapsMode::TitleCase => title_case(text),
    }
}

fn default_line_height() -> f32 {
    1.2
}

fn default_letter_spacing() -> f32 {
    0.0
}

fn default_auto_size() -> bool {
    true
}

fn default_gradient_angle() -> f32 {
    180.0
}

fn default_shadow_angle() -> f32 {
    135.0
}

fn default_shadow_color() -> [u8; 4] {
    [0, 0, 0, 191]
}

fn default_opaque_black() -> [u8; 4] {
    [0, 0, 0, 255]
}

/// Parses a hex color string into plain RGBA bytes (the domain color
/// representation used by [`EntryStyle`] and the settings color library).
///
/// Accepts the short and long forms plus the styling panel's `"None"`
/// (fully transparent) sentinel. Trims whitespace, strips an optional
/// leading `#`, case-insensitive. Accepted digit lengths: `3`
/// (`RGB` -> `RRGGBB`), `4` (`RGBA`), `6` (`RRGGBB`), `8` (`RRGGBBAA`).
/// Short forms expand each nibble (e.g. `"f80"` -> `[255, 136, 0]`).
/// Missing alpha defaults to `255`. Returns `None` for any other length,
/// non-hex digits, or an empty string. `"None"`/`"none"` (any case)
/// yields `[0, 0, 0, 0]`; for strict hex-only checks see
/// [`is_valid_hex_input`], which accepts `"None"` too.
///
/// Toolkit-free: callers in a UI crate map the returned bytes to their
/// own color type (e.g. an Iced or GPUI color) at that crate's boundary.
pub fn parse_hex_rgba(s: &str) -> Option<[u8; 4]> {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some([0, 0, 0, 0]);
    }
    let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if s.is_empty() {
        return None;
    }
    parse_hex_digits(s)
}

/// Formats RGBA bytes as the canonical hex label: `"None"` for fully
/// transparent (`a == 0`, the styling panel's transparent sentinel),
/// `"#RRGGBB"` (uppercase) for opaque colors, otherwise `"#RRGGBBAA"`.
pub fn format_hex_rgba(rgba: [u8; 4]) -> String {
    let [r, g, b, a] = rgba;
    if a == 0 {
        "None".to_string()
    } else if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// Returns `true` if `s` (with optional `#` and surrounding whitespace)
/// is a valid hex color or `"None"`. Used to decide when a typed hex
/// buffer can be live-applied.
pub fn is_valid_hex_input(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return true;
    }
    let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
    parse_hex_digits(s).is_some()
}

/// Parses hex digits (already stripped of `#`) into RGBA bytes.
fn parse_hex_digits(s: &str) -> Option<[u8; 4]> {
    let digits: Vec<char> = s.chars().collect();
    let expand = matches!(digits.len(), 3 | 4);
    if !matches!(digits.len(), 3 | 4 | 6 | 8) || !digits.iter().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |c: char| c.to_digit(16).unwrap_or(0) as u8;
    let byte = |hi: char, lo: char| (nibble(hi) << 4) | nibble(lo);
    let (r, g, b) = if expand {
        (
            byte(digits[0], digits[0]),
            byte(digits[1], digits[1]),
            byte(digits[2], digits[2]),
        )
    } else {
        (
            byte(digits[0], digits[1]),
            byte(digits[2], digits[3]),
            byte(digits[4], digits[5]),
        )
    };
    let a = match digits.len() {
        3 | 6 => 255,
        4 => byte(digits[3], digits[3]),
        _ => byte(digits[6], digits[7]),
    };
    Some([r, g, b, a])
}

/// Display labels for the featured / all-fonts sections of a font
/// selection list. Plain `&'static str` domain constants; a UI layer
/// wraps them in its retained-text type when rendering.
pub const FEATURED_FONTS_LABEL: &str = "Featured";
pub const ALL_FONTS_LABEL: &str = "All fonts";

/// Split `installed` (the sorted, deduped union of system + bundled families)
/// into `(featured, rest)` index lists for a font selection list.
///
/// - `featured` holds indices into `installed` in the curated
///   [`BUNDLED_FONTS`] order, matched case-insensitively; bundled names
///   missing from `installed` are skipped. Indices refer to the caller's
///   slice, so names can be borrowed from it while the caller holds it.
/// - `rest` holds the remaining indices in `installed` order (the "All
///   fonts" section is deduped against Featured).
pub fn partition_featured_fonts(installed: &[String]) -> (Vec<usize>, Vec<usize>) {
    let mut featured = Vec::with_capacity(BUNDLED_FONTS.len());
    for bundled in BUNDLED_FONTS {
        if let Some(index) = installed
            .iter()
            .position(|n| n.eq_ignore_ascii_case(bundled))
        {
            featured.push(index);
        }
    }
    let rest: Vec<usize> = installed
        .iter()
        .enumerate()
        .filter(|(_, n)| !BUNDLED_FONTS.iter().any(|b| n.eq_ignore_ascii_case(b)))
        .map(|(index, _)| index)
        .collect();
    (featured, rest)
}

/// Per-entry rendering style for the text overlay and future image export.
///
/// Stored as a per-entry map inside [`Project`] (`Project::styles`), **shared
/// by every profile** — not a per-profile delta. `Default` is the fallback
/// when no override is stored. The `Profile` delta only holds translated text.
///
/// [`Profile`]: crate::Profile
/// [`Project`]: crate::Project
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryStyle {
    /// Fixed text size in image pixels; used only when `auto_size` is false.
    /// When `auto_size` is true the overlay fits the text to its box.
    pub font_size: f32,
    /// Fit the text to its box automatically (default true). When false,
    /// `font_size` is used verbatim.
    #[serde(default = "default_auto_size")]
    pub auto_size: bool,
    /// Relative line-height multiplier (e.g. 1.2); default 1.2.
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    /// Extra space between glyphs in image pixels; default 0.0.
    #[serde(default = "default_letter_spacing")]
    pub letter_spacing: f32,
    /// Caps transform applied before layout/rendering; default None.
    #[serde(default)]
    pub caps: CapsMode,
    pub bold: bool,
    pub italic: bool,
    /// RGBA.
    pub text_color: [u8; 4],
    /// RGBA.
    pub stroke_color: [u8; 4],
    /// Stroke thickness in image pixels; `0` disables the stroke.
    pub stroke_width: f32,
    /// RGBA.
    pub bg_color: [u8; 4],
    /// Corner radius of the background in image pixels.
    pub bg_radius: f32,
    /// Installed font family name for this entry's text; `None` = the app's
    /// default overlay font.
    pub font_family: Option<String>,
    /// How the text is laid out inside its box.
    pub text_align: TextAlign,
    /// When true, the text fill is a two-color gradient instead of
    /// `text_color`.
    pub text_gradient: bool,
    /// RGBA; gradient start color, used when `text_gradient`.
    pub gradient_a: [u8; 4],
    /// RGBA; gradient end color, used when `text_gradient`.
    pub gradient_b: [u8; 4],
    /// Gradient direction, used when `text_gradient`.
    pub gradient_dir: TextGradientDir,
    /// Gradient angle in degrees (`0..360`, color convention: `0` =
    /// bottom→top, `90` = left→right, `180` = top→bottom). New code reads
    /// this; `gradient_dir` stays for back-compat until the MMTL migration
    /// is wired.
    #[serde(default = "default_gradient_angle")]
    pub gradient_angle: f32,
    /// When true, the stroke is a two-color gradient instead of
    /// `stroke_color`.
    #[serde(default)]
    pub stroke_gradient: bool,
    /// RGBA; stroke gradient start color, used when `stroke_gradient`.
    #[serde(default = "default_opaque_black")]
    pub stroke_gradient_a: [u8; 4],
    /// RGBA; stroke gradient end color, used when `stroke_gradient`.
    #[serde(default = "default_opaque_black")]
    pub stroke_gradient_b: [u8; 4],
    /// Stroke gradient angle in degrees (same convention as
    /// `gradient_angle`).
    #[serde(default = "default_gradient_angle")]
    pub stroke_gradient_angle: f32,
    /// When true, the background is a two-color gradient instead of
    /// `bg_color`.
    #[serde(default)]
    pub bg_gradient: bool,
    /// RGBA; background gradient start color, used when `bg_gradient`.
    #[serde(default = "default_opaque_black")]
    pub bg_gradient_a: [u8; 4],
    /// RGBA; background gradient end color, used when `bg_gradient`.
    #[serde(default = "default_opaque_black")]
    pub bg_gradient_b: [u8; 4],
    /// Background gradient angle in degrees (same convention as
    /// `gradient_angle`).
    #[serde(default = "default_gradient_angle")]
    pub bg_gradient_angle: f32,
    /// Drop shadow toggle; default false (no shadow is drawn).
    #[serde(default)]
    pub shadow_enabled: bool,
    /// RGBA shadow color (alpha = opacity); default black at 75%.
    #[serde(default = "default_shadow_color")]
    pub shadow_color: [u8; 4],
    /// Shadow direction in degrees (same convention as `gradient_angle`:
    /// `0` = bottom→top, `90` = left→right); default `135.0` (down-right).
    #[serde(default = "default_shadow_angle")]
    pub shadow_angle: f32,
    /// Shadow offset distance in image pixels; `0` with no feather disables
    /// the shadow, with feather it glows around the glyph (Photoshop
    /// distance-0 behavior).
    #[serde(default)]
    pub shadow_distance: f32,
    /// Shadow feather/blur radius in image pixels; `0` = hard shadow.
    #[serde(default)]
    pub shadow_blur: f32,
}

impl Default for EntryStyle {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            auto_size: true,
            line_height: 1.2,
            letter_spacing: 0.0,
            caps: CapsMode::None,
            bold: false,
            italic: false,
            text_color: [0, 0, 0, 255],
            stroke_color: [0, 0, 0, 255],
            stroke_width: 0.0,
            bg_color: [255, 255, 255, 255],
            bg_radius: 0.0,
            font_family: Some(DEFAULT_FONT_FAMILY.to_string()),
            text_align: TextAlign::Circular,
            text_gradient: false,
            gradient_a: [0, 0, 0, 255],
            gradient_b: [0, 0, 0, 255],
            gradient_dir: TextGradientDir::TopToBottom,
            gradient_angle: 180.0,
            stroke_gradient: false,
            stroke_gradient_a: [0, 0, 0, 255],
            stroke_gradient_b: [0, 0, 0, 255],
            stroke_gradient_angle: 180.0,
            bg_gradient: false,
            bg_gradient_a: [0, 0, 0, 255],
            bg_gradient_b: [0, 0, 0, 255],
            bg_gradient_angle: 180.0,
            shadow_enabled: false,
            shadow_color: [0, 0, 0, 191],
            shadow_angle: 135.0,
            shadow_distance: 0.0,
            shadow_blur: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_round_trips_all_fields() {
        let style = EntryStyle::default();
        assert_eq!(style.bold, false);
        assert_eq!(style.italic, false);
        assert_eq!(style.font_size, 14.0);
        assert!(style.auto_size);
        assert_eq!(style.line_height, 1.2);
        assert_eq!(style.letter_spacing, 0.0);
        assert_eq!(style.caps, CapsMode::None);
        assert_eq!(style.stroke_color, [0, 0, 0, 255]);
        assert_eq!(style.stroke_width, 0.0);
        assert_eq!(style.bg_radius, 0.0);
        assert_eq!(style.font_family.as_deref(), Some(DEFAULT_FONT_FAMILY));
        assert_eq!(style.text_align, TextAlign::Circular);
        assert!(!style.text_gradient);
        assert!(!style.shadow_enabled);
        assert_eq!(style.shadow_color, [0, 0, 0, 191]);
        assert_eq!(style.shadow_angle, 135.0);
        assert_eq!(style.shadow_distance, 0.0);
        assert_eq!(style.shadow_blur, 0.0);
    }

    #[test]
    fn bundled_fonts_default_to_anime_ace() {
        assert_eq!(DEFAULT_FONT_FAMILY, ANIME_ACE_FAMILY);
        assert!(BUNDLED_FONTS.contains(&ANIME_ACE_FAMILY));
        assert!(BUNDLED_FONTS.contains(&AUGIE_FAMILY));
        assert!(BUNDLED_FONTS.contains(&FUZZY_BUBBLES_FAMILY));
        assert!(BUNDLED_FONTS.contains(&KOMIKA_BOO_FAMILY));
        assert!(BUNDLED_FONTS.contains(&KOMIKA_HAND_FAMILY));
        assert!(BUNDLED_FONTS.contains(&KOMIKA_JAM_FAMILY));
        assert!(BUNDLED_FONTS.contains(&KOMIKA_SLICK_FAMILY));
        assert!(BUNDLED_FONTS.contains(&KOMIKA_SLIM_FAMILY));
        assert!(BUNDLED_FONTS.contains(&NANUM_PEN_FAMILY));
        let style = EntryStyle::default();
        assert_eq!(style.font_family.as_deref(), Some(ANIME_ACE_FAMILY));
    }

    #[test]
    fn text_align_labels_round_trip() {
        for label in TextAlign::LABELS {
            assert_eq!(TextAlign::from_label(label).label(), label);
        }
    }

    #[test]
    fn gradient_dir_labels_round_trip() {
        for label in TextGradientDir::LABELS {
            assert_eq!(TextGradientDir::from_label(label).label(), label);
        }
    }

    #[test]
    fn partition_keeps_bundled_order_and_dedupes_rest() {
        let installed = ["Arial", "Anime Ace", "augie", "Verdana"]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let (featured, rest) = partition_featured_fonts(&installed);
        let names = |indices: &[usize]| {
            indices
                .iter()
                .map(|&i| installed[i].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&featured),
            vec!["Anime Ace".to_string(), "augie".to_string()]
        );
        assert_eq!(
            names(&rest),
            vec!["Arial".to_string(), "Verdana".to_string()]
        );
    }

    #[test]
    fn partition_skips_missing_bundled_and_matches_case_insensitively() {
        let installed = ["ANIME ACE", "Arial"]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let (featured, rest) = partition_featured_fonts(&installed);
        assert_eq!(featured, vec![0]);
        assert_eq!(rest, vec![1]);
    }

    #[test]
    fn parse_hex_rgba_accepts_all_lengths_and_none() {
        // 6-digit, with and without '#'
        assert_eq!(parse_hex_rgba("#FF8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_hex_rgba("FF8000"), Some([255, 128, 0, 255]));
        // 3-digit short form expands each nibble
        assert_eq!(parse_hex_rgba("#F80"), Some([255, 136, 0, 255]));
        // 8-digit with alpha; 4-digit short form with alpha
        assert_eq!(parse_hex_rgba("#FF800080"), Some([255, 128, 0, 128]));
        assert_eq!(parse_hex_rgba("#F80A"), Some([255, 136, 0, 170]));
        // surrounding whitespace and case-insensitivity
        assert_eq!(parse_hex_rgba("  #ff8000  "), Some([255, 128, 0, 255]));
        // "None" sentinel (any case) is fully transparent
        assert_eq!(parse_hex_rgba("None"), Some([0, 0, 0, 0]));
        assert_eq!(parse_hex_rgba("none"), Some([0, 0, 0, 0]));
        // invalid lengths, non-hex digits, and empty input
        assert_eq!(parse_hex_rgba("#12"), None);
        assert_eq!(parse_hex_rgba("#12345"), None);
        assert_eq!(parse_hex_rgba("GGGGGG"), None);
        assert_eq!(parse_hex_rgba(""), None);
    }

    #[test]
    fn format_hex_rgba_formats_none_and_rgb_and_rgba() {
        assert_eq!(format_hex_rgba([0, 0, 0, 0]), "None");
        assert_eq!(format_hex_rgba([0x12, 0x34, 0x56, 255]), "#123456");
        assert_eq!(format_hex_rgba([0x12, 0x34, 0x56, 0x80]), "#12345680");
        // format -> parse round-trips for opaque and alpha colors
        for rgba in [[255, 128, 0, 255], [0x12, 0x34, 0x56, 0x80]] {
            assert_eq!(parse_hex_rgba(&format_hex_rgba(rgba)), Some(rgba));
        }
    }

    #[test]
    fn is_valid_hex_input_mirrors_parse() {
        assert!(is_valid_hex_input("#ff8000"));
        assert!(is_valid_hex_input("None"));
        assert!(!is_valid_hex_input("#12"));
        assert!(!is_valid_hex_input("zzzz"));
        assert!(!is_valid_hex_input(""));
    }
}
