//! Feature crates composed by the shell (plan section 3.2, extraction completed in #165).
//!
//! The implementation lives in one crate per capability; this module re-exports them so the
//! shell's existing `crate::features::<name>` paths stay stable and the shell is a composition
//! layer only.

pub use easyscanlate_home as home;
pub use easyscanlate_onboarding as onboarding;
pub use easyscanlate_project as project;
pub use easyscanlate_settings_ui as settings_ui;
