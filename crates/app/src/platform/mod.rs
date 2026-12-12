//! Platform-level integrations owned by the app binary (issues
//! #157, #159): pure routing helpers for OS-provided input and
//! the one in-window error-dialog service, neither of which any
//! single feature module should own. P7-03 (#158) adds the shell-owned
//! update flow beside it: framework-aware adapters over the
//! framework-independent service handles in shell/services.rs.

// The error-dialog service (errors.rs, #159) is consumed by
// the feature failure paths (io open/save, translation
// exchange, Save All, pipeline engine failures) and its
// mounted tests; the direct-window entry points are test-only,
// so the allow stays (the settings_state seam precedent).
#[allow(dead_code)]
pub(crate) mod errors;
pub(crate) mod file_drop;
pub(crate) mod single_instance;
pub(crate) mod updater;
