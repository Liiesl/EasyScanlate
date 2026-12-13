//! Shared panel edit session: one retained session per
//! editing surface (issue #131, plan section 8.3;
//! ADR-0001 D4).
//!
//! This module replaces the legacy shared text buffer
//! (Tab.edit_content, one iced text_editor::Content bounced
//! between the overlay and panel editors through an
//! EditOrigin switch in src/app/edit.rs). There is no
//! shared edit buffer and no origin tag here: each surface
//! owns at most one PanelEditSession, created when editing
//! starts and dropped when it ends. Render never creates
//! one (coding-guides: focus ownership and retained
//! component state live in constructors and open methods,
//! not in render).
//!
//! Lifecycle (the contract panel surfaces consume):
//! - open: the owner calls PanelEditSession::open with the
//!   entry id, the model's current display text, and the
//!   FocusHandle to restore on close. A fresh
//!   Entity<TextareaState> is created from that seed, its
//!   content is selected all (the legacy start_inline_edit
//!   behaviour: the first keystroke replaces the text), and
//!   the owner moves focus into it. Nothing is written to
//!   the model while the session is open: the draft lives
//!   only in the TextareaState (single-writer rule).
//! - commit (Ctrl+Enter / secondary PressEnter, Escape, or
//!   blur): the owner takes the session out, restores focus,
//!   and calls commit, which writes the draft through
//!   ProjectModel exactly once (see commit). A draft equal
//!   to the seed is a silent no-op: no model event, no dirty
//!   change.
//! - newline (Enter or Shift+Enter): the textarea inserts a
//!   line break and the session stays open, matching the
//!   Iced editor binding (ui/src/main_area/edit.rs:88-93 and
//!   ui/src/panel/results.rs:78-97: Enter edits, Escape or
//!   Ctrl+Enter commit).
//! - cancel: only external invalidation drops a session
//!   uncommitted. The model is untouched; the seeded text
//!   stands.
//! - external invalidation: if the bound entry leaves the
//!   owner's snapshot (deleted, project replaced), the
//!   owner drops the session without committing. GPUI's
//!   focus-lost restore then lands on the nearest rendered
//!   ancestor (the panel root).
//!
//! Focus ownership (gpui-guide/docs/focus.md): the handle
//! passed at open is retained by the session for its whole
//! life and focused again on close. Callers pass the panel
//! entity's own handle, so focus returns to the panel that
//! owns the selected row (rows are not focus targets; the
//! panel is, per #125).
//!
//! Commit write path: ProjectModel::set_translation in the
//! selected profile, preceded by ProjectModel::fork_for_edit
//! when a draft actually changes text. The fork preserves
//! the legacy invariant (src/app/edit.rs, first-keystroke
//! fork): editing the original profile's display text forks
//! a fresh profile first, so the OCR source text is never
//! overwritten. When no fork is needed the commit emits
//! exactly one ModelEvent::EntryTextUpdated; a fork adds
//! its ProfileCreated/ProfileSelected pair ahead of it, in
//! the single model update below.
//!
//! The Results panel is the first consumer
//! (panels/results/edit.rs). The Phase 5 viewer overlay
//! editor (viewer/inline_editor.rs, issue #145) is the
//! second: ViewerPanel holds this same session type for
//! its surface and reuses the open/commit/cancel
//! contract verbatim, with no second draft buffer and
//! no origin switch.

use easyscanlate_model::EntryId;
use gpui_kit::component::input::TextareaState;
use gpui_kit::{
    App, AppContext as _, Entity, FocusHandle, Focusable as _, Subscription, Window,
};

use crate::features::project::model::ProjectModel;

