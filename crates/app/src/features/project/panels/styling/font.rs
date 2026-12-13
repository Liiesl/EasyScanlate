//! Font picker for the Styling panel (issue #127, plan
//! section 8.1): a searchable `Combobox` over the text
//! system's font families, grouped into `Featured`
//! (bundled families, curated order) and `All fonts`.
//!
//! Enumeration follows the fonts guide: families come from
//! `cx.text_system().all_font_names()` per render (bundled
//! faces registered at startup plus system fonts; faces
//! loaded later join on the next frame). The featured/rest
//! partition stays pure in the model crate
//! (`partition_featured_fonts`); this module only maps the
//! indices to combobox items and keeps a not-yet-listed
//! current family selectable (the series-picker precedent).

use easyscanlate_model::{ALL_FONTS_LABEL, FEATURED_FONTS_LABEL, partition_featured_fonts};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::combobox::{Combobox, ComboboxState};
use gpui_kit::component::searchable_list::{SearchableGroup, SearchableListItem, SearchableVec};
use gpui_kit::*;

use crate::shell::theme::design_rems;

/// One font family offered by the picker. The value is the
/// family name itself, stored verbatim into
/// `EntryStyle::font_family` on selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontOption {
    pub(crate) name: String,
}

impl FontOption {
    /// One dropdown row: the family name previewed in its own face.
    /// The closed field keeps the UI font because the trigger reads
    /// `title()`; only open rows run through this renderer.
    fn row(&self) -> Div {
        let name = self.name.clone();
        div()
            .font_family(SharedString::from(name.clone()))
            .debug_selector(move || format!("styling-font-row-{name}"))
            .child(self.title())
    }
}

impl SearchableListItem for FontOption {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.name.clone())
    }

    fn value(&self) -> &String {
        &self.name
    }

    /// SP-09: the kit Combobox exposes the searchable-list row hook,
    /// so every family previews in its own face (legacy Iced
    /// `advanced_dropdown` per-item font). Defined for both the
    /// plain and the match-highlighted renderer so search keeps the
    /// preview.
    fn render(&self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        self.row()
    }

    fn render_highlighted(
        &self,
        _query: &str,
        _window: &mut Window,
        _cx: &mut App,
    ) -> impl IntoElement {
        self.row()
    }
}

/// The font combobox state type: grouped searchable list of
/// families (Featured first, then All fonts).
pub(crate) type FontComboboxState = ComboboxState<SearchableVec<SearchableGroup<FontOption>>>;

/// Split `installed` (sorted, deduped union of system and
/// bundled families) into `(featured, rest)` family names
/// for the picker groups, via the pure model partition. A
/// current family missing from `installed` (not yet loaded,
/// or removed from the system) is appended to `rest` so it
/// stays selectable, mirroring the series picker's
/// preserved-selection rule.
pub(crate) fn partition_font_names(
    installed: &[String],
    current: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let (featured_ix, rest_ix) = partition_featured_fonts(installed);
    let mut featured: Vec<String> = featured_ix
        .iter()
        .map(|&ix| installed[ix].clone())
        .collect();
    let mut rest: Vec<String> = rest_ix.iter().map(|&ix| installed[ix].clone()).collect();
    if let Some(current) = current
        && !installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(current))
        && !featured
            .iter()
            .any(|name| name.eq_ignore_ascii_case(current))
        && !rest.iter().any(|name| name.eq_ignore_ascii_case(current))
    {
        rest.push(current.to_string());
    }
    // Bundled order comes from the partition; keep the
    // featured list exactly as partitioned (already deduped
    // by construction against `installed`).
    featured.dedup();
    (featured, rest)
}

/// Combobox items for the picker: the Featured group in
/// bundled order, then All fonts deduped against it.
pub(crate) fn build_font_items(
    installed: &[String],
    current: Option<&str>,
) -> SearchableVec<SearchableGroup<FontOption>> {
    let (featured, rest) = partition_font_names(installed, current);
    let to_options = |names: Vec<String>| -> Vec<FontOption> {
        names.into_iter().map(|name| FontOption { name }).collect()
    };
    SearchableVec::new(vec![
        SearchableGroup::new(FEATURED_FONTS_LABEL).items(to_options(featured)),
        SearchableGroup::new(ALL_FONTS_LABEL).items(to_options(rest)),
    ])
}

/// Test/debug selector for the open-picker interaction test.
pub(crate) const STYLING_FONT_PICKER_SELECTOR: &str = "styling-font-picker";

/// The font picker field: a caption over the combobox.
/// Value-like (RenderOnce): the retained combobox state
/// lives on the panel; this only renders it. The closed field
/// stays in the UI font; open rows preview each family in its
/// own face through `FontOption::render` (SP-09).
#[derive(IntoElement)]
pub(crate) struct FontField {
    combobox: Entity<FontComboboxState>,
    enabled: bool,
}

impl FontField {
    pub(crate) fn new(combobox: Entity<FontComboboxState>, enabled: bool) -> Self {
        Self { combobox, enabled }
    }
}

impl RenderOnce for FontField {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(design_rems(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child("Font"),
            )
            .child(
                div()
                    .w_full()
                    .debug_selector(|| STYLING_FONT_PICKER_SELECTOR.to_string())
                    .child(
                        Combobox::new(&self.combobox)
                            .placeholder("Select font")
                            .search_placeholder("Search fonts...")
                            .w_full()
                            .disabled(!self.enabled),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::partition_font_names;

    fn names(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }

    #[test]
    fn featured_keeps_bundled_order_and_rest_dedupes() {
        let installed: Vec<String> = ["Arial", "Anime Ace", "augie", "Verdana"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (featured, rest) = partition_font_names(&installed, None);
        // Bundled order (Anime Ace before augie), not installed order.
        assert_eq!(names(&featured), vec!["Anime Ace", "augie"]);
        assert_eq!(names(&rest), vec!["Arial", "Verdana"]);
    }

    #[test]
    fn missing_bundled_families_are_skipped_case_insensitively() {
        let installed: Vec<String> = ["ANIME ACE", "Arial"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (featured, rest) = partition_font_names(&installed, None);
        assert_eq!(names(&featured), vec!["ANIME ACE"]);
        assert_eq!(names(&rest), vec!["Arial"]);
    }

    #[test]
    fn unlisted_current_family_is_preserved_in_rest() {
        let installed: Vec<String> = ["Arial"].iter().map(|s| s.to_string()).collect();
        let (featured, rest) = partition_font_names(&installed, Some("Komika Boo"));
        assert!(featured.is_empty());
        assert_eq!(names(&rest), vec!["Arial", "Komika Boo"]);
        // Already-listed current family is not duplicated.
        let (_, rest) = partition_font_names(&installed, Some("Arial"));
        assert_eq!(names(&rest), vec!["Arial"]);
        // Case-variant of a listed family is not duplicated either.
        let (_, rest) = partition_font_names(&installed, Some("arial"));
        assert_eq!(names(&rest), vec!["Arial"]);
    }
}
