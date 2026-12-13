//! Feature-flag availability matrix for the GPUI binary
//! (issue #155, P6-08; wired by #267; plan section 6.1 /
//! Phase 6): the one
//! mapping from build features to subsystem availability, so a
//! disabled subsystem shows the legacy "not available in this
//! build" state instead of running.
//!
//! Legacy root-package features (workspace root Cargo.toml)
//! mapped onto the GPUI app package (crates/app/Cargo.toml):
//!
//! - ocr -> ocr (forwards easyscanlate-engine-pool/ocr)
//! - segment -> segment (forwards easyscanlate-engine-pool/segment)
//! - styling -> styling (forwards easyscanlate-engine-pool/styling)
//! - inpaint -> inpaint (forwards easyscanlate-engine-pool/inpaint)
//! - models -> models (optional model-store + tokio deps)
//! - updates -> updates (optional velopack dep, Windows)
//! - file-assoc -> file-assoc (optional winreg dep, Windows)
//! - test-ui -> test-ui (empty in both packages: links no
//!   engine crates; the fake tab / fake engines still run)
//! - translation -> no GPUI feature: the translation crate is
//!   an unconditional dependency of the GPUI binary, so
//!   translation is always available in this build graph.
//! - directml -> no GPUI feature: the engine pool forwards
//!   directml to the OCR/segment/inpaint crates, but the GPUI
//!   binary never enables it, so DirectML acceleration is
//!   unavailable in the GPUI build today. Pinned by tests so
//!   adding the switch later is a deliberate matrix change.
//!
//! Unavailable wording follows the legacy status strings where
//! they exist ("OCR is not available in this build." in legacy
//! src/app/ocr.rs and pipeline.rs, "Inpaint is not available in
//! this build." in legacy src/app/inpaint.rs and runs/inpaint.rs,
//! "Updates are not available in this build." in
//! platform/updater.rs); subsystems without a legacy status
//! string (segment/styling were silent no-ops when disabled)
//! get the same canonical sentence here.
//!
//! Consumers (#267): the project command policy
//! (features/project/commands.rs) gates the run commands -
//! StartOcr, Translate, RetranslateEntry, and ManualStart for
//! each manual mode - on availability and reports the legacy
//! sentence on the status line when a dispatch is refused by
//! the build; the actions bar disables Start OCR and shows the
//! same sentence as its tooltip in feature-off builds. A
//! project with no status of its own also names the first
//! unavailable editor run subsystem (first_unavailable). The
//! test suite pins the matrix per feature combo, including one
//! explicit set per subsystem.

/// One switchable subsystem of the legacy root package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Subsystem {
    Ocr,
    Segment,
    Styling,
    Inpaint,
    Translation,
    Directml,
    Updates,
    Models,
    FileAssoc,
}

impl Subsystem {
    /// Every mapped subsystem, in legacy default order.
    pub(crate) const ALL: [Subsystem; 9] = [
        Subsystem::Ocr,
        Subsystem::Inpaint,
        Subsystem::Styling,
        Subsystem::Translation,
        Subsystem::Segment,
        Subsystem::Directml,
        Subsystem::FileAssoc,
        Subsystem::Updates,
        Subsystem::Models,
    ];

    /// Display name used in status text.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Subsystem::Ocr => "OCR",
            Subsystem::Segment => "SFX segment filter",
            Subsystem::Styling => "Style detection",
            Subsystem::Inpaint => "Inpaint",
            Subsystem::Translation => "Translation",
            Subsystem::Directml => "DirectML acceleration",
            Subsystem::Updates => "Updates",
            Subsystem::Models => "Model downloads",
            Subsystem::FileAssoc => "File association",
        }
    }

    /// The legacy unavailable status sentence for this subsystem.
    pub(crate) fn unavailable_message(self) -> &'static str {
        match self {
            // Legacy wording (src/app/ocr.rs, pipeline.rs).
            Subsystem::Ocr => "OCR is not available in this build.",
            Subsystem::Segment => "SFX segment filter is not available in this build.",
            Subsystem::Styling => "Style detection is not available in this build.",
            // Legacy wording (src/app/inpaint.rs, runs/inpaint.rs).
            Subsystem::Inpaint => "Inpaint is not available in this build.",
            Subsystem::Translation => "Translation is not available in this build.",
            Subsystem::Directml => "DirectML acceleration is not available in this build.",
            // Legacy wording (platform/updater.rs).
            Subsystem::Updates => "Updates are not available in this build.",
            Subsystem::Models => "Model downloads are not available in this build.",
            Subsystem::FileAssoc => "File association is not available in this build.",
        }
    }
}

