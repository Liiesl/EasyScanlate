//! Settings field-descriptor registry (issue #110, plan section
//! 8.5): declarative field/tab metadata plus the pure search
//! filter the SettingsView body (#109) renders from.
//!
//! This module replaces the legacy ui/src/settings.rs
//! '*_tab_filtered(query)' machinery -- roughly half of that
//! 3,767-line file, which had to *build* every Iced 'Element'
//! eagerly just to decide which cards survived a search -- with
//! data: each tab module owns a static 'DESCRIPTORS' slice of
//! 'FieldDescriptor' values (id, label, tab, keywords, control
//! kind, validation, value accessor) and tabs/mod.rs
//! registers those slices in 'REGISTERED_TABS'. Filtering is
//! the pure functions below ('normalize_for_search' keeps the
//! legacy semantics verbatim); rendering builds elements lazily
//! from the *matching* descriptors only. No element, component
//! state, or settings value is constructed by this registry --
//! a descriptor is plain static data plus one function pointer,
//! so importing it can never allocate GPUI state.
//!
//! Boundary (#110 scope): no real tab fields yet and no
//! settings writes (the P3-16 helper, #119). Every tab slice
//! therefore starts empty; the per-tab issues (#111-#116) fill
//! the slice in their own tab module and replace the stub body,
//! without touching this registry, the registration order in
//! tabs/mod.rs, or the view. The filter is proven here on
//! synthetic descriptors over the real
//! easyscanlate_settings::Settings shape, and the production
//! search path ('search_fields') already runs against the
//! registered slices, so it lights up field by field as those
//! issues land.
//!
//! Value ownership stays with the shell-owned
//! 'Entity<SettingsState>' (ADR-0001 D7, #102): a descriptor's
//! accessor only *reads* a 'Settings' snapshot through a
//! function pointer. It never writes, notifies, or syncs theme;
//! controlled writes go through the #119 helper when it lands.

use super::navigation::SettingsTab;

/// The control a field will be edited with (plan section 8.5:
/// 'Form'/'Field' rows composed from these components).
/// Declarative only in #110 -- no control is built from this
/// registry; the owning tab issue renders the matching
/// component, controlled from the settings value (coding-guides:
/// controlled values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Variants are the vocabulary #111-#116 slices will use; the
// empty #110 slices construct none yet.
#[allow(dead_code)]
pub(crate) enum ControlKind {
    /// Immediate-effect toggle (legacy 'toggler' fields).
    Switch,
    /// Independent boolean choice (legacy 'checkbox' fields).
    Checkbox,
    /// Long option sets, picked from a list (legacy nested
    /// pickers/dropdowns).
    Select,
    /// Small visible option sets (legacy 'segmented' groups).
    RadioGroup,
    /// Numeric entry validated on commit (legacy 'NumberInput'
    /// and the raw-string numeric fields parsed at use).
    NumberInput,
    /// Continuous numeric choice (plan section 8.5 forms).
    Slider,
    /// Free-text entry (provider ids, labels, paths typed in).
    TextInput,
    /// Filesystem path entry (advanced paths, #116).
    PathInput,
    /// Colour value edited through the shared custom picker
    /// (ADR-0001 D2: gradient/library/recents + eyedropper; not
    /// the kit 'ColorPicker').
    ColorField,
    /// A push action, not a value (Manage Models, Check for
    /// updates, ...). No accessor value is read for these.
    Action,
}

/// Commit-time validation a field declares. Data only in #110:
/// the owning tab issue enforces it when the control commits
/// (numeric ranges match the legacy parsers/clamps it ports).
#[derive(Debug, Clone, Copy, PartialEq)]
// Same seam as ControlKind: declared for #111-#116.
#[allow(dead_code)]
pub(crate) enum FieldValidation {
    /// No constraint beyond the control kind itself.
    None,
    /// Numeric value must lie within the inclusive range
    /// (legacy clamp bounds, e.g. font size, autosave interval).
    Range {
        /// Smallest permitted value (inclusive).
        min: f64,
        /// Largest permitted value (inclusive).
        max: f64,
    },
    /// Text/choice value must be non-blank after trimming
    /// (paths, provider fields). Vacuously true for bool/number
    /// values, where other variants carry the constraint.
    NonEmpty,
}

