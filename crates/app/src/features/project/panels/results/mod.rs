//! ResultsPanel: the retained entity behind the Results Dock
//! panel (issue #125, plan section 8.1; ADR-0001 D4).
//!
//! This replaces the #120 placeholder body in place: same
//! entity role and same stable persisted panel name
//! (RESULTS_PANEL_NAME, "ResultsPanel"), so layouts saved by
//! the skeleton restore into this real panel. Panel-local
//! state stays here (plan section 4.2 anti-god-entity
//! guardrail): the ProjectModel handle, the virtual-list
//! scroll handle, the row snapshot, the selection, and the
//! item-size cache. The editor keeps only its cross-cutting
//! handles and learns about this panel through its events.
//!
//! Observation (coding-guides: retained panel entity):
//! - observe(ProjectModel) redraws the panel on every model
//!   notification, including the notify-only changes
//!   (status, save state) that carry no ModelEvent.
//! - subscribe(ProjectModel, ModelEvent) rebuilds the row
//!   snapshot from committed model state on every model
//!   event, in delivery order, so EntriesAdded /
//!   EntryTextUpdated / EntryDeleted / EntriesReordered /
//!   profile changes all land in the same coherent snapshot.
//! Subscriptions are retained on the panel for its lifetime;
//! dropping the panel unsubscribes.
//!
//! Virtualization (gpui-guide/base/virtual-list.md): a
//! v_virtual_list with variable row heights and its own
//! VirtualListScrollHandle, held on the entity. The size
//! table is rebuilt only when the snapshot version or the
//! window rem size changes (the coding-guides invalidation
//! key for cached layout), never per frame. Only the visible
//! range is rendered; row elements are RenderOnce values
//! keyed by ("entry-row", EntryId) - no index-based ids and
//! no per-row entities. There is no custom scroll-measurement
//! operation: scrolling to an entry goes through the scroll
//! handle's scroll_to_item, whose offsets come from the size
//! table.
//!
//! Selection is an Option<EntryId>, never an index, so it is
//! stable across reorder: the snapshot rebuild keeps the
//! selected id wherever it moved. When the selected entry is
//! deleted, the selection advances to the visible entry that
//! takes its snapshot position (the last entry when the tail
//! was selected, None when the list empties). Row presses
//! select on left mouse-down and activate on double-click;
//! keyboard arrows/Home/End/Page keys move the selection and
//! keep it scrolled into view, Enter activates.
//! SelectionChanged / EntryActivated events report both to
//! the editor (consumers arrive with #126 and later).
//!
//! Out of scope here (issue #125): profile/model pickers,
//! the translation bar (#126), inline editing, and the
//! per-row action buttons (#130). The row shows the selected
//! profile's name and display text only.

use std::rc::Rc;

use easyscanlate_model::{EntryId, ModelEvent};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::*;

use crate::features::project::model::ProjectModel;

mod row;

pub(crate) use row::{EntryRow, EntryRowData, entry_row_selector};
use row::{EntryMouseDownHandler, row_height};

/// Stable persisted name of the Results panel. Once chosen,
/// never change it: saved Dock layouts key on it (owned by
/// the panel now; editor_view re-exports it for its seam).
pub(crate) const RESULTS_PANEL_NAME: &str = "ResultsPanel";
/// Debug selector for the Results panel body.
pub(crate) const RESULTS_PANEL_SELECTOR: &str = "project-editor-results-panel";
/// Stable id of the virtualized entry list element.
const RESULTS_LIST_ID: &str = "results-entries";
/// Empty-list copy when the project has no visible entries.
const EMPTY_TEXT: &str = "No entries yet.";

/// Semantic events the panel reports to its owner (the
/// editor). Selection is reported by stable EntryId, never
/// by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResultsPanelEvent {
    /// The selected entry changed (None when the selection
    /// cleared because its entry left the visible list).
    SelectionChanged(Option<EntryId>),
    /// The selected entry was activated (double-click or
    /// keyboard confirm).
    EntryActivated(EntryId),
}