/// One build's feature switches, independent of how they were
/// derived: current() reads the compile-time features, tests
/// construct sets directly to pin every combination.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FeatureSet {
    pub(crate) ocr: bool,
    pub(crate) segment: bool,
    pub(crate) styling: bool,
    pub(crate) inpaint: bool,
    pub(crate) translation: bool,
    pub(crate) directml: bool,
    pub(crate) updates: bool,
    pub(crate) models: bool,
    pub(crate) file_assoc: bool,
}

impl FeatureSet {
    /// Every switch on: the fully enabled reference build the
    /// availability and command-policy tests flip one subsystem
    /// off from. Test-only: no shipped build enables DirectML
    /// today (module docs).
    #[cfg(test)]
    pub(crate) const ALL_ON: FeatureSet = FeatureSet {
        ocr: true,
        segment: true,
        styling: true,
        inpaint: true,
        translation: true,
        directml: true,
        updates: true,
        models: true,
        file_assoc: true,
    };

    /// The running binary's switches. Mirrors crates/app/Cargo.toml:
    /// engine/model/update/file-assoc switches are real features;
    /// translation has no switch (unconditional dep); directml is
    /// never forwarded by the GPUI binary.
    pub(crate) fn current() -> Self {
        Self {
            ocr: cfg!(feature = "ocr"),
            segment: cfg!(feature = "segment"),
            styling: cfg!(feature = "styling"),
            inpaint: cfg!(feature = "inpaint"),
            translation: true,
            directml: false,
            updates: cfg!(feature = "updates"),
            models: cfg!(feature = "models"),
            file_assoc: cfg!(feature = "file-assoc"),
        }
    }

    /// Whether this set enables subsystem.
    pub(crate) fn enabled(self, subsystem: Subsystem) -> bool {
        match subsystem {
            Subsystem::Ocr => self.ocr,
            Subsystem::Segment => self.segment,
            Subsystem::Styling => self.styling,
            Subsystem::Inpaint => self.inpaint,
            Subsystem::Translation => self.translation,
            Subsystem::Directml => self.directml,
            Subsystem::Updates => self.updates,
            Subsystem::Models => self.models,
            Subsystem::FileAssoc => self.file_assoc,
        }
    }
}

/// Availability of one subsystem in one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Availability {
    Available,
    /// Disabled in this build; carries the status sentence to show.
    Unavailable(&'static str),
}

impl Availability {
    pub(crate) fn is_available(self) -> bool {
        matches!(self, Availability::Available)
    }

    /// The status sentence when unavailable, None when available.
    pub(crate) fn message(self) -> Option<&'static str> {
        match self {
            Availability::Available => None,
            Availability::Unavailable(message) => Some(message),
        }
    }
}

/// The availability of subsystem under set.
pub(crate) fn availability(set: FeatureSet, subsystem: Subsystem) -> Availability {
    if set.enabled(subsystem) {
        Availability::Available
    } else {
        Availability::Unavailable(subsystem.unavailable_message())
    }
}

/// The full matrix for set, one row per subsystem, in
/// Subsystem::ALL order (the settings/shell surface iterates
/// this to render unavailable states).
pub(crate) fn matrix(set: FeatureSet) -> [(Subsystem, Availability); 9] {
    let mut rows = [(Subsystem::Ocr, Availability::Available); 9];
    for (row, subsystem) in rows.iter_mut().zip(Subsystem::ALL) {
        *row = (subsystem, availability(set, subsystem));
    }
    rows
}

