# Settings notifications: entity-owned writes and snapshots

- **Status:** Accepted (issue #119, P3-16)
- **Epic:** #77 (GPUI rewrite)
- **Plan:** `gpui-rewrite-plan.md` section 10.3 as amended by
  ADR-0001 D7; section 13 Phase 3
- **Code:** `crates/app/src/settings_state.rs`,
  `crates/app/src/features/settings_ui/write.rs`

## Decision

Settings state is GPUI-owned: one `SettingsState` entity,
constructed once by the shell (`ShellServices::new`, issue #102)
from the persisted store's boot snapshot and shared by cloned
`Entity<SettingsState>` handles. The entity is the UI source of
truth while the app runs. Foreground writes should go through
one helper (`write_settings`), which notifies exactly once per
coherent change and drives theme sync through the shell's
existing observer subscription. The OCR, Inpaint, Advanced
update-check, and Manage Models call sites still use
`SettingsState::update` behind their own funnels (inventory
below). Background jobs never touch GPUI state:
they receive a `SettingsSnapshot` taken on the foreground.

## Ownership: Entity, not Global

`gpui-guide/docs/coding-guides.md` (State ownership) and
`docs/global.md` reserve `Global` for services genuinely shared
across the whole application (including multiple windows); a
feature's model is not automatically a Global, and handle
passing is preferred where the ownership boundary permits it.
Settings fit the entity shape, per the #102 rationale kept
here: the app has one window and one shell, so ownership is
exactly the shell's lifetime; feature constructors accept the
cloned handle explicitly; and views can `observe`/`subscribe`
the entity per feature. A Global slot holding the same handle
would add no observable behavior (Globals emit nothing by
themselves) and would invite unordered reads of a slot nothing
owns per-window.

## The one foreground write path

Migrated settings UI writes call `write_settings`
(`features/settings_ui/write.rs`) with a mutation closure. It
delegates to `SettingsState::update_if_changed`, whose single
commit tail owns the whole sequence:

1. clone the current value and apply the mutation;
2. if the persisted form is unchanged, stop: no store write,
   no revision bump, no notify, no `Changed` emission;
3. otherwise persist through the settings store, swap the
   in-memory value, bump the revision, then `cx.notify()` and
   emit `SettingsStateEvent::Changed` exactly once.

Outcomes are explicit (`SettingsWriteOutcome`): `Written`
(new revision), `Unchanged`, or `Failed` (store rejected the
write; value and revision untouched, so the entity never
claims a change the store did not accept). Callers surface
`Failed` in their own error UI and otherwise stay silent.

Two sibling primitives stay, with distinct jobs:
`SettingsState::update` (unconditional persist-commit, kept
byte-for-byte in behavior for existing call sites) and
`replace` (swap-only, no persist: foreground completions of
background work whose value is already persisted). New UI
writes use the helper; do not call `update` directly from new
tabs.

No-op detection compares the serialized (persisted) form:
`easyscanlate_settings::Settings` has no `PartialEq`, every
map field is a `BTreeMap` so serialization is deterministic,
and persisted-form equality is exactly the condition under
which writing to disk would be redundant. A serialization
failure reports "changed" -- never skip a real write because
the comparison failed.

## Theme sync

Tabs never call `Theme::update`. The shell observes the
settings entity (`shell/mod.rs`); the one notify per committed
change drives `SettingsObserver`, which diffs the
aurora/font snapshot and applies through `Theme::update`
only on an actual theme-relevant change. The render-time poll
remains a backstop sharing the same last-applied guard, so a
change applies once whichever path sees it first. No-op
writes produce no notify and therefore no redundant theme
refresh.

## Background rule

- Take the snapshot on the foreground before spawning:
  `EngineWiring::snapshot(cx)` on a project editor (the
  submit-time seam the shell installs over the one
  `Entity<SettingsState>`), or `entity.read(cx).snapshot()`
  directly on that entity. The shell bundle exposes no
  snapshot helper of its own: #301 removed the test-only
  `ShellServices::settings_snapshot`.
- Move the owned `SettingsSnapshot` into the job. Workers
  read only that clone: no entity handle, no Global, no
  settings-store access, no GPUI APIs from background threads.
- Mutating a snapshot mutates only the job's copy. Results
  return as owned plain values; a foreground completion
  handler applies them explicitly (`replace` for swap-only
  refreshes of already-persisted values, `write_settings`
  for persisted writes).
- The snapshot carries the entity revision it was taken at,
  so a completion handler can tell whether the job ran
  against current settings or a stale copy.

## Store status

The `easyscanlate-settings` store is persistence plus the
boot snapshot source plus the write-through target of
foreground commits. It is not a UI read path, and new code
must not add store reads to render or decide UI state.

Remaining direct store readers/writers outside this issue's
owned paths are inventoried here as feature-owned seams, to
migrate in their owners' issues: `shell/theme.rs`
(`AuroraSettings::from_store`, boot seed and the observer's
render-poll backstop), the shell onboarding gate read,
Home recents read/write (`features/home`), project-open
recents (`features/project/io.rs`), and styling presets
(`features/project/panels/styling`). None of them read GPUI
state from background threads today, and none are changed by
#119. Persistent-state note: foreground commits in tests
write the real store (existing tab-test pattern) and
restore the original value afterwards.

## Call-site inventory

- General tab (#111): migrated in #119. Its local `apply`
  funnel now delegates to `write_settings` (it was explicitly
  marked "until #119 lands"); setter-level guards unchanged.
- OCR tab (#112), Inpaint tab (#113), and the Advanced tab's
  update-check (#114): still commit through
  `SettingsState::update` behind their own funnels
  (`write_number`, `write_settings` in-tab) with their own
  no-change guards. Adopting the shared helper is mechanical
  and still pending; the contract is identical, so behavior
  does not change either way.
- Manage Models (#117): writes via `SettingsState::update`;
  same adoption note.
- Tabs #114-#116 have landed since #119. New code should
  call `write_settings` directly. `SettingsState::update`
  and `replace` signatures and behavior are unchanged, so
  the remaining call sites can migrate without a contract
  change.

## Verification

CI-only (never run locally). Tests added/extended in #119:

- `settings_state`: `update_if_changed` commits a changed
  value exactly once (revision + persisted store) and writes
  nothing for a no-op; snapshots stamp their revision and
  lag later foreground changes; detached snapshots report
  revision 0.
- `write.rs`: a probe entity subscribed to `Changed` counts
  emissions -- one per coherent write, none for a no-op --
  alongside revision and persisted-store assertions.
- General tab suite: existing per-control write tests now
  run through the helper unchanged in expectations.

## Related

- ADR-0001, decision D7 (settings refactor to Entity/Global;
  background jobs receive snapshots). This document is the
  notification/write contract D7 left to P3-16.
- `gpui-guide/docs/coding-guides.md`, State ownership: update
  coherent fields together and notify once; `docs/global.md`
  for the Global-vs-Entity boundary.
- Plan section 10.3 (background completion handlers refresh
  owners on the foreground; workers never touch GPUI APIs).