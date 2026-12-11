//! Feature modules of the GPUI binary (plan section 3.2:
//! module-first inside `crates/app` until a crate boundary
//! pays off). Each feature owns its entities; the shell in
//! `crate::shell` depends on features, not the reverse.

// The project model entity is exercised by its own tests from
// day one, but its editor consumer lands in a later Phase 2/3
// issue; allow dead code on the feature until then so the
// check build stays warning-free without fake callers.
#[allow(dead_code)]
pub(crate) mod project;

// P1-08 (#93) placeholder views, hosted by the shell onboarding
// gate (shell/mod.rs). The real HomeView (#104) and onboarding
// wizard (#118) land in their own issues behind these boundaries.
pub(crate) mod home;
pub(crate) mod onboarding;

// P3-06 (#109) SettingsView shell: retained entity, Root dialog
// host, tab navigation, and search. The shell owns the one
// Entity<SettingsView> and opens it from the title bar; tab
// bodies and field descriptors land in #110+ behind this
// boundary. Allow dead code on internal seams (accessors the
// later issues consume) until then (project precedent).
#[allow(dead_code)]
pub(crate) mod settings_ui;
