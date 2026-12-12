# P7 platform parity checklist and accessibility audit (P7-08, #163)

- **Status:** Conditional sign-off recorded 2026-12-12 (see Sign-off).
  The CI-provable platform gate passes; two accessibility defects are
  filed (#246, #247) and the interactive Windows/DPI/screen-reader
  pass remains open as #248. Phase 8 must not start until those close
  or the owner waives them in writing.
- **Issue:** #163 "P7-08: Platform parity checklist and accessibility
  audit" (epic #77). Blockers #156-#162 and #146 were all closed
  before this audit started.
- **Baseline audited:** `c25cf33` (origin/main at branch creation),
  which includes merged PRs #230 (P7-01 single-instance), #226
  (P7-02 Explorer drop), #228 (P7-03 updates), #233 (P7-04 errors),
  #234 (P7-05 window persistence), #231 (P7-06 CLI/file-assoc),
  #244 (P7-07 packaging smoke), #219 (P4-04 close guard), #240
  (P5-12 viewer keyboard/focus).
- **Scope:** the plan section 13.1 items owned by platform
  (`gpui-rewrite-plan.md` section 13.1): CLI, updates, close guard,
  single instance, file association, errors, window persistence,
  plus the keyboard/focus portion of the keyboard row, light/dark,
  and the Windows/DPI matrix named in #163. Viewer/engine/project
  rows of section 13.1 are owned by their phase gates (e.g. #242 for
  the viewer visual/perf/zoom suite, #245 for run staleness) and are
  not re-audited here.
- **Method:** CI-only verification (no local cargo/build/launch, per
  issue rule). Static audit of the owning modules at the baseline,
  the existing unit/integration/visual tests in `crates/app`, the
  merged Phase 7 PRs above, and the workflow definitions in
  `.github/workflows/{ci,test,release}.yml`, checked against
  `gpui-guide/docs/accessibility.md`, `docs/focus.md`,
  `docs/keybinding.md`, `docs/animation.md`, and ADR-0001.

## What CI cannot prove (stated plainly)

Not claimed anywhere below: a real GUI window launching on Windows,
a screen reader announcing anything, Windows 10 vs Windows 11
behavior, OS display scaling at 100%/150%, focus-ring visibility or
contrast in real pixels, and the in-app update check against a live
release feed. Per `accessibility.md`, a passing headless tree
assertion cannot prove what a screen reader announces or whether a
focus ring is visible. Those rows are marked MANUAL and tracked in
#248 with exact steps. Verdicts below distinguish PASS (CI) from
manual residue on every row.

## Evidence baseline

| Evidence | Result |
| --- | --- |
| `CI - check` on baseline `c25cf33` - https://github.com/Liiesl/EasyScanlate/actions/runs/48964669054 | success |
| `CI - test` on baseline `c25cf33` - https://github.com/Liiesl/EasyScanlate/actions/runs/48964669012 | success |
| GPUI packaging smoke (`gpui-packaging-smoke`, windows-latest) at PR #244 head `50ad327` - https://github.com/Liiesl/EasyScanlate/actions/runs/48962030990 | success |
| This PR | docs-only (this file). Both `ci.yml` and `test.yml` carry `paths-ignore` for `**.md` / `docs-internal/**`, and the packaging-smoke job triggers only on packaging-relevant paths, so this PR itself produces no check runs. That is the workflows' documented docs-only skip, not a missing run; evidence is the baseline runs above. |

Coverage note: the PR jobs compile/test the GPUI package plus
`easyscanlate-page-decode` and `easyscanlate-translation-session`
(`forge check/test -p ...`), and `CI - check` runs the no-`iced`
toolkit guard (`.github/scripts/check_no_iced.ps1`) first. The
legacy Iced root package is compiled by the tag/dispatch-only
legacy release job (`cargo build --release -p easyscanlate
--features file-assoc`), not by PR CI. No workflow was changed by
this issue (owned path is this file only); recorded here so the
legacy-compile claim is not overstated.

## 1. Platform checklist (section 13.1, platform-owned)

| # | Item | Verdict | Evidence | Residue / gap |
| --- | --- | --- | --- | --- |
| 1 | CLI `--help`/`-h`, `--version`/`-V` | PASS (CI) | Fast paths run before Velopack/single-instance/GPUI (`crates/app/src/preflight.rs`); black-box tests `help_exits_zero_and_documents_flags`, `version_exits_zero`, `help_and_version_short_aliases`, `flag_precedence_help_beats_version_and_headless` in `crates/app/tests/smoke.rs`; Windows `--version` smoke on the staged exe in run 48962030990. GUI-subsystem stdout capture attaches the parent console (`attach_parent_console`). | None in CI scope. |
| 2 | CLI `--headless` JSON | PASS (CI) | Byte-stable schemas in `preflight.rs`; `smoke.rs` tests: missing input, valid fixture exact JSON, bare-path and `--input=` forms with `--format` echoed, corrupt-fixture error schema, no-input probe; packaging smoke runs `--headless` on a missing input on Windows and asserts the failure schema and nonzero exit. | None in CI scope. |
| 3 | CLI `--register` / `--unregister` / `--check-assoc` | PASS (CI, stub + unit) + MANUAL | Precedence pinned by `check_assoc_output_precedes_headless`; non-Windows stub failures pinned by `register_unregister_fail_on_stub_platforms`; assoc keys/constants unit-pinned in `preflight.rs` (#231). | Real HKCU writes and Explorer double-click open are Windows-interactive: #248 steps 1 and 7. |
| 4 | File association (`.mmtl` ProgID, per-user HKCU, no elevation) | PASS (CI, code + unit) + MANUAL | `preflight.rs` `assoc` module (verbatim legacy port) writes `HKCU\Software\Classes\.mmtl` -> `EasyScanlate.MMTLFile` and the `shell\open\command` value; Velopack after-install/after-update fast callbacks re-register and before-uninstall unregisters (same file). Packaging smoke silent-installs the GPUI exe through the same Velopack flow (run 48962030990), proving the install path the callbacks hang off. | Double-click in Explorer on Win10/Win11, and association surviving an update: #248 steps 1, 7. |
| 5 | Single instance (second launch forwards `.mmtl`, primary opens in a new tab) | PASS (CI, routing) + MANUAL | Wire compat pinned (port 34763, unit test in `preflight.rs`); consumer bridge `platform/single_instance.rs`: arrival-order routing, empty payload = focus-only, junk never opens, `.mmtl`-named directories excluded (shared with #157 classification), producer thread joins cleanly on drop; shell feeds the same dedup-open funnel as Home and Explorer drop (#230). `--no-single-instance` skips the handshake for headless callers. | Socket-level secondary process, window bring-to-front (Win32), and focus-only bare relaunch need a real desktop: #248 step 8. |
| 6 | Explorer drop of `.mmtl` onto the window (adjacent platform surface, #157) | PASS (CI, classification) + MANUAL | Pure classification in `platform/file_drop.rs` (case-insensitive `.mmtl`, directories excluded, drop order preserved) unit-tested; shell and New Project dialog consume it (#226). | A real Explorer drag session (hover highlight, drop) is interactive-only: #248 step 1 vicinity. |
| 7 | Updates: auto-check, popup, download progress, apply/restart; Settings manual check | PASS (CI, state machine + packaging) + MANUAL | Pure machine + entity in `platform/updater.rs` (auto check gated on `auto_check_updates` with the legacy 2 s startup delay, manual vs auto popup rules, progress clamped 0..=100, generation-stale rejection, failure phases retaining the descriptor for retry, stub builds reporting "Updates are not available in this build."); popup precedence in `shell/update_dialog.rs` (never covers close/autosave/onboarding); Settings > Advanced > Updates card (#228). Packaging smoke proves the Velopack install -> update (v1 -> v2) -> uninstall cycle and registry/shortcut state on Windows (run 48962030990). | Linux CI exercises only the stub configuration: no live GitHub release check/download and no in-app restart-apply against a real feed are proven. Manual pass: #248 step 7. |
| 8 | Close guard (dirty-close confirmation; autosave prompt) | PASS (CI) + MANUAL | `window.on_window_should_close` registered in `AppShell::new` returns false for dirty closes and opens the one Root dialog (`shell/close_guard.rs`): Save All only closes when every save completes clean (failure stays inline), Close Without Saving, Cancel; per-tab, close-others/all and window closes share the one pending state (#219). | Real OS close gestures (taskbar close, Alt+F4, session end) arrive through the same callback but are not exercisable headlessly: #248 step 4 vicinity. |
| 9 | Window size/position persistence | PASS (CI, pure) + MANUAL | `shell/window_state.rs`: sibling `window-state.toml`, capture immediately before an allowed close and before confirmed `remove_window()`, restore clamped fully inside the most-overlapped visible display rect (primary-first fallback, off-screen/disconnected rects recenter), maximized/fullscreen stored as flags beside the restore rect, corrupt/invalid store sanitizes to the platform default, degenerate captures never overwrite a good placement; bootstrap passes restored bounds through `WindowOptions.window_bounds` (#234). | Multi-monitor moves, monitor disconnect, and cross-DPI moves are interactive-only: #248 step 2. |
| 10 | Errors (in-window dialogs) and crash reporter | PASS (CI, service + wiring) + MANUAL | One Root-hosted error service (`platform/errors.rs`, #233): short body capped at 900 chars with a truncation note, full text reaches the clipboard only on Copy, optional Retry dismisses first then runs, one `[error]` stderr line per opening, no `rfd` dialog inside any window. Crash path (`crash.rs`, `preflight.rs` order): panic hook writes the log and spawns the detached `--crash-report` child; the native `rfd` TaskDialog exists only in that pre-window child. Hidden `--crash-test` / `--error-test` self-tests keep legacy precedence. **Audit correction (P7-09, #260):** the P7-08 PASS above described the service only - it had zero production call sites, so "service exists" was overstated as "service wired". Wiring now has real call sites and CI tests: open/load and missing-file, save/save-as (`features/project/io.rs`; Copy/Retry/OK drive `failing_save_opens_dialog_and_copy_retry_ok_behave`, dialog open/dismiss in `failing_open_opens_dialog_and_ok_dismisses`), Save All (`shell/mod.rs`; `failed_save_all_opens_error_dialog`, with the close dialog keeping its inline record behind the error dialog), translation export/import (`io/translation_io.rs`; `failing_export_opens_dialog_and_ok_dismisses`), and pipeline engine/export start failures with the legacy stage titles (`features/project/pipeline.rs`; `engine_unavailable_start_opens_error_dialog`, pure title map test). Background completions and entity updates route through the new active-window entry points, which defer out of a window's own update and no-op on Root-less test windows. | Showing the crash dialog and the `--error-test` dialog on a real Windows desktop, and screen-reader announcement of dialog text: #248 steps 4-5. The wired dialogs themselves also need a real-desktop read-through in #248 (focus return, Copy feedback). |
| 11 | `test-ui` build (fake page + fake OCR, no engine deps) | PASS (CI) | The `test-ui` feature is empty by construction; manifest audit in `crates/app/tests/run_staleness.rs` pins defaults, exact engine-feature forwarding, the empty `test-ui` set, and the workspace pool handle staying default-features-off (#245); fake-tab proofs live in the `shell::test_ui` / project fake tests run by `CI - test`; second-binary existence is black-box pinned in `smoke.rs`. | None in CI scope. |

## 2. Keyboard, focus, and accessibility audit

### Keyboard map (section 13.1 keyboard row, shell/platform part)

| Chord | Where bound | Evidence |
| --- | --- | --- |
| Ctrl+S save, Ctrl+O open | `ProjectEditor` key context (`features/project/commands.rs`); legacy-parity scope documented there (only chords the legacy subscription had) | Policy-gated dispatch tests in `commands.rs`; frame-level viewer/editor tests (#240) |
| Ctrl+T new, Ctrl+W close, Ctrl+Shift+W close-all, Ctrl+Tab / Ctrl+Shift+Tab cycle | `ProjectEditor` and `ShellTabBar` contexts (`shell/commands.rs`) | Tab-policy and dispatch tests in `shell/commands.rs` |
| Ctrl+1 Home, Ctrl+2..9 projects 1..8 | Both contexts above; payload-carrying `SelectTab` so the mapping cannot shift as tabs open/close | `tab_select_for_number` pure tests |
| Arrows / Shift+arrows nudge, Delete | `Viewer` context on the tracked viewer panel (`viewer/focus.rs`, `features/project/commands.rs`) | Nudge/context-target pure tests; visual dispatch tests (#240, #242) |
| Enter/Space activate, Shift+F10 menu | Home rows and viewer region (HomeView-level key handling; row context menu) | Home interaction tests; viewer context-menu tests (#240) |
| Escape / overlay close | Kit Dialog layer and menus | Settings dialog tests (below) |

Manual residue: reachability of every chord from real focus paths,
focus visibility of each stop, and Ctrl+S/O behavior from Home (by
design editor-scoped) are confirmed interactively in #248 step 4.
A binding that parses is not proof the OS delivers the key
(`keybinding.md`); this is only fully provable on Windows.

### Focus visibility and trapping

- Kit controls (`Button`, `Toggle`, inputs, etc.) carry their own
  keyboard-only focus treatment and Tab order via the single kit
  `Root` (`bootstrap.rs` mounts exactly one window/root; pinned by
  `bootstrap_opens_one_window_with_one_root`).
- Custom surfaces draw their own ring: the viewer panel draws a
  foreground-token border only for keyboard-reached focus
  (`is_focus_visible` = focused + `last_input_was_keyboard()`,
  `editor_view.rs`), and Home project rows draw a one-pixel ring
  (accent-foreground on the selected row). Panel roots
  (styling/results/layers) track focus for action dispatch; their
  inner kit controls carry the visible ring.
- Dialogs: kit `Dialog` traps Tab within the open dialog and
  restores focus to the invoking control on close. Proven in CI by
  the Settings tests, including nested Manage Models close keeping
  Settings open and restoring focus to the invoking button
  (`features/settings_ui/view.rs` tests), and by trailing-dialog
  focus restore in translation settings. Menu/toolbar dismissal
  restores viewer focus (`editor_view.rs`, #240).
- Tab stops are explicit `.tab_stop(true)` handles on the shell
  Settings button, Manage Models button, HomeView, viewer panel,
  and results/layers panels (grep `tab_stop` in `crates/app/src`).

Residue: whether each ring is actually visible (contrast against
aurora fills, 1 px at 150% scaling) is a pixel/interactive check:
#248 steps 3-4. Headless tests prove the ring *state*, not its
legibility.

### Screen-reader labels and roles

What is already correct (kit-supplied role+name+state, or explicit):

- Labeled buttons/menus/selects throughout settings, onboarding,
  Home, editor panels, and dialogs (visible label = accessible
  name by default per `accessibility.md`).
- Explicit `accessibility_label` on selects/inputs that have no
  visible label: UI font size, OCR language, inpaint auto-model/
  backend/radius, styling Font/Alignment/Case/Preset, translation
  free-only and target language, Manage Models rows and free-only
  filter, profiles (Profile/Base/Target), inpaint-layer toggle in
  the layers panel, OCR progress, viewer Save menu, entry context
  menus. (26 call sites; grep `accessibility_label` in
  `crates/app/src`.)
- Viewer entry toolbar buttons carry visible labels that are also
  the accessible names (`viewer/toolbar.rs`).
- Document tabs carry `.aria_label(title)` on the kit `Tab`
  (`shell/tab_bar.rs`); the viewer panel builds an
  `"Page viewer: selected entry, ..."` name from the model
  (`editor_view.rs`).

Defects found (filed, with reproduction steps; not fixed here
because #163 owns only this file):

- **#246 - icon-only controls with tooltip-only (or no) accessible
  names.** Tab-close button (`shell/tab_bar.rs`), Series toggle
  (`features/home/sidebar.rs`), and the ToolRail icon toggles and
  Settings button (`features/project/toolbar.rs`) rely on
  `.tooltip(...)` or nothing. The guide is explicit that a tooltip
  cannot replace an accessible name.
- **#247 - custom `div` surfaces with no role.** The viewer panel
  (`div().id().aria_label().track_focus()`, no `.role()`) and Home
  project rows (`div().id().track_focus()`, no role/name) may never
  enter the AccessKit tree: the guide requires both an element id
  and a non-empty role for inclusion. Keyboard operation works on
  both; assistive-technology discovery does not.

Also noted: the app has no painted-frame role/label assertions
today (no `window.find(...).label()` / `.role()` checks under
`crates/app/src` or `crates/app/tests`); #246/#247 require the
fixer to add them. Color-alone signaling was not found as a sole
carrier in the audited surfaces (selection also moves text/state,
dirty tabs also gate the close dialog, progress has a text
percent), but contrast at 150% scaling is #248 step 3.

### Reduced motion

- The app code implements no custom animation clocks of its own:
  no `with_animation`, no `spring`/`Transition`, and no
  `motion_tokens` call sites under `crates/app/src` (grep-verified
  at the baseline). Motion therefore comes from kit components,
  whose policy is theme-token driven.
- `gpui_kit::init(cx)` runs before the first view
  (`bootstrap.rs::init_app`); per `animation.md` this initializes
  Base's system-preference handling (Windows/macOS read at init,
  Linux follows the desktop portal).
- The view-mode pill switch is proven motion-free end-state under
  `set_reduce_motion(true)` (`mode_pill_switches_without_motion_when_reduced`).

Residue: that Windows animation-effects-off actually reaches the
running app, and that loading/empty states stay legible statically,
is an interactive check (#248 step 6). No code defect is filed:
the wiring follows the guide, but the OS-side half is unprovable
in CI.

## 3. Windows 10/11, light/dark, DPI matrix

| Dimension | CI evidence | Not proven in CI |
| --- | --- | --- |
| Windows 11 | Packaging smoke builds, stages, PE-verifies, silent-installs, updates, and uninstalls the GPUI exe on `windows-latest` (run 48962030990); headless/WGPU suites run on Ubuntu only. | The workflow does not identify a Windows 10 vs 11 runner; no GUI launch, Explorer association, drag/drop, or installer UAC path (NSIS wrapper is compiled, not run) is proven on either version. |
| Windows 10 | Same as above (nothing Win10-specific exists in CI). | Entirely manual: #248 step 1 on each OS. |
| Light theme | `light_dark_screenshots_are_deterministic_and_theme_sensitive` (byte-identical repeats, light brighter than dark) in `crates/app/tests/viewer_visual.rs`; theme sync from settings pinned in bootstrap/shell tests; `ThemeMode` derivation in `shell/theme.rs`. | Real-window legibility/contrast of every dialog and panel in light mode: #248 step 3. |
| Dark theme | Same screenshot test, dark capture and determinism; default aurora path exercised by the whole headless suite. | Same manual residue in dark mode: #248 step 3. |
| 100% DPI | Headless suites run at the default 1.0 scale; rem zoom matrix (14/18/24 px) proves layout/shaping-cache behavior across app zoom (`viewer_visual.rs`). | OS 100% scaling on a real display, including window restore: #248 step 2. |
| 150% DPI | App-rem zoom (above) is the closest CI analogue; it is not OS DPI. | OS 150% scaling (and mixed-DPI multi-monitor moves) is untested by any CI job: #248 step 2. This also covers the cross-DPI case for stored window bounds (logical px stored verbatim). |

## 4. Defects and follow-ups filed

| Issue | Summary | Blocks |
| --- | --- | --- |
| #246 | Icon-only controls (tab close, Series toggle, ToolRail toggles/Settings) lack explicit accessible names; tooltips do not substitute. | Phase 8 cutover |
| #247 | Viewer panel and Home project rows set no accessibility role (viewer label may be inert); rows expose no name/state to assistive technology. | Phase 8 cutover |
| #248 | Manual Windows 10/11 + 100%/150% DPI + light/dark + screen-reader + reduced-motion pass (steps in the issue against this checklist). | Phase 8 sign-off |

No other defects were found in the platform-owned rows above.
Items already correct are listed with evidence instead of being
re-filed.

## 5. Acceptance mapping (#163)

- [x] Checklist complete with evidence links - sections 1-4 above,
  with run URLs and owning files/tests per row.
- [x] Accessibility audit has no open blocker - conditional: no
  *unfiled* blockers remain. The two filed defects (#246, #247) are
  real blockers for assistive-technology parity and for Phase 8,
  tracked as atomic follow-ups per the issue's "defects are separate
  issues" rule; the manual screen-reader pass is #248.
- [x] Defects filed with reproduction steps - #246, #247 (and the
  manual-pass tracker #248).
- [x] Sign-off recorded - below.

## 6. Sign-off

- **Platform CI gate: PASS** at baseline `c25cf33` - `CI - check`
  (48964669054) and `CI - test` (48964669012) green on the audited
  tree; Windows packaging smoke green at run 48962030990. Every
  section 13.1 platform row (CLI, updates, close guard, single
  instance, file association, errors, window persistence, test-ui
  audit) has CI evidence as itemized in section 1.
- **Phase 7 §13.1 gate status (row 10 correction, P7-09 / #260):**
  the gate is **not complete**. Row 10's P7-08 PASS overstated
  the product: the error service existed but had no callers. P7-09
  wires those callers and adds the CI tests named in row 10; the
  verdict now means service + wiring, not a finished app surface.
  #246/#247 remain open Phase 8 blockers, and #248's manual
  Windows/DPI/light-dark/screen-reader rows are still outstanding.
  A green platform CI job does not close section 13.1.
- **Accessibility audit: CONDITIONAL PASS** - keyboard/focus wiring
  and reduced-motion delegation follow the guide and are CI-proven
  at the state level; screen-reader naming has the two filed
  defects (#246, #247) and the interactive announcement/DPI/Windows
  matrix is unproven by construction in CI (#248).
- **Phase 8 gate:** P8-01 (#164) and P8-02 (#165) stay blocked
  until #246 and #247 are closed and #248's manual rows are
  observed (or the owner waives them here in writing). The
  section 13.1 Phase 7 gate still has those open rows plus the
  manual residue above; this sign-off records CI evidence, not a
  closed gate. Nothing in this issue starts Phase 8
  deletion/cutover scope.
- Recorded by the P7-08 agent for Liiesl (issue assignee),
  2026-12-12. Owner countersignature for the manual rows lands in
  #248.
