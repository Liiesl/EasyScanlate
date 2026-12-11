//! Onboarding feature (plan section 3.2: module-first inside the
//! GPUI binary until a crate boundary pays off).
//!
//! P1-08 (#93) lands only the placeholder view here; the real
//! onboarding wizard is P3-15 (#118). The shell gate reads the
//! settings store and dispatches here while onboarding is
//! incomplete; wizard state will live behind this boundary.

pub(crate) mod placeholder;

// Re-exported as the feature boundary for the shell gate.
pub(crate) use placeholder::OnboardingPlaceholder;
