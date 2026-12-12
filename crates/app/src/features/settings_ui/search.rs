//! Retained settings search input (issue #109, plan section 8.5).
//!
//! The search box is settings-wide (legacy parity: the sidebar
//! search at the top of ui/src/settings.rs, placeholder
//! "Filter settings...", caption "Search all settings").
//! A non-empty query switches the legacy body to a global
//! filtered view across tabs; the descriptor filtering itself
//! is issue #110's registry work.
//!
//! This module owns only the retained InputState and the raw
//! query accessors the view and that later registry consume:
//! the InputState entity is created exactly once in
//! SettingsSearch::new and never recreated by render, so typed
//! text and focus survive re-renders, tab switches, and dialog
//! close/reopen cycles. Query normalization and keyword
//! matching (legacy normalize_for_search/matches_query) land
//! with the #110 descriptor registry, which reads query() here.

use gpui_kit::component::input::InputState;
use gpui_kit::{App, AppContext as _, Entity, Focusable as _, SharedString, Window};

/// Placeholder of the settings search input (legacy wording).
pub(crate) const SEARCH_PLACEHOLDER: &str = "Filter settings\u{2026}";

/// Retained search input for the SettingsView shell.
pub(crate) struct SettingsSearch {
    input: Entity<InputState>,
}

impl SettingsSearch {
    /// Create the search InputState once. Callers retain this
    /// struct on the SettingsView entity; rendering must never
    /// call this again.
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PLACEHOLDER));
        Self { input }
    }

    /// The retained search input handle.
    pub(crate) fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Move focus to the search input. Used once per dialog
    /// opening by the open() builder guard in view.rs.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Clear the retained query (the #265 search-result
    /// navigation path): the real tab body replaces the result
    /// index, and the same InputState stays mounted for the
    /// next search.
    pub(crate) fn clear(&self, window: &mut Window, cx: &mut App) {
        self.input
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    /// The raw typed query (untrimmed; filtering normalizes it
    /// in the #110 registry).
    pub(crate) fn query(&self, cx: &App) -> SharedString {
        self.input.read(cx).value()
    }

    /// The query trimmed of surrounding whitespace, as an owned
    /// String for filtering and display.
    pub(crate) fn trimmed_query(&self, cx: &App) -> String {
        self.query(cx).trim().to_string()
    }

    /// Whether a search query is active. Legacy parity: a
    /// non-blank query switches the body from the active tab to
    /// the global filtered view; blank (or whitespace-only)
    /// shows the active tab.
    pub(crate) fn is_active(&self, cx: &App) -> bool {
        !self.query(cx).trim().is_empty()
    }
}
