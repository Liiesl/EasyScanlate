# P8 dead-code audit (issue #266)

- **Status:** complete for the post-cleanup baseline
- **Baseline:** PR #288 `p8-06/dead-seam-cleanup`, head `11e1021`, based on main `20027dd`
- **Input:** `CI - check` run 49004351439 (ubuntu-latest), `forge check -p easyscanlate-gpui`
- **Method:** all 169 `#[allow(dead_code)]` attributes were removed from `crates/app`; the
  resulting 110 dead-code diagnostics across 62 files were split into 13 module buckets and each
  was audited read-only against `crates/app`, the legacy Iced app (`ui/src`, `src`), the
  rewrite plan and the parity docs. Line numbers are from the `11e1021` baseline.

Why CI sees test-only items: `CI - check` compiles the lib without `#[cfg(test)]` and runs on
Linux, so accessors used only by unit tests, and Windows-only helpers, are reported as dead.

## Disposition key

| Category | Meaning | Fix |
| --- | --- | --- |
| **dead** | No caller, no legacy behavior, no planned owner | Delete |
| **test-only** | Reached only from `#[cfg(test)]` modules | `#[cfg(test)]` gate or delete |
| **unwired** | Implementation exists and is tested, but no production caller | Wire the missing caller |
| **unimplemented** | Legacy Iced behavior is absent from the GPUI path | Port/wire the control |
| **platform-gated** | Live in the Windows product build, dead only on the Linux runner | `cfg` gate, keep |

No fix in this audit uses `#[allow(dead_code)]`: `.github/scripts/check_dead_code_budget.ps1`
enforces a budget of 0, which is the point of #266.

## Summary

| Bucket | Warnings | Headline disposition |
| --- | --- | --- |
| runs/style + runs/export | 9 | 5 test-only, 5 dead, 4 unwired (Style Auto Detect) |
| runs/ocr + inpaint + segment + translate | 7 | mostly test-only accessors; 2 real gaps (Repaint, segment fail-stream) |
| services/bridge + engine_dispatch + pipeline | 11 | 6 dead, 5 test-only, 1 unwired (`submit`) |
| platform/preflight + updater + errors | 10 | 2 dead, 6 test-only, 2 Windows-only false positives |
| project-core A (editor_view/commands/layout) | 5 | 13 test-only, 12 dead, 3 unwired/unimplemented |
| project-core B (model/page_list/translation/...) | 9 | 4 dead, 7 test-only model wrappers, 3 unwired retry chain |
| viewer | 12 | 4 dead, 9 test-only, 3 unwired seams |
| panels (layers/results/styling) | 9 | 16 test-only, 7 dead, 2 unwired, 1 platform gate |
| settings_ui (registry/view/search/dialogs) | 10 | mostly test-only; 5 dead accessors, 3 unwired registry seams, 1 control gap |
| settings_ui/tabs | 8 | 24 test-only, 8 dead, 1 unwired |
| home | 5 | 3 test-only groups, 2 dead |
| onboarding + shell | 8 | 7 test-only, 3 dead, 2 write-only records, 1 wiring miss |
| shell services + settings_state | 7 | 9 test-only, 2 unwired |

## Dead (delete)

