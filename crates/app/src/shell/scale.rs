//! Iced `scale::s` parity for the GPUI port (P8 TH-01).
//!
//! Iced scaled every font-adjacent length through `ui/src/scale.rs`:
//! `scale::s(base) = base * ui_font_size / 12`. GPUI expresses the same
//! relationship with one anchor: the Component Root plugin copies
//! `theme.font_size` (the clamped `ui_font_size`) into the window rem
//! size before rendering, so a design-time value divided by the Iced
//! default of 12 becomes a rem length that resolves to the Iced pixel
//! value at every zoom level.
//!
//! Use [`s`] for every design-time length that came from the Iced
//! `scale::s` call sites (panel text, paddings, radii, Home columns).
//! Keep raw `px()` only for physical/platform geometry that must not
//! zoom, and for measured runtime geometry.

use gpui_kit::{Pixels, Rems, px, rems};

/// Iced `DEFAULT_FONT_SIZE`; the denominator of `scale::s`.
pub(crate) const BASE_FONT_SIZE: f32 = 12.0;

/// Iced `scale::s(base)`: design-time px at the 12pt default as rem.
pub(crate) const fn s(base: f32) -> Rems {
    rems(base / BASE_FONT_SIZE)
}

/// Iced `scale::s(base)` resolved against a concrete rem size, for code
/// that already holds `window.rem_size()` (row heights and virtual-list
/// measurement helpers).
pub(crate) fn s_px(base: f32, rem_size: Pixels) -> Pixels {
    px(base / BASE_FONT_SIZE * f32::from(rem_size))
}

/// Iced small subtitle role (`scale::s(10.0)`).
pub(crate) const TEXT_SMALL: f32 = 10.0;
/// Iced section/overline label role (`scale::s(11.0)`).
pub(crate) const TEXT_LABEL: f32 = 11.0;
/// Iced body text role (`scale::s(12.0)`).
pub(crate) const TEXT_BODY: f32 = 12.0;
/// Iced sidebar/navigation role (`scale::s(13.0)`).
pub(crate) const TEXT_NAV: f32 = 13.0;
/// Iced Home page title role (`scale::s(22.0)`).
pub(crate) const TEXT_TITLE: f32 = 22.0;

#[cfg(test)]
mod tests {
    use super::{BASE_FONT_SIZE, TEXT_BODY, TEXT_LABEL, TEXT_SMALL, s, s_px};
    use gpui_kit::{px, rems};

    #[test]
    fn scale_matches_iced_s_at_the_default_size() {
        // Legacy scale::s(x) = x * ui_font_size / 12. At the default
        // 12pt anchor the rem length resolves back to the design px.
        assert_eq!(s(TEXT_SMALL), rems(10.0 / BASE_FONT_SIZE));
        assert_eq!(s(TEXT_LABEL), rems(11.0 / BASE_FONT_SIZE));
        assert_eq!(s(TEXT_BODY), rems(1.0));
        for base in [9.0, 10.0, 11.0, 12.0, 13.0, 16.0, 22.0] {
            let rem = px(BASE_FONT_SIZE);
            assert!((f32::from(s_px(base, rem)) - base).abs() < 0.001);
        }
    }

    #[test]
    fn scale_tracks_the_ui_font_size_zoom() {
        // The Root rem anchor is ui_font_size, so the same helper
        // grows every text role with the zoom setting.
        for (rem_size, factor) in [(14.0, 14.0 / 12.0), (18.0, 18.0 / 12.0), (24.0, 2.0)] {
            let rem = px(rem_size);
            assert!((f32::from(s_px(TEXT_SMALL, rem)) - 10.0 * factor).abs() < 0.001);
            assert!((f32::from(s_px(TEXT_BODY, rem)) - 12.0 * factor).abs() < 0.001);
            assert!((f32::from(s_px(TEXT_LABEL, rem)) - 11.0 * factor).abs() < 0.001);
        }
    }
}
