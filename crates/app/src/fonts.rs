//! Bundled entry fonts and CJK fallbacks (issue #256, plan section 10.2).
//!
//! The styling picker and the viewer address families by the names stored
//! inside the font files; GPUI resolves those names only after the bytes are
//! registered with the text system. Registration runs once in
//! `bootstrap::init_app`, before the first frame, so the first measurement
//! can already use Anime Ace and the other bundled faces.
//!
//! The export rasterizer owns a cosmic-text `FontSystem` on its producer
//! thread and cannot share GPUI's platform text system. It installs the same
//! `BUNDLED_FONT_FACES` bytes into its own database, and both renderers use
//! `entry_font_family` so an entry resolves to one family everywhere.
//!
//! Nanum Pen is the bundled Hangul face, so registering the bundled faces
//! loads Korean coverage before the first frame even on an OS without a
//! Korean font. `CJK_FALLBACK_FAMILIES` lists it first, then the OS CJK
//! families the legacy boot allow-list loaded into cosmic-text; GPUI applies
//! the list through `Font { fallbacks }` for entry text.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use easyscanlate_model::{DEFAULT_FONT_FAMILY, EntryStyle, NANUM_PEN_FAMILY};
use gpui_kit::{App, Font, FontFallbacks, TextSystem};

/// Every bundled entry face, embedded at compile time (the same files the
/// legacy binary registered with iced: Anime Ace regular/bold/italic, Augie,
/// Komika Boo/Hand/Jam/Slick/Slim, Fuzzy Bubbles regular/bold, Nanum Pen).
pub const BUNDLED_FONT_FACES: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/animeace.ttf"),
    include_bytes!("../../../assets/fonts/anime-ace.bold.ttf"),
    include_bytes!("../../../assets/fonts/anime-ace.italic.ttf"),
    include_bytes!("../../../assets/fonts/augie.ttf"),
    include_bytes!("../../../assets/fonts/komika-boo.regular.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKAH_.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKAHB.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKHI_.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKHBI.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKJ__.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKJI_.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKASK.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKSKI.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKASL.ttf"),
    include_bytes!("../../../assets/fonts/KOMIKSLI.ttf"),
    include_bytes!("../../../assets/fonts/FuzzyBubbles-Regular.ttf"),
    include_bytes!("../../../assets/fonts/FuzzyBubbles-Bold.ttf"),
    include_bytes!("../../../assets/fonts/NanumPenScript-Regular.ttf"),
];

/// Families that cover Hangul/Han/Kana on at least one target OS, in
/// fallback preference order: the bundled Korean face first, then the Windows,
/// macOS, and Linux/Noto system families from the legacy
/// `ui/src/main_area/overlay/fallback.rs` allow-list. Platforms skip entries
/// whose family is not installed.
pub const CJK_FALLBACK_FAMILIES: &[&str] = &[
    NANUM_PEN_FAMILY,
    // Windows
    "Batang",
    "Dotum",
    "Gulim",
    "Malgun Gothic",
    "Meiryo",
    "MS Gothic",
    "MS Mincho",
    "MS PGothic",
    "Yu Gothic",
    "Yu Mincho",
    // macOS
    "Apple SD Gothic Neo",
    "AppleGothic",
    "Hiragino Kaku Gothic Pro",
    "Hiragino Kaku Gothic ProN",
    "Hiragino Mincho ProN",
    "Hiragino Sans",
    "Hiragino Sans GB",
    // Linux / Noto
    "Nanum Gothic",
    "Noto Sans CJK",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
    "Noto Sans CJK SC",
    "Noto Sans JP",
    "Noto Sans KR",
    "Noto Sans SC",
];

/// Cow-wrapped bundled faces for `TextSystem::add_fonts` (borrowed: the
/// bytes stay in the binary, so registration adds no copy).
fn bundled_font_data() -> Vec<Cow<'static, [u8]>> {
    BUNDLED_FONT_FACES
        .iter()
        .map(|bytes| Cow::Borrowed(*bytes))
        .collect()
}

/// Register every bundled face with the text system. Called from
/// `init_app` before theme sync and `open_window`, so the first layout,
/// measurement, and styling-picker render already see the bundled families.
pub fn register_bundled_fonts(cx: &App) {
    add_bundled_fonts(cx.text_system());
}

fn add_bundled_fonts(text_system: &TextSystem) {
    text_system
        .add_fonts(bundled_font_data())
        .expect("bundled entry fonts must register with the text system");
}

/// Fallback list for entry text: the same ordered CJK families everywhere
/// (`FontFallbacks` owns its names, so each call gets an owned list).
pub fn cjk_fallback_families() -> Vec<String> {
    CJK_FALLBACK_FAMILIES
        .iter()
        .map(|family| (*family).to_string())
        .collect()
}

/// Attach the CJK fallback list to an entry font. The requested family stays
/// primary; fallbacks apply only after it loads and lacks a glyph (guide:
/// `fonts.md`), which is exactly the Latin-only decorative-font case.
pub fn attach_cjk_fallbacks(font: &mut Font) {
    font.fallbacks = Some(FontFallbacks::from_fonts(cjk_fallback_families()));
}

