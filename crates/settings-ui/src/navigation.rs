//! Settings tab navigation state (issue #109, plan section 8.5).
//!
//! The tab set and order mirror the legacy settings modal (ui/src/settings.rs tab_button list,
//! ui/src/event.rs SettingsTab): General, Project, Appearance, OCR, Inpaint, Translation, Advanced,
//! Updates. This module owns only the shell-stage navigation state: the active tab, the index/label
//! mapping, and one retained scroll handle per tab so each tab's body scroll position survives
//! switching away and back.
//!
//! Field-descriptor metadata (keywords, labels for filtering) is issue #110's registry, keyed by
//! this same SettingsTab enum; tab bodies land with the #110 stubs and the per-tab issues
//! (#111-#116). Per-tab body entities will be retained by those tab modules the same way the shell
//! retains the active tab, the search input, and these scroll handles here.

use gpui_kit::ScrollHandle;

pub use easyscanlate_settings_state::SettingsTab;

/// Retained navigation state for the SettingsView shell: the active tab plus one scroll handle per
/// tab, created once in new() and never recreated by render, so per-tab scroll positions are
/// preserved across tab switches (and across dialog close/reopen, since the entity is retained).
pub struct SettingsNavigation {
    active: SettingsTab,
    scroll_handles: [ScrollHandle; 8],
}

impl Default for SettingsNavigation {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsNavigation {
    /// Navigation starting on General (legacy default), with one fresh scroll handle per tab.
    pub fn new() -> Self {
        Self {
            active: SettingsTab::General,
            scroll_handles: std::array::from_fn(|_| ScrollHandle::new()),
        }
    }

    /// The active tab.
    pub fn active(&self) -> SettingsTab {
        self.active
    }

    /// Switch the active tab. Returns whether the active tab changed, so callers notify exactly
    /// once per real switch; re-selecting the active tab is a no-op.
    pub fn select(&mut self, tab: SettingsTab) -> bool {
        if tab == self.active {
            return false;
        }
        self.active = tab;
        true
    }

    /// The retained scroll handle for one tab's body. Handles are created once per tab in new();
    /// the same handle is returned on every render for that tab, which is what preserves its scroll
    /// position across switches.
    pub fn scroll_handle_for(&self, tab: SettingsTab) -> ScrollHandle {
        self.scroll_handles[tab.index()].clone()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::assets::IconName;
    
    use super::{SettingsNavigation, SettingsTab};

    #[test]
    fn tab_order_labels_and_ids_are_pinned() {
        // Legacy display order and wording (ui/src/settings.rs):
        // the shell must not reorder tabs the registry (#110)
        // will key descriptors by.
        let labels: Vec<&str> = SettingsTab::ALL.iter().map(|tab| tab.label()).collect();
        assert_eq!(
            labels,
            [
                "General",
                "Project",
                "Appearance",
                "OCR",
                "Inpaint",
                "Translation",
                "Advanced",
                "Updates"
            ]
        );
        assert_eq!(SettingsTab::default(), SettingsTab::General);
    }

    #[test]
    fn legacy_tab_icons_and_selectors_are_pinned_in_display_order() {
        // ST-04: the port keeps the legacy Lucide icon per tab, in the
        // legacy order (`ui/src/settings.rs:3653-3665`).
        let icons: Vec<IconName> = SettingsTab::ALL.iter().map(|tab| tab.icon()).collect();
        assert_eq!(
            icons,
            [
                IconName::Settings,
                IconName::Folder,
                IconName::Palette,
                IconName::ScanSearch,
                IconName::Brush,
                IconName::Languages,
                IconName::Wrench,
                IconName::Download,
            ]
        );
        // Every tab owns a distinct icon wrapper / accent-bar selector.
        let mut icon_selectors: Vec<&str> = SettingsTab::ALL
            .iter()
            .map(|tab| tab.icon_selector())
            .collect();
        icon_selectors.sort_unstable();
        icon_selectors.dedup();
        assert_eq!(icon_selectors.len(), SettingsTab::ALL.len());
        let mut accent_selectors: Vec<&str> = SettingsTab::ALL
            .iter()
            .map(|tab| tab.accent_selector())
            .collect();
        accent_selectors.sort_unstable();
        accent_selectors.dedup();
        assert_eq!(accent_selectors.len(), SettingsTab::ALL.len());
    }

    #[test]
    fn index_mapping_round_trips_and_rejects_out_of_range() {
        for tab in SettingsTab::ALL {
            assert_eq!(SettingsTab::from_index(tab.index()), Some(tab));
        }
        assert_eq!(SettingsTab::from_index(SettingsTab::ALL.len()), None);
        // Element ids are stable and distinct per tab.
        let mut ids: Vec<&str> = SettingsTab::ALL
            .iter()
            .map(|tab| tab.element_id())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SettingsTab::ALL.len());
    }

    #[test]
    fn select_reports_only_real_changes_and_preserves_active_tab() {
        let mut navigation = SettingsNavigation::new();
        assert_eq!(navigation.active(), SettingsTab::General);
        assert!(
            !navigation.select(SettingsTab::General),
            "same tab: no change"
        );
        assert!(navigation.select(SettingsTab::Ocr));
        assert_eq!(navigation.active(), SettingsTab::Ocr);
        // Switching away and back lands on the same tab again;
        // nothing about the other tabs was disturbed.
        assert!(navigation.select(SettingsTab::Updates));
        assert!(navigation.select(SettingsTab::Ocr));
        assert_eq!(navigation.active(), SettingsTab::Ocr);
    }
}
