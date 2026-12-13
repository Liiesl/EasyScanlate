//! Small color helpers for the app's ui crate.

use iced::Color;

/// Converts an RGBA byte color to an iced [`Color`].
pub fn rgba_to_color(rgba: [u8; 4]) -> Color {
    Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3] as f32 / 255.0)
}

/// Converts an iced [`Color`] to RGBA bytes.
pub fn color_to_rgba(color: Color) -> [u8; 4] {
    color.into_rgba8()
}

/// Converts a persisted [`easyscanlate_settings::color_library::StoredLibrary`]
/// to widget types for seeding the picker. Malformed gradients (not exactly
/// 2 stops) are skipped; an empty set list falls back to one `"Default"` set.
pub fn library_to_widget(
    lib: &easyscanlate_settings::color_library::StoredLibrary,
) -> (
    Vec<neverliie_iced_widgets::color_picker::SwatchSet>,
    Vec<neverliie_iced_widgets::color_picker::PickedValue>,
    usize,
) {
    use neverliie_iced_widgets::color_picker::{Gradient, GradientStop, PickedValue, SwatchSet};
    fn to_picked(p: &easyscanlate_settings::color_library::StoredPicked) -> Option<PickedValue> {
        use easyscanlate_settings::color_library::StoredPicked;
        match p {
            StoredPicked::Solid { rgba } => Some(PickedValue::Solid(rgba_to_color(*rgba))),
            StoredPicked::Gradient { stops } => {
                if stops.len() != 2 {
                    return None;
                }
                let a = GradientStop::new(stops[0].offset, rgba_to_color(stops[0].rgba));
                let b = GradientStop::new(stops[1].offset, rgba_to_color(stops[1].rgba));
                Some(PickedValue::Gradient(Gradient::from_stops(a, b)))
            }
        }
    }
    let mut sets: Vec<SwatchSet> = lib
        .sets
        .iter()
        .map(|s| {
            let colors: Vec<PickedValue> = s.colors.iter().filter_map(to_picked).collect();
            SwatchSet::with_colors(s.name.clone(), colors)
        })
        .collect();
    if sets.is_empty() {
        sets.push(SwatchSet::new("Default"));
    }
    let recents: Vec<PickedValue> = lib.recents.iter().filter_map(to_picked).collect();
    let active = lib.active_tab.min(sets.len() - 1);
    (sets, recents, active)
}

/// Converts widget library state to the persisted DTO for disk storage.
pub fn library_from_widget(
    sets: &[neverliie_iced_widgets::color_picker::SwatchSet],
    recents: &[neverliie_iced_widgets::color_picker::PickedValue],
    active_tab: usize,
) -> easyscanlate_settings::color_library::StoredLibrary {
    use easyscanlate_settings::color_library::{
        StoredLibrary, StoredPicked, StoredStop, StoredSwatchSet,
    };
    use neverliie_iced_widgets::color_picker::PickedValue;
    fn from_picked(p: &PickedValue) -> StoredPicked {
        match p {
            PickedValue::Solid(c) => StoredPicked::Solid {
                rgba: color_to_rgba(*c),
            },
            PickedValue::Gradient(g) => StoredPicked::Gradient {
                stops: g
                    .stops
                    .iter()
                    .map(|s| StoredStop {
                        offset: s.offset,
                        rgba: color_to_rgba(s.color),
                    })
                    .collect(),
            },
        }
    }
    StoredLibrary {
        sets: sets
            .iter()
            .map(|s| StoredSwatchSet {
                name: s.name().to_string(),
                colors: s.colors().iter().map(from_picked).collect(),
            })
            .collect(),
        recents: recents.iter().map(from_picked).collect(),
        active_tab,
    }
    .sanitized()
}

/// Unified fill value for the text-fill hex input: solid `text_color`, or
/// a two-stop gradient (`gradient_a/b` + `gradient_angle`) when
/// `text_gradient` is set.
pub fn fill_value(
    style: &easyscanlate_model::EntryStyle,
) -> neverliie_iced_widgets::hex_color_input::HexColorValue {
    use neverliie_iced_widgets::hex_color_input::HexColorValue;
    if style.text_gradient {
        HexColorValue::Gradient {
            gradient: neverliie_iced_widgets::color_picker::Gradient::two(
                rgba_to_color(style.gradient_a),
                rgba_to_color(style.gradient_b),
            ),
            angle: style.gradient_angle,
        }
    } else {
        HexColorValue::Solid(rgba_to_color(style.text_color))
    }
}

