//! Results panel wiring for the shared panel edit session
//! (issue #131, plan section 8.3): opening, rendering,
//! commit/cancel keys, blur semantics, and focus return
//! for in-place entry text editing.
//!
//! The session contract itself lives in
//! crate::features::project::edit_session; this module is
//! the Results-specific owner side. The panel holds at
//! most one session (PanelEditSession in an Option field),
//! created by start_panel_edit when editing starts -
//! never in render - and taken out again on every close
//! path, so late blur/enter events after close are no-ops.
//!
//! Open gestures (transitional seam, #125/#131):
//! - Double-clicking a row selects it and emits the #125
//!   EntryActivated event (unchanged; the editor does not
//!   consume it yet, and the future overlay editor owns
//!   the double-click in the viewer). It no longer opens the
//!   panel session: Iced's results row only selected, and
//!   the panel editor opens from the current box instead
//!   (RES-07, #384).
//! - A single left press on the Edit-mode current box opens
//!   the panel session for that entry, matching the Iced
//!   `PanelEntryEdit` press (RES-07, #384); the same press
//!   selects the entry and stops before the row handler.
//! - Programmatic start_panel_edit is the seam the per-row
//!   edit button (#130) and editor rename affordances will
//!   use; it selects the entry first (legacy panel-edit
//!   parity) and is a no-op outside Edit mode (legacy:
//!   Translate mode forbids panel editing) or for entries
//!   outside the visible snapshot.
//!
//! Close semantics (single writer: only the session writes
//! entry text, and only on commit):
//! - Ctrl+Enter commits: the textarea's secondary
//!   PressEnter routes here. Enter inserts a newline
//!   (submit_on_enter is off, matching Iced
//!   ui/src/panel/results.rs:78-97) and Escape commits
//!   through the wrapper keydown, like Ctrl+Enter.
//!   Focus returns to the panel handle (rows are not
//!   focus targets; the panel is - see #125).
//! - Blur commits: focus leaving the textarea commits
//!   like Enter (settings-input precedent, legacy parity
//!   where clicked-away edits were already in the model).
//!   GPUI blur callbacks (the kit InputEvent::Blur and a
//!   direct on_blur guard, both retained take()-deduped)
//!   do not deliver for a textarea inside the virtual
//!   list, so the deterministic paths are interaction
//!   commits owned by this panel: picker applies, row
//!   presses, mode switches, and panel-root mouse-down
//!   (row presses stop propagation in their handler and
//!   the editor wrapper stops presses inside the editor
//!   before they bubble to the root). Focusing the panel
//!   root itself (clicked panel chrome) likewise delivers
//!   no blur callbacks,
//!   so Enter/Escape at panel level commit the deferred
//!   draft instead (see the guard in mod.rs).
//!   Selecting or opening a different entry
//!   commits the open session first (windowless path: the
//!   triggering interaction owns focus after that point).
//! - Switching to Translate mode commits the open session
//!   (editing is forbidden there); deleting the edited
//!   entry drops the session uncommitted in rebuild.
//!
//! While a session is open the panel's own keyboard
//! contract (arrows/Enter activation in mod.rs) stands
//! down: the wrapper stops key propagation and the panel
//! handler early-returns, so caret keys never move the
//! selection mid-edit.

use easyscanlate_model::EntryId;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::*;

use super::ResultsPanelMode;
use super::row::{text_line_height, wrapped_line_count};
use crate::features::project::edit_session::PanelEditSession;
use crate::shell::theme::TEXT_SMALL;

/// Stable debug selector for the in-place editor of an
/// entry, derived from its EntryId like the row selector:
/// the same entry keeps the same selector across frames.
pub(crate) fn panel_edit_selector(id: EntryId) -> String {
    format!("panel-edit-{}", id.0)
}

impl super::ResultsPanel {
    /// The entry currently being edited, if a session is
    /// open.
    pub(crate) fn editing_entry(&self) -> Option<EntryId> {
        self.edit_session.as_ref().map(|session| session.entry())
    }

    /// The retained editor state of the open session (the
    /// row render and tests read it; production callers
    /// drive it only through the session).
    #[cfg(test)]
    pub(crate) fn edit_state(&self) -> Option<Entity<TextareaState>> {
        self.edit_session
            .as_ref()
            .map(|session| session.state().clone())
    }

