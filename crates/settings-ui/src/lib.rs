//! Settings UI feature crate.
//!
//! Owns `SettingsView`, its navigation, tabs, Manage Models, and the Connect dialog wrapper. The
//! shell opens it through the window's Root; the Project/Advanced/OCR tabs may read the active
//! project one-way through the project crate. Project code never depends on this crate (SettingsTab
//! and the foreground write helper live in easyscanlate-settings-state).

pub(crate) mod card;
pub mod connect;
pub(crate) mod form;
pub(crate) mod manage_models;
pub mod navigation;
pub(crate) mod registry;
pub(crate) mod search;
pub mod tabs;
pub mod view;

pub use view::{SettingsView, SettingsViewEvent};
