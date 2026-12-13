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
//! kind, validation) and tabs/mod.rs registers those slices
//! in 'REGISTERED_TABS'. Filtering is the pure functions
//! below ('normalize_for_search' keeps the legacy semantics
//! verbatim); rendering builds elements lazily from the
//! *matching* descriptors only. No element, component state,
//! or settings value is constructed by this registry -- a
//! descriptor is plain static data, so importing it can never
//! allocate GPUI state.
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
//! Descriptors are metadata only (#302): the registry holds no
//! settings values and no readers. The owning tab entities read
//! the shell-owned 'Entity<SettingsState>' (ADR-0001 D7, #102)
//! directly at render time and enforce their own commit bounds.
//! A descriptor only names the field and its search vocabulary;
//! it never writes, notifies, or syncs theme, and controlled
//! writes still go through the #119 helper.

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

/// Commit-time bounds a field documents. Metadata only (#302):
/// the owning tab's commit handler enforces the same bounds
/// itself, so this declaration exists to keep the renderer,
/// parser and tests describing one range. Numeric ranges match
/// the legacy parsers/clamps the tabs port.
#[derive(Debug, Clone, Copy, PartialEq)]
// Read by the owning tabs' tests; no registry code consumes it.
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
    pub(crate) control_kind: ControlKind,
    /// Validation the owning tab enforces on commit.
    // Same seam as control_kind: declared here, enforced by
    // #111-#116 commit handlers.
    pub(crate) validation: FieldValidation,
}

impl FieldDescriptor {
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
/// module it is, which navigation tabs it serves, and its
/// field descriptors. Instances live in 'tabs::REGISTERED_TABS'
/// in #110 order; tab issues fill descriptors in their own
/// module and never reorder or rename entries (issue #110
/// integration notes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TabDescriptor {
    /// Stable module id ('general', 'ocr', ...); dispatch keys
    /// stubs and entity-rendered bodies by it.
    pub(crate) id: &'static str,
    /// Navigation tabs this module serves, in display order.
    /// Empty for a module with no sidebar tab yet (styling:
    /// see tabs/mod.rs).
    pub(crate) navigation_tabs: &'static [SettingsTab],
    /// The owning tab module's descriptor slice. Static data;
    /// elements are built from matching entries at render
    /// time only.
    pub(crate) descriptors: &'static [FieldDescriptor],
    /// Optional module-owned matcher for search text no static
    /// descriptor can carry (Translation's provider catalog:
    /// provider names, recommended descriptions, docs URLs).
    /// Consulted only when the static slice does not match.
    pub(crate) extra_search: Option<fn(&str) -> bool>,
}

impl TabDescriptor {
    /// Whether this module serves navigation tab 'tab'.
    pub(crate) fn serves(self, tab: SettingsTab) -> bool {
        self.navigation_tabs.contains(&tab)
    }

    /// Whether this module contributes to the global search for
    /// 'query': a static field descriptor matches, or the
    /// module's dynamic matcher does. A blank query matches
    /// every module (the normal unfiltered body), mirroring
    /// the field-filter contract.
    pub(crate) fn matches_query(self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        !filter_fields(self.descriptors, query).is_empty()
            || self.extra_search.is_some_and(|matcher| matcher(query))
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

/// Every registered module matching 'query', in registration
/// order. The module-level complement to 'search_fields':
/// content a static descriptor cannot name (Translation's
/// provider names, recommended descriptions and docs links)
/// still makes its module a search hit.
pub(crate) fn search_tabs(query: &str) -> Vec<&'static TabDescriptor> {
    super::tabs::REGISTERED_TABS
        .iter()
        .filter(|tab| tab.matches_query(query))
        .collect()
}

/// Whether the registered field `id` matches `query`. Blank
/// queries match everything (the normal tab body), so the
/// search-filtered tab renderers can gate card visibility on
/// their descriptors without special-casing the empty query.
/// Unknown ids never match a non-blank query.
pub(crate) fn field_matches_query(id: &str, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    search_fields(query).iter().any(|field| field.id == id)
}

/// Whether any of `ids` matches `query` (see
/// `field_matches_query`). The search-filtered tab renderers
/// use this per card: a card is shown when at least one of its
/// fields survives the filter, exactly like the legacy
/// per-tab `*_cards(query)` builders.
pub(crate) fn any_field_matches(ids: &[&str], query: &str) -> bool {
    ids.iter().any(|id| field_matches_query(id, query))
}

#[cfg(test)]
mod tests {
    use super::{
        ControlKind, FieldDescriptor, FieldValidation, any_field_matches, field_matches_query,
        filter_fields, matches_query, normalize_for_search, search_fields, search_tabs,
    };
    use crate::features::settings_ui::navigation::SettingsTab;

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
                validation: FieldValidation::Range {
                    min: 8.0,
                    max: 32.0,
                },
            },
            FieldDescriptor {
                id: "ocr_workers",
                label: "OCR worker count",
                tab: SettingsTab::Ocr,
                keywords: &["threads", "parallel"],
                control_kind: ControlKind::TextInput,
                validation: FieldValidation::NonEmpty,
            },
            FieldDescriptor {
                id: "auto_check_updates",
                label: "Check for updates on startup",
                tab: SettingsTab::Updates,
                keywords: &["update"],
                control_kind: ControlKind::Switch,
                validation: FieldValidation::None,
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
        assert!(
            !matches_query("font ocr", "UI font size"),
            "all tokens must match"
        );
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
        assert_eq!(
            ids(&filter_fields(&fields, "updates")),
            ["auto_check_updates"]
        );
        // Tokens split across different fields match nothing:
        // filtering is per field, never a global join.
        assert!(filter_fields(&fields, "font ocr").is_empty());
    }