/// The first unavailable subsystem among `subsystems`, with its
/// status sentence, in Subsystem::ALL order. The project editor
/// uses this to name one build limitation in an otherwise empty
/// status line; the command policy keeps consulting
/// availability() directly at its gates.
pub(crate) fn first_unavailable(set: FeatureSet, subsystems: &[Subsystem]) -> Option<&'static str> {
    matrix(set)
        .into_iter()
        .filter(|(subsystem, _)| subsystems.contains(subsystem))
        .find_map(|(_, state)| state.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fully_enabled_set_makes_every_subsystem_available() {
        let set = FeatureSet::ALL_ON;
        for subsystem in Subsystem::ALL {
            assert_eq!(
                availability(set, subsystem),
                Availability::Available,
                "{} must be available when its switch is on",
                subsystem.name()
            );
            assert_eq!(availability(set, subsystem).message(), None);
        }
    }

    #[test]
    fn lean_set_makes_every_subsystem_unavailable_with_a_message() {
        // The --no-default-features --features test-ui shape:
        // every switch off.
        let set = FeatureSet::default();
        for subsystem in Subsystem::ALL {
            let state = availability(set, subsystem);
            assert!(
                !state.is_available(),
                "{} must be unavailable",
                subsystem.name()
            );
            let message = state.message().expect("unavailable carries a message");
            assert!(
                message.contains("not available in this build"),
                "legacy unavailable wording for {}: {message}",
                subsystem.name()
            );
            assert_eq!(message, subsystem.unavailable_message());
        }
    }

    #[test]
    fn legacy_unavailable_wording_is_pinned() {
        // Exact legacy status sentences must not drift.
        assert_eq!(
            Subsystem::Ocr.unavailable_message(),
            "OCR is not available in this build."
        );
        assert_eq!(
            Subsystem::Inpaint.unavailable_message(),
            "Inpaint is not available in this build."
        );
        assert_eq!(
            Subsystem::Updates.unavailable_message(),
            "Updates are not available in this build."
        );
    }

    #[test]
    fn each_switch_controls_exactly_its_subsystem() {
        // Flip one switch at a time on the lean set: only that
        // subsystem becomes available.
        let toggles: [(Subsystem, fn(&mut FeatureSet)); 9] = [
            (Subsystem::Ocr, |s| s.ocr = true),
            (Subsystem::Segment, |s| s.segment = true),
            (Subsystem::Styling, |s| s.styling = true),
            (Subsystem::Inpaint, |s| s.inpaint = true),
            (Subsystem::Translation, |s| s.translation = true),
            (Subsystem::Directml, |s| s.directml = true),
            (Subsystem::Updates, |s| s.updates = true),
            (Subsystem::Models, |s| s.models = true),
            (Subsystem::FileAssoc, |s| s.file_assoc = true),
        ];
        assert_eq!(toggles.len(), Subsystem::ALL.len());
        for (subsystem, flip) in toggles {
            let mut set = FeatureSet::default();
            flip(&mut set);
            for other in Subsystem::ALL {
                assert_eq!(
                    availability(set, other).is_available(),
                    other == subsystem,
                    "flipping {} must only enable itself (checking {})",
                    subsystem.name(),
                    other.name()
                );
            }
        }
    }

    #[test]
    fn each_subsystem_flips_with_its_own_explicit_feature_set() {
        // The other direction from the lean-plus-one test: start
        // fully enabled and switch exactly one subsystem off.
        // Every subsystem therefore has an explicit set that
        // differs only in its own switch.
        let toggles: [(Subsystem, fn(&mut FeatureSet)); 9] = [
            (Subsystem::Ocr, |s| s.ocr = false),
            (Subsystem::Segment, |s| s.segment = false),
            (Subsystem::Styling, |s| s.styling = false),
            (Subsystem::Inpaint, |s| s.inpaint = false),
            (Subsystem::Translation, |s| s.translation = false),
            (Subsystem::Directml, |s| s.directml = false),
            (Subsystem::Updates, |s| s.updates = false),
            (Subsystem::Models, |s| s.models = false),
            (Subsystem::FileAssoc, |s| s.file_assoc = false),
        ];
        assert_eq!(toggles.len(), Subsystem::ALL.len());
        for (subsystem, flip) in toggles {
            let mut set = FeatureSet::ALL_ON;
            flip(&mut set);
            assert_eq!(
                availability(set, subsystem),
                Availability::Unavailable(subsystem.unavailable_message()),
                "{} must be unavailable when only its switch is off",
                subsystem.name()
            );
            for other in Subsystem::ALL {
                if other != subsystem {
                    assert!(
                        availability(set, other).is_available(),
                        "switching {} off must not touch {}",
                        subsystem.name(),
                        other.name()
                    );
                }
            }
        }
    }

    #[test]
    fn current_matches_the_compile_time_features() {
        // The running binary's matrix must agree with its cargo
        // features for every real switch, under any feature combo
        // CI builds (default, test-ui, single-subsystem).
        let current = FeatureSet::current();
        assert_eq!(current.ocr, cfg!(feature = "ocr"));
        assert_eq!(current.segment, cfg!(feature = "segment"));
        assert_eq!(current.styling, cfg!(feature = "styling"));
        assert_eq!(current.inpaint, cfg!(feature = "inpaint"));
        assert_eq!(current.updates, cfg!(feature = "updates"));
        assert_eq!(current.models, cfg!(feature = "models"));
        assert_eq!(current.file_assoc, cfg!(feature = "file-assoc"));
        for subsystem in Subsystem::ALL {
            assert_eq!(
                availability(current, subsystem).is_available(),
                current.enabled(subsystem),
                "matrix agrees with the set for {}",
                subsystem.name()
            );
        }
    }

    #[test]
    fn translation_is_always_available_and_directml_never_forwarded() {
        // Documented mapping gaps (module docs): the GPUI binary
        // links the translation crate unconditionally, and never
        // enables the pool's directml forwarding. If either ever
        // changes, this test must be updated deliberately.
        let current = FeatureSet::current();
        assert!(current.translation);
        assert_eq!(
            availability(current, Subsystem::Translation),
            Availability::Available
        );
        assert!(!current.directml);
        assert_eq!(
            availability(current, Subsystem::Directml),
            Availability::Unavailable(Subsystem::Directml.unavailable_message())
        );
    }

    #[test]
    fn first_unavailable_skips_unlisted_subsystems_and_keeps_all_order() {
        let editor = [
            Subsystem::Ocr,
            Subsystem::Inpaint,
            Subsystem::Styling,
            Subsystem::Translation,
            Subsystem::Segment,
        ];
        assert_eq!(first_unavailable(FeatureSet::ALL_ON, &editor), None);

        // ALL order: Inpaint precedes Styling, so two missing
        // stages report the earlier one.
        let mut set = FeatureSet::ALL_ON;
        set.inpaint = false;
        set.styling = false;
        assert_eq!(
            first_unavailable(set, &editor),
            Some(Subsystem::Inpaint.unavailable_message())
        );

        // Subsystems outside the editor's run set never win,
        // even when the build misses them.
        let mut non_editor = FeatureSet::ALL_ON;
        non_editor.directml = false;
        non_editor.updates = false;
        non_editor.models = false;
        non_editor.file_assoc = false;
        assert_eq!(first_unavailable(non_editor, &editor), None);

        // A lean build reports the first editor stage it lacks.
        assert_eq!(
            first_unavailable(FeatureSet::default(), &editor),
            Some(Subsystem::Ocr.unavailable_message())
        );
    }

    #[test]
    fn matrix_covers_every_subsystem_exactly_once() {
        let rows = matrix(FeatureSet::ALL_ON);
        assert_eq!(rows.len(), Subsystem::ALL.len());
        for (idx, subsystem) in Subsystem::ALL.iter().enumerate() {
            assert_eq!(rows[idx].0, *subsystem, "row {idx} keeps ALL order");
            assert_eq!(rows[idx].1, Availability::Available);
        }
        // And under the lean set every row carries its message.
        for (subsystem, state) in matrix(FeatureSet::default()) {
            assert_eq!(
                state,
                Availability::Unavailable(subsystem.unavailable_message())
            );
        }
    }
}