impl FieldValidation {
    /// Whether 'value' satisfies this validation. A 'Range'
    /// applies to numbers only: a non-number value never
    /// satisfies it, so a misdeclared descriptor fails closed
    /// instead of silently passing.
    #[allow(dead_code)]
    pub(crate) fn permits(self, value: &FieldValue) -> bool {
        match self {
            FieldValidation::None => true,
            FieldValidation::Range { min, max } => match value {
                FieldValue::Number(n) => *n >= min && *n <= max,
                _ => false,
            },
            FieldValidation::NonEmpty => match value {
                FieldValue::Text(text) | FieldValue::Choice(text) => {
                    !text.trim().is_empty()
                }
                FieldValue::Bool(_) | FieldValue::Number(_) => true,
            },
        }
    }
}

/// A field's current value, read through its accessor. Owned
/// (text allocates) because it is produced on demand at
/// render/commit time from a settings snapshot -- never stored
/// in the static registry.
#[derive(Debug, Clone, PartialEq)]
// Produced by #111-#116 accessors; empty #110 slices have none.
#[allow(dead_code)]
pub(crate) enum FieldValue {
    /// Boolean toggle/checkbox value.
    Bool(bool),
    /// Numeric value (number/slider), as f64; integer fields
    /// convert at the accessor.
    Number(f64),
    /// Free-text value.
    Text(String),
    /// Selected option of a select/radio field, as its label.
    Choice(String),
}

/// One declarative settings field. Instances live in the owning
/// tab module's static 'DESCRIPTORS' slice; the registry only
/// ever holds references to them, so search/render cannot
/// mutate the registry and ordering is the owning tab's order
/// (global search preserves registration order).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FieldDescriptor {
    /// Stable machine id (settings key name, e.g.
    /// 'ocr_workers'). Also a search term.
    pub(crate) id: &'static str,
    /// User-facing label (legacy wording). Also a search term.
    pub(crate) label: &'static str,
    /// Navigation tab the field belongs to. For fields served
    /// by a module covering two navigation tabs (General +
    /// Appearance, Advanced + Updates) this is the specific
    /// navigation tab, so search results can name their home.
    pub(crate) tab: SettingsTab,
    /// Extra search terms (synonyms, legacy card keywords).
    /// The label, id, and tab label terms are matched too; see
    /// 'search_text'.
    pub(crate) keywords: &'static [&'static str],
    /// Control the owning tab renders for this field.
    // Read by the per-tab renderers landing in #111-#116; #110
    // registers metadata only, so nothing reads it yet.
    #[allow(dead_code)]
    pub(crate) control_kind: ControlKind,
    /// Validation the owning tab enforces on commit.
    // Same seam as control_kind: declared here, enforced by
    // #111-#116 commit handlers.
    #[allow(dead_code)]
    pub(crate) validation: FieldValidation,
    /// Reads the current value from a settings snapshot. A
    /// plain function pointer: no closure state, no entity
    /// handle, no store access. Action fields point at a
    /// reader of their nearest value field (or a constant);
    /// their control never reads it.
    pub(crate) value_accessor: fn(&easyscanlate_settings::Settings) -> FieldValue,
}

impl FieldDescriptor {
    /// The current value of this field in 'settings'.
    #[allow(dead_code)]
    pub(crate) fn value(&self, settings: &easyscanlate_settings::Settings) -> FieldValue {
        (self.value_accessor)(settings)
    }

    /// The search haystack for this field: id, label,
    /// home-tab label, and keywords joined. Built per filter
    /// call (search-keystroke frequency, tiny strings); never
    /// precomputed into the static registry.
    pub(crate) fn search_text(&self) -> String {
        let mut text = String::from(self.id);
        text.push(' ');
        text.push_str(self.label);
        text.push(' ');
        text.push_str(self.tab.label());
        for keyword in self.keywords {
            text.push(' ');
            text.push_str(keyword);
        }
        text
    }

    /// Whether this field survives 'query': every
    /// whitespace-separated query token (after
    /// 'normalize_for_search') must appear in the field's
    /// search text. A blank query matches everything (legacy
    /// 'matches_query' parity).
    pub(crate) fn matches_query(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let haystack = self.search_text();
        matches_query(query, &haystack)
    }
}