    /// Open a panel edit session for a visible entry:
    /// commit any session open for another entry, select
    /// this entry, seed a fresh session from its snapshot
    /// display text, subscribe its commit signals, and
    /// move focus into the editor. No-op outside Edit
    /// mode, for invisible entries, or when this entry is
    /// already being edited (the draft is preserved).
    pub(crate) fn start_panel_edit(
        &mut self,
        entry: EntryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode != ResultsPanelMode::Edit {
            return;
        }
        let Some(ix) = self.row_ix(entry) else {
            return;
        };
        if self.editing_entry() == Some(entry) {
            return;
        }
        if self.edit_session.is_some() {
            self.close_edit_session(Some(window), cx, true);
        }
        self.select_entry(entry, cx);
        let seed = self.rows[ix]
            .edit_text()
            .expect("panel editing only exists in Edit mode")
            .clone();
        let mut session =
            PanelEditSession::open(entry, seed.as_str(), self.focus_handle.clone(), window, cx);
        let state = session.state().clone();
        let subscription = cx.subscribe_in(&state, window, |this, _state, event, window, cx| {
            match event {
                // Iced binds Ctrl+Enter, not Enter, to
                // submit (ui/src/panel/results.rs:90-96);
                // plain Enter inserts a newline.
                InputEvent::PressEnter {
                    secondary: true, ..
                }
                | InputEvent::Blur => {
                    this.commit_edit_session(window, cx);
                }
                // The editing row is as tall as its draft
                // (issue #377): a change re-renders so the
                // size table re-measures the row and it grows
                // with the typed lines instead of scrolling
                // inside a fixed slot.
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        session.set_subscription(subscription);
        // Direct blur guard alongside InputEvent::Blur:
        // GPUI on_blur on the textarea handle is the same
        // transition the kit state observes, delivered
        // straight to the panel so a blur commit does not
        // depend on the kit's event emission reaching this
        // subscription first (take() dedupes the pair).
        let textarea_handle = state.read(cx).focus_handle(cx);
        let blur_subscription = cx.on_blur(&textarea_handle, window, |this, window, cx| {
            this.commit_edit_session(window, cx);
        });
        session.set_subscription(blur_subscription);
        self.edit_session = Some(session);
        if let Some(session) = &self.edit_session {
            session.focus_editor(window, cx);
        }
        cx.notify();
    }

    /// Commit the open session (Ctrl+Enter / secondary
    /// PressEnter / Escape / blur): restore focus to the
    /// panel handle, write the draft through the ProjectModel
    /// once, close the session. No-op when no session is open
    /// (late signals after a close land here harmlessly).
    pub(crate) fn commit_edit_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_edit_session(Some(window), cx, true);
    }

    /// Close the open session without writing it, restoring
    /// focus to the panel handle. This is a test seam: the
    /// Iced key contract has no cancel gesture (Escape
    /// commits); production drops an invalidated session in
    /// rebuild, where focus restore is not wanted.
    #[cfg(test)]
    pub(crate) fn cancel_edit_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_edit_session(Some(window), cx, false);
    }

    /// Windowless commit for interactions that own focus
    /// themselves (row presses, mode switches): the draft
    /// lands in the model, focus is left to the trigger
    /// (or to GPUI focus-lost restore on the panel root).
    pub(crate) fn commit_edit_session_deferred(&mut self, cx: &mut Context<Self>) {
        self.close_edit_session(None, cx, true);
    }

    /// The one close path: take the session out first (so
    /// every later signal is a no-op), optionally restore
    /// focus, then commit or drop.
    fn close_edit_session(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
        commit: bool,
    ) {
        let Some(session) = self.edit_session.take() else {
            return;
        };
        if let Some(window) = window {
            session.restore_focus(window, cx);
        }
        if commit {
            let model = self.model.clone();
            session.commit(&model, cx);
        }
        cx.notify();
    }

    /// Editor wrapper keys: Escape commits, matching the
    /// Iced binding (ui/src/panel/results.rs:90-96). Enter
    /// belongs to the textarea and inserts a newline;
    /// Ctrl+Enter commits through the secondary
    /// InputEvent::PressEnter subscription. All other keys
    /// (caret movement, typing) belong to the textarea. The
    /// wrapper stops propagation for every key while editing
    /// (see render_edit_row), so the panel keyboard contract
    /// never sees these.
    pub(crate) fn on_edit_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => self.commit_edit_session(window, cx),
            _ => {}
        }
    }
}