/// One open panel edit: the retained TextareaState seeded
/// from the model, the entry it edits, and the focus target
/// to restore on close. At most one exists per surface at
/// any time; the owner holds it in an Option and takes it
/// out to close (commit or invalidation), so a late Blur
/// or secondary PressEnter event after close finds no
/// session and is a no-op (the owner guards on the Option).
pub(crate) struct PanelEditSession {
    /// Entry being edited, by stable id (never an index).
    entry: EntryId,
    /// Retained editor state, created in open() from the
    /// seed text. This is the only draft buffer in the
    /// panel; the model is not written until commit.
    state: Entity<TextareaState>,
    /// Text the session was seeded with. A commit whose
    /// draft still equals the seed writes nothing.
    seeded_text: String,
    /// Focus target restored on close (the owning panel's
    /// handle). Retained for the session's whole life.
    restore_handle: FocusHandle,
    /// The owner's subscriptions for this state's commit
    /// signals (a secondary InputEvent PressEnter, or Blur,
    /// plus the direct on_blur guard), retained so dropping
    /// the session unsubscribes. Set by the owner right after
    /// open().
    subscriptions: Vec<Subscription>,
}

impl PanelEditSession {
    /// Create a session for entry seeded with seed_text:
    /// builds the TextareaState outside render, selects all
    /// of the seed (legacy open behaviour), and retains
    /// restore_handle for close. Enter inserts a newline
    /// (submit_on_enter is off, matching Iced); the owner's
    /// secondary PressEnter (Ctrl+Enter) / Escape / blur
    /// close paths commit. The editor auto-grows to the
    /// configured row cap.
    pub(crate) fn open(
        entry: EntryId,
        seed_text: &str,
        restore_handle: FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(seed_text)
                .auto_grow(1, 6)
                .submit_on_enter(false)
        });
        state.update(cx, |state, cx| state.select_all(window, cx));
        Self {
            entry,
            state,
            seeded_text: seed_text.to_string(),
            restore_handle,
            subscriptions: Vec::new(),
        }
    }

    /// Retain one of the owner's event subscriptions
    /// (created from the returned state entity) for the
    /// session's life.
    pub(crate) fn set_subscription(&mut self, subscription: Subscription) {
        self.subscriptions.push(subscription);
    }

    /// The entry being edited.
    pub(crate) fn entry(&self) -> EntryId {
        self.entry
    }

    /// The retained editor state (render and test seam).
    pub(crate) fn state(&self) -> &Entity<TextareaState> {
        &self.state
    }

    /// The current draft text.
    pub(crate) fn draft(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    /// Whether the draft still equals the seeded text.
    pub(crate) fn is_unchanged(&self, cx: &App) -> bool {
        self.draft(cx) == self.seeded_text
    }

    /// Move focus into the editor. The owner calls this on
    /// open, never from render.
    pub(crate) fn focus_editor(&self, window: &mut Window, cx: &mut App) {
        self.state.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Return focus to the retained restore target. The
    /// owner calls this on every close path (commit and
    /// cancel alike) before dropping the session.
    pub(crate) fn restore_focus(&self, window: &mut Window, cx: &mut App) {
        self.restore_handle.focus(window, cx);
    }

    /// Write the draft through the ProjectModel and consume
    /// the session. Returns whether a model write landed:
    /// false when the draft is unchanged (silent no-op, no
    /// event, no dirty change) or when the entry no longer
    /// exists in the model (external deletion wins; the
    /// draft is discarded with the session).
    ///
    /// The write is one ProjectModel update: fork_for_edit
    /// first when the selected profile is the original (see
    /// the module docs), then set_translation, which emits
    /// the single EntryTextUpdated for the text change.
    pub(crate) fn commit(self, model: &Entity<ProjectModel>, cx: &mut App) -> bool {
        // The subscription is retained purely for its
        // lifetime (dropping the session unsubscribes);
        // this read keeps that intent explicit to the
        // dead-code lint.
        let _ = &self.subscriptions;
        if self.is_unchanged(cx) {
            return false;
        }
        if model.read(cx).project().entry(self.entry).is_none() {
            return false;
        }
        let draft = self.draft(cx).to_string();
        let entry = self.entry;
        model.update(cx, |model, cx| {
            let _ = model.fork_for_edit(cx);
            model.set_translation(entry, Some(draft), cx);
        });
        true
    }
}

