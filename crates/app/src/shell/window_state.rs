//! Window size/position persistence (P7-05, issue #160).
//!
//! The one GPUI window remembers its last bounds across sessions:
//! bootstrap loads the stored bounds before `open_window` and
//! passes them (clamped) through `WindowOptions.window_bounds`, and
//! the shell captures `window.window_bounds()` immediately before
//! an allowed platform close and before a confirmed
//! `remove_window()` (the window is inaccessible afterwards, so
//! capture must precede removal either way).
//!
//! Persistence lives in a sibling `window-state.toml` next to the
//! settings config file (the `series.toml` / `color_library.json`
//! precedent in the settings crate): window placement is shell
//! state, not a user setting, and the settings entity is only
//! constructed inside the window builder - after restore has
//! already happened. The pure settings store is consumed read-only
//! here (`config_dir()` only); its schema and the legacy Iced
//! binary that shares it stay untouched (legacy has no window
//! persistence - a fixed 1024x600 size - so there is no legacy
//! format to stay byte-compatible with).
//!
//! Maximized/fullscreen state is stored as a flag beside the inner
//! bounds: in GPUI that inner rect is the *restore* size, so a
//! maximized close neither loses the restore rect nor mistakes the
//! maximized rect for it. Restore re-applies the same variant with
//! the clamped inner rect.
//!
//! Restore clamping (pure, in `clamp_rect`): the stored rect is
//! pulled fully inside the visible rect (`visible_bounds()`,
//! taskbar/dock excluded) of the monitor it overlaps most; a rect
//! overlapping no monitor (disconnected/off-screen) falls back to
//! centered on the primary visible rect (listed first). No visible
//! rects or an invalid stored rect yields `None`; the window then
//! opens at the legacy Iced first-run size (SH-07, #328): 1024x600
//! centered on the primary display, not GPUI's 1536x1095 default.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// File name inside the config dir, sibling of the settings file.
pub(crate) const FILE_NAME: &str = "window-state.toml";

/// The persisted window bounds: one logical-pixel rect in global
/// display coordinates plus the maximized/fullscreen flag. Plain
/// `f32` DTO (the color-library precedent): no GPUI types cross
/// the file boundary, so a corrupt or hand-edited file can only
/// ever sanitize away to `None`, never mis-convert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredWindowBounds {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// The window closed maximized; the rect above is the restore
    /// (un-maximized) rect, per the `WindowBounds` contract.
    #[serde(default)]
    pub(crate) maximized: bool,
    /// The window closed fullscreen; the rect is the restore rect.
    /// Wins over `maximized` when a corrupt file sets both.
    #[serde(default)]
    pub(crate) fullscreen: bool,
}

impl StoredWindowBounds {
    /// The stored value if it can describe a real window: every
    /// coordinate finite and the size strictly positive. A file
    /// with both state flags set keeps fullscreen only.
    pub(crate) fn sanitized(&self) -> Option<Self> {
        let rect = Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        };
        if !rect.is_valid() {
            return None;
        }
        let mut sanitized = self.clone();
        if sanitized.fullscreen {
            sanitized.maximized = false;
        }
        Some(sanitized)
    }
}

/// A plain logical-pixel rect in global display coordinates: the
/// clamp core works on this so its tests need no GPUI window.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }

    fn from_bounds(bounds: &Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        }
    }

    /// Overlap area with `other` (0 when disjoint or merely
    /// touching at an edge).
    fn intersection_area(&self, other: &Rect) -> f32 {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        if width > 0.0 && height > 0.0 {
            width * height
        } else {
            0.0
        }
    }
}