// The kit `Textarea` at `Size::Small` (gpui-component input)
// measures as `text_sm` (0.875rem) text on a 1.25rem line
// height with 8px horizontal / 2px vertical editor padding
// and a 1px frame border. The editing row is measured with
// these so its height follows the draft's wrapped lines
// (issue #377) instead of a fixed slot.
const EDITOR_TEXT_REM: f32 = 0.875;
const EDITOR_LINE_REM: f32 = 1.25;
const EDITOR_PAD_X: f32 = 8.0;
const EDITOR_PAD_Y: f32 = 2.0;
const EDITOR_BORDER: f32 = 1.0;
// The edit row's own chrome: px_3, py_2 and gap_1 - the
// rem-based Tailwind helpers the render below uses.
const EDIT_ROW_PAD_X_REM: f32 = 0.75;
const EDIT_ROW_PAD_Y_REM: f32 = 0.5;
const EDIT_ROW_GAP_REM: f32 = 0.25;

/// Exact height of the in-place editor row for `draft` at the
/// list's width: the row's chrome around a textarea that
/// wraps the draft exactly like the retained editor does, so
/// the row grows with the typed lines instead of scrolling
/// inside a fixed slot (issue #377).
pub(super) fn edit_row_height(window: &mut Window, draft: &str, list_width: Pixels) -> Pixels {
    let rem = window.rem_size();
    let style = window.text_style();
    let label_size = rems(0.75).to_pixels(rem);
    let label_line_height = text_line_height(&style, label_size, window);
    let editor_size = rems(EDITOR_TEXT_REM).to_pixels(rem);
    let editor_line_height = window.pixel_snap(rems(EDITOR_LINE_REM).to_pixels(rem));
    let pad_x = rems(EDIT_ROW_PAD_X_REM).to_pixels(rem);
    let pad_y = rems(EDIT_ROW_PAD_Y_REM).to_pixels(rem);
    let row_gap = rems(EDIT_ROW_GAP_REM).to_pixels(rem);
    let text_width =
        (list_width - pad_x * 2.0 - px(EDITOR_PAD_X * 2.0) - px(EDITOR_BORDER * 2.0)).max(px(1.0));
    let lines = wrapped_line_count(window, draft, editor_size, text_width);
    pad_y * 2.0
        + label_line_height
        + row_gap
        + editor_line_height * lines as f32
        + px(EDITOR_PAD_Y * 2.0 + EDITOR_BORDER * 2.0)
}

