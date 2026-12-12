//! Platform-level integrations owned by the app binary (issues
//! #157, #159): pure routing helpers for OS-provided input and
//! the one in-window error-dialog service, neither of which any
//! single feature module should own. P7-03 (#158) adds the shell-owned
//! update flow beside it: framework-aware adapters over the
//! framework-independent service handles in shell/services.rs.

// The error-dialog service (errors.rs, #159) is consumed by
// its mounted tests today; feature callers routing their
// blocking failures through it land per-feature. Allow dead
// code until then (the settings_state seam in main.rs).
#[allow(dead_code)]
pub(crate) mod errors;
pub(crate) mod file_drop;
pub(crate) mod single_instance;
pub(crate) mod updater;
