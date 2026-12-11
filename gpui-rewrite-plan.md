# EasyScanlate: Iced/Elm → GPUI Kit rewrite plan

> **Status:** plan only, no code changed. Written from a full read of the
> current tree and of `gpui-guide/` (fetched from
> `longbridge/gpui-kit` commit `5e6fdb4`, 2026-12-11).
> **Normative sources:** `gpui-guide/docs/coding-guides.md` (architecture),
> `gpui-guide/docs/design-guides.md` (product/interaction), plus
> `entity.md`, `render.md`, `render-once.md`, `context.md`, `task.md`,
> `action.md`, `event.md`, `element.md`, `paint.md`, `window.md`,
> `focus.md`, `keybinding.md`, `style.md`, `fonts.md`, `test.md` and the
> `component/` catalog. Where this plan says **verify**, the guide does not
> cover the API — check the pinned `gpui-pre` docs.rs before coding.
>
> **Review amendments (2026-12-11):** incorporated an independent review —
> ColorLibrary/session ownership (§3.1, §4.1), render-computed editor rect
> (§7.4), `ocr_canvas` ownership (§4.2, Appendix A), background
> settings-write refresh (§6.2, §10.3), font refresh recipe (§6.2, §10.2),
> completed dependency graph (§3.1), window-close state machine (§3.3),
> snippet fixes (§3.4, §6.1), Ctrl+1 mapping (§4.3), IME/GPU spikes
> (§13 Phase 0, §14).

> **Phase 0 resolved (2026-12-12):** ADR-0001 supersedes the Phase 0
> spike list and the §14 defaults. Decisions: `gpui-kit` 0.13; custom
> TitleBar; native-only transformed text; full custom color picker with
> eyedropper; external file drop; CJK IME complete; no GPU contention;
> Dock now; settings Entity/Global; screenshot backdrop blur dropped.

> **Verification policy (2026-12-12, normative):** all verification is
> CI-only. Never run `cargo build/check/test/run`, never build the app,
> and never launch it locally. Push the branch and use the repository's
> GitHub Actions workflows (`CI - check`, `CI - test`); attach the run
> URLs to the PR. If a check cannot run in the existing workflow, extend
> that workflow in the same PR — never fall back to local execution.

---

## 0. TL;DR

