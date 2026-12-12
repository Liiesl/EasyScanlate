//! Platform-level integrations owned by the app binary (issue
//! #157): pure routing helpers for OS-provided input that no
//! feature module should own. P7-03 (#158) adds the shell-owned
//! update flow beside it: framework-aware adapters over the
//! framework-independent service handles in shell/services.rs.

pub(crate) mod file_drop;
pub(crate) mod single_instance;
pub(crate) mod updater;