    #[test]
    fn descriptors_declare_metadata_for_renderers_and_search() {
        // #302: descriptors are metadata only. The declared
        // validation bounds and control kinds stay pinned so
        // the owning tabs, their commit handlers, and search
        // keep describing one vocabulary.
        let fields = sample_fields();
        assert_eq!(
            fields[0].validation,
            FieldValidation::Range {
                min: 8.0,
                max: 32.0
            }
        );
        assert_eq!(fields[1].validation, FieldValidation::NonEmpty);
        assert_eq!(fields[2].validation, FieldValidation::None);
        assert_eq!(fields[0].control_kind, ControlKind::NumberInput);
        assert_eq!(fields[1].control_kind, ControlKind::TextInput);
        assert_eq!(fields[2].control_kind, ControlKind::Switch);
    }

    #[test]
    fn field_matches_helpers_gate_cards_on_the_same_filter() {
        // Blank queries are the normal tab body: every field
        // (and therefore every card) stays visible.
        assert!(field_matches_query("autosave_enabled", ""));
        assert!(any_field_matches(
            &["autosave_enabled", "autosave_interval_secs"],
            "   "
        ));
        // Per-card gating follows the descriptor filter, so a
        // query that matches one field keeps its card and
        // leaves unrelated cards out.
        assert!(field_matches_query("autosave_enabled", "back up open"));
        assert!(!field_matches_query("ui_font_size", "back up open"));
        assert!(any_field_matches(
            &["style_shadow_enabled", "style_shadow_color"],
            "shadow"
        ));
        assert!(!any_field_matches(
            &["style_bg_color", "style_bg_radius"],
            "shadow"
        ));
        // Unknown ids never match a non-blank query.
        assert!(!field_matches_query("not_a_field", "shadow"));
    }

    #[test]
    fn production_registry_search_covers_the_filled_tab_slices() {
        // #110 registers the mechanism; per-tab issues fill
        // slices in place. General (#111), OCR (#112),
        // Inpaint (#113), Styling (#114), Translation
        // (#115), Project (#356), and Advanced (#116) have
        // landed, so production search returns their
        // descriptors in registration order (general, OCR,
        // Inpaint, Styling, Translation, Project, then
        // Advanced) and nothing else.
        let mut expected_ids: Vec<&str> = crate::features::settings_ui::tabs::general::DESCRIPTORS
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
            "project_series",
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
        // Project (#356): the legacy series-card terms find the
        // project descriptor ("project" also appears in the
        // General autosave label, exactly like the legacy
        // substring match).
        assert!(
            search_fields("project")
                .iter()
                .any(|d| d.id == "project_series"),
            "project must find the project series field"
        );
        for term in ["series", "group", "sidebar"] {
            assert_eq!(
                search_fields(term).iter().map(|d| d.id).collect::<Vec<_>>(),
                ["project_series"],
                "{term} must find only the project series field"
            );
        }
        // Translation (#356): the Options card's legacy terms
        // reach its switch descriptor.
        for term in ["manage", "dropdown"] {
            assert!(
                search_fields(term)
                    .iter()
                    .any(|d| d.id == "free_models_only"),
                "{term} must find the translation options card"
            );
        }
    }

    #[test]
    fn search_tabs_admits_dynamic_provider_catalogue_terms() {
        // #356: module-level search widens the static field
        // filter to Translation's live catalogue, while the
        // other modules keep their descriptor-only matches.
        let translation = |query: &str| {
            search_tabs(query)
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(translation("deepseek"), ["translation"]);
        assert_eq!(translation("OpenAI"), ["translation"]);
        assert_eq!(translation("easiest"), ["translation"]);
        assert_eq!(translation("docs"), ["translation"]);
        assert_eq!(translation("recommended"), ["translation"]);
        assert_eq!(translation("series"), ["project"]);
        assert_eq!(translation("sidebar"), ["project"]);
        assert!(search_tabs("not-a-settings-term").is_empty());
        // Blank queries keep every module in registration
        // order (the normal tab bodies).
        assert_eq!(
            search_tabs("").len(),
            crate::features::settings_ui::tabs::REGISTERED_TABS.len()
        );
    }
}