/// Unified stroke value (solid or gradient) for the stroke hex input.
pub fn stroke_value(
    style: &easyscanlate_model::EntryStyle,
) -> neverliie_iced_widgets::hex_color_input::HexColorValue {
    use neverliie_iced_widgets::hex_color_input::HexColorValue;
    if style.stroke_gradient {
        HexColorValue::Gradient {
            gradient: neverliie_iced_widgets::color_picker::Gradient::two(
                rgba_to_color(style.stroke_gradient_a),
                rgba_to_color(style.stroke_gradient_b),
            ),
            angle: style.stroke_gradient_angle,
        }
    } else {
        HexColorValue::Solid(rgba_to_color(style.stroke_color))
    }
}

/// Unified background value (solid or gradient) for the bg hex input.
/// Transparent (`a == 0`, formerly `"None"`) is a solid with `0%` alpha.
pub fn bg_value(
    style: &easyscanlate_model::EntryStyle,
) -> neverliie_iced_widgets::hex_color_input::HexColorValue {
    use neverliie_iced_widgets::hex_color_input::HexColorValue;
    if style.bg_gradient {
        HexColorValue::Gradient {
            gradient: neverliie_iced_widgets::color_picker::Gradient::two(
                rgba_to_color(style.bg_gradient_a),
                rgba_to_color(style.bg_gradient_b),
            ),
            angle: style.bg_gradient_angle,
        }
    } else {
        HexColorValue::Solid(rgba_to_color(style.bg_color))
    }
}

/// Drop-shadow color for the shadow hex input. Shadows are always a solid
/// color (no gradient); alpha is the shadow opacity.
pub fn shadow_value(
    style: &easyscanlate_model::EntryStyle,
) -> neverliie_iced_widgets::hex_color_input::HexColorValue {
    neverliie_iced_widgets::hex_color_input::HexColorValue::Solid(rgba_to_color(style.shadow_color))
}

/// The uppercase hex value of `color`, or "None" for fully transparent
/// colors (matching the mockup's background swatch). Used by the styling
/// panel's hex inputs: `a==0` → `"None"`, `a==255` → `"#RRGGBB"`,
/// otherwise `"#RRGGBBAA"`. The pure byte-level formatting lives in
/// `easyscanlate_model::format_hex_rgba`; this adapter only maps the
/// Iced `Color` to/from RGBA bytes at the UI boundary.
pub fn hex_label(color: Color) -> String {
    easyscanlate_model::format_hex_rgba(color.into_rgba8())
}

/// Parses a hex string into a `Color`, accepting the picker's short and long
/// forms plus the mockup's `"None"` (transparent). Trims whitespace, strips
/// an optional leading `#`, case-insensitive. Accepted digit lengths:
/// `3` (`RGB`→`RRGGBB`), `4` (`RGBA`), `6` (`RRGGBB`), `8` (`RRGGBBAA`).
/// Short forms expand each nibble (e.g. `"f80"`→`0xFF8800`). Missing alpha
/// defaults to `255`. Returns `None` for any other length or non-hex digits.
///
/// `Some(Color::TRANSPARENT)` is returned for `"None"` / `"none"` / `""`
/// where the styling panel wants fully transparent. For strict hex-only
/// callers, check `is_valid_hex` before.
pub fn parse_hex_color(s: &str) -> Option<Color> {
    easyscanlate_model::parse_hex_rgba(s)
        .map(|[r, g, b, a]| Color::from_rgba8(r, g, b, a as f32 / 255.0))
}

