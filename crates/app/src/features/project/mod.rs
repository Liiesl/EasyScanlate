//! Project feature: the editor (plan section 3.2, module-first
//! inside the GPUI binary until a crate boundary pays off).
//!
//! P2-06 lands the data-only model entity here. P4-01 (#120)
//! adds the ProjectEditor skeleton: editor_view.rs owns the
//! editor entity, the placeholder Viewer panel and
//! the Dock factory/persistence seam; panels/ holds the
//! real panel bodies (Results P4-06, Layers P4-10,
//! Styling P4-08);
//! layout.rs owns the pure three-pane default arrangement
//! (legacy ratios). P4-02 (#121) adds the project lifecycle:
//! io owns open/save/save-as (mmtl.rs disk layer),
//! translation import/export (translation_io.rs,
//! issue #134), recents, dedup, and the
//! off-thread load/save tasks against the model;
//! project_settings.rs owns the title/series/target-profile
//! snapshot + apply step that persists through the next save.
//! P4-13 (#132) adds the basic page seam: page_cache.rs owns
//! the retained ImageId-keyed decoded tiers (the bounded
//! full tier, generation-guarded applies), and page_list.rs
//! owns the static Render column that observes the model
//! and decodes off-thread into it; the Viewer panel hosts
//! that list until the Phase 5 viewer replaces the body.
//! P5-01 (#135) upgrades page_cache.rs to the PageCache
//! entity (tiered decode scheduler, settle windows,
//! generation/revision staleness, bound-aware eviction;
//! policy adapter in decode_scheduler.rs) and page_list.rs
//! forwards model syncs and the visible range into it.
//! P5-02 (#136) adds viewer/: the ViewerElement skeleton
//! (request_layout/prepaint/paint) over retained
//! ViewerState, computing content width, tile rects, and
//! the visible range the Viewer panel forwards to the
//! cache; the panel hosts it in place of the static
//! PageList column while PageList keeps its sync seam.
//! Real panels, the viewer, and runs follow in their own
//! issues; they will depend on this module, never the reverse.
//! P4-12 (#131) adds edit_session.rs, the shared retained
//! panel edit session (open/commit/cancel with focus
//! transfer/restore) consumed first by the Results panel
//! (panels/results/edit.rs); see that module for the
//! contract.
//! P4-11 (#130) adds toolbar.rs (the vertical tool rail) and
//! panels/actions.rs (the actions bar) as RenderOnce surfaces
//! the editor mounts around the dock and feeds from snapshots;
//! see those modules. P4-14 (#133) adds translation.rs (the
//! project translation glue: batch/retranslate planning,
//! provider snapshots, coherent apply, offline listing
//! cache) and runs/translate.rs (the editor-owned
//! TranslateRun entity). P6-07 (#154) adds pipeline.rs
//! (the editor-owned PipelineRun chaining OCR/segment/
//! style/inpaint/export) and progress.rs (the legacy
//! pipeline weighting as a pure fn over run snapshots).
//! P6-09 (#250) adds engine_wiring.rs, the shell-to-editor
//! handoff (dispatch + settings entity + real producers) that
//! makes Start OCR, Manual Start and Export run real work.
//! P4-04 (#123) adds autosave.rs
//! (the legacy autosave delta write/check/recover port).
//! P8-17 (#299) adds dock_layout.rs, the per-project
//! DockAreaState snapshot store the editor debounces writes to
//! and restores from on open.

pub(crate) mod autosave;
pub(crate) mod color_library;
pub mod commands;
pub(crate) mod decode_scheduler;
pub(crate) mod dock_layout;
// P8 visual ED-03 (#376): the DockSkin wrapper whose chrome frames
// are bare so the aurora shows through the card gutters.
pub(crate) mod dock_skin;
pub(crate) mod edit_session;
pub(crate) mod editor_view;
// The shell-to-editor engine handoff (#250): dispatch, the
// settings entity, and the real stage producers a ProjectEditor
// needs to start runs.
pub(crate) mod engine_wiring;
pub(crate) mod fake;
pub(crate) mod io;
pub(crate) mod layout;
pub(crate) mod model;
pub mod page_cache;
pub(crate) mod page_list;
pub(crate) mod panels;
pub(crate) mod pipeline;
pub(crate) mod progress;
pub(crate) mod project_settings;
pub(crate) mod runs;
pub mod toolbar;
pub(crate) mod translation;
pub mod viewer;

// Re-exported as the feature boundary for the editor
// consumer arriving in later Phase 2/3 issues.
#[allow(unused_imports)]
pub(crate) use editor_view::ProjectEditor;
#[allow(unused_imports)]
pub(crate) use model::ProjectModel;
