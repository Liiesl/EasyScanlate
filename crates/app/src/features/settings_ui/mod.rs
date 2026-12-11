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
//! Seams for the issues this one blocks, deliberately not
//! built here:
//!
//! - #110: the field-descriptor registry and tab stubs,
//!   keyed by navigation::SettingsTab and filtered by the
//!   retained query in search.rs; it replaces the body
//!   placeholder in view.rs.
//! - #111-#116: one module per tab body behind that registry.
//! - #117: Manage Models opens as a nested dialog above
//!   Settings through the same Root layer; SettingsView's
//!   stored DialogId keeps its own close targeted meanwhile.
//! - #119: the settings write helper, writing through the
//!   shell-owned Entity<SettingsState> handle stored on
//!   SettingsView (ADR-0001 D7).

pub(crate) mod navigation;
pub(crate) mod search;
pub(crate) mod view;

// Re-exported as the feature boundary for the shell, which owns
// the one SettingsView entity and opens it from its chrome.
#[allow(unused_imports)]
pub(crate) use view::{SettingsView, SettingsViewEvent};