| Item | Bucket | Note |
| --- | --- | --- |
| `UpdatePhase::is_busy` | platform | Rule is enforced inline by `begin_check/download/apply`; no legacy API |
| `single_instance::is_mmtl_pathbuf` | platform | Superseded by `platform::file_drop::is_project_path` |
| `spawn_thread` | services | Cancel-aware variants are the adopted API |
| `spawn_consumer` | services | Run entities own their consumers |
| `BridgeHandle`, `spawn_into_entity` | services | Test-only generic bridge; runs keep their own handles |
| `unregister_owner`, `OwnerRegistration::unregister` | services | `Drop` → `cancel_owner` is the live path |
| `JobGuard::job_id` | services | Runs keep `QueuedJob.id` themselves |
| `PipelineRun::pipeline_id` | services | Field stays for events; accessor unused |
| `ViewerPrepaint::{panes, content_height}` | viewer | Duplicated snapshots; locals are consumed in prepaint |
| `ActiveTransform::{page_index, kind}` | viewer | No readers; `id()` is the production accessor |
| `PaintTier`, `resolve_tier` | viewer | Superseded by `resolve_tier_image` / `page-decode` |
| `InpaintRun::{run_id, patch_at, delete_patch}` | runs | Delete is live via `LayersPanel::delete_patch` |
| `OcrRun::plan` | runs | No caller, even in tests |
| `ExportPageJob::src_path`, `ExportPageResult::out_path` | runs | Redundant with `base_error` / `Ok(path)` |
| `PendingRun::jobs` | runs | Vec is already moved into the producer closure |
| `ExportRun::{run_id, output_paths, record_start_failure}` | runs | No production/legacy consumer |
| `HomeView::is_series_collapsed` | home | Render reads the field directly |
| `ThumbnailEntry::path` | home | Authoritative list is `NewProjectDialog::image_paths` |
| `AdvancedTab::update_flow` | settings tabs | Flow is shell-owned and installed by `view.rs` |
| `GeneralTab::{settings, font_slider}` | settings tabs | No callers; render uses fields |
| `InpaintTab::settings` | settings tabs | No callers |
| `ProjectTab::{model, create_input, is_creating, create_error}` | settings tabs | Render uses fields; no legacy error map |
| `OnboardingView::{base_url_input, model_input}` | onboarding | Zero callers; ConnectDialog has its own inputs |
| `AppShell::update_flow` | shell | Zero callers; field is used internally |
| `ActiveView::label` | shell | Stepper labels are duplicated literals |
| `AppShell::initial_mmtl_path` (+ getter) | shell | Path is consumed at open time; retained copy never read |
| `AppShell::opened_project_path` (+ getter) | shell | Write-only record |
| `ResultsPanel::{session, base_select, target_select, lang_select}` | panels | No readers; editor owns the session |
| `ColorValue::primary`, `PickedColor::primary` | panels / project-core | Duplicate helpers; swatches match `ColorValue` directly |
| `ColorKind::gradient_enabled` | panels | Duplicate of `color_field::gradient_on` |
| `ColorSection::controls` field | panels | Never read; remove the constructor parameter |
| `SettingsSearch::focus` | settings | `view.rs` inlines the focus call |
| `SettingsView::{inpaint_tab, ocr_tab, general_tab, styling_tab, project_tab}` | settings | Zero refs; render uses fields |
| `SettingsView` `settings`/`translation_session` fields | settings | Only read by tests through accessors; children own their clones |
| `ProjectCommandPolicy::snapshot` | project-core A | Menus read policy getters directly |
| `ProjectEditor` `dock_skin` field + accessor | project-core A | Skin is consumed while building the dock; `DockArea` retains it |
| `ProjectEditor::{translation_session, segment_run, style_run, inpaint_run, ocr_run, export_run, pipeline_run}` | project-core A | Run handles are internal; no callers |
| `start_auto_inpaint`, `cancel_inpaint`, `delete_inpaint_patch`, `save_project_as` | project-core A | Superseded by pipeline/panel/save fall-through paths |
| `PageList::model` | project-core B | Duplicate of `ViewerPanel::model`; callers use `cache()` |
| `ProjectSettings::title` | project-core B | Recomputed by the Settings tab and shell title |
| `manual_mode_for_checks` | project-core B | Orphaned when P4-12 replaced the ToggleGroup |

## Unwired / unimplemented

