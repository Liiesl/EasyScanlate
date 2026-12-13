//! Platform-level integrations owned by the app binary (issues #157, #159).
//!
//! The error-dialog service and the update flow moved to the app-kit and updater crates (#165);
//! the aliases keep the historical `crate::platform::errors` / `crate::platform::updater` paths
//! stable for the shell and its tests.

pub(crate) use easyscanlate_app_kit::{errors, file_drop};
pub(crate) use easyscanlate_updater as updater;

pub(crate) mod single_instance;
