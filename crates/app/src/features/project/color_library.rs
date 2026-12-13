//! Shell-shared color library entity (issue #128, plan
//! sections 4.1/8.7): the single `Entity<ColorLibrary>`
//! holding the picker swatch sets, recents, and active
//! set for the whole application.
//!
//! Ownership (plan 4.1): presets stay in the settings
//! store, but swatches/recents/active-set live in ONE
//! shell-owned entity — type defined here in the project
//! feature, obtained through [`ColorLibrary::shared`]
//! (a GPUI global holding the one handle, created on
//! first use so every editor/tab clones the same entity
//! and never a per-editor copy). Loaded from
//! `color_library.json` at boot (the settings crate DTO)
//! and saved on every change, shared across tabs
//! exactly as the legacy app-level fields were.
//!
//! The persisted shape is the settings crate's
//! `StoredLibrary` (plain `[u8; 4]` RGBA DTOs, sanitized
//! on load/save there); this module only adapts it to
//! the picker's [`PickedColor`] value and owns the
//! mutation + persistence policy. No widget or toolkit
//! color type crosses into the settings/model crates.

use std::path::PathBuf;

use easyscanlate_settings::color_library::{
    MAX_RECENT, MAX_SWATCHES_PER_SET, StoredLibrary, StoredPicked, StoredStop, StoredSwatchSet,
    load, save_to,
};
use gpui_kit::*;

/// One color value as picked/stored in the library:
/// a solid RGBA, or a two-stop gradient. The gradient
/// angle is deliberately not part of the library value
/// (the settings DTO never stored it — legacy parity):
/// applying a gradient swatch keeps the field's current
/// angle, and only the two stop colors round-trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickedColor {
    Solid([u8; 4]),
    Gradient { a: [u8; 4], b: [u8; 4] },
}

impl PickedColor {
    /// The persisted DTO (gradient stops at offsets 0/1).
    pub(crate) fn to_stored(self) -> StoredPicked {
        match self {
            PickedColor::Solid(rgba) => StoredPicked::Solid { rgba },
            PickedColor::Gradient { a, b } => StoredPicked::Gradient {
                stops: vec![
                    StoredStop {
                        offset: 0.0,
                        rgba: a,
                    },
                    StoredStop {
                        offset: 1.0,
                        rgba: b,
                    },
                ],
            },
        }
    }

    /// Adapter from the persisted DTO. Gradients that are
    /// not exactly two stops are dropped (the legacy
    /// `ui/src/color.rs` adapter parity: the settings DTO
    /// layer keeps malformed gradients, this picker-side
    /// conversion is the single place that rejects them).
    /// Stop offsets are ignored beyond arity — the domain
    /// `EntryStyle` gradient is two colors plus an angle.
    pub(crate) fn from_stored(picked: &StoredPicked) -> Option<Self> {
        match picked {
            StoredPicked::Solid { rgba } => Some(PickedColor::Solid(*rgba)),
            StoredPicked::Gradient { stops } => match stops.as_slice() {
                [first, second] => Some(PickedColor::Gradient {
                    a: first.rgba,
                    b: second.rgba,
                }),
                _ => None,
            },
        }
    }
}

/// GPUI-global holder for the one shared library handle
/// (plan 4.1: instantiated once, cloned everywhere).
struct SharedColorLibrary(Entity<ColorLibrary>);

impl Global for SharedColorLibrary {}

/// Retained swatch sets + recents + active set, backed
/// by the settings store's `StoredLibrary` DTO and
/// persisted to `color_library.json` on every change.
pub(crate) struct ColorLibrary {
    stored: StoredLibrary,
    path: PathBuf,
}

impl ColorLibrary {
    /// Load the library from the default path (missing
    /// or corrupt file yields the sanitized default).
    pub(crate) fn new() -> Self {
        Self {
            stored: load(),
            path: easyscanlate_settings::color_library::library_path(),
        }
    }

