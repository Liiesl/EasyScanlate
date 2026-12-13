//! GPUI-owned settings state (ADR-0001 D7, plan section 10.3 as amended by ADR-0001;
//! write/notification contract documented in docs-internal/decisions/settings-notifications.md,
//! issue #119).
//!
//! SettingsState is a data-only GPUI entity holding the app's persisted settings as an owned
//! in-memory value: the UI source of truth while the app runs. It is constructed once by the shell
//! (via ShellServices::new) from the store snapshot at boot; feature views receive the cloned
//! Entity<SettingsState> handle, never a global read and never a second construction. The kept
//! easyscanlate-settings crate stays a plain persisted store with get/modify: it is the boot
//! snapshot source and the write-through persistence target of foreground writes, not a UI read
//! path.
//!
//! The entity is deliberately an Entity rather than a Global slot: the app has one window and one
//! shell, so ownership is exactly the shell's lifetime, and passing the handle keeps construction
//! single and explicit (issue #102 acceptance: feature constructors accept handles rather than
//! globals). A Global holding the same handle would only invite unordered reads of a slot nothing
//! observes per-window.
//!
//! Background jobs never receive this entity, a Global, or the store: they receive a
//! SettingsSnapshot taken on the foreground before the job starts -- an owned clone of the settings
//! value carrying the entity revision it was taken at (ADR-0001 D7). Workers read only that clone
//! and never touch GPUI state; results return as owned values and a foreground completion handler
//! applies them explicitly (replace for swap-only refreshes, the settings_ui write helper for
//! persisted writes). Mutating a snapshot mutates only that job's copy.

use gpui_kit::{Context, EventEmitter};

/// Semantic fact emitted after the in-memory settings value changes. Views that only redraw can
/// ignore the event and observe the entity's notify() instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsStateEvent {
    /// The settings value was replaced (payload: the new revision).
    Changed {
        /// Monotonic counter bumped by every replacement, starting at 0 for the boot snapshot.
        revision: u64,
    },
}

/// The GPUI-owned settings value as a data-only entity.
///
/// Construct once (via SettingsState::from_store at boot, inside ShellServices::new), then clone
/// the Entity<SettingsState> handle into every feature that reads or mutates settings. Cloned
/// handles share the one state: mutations through a clone are visible through every other handle,
/// and the entity is released only when the last strong handle drops (the shell's services bundle
/// is the last owner at shutdown).
pub struct SettingsState {
    settings: easyscanlate_settings::Settings,
    revision: u64,
}

impl SettingsState {
    /// Build from an explicit settings value. This is the testable seam and the boot path's leaf:
    /// no store access happens here.
    pub fn new(settings: easyscanlate_settings::Settings) -> Self {
        Self {
            settings,
            revision: 0,
        }
    }

    /// Build from the current persisted store snapshot. Called once at boot by ShellServices::new,
    /// after bootstrap initialized the store.
    pub fn from_store() -> Self {
        Self::new(easyscanlate_settings::get(|s| s.clone()))
    }

    /// The current in-memory settings value.
    pub fn settings(&self) -> &easyscanlate_settings::Settings {
        &self.settings
    }