/// Pull `rect` fully inside the visible rect it overlaps most
/// (largest intersection; first wins ties), shrinking it to that
/// rect when oversized. A rect overlapping none centers on
/// `visible[0]` - the caller lists the primary display first.
/// `None` when no usable visible rect exists.
fn clamp_rect(rect: Rect, visible: &[Rect]) -> Option<Rect> {
    let visible: Vec<Rect> = visible.iter().copied().filter(|r| r.is_valid()).collect();
    let primary = *visible.first()?;

    let mut best: Option<(Rect, f32)> = None;
    for candidate in &visible {
        let area = rect.intersection_area(candidate);
        if area > 0.0 && best.is_none_or(|(_, best_area)| area > best_area) {
            best = Some((*candidate, area));
        }
    }
    let (target, centered) = match best {
        Some((target, _)) => (target, false),
        None => (primary, true),
    };

    let width = rect.width.min(target.width);
    let height = rect.height.min(target.height);
    let x = if centered {
        target.x + (target.width - width) / 2.0
    } else {
        rect.x.clamp(target.x, target.x + target.width - width)
    };
    let y = if centered {
        target.y + (target.height - height) / 2.0
    } else {
        rect.y.clamp(target.y, target.y + target.height - height)
    };
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

/// Capture a live `WindowBounds` for storage. The maximized/
/// fullscreen variants carry their restore rect, stored verbatim
/// beside the flag. Degenerate rects (zero/negative/non-finite
/// size, e.g. a minimized platform rect) capture nothing, so a
/// bad close can never overwrite a good stored placement.
pub(crate) fn capture(bounds: WindowBounds) -> Option<StoredWindowBounds> {
    let (inner, maximized, fullscreen) = match bounds {
        WindowBounds::Windowed(inner) => (inner, false, false),
        WindowBounds::Maximized(inner) => (inner, true, false),
        WindowBounds::Fullscreen(inner) => (inner, false, true),
    };
    StoredWindowBounds {
        x: f32::from(inner.origin.x),
        y: f32::from(inner.origin.y),
        width: f32::from(inner.size.width),
        height: f32::from(inner.size.height),
        maximized,
        fullscreen,
    }
    .sanitized()
}

/// The `WindowBounds` to open with: the stored variant with its
/// rect clamped to `visible` (primary first - see `clamp_rect`).
/// `None` (invalid store, or no visible rects) leaves the
/// platform's centered default to apply.
pub(crate) fn restore_bounds(
    stored: &StoredWindowBounds,
    visible: &[Bounds<Pixels>],
) -> Option<WindowBounds> {
    let stored = stored.sanitized()?;
    let rect = Rect {
        x: stored.x,
        y: stored.y,
        width: stored.width,
        height: stored.height,
    };
    let visible_rects: Vec<Rect> = visible.iter().map(Rect::from_bounds).collect();
    let clamped = clamp_rect(rect, &visible_rects)?;
    let bounds = Bounds::new(
        point(px(clamped.x), px(clamped.y)),
        size(px(clamped.width), px(clamped.height)),
    );
    Some(if stored.fullscreen {
        WindowBounds::Fullscreen(bounds)
    } else if stored.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    })
}

/// The legacy Iced first-run window size (`src/main.rs:284-286`),
/// in logical pixels.
const FIRST_RUN_SIZE: Size<Pixels> = size(px(1024.0), px(600.0));

/// First-run placement (SH-07, #328): the legacy 1024x600 size
/// centered on the primary display (`visible[0]`, the
/// `visible_bounds` contract), shrunk to fit a smaller display.
/// With no usable display the size is kept at the origin.
pub(crate) fn first_run_bounds(visible: &[Bounds<Pixels>]) -> WindowBounds {
    WindowBounds::Windowed(match visible.first() {
        Some(display) => Bounds::centered_at(display.center(), FIRST_RUN_SIZE.min(&display.size)),
        None => Bounds::new(point(px(0.0), px(0.0)), FIRST_RUN_SIZE),
    })
}

/// Every display's visible bounds (taskbar/dock excluded), primary
/// first and deduplicated: the `visible[0]` fallback contract of
/// `restore_bounds` and `first_run_bounds` relies on that order.
pub(crate) fn visible_bounds(cx: &App) -> Vec<Bounds<Pixels>> {
    let mut visible: Vec<Bounds<Pixels>> = Vec::new();
    if let Some(primary) = cx.primary_display() {
        visible.push(primary.visible_bounds());
    }
    for display in cx.displays() {
        let bounds = display.visible_bounds();
        if !visible.contains(&bounds) {
            visible.push(bounds);
        }
    }
    visible
}

/// Path of `window-state.toml` next to the main config file.
pub(crate) fn window_state_path() -> PathBuf {
    window_state_path_for_config_path(&easyscanlate_settings::config_file_path())
}

/// Variant derived from an explicit config file path (useful for tests).
pub(crate) fn window_state_path_for_config_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(|p| p.join(FILE_NAME))
        .unwrap_or_else(|| PathBuf::from(FILE_NAME))
}

