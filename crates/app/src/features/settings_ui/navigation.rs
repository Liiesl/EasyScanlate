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

use gpui_kit::assets::IconName;
use gpui_kit::{Point, ScrollHandle};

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

    /// Lucide icon shown in this tab's sidebar button (legacy
    /// `ui/src/settings.rs` tab_button pairing, ST-04).
    pub(crate) fn icon(self) -> IconName {
        match self {
            SettingsTab::General => IconName::Settings,
            SettingsTab::Project => IconName::Folder,
            SettingsTab::Appearance => IconName::Palette,
            SettingsTab::Ocr => IconName::ScanSearch,
            SettingsTab::Inpaint => IconName::Brush,
            SettingsTab::Translation => IconName::Languages,
            SettingsTab::Advanced => IconName::Wrench,
            SettingsTab::Updates => IconName::Download,
        }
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

    /// Reset one tab body's retained scroll to the top. The #265
    /// search-result navigation uses this to reveal the owning
    /// tab's field area from the start before the query clears.
    pub(crate) fn reset_scroll(&self, tab: SettingsTab) {
        self.scroll_handles[tab.index()].set_offset(Point::default());
    }
}

#[cfg(test)]
mod tests {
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
    fn index_mapping_round_trips_and_rejects_out_of_range() {
        for tab in SettingsTab::ALL {
            assert_eq!(SettingsTab::from_index(tab.index()), Some(tab));
        }
        assert_eq!(SettingsTab::from_index(SettingsTab::ALL.len()), None);
        // Element ids are stable and distinct per tab.
        let mut ids: Vec<&str> = SettingsTab::ALL.iter().map(|tab| tab.element_id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SettingsTab::ALL.len());
    }

    /// #265: search-result navigation resets only the owning
    /// tab's retained scroll position, leaving every other tab
    /// exactly where the user left it.
    #[test]
    fn reset_scroll_returns_only_the_owning_tab_to_its_top() {
        use gpui_kit::{Point, px};

        let navigation = SettingsNavigation::new();
        let ocr = navigation.scroll_handle_for(SettingsTab::Ocr);
        let inpaint = navigation.scroll_handle_for(SettingsTab::Inpaint);
        ocr.set_offset(Point::new(px(0.), px(-320.)));
        inpaint.set_offset(Point::new(px(0.), px(-96.)));

        navigation.reset_scroll(SettingsTab::Ocr);

        assert_eq!(ocr.offset().y, px(0.), "the owning tab resets to its top");
        assert_eq!(
            inpaint.offset().y,
            px(-96.),
            "other tabs keep their retained scroll position"
        );
    }

    #[test]
    fn select_reports_only_real_changes_and_preserves_active_tab() {
        let mut navigation = SettingsNavigation::new();
        assert_eq!(navigation.active(), SettingsTab::General);
        assert!(!navigation.select(SettingsTab::General), "same tab: no change");
        assert!(navigation.select(SettingsTab::Ocr));
        assert_eq!(navigation.active(), SettingsTab::Ocr);
        // Switching away and back lands on the same tab again;
        // nothing about the other tabs was disturbed.
        assert!(navigation.select(SettingsTab::Updates));
        assert!(navigation.select(SettingsTab::Ocr));
        assert_eq!(navigation.active(), SettingsTab::Ocr);
    }
}