/// The family both the viewer and the exporter shape an entry with: the
/// stored family, or the bundled default when the project predates the field
/// or stores an empty name.
pub fn entry_font_family(style: &EntryStyle) -> &str {
    style
        .font_family
        .as_deref()
        .filter(|family| !family.is_empty())
        .unwrap_or(DEFAULT_FONT_FAMILY)
}

/// Per-family Bold/Italic face availability (legacy
/// `main_area/overlay/style.rs::FontSupport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontSupport {
    pub has_bold: bool,
    pub has_italic: bool,
    pub has_bold_italic: bool,
}

impl FontSupport {
    pub fn full() -> Self {
        Self {
            has_bold: true,
            has_italic: true,
            has_bold_italic: true,
        }
    }

    /// True when Bold and Italic exist separately but no combined
    /// BoldItalic face exists: the two toggles must act as an exclusive
    /// switcher (enabling one clears the other).
    pub fn is_exclusive(self) -> bool {
        self.has_bold && self.has_italic && !self.has_bold_italic
    }
}

/// Bold/Italic availability for a family.
///
/// The bundled faces are scanned once with cosmic-text's font database (the
/// same bytes registered with GPUI's text system). System families have no
/// face inventory exposed by GPUI, so they report full support optimistically
/// (the legacy behavior for not-yet-loaded families). `None` (the generic UI
/// default) also reports full support.
pub fn font_support(family: Option<&str>) -> FontSupport {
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
        for bytes in BUNDLED_FONT_FACES {
            database.load_font_data(bytes.to_vec());
        }
        let mut support: HashMap<String, FontSupport> = HashMap::new();
        for face in database.faces() {
            let bold = face.weight.0 >= 600;
            let italic = matches!(face.style, Style::Italic | Style::Oblique);
            for (name, _) in &face.families {
                let entry = support.entry(name.to_lowercase()).or_insert(FontSupport {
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use easyscanlate_model::{ANIME_ACE_FAMILY, BUNDLED_FONTS, EntryStyle};
    use gpui_kit::{TextRun, WindowTextSystem, font, hsla, px};

    use super::*;

    fn real_text_system() -> WindowTextSystem {
        WindowTextSystem::new(Arc::new(TextSystem::new(
            gpui_kit::platform::current_platform(true).text_system(),
        )))
    }

    fn shape(
        text_system: &WindowTextSystem,
        text: &str,
        font: gpui_kit::Font,
    ) -> gpui_kit::ShapedLine {
        let run = TextRun {
            len: text.len(),
            font,
            color: hsla(0.0, 0.0, 0.0, 1.0),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        text_system.shape_line(text.into(), px(32.0), &[run], None)
    }

    /// Issue #256 acceptance: every bundled family is registered, the
    /// default Anime Ace resolves, and Hangul shapes through the fallback
    /// face instead of the Latin-only primary.
    #[test]
    fn bundled_fonts_register_resolve_and_shape() {
        let text_system = real_text_system();
        add_bundled_fonts(&text_system);

        let names = text_system.all_font_names();
        for family in BUNDLED_FONTS {
            assert!(
                names.iter().any(|name| name == family),
                "bundled family {family} is missing from all_font_names"
            );
        }

        let font_id = text_system.resolve_font(&font(ANIME_ACE_FAMILY));
        assert_eq!(
            text_system
                .get_font_for_id(font_id)
                .map(|font| font.family.to_string()),
            Some(ANIME_ACE_FAMILY.to_string()),
            "the default entry family resolves to the bundled Anime Ace face"
        );

        let mut entry_font = font(ANIME_ACE_FAMILY);
        attach_cjk_fallbacks(&mut entry_font);
        let primary = text_system.resolve_font(&entry_font);
        let line = shape(&text_system, "안녕하세요", entry_font);

        assert!(
            line.width() > px(0.0),
            "Hangul must shape to non-zero width"
        );
        assert!(
            line.runs.iter().any(|run| run.font_id != primary),
            "Hangul must shape through the fallback face, not the Latin primary"
        );
    }

    #[test]
    fn cjk_fallback_list_prioritizes_the_bundled_korean_face() {
        let fallbacks = cjk_fallback_families();
        assert_eq!(fallbacks[0], NANUM_PEN_FAMILY);
        assert!(fallbacks.iter().any(|family| family == "Malgun Gothic"));
        assert!(fallbacks.iter().any(|family| family == "Noto Sans CJK KR"));

        let mut font = font(ANIME_ACE_FAMILY);
        attach_cjk_fallbacks(&mut font);
        let list = font
            .fallbacks
            .as_ref()
            .expect("entry fonts always carry CJK fallbacks")
            .fallback_list();
        assert_eq!(list[0], NANUM_PEN_FAMILY);
    }

    #[test]
    fn entry_family_defaults_to_anime_ace() {
        let mut style = EntryStyle::default();
        style.font_family = None;
        assert_eq!(entry_font_family(&style), ANIME_ACE_FAMILY);
        style.font_family = Some(String::new());
        assert_eq!(entry_font_family(&style), ANIME_ACE_FAMILY);
        style.font_family = Some("Komika Boo".to_string());
        assert_eq!(entry_font_family(&style), "Komika Boo");
    }

    /// SP-09/ST-18: the bundled face inventory gates Bold/Italic and the
    /// exclusive switcher; families without an inventory stay optimistic.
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
        assert_eq!(font_support(None), FontSupport::full());
        assert_eq!(font_support(Some("  ")), FontSupport::full());
    }
}
