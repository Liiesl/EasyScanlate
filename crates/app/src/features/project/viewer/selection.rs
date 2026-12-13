//! Selection snapshot helpers for the viewer (issue
//! #141, plan 7.4): the editor owns the one selection
//! (ProjectEditor::selected_entry, fed by the Results
//! panel and by viewer EntryClicked events) and hands
//! the element an EntryId snapshot per frame, the same
//! one-way push pattern as the manual-mode snapshot
//! (#143). This module derives the selected-entry hit
//! context (input::SelectedHit) from the prepaint entry
//! regions so resolve_hit, handle painting, and handle
//! hitboxes all read the one window-space quad resolved
//! that frame - a stale pixel rect can never survive a
//! zoom or scroll (hit_test.rs coordinate spaces).

use easyscanlate_model::EntryId;

use super::hit_test::EntryHitRegion;
use super::input::SelectedHit;

/// The selected entry's window-space hit context from
/// this frame's resolved entry regions, or None when
/// nothing is selected or the selected entry paints no
/// region this frame (off-screen, or its pane strip
/// carries no overlay layer). Later regions win, the
/// same paint-order rule as hit_test::hit_entry: a
/// page repeated across panes keeps its current-pane
/// region, the last one resolved.
pub(crate) fn selected_hit(
    regions: &[EntryHitRegion],
    selected: Option<EntryId>,
) -> Option<SelectedHit> {
    let id = selected?;
    regions
        .iter()
        .rev()
        .find(|region| region.id == id)
        .map(|region| SelectedHit {
            page_index: region.page_index,
            id: region.id,
            bounds: region.bounds,
            quad: region.quad,
        })
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, Quad};
    use gpui_kit::{Bounds, point, px, size};

    use super::selected_hit;
    use crate::features::project::viewer::hit_test::resolve_entry_region;

    fn region(
        page_index: usize,
        id: EntryId,
        x: f32,
    ) -> crate::features::project::viewer::hit_test::EntryHitRegion {
        let tile = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(200.0), px(200.0)),
        };
        resolve_entry_region(
            page_index,
            id,
            Quad::from_xyxy(x, x, x + 50.0, x + 50.0),
            tile,
            100.0,
        )
        .expect("usable fixture resolves")
    }

    #[test]
    fn selected_hit_picks_the_selected_region() {
        let regions = vec![region(0, EntryId(1), 0.0), region(1, EntryId(2), 10.0)];
        let hit = selected_hit(&regions, Some(EntryId(2))).expect("selected region resolves");
        assert_eq!(hit.page_index, 1);
        assert_eq!(hit.id, EntryId(2));
        assert_eq!(hit.bounds.origin, point(px(20.0), px(20.0)));

        // Nothing selected, unknown id, and an empty
        // frame all resolve to no hit context: no
        // handles paint and no handle regions route.
        assert_eq!(selected_hit(&regions, None), None);
        assert_eq!(selected_hit(&regions, Some(EntryId(9))), None);
        assert_eq!(selected_hit(&[], Some(EntryId(1))), None);
    }

    #[test]
    fn selected_hit_last_region_wins_across_panes() {
        // The same entry in two panes (#144): the
        // current pane resolves last, so its window
        // rect is the hit context.
        let regions = vec![region(0, EntryId(1), 0.0), region(0, EntryId(1), 40.0)];
        let hit = selected_hit(&regions, Some(EntryId(1))).expect("selected region resolves");
        assert_eq!(hit.bounds.origin, point(px(80.0), px(80.0)));
    }
}
