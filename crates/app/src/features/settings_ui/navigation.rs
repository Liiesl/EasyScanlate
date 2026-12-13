//! Settings tab navigation state (issue #109, plan section 8.5).
//!
//! The tab set and order mirror the legacy settings modal
//! (ui/src/settings.rs tab_button list, ui/src/event.rs
//! SettingsTab): General, Project, Appearance, OCR, Inpaint,
//! Translation, Advanced, Updates. This module owns only the
//! shell-stage navigation state: the active tab, the index/label
//! mapping, and one retained scroll handle per tab so each tab's
//! body scroll position survives switching away and back.
//!
//! Field-descriptor metadata (keywords, labels for filtering) is
//! issue #110's registry, keyed by this same SettingsTab enum;
//! tab bodies land with the #110 stubs and the per-tab issues
//! (#111-#116). Per-tab body entities will be retained by those
//! tab modules the same way the shell retains the active tab,
//! the search input, and these scroll handles here.

use gpui_kit::ScrollHandle;
use gpui_kit::assets::IconName;

/// One settings tab. Order is display order (legacy parity) and
/// also TabBar/index order; identity is the variant, never a
/// translated label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    /// General tunables.
    #[default]
    General,
    /// Current project: series assignment.
    Project,
    /// Aurora background appearance and font size.
    Appearance,
    /// OCR engine tuning.
    Ocr,
    /// Inpaint (manual + auto) tuning.
    Inpaint,
    /// Machine-translation settings.
    Translation,
    /// Advanced per-project utilities.
    Advanced,
    /// App updates.
    Updates,
}

/// Tab labels in display order (legacy wording, pinned by tests).
const TAB_LABELS: [&str; 8] = [
    "General",
    "Project",
    "Appearance",
    "OCR",
    "Inpaint",
    "Translation",
    "Advanced",
    "Updates",
];

/// Stable element ids in display order. The same strings are the
/// debug selectors for the per-tab button wrappers in view.rs, so
/// tests click tabs by their stable id, never by position.
const TAB_ELEMENT_IDS: [&str; 8] = [
    "settings-tab-general",
    "settings-tab-project",
    "settings-tab-appearance",
    "settings-tab-ocr",
    "settings-tab-inpaint",
    "settings-tab-translation",
    "settings-tab-advanced",
    "settings-tab-updates",
];

/// Legacy tab icons, in display order (`ui/src/settings.rs:3653-3665`):
/// Settings, Folder, Palette, ScanSearch, Brush, Languages, Wrench,
/// Download.
const TAB_ICONS: [IconName; 8] = [
    IconName::Settings,
    IconName::Folder,
    IconName::Palette,
    IconName::ScanSearch,
    IconName::Brush,
    IconName::Languages,
    IconName::Wrench,
    IconName::Download,
];

/// Debug selectors of the leading icon wrappers, in display order
/// (visual parity ST-04 geometry test).
const TAB_ICON_SELECTORS: [&str; 8] = [
    "settings-tab-general-icon",
    "settings-tab-project-icon",
    "settings-tab-appearance-icon",
    "settings-tab-ocr-icon",
    "settings-tab-inpaint-icon",
    "settings-tab-translation-icon",
    "settings-tab-advanced-icon",
    "settings-tab-updates-icon",
];

/// Debug selectors of the 3x18 accent bars, in display order. Only the
/// selected tab attaches its selector, so a test can follow the marker
/// from tab to tab (visual parity ST-04).
const TAB_ACCENT_SELECTORS: [&str; 8] = [
    "settings-tab-general-accent",
    "settings-tab-project-accent",
    "settings-tab-appearance-accent",
    "settings-tab-ocr-accent",
    "settings-tab-inpaint-accent",
    "settings-tab-translation-accent",
    "settings-tab-advanced-accent",
    "settings-tab-updates-accent",
];

impl SettingsTab {
    /// Every tab in display order.
    pub(crate) const ALL: [SettingsTab; 8] = [
        SettingsTab::General,
        SettingsTab::Project,
        SettingsTab::Appearance,
        SettingsTab::Ocr,
        SettingsTab::Inpaint,
        SettingsTab::Translation,
        SettingsTab::Advanced,
        SettingsTab::Updates,
    ];

    /// Display-order index of this tab.
    pub(crate) fn index(self) -> usize {
        match self {
            SettingsTab::General => 0,
            SettingsTab::Project => 1,
            SettingsTab::Appearance => 2,
            SettingsTab::Ocr => 3,
            SettingsTab::Inpaint => 4,
            SettingsTab::Translation => 5,
            SettingsTab::Advanced => 6,
            SettingsTab::Updates => 7,
        }
    }

    /// Tab at a display-order index, or None out of range.
    #[cfg(test)]
    pub(crate) fn from_index(ix: usize) -> Option<Self> {
        Self::ALL.get(ix).copied()
    }

    /// Display label (legacy wording).
    pub(crate) fn label(self) -> &'static str {
        TAB_LABELS[self.index()]
    }

    /// Stable element id / debug selector for this tab's button.
    pub(crate) fn element_id(self) -> &'static str {
        TAB_ELEMENT_IDS[self.index()]
    }

    /// Legacy leading icon for this tab (ST-04).
    pub(crate) fn icon(self) -> IconName {
        TAB_ICONS[self.index()]
    }

    /// Debug selector of this tab's leading icon wrapper.
    pub(crate) fn icon_selector(self) -> &'static str {
        TAB_ICON_SELECTORS[self.index()]
    }

    /// Debug selector of this tab's accent bar; the bar is only
    /// tagged while the tab is selected.
    pub(crate) fn accent_selector(self) -> &'static str {
        TAB_ACCENT_SELECTORS[self.index()]
    }
}

/// Retained navigation state for the SettingsView shell: the
/// active tab plus one scroll handle per tab, created once in
/// new() and never recreated by render, so per-tab scroll
/// positions are preserved across tab switches (and across
/// dialog close/reopen, since the entity is retained).
pub(crate) struct SettingsNavigation {
    active: SettingsTab,
    scroll_handles: [ScrollHandle; 8],
}

impl Default for SettingsNavigation {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsNavigation {
    /// Navigation starting on General (legacy default), with one
    /// fresh scroll handle per tab.
    pub(crate) fn new() -> Self {
        Self {
            active: SettingsTab::General,
            scroll_handles: std::array::from_fn(|_| ScrollHandle::new()),
        }
    }

    /// The active tab.
    pub(crate) fn active(&self) -> SettingsTab {
        self.active
    }

    /// Switch the active tab. Returns whether the active tab
    /// changed, so callers notify exactly once per real switch;
    /// re-selecting the active tab is a no-op.
    pub(crate) fn select(&mut self, tab: SettingsTab) -> bool {
        if tab == self.active {
            return false;
        }
        self.active = tab;
        true
    }

    /// The retained scroll handle for one tab's body. Handles are
    /// created once per tab in new(); the same handle is returned
    /// on every render for that tab, which is what preserves its
    /// scroll position across switches.
    pub(crate) fn scroll_handle_for(&self, tab: SettingsTab) -> ScrollHandle {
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
