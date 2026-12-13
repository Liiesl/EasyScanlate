//! Settings UI feature (plan section 3.2: module-first inside
//! the GPUI binary until a crate boundary pays off).
//!
//! #109 (P3-06) lands the shell here: view.rs is the retained
//! SettingsView entity hosted through the window's single
//! Root (window.open_dialog), navigation.rs owns the tab
//! set/order, the active tab, and per-tab scroll handles, and
//! search.rs owns the retained search InputState. The shell
//! owns the one Entity<SettingsView> and opens it from its
//! title-bar Settings button, passing the invoking focus handle
//! so close restores focus (guide: coding-guides Root/dialog
//! sections; NewProjectDialog precedent #106).
//!
//! #110 lands the field-descriptor registry (registry.rs)
//! and six tab stubs (tabs/), keyed by
//! navigation::SettingsTab and filtered by the retained
//! query in search.rs; view.rs renders matching descriptors
//! lazily and delegates bodies to the stubs.
//!
//! Seams for later issues, deliberately not built here:
//!
//! - #111-#116: real fields in each tab module behind that
//!   registry (fill its DESCRIPTORS slice, replace its stub).
//! - #117: Manage Models (manage_models.rs) is retained on
//!   SettingsView and opens as a nested dialog above Settings
//!   through the same Root layer; SettingsView's stored
//!   DialogId keeps its own close targeted meanwhile.
//! - #115: the Connect dialog (connect.rs) is retained on
//!   the Translation tab and opens nested above Settings
//!   through the same Root layer; its field body
//!   (ConnectDialogContent) is the RenderOnce seam the
//!   onboarding translation step reuses (#118).
//! - #119: the settings write helper (write.rs) is the one
//!   foreground write path through the shell-owned
//!   Entity<SettingsState> handle stored on SettingsView
//!   (ADR-0001 D7); see
//!   docs-internal/decisions/settings-notifications.md.

pub(crate) mod card;
pub(crate) mod connect;
pub(crate) mod form;
pub(crate) mod manage_models;
pub(crate) mod navigation;
pub(crate) mod registry;
pub(crate) mod search;
pub(crate) mod tabs;
pub(crate) mod view;
pub(crate) mod write;

// Re-exported as the feature boundary for the shell, which owns
// the one SettingsView entity and opens it from its chrome.
#[allow(unused_imports)]
pub(crate) use view::{SettingsView, SettingsViewEvent};
