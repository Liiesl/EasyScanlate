# ADR-0001: GPUI rewrite baseline and Phase 0 decisions

- **Status:** Accepted
- **Date:** 2026-12-12
- **Owner:** Liiesl
- **Epic:** #77
- **Supersedes:** `gpui-rewrite-plan.md` §14 defaults where this table differs

## Context

Phase 0 was resolved by owner decision on 2026-12-12 rather than by running the originally planned standalone spikes. The owner confirmed the relevant GPUI/platform capabilities and chose the implementation paths below. Phase 1 is therefore **GO**.

## Decisions

| ID | Area | Resolution |
| --- | --- | --- |
| P0-01 | GPUI Kit baseline | Pin `gpui-kit = "0.13"` (latest stable on crates.io). Do not list `gpui-pre` separately. |
| P0-02 / D8 | Windows chrome | Custom `TitleBar` is required. It is not fragile; no native-decorations fallback. |
| P0-03 / D6 | Transformed text | Native GPUI glyph transforms only. No tiny-skia text raster fallback. |
| P0-04 / D5 | Color picker | Full custom picker. Do not rely on `component::ColorPicker` for gradient/library/recents. |
| P0-05 / D3 | External file drop | Available (owner-confirmed). Implement Explorer drop, drop-zone highlight, and `.mmtl` drag-open. No fallback. |
| P0-06 / D9 | CJK IME | Windows Korean/Japanese IME composition is complete (Zed parity). No workaround. Keep verification coverage. |
| P0-07 / D10 | GPU coexistence | No expected contention: Iced already uses wgpu, and GPUI + ORT DirectML coexist. No mitigation. |
| P0-08 | Phase 1 gate | **GO.** Proceed to Phase 1. |
| D1 | Backdrop blur | **Drop** screenshot backdrop blur; use the Root dialog scrim. |
| D2 | Eyedropper | **Keep** the eyedropper in v1 as part of the full custom picker. |
| D4 | Editor panes | **Dock now.** Use `gpui-component::dock`, not fixed Resizable splits. |
| D7 | Settings store | **Refactor to Entity/Global.** Settings state is GPUI-owned; background jobs receive snapshots. |

## Consequences

- `P1-01` pins `gpui-kit` 0.13.
- `P1-05` implements only the custom TitleBar path.
- `P3-04` and `P7-02` implement external drop without a fallback branch.
- `P4-01` uses Dock with `Panel`/`BasePanel` factories and serialized `DockAreaState`.
- `P4-09` builds a full custom color picker including the eyedropper.
- `P5-06` uses native glyph transforms only.
- `P2-07`, `P3-16`, and `P6-01` move settings to a GPUI-owned entity/global and pass `SettingsSnapshot` into background jobs.
- `P1-07` continues to omit screenshot blur and uses the Root scrim.

## Phase 1 entry criteria

- [x] All Phase 0 issues have a recorded decision.
- [x] No unresolved blocker remains without a fallback.
- [x] `gpui-kit` baseline is pinned.
- [x] Phase 1 is explicitly GO.

## Links

- Epic: #77
- Phase 0 issues: #78, #79, #80, #81, #82, #83, #84, #85