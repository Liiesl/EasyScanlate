//! GPUI-owned settings state (ADR-0001 D7, plan section 10.3 as
//! amended by ADR-0001).
//!
//! SettingsState is a data-only GPUI entity holding the app's
//! persisted settings as an owned in-memory value. The kept
//! easyscanlate-settings crate stays a plain process-wide store
//! with get/modify and persistence to disk: background engine
//! threads read it with no GPUI context available, so the static
//! store remains for them and for write-through persistence. The UI
//! source of truth while the app runs is this entity, constructed
//! once by the shell (via ShellServices::new) from the store
//! snapshot; feature views receive the cloned
//! Entity<SettingsState> handle, never a global read and never a
//! second construction.
//!
//! The entity is deliberately an Entity rather than a Global
//! slot: the app has one window and one shell, so ownership is
//! exactly the shell's lifetime, and passing the handle keeps
//! construction single and explicit (issue #102 acceptance:
//! feature constructors accept handles rather than globals). A
//! Global holding the same handle would only invite unordered
//! reads of a slot nothing observes per-window.
//!
//! Background jobs never receive this entity or the store: they
//! receive a SettingsSnapshot, an owned clone of the settings
//! value (ADR-0001 D7). Mutating a snapshot mutates only that job's
//! copy; writing back goes through the entity (update persists,
//! replace swaps the in-memory value only, for foreground
//! completions of background store writes per plan section 10.3).

use gpui_kit::{Context, EventEmitter};

/// Semantic fact emitted after the in-memory settings value changes.
/// Views that only redraw can ignore the event and observe the
/// entity's notify() instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsStateEvent {
    /// The settings value was replaced (payload: the new revision).
    Changed {
        /// Monotonic counter bumped by every replacement, starting
        /// at 0 for the boot snapshot.
        revision: u64,
    },
}

/// The GPUI-owned settings value as a data-only entity.
///
/// Construct once (via SettingsState::from_store at boot, inside
/// ShellServices::new), then clone the Entity<SettingsState>
/// handle into every feature that reads or mutates settings.
/// Cloned handles share the one state: mutations through a clone
/// are visible through every other handle, and the entity is
/// released only when the last strong handle drops (the shell's
/// services bundle is the last owner at shutdown).
pub(crate) struct SettingsState {
    settings: easyscanlate_settings::Settings,
    revision: u64,
}

impl SettingsState {
    /// Build from an explicit settings value. This is the testable
    /// seam and the boot path's leaf: no store access happens here.
    pub(crate) fn new(settings: easyscanlate_settings::Settings) -> Self {
        Self {
            settings,
            revision: 0,
        }
    }

    /// Build from the current persisted store snapshot. Called once
    /// at boot by ShellServices::new, after bootstrap initialized
    /// the store.
    pub(crate) fn from_store() -> Self {
        Self::new(easyscanlate_settings::get(|s| s.clone()))
    }

    /// The current in-memory settings value.
    pub(crate) fn settings(&self) -> &easyscanlate_settings::Settings {
        &self.settings
    }

    /// How many times the in-memory value has been replaced since
    /// construction (0 = the boot snapshot is still current).
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// An owned snapshot for a background job: a plain clone of the
    /// settings value, carrying no entity handle and no store lock
    /// (ADR-0001 D7 snapshot rule).
    pub(crate) fn snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            settings: self.settings.clone(),
        }
    }

    /// Replace the in-memory value without persisting, bump the
    /// revision, notify observers, and emit
    /// SettingsStateEvent::Changed.
    ///
    /// Use after a background-thread store write completes on the
    /// foreground (plan section 10.3: the completion handler
    /// refreshes the affected owners), or in tests. UI writes that
    /// must reach disk use update instead.
    pub(crate) fn replace(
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

    /// Mutate the settings through f, persist the result through
    /// the settings store (write-through, like every foreground UI
    /// write today), then swap the in-memory value, bump the
    /// revision, notify, and emit SettingsStateEvent::Changed.
    ///
    /// On a persist failure the in-memory value and revision are
    /// unchanged and the error is returned: the entity never claims
    /// a change the store did not accept.
    pub(crate) fn update(
        &mut self,
        f: impl FnOnce(&mut easyscanlate_settings::Settings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut next = self.settings.clone();
        f(&mut next);
        let stored = next.clone();
        easyscanlate_settings::modify(|s| *s = stored)?;
        self.settings = next;
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        cx.notify();
        cx.emit(SettingsStateEvent::Changed { revision });
        Ok(())
    }
}

impl EventEmitter<SettingsStateEvent> for SettingsState {}

/// An owned copy of the settings value handed to background jobs
/// (ADR-0001 D7): no entity, no store lock, no GPUI context needed
/// to read it on a worker thread.
///
/// A snapshot is a point-in-time clone. Mutating it (for example a
/// boot prune working on its own copy) does not write back; the
/// owner persists or replaces explicitly on the foreground.
#[derive(Debug, Clone)]
pub(crate) struct SettingsSnapshot {
    settings: easyscanlate_settings::Settings,
}

impl SettingsSnapshot {
    /// Wrap an explicit settings value as a job snapshot.
    pub(crate) fn new(settings: easyscanlate_settings::Settings) -> Self {
        Self { settings }
    }

    /// The snapshotted settings value.
    pub(crate) fn settings(&self) -> &easyscanlate_settings::Settings {
        &self.settings
    }

    /// Mutable access to this job's own copy. Never writes through
    /// to the entity or the store.
    pub(crate) fn settings_mut(&mut self) -> &mut easyscanlate_settings::Settings {
        &mut self.settings
    }

    /// Consume the snapshot into its owned settings value.
    pub(crate) fn into_settings(self) -> easyscanlate_settings::Settings {
        self.settings
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::SettingsState;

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
}