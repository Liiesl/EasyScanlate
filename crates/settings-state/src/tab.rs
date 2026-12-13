//! Settings tab identity and display metadata.
//!
//! Moved down from settings-ui (#165) so the project editor can talk about settings tabs
//! without depending on the settings screen, and the settings screen can depend on the project
//! editor for its Project/Advanced/OCR tabs without a cycle.

use gpui_kit::assets::IconName;

/// One settings tab. Order is display order (legacy parity) and also TabBar/index order; identity
/// is the variant, never a translated label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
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

/// Stable element ids in display order. The same strings are the debug selectors for the per-tab
/// button wrappers in view.rs, so tests click tabs by their stable id, never by position.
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

/// Legacy tab icons, in display order (`ui/src/settings.rs:3653-3665`): Settings, Folder, Palette,
/// ScanSearch, Brush, Languages, Wrench, Download.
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

/// Debug selectors of the leading icon wrappers, in display order (visual parity ST-04 geometry
/// test).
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

/// Debug selectors of the 3x18 accent bars, in display order. Only the selected tab attaches its
/// selector, so a test can follow the marker from tab to tab (visual parity ST-04).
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
    pub const ALL: [SettingsTab; 8] = [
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
    pub fn index(self) -> usize {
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
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_index(ix: usize) -> Option<Self> {
        Self::ALL.get(ix).copied()
    }

    /// Display label (legacy wording).
    pub fn label(self) -> &'static str {
        TAB_LABELS[self.index()]
    }

    /// Stable element id / debug selector for this tab's button.
    pub fn element_id(self) -> &'static str {
        TAB_ELEMENT_IDS[self.index()]
    }

    /// Legacy leading icon for this tab (ST-04).
    pub fn icon(self) -> IconName {
        TAB_ICONS[self.index()]
    }

    /// Debug selector of this tab's leading icon wrapper.
    pub fn icon_selector(self) -> &'static str {
        TAB_ICON_SELECTORS[self.index()]
    }

    /// Debug selector of this tab's accent bar; the bar is only tagged while the tab is selected.
    pub fn accent_selector(self) -> &'static str {
        TAB_ACCENT_SELECTORS[self.index()]
    }
}