| Gap | Item(s) | Missing caller / legacy evidence |
| --- | --- | --- |
| **Style Auto Detect** | `StyleRun::{start_single, plan_style_job, record_start_failure}`, `StyleRunStatus::Failed`, `StyleRunEvent::Failed` | Styling panel renders the legacy button but has no `on_click` and no `StylingPanelEvent::AutoDetectRequested`; editor never subscribes to `StyleRunEvent`. Legacy: `ui/src/panel/styling.rs:194` → `src/app/styling.rs:688-733` |
| **Inpaint Repaint** | `InpaintRun::repaint_patch`, `ProjectEditor::repaint_inpaint_patch` | No GPUI trigger; Layers defers it (#129), but the parity checklist requires it. Legacy: `ui/src/panel/inpaint.rs:207-218` → `src/app/inpaint.rs:848`; plan line 1350 |
| **Segment fatal stream** | `SegmentRun::fail_stream` | Producer can exit without closing the run; `pending` never reaches 0. Legacy: `handle_stream_failed`, `src/app/segment.rs:546` |
| **Layers deselect** | `LayersPanel::clear_selection` | Row press always selects; entry selection never clears the patch selection. Legacy: `ui/src/panel/inpaint.rs:264-271`, `src/app/edit.rs:108-112` |
| **Results reveal** | `ResultsPanel::scroll_to_entry` | Viewer selection only highlights; no scroll-into-view. Legacy: `src/app/edit.rs:52,126`, `ui/src/panel/results.rs:854` |
| **Translation retry failed** | `translation::plan_retry`, `provider_snapshot_for_target`, `retry_failed_from_run`, `ProjectEditor::{translation_failures, retry_translation_failures}` | No button/action reaches the chain. Legacy has only single-entry retranslate (`src/app/translation.rs:237`); retry-all is GPUI-only |
| **One-shot dispatch** | `EngineDispatch::submit`, `PendingWork::Future` | Only tests construct it; production is `submit_threaded`. Plan's `background_spawn` arm (line 763-766) |
| **Dock persistence** | `with_saved_dock_state`, `dock_state`, `dump_dock_state`, `restore_dock_state`, `install_default` | Seams exist and are tested, but no production disk write/read. Documented at `editor_view.rs:34-37` |
| **Swap-only settings write** | `SettingsState::replace` | Documented in `settings-notifications.md`; only tests call it |
| **Shell settings snapshot** | `ShellServices::settings_snapshot` | Production uses `EngineWiring::snapshot`; doc still names the unused method |
| **Descriptor authority** (resolved #302) | `FieldValidation::permits`, `FieldDescriptor::value`, `search_tabs`, `FieldValue`/`value_accessor`, `TabDescriptor::keywords` | Chose metadata-only: #302 deleted the four value/validation read paths and the stranded tab keywords, and refreshed the registry docs; commit/render/search keep reading settings directly |
| **Checkbox control** | `ControlKind::Checkbox` | Never constructed; independent booleans render as `Switch` where Iced used `checkbox` |
| **Onboarding stepper labels** | `OnboardingStep::label` | Stepper items are duplicated literals; wiring removes the duplication |
| **Per-region cursors** | `ViewerPrepaint::tile_hitboxes`, `cursor_for_region` | Paint sets cursors ad hoc; helper never called. Resolve IBeam/Crosshair parity first |
| **Inpaint quad seam** | `InpaintPlacement::quad` | Carried for #138/#140 decoration; no consumer yet |
| **Drag cancel** | `TransformInput::cancel` (+ manual/move_resize twins) | No Escape/cancel Action targets the drag machines; #146 closed without it |
| **Settings close** | `SettingsView::close` + `invoking_focus` | No production caller; dialog layer restores focus |

## Platform-gated false positives (keep, cfg-gate)

| Item | Why CI reports it |
| --- | --- |
| `updater::short_notes` | Only called from the `#[cfg(all(windows, feature = "updates"))]` descriptor path; tests use it too |
| `preflight::assoc::PROG_DESC` | Only used inside `#[cfg(all(windows, feature = "file-assoc"))]` registration |
| `panels/styling/color_field::colorref_to_rgba` | Only called inside `#[cfg(windows)] mod eyedropper`; ADR-0001 D2 keeps the eyedropper |

## Test-only seams

These are legitimate test hooks, not production defects. Move them behind `#[cfg(test)]` (or
delete them and let same-module tests read fields). Do not gate only the accessor when the
backing field then becomes write-only; move field + reader + writer together.

| Bucket | Test-only surface |
| --- | --- |
| runs | `PipelineProducers::new`, `PipelineRun::status`, `InpaintRun::failures`, `OcrRun::{total_runs, run_id, status, failures, start}`, `SegmentRun` accessors, `TranslateRun` accessors/cancel, `ExportRun::{run_id, output_paths, errors}`, `StyleRun` accessors |
| home | `HomeView` snapshot/selection/focus/list accessors, `NewProjectDialog::{series_picker, errors}`, `SeriesPicker` accessors, `ThumbnailStrip` accessors |
| shell services | `SettingsState::revision`, `SettingsSnapshot::{new, revision, settings_mut, into_settings}`, `AuroraCache::generation_count`, `AuroraBackdrop::new`, `EngineHandle::pool` |
| settings tabs | 24 accessors across advanced/general/inpaint/ocr/project/styling/translation |
| onboarding + shell | `OnboardingView` getters, `ModelDownloads::{replace_rows, row}`, `AppShell` getters, `CloseRequest::first_dirty`, `ActiveView::{ALL, index, from_index}`, `TestUiView::events_received` |
| panels | `LayersPanel` model/rows/count/visibility/scroll, `LayerRowData::new`, `ResultsPanel` model/mode/lang/profile/combobox/rows/count, `ResultsPanel::edit_state`, `StylingPanel::{model, has_uncommitted_edits}` |
| settings | `SettingsView` tab/is_open accessors, `SettingsTab::from_index`, dialog accessors (`ConnectDialog`, `ManageModelsDialog`) |
| project-core A | 13 `ProjectEditor`/`ViewerPanel` accessors, `DefaultLayoutSizes::at_reference` |
| project-core B | `ColorLibrary::with_stored`, 7 model wrappers (`with_mmtl_path`, `restore_entry`, `remove_profile`, `rename_profile`, `add_inpaint_patch`, `add_inpaint_patch_with_quad`, `set_note`), `PageList::{restart_decode, cancel_decode}` |

## Other parity/bug candidates found during the audit

1. **Styling working copy is not committed before save/close.** `ProjectEditor::save_project`
   saves the model without committing `StylingPanel`'s working copy; legacy committed every edit
   immediately.
2. **Export total-failure dialog is missing.** Iced opened a "Couldn't export images" dialog;
   GPUI's `ExportRunEvent::Failed` handler only sets the status line.
3. **`pending_close_tab` comments are stale.** The P4-04 dialog reads
   `close_guard.close_pending().targets`, not `pending_close_tab`.
4. **`initial_mmtl_path` doc is stale** ("opened by a later issue" — it is opened in `new`).

## Stale comments refreshed with this PR

- `features/project/editor_view.rs` pane/placeholder docs and the dead `placeholder_panel!` macro.
- `shell/settings_observer.rs` pre-D7 wording (D7 has landed; the store poll is the backstop).
- `lib.rs` bin/lib module split.
- `panels/actions.rs` and `toolbar.rs` "placeholder dispatch until #124" wording.
- `platform/mod.rs` "so the allow stays" and `features/mod.rs` "Allow dead code on internal seams".
- `docs-internal/decisions/settings-notifications.md` call-site inventory.

## Appendix: warning distribution by file

The 110 diagnostics were concentrated in `runs/style.rs` (5), `preflight.rs` (5),
`services/bridge.rs` (5), `runs/export.rs` (4), `settings_ui/registry.rs` (4),
`services/engine_dispatch.rs` (4), and 56 files with 1-3 warnings each. The full parsed list is
kept with the audit run (`pr288-deadcode.json`) and the raw CI log (`pr288-check.log`) in the
orchestrator's temp workspace.
