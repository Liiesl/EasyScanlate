//! The one foreground write path for settings UI (issue #119,
//! ADR-0001 D7, plan section 10.3 as amended): settings tabs
//! commit through `write_settings` on the shell-owned
//! `Entity<SettingsState>` handle stored on the view.
//!
//! Contract (docs-internal/decisions/settings-notifications.md):
//!
//! - A mutation that changes the persisted form persists through
//!   the store, swaps the entity value, bumps the revision, and
//!   notifies observers + emits `Changed` exactly once
//!   (`SettingsState::update_if_changed`).
//! - A mutation that leaves the persisted form unchanged writes
//!   nothing: no store write, no revision bump, no notify, so
//!   the shell's theme sync is not refreshed redundantly.
//! - A persist failure swaps nothing and reports `Failed`: the
//!   entity never claims a change the store did not accept.
//!
//! Theme sync is deliberately not done here: the shell observes
//! the settings entity, and its single notify drives the
//! settings observer into `Theme::update` (the only theme write
//! path). Tabs never call `Theme::update` themselves.
//!
//! Background work never calls this helper (it has no GPUI
//! context): jobs receive a `SettingsSnapshot` taken on the
//! foreground, and foreground completion handlers apply their
//! owned results explicitly.

use gpui_kit::{Context, Entity};

use crate::settings_state::SettingsState;

/// Outcome of one coherent foreground settings write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsWriteOutcome {
    /// Persisted, swapped, and notified exactly once; carries the
    /// new entity revision.
    Written {
        /// Entity revision after the commit.
        revision: u64,
    },
    /// The mutation left the persisted form unchanged: nothing
    /// was written, bumped, or notified.
    Unchanged,
    /// The store rejected the write; the entity value and
    /// revision are unchanged.
    Failed {
        /// Persist error from the settings store.
        error: String,
    },
}

/// Write settings through the shell-owned entity: mutate a
/// clone, persist + swap + notify/emit once when the persisted
/// form changed, and report what happened so callers can
/// surface failures without guessing.
///
/// `cx` is the caller's own context (any view/entity hosting
/// the write); the entity update runs inside it, like every
/// other `Entity<SettingsState>` write in the settings UI.
pub(crate) fn write_settings<V>(
    settings: &Entity<SettingsState>,
    cx: &mut Context<V>,
    mutate: impl FnOnce(&mut easyscanlate_settings::Settings),
) -> SettingsWriteOutcome {
    match settings.update(cx, |state, cx| state.update_if_changed(mutate, cx)) {
        Ok(Some(revision)) => SettingsWriteOutcome::Written { revision },
        Ok(None) => SettingsWriteOutcome::Unchanged,
        Err(error) => SettingsWriteOutcome::Failed { error },
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Subscription, TestAppContext};

    use super::{SettingsWriteOutcome, write_settings};
    use crate::settings_state::{SettingsState, SettingsStateEvent};

    /// Host entity for writes: subscribes to the settings entity
    /// and counts `Changed` emissions, so the test pins the
    /// exactly-one-notify contract instead of inferring it from
    /// the revision alone.
    struct Probe {
        changed: Rc<Cell<u64>>,
        _subscription: Subscription,
    }

    fn sample(ui_font_size: u32) -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            ui_font_size,
            ..easyscanlate_settings::Settings::default()
        }
    }

    #[gpui_kit::test]
    fn write_settings_commits_once_and_skips_noops(cx: &mut TestAppContext) {
        // Committed writes persist through the process-wide
        // store; restore it afterwards like the tab tests do.
        let original = easyscanlate_settings::get(|s| s.clone());

        let settings = cx.new(|_| SettingsState::new(sample(14)));
        let settings_in_probe = settings.clone();
        let probe = cx.new(move |cx| {
            let changed = Rc::new(Cell::new(0u64));
            let counter = changed.clone();
            let subscription = cx.subscribe(
                &settings_in_probe,
                move |_, _, event: &SettingsStateEvent, _cx| {
                    if matches!(event, SettingsStateEvent::Changed { .. }) {
                        counter.set(counter.get() + 1);
                    }
                },
            );
            Probe {
                changed,
                _subscription: subscription,
            }
        });
        let changed_count =
            |cx: &mut TestAppContext| probe.read_with(cx, |probe, _cx| probe.changed.get());

        // A changed value commits exactly once: revision 1, one
        // Changed emission, persisted store updated.
        let outcome = probe.update(cx, |_, pcx| {
            write_settings(&settings, pcx, |s| s.ui_font_size = 20)
        });
        assert_eq!(outcome, SettingsWriteOutcome::Written { revision: 1 });
        assert_eq!(changed_count(cx), 1, "one coherent change, one emission");
        assert_eq!(
            settings.read_with(cx, |s, _cx| s.settings().ui_font_size),
            20
        );
        assert_eq!(
            easyscanlate_settings::get(|s| s.ui_font_size),
            20,
            "the committed change reached the persisted store"
        );

        // Rewriting the same value writes nothing: no outcome
        // change, no revision, no second emission.
        let outcome = probe.update(cx, |_, pcx| {
            write_settings(&settings, pcx, |s| s.ui_font_size = 20)
        });
        assert_eq!(outcome, SettingsWriteOutcome::Unchanged);
        assert_eq!(changed_count(cx), 1, "a no-op write must not notify");
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 1);

        // The next coherent change commits exactly once more.
        let outcome = probe.update(cx, |_, pcx| {
            write_settings(&settings, pcx, |s| s.ui_font_size = 24)
        });
        assert_eq!(outcome, SettingsWriteOutcome::Written { revision: 2 });
        assert_eq!(changed_count(cx), 2);
        assert_eq!(settings.read_with(cx, |s, _cx| s.revision()), 2);

        let _ = easyscanlate_settings::modify(|s| *s = original);
    }
}