/// Registration metadata for one settings tab module: which
/// module it is, which navigation tabs it serves, its extra
/// search keywords, and its field descriptors. Instances live
/// in 'tabs::REGISTERED_TABS' in #110 order; tab issues fill
/// descriptors in their own module and never reorder or rename
/// entries (issue #110 integration notes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TabDescriptor {
    /// Stable module id ('general', 'ocr', ...). Also a
    /// search term, via 'search_tabs'.
    pub(crate) id: &'static str,
    /// Navigation tabs this module serves, in display order.
    /// Empty for a module with no sidebar tab yet (styling:
    /// see tabs/mod.rs).
    pub(crate) navigation_tabs: &'static [SettingsTab],
    /// Extra search terms for the tab itself (legacy card
    /// keywords for the tab's sections).
    pub(crate) keywords: &'static [&'static str],
    /// The owning tab module's descriptor slice. Static data;
    /// elements are built from matching entries at render
    /// time only.
    pub(crate) descriptors: &'static [FieldDescriptor],
}

impl TabDescriptor {
    /// Whether this module serves navigation tab 'tab'.
    pub(crate) fn serves(self, tab: SettingsTab) -> bool {
        self.navigation_tabs.contains(&tab)
    }
}

/// Normalize text for search (legacy ui/src/settings.rs
/// parity, kept verbatim): '-', '/', '.', '_', and ','
/// become spaces, then lowercase. This makes 'font-size',
/// 'font_size', and 'font size' the same query, and
/// settings-key ids ('ocr_workers') searchable as words.
pub(crate) fn normalize_for_search(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '-' | '/' | '.' | '_' | ',') {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.to_lowercase()
}

/// Whether every token of 'query' appears in 'haystack',
/// both after 'normalize_for_search' (legacy 'matches_query'
/// parity). A blank/whitespace-only query matches everything,
/// so an empty search box shows the full (tab or global)
/// field list.
pub(crate) fn matches_query(query: &str, haystack: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    let q_norm = normalize_for_search(q);
    let h_norm = normalize_for_search(haystack);
    q_norm.split_whitespace().all(|tok| h_norm.contains(tok))
}

/// Filter 'fields' by 'query', preserving order. Pure:
/// no settings access, no element construction; the caller
/// renders the returned descriptors lazily.
pub(crate) fn filter_fields<'a>(
    fields: &'a [FieldDescriptor],
    query: &str,
) -> Vec<&'a FieldDescriptor> {
    fields
        .iter()
        .filter(|field| field.matches_query(query))
        .collect()
}

/// Every registered field matching 'query', in registration
/// order (tab order from 'tabs::REGISTERED_TABS', then each
/// tab's own order). Empty per-tab slices (#110 stubs)
/// contribute nothing; the #111-#116 issues fill them in
/// place.
pub(crate) fn search_fields(query: &str) -> Vec<&'static FieldDescriptor> {
    let mut out = Vec::new();
    for tab in super::tabs::REGISTERED_TABS {
        out.extend(filter_fields(tab.descriptors, query));
    }
    out
}

