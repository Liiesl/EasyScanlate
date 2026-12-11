//! Settings observer: re-applies the theme when aurora/font settings
//! change, without a restart (plan section 10.1; section 10.3 makes
//! the shell's settings observer the deliberate pre-D7 mechanism).
//!
//! The kept settings crate is a plain process-wide store with
//! `get`/`modify` and no listener API, and ADR-0001 D7 (settings as a
//! GPUI Entity/Global that the shell can `observe`) is a later phase.
//! Until D7 lands, the shell owns this observer: it keeps the last
//! applied [`AuroraSettings`] snapshot, diffs it against the current
//! store snapshot on each poll, and applies through
//! [`super::theme::sync_theme`] only on an actual change.
//! `Theme::update` refreshes every window, so a change lands on the
//! next frame with no restart and no second theme path.
//!
//! The shell polls from `render` (see `AppShell`), mirroring the
//! legacy Iced behavior where views read the store live each frame
//! (`accent()`, `AuroraConfig::from_store()`). Polling is a pure
//! snapshot comparison when nothing changed, and applying on change
//! converges after one extra frame because the observer records the
//! applied snapshot before returning. Future settings UI handlers may
//! also call [`SettingsObserver::poll`] (or `sync_with` with a snapshot
//! they just wrote) directly after a `modify`; D7 replaces both with
//! an entity subscription without changing the theme-sync leaf.

use gpui_kit::App;

use super::theme::{AuroraSettings, sync_theme};

/// Shell-owned observer that keeps the global theme in step with the
/// persisted aurora/`ui_font_size` settings.
pub(crate) struct SettingsObserver {
    /// Snapshot last applied to the global theme; `None` until the
    /// first poll establishes (and applies) the baseline.
    last_applied: Option<AuroraSettings>,
}

impl SettingsObserver {
    /// Create an observer seeded with the current store snapshot.
    ///
    /// Bootstrap syncs the theme from settings before the first view
    /// exists (guide Bootstrap rule; `crate::bootstrap::init_app`), so
    /// seeding from the store makes the first poll a no-op in the
    /// normal startup path. If the store changed between bootstrap
    /// and shell creation, the first poll simply applies the newer
    /// snapshot.
    pub(crate) fn new() -> Self {
        Self {
            last_applied: Some(AuroraSettings::from_store()),
        }
    }

    /// Diff the store against the last applied snapshot and apply on
    /// change. Returns true when a sync was applied (the global theme
    /// changed and every window was refreshed by `Theme::update`).
    pub(crate) fn poll(&mut self, cx: &mut App) -> bool {
        let current = AuroraSettings::from_store();
        self.sync_with(cx, &current)
    }

    /// Apply an explicit snapshot if it differs from the last applied
    /// one. This is the testable seam (tests must not write the shared
    /// settings store, which persists to disk and is process-global)
    /// and the call future settings handlers use after writing.
    pub(crate) fn sync_with(&mut self, cx: &mut App, settings: &AuroraSettings) -> bool {
        if self.last_applied == Some(*settings) {
            return false;
        }
        let applied = sync_theme(cx, settings);
        self.last_applied = Some(applied);
        true
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::Theme;
    use gpui_kit::px;

    use super::SettingsObserver;
    use crate::shell::theme::{
        AuroraSettings, aurora_accent_color, aurora_base_color, hsla,
    };

    // Snapshots are built from the theme defaults (no raw color
    // literals outside the token-definition module); the second
    // snapshot recolors via the ported accent derivation.
    fn settings(ui_font_size: u32, is_dark: bool) -> AuroraSettings {
        AuroraSettings {
            ui_font_size,
            is_dark,
            ..AuroraSettings::default()
        }
    }

    fn recolored() -> [u8; 4] {
        aurora_accent_color(AuroraSettings::default().color, true)
    }

    #[gpui_kit::test]
    fn observer_applies_changes_immediately_and_skips_noops(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| gpui_kit::init(cx));
        let mut observer = SettingsObserver::new();

        // First change applies at once, in the same App context.
        let first = settings(14, true);
        cx.update(|cx| {
            assert!(observer.sync_with(cx, &first));
            let theme = Theme::global(cx);
            assert_eq!(theme.font_size, px(14.0));
            assert!(theme.mode.is_dark());
            assert_eq!(
                theme.primary,
                hsla(aurora_accent_color(first.color, true))
            );
            assert_eq!(
                theme.background,
                hsla(aurora_base_color(first.color, true))
            );
        });

        // An identical snapshot is a no-op: no redundant refresh.
        cx.update(|cx| {
            assert!(!observer.sync_with(cx, &first));
            assert_eq!(Theme::global(cx).font_size, px(14.0));
        });

        // Font zoom 18 + light mode apply without re-init or restart.
        let second = AuroraSettings {
            color: recolored(),
            ..settings(18, false)
        };
        cx.update(|cx| {
            assert!(observer.sync_with(cx, &second));
            let theme = Theme::global(cx);
            assert_eq!(theme.font_size, px(18.0));
            assert!(!theme.mode.is_dark());
            assert_eq!(
                theme.primary,
                hsla(aurora_accent_color(second.color, false))
            );
        });

        // Zoom 24 applies the same way.
        let third = settings(24, true);
        cx.update(|cx| {
            assert!(observer.sync_with(cx, &third));
            let theme = Theme::global(cx);
            assert_eq!(theme.font_size, px(24.0));
            assert!(theme.mode.is_dark());
            assert_eq!(
                theme.tokens.primary.color, theme.primary,
                "tokens stay reconciled with colors after observer syncs"
            );
        });
    }
}