/// Returns `true` if `s` (with optional `#` and surrounding whitespace) is a
/// valid hex color or `"None"`. Used to decide when a typed hex buffer can be
/// live-applied.
pub fn is_valid_hex_input(s: &str) -> bool {
    easyscanlate_model::is_valid_hex_input(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_color_maps_channels_and_alpha() {
        assert_eq!(
            rgba_to_color([10, 20, 30, 255]),
            Color::from_rgba8(10, 20, 30, 1.0)
        );
        assert_eq!(
            rgba_to_color([255, 0, 128, 128]),
            Color::from_rgba8(255, 0, 128, 128.0 / 255.0)
        );
    }

    #[test]
    fn hex_label_formats_none_and_rgb_and_rgba() {
        assert_eq!(hex_label(Color::from_rgba8(0, 0, 0, 0.0)), "None");
        assert_eq!(hex_label(Color::from_rgb8(0x12, 0x34, 0x56)), "#123456");
        assert_eq!(
            hex_label(Color::from_rgba8(0x12, 0x34, 0x56, 0x80 as f32 / 255.0)),
            "#12345680"
        );
    }

    #[test]
    fn parse_hex_accepts_all_lengths_and_none() {
        // 6-digit
        assert!(parse_hex_color("#FF8000").is_some());
        assert!(parse_hex_color("FF8000").is_some());
        // 3-digit short
        assert_eq!(
            parse_hex_color("#F80").unwrap().into_rgba8(),
            Color::from_rgb8(0xFF, 0x88, 0x00).into_rgba8()
        );
        // 8-digit
        assert!(parse_hex_color("#FF800080").is_some());
        // 4-digit short with alpha
        assert!(parse_hex_color("#F80A").is_some());
        // None
        assert_eq!(parse_hex_color("None").unwrap().into_rgba8()[3], 0);
        assert_eq!(parse_hex_color("none").unwrap().into_rgba8()[3], 0);
        // invalid
        assert!(parse_hex_color("#12").is_none());
        assert!(parse_hex_color("GGGGGG").is_none());
        assert!(parse_hex_color("").is_none());
    }

    #[test]
    fn is_valid_hex_input_mirrors_parse() {
        assert!(is_valid_hex_input("#ff8000"));
        assert!(is_valid_hex_input("None"));
        assert!(!is_valid_hex_input("#12"));
        assert!(!is_valid_hex_input("zzzz"));
    }

    #[test]
    fn library_mapping_round_trips_solid_and_two_stop_gradient() {
        use easyscanlate_settings::color_library::{
            StoredLibrary, StoredPicked, StoredStop, StoredSwatchSet,
        };
        let lib = StoredLibrary {
            sets: vec![
                StoredSwatchSet {
                    name: "Mine".to_string(),
                    colors: vec![
                        StoredPicked::Solid {
                            rgba: [255, 0, 0, 255],
                        },
                        StoredPicked::Gradient {
                            stops: vec![
                                StoredStop {
                                    offset: 0.0,
                                    rgba: [0, 0, 0, 255],
                                },
                                StoredStop {
                                    offset: 1.0,
                                    rgba: [255, 255, 255, 255],
                                },
                            ],
                        },
                    ],
                },
                StoredSwatchSet {
                    name: "Other".to_string(),
                    colors: vec![],
                },
            ],
            recents: vec![StoredPicked::Solid {
                rgba: [1, 2, 3, 255],
            }],
            active_tab: 1,
        };
        let (sets, recents, active) = library_to_widget(&lib);
        assert_eq!(active, 1);
        assert_eq!(
            library_from_widget(&sets, &recents, active),
            lib.sanitized()
        );
    }

    #[test]
    fn library_to_widget_drops_malformed_gradients_and_defaults_empty_sets() {
        use easyscanlate_settings::color_library::{
            StoredLibrary, StoredPicked, StoredStop, StoredSwatchSet,
        };
        // Gradients that are not exactly 2 stops are dropped by this
        // adapter (the settings DTO layer keeps them as-is).
        let lib = StoredLibrary {
            sets: vec![StoredSwatchSet {
                name: "Mine".to_string(),
                colors: vec![
                    StoredPicked::Solid {
                        rgba: [255, 0, 0, 255],
                    },
                    StoredPicked::Gradient {
                        stops: vec![StoredStop {
                            offset: 0.5,
                            rgba: [9, 9, 9, 255],
                        }],
                    },
                ],
            }],
            recents: vec![StoredPicked::Gradient {
                stops: vec![
                    StoredStop {
                        offset: 0.0,
                        rgba: [0, 0, 0, 255],
                    },
                    StoredStop {
                        offset: 0.5,
                        rgba: [9, 9, 9, 255],
                    },
                    StoredStop {
                        offset: 1.0,
                        rgba: [255, 255, 255, 255],
                    },
                ],
            }],
            active_tab: 0,
        };
        let (sets, recents, active) = library_to_widget(&lib);
        let back = library_from_widget(&sets, &recents, active);
        assert_eq!(back.sets.len(), 1);
        assert_eq!(back.sets[0].colors.len(), 1);
        assert!(back.recents.is_empty());

        // An empty set list falls back to one "Default" set.
        let empty = StoredLibrary {
            sets: vec![],
            recents: vec![],
            active_tab: 3,
        };
        let (sets, recents, active) = library_to_widget(&empty);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].name().to_string(), "Default");
        assert!(recents.is_empty());
        assert_eq!(active, 0);
    }
}