/// Registered tabs matching 'query' by id, served-tab
/// label, or tab keywords (same token rules as fields). A
/// blank query returns every registered tab in order.
#[allow(dead_code)]
pub(crate) fn search_tabs(query: &str) -> Vec<&'static TabDescriptor> {
    super::tabs::REGISTERED_TABS
        .iter()
        .filter(|tab| {
            if query.trim().is_empty() {
                return true;
            }
            let mut haystack = String::from(tab.id);
            for nav_tab in tab.navigation_tabs {
                haystack.push(' ');
                haystack.push_str(nav_tab.label());
            }
            for keyword in tab.keywords {
                haystack.push(' ');
                haystack.push_str(keyword);
            }
            matches_query(query, &haystack)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ControlKind, FieldDescriptor, FieldValidation, FieldValue, filter_fields, matches_query,
        normalize_for_search, search_fields, search_tabs,
    };
    use crate::features::settings_ui::navigation::SettingsTab;

    fn font_size_value(s: &easyscanlate_settings::Settings) -> FieldValue {
        FieldValue::Number(f64::from(s.ui_font_size))
    }

    fn ocr_workers_value(s: &easyscanlate_settings::Settings) -> FieldValue {
        FieldValue::Text(s.ocr_workers.clone())
    }

    fn auto_update_value(s: &easyscanlate_settings::Settings) -> FieldValue {
        FieldValue::Bool(s.auto_check_updates)
    }

    /// Synthetic descriptors over the real Settings shape:
    /// the filter contract #111-#116 entries will rely on,
    /// proven before any production slice is filled.
    fn sample_fields() -> Vec<FieldDescriptor> {
        vec![
            FieldDescriptor {
                id: "ui_font_size",
                label: "UI font size",
                tab: SettingsTab::Appearance,
                keywords: &["zoom", "scale"],
                control_kind: ControlKind::NumberInput,
                validation: FieldValidation::Range { min: 8.0, max: 32.0 },
                value_accessor: font_size_value,
            },
            FieldDescriptor {
                id: "ocr_workers",
                label: "OCR worker count",
                tab: SettingsTab::Ocr,
                keywords: &["threads", "parallel"],
                control_kind: ControlKind::TextInput,
                validation: FieldValidation::NonEmpty,
                value_accessor: ocr_workers_value,
            },
            FieldDescriptor {
                id: "auto_check_updates",
                label: "Check for updates on startup",
                tab: SettingsTab::Updates,
                keywords: &["update"],
                control_kind: ControlKind::Switch,
                validation: FieldValidation::None,
                value_accessor: auto_update_value,
            },
        ]
    }

    fn ids<'a>(fields: &[&'a FieldDescriptor]) -> Vec<&'a str> {
        fields.iter().map(|f| f.id).collect()
    }

    #[test]
    fn normalize_for_search_replaces_punctuation_and_lowercases() {
        // Legacy parity: - / . _ , all become token breaks.
        assert_eq!(
            normalize_for_search("OCR-Engine/Test_v2.0,Final"),
            "ocr engine test v2 0 final"
        );
        assert_eq!(normalize_for_search("font size"), "font size");
        assert_eq!(normalize_for_search(""), "");
    }

    #[test]
    fn matches_query_requires_every_token_insensitively() {
        assert!(matches_query("", "anything"));
        assert!(matches_query("   ", "anything"));
        assert!(matches_query("font-size", "UI font size"));
        assert!(matches_query("FONT Size", "ui_font_size"));
        assert!(!matches_query("font ocr", "UI font size"), "all tokens must match");
        assert!(!matches_query("zoom", "UI font size"));
    }

    #[test]
    fn filter_fields_matches_label_id_tab_and_keywords_in_order() {
        let fields = sample_fields();
        // Blank query: everything, registration order kept.
        assert_eq!(
            ids(&filter_fields(&fields, "")),
            ["ui_font_size", "ocr_workers", "auto_check_updates"]
        );
        assert_eq!(ids(&filter_fields(&fields, "font")), ["ui_font_size"]);
        // Keyword synonyms, case-insensitive, multi-token.
        assert_eq!(ids(&filter_fields(&fields, "ZOOM scale")), ["ui_font_size"]);
        // Punctuated query tokens split like stored keywords.
        assert_eq!(ids(&filter_fields(&fields, "ocr-threads")), ["ocr_workers"]);
        // Home-tab label is searchable.
        assert_eq!(ids(&filter_fields(&fields, "appearance")), ["ui_font_size"]);
        assert_eq!(ids(&filter_fields(&fields, "updates")), ["auto_check_updates"]);
        // Tokens split across different fields match nothing:
        // filtering is per field, never a global join.
        assert!(filter_fields(&fields, "font ocr").is_empty());
    }

    #[test]
    fn validation_permits_values_by_kind() {
        let range = FieldValidation::Range { min: 8.0, max: 32.0 };
        assert!(range.permits(&FieldValue::Number(8.0)), "bounds are inclusive");
        assert!(range.permits(&FieldValue::Number(32.0)));
        assert!(!range.permits(&FieldValue::Number(7.5)));
        assert!(!range.permits(&FieldValue::Number(33.0)));
        assert!(!range.permits(&FieldValue::Text("18".to_string())));

        assert!(FieldValidation::NonEmpty.permits(&FieldValue::Text(" src ".to_string())));
        assert!(!FieldValidation::NonEmpty.permits(&FieldValue::Text("  ".to_string())));
        assert!(!FieldValidation::NonEmpty.permits(&FieldValue::Choice(String::new())));
        assert!(FieldValidation::NonEmpty.permits(&FieldValue::Bool(false)));

        assert!(FieldValidation::None.permits(&FieldValue::Bool(true)));
        assert!(FieldValidation::None.permits(&FieldValue::Number(-1.0)));
    }

    #[test]
    fn value_accessor_reads_the_supplied_settings_snapshot() {
        let fields = sample_fields();
        let mut settings = easyscanlate_settings::Settings::default();
        settings.ui_font_size = 18;
        settings.ocr_workers = "4".to_string();
        settings.auto_check_updates = false;
        assert_eq!(fields[0].value(&settings), FieldValue::Number(18.0));
        assert_eq!(fields[1].value(&settings), FieldValue::Text("4".to_string()));
        assert_eq!(fields[2].value(&settings), FieldValue::Bool(false));
        assert_eq!(fields[0].control_kind, ControlKind::NumberInput);
        assert_eq!(fields[2].control_kind, ControlKind::Switch);
    }

    #[test]
    fn production_registry_search_covers_the_filled_tab_slices() {
        // #110 registers the mechanism; per-tab issues fill
        // slices in place. General (#111), OCR (#112),
        // Inpaint (#113), Styling (#114), Translation
        // (#115), and Advanced (#116) have landed, so
        // production search returns their descriptors in
        // registration order (general, OCR, Inpaint,
        // Styling, Translation, then Advanced) and nothing
        // else yet.
        let mut expected_ids: Vec<&str> =
            crate::features::settings_ui::tabs::general::DESCRIPTORS
                .iter()
                .map(|d| d.id)
                .collect();
        expected_ids.extend([
            "ocr_language",
            "ocr_workers",
            "ocr_text_score",
            "ocr_min_text_height",
            "ocr_max_text_height",
            "ocr_merge_threshold",
            "ocr_max_side_len",
            "auto_inpaint",
            "auto_inpaint_model",
            "inpaint_backend",
            "inpaint_radius",
        ]);
        expected_ids.extend(
            crate::features::settings_ui::tabs::styling::DESCRIPTORS
                .iter()
                .map(|d| d.id),
        );
        expected_ids.extend([
            "last_provider",
            "free_models_only",
            "models_dir",
            "autosave_root",
            "config_file_path",
            "file_association",
            "export_translation",
            "import_translation",
            "auto_check_updates",
            "check_for_updates",
        ]);
        let all_ids: Vec<&str> = search_fields("").iter().map(|field| field.id).collect();
        assert_eq!(all_ids, expected_ids);
        assert_eq!(search_fields("ocr").len(), 7);
        assert!(
            search_fields("font").iter().any(|d| d.id == "ui_font_size"),
            "filled general fields must be findable by search"
        );
        assert_eq!(search_fields("radius").len(), 2);
        assert_eq!(search_fields("radius")[0].id, "inpaint_radius");
        assert_eq!(search_fields("radius")[1].id, "style_bg_radius");
        // Advanced slice (#116): both Updates-home fields
        // match the tab label, the six Advanced-home fields
        // match theirs.
        assert_eq!(search_fields("updates").len(), 2);
        assert_eq!(search_fields("advanced").len(), 6);
        // "models" also matches the translation slice's
        // free_models_only label (#115), which is
        // registered before Advanced.
        assert_eq!(search_fields("models").len(), 2);
        assert_eq!(search_fields("models")[0].id, "free_models_only");
        assert_eq!(search_fields("models")[1].id, "models_dir");
        assert_eq!(search_fields("translation").len(), 4);
        assert_eq!(search_fields("provider").len(), 1);
        assert_eq!(search_fields("provider")[0].id, "last_provider");
        // Tab metadata search covers all six registrations even
        // before any field exists.
        assert_eq!(search_tabs("").len(), 6);
        assert_eq!(search_tabs("ocr").len(), 1);
        assert_eq!(search_tabs("ocr")[0].id, "ocr");
    }
}