/// The Results panel entity: retained list state over the
/// shared ProjectModel.
pub(crate) struct ResultsPanel {
    model: Entity<ProjectModel>,
    focus_handle: FocusHandle,
    scroll_handle: VirtualListScrollHandle,
    /// Visible-entry snapshot in model order, rebuilt on
    /// model events. The virtual list indexes into this.
    rows: Vec<EntryRowData>,
    /// Selected entry by stable id (never an index).
    selected: Option<EntryId>,
    /// Bumped on every snapshot rebuild; the size-cache key
    /// half that is not the rem size.
    snapshot_version: u64,
    /// Cached VirtualList size table keyed by
    /// (snapshot version, rem size): rebuilt only when a
    /// model event changes the snapshot or the application
    /// zoom changes, never per frame.
    cached_sizes: Option<(u64, Pixels, Rc<Vec<Size<Pixels>>>)>,
    _subscriptions: Vec<Subscription>,
}

impl ResultsPanel {
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let rows = Self::build_rows(&model, cx);
        let observed = cx.observe(&model, |_this, _model, cx| cx.notify());
        let subscribed = cx.subscribe(&model, |this, _model, _event: &ModelEvent, cx| {
            this.rebuild(cx);
            cx.notify();
        });
        Self {
            model,
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle: VirtualListScrollHandle::new(),
            rows,
            selected: None,
            snapshot_version: 0,
            cached_sizes: None,
            _subscriptions: vec![observed, subscribed],
        }
    }

    /// The shared project model this panel renders from.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The retained visible-entry snapshot, in model order.
    pub(crate) fn rows(&self) -> &[EntryRowData] {
        &self.rows
    }

    /// Number of visible entries in the snapshot.
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The selected entry, by stable id. None until the user
    /// (or a caller on the user's behalf) selects one, or
    /// when the selected entry left the visible list and no
    /// successor remained.
    pub(crate) fn selected_entry(&self) -> Option<EntryId> {
        self.selected
            .filter(|id| self.rows.iter().any(|row| row.id == *id))
    }

    /// Snapshot position of an entry, if visible. Positions
    /// are display coordinates only; identity is the EntryId.
    fn row_ix(&self, id: EntryId) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    /// Snapshot rows from committed model state: every
    /// visible entry in model order, with the selected
    /// profile's name and display text (Project::display_text:
    /// profile translation, OCR fallback).
    fn build_rows(model: &Entity<ProjectModel>, cx: &App) -> Vec<EntryRowData> {
        let model = model.read(cx);
        let project = model.project();
        let profile_name = SharedString::from(project.profiles.selected().name.clone());
        project
            .visible_entries()
            .map(|entry| {
                EntryRowData::new(
                    entry.id,
                    profile_name.clone(),
                    project.display_text(entry),
                )
            })
            .collect()
    }
    /// Rebuild the snapshot from the model and reconcile the
    /// selection: a surviving selected id keeps the selection
    /// wherever it moved (stable across reorder); a deleted
    /// selection advances to the entry now at its old
    /// position, else the last entry, else None.
    fn rebuild(&mut self, cx: &mut App) {
        let old_rows = std::mem::take(&mut self.rows);
        let new_rows = Self::build_rows(&self.model, cx);
        if let Some(selected) = self.selected {
            if !new_rows.iter().any(|row| row.id == selected) {
                let old_ix = old_rows.iter().position(|row| row.id == selected);
                self.selected = old_ix
                    .and_then(|ix| new_rows.get(ix).or_else(|| new_rows.last()))
                    .map(|row| row.id);
            }
        }
        self.rows = new_rows;
        self.snapshot_version = self.snapshot_version.wrapping_add(1);
        self.cached_sizes = None;
    }

    /// The VirtualList size table for the current snapshot,
    /// cached behind Rc and keyed by (snapshot version, rem
    /// size) so ordinary frames clone the handle only. Only
    /// heights are read by a vertical list; the width carries
    /// one rem-scaled nominal value. A changed rem size
    /// (application zoom) rebuilds the table.
    fn item_sizes(&mut self, rem: Pixels) -> Rc<Vec<Size<Pixels>>> {
        if let Some((version, cached_rem, sizes)) = &self.cached_sizes {
            if *version == self.snapshot_version && *cached_rem == rem {
                return sizes.clone();
            }
        }
        let width = px(f32::from(rem) * 20.0);
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            self.rows
                .iter()
                .map(|row| size(width, row_height(row.lines, rem)))
                .collect(),
        );
        self.cached_sizes = Some((self.snapshot_version, rem, sizes.clone()));
        sizes
    }

    /// Select an entry by stable id, emitting
    /// SelectionChanged when the selection actually changes.
    /// Ids outside the visible snapshot are ignored: the
    /// selection can never point at an entry that is not
    /// rendered.
    pub(crate) fn select_entry(&mut self, id: EntryId, cx: &mut Context<Self>) {
        if self.row_ix(id).is_none() {
            return;
        }
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.emit(ResultsPanelEvent::SelectionChanged(Some(id)));
            cx.notify();
        }
    }

    /// Activate an entry: select it, then emit
    /// EntryActivated. Double-click and keyboard confirm
    /// both funnel here.
    pub(crate) fn activate_entry(&mut self, id: EntryId, cx: &mut Context<Self>) {
        if self.row_ix(id).is_none() {
            return;
        }
        self.select_entry(id, cx);
        cx.emit(ResultsPanelEvent::EntryActivated(id));
        cx.notify();
    }

    /// Scroll an entry into the viewport through the scroll
    /// handle (offsets come from the size table; no custom
    /// measurement). Unknown ids are silent no-ops.
    pub(crate) fn scroll_to_entry(&self, id: EntryId) {
        if let Some(ix) = self.row_ix(id) {
            self.scroll_handle.scroll_to_item(ix, ScrollStrategy::Top);
        }
    }

    /// Row press reported by EntryRow: left press selects,
    /// double-click also activates.
    fn handle_row_mouse_down(
        &mut self,
        id: EntryId,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if event.click_count >= 2 {
            self.activate_entry(id, cx);
        } else {
            self.select_entry(id, cx);
        }
    }

    /// Select the snapshot entry at `ix` (clamped) and scroll
    /// it to the top of the viewport.
    fn select_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let id = row.id;
        self.select_entry(id, cx);
        self.scroll_handle.scroll_to_item(ix, ScrollStrategy::Top);
    }

    /// Move the selection by `delta` rows (clamped at both
    /// ends; with no selection, forward starts at the first
    /// row and backward at the last).
    fn move_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected_entry().and_then(|id| self.row_ix(id));
        let next = match current {
            Some(ix) => (ix as i32 + delta).clamp(0, self.rows.len() as i32 - 1) as usize,
            None if delta < 0 => self.rows.len() - 1,
            None => 0,
        };
        self.select_ix(next, cx);
    }

    /// Keyboard contract for the focused panel: arrows and
    /// Home/End/Page keys move the selection (scrolling with
    /// it), Enter activates the selected entry. The panel is
    /// a Tab stop; rows themselves are not focus targets.
    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(1, cx),
            "up" => self.move_selection(-1, cx),
            "page-down" => self.move_selection(10, cx),
            "page-up" => self.move_selection(-10, cx),
            "home" => self.select_ix(0, cx),
            "end" => self.select_ix(self.rows.len().saturating_sub(1), cx),
            "enter" | "return" => {
                if let Some(id) = self.selected_entry() {
                    self.activate_entry(id, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<ResultsPanelEvent> for ResultsPanel {}

impl EventEmitter<PanelEvent> for ResultsPanel {}

impl Focusable for ResultsPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ResultsPanel {
    fn panel_name(&self) -> &'static str {
        RESULTS_PANEL_NAME
    }
}

impl Panel for ResultsPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Results"))
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Results")
    }
}

