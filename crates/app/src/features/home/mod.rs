//! Home feature (plan section 3.2: module-first inside the GPUI
//! binary until a crate boundary pays off).
//!
//! P1-08 (#93) lands only the placeholder view here; the real
//! HomeView (project list / recents) is P3-01 (#104). The shell
//! gates on onboarding completion and dispatches here; feature
//! logic will live behind this boundary, never in the shell.

pub(crate) mod placeholder;

// Re-exported as the feature boundary for the shell, which
// composes this placeholder until the real HomeView lands.
pub(crate) use placeholder::HomePlaceholder;