/// Load the stored bounds from an explicit path; missing, corrupt
/// or invalid yields `None` (restore then falls back).
pub(crate) fn load_from_path(path: &Path) -> Option<StoredWindowBounds> {
    let text = std::fs::read_to_string(path).ok()?;
    let stored: StoredWindowBounds = toml::from_str(&text).ok()?;
    stored.sanitized()
}

/// Load the stored bounds from the default path.
pub(crate) fn load() -> Option<StoredWindowBounds> {
    load_from_path(&window_state_path())
}

/// Persist `stored` at an explicit path (creating the parent dir).
pub(crate) fn save_to_path(path: &Path, stored: &StoredWindowBounds) -> Result<(), String> {
    let stored = stored
        .sanitized()
        .ok_or_else(|| "invalid window bounds".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = toml::to_string(&stored).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// Capture the window's restorable bounds and persist them to the
/// default path. Callers invoke this immediately before the window
/// actually closes (an allowed platform close, or the confirmed
/// `remove_window()`): afterwards the window is inaccessible.
/// Failures are logged and swallowed - losing placement must never
/// block or break a close in progress.
pub(crate) fn persist_window_bounds(window: &Window) {
    let Some(stored) = capture(window.window_bounds()) else {
        return;
    };
    if let Err(error) = save_to_path(&window_state_path(), &stored) {
        eprintln!("[window-state] persist failed: {error}");
    }
}

/// Stored bounds restored against current displays. `None` when
/// the store has no usable placement; `initial_window_bounds`
/// then falls back to the legacy first-run size.
pub(crate) fn restored_window_bounds(cx: &App) -> Option<WindowBounds> {
    let stored = load()?;
    restore_bounds(&stored, &visible_bounds(cx))
}

/// The `WindowOptions.window_bounds` bootstrap assigns before
/// opening the one window: a restored placement when the store has
/// one, otherwise the legacy 1024x600 first-run bounds (SH-07,
/// #328).
pub(crate) fn initial_window_bounds(cx: &App) -> WindowBounds {
    restored_window_bounds(cx).unwrap_or_else(|| first_run_bounds(&visible_bounds(cx)))
}

#[cfg(test)]
mod tests {
    // Explicit imports only (see theme.rs/aurora.rs tests): the
    // parent module's gpui_kit glob would shadow #[test] with
    // GPUI's test macro and recurse during expansion.
    use std::path::Path;

    use gpui_kit::{Bounds, Pixels, WindowBounds, point, px, size};

    use super::{
        FILE_NAME, StoredWindowBounds, capture, first_run_bounds, load_from_path, restore_bounds,
        save_to_path, window_state_path_for_config_path,
    };

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn stored(x: f32, y: f32, width: f32, height: f32) -> StoredWindowBounds {
        StoredWindowBounds {
            x,
            y,
            width,
            height,
            maximized: false,
            fullscreen: false,
        }
    }

    #[test]
    fn capture_keeps_windowed_maximized_and_fullscreen_rects() {
        // Windowed: rect verbatim, no flags.
        let windowed = capture(WindowBounds::Windowed(bounds(10.0, 20.0, 800.0, 600.0)))
            .expect("windowed captures");
        assert_eq!(windowed, stored(10.0, 20.0, 800.0, 600.0));

        // Maximized: the variant's rect is the restore rect and is
        // stored verbatim beside the flag (not a maximized rect).
        let mut maximized = stored(30.0, 40.0, 900.0, 650.0);
        maximized.maximized = true;
        assert_eq!(
            capture(WindowBounds::Maximized(bounds(30.0, 40.0, 900.0, 650.0)))
                .expect("maximized captures"),
            maximized
        );

        let mut fullscreen = stored(0.0, 0.0, 1920.0, 1080.0);
        fullscreen.fullscreen = true;
        assert_eq!(
            capture(WindowBounds::Fullscreen(bounds(0.0, 0.0, 1920.0, 1080.0)))
                .expect("fullscreen captures"),
            fullscreen
        );
    }

    #[test]
    fn capture_rejects_degenerate_rects() {
        assert_eq!(
            capture(WindowBounds::Windowed(bounds(0.0, 0.0, 0.0, 600.0))),
            None,
            "zero width never overwrites a stored placement"
        );
        assert_eq!(
            capture(WindowBounds::Windowed(bounds(0.0, 0.0, 800.0, -1.0))),
            None
        );
        assert_eq!(
            capture(WindowBounds::Windowed(bounds(f32::NAN, 0.0, 800.0, 600.0))),
            None
        );
        assert_eq!(
            capture(WindowBounds::Maximized(bounds(
                0.0,
                f32::INFINITY,
                800.0,
                600.0
            ))),
            None
        );
    }

    #[test]
    fn restore_keeps_on_screen_bounds_unchanged() {
        let visible = [bounds(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(
            restore_bounds(&stored(100.0, 80.0, 800.0, 600.0), &visible),
            Some(WindowBounds::Windowed(bounds(100.0, 80.0, 800.0, 600.0)))
        );
    }

    #[test]
    fn restore_clamps_partially_off_screen_bounds() {
        let visible = [bounds(0.0, 0.0, 1920.0, 1080.0)];
        // Right/bottom overflow: origin pulled back, size preserved.
        assert_eq!(
            restore_bounds(&stored(1800.0, 900.0, 400.0, 300.0), &visible),
            Some(WindowBounds::Windowed(bounds(1520.0, 780.0, 400.0, 300.0)))
        );
        // Left/top overflow (negative origin): clamped to the corner.
        assert_eq!(
            restore_bounds(&stored(-100.0, -50.0, 400.0, 300.0), &visible),
            Some(WindowBounds::Windowed(bounds(0.0, 0.0, 400.0, 300.0)))
        );
    }

    #[test]
    fn restore_shrinks_oversized_bounds_to_visible() {
        let visible = [bounds(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(
            restore_bounds(&stored(50.0, 40.0, 3000.0, 2000.0), &visible),
            Some(WindowBounds::Windowed(bounds(0.0, 0.0, 1920.0, 1080.0)))
        );
    }

    #[test]
    fn restore_centers_fully_off_screen_bounds_on_primary() {
        // Primary first (the visible_bounds contract); the stored
        // rect overlaps no monitor (its monitor is gone).
        let visible = [
            bounds(0.0, 0.0, 1920.0, 1080.0),
            bounds(1920.0, 0.0, 1920.0, 1080.0),
        ];
        assert_eq!(
            restore_bounds(&stored(5000.0, 4000.0, 800.0, 600.0), &visible),
            Some(WindowBounds::Windowed(bounds(560.0, 240.0, 800.0, 600.0))),
            "centered on the primary, size preserved"
        );
    }

    #[test]
    fn restore_falls_back_when_no_visible_or_invalid_store() {
        let visible = [bounds(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(
            restore_bounds(&stored(0.0, 0.0, 800.0, 600.0), &[]),
            None,
            "no displays: caller keeps the platform centered default"
        );
        assert_eq!(
            restore_bounds(&stored(0.0, 0.0, 0.0, 600.0), &visible),
            None,
            "invalid stored size: no restore"
        );
        assert_eq!(
            restore_bounds(&stored(f32::NAN, 0.0, 800.0, 600.0), &visible),
            None
        );
        // Degenerate visible rects are skipped, not clamped into.
        assert_eq!(
            restore_bounds(
                &stored(10.0, 10.0, 800.0, 600.0),
                &[bounds(0.0, 0.0, 0.0, 0.0)]
            ),
            None
        );
    }

    #[test]
    fn first_run_bounds_center_the_legacy_size() {
        // SH-07 (#328): Iced opened at 1024x600; GPUI's platform
        // default was 1536x1095.
        assert_eq!(
            first_run_bounds(&[bounds(0.0, 0.0, 1920.0, 1080.0)]),
            WindowBounds::Windowed(bounds(448.0, 240.0, 1024.0, 600.0)),
            "1024x600 centered on the primary display"
        );
        // A smaller display shrinks the window to fit.
        assert_eq!(
            first_run_bounds(&[bounds(0.0, 0.0, 800.0, 500.0)]),
            WindowBounds::Windowed(bounds(0.0, 0.0, 800.0, 500.0))
        );
        // Primary first, even when its origin is not global (0, 0).
        assert_eq!(
            first_run_bounds(&[
                bounds(100.0, 50.0, 1920.0, 1080.0),
                bounds(2020.0, 50.0, 1920.0, 1080.0),
            ]),
            WindowBounds::Windowed(bounds(548.0, 290.0, 1024.0, 600.0)),
            "centered on the first (primary) visible rect"
        );
        // No display: the legacy size is kept at the origin.
        assert_eq!(
            first_run_bounds(&[]),
            WindowBounds::Windowed(bounds(0.0, 0.0, 1024.0, 600.0))
        );
    }

    #[test]
    fn restore_uses_best_overlapping_monitor() {
        // Primary at 0, secondary to its right, tertiary to its
        // left (negative global origin): a rect fully on the
        // tertiary survives unchanged, and one straddling the
        // primary/secondary edge snaps fully inside the monitor
        // it overlaps most.
        let visible = [
            bounds(0.0, 0.0, 1920.0, 1080.0),
            bounds(1920.0, 0.0, 1920.0, 1080.0),
            bounds(-1920.0, 0.0, 1920.0, 1080.0),
        ];
        assert_eq!(
            restore_bounds(&stored(-1500.0, 100.0, 800.0, 600.0), &visible),
            Some(WindowBounds::Windowed(bounds(-1500.0, 100.0, 800.0, 600.0)))
        );
        assert_eq!(
            restore_bounds(&stored(1800.0, 100.0, 400.0, 300.0), &visible),
            Some(WindowBounds::Windowed(bounds(1920.0, 100.0, 400.0, 300.0))),
            "280px on the secondary beats 120px on the primary"
        );
    }

    #[test]
    fn restore_preserves_maximized_and_fullscreen_variants() {
        let visible = [bounds(0.0, 0.0, 1920.0, 1080.0)];

        // Maximized close: restore rect partially off-screen. The
        // variant survives with the clamped restore rect, so the
        // window reopens maximized and un-maximizes onto a visible
        // monitor - the restore rect is never corrupted into the
        // maximized rect.
        let mut maximized = stored(1800.0, 900.0, 400.0, 300.0);
        maximized.maximized = true;
        assert_eq!(
            restore_bounds(&maximized, &visible),
            Some(WindowBounds::Maximized(bounds(1520.0, 780.0, 400.0, 300.0)))
        );

        let mut fullscreen = stored(100.0, 80.0, 800.0, 600.0);
        fullscreen.fullscreen = true;
        assert_eq!(
            restore_bounds(&fullscreen, &visible),
            Some(WindowBounds::Fullscreen(bounds(100.0, 80.0, 800.0, 600.0)))
        );

        // Round-trip through capture: maximized in, maximized out.
        let captured =
            capture(WindowBounds::Maximized(bounds(100.0, 80.0, 800.0, 600.0))).expect("captures");
        assert_eq!(
            restore_bounds(&captured, &visible),
            Some(WindowBounds::Maximized(bounds(100.0, 80.0, 800.0, 600.0)))
        );
    }

    #[test]
    fn sanitized_fullscreen_wins_over_maximized() {
        let mut both = stored(0.0, 0.0, 800.0, 600.0);
        both.maximized = true;
        both.fullscreen = true;
        let sanitized = both.sanitized().expect("valid rect");
        assert!(sanitized.fullscreen && !sanitized.maximized);
        assert_eq!(
            restore_bounds(&both, &[bounds(0.0, 0.0, 1920.0, 1080.0)]),
            Some(WindowBounds::Fullscreen(bounds(0.0, 0.0, 800.0, 600.0)))
        );
    }

    #[test]
    fn save_and_load_round_trip_and_corruption_falls_back() {
        let dir =
            std::env::temp_dir().join(format!("easyscanlate-window-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(FILE_NAME);

        assert_eq!(load_from_path(&path), None, "missing file falls back");

        let mut value = stored(120.0, 90.0, 1024.0, 700.0);
        value.maximized = true;
        save_to_path(&path, &value).expect("save");
        assert_eq!(load_from_path(&path), Some(value));

        std::fs::write(&path, "this is not toml [[[xs").expect("corrupt seed");
        assert_eq!(load_from_path(&path), None, "corrupt file falls back");

        std::fs::write(&path, "x = 0.0\ny = 0.0\nwidth = 0.0\nheight = 10.0\n")
            .expect("invalid seed");
        assert_eq!(load_from_path(&path), None, "invalid rect falls back");

        assert!(save_to_path(&path, &stored(0.0, 0.0, 0.0, 10.0)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_path_is_sibling_of_config_file() {
        let config = Path::new("some/dir/default-config.toml");
        assert_eq!(
            window_state_path_for_config_path(config),
            Path::new("some/dir").join(FILE_NAME)
        );
    }
}