impl Render for ResultsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let mut root = div()
            .id(RESULTS_PANEL_SELECTOR)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event, _window, cx| {
                this.on_key_down(event, cx);
            }))
            .debug_selector(|| RESULTS_PANEL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .p_3();
        if self.rows.is_empty() {
            root = root.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(EMPTY_TEXT),
            );
            return root;
        }
        let sizes = self.item_sizes(rem);
        let panel = cx.entity();
        let list_panel = panel.clone();
        let list = v_virtual_list(panel, RESULTS_LIST_ID, sizes, move |this, range, window, cx| {
            range
                .map(|ix| {
                    let data = this.rows[ix].clone();
                    let selected = this.selected == Some(data.id);
                    let height = row_height(data.lines, window.rem_size());
                    let entity = list_panel.clone();
                    let id = data.id;
                    let handler: EntryMouseDownHandler =
                        Rc::new(move |event: &MouseDownEvent, _window, cx| {
                            entity.update(cx, |this, cx| {
                                this.handle_row_mouse_down(id, event, cx);
                            });
                        });
                    EntryRow::new(data, selected, height, handler)
                })
                .collect()
        })
        .track_scroll(&self.scroll_handle)
        .size_full();
        // The container owns the viewport edge for the
        // scrollbar (base guide: relative parent, scrollbar as
        // an overlay child); the list itself draws no chrome.
        root.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(list)
                .child(Scrollbar::vertical(&self.scroll_handle)),
        )
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, ImageId, NewEntry, Project, Quad};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    };

    use super::{RESULTS_PANEL_SELECTOR, ResultsPanel, ResultsPanelEvent, entry_row_selector};
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;

    /// Test observer for the panel's semantic events.
    struct Recorder {
        events: Vec<ResultsPanelEvent>,
        _subscriptions: Vec<gpui_kit::Subscription>,
    }

    impl Recorder {
        fn new(panel: &Entity<ResultsPanel>, cx: &mut gpui_kit::Context<Self>) -> Self {
            let subscribed =
                cx.subscribe(panel, |this, _panel, event: &ResultsPanelEvent, _cx| {
                    this.events.push(*event);
                });
            Self {
                events: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    fn quad_at(y: f32) -> Quad {
        Quad {
            points: [[0.0, y], [10.0, y], [10.0, y + 10.0], [0.0, y + 10.0]],
        }
    }

    fn new_entry(text: &str, y: f32) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: quad_at(y),
        }
    }

    /// A model with one image holding `specs` (text, quad-y)
    /// appended in the given order.
    fn model_with_entries(
        cx: &mut TestAppContext,
        specs: &[(&str, f32)],
    ) -> (Entity<ProjectModel>, ImageId, Vec<easyscanlate_model::EntryId>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let entries: Vec<NewEntry> = specs.iter().map(|(text, y)| new_entry(text, *y)).collect();
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, entries, cx)
            })
            .expect("non-empty entry batch");
        (model, image_id, ids)
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<ResultsPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|_window, cx| ResultsPanel::new(model, cx));
        (panel, vcx.clone())
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    fn row_texts(cx: &mut TestAppContext, panel: &Entity<ResultsPanel>) -> Vec<String> {
        panel.update(cx, |panel, _cx| {
            panel
                .rows()
                .iter()
                .map(|row| row.text.to_string())
                .collect()
        })
    }

    /// `debug_bounds` requires a `'static` selector; row
    /// selectors are runtime strings, so tests leak one per
    /// row assertion (test-only, bounded by the row count
    /// each test creates).
    fn row_selector_static(id: easyscanlate_model::EntryId) -> &'static str {
        Box::leak(entry_row_selector(id).into_boxed_str())
    }

    fn row_drawn(vcx: &mut VisualTestContext, id: easyscanlate_model::EntryId) -> bool {
        vcx.debug_bounds(row_selector_static(id)).is_some()
    }

    fn click_row(vcx: &mut VisualTestContext, id: easyscanlate_model::EntryId) {
        let bounds = vcx
            .debug_bounds(row_selector_static(id))
            .expect("row is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    /// Acceptance: rows render from ProjectModel and update
    /// on model events (EntryTextUpdated rebuilds the
    /// snapshot's display text in place).
    #[gpui_kit::test]
    fn rows_render_from_model_and_update_on_model_events(cx: &mut TestAppContext) {
        let (model, _image, ids) = model_with_entries(
            cx,
            &[("alpha", 0.0), ("beta", 20.0), ("gamma\nsecond line", 40.0)],
        );
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        assert!(vcx.debug_bounds(RESULTS_PANEL_SELECTOR).is_some());
        assert!(row_drawn(&mut vcx, ids[0]));
        assert_eq!(row_texts(cx, &panel), vec!["alpha", "beta", "gamma\nsecond line"]);
        // Variable heights: the two-line entry is taller.
        let third = panel.update(cx, |panel, _cx| panel.rows()[2].lines);
        assert_eq!(third, 2);

        model.update(cx, |model, cx| {
            model.set_translation(ids[0], Some("updated alpha".to_string()), cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            row_texts(cx, &panel),
            vec!["updated alpha", "beta", "gamma\nsecond line"]
        );
        assert!(row_drawn(&mut vcx, ids[0]));
    }

    /// Acceptance: selection is stable across reorder (it is
    /// an EntryId, not an index), and deleting the selected
    /// entry advances to the successor at its old position.
    #[gpui_kit::test]
    fn selection_is_stable_across_reorder_and_delete(cx: &mut TestAppContext) {
        // Append out of vertical order on purpose: reorder by
        // position must change every row's index.
        let (model, image_id, ids) =
            model_with_entries(cx, &[("first appended", 60.0), ("second", 10.0), ("third", 30.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        panel.update(cx, |panel, cx| panel.select_entry(ids[0], cx));
        cx.run_until_parked();
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[0]));

        model.update(cx, |model, cx| {
            model.reorder_entries_for_image(image_id, cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            row_texts(cx, &panel),
            vec!["second", "third", "first appended"],
            "reorder applied to the snapshot"
        );
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[0]), "selection followed the EntryId");

        model.update(cx, |model, cx| {
            model.delete_entry(ids[0], cx);
        });
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(row_texts(cx, &panel), vec!["second", "third"]);
        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(
            selected,
            Some(ids[2]),
            "deleted tail selection takes the new last entry"
        );
    }

    /// Row press selects and emits SelectionChanged once;
    /// activation emits EntryActivated for the same entry.
    #[gpui_kit::test]
    fn click_selects_and_activation_emits(cx: &mut TestAppContext) {
        let (model, _image, ids) =
            model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        let recorder = {
            let panel = panel.clone();
            cx.new(move |cx| Recorder::new(&panel, cx))
        };
        draw(&mut vcx);

        click_row(&mut vcx, ids[1]);
        cx.run_until_parked();
        draw(&mut vcx);

        let selected = panel.update(cx, |panel, _cx| panel.selected_entry());
        assert_eq!(selected, Some(ids[1]));
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![ResultsPanelEvent::SelectionChanged(Some(ids[1]))]
        );

        panel.update(cx, |panel, cx| panel.activate_entry(ids[1], cx));
        cx.run_until_parked();
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![
                ResultsPanelEvent::SelectionChanged(Some(ids[1])),
                ResultsPanelEvent::EntryActivated(ids[1]),
            ],
            "activation does not re-emit an unchanged selection"
        );
    }

    /// Acceptance: 1,000 entries stay virtualized - only the
    /// visible range draws - and scroll_to_entry reaches a
    /// never-rendered row through the size table.
    #[gpui_kit::test]
    fn thousand_rows_virtualize_and_scroll(cx: &mut TestAppContext) {
        let specs: Vec<(String, f32)> = (0..1000)
            .map(|i| (format!("entry {i}"), i as f32 * 20.0))
            .collect();
        let spec_refs: Vec<(&str, f32)> =
            specs.iter().map(|(text, y)| (text.as_str(), *y)).collect();
        let (model, _image, ids) = model_with_entries(cx, &spec_refs);
        let (panel, mut vcx) = panel_on(cx, model);
        draw(&mut vcx);

        let count = panel.update(cx, |panel, _cx| panel.row_count());
        assert_eq!(count, 1000);
        assert!(row_drawn(&mut vcx, ids[0]), "first row drawn");
        assert!(
            !row_drawn(&mut vcx, ids[999]),
            "last row not drawn before scrolling (virtualized)"
        );

        panel.update(cx, |panel, _cx| panel.scroll_to_entry(ids[999]));
        for _ in 0..4 {
            draw(&mut vcx);
        }
        assert!(
            row_drawn(&mut vcx, ids[999]),
            "last row drawn after scroll_to_entry"
        );
    }
}