    /// How many times the in-memory value has been replaced since construction (0 = the boot
    /// snapshot is still current). Test-only reader; production observes `SettingsStateEvent`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// An owned snapshot for a background job: a plain clone of the settings value, carrying no
    /// entity handle and no store lock (ADR-0001 D7 snapshot rule).
    pub fn snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            settings: self.settings.clone(),
            #[cfg(any(test, feature = "test-support"))]
            revision: self.revision,
        }
    }

    /// The swap-only tail shared by every in-memory replacement: it never touches the settings
    /// store. `commit` calls it after the store write succeeds, and background completion handlers
    /// call it directly for values a job already persisted (plan section 10.3: the completion
    /// handler refreshes the affected owners). Callers therefore pass a value whose persisted form
    /// is already on disk; UI writes that must reach disk use update instead.
    ///
    /// Bumps the revision, notifies observers, and emits SettingsStateEvent::Changed exactly once.
    pub fn replace(
        &mut self,
        settings: easyscanlate_settings::Settings,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings;
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        cx.notify();
        cx.emit(SettingsStateEvent::Changed { revision });
    }

    /// Mutate the settings through f, persist the result through the settings store (write-through,
    /// like every foreground UI write today), then swap the in-memory value, bump the revision,
    /// notify, and emit SettingsStateEvent::Changed.
    ///
    /// On a persist failure the in-memory value and revision are unchanged and the error is
    /// returned: the entity never claims a change the store did not accept.
    pub fn update(
        &mut self,
        f: impl FnOnce(&mut easyscanlate_settings::Settings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut next = self.settings.clone();
        f(&mut next);
        self.commit(next, cx).map(|_revision| ())
    }

    /// Like update, but a mutation that leaves the persisted form unchanged commits nothing: no
    /// store write, no revision bump, no notify, no Changed emission. Returns the new revision when
    /// a change committed, None for a no-op. This is the commit behind the settings_ui write helper
    /// (the one foreground write path, issue #119), so each coherent UI change notifies observers
    /// -- including the shell's theme sync -- exactly once, and redundant writes stay silent.
    pub fn update_if_changed(
        &mut self,
        f: impl FnOnce(&mut easyscanlate_settings::Settings),
        cx: &mut Context<Self>,
    ) -> Result<Option<u64>, String> {
        let mut next = self.settings.clone();
        f(&mut next);
        if settings_persisted_equal(&self.settings, &next) {
            return Ok(None);
        }
        self.commit(next, cx).map(Some)
    }

    /// Single commit tail shared by every persisted write: persist through the store, then apply
    /// the already-persisted value through `replace`, whose one swap tail bumps the revision,
    /// notifies, and emits Changed exactly once. The store is written here and only here; `replace`
    /// cannot write it again. On a persist failure nothing is swapped and no revision is claimed.
    fn commit(
        &mut self,
        next: easyscanlate_settings::Settings,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        easyscanlate_settings::modify(|s| *s = next.clone())?;
        self.replace(next, cx);
        Ok(self.revision)
    }
}

/// Whether two settings values have the same persisted form.
///
/// The Settings type has no PartialEq, and the persisted form is the equality that matters for
/// skipping a redundant write: every map field is a BTreeMap (ordered), so the serialized forms
/// compare deterministically. A serialization failure (not expected for this type) reports
/// "changed": never skip a real write because the comparison itself failed.
fn settings_persisted_equal(
    current: &easyscanlate_settings::Settings,
    next: &easyscanlate_settings::Settings,
) -> bool {
    match (serde_json::to_string(current), serde_json::to_string(next)) {
        (Ok(current), Ok(next)) => current == next,
        _ => false,
    }
}

impl EventEmitter<SettingsStateEvent> for SettingsState {}

/// An owned copy of the settings value handed to background jobs (ADR-0001 D7): no entity, no store
/// lock, no GPUI context needed to read it on a worker thread.
///
/// A snapshot is a point-in-time clone. Mutating it (for example a boot prune working on its own
/// copy) does not write back; the owner persists or replaces explicitly on the foreground.
#[derive(Debug, Clone)]
pub struct SettingsSnapshot {
    settings: easyscanlate_settings::Settings,
    /// Entity revision the snapshot was taken at (0 for a detached new value): a foreground
    /// completion can compare it against the entity's current revision to tell whether the job ran
    /// against the current settings or a stale copy.
    #[cfg(any(test, feature = "test-support"))]
    revision: u64,
}

