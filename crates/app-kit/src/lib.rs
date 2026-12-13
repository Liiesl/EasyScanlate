//! App presentation/platform foundation for EasyScanlate's GPUI shell.
//!
//! This is the app-component layer from the coding guide: repeated, domain-aware presentation and
//! platform capabilities with more than one feature owner, kept below the features and the shell.
//! It is deliberately not a general-purpose utility crate: every module here is an app-wide
//! design-system or platform seam (theme, segmented control, error dialogs, fonts, image channel
//! conversion, settings observer, file association).
//!
//! `init_app` is the one GPUI app initialization path: GPUI Kit layers, the Root surface
//! material plugin, bundled fonts, settings store, and theme sync, before the first view is built
//! (plan section 3.3).

pub mod bgra;
pub mod errors;
pub mod file_drop;
pub mod file_assoc;
pub mod fonts;
pub mod segmented;
pub mod settings_observer;
pub mod theme;

use gpui_kit::App;

/// One-time app initialization, before any component-backed view exists: GPUI Kit layers first,
/// then the settings store, then theme sync from settings so the first frame already uses the
/// configured base font. The app bootstrap calls this; tests call it to mount production views.
pub fn init_app(cx: &mut App) {
    gpui_kit::init(cx);
    // Root surface override (this crate's theme module): `gpui_kit::init` registered the component
    // window-state plugin first, so this later plugin wins the Root frame fill. It is what lets
    // Mica show through while opaque component surfaces keep their own theme tokens.
    theme::register_root_surface(cx);
    // Bundled entry faces/fallbacks must be registered before anything
    // measures text (issue #256): the styling picker reads
    // `all_font_names()` and the viewer shapes Anime Ace on the first
    // frame, so this sits ahead of theme sync and `open_window`.
    fonts::register_bundled_fonts(cx);
    easyscanlate_settings::init();
    theme::sync_theme_from_settings(cx);
}
