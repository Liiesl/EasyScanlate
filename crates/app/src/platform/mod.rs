//! Platform-level integrations owned by the app binary (issue
//! #157): pure routing helpers for OS-provided input that no
//! feature module should own.

pub(crate) mod file_drop;
pub(crate) mod single_instance;