    /// Build from an explicit snapshot + file path
    /// (tests; production goes through [`Self::shared`]).
    /// The snapshot is sanitized so the invariants the
    /// picker relies on (non-empty sets, clamped active
    /// tab, capped lists) always hold.
    #[cfg(test)]
    pub(crate) fn with_stored(stored: StoredLibrary, path: PathBuf) -> Self {
        Self {
            stored: stored.sanitized(),
            path,
        }
    }

    /// The one application-wide library handle: returns
    /// the GPUI-global entity, creating (and loading) it
    /// on first use. Every `ProjectEditor`/`StylingPanel`
    /// clones this handle — never a per-editor copy — so
    /// swatches and recents are shared across tabs.
    pub(crate) fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<SharedColorLibrary>() {
            return shared.0.clone();
        }
        let library = cx.new(|_| Self::new());
        cx.set_global(SharedColorLibrary(library.clone()));
        library
    }

    /// The persisted snapshot (read-only view for render).
    pub(crate) fn stored(&self) -> &StoredLibrary {
        &self.stored
    }

    /// Record `picked` as the most recent color:
    /// deduped (an existing equal entry moves to the
    /// front), newest first, capped at `MAX_RECENT`.
    /// Returns whether the list changed. Pure mutation —
    /// the owning caller persists + notifies (see the
    /// picker entity in `panels/styling/color_field.rs`).
    pub(crate) fn record_recent(&mut self, picked: PickedColor) -> bool {
        let stored = picked.to_stored();
        if self.stored.recents.first() == Some(&stored) {
            return false;
        }
        self.stored.recents.retain(|recent| recent != &stored);
        self.stored.recents.insert(0, stored);
        self.stored.recents.truncate(MAX_RECENT);
        true
    }

    /// Add `picked` to the front of the active swatch
    /// set (newest first), deduped and capped at
    /// `MAX_SWATCHES_PER_SET` (the oldest swatch drops
    /// off the end). Returns whether the set changed.
    pub(crate) fn add_to_active_set(&mut self, picked: PickedColor) -> bool {
        let stored = picked.to_stored();
        let active = self
            .stored
            .active_tab
            .min(self.stored.sets.len().saturating_sub(1));
        let Some(set) = self.stored.sets.get_mut(active) else {
            return false;
        };
        if set.colors.contains(&stored) {
            return false;
        }
        set.colors.insert(0, stored);
        set.colors.truncate(MAX_SWATCHES_PER_SET);
        true
    }

    /// Select the active swatch set, clamped to the
    /// available sets. Returns whether it changed.
    pub(crate) fn set_active_tab(&mut self, index: usize) -> bool {
        let index = index.min(self.stored.sets.len().saturating_sub(1));
        if index == self.stored.active_tab {
            return false;
        }
        self.stored.active_tab = index;
        true
    }

    /// Create a new empty swatch set named `name` and
    /// select it (iced `add_swatch_set` parity): the name
    /// is trimmed and a blank one is ignored, leaving the
    /// library untouched. Returns whether a set was added.
    pub(crate) fn add_set(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        self.stored.sets.push(StoredSwatchSet {
            name: name.to_owned(),
            colors: Vec::new(),
        });
        self.stored.active_tab = self.stored.sets.len() - 1;
        true
    }

    /// Remove the swatch set at `index`, refusing the last
    /// remaining set (iced `swatch_remove_index`: a single
    /// real tab cannot be closed). The active tab follows
    /// iced exactly: the removed index clamped to the new
    /// last set, not the previously active set. Returns
    /// whether a set was removed.
    pub(crate) fn remove_set(&mut self, index: usize) -> bool {
        if self.stored.sets.len() <= 1 || index >= self.stored.sets.len() {
            return false;
        }
        self.stored.sets.remove(index);
        self.stored.active_tab = index.min(self.stored.sets.len() - 1);
        true
    }

    /// Persist the current snapshot (sanitized) to the
    /// library file, creating parent directories.
    /// Best-effort, matching the styling panel's preset
    /// persistence precedent: a failed write keeps the
    /// in-memory library and is dropped here.
    pub(crate) fn persist(&self) {
        let _ = save_to(&self.path, &self.stored);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyscanlate_settings::color_library::{
        MAX_RECENT, MAX_SWATCHES_PER_SET, StoredLibrary, StoredPicked, StoredStop, StoredSwatchSet,
        load_from, save_to,
    };

    use super::{ColorLibrary, PickedColor};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn library_with(
        sets: Vec<StoredSwatchSet>,
        recents: Vec<StoredPicked>,
        active: usize,
    ) -> ColorLibrary {
        ColorLibrary::with_stored(
            StoredLibrary {
                sets,
                recents,
                active_tab: active,
            },
            PathBuf::from("color_library_test.json"),
        )
    }

    #[test]
    fn picked_color_round_trips_through_stored() {
        for picked in [
            PickedColor::Solid(RED),
            PickedColor::Gradient { a: RED, b: BLUE },
        ] {
            assert_eq!(PickedColor::from_stored(&picked.to_stored()), Some(picked));
        }
    }

    #[test]
    fn from_stored_drops_malformed_gradients() {
        // One-stop and three-stop gradients are skipped by
        // the picker adapter (settings keeps them as-is).
        for stops in [
            vec![StoredStop {
                offset: 0.0,
                rgba: RED,
            }],
            vec![
                StoredStop {
                    offset: 0.0,
                    rgba: RED,
                },
                StoredStop {
                    offset: 0.5,
                    rgba: GREEN,
                },
                StoredStop {
                    offset: 1.0,
                    rgba: BLUE,
                },
            ],
            Vec::new(),
        ] {
            let stored = StoredPicked::Gradient { stops };
            assert_eq!(PickedColor::from_stored(&stored), None);
        }
    }

    #[test]
    fn recents_dedup_move_to_front_and_cap() {
        let mut lib = library_with(
            vec![StoredSwatchSet {
                name: "Default".to_string(),
                colors: Vec::new(),
            }],
            Vec::new(),
            0,
        );
        assert!(lib.record_recent(PickedColor::Solid(RED)));
        assert!(lib.record_recent(PickedColor::Solid(GREEN)));
        // Re-recording the front entry is a no-op.
        assert!(!lib.record_recent(PickedColor::Solid(GREEN)));
        // Re-recording an older entry moves it to the front.
        assert!(lib.record_recent(PickedColor::Solid(RED)));
        assert_eq!(
            lib.stored().recents,
            vec![
                StoredPicked::Solid { rgba: RED },
                StoredPicked::Solid { rgba: GREEN },
            ]
        );

        for i in 0..MAX_RECENT {
            lib.record_recent(PickedColor::Solid([i as u8, 0, 0, 255]));
        }
        assert_eq!(lib.stored().recents.len(), MAX_RECENT);
        assert_eq!(
            lib.stored().recents[0],
            StoredPicked::Solid {
                rgba: [(MAX_RECENT - 1) as u8, 0, 0, 255]
            }
        );
    }

    #[test]
    fn add_to_active_set_dedups_prepends_and_clamps_tab() {
        let mut lib = library_with(
            vec![
                StoredSwatchSet {
                    name: "One".to_string(),
                    colors: vec![StoredPicked::Solid { rgba: BLUE }],
                },
                StoredSwatchSet {
                    name: "Two".to_string(),
                    colors: Vec::new(),
                },
            ],
            Vec::new(),
            99,
        );
        // Sanitized on intake: active tab clamped to last set.
        assert_eq!(lib.stored().active_tab, 1);
        assert!(lib.add_to_active_set(PickedColor::Solid(RED)));
        assert!(!lib.add_to_active_set(PickedColor::Solid(RED)));
        assert!(lib.set_active_tab(0));
        assert!(!lib.set_active_tab(0));
        assert!(lib.add_to_active_set(PickedColor::Gradient { a: RED, b: GREEN }));
        let set = &lib.stored().sets[0];
        assert_eq!(set.colors.len(), 2);
        assert_eq!(
            set.colors[0],
            PickedColor::Gradient { a: RED, b: GREEN }.to_stored()
        );
    }

    #[test]
    fn add_to_active_set_caps_at_max_swatches() {
        let mut lib = library_with(
            vec![StoredSwatchSet {
                name: "Default".to_string(),
                colors: (0..MAX_SWATCHES_PER_SET)
                    .map(|i| StoredPicked::Solid {
                        rgba: [i as u8, 0, 0, 255],
                    })
                    .collect(),
            }],
            Vec::new(),
            0,
        );
        assert!(lib.add_to_active_set(PickedColor::Solid([200, 0, 0, 255])));
        assert_eq!(lib.stored().sets[0].colors.len(), MAX_SWATCHES_PER_SET);
        assert_eq!(
            lib.stored().sets[0].colors[0],
            StoredPicked::Solid {
                rgba: [200, 0, 0, 255]
            }
        );
        // The oldest swatch dropped off the end.
        assert!(!lib.stored().sets[0].colors.contains(&StoredPicked::Solid {
            rgba: [(MAX_SWATCHES_PER_SET - 1) as u8, 0, 0, 255]
        }));
    }

    #[test]
    fn add_set_trims_names_selects_the_new_set_and_ignores_blanks() {
        let mut lib = library_with(
            vec![StoredSwatchSet {
                name: "Default".to_string(),
                colors: vec![StoredPicked::Solid { rgba: RED }],
            }],
            Vec::new(),
            0,
        );
        // A blank name leaves the library as it was (iced
        // ignored empty submissions instead of adding a tab).
        assert!(!lib.add_set("   "));
        assert_eq!(lib.stored().sets.len(), 1);
        assert!(lib.add_set("  Ink  "));
        assert_eq!(lib.stored().sets.len(), 2);
        assert_eq!(lib.stored().sets[1].name, "Ink");
        assert!(lib.stored().sets[1].colors.is_empty());
        // The new set becomes the active one.
        assert_eq!(lib.stored().active_tab, 1);
        assert!(lib.add_set("Shade"));
        assert_eq!(lib.stored().active_tab, 2);
    }

    #[test]
    fn remove_set_refuses_the_last_set_and_follows_iced_active_tab() {
        let set = |name: &str| StoredSwatchSet {
            name: name.to_string(),
            colors: Vec::new(),
        };
        let mut lib = library_with(vec![set("One"), set("Two"), set("Three")], Vec::new(), 0);
        // Removing the last set while "One" is active still
        // selects iced's clamped index (len - 2), not the
        // pane's previous active tab.
        assert!(lib.remove_set(2));
        assert_eq!(lib.stored().sets.len(), 2);
        assert_eq!(lib.stored().active_tab, 1);
        assert!(lib.remove_set(0));
        assert_eq!(lib.stored().sets.len(), 1);
        assert_eq!(lib.stored().active_tab, 0);
        // The last real set cannot be closed, and an
        // out-of-range index is a no-op.
        assert!(!lib.remove_set(0));
        assert!(!lib.remove_set(5));
        assert_eq!(lib.stored().sets.len(), 1);
    }

    #[test]
    fn persist_round_trips_through_file() {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-color-library-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("color_library.json");
        let mut lib = ColorLibrary::with_stored(
            StoredLibrary {
                sets: vec![StoredSwatchSet {
                    name: "Mine".to_string(),
                    colors: vec![StoredPicked::Solid { rgba: RED }],
                }],
                recents: Vec::new(),
                active_tab: 0,
            },
            path.clone(),
        );
        assert!(lib.record_recent(PickedColor::Gradient { a: RED, b: BLUE }));
        lib.persist();
        assert_eq!(load_from(&path), lib.stored().clone());
        // The settings-level save agrees with the entity path.
        save_to(&path, lib.stored()).unwrap();
        assert_eq!(load_from(&path).recents.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