1. **Do not translate the Elm architecture.** Iced's `Message`/`update`/
   `subscription`/`view` loop has no GPUI equivalent and must not be
   recreated by hand. GPUI is *retained entities + declarative render*:
   an `Entity<T>` survives across frames, `render()` builds a fresh
   element tree for the current frame
   (`gpui-guide/docs/coding-guides.md` §"Understand GPUI's phases and
   contexts", `entity.md`). The rewrite is a re-decomposition into
   entities, not a port of the message hub.
2. **The good news: roughly one third of the app is already framework-free
   and survives almost verbatim** — domain model, `.mmtl` IO, translation
   service, and the whole engine pool (OCR/segment/styling/inpaint/queue).
   That is ~22.5k of the ~69.9k app-owned lines.
3. **The painful news: ~47k lines (`src/` + `ui/`) plus the entire
   32k-line `NeverLiieIcedWidgets` crate are Iced-shaped and must be
   rewritten or deleted.** Most `NeverLiieIcedWidgets` widgets silently
   duplicate what `gpui-component` already ships (dropdown, split button,
   context menu, color picker, number input, title bar, confirmation
   dialog…), so deletion is a feature, not a loss.
4. **Target shape (per Coding Guides §"Organize large applications by
   capability"):** thin app shell + one feature crate per capability
   (`project` editor, `home`, `settings-ui`), each owning its model
   `Entity`, views, commands (Actions) and dialogs behind a small public
   boundary. **Never** global `models/`, `views/`, `modals/` folders.
5. **Three hard problems need spikes before committing (Phase 0):**
   the custom-canvas page viewer, warped/rotated text painting, and the
   custom window frame. Three current features have **no GPUI Kit
   equivalent in the guide** and need an explicit accept/drop decision:
   screenshot-based backdrop blur, the color-picker eyedropper, and
   external file drag-and-drop.

### Size of the problem (counted 2026-12-11, app-owned files only)

Excludes vendored `iced/`, `rapidocr-rs/`, `legacy/`, `patches/`, `target/`.

| Area | Lines | Files | GPUI verdict |
| --- | ---: | ---: | --- |
| `ui/` (Iced widgets/views) | 25,006 | 64 | **Rewrite** as entities + `RenderOnce` |
| `src/` (app hub, boot, handlers) | 22,350 | 45 | **Rewrite** as shell + feature entities; keep CLI/crash glue |
| `engine-pool/` (OCR, segment, styling, inpaint, queue, model-store) | 10,894 | 27 | **Keep** (already UI-agnostic); rewire dispatch to GPUI tasks |
| `translation/` (rig providers, session, cache) | 3,867 | 3 | **Keep service**; session becomes an `Entity` |
| `model/` (Project, entries, profiles, styles) | 3,101 | 9 | **Keep pure**; wrap in a model `Entity`, keep `ModelEvent` as GPUI events |
| `mmtl/` (zip/xml project IO) | 3,093 | 5 | **Keep verbatim** |
| `settings/` (config store) | 1,548 | 3 | **Keep**, with one deliberate exception (§10.3) |
| `NeverLiieIcedWidgets/` (src/ only; 35,192 lines incl. `examples/`) | 32,197 | 40 (54 total) | **Delete**, replace per §9 table |
| Vendored `iced/` 0.14 | — | — | **Delete** once GPUI binary is parity |

Current hub statistics that disappear in the rewrite:

- `ui/src/event.rs`: **160-variant `UiEvent` enum** — the Elm message set.
- `src/app.rs`: 33-variant `Message` + 43-variant `TabMessage` on top of it.
- `ui/src/state.rs`: **107-method `UiState` trait**, implemented *twice*
  (`App` and an `ActiveTab<'_>` adapter struct in `src/app/state.rs:215`)
  purely so stateless `view<S: UiState>(state: &S) -> Element` functions
  can read the world. This trait is the single most Iced/Elm artefact in
  the codebase.
- `src/app.rs:916` `update()` is a giant match routing all three enums;
  `src/app/subscription.rs` polls timers/IPC/autosave at 5–250 ms;
  `Arc<Mutex<mpsc::Receiver>>` fields in `App` exist only to poll
  progress channels from that subscription.

---

## 1. What the GPUI Kit guides actually require

Distilled from `coding-guides.md` / `design-guides.md`. These are the
rules the rewrite is judged against; each maps to a concrete current
violation (§2).

### 1.1 Architecture

- **Dependencies point down.** App shell composes features; features own
  model, services, views, commands, dialogs, workflow. A reusable
  component must never depend on an application screen.
- **Organize by capability, not by file role.** A complex capability gets
  its own crate (or module) containing `model.rs`, `commands.rs`,
  `<feature>_view.rs`, dialogs — together. Explicitly forbidden:
  global `models/`, `views/`, `modals/`, `commands/` directories.
- **Shell stays thin**: compose windows/features, no feature logic.
- **Cross-feature API is small**: a cloneable handle (`Entity<T>` or a
  `#[derive(Clone)] pub struct XHandle { model: Entity<...> }`), domain
  IDs, commands, or events. Model fields and implementation modules stay
  private. Siblings never import each other's private modules; move a
  genuinely shared contract *below* both instead of making cycles.
- **Bootstrap once**: `gpui_kit::init(cx)` before any component view,
  then `gpui_kit::open_window(...)` — which wraps your view in `Root`.
  One `Root` per window, never one per page. `Root` owns overlays,
  notifications, focus traps/restoration, tooltip/menu layers.
- **Split crates only when justified.** A small capability stays a
  module. This plan therefore does Phase 1–2 as feature *modules* inside
  one app crate and extracts crates only for `project` (the editor),
  `home`, `settings-ui` — the three capabilities big enough to justify
  it (§3.2).

### 1.2 State ownership (the core of the rewrite)

- GPUI is retained state + declarative rendering. `Entity<T>` survives;
  the element tree from `render` is rebuilt per frame. Keep that line
  explicit everywhere.
- **`RenderOnce` for value-like components** (props in, element out,
  value consumed): buttons, rows, cards, badges. It gets `&mut App`,
  **not** `Context<Self>` — it cannot `cx.listener`, spawn tasks, keep
  subscriptions, or `cx.notify()` itself. Handlers are created by the
  owning view and passed in.
- **`Entity<T>` + `Render` for retained behaviour**: anything owning
  persistent state, subscriptions, async work, child entities, history.
  Entities are created once in the owner's constructor (`cx.new(...)`),
  **never inside `render`** (recreating `InputState` in render resets
  draft/selection/focus — `entity.md` §"Retain component state").
- **Controlled values**: pass current value in, receive requested change
  via callback, owner writes it and calls `cx.notify()` once. No second
  hidden source of truth inside the component.
- **`SharedString` for all retained UI text** (labels, titles, entry
  text shown in UI). `String` only for mutable editing buffers, converted
  when ready. Deserialise API-retained text as `SharedString` at the
  boundary.
- **Narrowest owner wins**: domain state → model/feature entity;
  transient view state → the view; reusable behaviour → the component
  state (`InputState`, …); app-wide service → `Global` *only* if truly
  app-wide.
- **Subscriptions are owned**: store `Vec<Subscription>` on the view
  (`_subscriptions`); dropping the owner unsubscribes. No `detach()` by
  default. Parent→child strong `Entity`, child→parent must be
  `WeakEntity` (no ownership cycles). Never `read`/`update` an entity
  while it is already being updated/rendered (panics).
- **Notify once, coherently, never from `render`.** No unconditional
  notify, no mutation during render (permanent redraw loop).
- **Stable identity**: `ElementId` from domain IDs
  (`("delete-project", project.id)`), never from translated labels,
  list indices of reorderable data, or random IDs minted in render.

### 1.3 Async

- Start work from events/lifecycle/named methods via `Task` — never as
  an unconditional render side effect.
- `cx.spawn` (foreground, `WeakEntity<Self>` + `&mut AsyncApp`) for
  await-then-update-entity; `cx.spawn_in(window, …)` when the window is
  needed; `cx.background_spawn` for expensive CPU work on owned `Send`
  data (cannot touch entities there — return owned results).
- **Task handle = lifetime.** Dropping cancels. Keep recurring-task
  handles on the owner; `detach()` only for true fire-and-forget.
- Every async completion must tolerate the entity/window being gone
  (`WeakEntity::update` → `Result`) and must reject **stale** results
  via a run/revision ID when the document/selection may have changed.
- Explicit operation states (`idle/loading/loaded/failed`); preserve
  previous usable data during refresh; surface errors in UI, not logs.
- Guide's anti-pattern list (§"Common failure modes") reads like a
  description of the current code: *one entity with the entire app's
  unrelated state; business logic in a long render; index/random
  ElementIds; literal colours; clickable `div`s where a semantic
  component exists; duplicated local state; notify loops; nested
  scrolls without an owner; tests that never exercise keyboard/pointer.*

### 1.4 Rendering, layout, theme

- `render` is declarative: read state, derive presentation, compose.
  Extract `render_<region>` helpers for meaningful regions; extract a
  component only for a reusable contract or retained lifecycle.
- **Compose the standard component before inventing a surface.**
  Menus, selects, dialogs, command palettes are not interchangeable
  boxes — each owns focus/keyboard/dismissal/a11y. Rebuild none of them
  from `div`s.
- **No raw colours/radii/spacing in app UI.** Read `cx.theme()`
  semantic tokens; layout via rem helpers (`p_4()`, `gap_2()`,
  `text_sm()`, `w_64()`), never scattered `px(...)`. Theme base
  `font_size` *is* the app zoom control (`Root` calls
  `window.set_rem_size(theme.font_size)`); changing zoom =
  `Theme::update(cx, |t| t.font_size = px(18.))`. Edit theme only via
  `Theme::update` (keeps `colors`/`tokens`/base projection in sync) —
  never `Theme::global_mut` piecemeal.
- One scroll owner per region; `min_w_0()`/`min_h_0()` on the flexible
  child allowed to shrink; attach `Scrollable` to the element that owns
  the viewport edge, padding inside it.
- `h_flex()` centres cross-axis; `v_flex()` stretches. A row of
  full-height columns needs `items_stretch()` or `h_full()` children,
  or headers clip off the top (this exact bug class is why the rule is
  spelled out in the guide).
- Virtualise anything unbounded (`VirtualList` — needs item sizes up
  front; `uniform_list` for fixed heights). Separate source data +
  stable IDs / filter+sort / selection / scroll / row rendering.
- Measurement (`prepaint` bounds) only when layout can't express it;
  measured data is frame/revision-scoped and must key invalidation on
  `window.rem_size()` changes.
- Commands: one logical command = one GPUI `Action` (+ handler on the
  owning view), dispatched identically from toolbar button, menu item,
  context menu and key binding. **Bind keys before `cx.set_menus`** or
  shortcuts never appear/react. `Button` for in-app commands (even
  quiet ones: `ghost`/`outline`); `Link` only for external URLs/mail.
- Focus: retained `FocusHandle` (`.tab_stop(true)` if it should be a Tab
  stop), `key_context` + `on_action` on the same focused region,
  transfer focus on overlay open, restore on dismiss, visible
  `focus_visible`. Never request focus unconditionally in render.
- Naming (guide vocabulary table): `Button`/`Checkbox` (value-like),
  `<Control>State` (retained, e.g. `InputState`), `<Control>Handle`,
  `<Control>Event`, verbs for Actions (`Confirm`, `SelectNext`),
  `render_<region>`, `on_<intent>` callbacks, `is_`/`has_` boolean
  readers (no new `can_`), `_ix` for zero-based indices, `Id` suffix for
  stable identity. Pick the ecosystem term instead of inventing one.

### 1.5 Layers available (use, don't rebuild)

- `gpui_kit::*` — GPUI itself (`gpui-pre` snapshot), `application()`,
  `init`, `open_window`, `Entity`, `Render`, `canvas`, `div`, …
- `gpui_kit::component` — styled components: Button, Checkbox, Switch,
  Radio, Input/Textarea/Editor + `*State`, Select, Combobox, NumberInput,
  ColorPicker, Slider, Form, Dialog/AlertDialog, Sheet, Popover, Menu
  (PopupMenu/ContextMenu/DropdownMenu), Tabs/TabBar, Sidebar, Toolbar,
  TitleBar, StatusBar, Resizable, Dock, Scrollable, VirtualList, Table/
  DataTable, Tree, List, Progress, Spinner, Skeleton, Stepper, Badge,
  Tag, Tooltip, Notification, Clipboard, Icon, Image, Root, Theme, …
- `gpui_kit::base` — unstyled behaviour: virtual list, dock engine,
  motion (springs/transitions), `History<T>` (navigation trail),
  `UndoHistory<T>` (grouped undo/redo), text selection, popups/focus
  traps. Reach for base when building your own surface (the viewer).

---

## 2. Diagnosis: current architecture vs the guide

### 2.1 The hub: `src/app.rs` (1,375 lines)

`App` (`src/app.rs:295`) is the forbidden god-entity: tabs, engines,
fonts, colour library, translation session, settings-modal state,
backdrop screenshots, recents, new-project state, series, advanced-tab
state, home state, window frame, IPC listener, updater, onboarding,
autosave prompt — all in one struct, mutated only through the central
`Message` match (`update`, `src/app.rs:916`) and per-tab routing
(`handle_tab_message`, `src/app.rs:650`).

Consequences today (each is a guide failure mode):

- Every feature change touches the hub enum + match. `TabMessage`
  carries tuples like `(usize, EntryId, Result<...>)` because async
  results have nowhere typed to land.
- `Tab` (`src/app/tab.rs:94`, ~90 fields) mixes chapter model, GPU
  caches, OCR inbox staging, five pending-inpaint-backend queues,
  selection/editing, three `pane_grid::State`s, translation slice,
  loading/export counters and autosave throttle into one bag. Half the
  fields exist solely to be re-exported through `UiState`.
- Boot (`src/app/boot.rs:56`) hand-assembles a `Task::batch` of font
  reads, maintenance, model fetches, update checks before the first
  frame — all of which becomes ordinary owned `Task`s on entities (§6).

### 2.2 The `UiState` trait (`ui/src/state.rs`, 422 lines, 107 methods)

The `ui` crate never sees `App`: every view is
`fn view<S: UiState + ?Sized>(state: &S) -> Element<'_, UiEvent>`, and
`src/app/state.rs` (1,394 lines) implements the trait **twice** — once
for `App`, once for a throwaway `ActiveTab<'a> { app, tab }` adapter —
mostly forwarding `&self.tab.<field>`. Several trait getters even
*compute* widget values (e.g. `style_fill_value() -> HexColorValue`,
building `neverliie` types inside the adapter).

In GPUI this trait is deleted entirely. Views are `Render` impls on
entities that hold `Entity<ProjectModel>` etc. and read them in render:
no adapter, no forwarding layer, no `&state` plumbing through 40 files.
This alone removes `src/app/state.rs` and most of `ui/src/state.rs`.

### 2.3 Elm message plumbing (`ui/src/event.rs`, 508 lines)

`UiEvent` (160 variants), `SettingEdit`, plus payload enums
(`ToolbarAction`, `ManualMode`, `StyleField`, …) exist because Iced
widgets can only report by message. Two smells follow:

- **Stringly-typed intents**: `NewProjectName(String)` on every keystroke,
  `NewProjectOriginalLang(String)`, `HomeSeriesName(String)` ×3 separate
  series-name inputs (Home, New Project, Project settings) each with
  start/name/confirm/cancel quadruples. In GPUI each of these is a
  retained `Entity<InputState>` created in its owner's constructor,
  subscribed once (`InputEvent::Change`), read on confirm. Variant
  count collapses by ~80%.
- **Duplicate focus/editor state**: `edit_content: Option<text_editor::Content>`
  stored on `Tab` and shared between the overlay editor and the panel
  editor via `EditOrigin` (`src/app/edit.rs:227`). GPUI: two distinct
  editor entities (`Entity<TextareaState>` overlay / panel), each with
  its own `FocusHandle`, committed through their owner's method.

What survives from `event.rs`: the *domain* enums that are really model
vocabulary — `SettingsTab`, `MainAreaMode`, `ManualMode`,
`TranslationPanelMode`, `TargetProfileSelection`, `StyleField`. They
move into their owning feature crate (settings tab enum → settings-ui;
modes → project). `UiEvent::TilesVisible` / `TileScrollEnded` /
`ManualSelectionAdded` (viewer→app reporting) are replaced by the viewer
entity writing its own state and emitting GPUI events (§7.4).

### 2.4 Stateless-view sprawl (`ui/`)

Every screen is a free function returning `Element<'_, UiEvent>` and
re-deriving everything from `&S` per frame, with builder closures
capturing cloned `String`s/`UiEvent` values. Guide violations:
entities/subscriptions recreated per frame; no `RenderOnce`/`Render`
split; rows keyed by `(index, EntryId)` helpers
(`panel/results.rs:41 panel_row_id`) instead of stable domain IDs at the
component boundary. §8 gives the per-file conversion.

### 2.5 Custom widgets (`NeverLiieIcedWidgets`, 32,197 lines in `src/`; 35,192 incl. `examples/`)

Eleven hand-rolled overlapping widget systems (overlay manager,
context-menu manager, confirmation-dialog manager, advanced dropdown,
split button, colour picker + overlay, hex input, number input, ghost
text input, slider tooltip, title bar/frame). Each re-implements focus,
keyboard nav, dismissal, positioning and a11y that `gpui-component` /
`gpui-base` already provide. Disposition per widget: §9. Expected
outcome: **the crate is deleted**; at most ~1–2k lines of genuinely
product-specific behaviour (gradient stops, dropper protocol) are
rebuilt as one project-owned `RenderOnce` (§8.5).

### 2.6 Panes and layout (`ui/src/layout.rs`, `src/app/tab.rs` pane states)

Three nested `pane_grid::State`s with hardcoded ratios
(`EDITOR_LEFT_DEFAULT_RATIO 0.30`, `RESULTS_TOP_RATIO 0.70`,
`MAIN_AREA_DEFAULT_RATIO 0.55`) and min sizes. The panes never float,
tab between groups, or persist — they are fixed splits with drag
dividers. GPUI recommendation: **`gpui-component::resizable`**
(`h_resizable`/`v_resizable`/`resizable_panel`, nested groups, size
ranges, persisted sizes in the editor entity) for parity at far less
code. **Dock** (`component/dock.md`: draggable tab groups, edge docks,
serialised `DockAreaState`, registered panel factories) is the upgrade
path only if free-floating panels become a product goal — do not pay
its `Panel`/`BasePanel` + persistence-schema cost for fixed splits.

**ADR-0001 D4 overrides this recommendation:** v1 uses Dock
(`gpui-component::dock`) from the start. Do not build the Resizable
layout.

### 2.7 Polling everywhere (`src/app/subscription.rs`)

16 ms tick subscriptions drive OCR/translate/loading animation phases;
250 ms IPC poll; 5 s autosave poll; 100 ms onboarding/update progress
polls over `Arc<Mutex<mpsc::Receiver>>`. All replaced by owned tasks
and GPUI animation (§6.3): no subscription function survives.

### 2.8 Theme/zoom (`src/app.rs:394 theme()`, `ui/src/scale.rs`, `ui/src/accent.rs`)

A hand-built transparent-aurora `iced::Theme`, a global `scale()`/`s()`
multiplier re-applied to dozens of `px` literals in every view, and
custom button/toggler style fns repeated per dialog. GPUI: one
`Theme::update` sync (aurora dark/light + `font_size` from settings),
all layout in rem helpers, component variants (`primary`/`danger`/
`ghost`/`outline`) instead of style closures. `scale.rs` (58 lines) and
`toggler_style.rs` are deleted; `accent.rs` colour math becomes theme
token derivation inside the shell's settings observer. The aurora
background itself (§10.1) becomes a canvas element painted from
settings — its palette generation (`ui/background.rs:206
generate_aurora_palette`, RGBA rasterisation) is mostly pure math and
ports as-is.

### 2.9 What is already good (keep the ideas)

- `model::Project` with `*_with_event` methods returning granular
  `ModelEvent` (`model/src/event.rs`) — this is *already* the GPUI
  pattern (mutate in `update`, return the event, `cx.emit` it). Minimal
  change: wrap `Project` in `Entity<ProjectModel>` in the project
  feature; views `observe` it.
- `engine-pool` (`job.rs` `JobKind`/`OwnerId`, weighted/priority
  `EngineQueue`, `EngineOutcome` envelope in `message.rs`) was designed
  UI-agnostically. It keeps its queue semantics verbatim; only the
  dispatch/completion transport changes (§6).
- OCR ordered-commit inbox (`ocr_staged: BTreeMap`, `ocr_next_commit`,
  `src/app/ocr.rs:510 dedup_and_commit_current`) — pure ordering logic,
  ports into the OCR run entity unchanged. `src/app/ocr_canvas.rs`
  (1,003 lines of framework-free canvas planning/stitching/dedup) likewise
  ports into `OcrRun` unchanged (§4.2).
- Viewer geometry (`hit_test.rs`, `motion.rs` drag/resize/skew/distort,
  `geometry.rs` quad fitting/SVD, `overlay/` text fit/warp) — pure
  math, framework-free. Only the paint/input shell around it changes.
- Export rasteriser (`src/app/export.rs` `ExportFrame: geometry::Backend`
  over tiny-skia) — already renderer-independent; keep verbatim, feed
  it from an entity read on a background task.
- Feature flags per subsystem (`ocr`, `inpaint`, `styling`, `translation`,
  `segment`, `directml`, `test-ui`, … in root `Cargo.toml`) — keep the
  *idea*, remap in Phase 8 (§12).

---

## 3. Target architecture

### 3.1 Crate/module tree (end state)

```text
crates/
├── app/                    # binary shell — composes, owns no feature logic
│   └── src/
│       ├── main.rs         # CLI/headless/crash/single-instance glue (kept, §11)
│       └── shell.rs        # AppShellView: TitleBar+TabBar, onboarding gate,
│                           #   settings dialog host, update task, autosave loop
├── project/                # FEATURE: the editor (today: src/app/tab.rs +
│   │                       #   src/app/{ocr,inpaint,styling,segment,edit,manual,
│   │                       #   translation,export,queue,pipeline}.rs +
│   │                       #   ui/src/main_area/** + ui/src/panel/** + ui/src/toolbar.rs)
│   └── src/
│       ├── lib.rs          # public boundary: ProjectHandle, open_project(...)
│       ├── model.rs        # Entity<ProjectModel> wrapping model::Project
│       ├── editor_view.rs  # Entity<ProjectEditor> Render: resizable layout
│       ├── viewer/         # custom Element + ViewerState + geometry/ (ported)
│       ├── panels/         # results.rs, layers.rs, styling_panel.rs (Render)
│       ├── edit_session.rs # inline editors (overlay + panel) entities
│       ├── commands.rs     # Actions: StartOcr, Translate, Save, ...
│       └── runs.rs         # OCR/inpaint/style/segment run entities + tasks
├── home/                   # FEATURE: HomeView + NewProjectDialog
│   └── src/lib.rs          #   (ui/src/home.rs, ui/src/new_project.rs,
│                           #    src/app/home.rs, src/app/new_project.rs)
├── settings-ui/            # FEATURE: SettingsView + tabs
│   └── src/lib.rs          #   (ui/src/settings.rs 3,767 ln) — depends on
│                           #    easyscanlate-settings (config store) only
├── translation-session/    # Entity<TranslationSession> + Connect dialog (gpui-kit)
│   └── src/lib.rs          #   wraps pure translation::Session; below project/
│                           #   settings-ui/home so all three can depend on it
├── page-decode/            # pure page decode + tier/Scheduler policy (no gpui, no iced)
│   └── src/lib.rs          #   shared by project's PageCache and home thumbnails
├── model/                  # easyscanlate-model — pure domain (keep, §3.4)
├── settings/               # easyscanlate-settings — config store (keep, §10.3)
├── translation/            # provider catalog + rig service (keep pure)
├── mmtl/                   # .mmtl zip/xml IO (keep verbatim)
└── engine-pool/            # queue + engines (keep; dispatch rewired, §6)

# deleted: ui/, NeverLiieIcedWidgets/, vendored iced/, src/app.rs hub
```

Dependency direction (acyclic, per guide):

```text
app ──▶ project ──▶ model, mmtl, settings, translation-session,
                    page-decode, engine-pool, gpui-kit
app ──▶ home ─────▶ model, mmtl, settings, page-decode, gpui-kit
app ──▶ settings-ui ▶ settings, translation-session, gpui-kit
project, settings-ui, home ──▶ translation-session (session Entity + Connect dialog)
project, home ──▶ page-decode (pure decode fns/policy; the PageCache *entity*
                  itself stays in project — home never depends on project)
translation-session ──▶ translation (pure service), settings, gpui-kit
features ──▶ gpui-kit       (no dependency on app or sibling privates)
engine-pool, translation, mmtl, model, settings, page-decode ──▶ (no gpui dep at all)
```

### 3.2 Module-first rollout (don't crate-split on day one)

Guide: *"A small capability can remain a module until a crate boundary
has a concrete benefit."* Phases 1–5 therefore land as modules inside
the app crate (`src/features/project/…`, `src/features/home/…`,
`src/features/settings_ui/…`) with exactly the file layout above;
crates are extracted when the module compiles against only its public
boundary (suggested at Phase 6). The end-state tree is the same either
way — this only avoids Cargo churn during the port. Two exceptions are
crates from day one: `translation-session` and `page-decode` (§3.1),
because project/home/settings-ui must all depend *downward* on them and
a module inside the app crate cannot be depended on by siblings.

### 3.3 Bootstrap (shell `main.rs` tail, after kept CLI glue §11)

```rust
fn main() -> anyhow::Result<()> {
    // kept verbatim, pre-GPUI: crash-child check, panic hook, --help/-V,
    // --register/--unregister/--check-assoc, --headless, velopack lifecycle,
    // single-instance acquire/forward (src/main.rs today)

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);                       // once, before any view
        easyscanlate_settings::init();            // disk store (kept crate)
        sync_theme_from_settings(cx);             // Theme::update: aurora + font_size (§10)

        cx.bind_keys([ /* §5.2 actions, BEFORE set_menus */ ]);
        // menus optional Phase 2: cx.set_menus(...)

        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| AppShell::new(window, cx))   // Root auto-wraps; do NOT add another
        }).detach_and_log_err(cx);
    });
    Ok(())
}
```

- One window, one `Root`. All dialogs/sheets/notifications go through
  that window's `Root` (`window.open_dialog`, `push_notification`) —
  the current stack of hand-layered overlay containers in
  `ui/src/shell/mod.rs` + `src/app/view.rs` + `backdrop.rs` disappears.
- Window close guard (dirty-tab confirmation) registers in the
  `open_window` builder via `window.on_window_should_close(...)`
  (guide: `window.md`/`multi-window.md`) instead of the current
  `pending_close` + poll pattern. State machine (shell-owned
  `close_pending: Option<CloseRequest>`, guard callback reaches the shell
  via `WeakEntity`):
  1. Platform close request → guard returns `false` (cancels the close,
     `window.md:283-285`) if any project tab is dirty, and opens one
     `AlertDialog` naming the dirty tabs: **Save All** / **Close Without
     Saving** / **Cancel**.
  2. Cancel → clear `close_pending`, do nothing (the `false` already
     cancelled the platform close).
  3. Close Without Saving → `window.remove_window()` (explicit removal
     bypasses the guard).
  4. Save All → run saves for every dirty tab; when all complete clean,
     call `window.remove_window()`; on any save failure keep the window
     open and surface the error in the dialog.
  Per-tab close (TabBar X / Ctrl+W) reuses the same dialog scoped to one
  tab instead of today's `pending_close` flow in `src/app/tabs.rs`.

### 3.4 Public boundaries (the only cross-feature surface)

```rust
// project/src/lib.rs — what the shell is allowed to know
#[derive(Clone)]
pub struct ProjectHandle {
    model: Entity<ProjectModel>,      // data-only entity (no Render)
    editor: Entity<ProjectEditor>,    // the Render view
}
impl ProjectHandle {
    pub fn title(&self, cx: &App) -> SharedString { /* read model */ }
    pub fn is_dirty(&self, cx: &App) -> bool { /* ... */ }
    pub fn save(&self, cx: &mut App) { self.editor.update(cx, |e, cx| e.save(cx)); }
}

// settings-ui/src/lib.rs
pub fn open_settings(window: &mut Window, cx: &mut Context<AppShell>) { /* window.open_dialog */ }
```

`model::Project` itself stays a plain serde struct (no GPUI dep) inside
`Entity<ProjectModel>`; its `*_with_event` methods are called inside
`model.update(cx, |m, cx| { let ev = m.project.add_image_with_event(...);
cx.emit(ev); })` (with `impl EventEmitter<ModelEvent> for ProjectModel {}`
declared on the wrapper — required for `cx.emit`, `event.md`) and editors subscribe:

```rust
// in ProjectEditor::new
let sub = cx.observe(&model, |this, _, cx| cx.notify());   // coarse redraw
let evt = cx.subscribe(&model, |this, _model, ev: &ModelEvent, cx| this.on_model_event(ev, cx));
```

Views needing finer updates observe the model; the existing
`ModelEvent` granularity (entry added/text/style/moved…) maps 1:1 onto
GPUI events. No `Message::Model` hub, no dirty-flag re-derivation in a
central match.

---

## 4. Disassembling the god structs

### 4.1 `App` (`src/app.rs:295`) → shell entity + feature state, nothing else

| Current field group | GPUI owner |
| --- | --- |
| `tabs`, `active`, `next_tab_id`, `pending_close` | `AppShell` entity: `Vec<ProjectHandle>`, `active_ix`, close-confirm via `AlertDialog` |
| `engines: EnginePool` | plain service struct owned by shell, clone-shared into run tasks; engines are `Arc<Mutex<..>>` services, not view state |
| fonts (`font`, `system_fonts`, `installed_fonts`, `loaded_fonts`) | deleted as fields: `cx.text_system().all_font_names()` + `add_fonts` (§10.2) |
| `presets`, colour swatches/recents, `dropper_buffer` | presets stay in settings store (already persisted there); swatches/recents/active-set in **one shell-owned** `Entity<ColorLibrary>` — type defined in the project feature, instantiated **once by the shell**, handle cloned into every `ProjectEditor`/StylingPanel (never per-editor/per-project); loaded from `color_library.json` at boot, saved on every change, shared across tabs as today (`src/app.rs:306-311`); dropper **dropped** (§9/§14) |
| `tx: TranslationSession`, `connect_modal` | `Entity<TranslationSession>` (data-only) defined in the `translation-session` crate (§3.1, below all sibling features), instantiated once by the shell, handle cloned into each `ProjectEditor`, `SettingsView` and onboarding; connect dialog owned by that crate (§8.6) |
| settings modal (`settings_open/tab/search`, `manage_models_*`) | `SettingsView` entity owns its tab/search `InputState`; shell only hosts the dialog |
| backdrop (`backdrop_blur/frame/pending`, `loading_blur`, `export_blur`, `update_blur`, `pending_load/export`) | **deleted** (§11.3): GPUI Dialog overlay replaces screenshot blur |
| `recent_projects`, `series_items`, `home_*` | `HomeView` entity (snapshots from settings store; refresh on activation) |
| `new_project`, `pending_create_series` | `NewProjectDialog` entity (its own `InputState`s, §8.4) |
| `project_series_creating/name`, `adv_export/import_*` | settings-ui `Project`/`Advanced` tab-local state |
| `frame: NativeFrame`, title-bar plumbing | `gpui-component::TitleBar` + `WindowOptions` (§9) |
| `ipc_listener` | shell-owned task reading the listener channel (§6.3) |
| updater fields (`update_info/downloading/progress`, `update_rx`…) | fields on shell + owned download `Task` (§6.2) |
| `onboarding`, `onboarding_rx`, `onboarding_active_id` | `Entity<OnboardingView>` gating the shell render (blocking page, as today) |
| `autosave_prompt` | shell shows dialog when a `ProjectEditor` emits `AutosaveFound` |

### 4.2 `Tab` (`src/app/tab.rs:94`) → one editor entity + run entities

- **`Entity<ProjectModel>`** — `project: Project`, `dirty` bool (maintained
  from events today — keep), `mmtl_path`, `mmtl_temp_dir`,
  `status: SharedString`. *Not* images (next bullet).
- **`Entity<ProjectEditor>`** (the `Render` view) — selection
  (`selected: Option<(ImageId, EntryId)>` — migrate `(usize, EntryId)`
  index pairs to stable `ImageId`; guide §stable identity),
  edit-session entities (§8.3), resizable pane sizes, `manual_selections`, view modes
  (`View`/`Compare`, `ManualMode`), `show_overlay_text/show_inpaint`
  toggles. **Anti-god-entity guardrail:** the editor keeps only
  cross-cutting coordination state (selection, modes, toggles, manual
  selections). Panel-local state is pushed down: `style_working` lives on
  `Entity<StylingPanel>` (§8.1; editor reads it via handle only to commit
  on selection change), panel `ScrollHandle`s live on their panels, the
  page-decode `Scheduler` lives in `PageCache` (below), and the translation
  panel slice (`translate_lang`, panel mode, base/target selection) lives
  on `Entity<ResultsPanel>` — the editor reads it via handle when
  dispatching Translate/Retranslate actions.
- **`LoadedImage`s** (`decode: PageDecode`, `inpaint: Vec<InpaintLayer>`)
  leave the tab: they are a *view cache*. New owner:
  `Entity<PageCache>` in the project feature (consuming the pure decode
  fns + tier/Scheduler policy from the shared `page-decode` crate, §3.1 —
  home thumbnails use those pure fns directly and never depend on this
  entity) holding
  `Vec<PageEntry { image_id, thumb/full: Option<Arc<RenderImage>>, inpaint_layers }>`
  keyed by `ImageId` (today `Vec<LoadedImage>` is positionally coupled
  to `Project.images` — an index bug waiting to happen). Decode runs on
  `background_spawn`; the existing tier/scheduler policy
  (`ui/src/main_area/decode.rs:178 Scheduler`, settle windows, preload)
  ports as pure logic in this entity.
- **Run entities** (one per engine kind, created per run, owned by the
  editor): `OcrRun`, `InpaintRun`, `SegmentRun`, `StyleRun`,
  `ExportRun`, `TranslateRun`. Each owns its counters/staging
  (`ocr_staged`, `pending_auto_*_jobs`, `pipeline_style_results`, …),
  its `Task` handle(s), and a run-ID for staleness rejection. `OcrRun`
  specifically owns `ocr_plans`/`ocr_dims` (`Vec<RunPlan>` from
  `src/app/ocr_canvas.rs` — 1,003 lines of framework-free canvas
  planning/stitching/dedup; **kept**, ports verbatim, Appendix A). Today's
  `Tab` counter fields and the matching `TabMessage` variants are just
  these structs flattened into the tab.
- **Pipeline orchestration** = a method on the editor
  (`start_pipeline(cx)`) chaining run entities through the existing
  `EngineQueue` dispatch, mirroring today's `pipeline.rs` + `queue.rs`
  logic. `pipeline_progress_for_tab` (`src/app/state.rs:24`) becomes a
  pure fn over run-entity snapshots feeding the progress bar.

`TabId`/`OwnerId` collapse: editor identity is its `EntityId` (and
`ProjectId`/path for display+dedup). Engine-pool's `OwnerId(pub u64)`
keeps its shape — map editor → `OwnerId` once at dispatch, as today.
Open-dedup (`src/app/mmtl.rs:294 dedup_activate`) stays a shell method.

### 4.3 Tabs: `tabs[0]` is Home hack → shell composition

Today `tabs[0]` is a permanent fake Home `Tab`, switched via
`AppView::{Onboarding, Home, Editor}`. GPUI shape:

- Shell render: onboarding incomplete → `OnboardingView`; no project
  selected → `HomeView`; else active `ProjectEditor`.
- Document tabs (in the TitleBar row area) = `TabBar::folder()` with
  per-tab close `Button` suffix (dirty dot), `.menu(true)` overflow,
  `.context_menu(...)` with Close / Close Others / Close All (today's
  `src/app/tabs.rs` handlers become shell methods dispatched by the
  same Actions as the buttons).
- Home is **not** a tab entity; a Home button sets `active = None`.
  Preserve the UX contract with an **explicit mapping**: `Ctrl+1` = Home,
  `Ctrl+2..9` = project tabs 1..8. This matches today (`ids[n-1]` with
  `tabs[0]` = Home in `keys_subscription`). The `SelectTab` action carries
  a `TabSelect { Home, Project(ix) }` payload rather than a bare index so
  the offset cannot silently shift when Home leaves the tab list.

---

## 5. Killing the message enums

### 5.1 The three replacements

| Iced concept | GPUI replacement |
| --- | --- |
| Sync UI intent (`UiEvent::StartOcr`, `ProfileSelect(id)`…) | `cx.listener` on the owning view, or `editor.update(cx, \|e, cx\| e.select_profile(id, cx))`. No enum, no routing match |
| Dispatchable command (shortcut / menu / toolbar must agree) | GPUI `Action` in the owning feature's `commands.rs`, handler via `.on_action(cx.listener(...))` on a focus-tracked region with a `key_context` |
| Child → parent notification (`ModelEvent`, input changes, viewer drags) | `EventEmitter<T>` + `cx.emit(...)` / `cx.subscribe(...)`, subscription retained by the parent |
| Async completion (`TabMessage::*StreamRun`, `*Finished`) | The run entity's own `Task` updating its model entity directly (§6). Nothing routes through a hub |
| App-global async (fonts, models fetched, update check) | Owned `Task` on the shell/session entity that started it |

### 5.2 Action set (seeded from `src/app/subscription.rs` + toolbar/panel buttons)

Owned by `project` feature (`key_context("ProjectEditor")`); buttons,
context menus and bindings dispatch identically:

`SaveProject` (ctrl+s), `OpenProject` (ctrl+o), `NewTab` (ctrl+t),
`CloseTab` (ctrl+w), `CloseAllTabs` (ctrl+shift+w), `NextTab`/
`PrevTab` (ctrl+tab / ctrl+shift+tab), `SelectTab` (ctrl+1 = Home,
ctrl+2..9 = projects 1..8 — §4.3 mapping, payload `TabSelect`),
`StartOcr`, `StopOcr`, `Translate`, `RetranslateEntry`,
`ToggleOverlayText`, `ToggleInpaintLayer`, `SetViewMode`,
`EnterManualInpaint`/`EnterManualOcr`/`ManualStart`/`ManualCancel`,
`ReorderEntries`, `DeleteEntry`, `RevertTransform`, `ExportProject`, …

Each handler is a small method on `ProjectEditor`/`ProjectModel` — the
bodies of today's `handle_*` fns in `src/app/*.rs`, minus the
`&mut App` + `Task<Message>` plumbing. Shell actions (`OpenSettings`,
`CheckForUpdates`, …) live on `AppShell`. Guide vocabulary applies:
verb-named Actions, `is_`/`has_` readers, no `handle_action`/
`update_ui`/`process` grab-bags.

### 5.3 What happens to `src/app/state.rs` (1,394 lines)

Deleted. Its `pipeline_progress_for_tab` pure weighting becomes a `fn`
in `project/runs.rs` reading run-entity snapshots; the 107-method
`UiState` impls have no counterpart because views read their entities
directly in render. `ActiveTab` adapter: gone.

---

## 6. Async: tasks, engines, timers

### 6.1 Engine dispatch shape (replaces `src/app/queue.rs` + `TabMessage` streams)

Today: app builds `iced::Task`s that spawn threads/`iced::futures`
channels, engines recv-loop and post `OcrStreamRun` messages back
through the hub, counters on `Tab` track completion, queue dispatch
happens in message handlers.

GPUI shape (guide §"Async work and side effects"):

```rust
impl ProjectEditor {
    fn start_ocr(&mut self, cx: &mut Context<Self>) {
        let run_id = self.runs.begin_ocr();          // staleness token
        // engine build (blocking ORT load) on background executor.
        // background_spawn takes a *future* (task.md), not a closure:
        let pool = self.engines.clone();
        let config = /* ocr config snapshot */;
        let build = cx.background_spawn(async move { pool.build_parallel(config) });
        let task = cx.spawn(async move |this, cx| {
            let engine = match build.await { Ok(e) => e, Err(_) => return };
            // foreground recv loop over a channel fed by a background
            // thread running ParallelEngine::submit/recv:
            while let Some(item) = rx.recv().await {
                let _ = this.update(cx, |this, cx| this.runs.on_ocr_item(run_id, item, cx));
            }
        });
        self.runs.track(run_id, task);   // handle stored — drop = cancel
    }
}
```

Rules applied:

- **Blocking engine code** (`ParallelEngine::recv`, ORT `Mutex` sessions,
  inpaint/segment exec in `engine-pool/src/exec.rs`) runs on
  `background_spawn` or a dedicated std thread behind a channel. The
  engine crates already wrap sessions in `Arc<Mutex<..>>` and are
  `Send` — no engine-code changes needed.
- **Std-thread engines** (OCR recv loop, model downloads via
  `fast-down-api`, Velopack download with `mpsc::Sender<i16>`) get one
  small bridge util in the app crate: thread → `std::mpsc` → async
  channel → `cx.spawn` consumer. This replaces *both* the
  `iced::futures::channel::mpsc` streams (`src/app/ocr.rs:88`,
  `inpaint.rs:2675`, `segment.rs:223`, `export.rs:811`) and the
  `Arc<Mutex<Receiver>>` + poll-subscription pattern
  (`src/app/update.rs`, `src/app/onboarding.rs:272`).
- **Staleness**: every run carries `run_id: u64` minted at start;
  completions check it and drop stale results (guide §task: "press
  Replay twice and confirm old chunks do not return"). This replaces
  index-tagged `TabMessage`s and the `export_cancel: Arc<AtomicBool>`
  flag (dropping the `Task`/closing the channel supersedes it; keep an
  `AtomicBool` only where a *running blocking loop* must observe
  cancellation).
- **EngineQueue** (`engine-pool/src/queue.rs`, weights/priorities/FIFO)
  is pure and stays. `src/app/queue.rs:74 dispatch_pending` becomes a
  method on the shell's engine service: pop dispatchable job →
  `background_spawn` exec → `EngineOutcome` → wake the owning run entity
  via its `WeakEntity`. `OwnerId` mapping unchanged.
- **Translation**: `easyscanlate-translation` keeps its async rig calls;
  `TranslateRun` does `cx.spawn` awaiting the batch, then one coherent
  `model.update(...)` store + single `notify` (today: `TranslateFinished`
  hub message). Retranslate = same with `(ImageId, EntryId)` target
  re-checked against the staleness ID.
- **Streaming granularity is preserved**: OCR/inpaint/segment/export
  still commit per finished unit (one failure never drops the rest —
  today's envelope semantics in `engine-pool/src/message.rs`).

### 6.2 Boot work (`src/app/boot.rs` Task batch)

Each becomes a named task on its owner entity, started in constructors:

- Korean/CJK/style font file reads → `background_spawn(fs::read)` →
  foreground `cx.text_system().add_fonts(...)` **plus
  `cx.refresh_windows()`** and a notify on the styling-panel entity
  (§10.2 — the guide's fetched-font recipe, `fonts.md`; without the
  refresh an already-visible window keeps old shaping until an unrelated
  redraw). Bundled faces are registered synchronously at startup instead
  (§10.2). No `KoreanFontFileRead`/`StyleFontLoaded` messages; the styling
  panel reads `all_font_names()` per render.
- Recents/series prune + backfill + autosave GC → one
  `background_spawn` in `HomeView::new`. The prune/backfill writes happen
  on the background thread inside the settings crate; the **foreground
  completion** then refreshes `HomeView`'s snapshots and notifies — even
  though Home is the initial view at boot (no "wait until activated"
  shortcut; general background-write rule in §10.3).
- Translation listing cache load + provider fetch → tasks on
  `Entity<TranslationSession>` (as today logically, minus messages).
- The `test-ui` fake-boot path (`boot.rs:357 fake_ocr_entries`) becomes
  a constructor flag on the shell/editor (white page + fake entries
  through the same model-event path) — keep it, it is the UI-dev
  workhorse (§12).

### 6.3 Timers replaced

| Today (poll subscription) | GPUI |
| --- | --- |
| 16 ms `OcrTick/TranslateTick/LoadingTick` animation phases | GPUI `Animation`/`with_animation` or Base `spring`/`transition` sampled in render under a stable channel ID; reduced-motion respected. Delete `*_anim_phase`/`loading_phase` fields + tick messages |
| 5 s autosave poll (`subscription.rs:168`) | One `cx.spawn` loop on shell: timer sleep → check dirty tabs + interval (keep `src/app/autosave.rs:401 handle_tick` throttle logic as a pure fn) → spawn per-tab saves. Handle stored on shell; dropping shell cancels |
| 250 ms `IpcPoll` | Listener thread → channel → one foreground consumer task (§6.1 bridge) |
| 100 ms update/onboarding progress polls | Bridge channel consumed by the download task itself; progress fields updated + `notify` per chunk |
| `SettleElapsed` decode debounce | `cx.spawn` + timer in `PageCache` (generation counter replaces `Scheduler::accept_elapsed` plumbing; pure policy kept) |
| Keyboard shortcuts via `iced::event::listen` (`subscription.rs:15`) | `cx.bind_keys` + Actions (§5.2), with `key_context` focus regions |

---

## 7. The page viewer (hardest piece — spike first)

### 7.1 What exists

`ui/src/main_area/viewer/mod.rs` (2,422 lines) is a full custom Iced
`Widget` (`TileView`) with 17 callback type parameters (`viewer/mod.rs:60-79`), its own
`tree::State` (`TileViewState`, 104 lines: scroll offset, interaction
machine, last-click, guides, published anchors…), manual `layout`/
`draw`/`update`/`mouse_interaction`, virtualised stacked pages,
inpaint layers, overlay entries (text boxes with rotation/skew/
distort/gradient handles, toolbars, marquee selections, save menu,
scrollbar), Compare mode, manual multi-select mode. Supporting pure
modules: `viewer/hit_test.rs` (463), `viewer/motion.rs` (1,114),
`main_area/geometry.rs` (285 — note: not under `viewer/`), `viewer/scroll.rs`
(182), `viewer/align.rs`, `viewer/constants.rs`, `viewer/layout.rs`,
`viewer/tile.rs`, `viewer/interaction.rs` (346), `viewer/draw.rs` (623),
plus `main_area/overlay/*` (~2.3k: text shaping, fit,
circle layout, gradient, warp, shadows) and `main_area/decode.rs` (459).

### 7.2 GPUI replacement: custom `Element` + retained `ViewerState` entity

Per `element.md`/`paint.md`, implement **`Element`** (not `canvas`
closures — the viewer has hitboxes, drag state and virtualisation):

```rust
pub struct ViewerElement {
    pages: Rc<Vec<PageView>>,            // snapshots rebuilt per render from PageCache
    state: Entity<ViewerState>,          // scroll, interaction machine, guides
}
impl Element for ViewerElement {
    type RequestLayoutState = ViewerLayout;
    type PrepaintState = ViewerPrepaint; // resolved bounds, tile rects, hitboxes
    fn request_layout(...) -> (LayoutId, ViewerLayout) { /* size_full, no children */ }
    fn prepaint(...) -> ViewerPrepaint {
        // content width, tile rects, visible range from scroll offset;
        // insert_hitbox per interactive region (entries, handles, toolbars);
        // shape overlay text lines keyed by (EntryId, style rev, rem_size)
    }
    fn paint(...) {
        // window.paint_image per visible page (thumb/full tier),
        // paint_path quads/handles/guides, shaped text under quad transform,
        // inpaint patch images clipped to quad; register this-frame
        // pointer handlers (guide: paint-phase listeners)
    }
}
```

- **Retained interaction state** (`TileViewState` fields) moves to
  `Entity<ViewerState>` owned by `ProjectEditor` — the guide rule
  "retained drawing data belongs in an Entity or keyed state, not in a
  one-frame canvas value" (`paint.md`). The element is a fresh value
  per render carrying cloned handles.
- **Pointer input**: GPUI `on_mouse_down/move/up/drag` on the element's
  container handles clicks; per-region hit testing uses prepaint
  hitboxes + window mouse dispatch (paint.md Brush pattern), converting
  to the existing pure `hit_test.rs` fns. Keyboard modifiers come from
  the mouse event (today cached on `TileViewState.keyboard_modifiers`).
- **Scroll**: the viewer's own offset in `ViewerState` (keeps
  `scroll.rs` anchor maths verbatim: normalised centre anchor surviving
  View↔Compare resizes and entry reveals). `TilesVisible` dies:
  prepaint computes the visible range and `PageCache::ensure_decoded`
  is invoked from an editor method reacting to scroll-offset changes —
  prepaint itself must stay free of business operations (guide rule).
  Publishing *measured bounds* into `ViewerState` (last viewport size,
  §7.4) is measurement, not a business operation — the guide's own Brush
  example updates an entity's bounds from `on_prepaint` (`paint.md`).
- **No nested scroll**: the viewer element owns its viewport; panels
  around it use their own `Scrollable`s (§8). Follow the guide's
  min-size rule (`min_w_0`/`min_h_0`) for resizable children.

### 7.3 Keep / port / drop per viewer file

| File | Verdict |
| --- | --- |
| `viewer/hit_test.rs`, `viewer/motion.rs`, `main_area/geometry.rs`, `viewer/align.rs` (canvas snap fns), `overlay/{fit,circle,gradient,warp,style}.rs` pure fns | **Port verbatim** (only `iced::Point/Rectangle` → GPUI `Point<Pixels>`/`Bounds<Pixels>` swaps). Existing unit tests stay |
| `viewer/constants.rs` | Port thresholds/geometry consts; raw `Color` consts (align guide, toolbar/handle colours) become **theme tokens** (§10.1), not literal ports |
| `viewer/state.rs`, `interaction.rs` types | Port into `Entity<ViewerState>` + `Interaction` enum. Drop `manual_selections_snapshot` mirror — read the editor's selections directly instead of bronzing a copy into widget state (today's dual source of truth; guide bans it) |
| `viewer/scroll.rs`, `layout.rs`, `tile.rs` | Port; `publish_*` fns deleted (direct entity writes) |
| `viewer/draw.rs` | Rewrite paint calls: Iced frame API → `window.paint_quad/paint_path/paint_image` + shaped text. Geometry decisions kept |
| `viewer/mod.rs` (Widget impl) | **Rewrite** as `Element` above (~1.2–1.5k lines hoped vs 2.4k — **optimistic estimate**: deleted callback plumbing must be weighed against new prepaint/hitbox/shaping code that does not exist in the Widget today; Phase 0 spike measures a vertical slice before this number is trusted) |
| `overlay/mod.rs draw_entries` | Rewrite over GPUI text shaping; fit/circle/warp maths kept (§7.5) |
| `main_area/decode.rs` | Extract pure decode fns + `Scheduler` tier policy into the shared `page-decode` crate (§3.1); `PageCache` entity (in project) consumes it. Iced `Handle` → `Arc<RenderImage>` (`image.md`: `img()`/`RenderImage` from `image`-crate RGBA) |
| `main_area/view.rs`, `mode.rs` | Become `ProjectEditor::render_*` regions + `RenderOnce` mode pill/banner (§8) |

### 7.4 Viewer ↔ editor contract (replaces 11 callback closures)

The current `TileView` builders (`on_entry_clicked`, `on_edit_rect`,
`on_manual_span`, `on_gradient_angle`, …) become **events emitted by
`ViewerState`** (`ViewerEvent::EntryClicked`, `::EntryMoved(quad)` —
throttled to drag-end as today, `::ManualSelection(Vec<(ImageId, rect)>)`,
`::EditRectChanged`, …) subscribed by `ProjectEditor`, plus direct
`model.update` calls for drags (the editor owns both entities, so no
callback bag is needed at all). The inline overlay editor is positioned
by `ProjectEditor::render` as an absolutely-placed `div` over the
viewer. **Frame-order constraint:** GPUI runs render → layout →
prepaint → paint, so the parent's render *cannot* consume a rect
produced by the child's prepaint in the same frame. The rect is therefore
**computed in render** from `ViewerState`'s scroll offset (mutated in
event handlers, hence current before render) plus the last measured
viewport bounds (published by prepaint — sanctioned measurement use,
§7.2), calling the pure `hit_test::editing_rect` fn. Consequences,
accepted explicitly: scroll/drag rects are frame-accurate; on window
resize the first frame uses the previous width and self-corrects next
frame when new bounds are published (one-frame stale rect, resize only —
covered by a `VisualTestContext` resize test, §15). Today's Iced code
has the equivalent one-message lag (`viewer/mod.rs:1202` publish →
`edit.rs:287` store → next view); this design matches or beats it.

### 7.5 Highest-risk sub-problem: transformed text

**ADR-0001 D6 overrides the fallback:** native GPUI glyph transforms
only; do not implement the tiny-skia text-raster path.

Overlay text must render inside rotated/skewed/distorted quads and
gradients (today: `geometry.rs:87 apply_quad_transform`, `fit_affine`/
SVD, perspective mapping in `overlay/warp.rs`). In GPUI the equivalent
is shaping lines with the text system in prepaint and painting glyph
runs under an affine transform in `paint`. **This is Phase 0 spike #1:**
prove one rotated + one skewed + one gradient entry painting correctly
(existing warp tests as oracle) before scheduling the full port.
Fallback if glyph transforms are impractical: render the entry text to
an offscreen `RenderImage` via tiny-skia (the export rasteriser already
does exactly this transform maths — `src/app/export.rs:439
rasterize_page`) and paint the image. Correct but slower; measure.

---

## 8. Panels, home, settings: conversion table

Rule per guide: retained state/subscriptions/tasks → `Entity` +
`Render`; pure props → `RenderOnce` value built in the parent's render.
Almost every current `view(state)` fn splits into one of each.

### 8.1 Editor panels (`ui/src/panel/*`, `ui/src/toolbar.rs`)

| Current | GPUI |
| --- | --- |
| `panel/results.rs` (889) — entry rows, profile pickers, translate bar, custom `Operation` scroll measurement (`scroll_to_row`) | `Entity<ResultsPanel>` (Render) owning `VirtualList` (variable row heights: editor rows expand) + `VirtualListScrollHandle` + the translation panel slice (`translate_lang`, panel mode, base/target selection — read by the editor via handle, §4.2); rows as `RenderOnce EntryRow` keyed by `("entry-row", EntryId)`. Profile/model pickers → `Select`/`Combobox`; mode switch → segmented `TabBar`/`ToggleGroup`. Panel editor becomes a real `TextareaState` entity (today: shared `text_editor::Content`) |
| `panel/styling.rs` (983) — font field, align row, fill/stroke/shadow/bg sections, presets grid | `Entity<StylingPanel>` holding `style_working` copy; sections as `RenderOnce`; font picker → `Combobox` over `text_system().all_font_names()` (featured-fonts partition in `model/src/style.rs:221` kept pure); colour fields → §8.5 (fed by the single shell-owned `Entity<ColorLibrary>` handle, §4.1); numbers → `NumberInput`/component state |
| `panel/inpaint.rs` (461) — layers list | `Entity<LayersPanel>` + `VirtualList`, rows keyed by stable `InpaintId` (today `(image_idx, patch_idx)` pairs migrate, §4.2) |
| `panel/actions.rs` (110) — Start OCR / progress button | `RenderOnce` actions bar + `Progress`; busy/disabled derived from run entities (guide: one command policy feeding button + menu + shortcut label) |
| `toolbar.rs` (162) — vertical tool rail | `RenderOnce` row of ghost icon `Button`s with `Tooltip` + `Kbd` hints; `ToggleGroup` where modes are exclusive (manual OCR/inpaint entry) |

### 8.2 Top chrome (`ui/src/chrome/tabs.rs` 292, `ui/src/shell/mod.rs` 255)

- `chrome/tabs.rs` hand-styled chips + ghost close styles → `TabBar`
  (§4.3) with `Tab` suffix close buttons; delete `chip_button_style`/
  `ghost_*_style` closures.
- `shell/mod.rs view()` overlay stacking (settings over new-project over
  base…) → `Root` layers: base content is home/editor; New Project =
  `Dialog` (or `Sheet`); Settings = large `Dialog` with scrolling body
  (guide dialog sizing: capped to viewport, body scrolls, title/footer
  stay visible); Connect = dialog opened from Settings; Manage Models =
  nested dialog over Settings (Root supports nesting + focus restore).
  Loading/export/update overlays = `Dialog` with `Progress`/`Spinner`,
  no backdrop screenshots (§11.3).

### 8.3 Inline editing (overlay + panel)

One edit session per surface, created when editing starts
(double-click / panel edit button — methods on `ProjectEditor`),
holding `Entity<TextareaState>`, seeded from the model, committed on
confirm action (preserve today's Enter-commit / Esc-cancel semantics
via key actions on the editor's `FocusHandle`): commit →
`model.update(store_translation_with_event + emit)`. Focus transfers to
the editor on open, restores to viewer/panel on close. **Never** create
the state in `render`. This deletes `Tab.edit_content/editing_rect/
editing_origin/editing_dirty` and the `EditOrigin` switch in views.

### 8.4 Home + New Project (`ui/src/home.rs` 658, `ui/src/new_project.rs` 674)

- `Entity<HomeView>`: recents/series snapshots (from settings store),
  `Entity<InputState>` for the inline new-series field, selected-row
  state. Layout: `Sidebar` (Recent + collapsible Series group, stable
  item IDs = paths) + list. Hand-rolled table (`project_row`, ellipsis
  cells) → `List` + `div().truncate()`, or `Table`/`DataTable` if
  sort/selection semantics warrant. Single-click-select /
  double-click-open: mouse-down counting in a listener owned by the
  row's parent (one implementation, reused).
- `Entity<NewProjectDialog>`: name/path/series/lang `InputState`s,
  thumbnails decoded with the pure `page-decode` fns on
  `background_spawn` into dialog-local `Arc<RenderImage>`s (no dependency
  on project's `PageCache` entity, §3.1), `rfd` pickers (§11.1). Drop-zone
  hover highlight depends on external-drop support (**Phase 0 spike**,
  §14); fallback: no hover affordance (paste-path input already exists).
- Series-assignment logic exists **three times** today
  (`src/app/home.rs`, `src/app/settings.rs:105`, `src/app/new_project.rs`
  series handlers) — collapses to one framework-free fn set in the
  `settings` crate (`series.rs` already lives there), called by all
  three views.

### 8.5 Settings modal (`ui/src/settings.rs`, 3,767 lines — biggest single file)

- `Entity<SettingsView>`: search `InputState`, active tab, per-field
  component states created once in `new`. Tabs → `TabBar`/list; each
  tab's cards → `RenderOnce` rows composed from `Form`/`Field`,
  `Switch` (immediate-effect), `Checkbox` (independent), `Select`
  (long sets), `RadioGroup` (small visible sets), `NumberInput`,
  `Slider` (design guide §forms). The current `*_tab_filtered(query)`
  machinery (roughly half the file) becomes: filter *field descriptors*
  by normalised keywords (pure fn — keep `normalize_for_search`),
  render matches. Search index data stays declarative descriptors, not
  pre-built `Element`s (Iced forces eager elements; GPUI render is free
  to build lazily — this is where the file shrinks most).
- Values stay in the `easyscanlate-settings` store (§10.3); the view
  writes via `settings::modify(...)` then `cx.notify()` (+ theme sync
  for aurora/font-size, §10.1). No `SettingEdit` enum — handlers are
  direct `cx.listener` closures.
- `manage_models.rs` (369) → dialog entity: search `InputState` +
  virtualised model list, visibility toggles through the translation
  session entity.
- Onboarding (`ui/src/onboarding.rs` 1,367 + `src/app/onboarding.rs` 503)
  → `Entity<OnboardingView>` state machine with `Stepper`, model rows
  with `Progress`; downloads per §6. The connect form inside it reuses
  §8.6's dialog content as `RenderOnce`.

### 8.6 Connect-to-provider (`ui/src/connect.rs` 206, `src/app/translation.rs` handlers)

Owned by the `translation-session` crate (§3.1) so Settings, onboarding
and the results panel all open the same dialog; the session handle is
passed in at construction. Dialog entity holding key/base-url/model
`InputState`s; submit →
`translation::validate_connection` (kept pure) → store connection in
settings + session entity → `window.close_dialog` + notification.
API-key field uses masked `Input` (guide: masked values stay out of the
clipboard) instead of today's `mask_key` display strings.

### 8.7 Colour fields (styling panel)

**ADR-0001 D2/D5 overrides this section:** build a full custom picker,
including gradient/library/recents and the eyedropper. Do not rely on
`component::ColorPicker` and do not drop the eyedropper.

Current: `NeverLiieIcedWidgets/color_picker/` ~12.5k lines implementing
a unified solid-or-gradient picker (tabs, library/recents, gradient
angle, hex, eyedropper), fed by pure `ui/src/color.rs` (301 lines —
**keep**: hex parse/format, RGBA conversions, library↔widget mapping
minus widget types) and `settings/color_library.rs` (keep).

GPUI: `gpui-component::ColorPicker` in a `Popover` per field, wrapped
in one project-owned `RenderOnce StyleColorField`. **Phase 0 spike #2:**
verify the component supports (a) gradient stops + angle and
(b) library/recents seeding; if solid-only, compose the popover from
`ColorPicker` + project-owned gradient controls (sliders/inputs) —
still far less code than the current overlay, domain types unchanged.
Eyedropper: dropped in v1 (§11.2).

---

## 9. `NeverLiieIcedWidgets` → GPUI replacements (crate deleted)

| Current widget (lines) | GPUI replacement | Notes |
| --- | --- | --- |
| `title_bar/` NativeFrame (~2,800 incl. platform) | `component::TitleBar` + `WindowOptions` | Maturity *platform-dependent*; Windows caption buttons/resize/drag-move are **Phase 0 spike #3**. Fallback: native decorations + in-app TabBar row |
| `color_picker/` (~12,400) | `component::ColorPicker` + Popover (§8.7) | Gradient/library caveats; eyedropper dropped |
| `hex_color_input/` (1,810) | `Input` with validated `on_change` + `Clipboard` suffix | Hex logic kept in project feature |
| `advanced_dropdown/` (3,345) | `Select` / `Combobox` (searchable) | Font picker = Combobox; model picker = grouped Combobox |
| `context_menu/` (1,448) | `Menu` ContextMenu / PopupMenu (§5) | Tab context menu comes with TabBar config |
| `confirmation_dialog/` (1,178) | `AlertDialog` via Root | Dirty-close, autosave-prompt, error dialogs unify |
| `split_button/` (1,404) | `DropdownButton` / `Button` + `DropdownMenu` | Viewer save-menu uses the same pattern |
| `number_input/` (1,656) | `NumberInput` | Settings numeric strings (§10.3) |
| `ghost_text_input/` (3,757) | `Input`/`Textarea` + `InputState` | Ghost/sync quirks die with the widget |
| `slider_tooltip/` (810) | `Slider` + `Tooltip` | — |
| `ellipsis_text/` (585) | `div().truncate()` | — |
| `overlay/` manager, `lazy_icon.rs` | Root layers; `Icon`/`IconName` + `application().with_assets(assets::Assets)` | Audit `ui/src/icon.rs` Lucide usages against `IconName` in Phase 0; register custom SVGs via assets if a glyph is missing |

Net: ~32k lines deleted, replaced by component usage counted in §8.
The vendored `iced/` tree goes with it.

---

## 10. Theme, fonts, zoom, settings store

### 10.1 Aurora + `ui_font_size` → theme sync

- On any aurora/`font_size` change:
  `Theme::update(cx, |t| { /* colours from aurora palette; t.font_size = px(settings.ui_font_size) */ })`
  — one place, in the shell's settings observer. Replaces
  `App::theme()` custom palette, `ui/src/scale.rs` manual scaling
  (every `scale::s(x)` becomes a rem helper: `p_2`, `gap_3`, `text_sm`…),
  and per-dialog accent style fns (`ui/src/accent.rs` → semantic
  component variants). Guide rule: edit theme **only** via
  `Theme::update` (keeps `colors`/`tokens`/base projection in sync).
- Aurora backdrop: shell render paints a full-window canvas/`Element`
  *behind* content (ported `generate_aurora_rgba` + blob placement from
  `ui/src/background.rs`; cache the raster keyed by
  `(config, size, rem_size)` in the shell entity — guide: layout-derived
  caches must include `rem_size` in the key). Content surfaces use
  `cx.theme()` tokens (`background`, `group_box`/`sidebar`, `border`,
  `muted_foreground`). **No raw hex/`rgb()` in feature code**; raw
  colours only inside the theme-token definition and audited
  raster/data painting (viewer/export).
- Custom spacing: guide caveat — `Theme::apply_semantic_tokens` does
  not persist custom spacing scales. Default: stock rem scale, no
  customisation. If bespoke tokens are ever needed, own a
  `SemanticThemeTokens` snapshot in the shell and pass it down.

### 10.2 Fonts

- Two registration paths (guide `fonts.md`):
  - **Bundled faces:** register synchronously during startup
    (`add_fonts` with static bytes) **before** `open_window`/first
    measurement.
  - **File-loaded faces** (Korean 13 MB read, style fonts): read on
    `background_spawn`, then foreground
    `cx.text_system().add_fonts(vec![Cow::Owned(bytes)])` **plus
    `cx.refresh_windows()`** — the guide's fetched-font recipe
    (`fonts.md`: `add_fonts` invalidates caches, but an already-visible
    window needs the refresh to re-shape) — and notify the styling panel
    entity. The current design's deliberate off-thread reads are kept;
    only the refresh step was missing.
  - CJK fallbacks via `Font { fallbacks }` (fallbacks apply *after*
    the primary family loads; a missing primary family is a different
    failure — test with real CJK content per platform).
- System font enumeration for the styling picker:
  `cx.text_system().all_font_names()` — replaces
  `boot.rs:407 enumerate_system_fonts`, the `SystemFonts` message, and
  the `installed_fonts` field. **Verify** in spike that it lists faces
  adequately on Windows (it lists families incl. `add_fonts` ones; it
  does not prove glyph coverage).
- Bundled/lazily-loaded style fonts (`src/app/styling.rs:138
  preview_load_task`): register bundled faces at startup via `add_fonts`
  (before first frame/measurement); hover previews then need no loading
  task. If registering many faces is heavy, keep the lazy path as a task
  on the styling-panel entity following the file-loaded recipe above
  (register + `refresh_windows()` + notify). Korean font (13 MB read,
  `boot.rs`) keeps its off-thread read; only the registration call
  changes (`iced::font::load` → `add_fonts` + refresh).

### 10.3 Settings store — deliberate, documented exception

**ADR-0001 D7 overrides this section:** settings move to a GPUI-owned
Entity/Global with `SettingsSnapshot` passed to background jobs. The
static store is no longer the UI source of truth.

`settings/src/lib.rs` keeps its `static RwLock<Settings>` + `get`/
`modify` API **unchanged**. Reason: background engine threads read
settings with no GPUI context available — a `Global`/`Entity` cannot
serve them. The UI layer adds the guide-compliant behaviour on top:
the shell observes settings writes made from UI handlers and calls
`cx.notify()` + theme sync (§10.1). Half-typed numeric strings
(`ocr_workers: String`, …) stay strings in the store; `NumberInput`
component state holds in-progress text, owner parses on commit
(today's parsers in engine crates unchanged). This is the one
retained global — recorded here as a decision, not an oversight.

**Notification rule for writes (correcting a gap in the first draft):**
foreground UI writes notify directly after `modify` (the handler has
`cx`). Writes that *complete* on background threads (boot prune/backfill
via `spawn_blocking`, future background tasks) never touch GPUI APIs;
their foreground completion handler refreshes the affected owners — e.g.
boot maintenance completion updates `HomeView` snapshots + `cx.notify()`
even though Home is the initial view (§6.2), and model-fetch completion
refreshes the translation session entity. (Equivalently, `modify` could
bump a generation counter that foreground completions check; either way
the refresh must be explicit per completion site, not assumed.)

---

## 11. Platform glue: kept verbatim vs gaps

### 11.1 Kept (framework-independent, runs before `application().run`)

- `src/main.rs` pre-flight: crash-reporter child (`--crash-report`),
  panic hook, `--help/-V`, `--register/--unregister/--check-assoc`,
  `--headless` JSON probe, Velopack lifecycle hooks, single-instance
  acquire/forward.
- `src/crash.rs` (strip Iced type references), `src/assoc.rs` (HKCU
  `.mmtl`), `src/single_instance.rs` (TCP listener; consumer becomes a
  shell task per §6.3), `src/updater.rs` (Velopack; progress via bridge
  channel, §6.1).
- `src/app/error.rs` dialog *logic*: the `rfd` custom-button
  `MessageDialog` stays only for the pre-window crash path; in-window
  errors become Root `AlertDialog` + `Clipboard` component.
- Whole crates: `mmtl/`, `translation/` service+cache, `engine-pool/`
  engines+queue, export rasteriser (`src/app/export.rs` minus the
  `iced::widget::image::Handle` input — feed `RgbaImage`s from
  `PageCache`).
- `rfd::AsyncFileDialog` **kept** for pickers (no GPUI file picker in
  the guide): called from `cx.spawn` tasks in NewProject/save/open/
  export flows. It is toolkit-independent.

### 11.2 Gaps with no guide equivalent (need decisions, §14)

**ADR-0001 resolves D1/D3:** screenshot backdrop blur is dropped; external
file drop is available and required (no paste-only fallback).

1. **Window screenshot** — used today for (a) blurred-backdrop modals
   (`src/app/backdrop.rs`, 628 lines: capture clean base → crop →
   box-blur → tinted overlay image) and (b) the colour-picker
   eyedropper. The guide's only screenshot hits are test/driver
   utilities (`docs/driver.md`,
   `HeadlessAppContext::capture_screenshot`), not an app-facing capture
   API. **Plan: drop both.** Modals get Root's themed overlay scrim;
   eyedropper cut in v1. Restoring blurred backdrops would require a
   `gpui-pre`-level capture — separate investigation, not a port item.
2. **External file drag-and-drop** — today
   `src/app/subscription.rs:100` (`FileHovered/FileDropped/
   FilesHoveredLeft`) drives New-Project drop-zone highlight + `.mmtl`
   drag-open. The guide documents only *internal* drag
   (`on_drag`/`on_drop`). **Spike:** check pinned `gpui-pre` for
   external-drop window events. Fallback: drop hover-highlight now;
   keep `.mmtl` drag-open only if the API exists. Paste-path input is
   an existing alternative affordance.
3. **File picker / clipboard images**: picker solved by kept `rfd`;
   clipboard text via GPUI `ClipboardItem`; image clipboard is out of
   scope today anyway.

### 11.3 What this deletes

`src/app/backdrop.rs` (628 lines) wholesale, the
`BackdropCaptured/BackdropReady` messages, `CapturedBackdrop`/
`crop_for`, every `*_blur` field on `App`/`Tab`, the capture-then-open
dance in settings/export/update flows, and `DropperBuffer` plumbing
through `UiState`/`App` — replaced by plain `window.open_dialog(...)`
calls. Root's dialog layer handles focus trap/restore and nested
dismissal that the current code reimplements by hand in `shell/mod.rs`,
`view.rs`, `update_popup.rs`, `confirm_close.rs`, `autosave_prompt.rs`.

---

## 12. Workspace / Cargo changes

- Add one dependency: `gpui-kit = "0.13"` (brings GPUI + Base +
  Component + default assets; owner decision P0-01 / ADR-0001). Pin
  **`gpui-kit` only**; never list `gpui-pre` separately or override one
  GPUI package (guide `installation.md`). App code imports
  `gpui_kit::*`, `gpui_kit::component`, `gpui_kit::base`,
  `gpui_kit::assets`.
- Toolchain floor per `installation.md`: **Rust 1.100+** (`gpui-pre-macros`
  needs stable `str::trim_prefix`), MSVC toolchain + VS2022 C++ workload
  + CMake on PATH (Windows). CI provides the toolchain; do not check the
  dev machine. Verification is CI-only.
- Dev-profile optimisation (guide-recommended, root `Cargo.toml` only):
  `[profile.dev.package]` opt-level 3 for `gpui-pre`, `gpui-component`,
  `gpui-kit`, `gpui-kit-assets`, `gpui-pre-platform`, `rustybuzz`,
  `taffy`, `ttf-parser` — runtime speed in debug, ~free compile cost.
  Keep existing `[profile.dev.package."*"] debug = "line-tables-only"`.
- Feature remap (preserve today's subsystem switches):
  `ocr/inpaint/styling/translation/segment/directml/updates/models/
  file-assoc` keep their meaning at the root; `test-ui` becomes the
  fake-data constructor flag (§6.2) with **no** engine deps linked;
  `test-ocr` etc. aliases kept or dropped (they were convenience
  aliases only). `ui` crate and its mirror features are deleted;
  features formerly propagated into `ui` (`easyscanlate-ui/ocr`…)
  disappear with it.
- During transition (Phases 1–7) the workspace carries **two binaries**:
  existing Iced `easyscanlate` and the GPUI `easyscanlate-gpui` package
  under `crates/app`, sharing all kept crates. `default-members` points at
  `crates/app`, so Cargo targets the GPUI package by default; the Iced
  binary is built explicitly with `-p easyscanlate`. Iced binary is
  deleted at Phase 8 parity. Both binaries can
  coexist because kept crates never depend on a toolkit — verify no
  Iced type leaks into `model/settings/mmtl/translation/engine-pool`
  during Phase 2 cleanup (known leaks today: `ui/src/loaded.rs` and
  `decode.rs` define the page types both binaries would need — they
  move into `project` feature / a shared `page-cache` module inside
  the GPUI app, *not* into kept crates).
- Packaging: Velopack flow unchanged (it ships the exe). **`build.rs`
  moves with the binary package:** root `build.rs` (winres icon +
  comctl32-v6 manifest that rfd's TaskDialog needs) belongs to the root
  package, so the new `crates/app` binary gets its **own** `build.rs`
  with asset paths relative to that package root; the root one stays
  with the legacy binary during the two-binary transition.
  `windows_subsystem` attr kept on the GPUI binary's `main`. GPUI Fast backend
  (`gpui-kit` feature `gpui-fast`) is a one-line opt-in later — do not
  enable during the port (one variable at a time).

---

## 13. Phased plan

Effort is relative (S/M/L) for one developer; phases are sequenced so
each ends with a CI-green build/test state and a CI-produced artifact.
Never build, run, or demo the app locally. S/M/L is sizing, not a
schedule — convert to person-weeks only after Phase 0 (the viewer-text
and ColorPicker outcomes swing Phases 5–6); the §13.1 checklist, not
dates, is the gate.

### Phase 0 — Spikes & decisions (go/no-go) · S–M

> **Resolved 2026-12-12:** Phase 0 was resolved by owner decision, not by
> executing this spike list. See `docs-internal/decisions/ADR-0001-gpui-rewrite.md`
> and issues #78–#85. The list below is retained as historical context; do
> not execute it, and do not run any spike locally.

1. Pin `gpui-kit` version; confirm Rust 1.100 + Windows toolchain; hello-world window with `init`/`open_window`/`Root` + `TitleBar` (caption buttons, drag-move, resize) — **spike #3**.
2. Viewer text spike: shape + paint one rotated, one skewed, one gradient entry via custom `Element` (§7.5) — **spike #1**, including the inline-editor rect computed in render (§7.4) through a scroll and a resize. Fallback decision (tiny-skia raster) recorded either way.
3. Colour-picker spike: solid/gradient/library support of `component::ColorPicker` (§8.7) — **spike #2**. Note the guide doc has zero mentions of gradient/library/recents (verified by grep), so scope the composed-gradient fallback as the assumed path; the spike decides whether full stop-editing UI is required (budget may exceed §2.5's 1–2k estimate, D5).
4. API checks in pinned `gpui-pre` docs: external file-drop events; `RenderImage` construction from RGBA; `all_font_names` on Windows; `VirtualList` variable-height behaviour; Resizable persistence.
5. Decisions recorded (§14): backdrop blur drop?, eyedropper drop?, drop-zone hover?, Dock vs Resizable, crate extraction timing.
6. Windows CJK IME test: IME is guide-covered for the base/component input primitives (`base/primitives/input.md`, `component/editor.md` IME preedit) — verify Windows Korean/Japanese composition, caret and commit in our overlay `TextareaState` specifically (D9).
7. GPU coexistence measured test: GPUI window rendering while ORT DirectML OCR/inpaint runs on the target low-VRAM hardware. Hypothesis to measure (VRAM/perf), not an assumed failure (D10).
**Exit:** all decisions recorded in ADR-0001; versions pinned; paper decisions from the review (ColorLibrary/session ownership, dependency graph, close state machine, Ctrl mapping — §3.1/§4.1/§3.3/§4.3) recorded in this plan. No local spike execution is required.

### Phase 1 — GPUI skeleton binary · S
New `crates/app` binary: kept `main.rs` pre-flight verbatim, bootstrap (§3.3), `AppShell` entity with TitleBar+TabBar, Home placeholder view, onboarding gate reading settings, theme sync (§10.1), aurora canvas backdrop (ported palette gen), `test-ui` fake project tab. Iced binary untouched.
**Exit:** `CI - check` and `CI - test` are green for the GPUI package; the fake-project and CLI/headless paths are covered by CI tests. Do not launch the app locally.

### Phase 2 — Domain cleanup (no behaviour change) · S
Strip toolkit types from kept crates' boundaries: `HexColorValue`/picker types out of `model`/`settings` consumers, `LoadedImage`/`PageDecode` ownership defined, `SharedString` at translation/UI boundaries, series-service unification (§8.4). Both binaries still build.
**Exit:** the CI guard verifies kept crates compile with zero `iced` references.

### Phase 3 — Home + New Project + Settings UI · M
`HomeView`, `NewProjectDialog`, `SettingsView` (+ Manage Models, Connect) as entities per §8 — the `RenderOnce`-heavy, low-risk surface. `rfd` pickers via spawn tasks. Settings writes + theme sync live.
**Exit:** CI tests cover the full pre-editor flow; onboarding wizard ported. No local run.

### Phase 4 — Project editor without canvas · M–L
`ProjectModel` entity + events, `ProjectEditor` shell: Resizable layout, Results/Layers/Styling panels (§8.1), edit sessions, Actions + keybindings + TabBar document tabs, page list as static images (no overlays yet), save/open/autosave wiring (§11.1 crates), translation session entity + translate/retranslate runs.
**Exit:** CI tests cover open → browse → edit → translate → save. No local run.

### Phase 5 — Viewer Element port · L
`PageCache` + decode scheduler, custom `Element` (§7.2), ported geometry/hit-test/motion, overlay painting incl. transformed text (spike outcome), drag/resize/skew/distort/gradient handles, marquee + manual modes, Compare mode, inline overlay editor positioning, scroll anchoring/reveal.
**Exit:** CI viewer parity tests (§13.1) green; heavy-compute tab-switch freeze (known issue in `todo.md`) covered by CI stress tests. No local run.

### Phase 6 — Engine runs wiring · M–L
Run entities + bridge util + EngineQueue dispatch on background tasks (§6.1): OCR (ordered commit), segment filter, style classify, auto/manual inpaint incl. pipeline chaining + progress weighting, export streaming. Feature-flagged subsystems show "unavailable in this build" status exactly as today.
**Exit:** CI end-to-end OCR pipeline and raster export tests green. No local run.

### Phase 7 — Platform parity · M
Single-instance consumer task, drag-and-drop iff API exists, update check/download/apply flow + popup dialog, error dialogs, window-close guard, window size/position persistence (already on `todo.md` roadmap — cheap to add now via `WindowOptions`/stored bounds), crash-reporter child retest.
**Exit:** §13.1 checklist fully green in CI.

### Phase 8 — Cutover · S
Delete `ui/`, `src/app.rs` hub, `NeverLiieIcedWidgets/`, vendored `iced/`, old binary; extract feature crates if §3.2 applies; final Cargo feature remap (§12); update `todo.md`/docs references; Velopack smoke test.
**Exit:** the CI workspace build and dependency audit show no `iced` anywhere.

### 13.1 Parity checklist (gate for Phases 5–8)

All items are verified by CI tests and CI artifacts. Do not launch the app
locally to check them.

- [ ] Open/save/save-as `.mmtl`, recents, series (Home + Project settings), dedup-open
- [ ] New project from images/folder/paste-path (+ drop if supported)
- [ ] OCR pipeline: auto + manual multi + cancel + queued-behind-other-tab
- [ ] Segment (SFX) filter, style auto-detect, auto-inpaint (all backends), manual inpaint (selection/repaint/delete), background stitch
- [ ] Text edit overlay + panel, entry move/resize/rotate/skew/distort/gradient angle, revert transform, reorder, delete/restore semantics
- [ ] Profiles: create/select/rename/remove, fork-for-edit, Edit vs Translate panel modes, base/target profiles
- [ ] Translation: connect/disconnect, model fetch + free-only + hidden models, batch + single retranslate, cache offline boot
- [ ] Styling: font/align/caps/size/line-height/letter-spacing, fill/stroke/bg/shadow, presets, library swatches/recents
- [ ] Export raster (all pages) + translation export/import
- [ ] Autosave write/check/recover/discard; dirty-close confirmation
- [ ] Onboarding (models download + prefs + translation step), Manage Models
- [ ] Updates: auto-check, popup, download progress, apply/restart; Settings → Updates manual
- [ ] Keyboard: ctrl+s/o/t/w, ctrl+tab/shift+tab, ctrl+1=Home + ctrl+2..9=projects 1..8 (§4.3), ctrl+shift+w; focus visibility in dialogs/viewer/panels
- [ ] CLI: --help/-V/--register/--check-assoc/--headless JSON; second-instance .mmtl forward
- [ ] `test-ui` build: fake page + fake OCR, no engine deps

---

## 14. Risks and decisions needed

**ADR-0001 supersedes this table.** The rows below are historical; use the
ADR decisions: custom TitleBar, native-only text, full custom picker with
eyedropper, external drop, Dock now, settings Entity/Global, no GPU
mitigation, backdrop blur dropped.

| # | Item | Recommendation | If rejected |
| --- | --- | --- | --- |
| D1 | Backdrop screenshot blur (settings/loading/export/update modals) | **Drop**; Root Dialog scrim | Investigate `gpui-pre` capture APIs (driver screenshot is test-only); accept delay/risk |
| D2 | Colour-picker eyedropper | **Drop in v1** | Same capture dependency as D1 |
| D3 | External file drop (hover highlight + .mmtl drag-open) | Spike; keep only if API exists cleanly | Paste-path + pickers remain; document loss |
| D4 | Resizable vs Dock for editor panes | **Resizable first** (§2.6); Dock later if floating panels become a goal | Dock adds Panel trait + layout-schema persistence now |
| D5 | Gradient support in `component::ColorPicker` | Spike #2; guide doc has no gradient/library/recents (verified: zero grep hits) — plan composed project-owned popover as the assumed path | Budget may exceed 1–2k lines if full stop-editing UI is required |
| D6 | Transformed overlay text paint cost | Spike #1; tiny-skia raster fallback acceptable | Raster fallback = per-entry image cache, memory cost |
| D7 | Settings static store (§10.3) | **Keep** (background threads need it) | Would require settings snapshots pushed into every job payload |
| D8 | Custom window TitleBar on Windows | Spike #3; native decorations acceptable fallback | Lose aurora-behind-titlebar look; TabBar moves into client area |
| D9 | Windows CJK IME in overlay editor | Guide covers IME in base/component primitives; verify Korean/Japanese composition + caret + commit in our `TextareaState` editor (Phase 0/1 test) | Overlay editor may need composition-aware commit handling |
| D10 | GPUI rendering + ORT DirectML contention | Measured spike on target low-VRAM hardware (Phase 0/1); currently a hypothesis, no evidence either way | Mitigations if real: CPU fallback for engines, or raster fallback (D6) |

Principal risks: viewer is ~5.5k lines of interaction logic whose
*maths* ports but whose *shell* (hitboxes, paint-phase listeners,
shaping caches keyed by rem-size) is new — budget accordingly; GPUI
`gpui-pre` is a pinned snapshot (API drift between Kit releases —
pin and upgrade deliberately); Windows font enumeration and
DirectWrite shaping of CJK must be verified with real Korean text
early (Phase 0/1), not at parity time. Undo/redo is on the roadmap
(`todo.md`) but **not** in current scope — if added later, it wants
`gpui-base::UndoHistory<ModelEvent>` groupings at drag boundaries,
which the event-emitting model already supports.

---

## 15. Testing strategy (per guide §"Testing strategy")

**All verification below runs in GitHub Actions.** Never run `cargo`,
never build, and never launch the app locally. Use the existing `CI -
check` and `CI - test` jobs; extend them in the same PR if a check needs
a new step.

Lowest layer that proves the behaviour:

1. **Pure tests (kept, unchanged):** all of `model/`, `settings/`,
   `engine-pool/queue.rs`, OCR merge, viewer geometry/hit-test/motion,
   colour hex, translation session/cache, mmtl round-trips. These
   already exist and should not need rewrites — if a "pure" test needs
   a toolkit type to compile, that is a Phase 2 cleanup failure.
2. **GPUI context tests (run in CI)** (`#[gpui_kit::test]` / `TestAppContext`):
   model entity event emission, editor selection/edit-commit flow,
   run-entity staleness rejection, settings→theme sync.
3. **`VisualTestContext` interaction tests (run in CI):** viewer click/drag/marquee
   (the Brush-pattern tests), inline-editor open/commit/cancel + focus
   restore, TabBar close flows, settings form controls, keyboard
   Actions (ctrl+s etc. dispatched through the real focus path);
   editor-rect accuracy across scroll and the one-frame resize settle
   (§7.4); Korean IME composition in the overlay editor (D9); file-loaded
   font refresh (§10.2).
   Port intent from `src/app/tests/{edit,preset,retranslate}_tests.rs`
   (today they call the Iced `update` fn directly — that style dies
   with the hub).
4. **Smoke/parity gate (CI):** verify checklist §13.1 per phase in the
   existing Ubuntu/Forge GitHub Actions jobs; extend those jobs if a
   check needs a new step. Zoom test at 2–3 `font_size` values (rem scaling,
   viewer shaping cache invalidation); light+dark theme pass; review CI
   screenshot artifacts for alignment spines (guide: 1px drift = defect,
   fix at structural owner, never with `px()` nudges). Do not launch the
   app locally.

## Appendix A — Per-file disposition (app-owned, grouped)

**Kept verbatim / near-verbatim (no toolkit dep):**
`model/src/{lib,project,entry,profile,style,ocr_result,extras,sort,event}.rs` ·
`settings/src/{lib,series,color_library}.rs` ·
`mmtl/src/{lib,xml,zip,legacy,translation}.rs` ·
`translation/src/{lib,cache}.rs` (session.rs → entity wrapper in shell/project) ·
`engine-pool/{src/{lib,job,queue,pool,message,exec}.rs, ocr/, segment/,
styling/, inpaint/, model-store/, ort-env/}` ·
`src/{assoc,single_instance,updater,crash}.rs` (crash: Iced refs stripped) ·
`src/app/{autosave.rs (logic), export.rs (rasteriser), error.rs (logic),
boot.rs (pure fns: font enumeration helpers replaced per §10.2)}`

**Ported logic, new shell (method/task bodies survive):**
`src/app/tab.rs` → §4.2 entities · `src/app/{ocr_canvas (→ OcrRun, §4.2), ocr, inpaint, styling, segment,
manual,edit,translation,queue,pipeline,entries,profile,advanced,
mmtl,home,tabs,new_project,onboarding,update,settings,main_area}.rs`
→ methods on `ProjectEditor`/`AppShell`/run entities per §5–§8 ·
`src/app/state.rs` → deleted (§5.3) · `src/app/{boot,subscription,view,
backdrop,confirm_close,autosave_prompt,update_popup,chrome,layout}.rs`
→ deleted/replaced per §3.3, §6.3, §11.3 ·
`ui/src/main_area/viewer/{hit_test,motion,geometry,scroll,layout,tile,
interaction,state}.rs` + `overlay/*` pure fns → ported (§7.3) ·
`ui/src/{color.rs (pure parts), background.rs (palette gen), accent.rs
(math → theme), scale.rs → deleted}`

**Rewritten as entities/RenderOnce (structure from §8):**
all of `ui/src/{shell,home,new_project,onboarding,settings,manage_models,
connect,toolbar,loading_bar,segmented,button}.rs`,
`ui/src/panel/{mod,results,styling,inpaint,actions}.rs`,
`ui/src/chrome/{mod,tabs}.rs`, `ui/src/dialog/{mod,confirm_close,
autosave,update}.rs`, `ui/src/main_area/{mod,view,mode,decode,geometry,
edit,tiles}.rs`, `ui/src/{event,state,loaded,icon,scroll,toggler_style}.rs`
(event/state/loaded types dissolve into feature-owned types, §2.2–2.3, §4.2) ·
`src/app/view.rs` overlay stacking → Root dialogs (§8.2)

**Deleted with the crate:** `NeverLiieIcedWidgets/**` (§9), vendored
`iced/**`, `ui/Cargo.toml` mirror features.

## Appendix B — Source map for key claims

| Claim | Source |
| --- | --- |
| Organize by capability; forbidden global folders; thin shell; handle pattern | `gpui-guide/docs/coding-guides.md` §Architecture |
| `init` once + `open_window` + one `Root` per window | `coding-guides.md` §Bootstrap; `getting-started.md` |
| RenderOnce vs Entity; never create state in render; SharedString; subscriptions owned; notify once | `coding-guides.md` §Choose the right unit / §State ownership; `render-once.md`; `entity.md` |
| Task lifetimes, spawn APIs, stale-result rejection | `coding-guides.md` §Async; `task.md` |
| Custom Element phases (request_layout/prepaint/paint), hitboxes in prepaint, listeners in paint | `element.md`; `paint.md` |
| Theme edit via `Theme::update` only; font_size = rem zoom; no raw colours/`px()` | `coding-guides.md` §Theme and styling; `style.md`; `fonts.md` |
| Bind keys before menus; one Action per command; Button vs Link | `coding-guides.md` §Events; `keybinding.md`; `design-guides.md` |
| Rust 1.100 floor; MSVC/CMake; pin `gpui-kit` only; dev-profile opts | `installation.md` |
| Dock vs Resizable components; TabBar folder/context-menu | `component/dock.md`; `component/resizable.md`; `component/tabs.md` |
| VirtualList sizing contract; ScrollHandle ownership | `base/virtual-list.md`; `coding-guides.md` §Lists |
| No app screenshot/file-picker in guide (test-only capture) | grep over `gpui-guide/**`: `docs/driver.md`, `docs/test.md` only |
| Font registration `add_fonts` / `all_font_names` / fallbacks | `docs/fonts.md`; `docs/text-system.md` |xt-system.md` |