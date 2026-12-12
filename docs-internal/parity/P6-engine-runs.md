# P6 engine runs: entities and tests, not production wiring

Recorded for issue #250 (P6-09), 2026-12-12.

Phase 6 issues #149-#155 delivered the run entities, the
thread-to-async bridge, the EngineQueue dispatch service, the
pipeline orchestration, the progress weighting, and the
staleness/cancellation suites. They did **not** connect those
pieces to the editor:

- `ProjectEditor::start_ocr` / `stop_ocr` only emitted
  `ProjectCommandEvent` variants.
- The shell stored the latest variant in
  `pending_project_command` and never consumed it.
- `ShellServices` owned a fully built `EngineDispatch`, but
  no editor received it, a settings snapshot, or real stage
  producers.
- `PipelineProducers::real`, the dispatch submit/register
  methods, and every run entity's `start` stayed without a
  production caller behind `#[allow(dead_code)]`.

So through #155 the Phase 6 gate could be proved only at the
entity/fake layer; the Start OCR button, Run menu, Export
Project, viewer Save > Export, and Manual Start remained
no-ops in the app.

Issue #250 adds the missing handoff:

- `features/project/engine_wiring.rs` bundles the shell
  `EngineDispatch`, the `Entity<SettingsState>` used to take a
  submit-time `SettingsSnapshot`, and
  `PipelineProducers::real`.
- `AppShell::new` builds one wiring from `ShellServices` and
  installs a clone in the boot editor and every document-tab
  editor.
- Start/Stop OCR, Manual Start (inpaint), Export Project, and
  the pipeline now run real work and report busy/progress/status
  through the existing run-entity observations.
- `pending_project_command` is removed; the shell's only
  remaining editor command is the Settings dialog request,
  because the Root dialog layer is shell-owned.

Manual OCR remains outside this seam: `OcrRun` (#149) plans and
streams whole pages, so Manual Start in OCR mode reports the
unavailable build instead of pretending to run a selection.