/// The editor shown in place of an editing row inside the
/// virtual list: profile label over the retained
/// TextareaState, at the row's declared height (the panel's
/// size table patches this row with [`edit_row_height`], so
/// the slot follows the draft). Keydowns route to the panel
/// session and stop propagation so caret keys stay in the
/// editor.
pub(super) fn render_edit_row(
    panel: Entity<super::ResultsPanel>,
    state: Entity<TextareaState>,
    profile_name: SharedString,
    height: Pixels,
    entry: EntryId,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let selector = panel_edit_selector(entry);
    let key_panel = panel.clone();
    div()
        .id(("panel-edit-row", entry.0))
        .debug_selector(move || selector.clone())
        .h(height)
        .w_full()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .flex()
        .flex_col()
        .gap_1()
        .bg(theme.accent)
        .text_color(theme.accent_foreground)
        .on_key_down(move |event, window, cx| {
            let key_panel = key_panel.clone();
            key_panel.update(cx, |this, cx| {
                this.on_edit_key_down(event, window, cx);
            });
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            // Presses inside the editor (caret placement,
            // the profile label) belong to the session: stop
            // them here so the panel-root click-away commit
            // never sees editor clicks (the textarea itself
            // does not stop propagation - CI pinned this).
            cx.stop_propagation();
        })
        .child(
            div()
                .text_size(TEXT_SMALL)
                // Iced's panel editor keeps the profile label on
                // MUTED_FG while the row is edited; only the
                // textarea content is bright (RES-08, #385).
                .text_color(theme.muted_foreground)
                .child(profile_name),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(Textarea::new(&state).small().w_full()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, EntrySource, NewEntry, Project, Quad};
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Focusable, Modifiers, MouseButton, TestAppContext,
        VisualTestContext, point, px,
    };

    use super::super::{
        ResultsPanel, ResultsPanelMode, entry_base_column_selector, entry_row_selector,
        entry_text_box_selector,
    };
    use super::panel_edit_selector;
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;

    fn quad_at(y: f32) -> Quad {
        Quad {
            points: [[0.0, y], [10.0, y], [10.0, y + 10.0], [0.0, y + 10.0]],
        }
    }

    fn model_with_entries(
        cx: &mut TestAppContext,
        specs: &[(&str, f32)],
    ) -> (Entity<ProjectModel>, Vec<EntryId>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 900.0, 1200.0, cx)
        });
        let entries: Vec<NewEntry> = specs
            .iter()
            .map(|(text, y)| NewEntry {
                source: EntrySource::AutoOcr,
                text: text.to_string(),
                score: 0.9,
                quad: quad_at(*y),
            })
            .collect();
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, entries, cx)
            })
            .expect("non-empty entry batch");
        (model, ids)
    }

    fn panel_on(
        cx: &mut TestAppContext,
        model: Entity<ProjectModel>,
    ) -> (Entity<ResultsPanel>, VisualTestContext) {
        cx.update(init_app);
        let (panel, vcx) = cx.add_window_view(|window, cx| ResultsPanel::new(window, model, cx));
        (panel, vcx.clone())
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    fn display_text(cx: &mut TestAppContext, model: &Entity<ProjectModel>, id: EntryId) -> String {
        model.update(cx, |model, _cx| {
            model
                .project()
                .display_text_for(id)
                .unwrap_or("")
                .to_string()
        })
    }

    fn open_edit(panel: &Entity<ResultsPanel>, vcx: &mut VisualTestContext, id: EntryId) {
        vcx.update(|window, cx| {
            panel.update(cx, |this, cx| this.start_panel_edit(id, window, cx));
        });
        draw(vcx);
    }

    fn set_draft(vcx: &mut VisualTestContext, state: &Entity<TextareaState>, text: &str) {
        vcx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            });
        });
    }

    fn edit_state(cx: &mut TestAppContext, panel: &Entity<ResultsPanel>) -> Entity<TextareaState> {
        panel
            .update(cx, |panel, _cx| panel.edit_state())
            .expect("edit session open")
    }

    fn panel_focused(vcx: &mut VisualTestContext, panel: &Entity<ResultsPanel>) -> bool {
        vcx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.focus_handle(cx).is_focused(window))
        })
    }

    fn editor_focused(vcx: &mut VisualTestContext, state: &Entity<TextareaState>) -> bool {
        vcx.update(|window, cx| state.read(cx).focus_handle(cx).is_focused(window))
    }

    fn editing(cx: &mut TestAppContext, panel: &Entity<ResultsPanel>) -> Option<EntryId> {
        panel.update(cx, |panel, _cx| panel.editing_entry())
    }

    /// `debug_bounds` needs a `'static` selector; row selectors are
    /// runtime strings, so tests leak one per assertion.
    fn debug_selector_static(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    /// Acceptance: panel edit opens with the current text
    /// selected all and focus in the editor; plain Enter
    /// inserts a newline (Iced results binding), Ctrl+Enter
    /// commits through the model (forking off the original
    /// profile, OCR text untouched), closes the session, and
    /// focus returns to the panel (the row owner).
    #[gpui_kit::test]
    fn open_seeds_selection_focus_then_ctrl_enter_commits_with_fork(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        assert_eq!(editing(cx, &panel), Some(ids[0]));
        let state = edit_state(cx, &panel);
        let (value, range) = state.update(cx, |state, _cx| {
            (state.value().to_string(), state.selected_range())
        });
        assert_eq!(value, "alpha", "seeded from the model display text");
        assert_eq!(range, 0..5, "seed text is selected all on open");
        assert!(
            editor_focused(&mut vcx, &state),
            "focus moved into the editor"
        );
        assert!(!panel_focused(&mut vcx, &panel));
        let selector: &'static str = Box::leak(panel_edit_selector(ids[0]).into_boxed_str());
        assert!(
            vcx.debug_bounds(selector).is_some(),
            "editor row drawn in place"
        );

        // Enter edits: the Iced binding inserts a newline
        // and keeps the session open.
        set_draft(&mut vcx, &state, "alpha edited");
        vcx.simulate_keystrokes("enter");
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(editing(cx, &panel), Some(ids[0]), "Enter kept editing");
        assert_eq!(
            display_text(cx, &model, ids[0]),
            "alpha",
            "Enter did not commit"
        );
        let draft = state.update(cx, |state, _cx| state.value().to_string());
        assert!(draft.contains('\n'), "Enter inserted a newline: {draft:?}");

        set_draft(&mut vcx, &state, "alpha edited");
        vcx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(display_text(cx, &model, ids[0]), "alpha edited");
        assert_eq!(editing(cx, &panel), None, "session closed on commit");
        assert!(
            panel_focused(&mut vcx, &panel),
            "focus returns to the panel"
        );
        let (profiles, ocr) = model.update(cx, |model, _cx| {
            let project = model.project();
            (
                project.profiles.len(),
                project.entry(ids[0]).expect("entry").text.clone(),
            )
        });
        assert_eq!(profiles, 2, "first edit off the original forks a profile");
        assert_eq!(ocr, "alpha", "OCR source text stays untouched");
    }

    /// Acceptance: Escape commits, matching the Iced
    /// binding - the draft lands in the model and focus
    /// returns to the panel.
    #[gpui_kit::test]
    fn escape_commits_the_draft(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        let state = edit_state(cx, &panel);
        set_draft(&mut vcx, &state, "discard me");

        vcx.simulate_keystrokes("escape");
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(display_text(cx, &model, ids[0]), "discard me");
        assert_eq!(editing(cx, &panel), None, "session closed on commit");
        assert!(
            panel_focused(&mut vcx, &panel),
            "focus returns to the panel"
        );
    }

    /// Click-away commits (the settings-input blur
    /// precedent, delivered by interaction): applying a
    /// picker pick commits the open draft first, then
    /// applies the pick.
    #[gpui_kit::test]
    fn picker_pick_commits_the_draft_first(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        let state = edit_state(cx, &panel);
        assert!(
            editor_focused(&mut vcx, &state),
            "editor focused before pick"
        );
        set_draft(&mut vcx, &state, "picked write");

        panel.update(cx, |panel, cx| {
            panel.apply_base_pick(easyscanlate_model::ProfileId(0), cx);
        });
        cx.run_until_parked();

        assert_eq!(display_text(cx, &model, ids[0]), "picked write");
        assert_eq!(editing(cx, &panel), None, "session closed by the pick");
    }

    /// Clicking inside the editor itself does not commit:
    /// the panel-root click-away handler never sees the
    /// press (the editor wrapper stops propagation), so
    /// caret placement keeps the session and draft alive.
    #[gpui_kit::test]
    fn clicking_the_editor_keeps_editing(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        let state = edit_state(cx, &panel);
        set_draft(&mut vcx, &state, "still editing");

        let selector: &'static str = Box::leak(panel_edit_selector(ids[0]).into_boxed_str());
        let bounds = vcx.debug_bounds(selector).expect("editor row drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            editing(cx, &panel),
            Some(ids[0]),
            "session survives editor clicks"
        );
        let value = state.update(cx, |state, _cx| state.value().to_string());
        assert_eq!(value, "still editing", "draft survives editor clicks");
    }

    /// RES-07 (#384): the Iced Edit-mode current box opened the
    /// editor on a single press (`UiEvent::PanelEntryEdit`).
    /// The GPUI row keeps that gesture: one left press on the
    /// text box starts the panel session and selects the entry,
    /// while a press on the rest of the row only selects.
    #[gpui_kit::test]
    fn single_press_on_the_edit_text_box_opens_the_editor(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        draw(&mut vcx);
        draw(&mut vcx);

        // Row padding, outside the current box: select only.
        let row = vcx
            .debug_bounds(debug_selector_static(entry_row_selector(ids[1])))
            .expect("second row drawn");
        let padding = point(row.origin.x + px(2.0), row.center().y);
        vcx.simulate_mouse_down(padding, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(padding, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_entry()),
            Some(ids[1]),
            "a row press still selects"
        );
        assert_eq!(
            editing(cx, &panel),
            None,
            "a press outside the current box does not edit"
        );

        // The current box itself: one press opens the editor.
        let text_box = vcx
            .debug_bounds(debug_selector_static(entry_text_box_selector(ids[0])))
            .expect("Edit-mode current box drawn");
        vcx.simulate_mouse_down(text_box.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(text_box.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(
            editing(cx, &panel),
            Some(ids[0]),
            "one press on the current box opens the editor"
        );
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_entry()),
            Some(ids[0]),
            "opening the editor selects the entry"
        );
        let state = edit_state(cx, &panel);
        let value = state.update(cx, |state, _cx| state.value().to_string());
        assert_eq!(value, "alpha", "seeded from the entry's display text");
        assert!(
            editor_focused(&mut vcx, &state),
            "focus moved into the editor"
        );
    }

    /// RES-07 (#384): Translate mode forbids editing (Iced only
    /// selects there), so its read-only base/target boxes carry
    /// no edit press.
    #[gpui_kit::test]
    fn translate_text_boxes_only_select(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx);
        });
        draw(&mut vcx);
        draw(&mut vcx);

        let base = vcx
            .debug_bounds(debug_selector_static(entry_base_column_selector(ids[0])))
            .expect("Translate-mode base column drawn");
        vcx.simulate_mouse_down(base.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(base.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(editing(cx, &panel), None, "Translate mode never edits");
        assert_eq!(
            panel.update(cx, |panel, _cx| panel.selected_entry()),
            Some(ids[0]),
            "the Translate row press still selects"
        );
    }

    /// An unchanged draft commits silently: no model write
    /// (dirty stays clear), session still closes.
    #[gpui_kit::test]
    fn unchanged_ctrl_enter_writes_nothing(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0)]);
        model.update(cx, |model, cx| {
            model.mark_saved(std::path::PathBuf::from("chapter.mmtl"), cx);
        });
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        vcx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();

        assert_eq!(editing(cx, &panel), None);
        let dirty = model.update(cx, |model, _cx| model.is_dirty());
        assert!(!dirty, "unchanged commit must not dirty the model");
        assert_eq!(display_text(cx, &model, ids[0]), "alpha");
    }

    /// Opening a different entry commits the previous
    /// draft first and seeds the new session from its own
    /// text; Translate mode refuses to open a session.
    #[gpui_kit::test]
    fn opening_another_entry_commits_previous_and_translate_refuses(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        let state = edit_state(cx, &panel);
        set_draft(&mut vcx, &state, "alpha v2");

        open_edit(&panel, &mut vcx, ids[1]);
        assert_eq!(display_text(cx, &model, ids[0]), "alpha v2");
        assert_eq!(editing(cx, &panel), Some(ids[1]));
        let state = edit_state(cx, &panel);
        let value = state.update(cx, |state, _cx| state.value().to_string());
        assert_eq!(value, "beta", "new session seeded from its own entry");

        vcx.update(|window, cx| {
            panel.update(cx, |this, cx| this.cancel_edit_session(window, cx));
        });
        panel.update(cx, |panel, cx| {
            panel.set_mode(ResultsPanelMode::Translate, cx)
        });
        assert_eq!(editing(cx, &panel), None);
        open_edit(&panel, &mut vcx, ids[0]);
        assert_eq!(
            editing(cx, &panel),
            None,
            "Translate mode cannot open a session"
        );
    }

    /// Deleting the edited entry drops the session without
    /// committing (external invalidation wins).
    #[gpui_kit::test]
    fn deleting_the_edited_entry_drops_the_session(cx: &mut TestAppContext) {
        let (model, ids) = model_with_entries(cx, &[("alpha", 0.0), ("beta", 20.0)]);
        let (panel, mut vcx) = panel_on(cx, model.clone());
        draw(&mut vcx);

        open_edit(&panel, &mut vcx, ids[0]);
        let state = edit_state(cx, &panel);
        set_draft(&mut vcx, &state, "gone soon");

        model.update(cx, |model, cx| model.delete_entry(ids[0], cx));
        cx.run_until_parked();
        draw(&mut vcx);

        assert_eq!(editing(cx, &panel), None, "session dropped with its entry");
        assert_eq!(display_text(cx, &model, ids[1]), "beta");
    }
}