impl SettingsSnapshot {
    /// Wrap an explicit settings value as a detached job snapshot. Prefer SettingsState::snapshot
    /// at job start: it stamps the entity revision this constructor cannot know. Test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(settings: easyscanlate_settings::Settings) -> Self {
        Self {
            settings,
            revision: 0,
        }
    }

    /// The entity revision this snapshot was taken at. Test-only reader.
    #[cfg(any(test, feature = "test-support"))]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The snapshotted settings value.
    pub fn settings(&self) -> &easyscanlate_settings::Settings {
        &self.settings
    }

    /// Mutable access to this job's own copy. Never writes through to the entity or the store.
    /// Test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn settings_mut(&mut self) -> &mut easyscanlate_settings::Settings {
        &mut self.settings
    }

    /// Consume the snapshot into its owned settings value. Test-only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn into_settings(self) -> easyscanlate_settings::Settings {
        self.settings
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{SettingsState, SettingsStateEvent};

    fn sample_settings(ui_font_size: u32) -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            ui_font_size,
            ..easyscanlate_settings::Settings::default()
        }
    }

    #[test]
    fn snapshot_is_an_owned_independent_clone() {
        let state = SettingsState::new(sample_settings(18));
        let snapshot = state.snapshot();
        assert_eq!(snapshot.settings().ui_font_size, 18);

        // Mutating the job's copy never touches the entity's value.
        let mut detached = snapshot.clone();
        detached.settings_mut().ui_font_size = 24;
        assert_eq!(detached.settings().ui_font_size, 24);
        assert_eq!(snapshot.settings().ui_font_size, 18);
        assert_eq!(state.settings().ui_font_size, 18);
        assert_eq!(state.revision(), 0);

        // The owned value round-trips out of the snapshot.
        assert_eq!(snapshot.into_settings().ui_font_size, 18);
    }

    #[gpui_kit::test]
    fn cloned_handle_shares_replacement_and_bumps_revision(cx: &mut TestAppContext) {
        let settings = cx.new(|_| SettingsState::new(sample_settings(14)));
        let clone = settings.clone();
        assert_eq!(settings.entity_id(), clone.entity_id());
        assert_eq!(
            settings.read_with(cx, |s, _cx| s.revision()),
            0,
            "construction is the revision-0 boot snapshot"
        );

        clone.update(cx, |state, cx| state.replace(sample_settings(22), cx));

        // Visible through the original handle: one shared state.
        assert_eq!(
            settings.read_with(cx, |s, _cx| s.settings().ui_font_size),
            22
        );
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);
        assert_eq!(
            settings.read_with(cx, |s, _cx| s.snapshot().settings().ui_font_size),
            22,
            "snapshots taken after a replacement carry the new value"
        );
    }

    #[gpui_kit::test]
    fn update_if_changed_skips_noops_and_commits_changes_once(cx: &mut TestAppContext) {
        let _store_guard = crate::STORE_LOCK.lock().expect("store test lock");
        // A committed change persists through the process-wide
        // store; restore it afterwards like the tab tests do.
        let original = easyscanlate_settings::get(|s| s.clone());
        let settings = cx.new(|_| SettingsState::new(sample_settings(14)));
        let changed = Rc::new(Cell::new(0u64));
        let counter = changed.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&settings, move |_, event: &SettingsStateEvent, _| {
                if matches!(event, SettingsStateEvent::Changed { .. }) {
                    counter.set(counter.get() + 1);
                }
            })
        });

        // No-op mutation: no revision claimed, no emission.
        let outcome = settings.update(cx, |state, cx| {
            state.update_if_changed(|s| s.ui_font_size = 14, cx)
        });
        assert_eq!(outcome, Ok(None), "unchanged persisted form writes nothing");
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 0);

        // Changed mutation: exactly one revision.
        let outcome = settings.update(cx, |state, cx| {
            state.update_if_changed(|s| s.ui_font_size = 22, cx)
        });
        assert_eq!(outcome, Ok(Some(1)));
        assert_eq!(
            changed.get(),
            1,
            "the persisted commit notifies exactly once"
        );
        assert_eq!(
            settings.read_with(cx, |s, _cx| s.settings().ui_font_size),
            22
        );
        assert_eq!(
            easyscanlate_settings::get(|s| s.ui_font_size),
            22,
            "the committed change reached the persisted store"
        );

        // Rewriting the same value afterwards is a no-op again.
        let outcome = settings.update(cx, |state, cx| {
            state.update_if_changed(|s| s.ui_font_size = 22, cx)
        });
        assert_eq!(outcome, Ok(None));
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);
        assert_eq!(changed.get(), 1, "a no-op write must not notify again");

        let _ = easyscanlate_settings::modify(|s| *s = original);
    }

    /// Issue #300: `replace` is the swap-only tail of every persisted commit (and the entry point
    /// for already-persisted background completions). It applies the new value and notifies exactly
    /// once without writing the store again: `commit` persisted the value before calling it.
    #[gpui_kit::test]
    fn replace_is_swap_only_and_notifies_once(cx: &mut TestAppContext) {
        // Work from a clone of whatever the process-wide store
        // currently holds: the replacement differs from it, so a
        // second write would be observable in the comparison.
        let stored = easyscanlate_settings::get(|s| s.clone());
        let stored_form = serde_json::to_string(&stored).expect("serialize store snapshot");
        let mut replacement = stored.clone();
        replacement.ui_font_size = replacement.ui_font_size.wrapping_add(1);

        let settings = cx.new(|_| SettingsState::new(stored));
        let changed = Rc::new(Cell::new(0u64));
        let counter = changed.clone();
        let _subscription = cx.update(|app| {
            app.subscribe(&settings, move |_, event: &SettingsStateEvent, _| {
                if matches!(event, SettingsStateEvent::Changed { .. }) {
                    counter.set(counter.get() + 1);
                }
            })
        });

        settings.update(cx, |state, cx| state.replace(replacement.clone(), cx));

        assert_eq!(
            settings.read_with(cx, |s, _cx| s.settings().ui_font_size),
            replacement.ui_font_size
        );
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);
        assert_eq!(changed.get(), 1, "one swap, one Changed emission");
        assert_eq!(
            easyscanlate_settings::get(|s| serde_json::to_string(s).expect("serialize store")),
            stored_form,
            "replace is swap-only: the persisted store is untouched"
        );
    }

    #[gpui_kit::test]
    fn snapshot_carries_its_revision_and_lags_later_changes(cx: &mut TestAppContext) {
        let settings = cx.new(|_| SettingsState::new(sample_settings(14)));
        let snapshot = settings.read_with(cx, |s, _cx| s.snapshot());
        assert_eq!(snapshot.revision(), 0);
        assert_eq!(snapshot.settings().ui_font_size, 14);

        // A later foreground change advances the entity only:
        // the job's copy keeps its value and its revision.
        settings.update(cx, |state, cx| state.replace(sample_settings(22), cx));
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);
        assert_eq!(
            snapshot.revision(),
            0,
            "snapshot revision is a point-in-time stamp"
        );
        assert_eq!(snapshot.settings().ui_font_size, 14);

        // A snapshot taken now stamps the new revision.
        let fresh = settings.read_with(cx, |s, _cx| s.snapshot());
        assert_eq!(fresh.revision(), 1);
        assert_eq!(fresh.settings().ui_font_size, 22);

        // Detached construction knows no entity revision.
        assert_eq!(
            super::SettingsSnapshot::new(sample_settings(9)).revision(),
            0
        );
    }
}

pub mod tab;
pub mod write;

pub use tab::SettingsTab;
pub use write::{SettingsWriteOutcome, write_settings};

/// Serializes the two settings-state tests that mutate the process-wide persisted store: they
/// run in the same crate test binary and must not interleave their save/restore windows.
#[cfg(test)]
pub(crate) static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
