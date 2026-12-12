//! InpaintRun: the owned inpaint-run entity (issue #152,
//! plan sections 4.2, 6.1 and Phase 6).
//!
//! One inpaint run at a time per editor. A dispatch mints a
//! run id, snapshots everything the background work needs
//! (backend, radius, job payloads, neighbor paths - the
//! submit-time SettingsSnapshot still travels with the queue
//! job per ADR-0001 D7), and submits ONE EngineDispatch
//! threaded job per phase (issue #148): the producer thread
//! acquires the cached-or-fresh engine for the backend from
//! the shared pool, executes the phase's jobs with the
//! engine-pool exec helpers, and reports each finished unit
//! through the dispatch bridge as a UnitFinished outcome.
//!
//! The patch payloads themselves cannot ride EngineOutcome
//! (the pool envelope has no patch variant), so the producer
//! deposits each unit's patches into a run-owned buffer
//! BEFORE sending its UnitFinished notification; the owner
//! sink drains the buffer on delivery, in bridge FIFO order,
//! and commits each patch to the model (bounds + quad via
//! ProjectModel::add_inpaint_patch_with_bounds_and_quad) and
//! to the PageCache layer list (pixels) in one foreground
//! update per patch. A producer is sequential, so the buffer
//! only ever holds the units the foreground has not consumed
//! yet, and a cancelled run drops its buffer together with
//! the dispatch JobGuard: late pushes land in an orphaned
//! buffer and late sends fail on the dropped receiver.
//!
//! Backends and queues: the five legacy per-backend pending
//! queues (Telea, LaMa, AOT-GAN, ShiftMap, Harmonic) are typed
//! run state here (BackendQueues), plus the manual-selection
//! queue and the single background-stitch slot. An auto run
//! groups its jobs by backend into those queues and executes
//! the backends sequentially (one dispatch job per backend,
//! legacy queue weights via JobKind::Inpaint kinds); a manual
//! run drains the editor's accumulated marquee selections
//! (the caller consumes ProjectEditor::take_manual_selections
//! and hands the spans to build_manual_jobs); a background
//! run is one seam-anchored job across the neighboring pages.
//!
//! Stitching: auto and background jobs run through
//! engine-pool's run_auto_inpaint_job, which supplies seam
//! context from the neighbor pages and splits its patches
//! back per target page; the plan builders here own the
//! global-coordinate split/anchor maths (split_quad_global,
//! anchor_quad_global ports of the legacy app/inpaint.rs
//! helpers) so every job starts life in its owning page's
//! local pixels and its patches land in those coordinates.
//!
//! Failure and cancel semantics (legacy envelope parity):
//! a per-job failure is counted and recorded, its siblings
//! still commit, and the page is never touched by a failed
//! unit. An engine build (or feature-off) failure is
//! terminal for the run: status Failed, queues cleared, no
//! patch written. Cancel drops the JobGuard (dispatch flag
//! set, consumer cancelled, weight freed) and clears every
//! queue; already-committed patches stay committed, nothing
//! in flight can commit afterwards. Repaint replaces its
//! source patch only after the fresh patch commits, so a
//! cancelled or failed repaint keeps the old patch intact
//! (a deliberate hardening of the legacy delete-first order).
//!
//! Feature wiring: with the gpui crate's `inpaint` feature
//! the producer acquires real engines for all five backends;
//! without it (lean test-ui builds) the producer reports the
//! legacy "not available in this build" terminal failure and
//! the page stays untouched. No pipeline chaining here -
//! that is issue #154. Legacy Iced untouched.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::{App, Context, Entity, EventEmitter, RenderImage};
use image::RgbaImage;

use easyscanlate_engine_pool::{EngineOutcome, InpaintAutoJob, JobKind, OwnerId, QueuedJob};
use easyscanlate_model::{EntryId, ImageId, InpaintId, Project, Quad};
use easyscanlate_settings::{AutoInpaintModel, InpaintBackend, Settings};

use super::super::model::ProjectModel;
use super::super::page_cache::{PageCache, PageInpaintLayer};
use super::super::viewer::marquee::ManualSpan;
use crate::services::bridge::BridgeSender;
use crate::services::engine_dispatch::{EngineDispatch, JobGuard, OwnerRegistration};
use crate::settings_state::SettingsSnapshot;
use crate::shell::services::EngineHandle;

#[cfg(feature = "inpaint")]
use easyscanlate_engine_pool::{inpaint_pad_for, run_auto_inpaint_job};

/// All five backends, in the settings enum's declaration
/// order. BackendQueues::take_next scans in this order, and
/// the auto-backend selection tests pin every entry.
pub(crate) const ALL_BACKENDS: [InpaintBackend; 5] = [
    InpaintBackend::Telea,
    InpaintBackend::Lama,
    InpaintBackend::Aot,
    InpaintBackend::ShiftMap,
    InpaintBackend::Harmonic,
];

/// The auto-pipeline backend for an AutoInpaintModel setting
/// (legacy app/inpaint.rs dispatch_auto_solo mapping, kept
/// verbatim): the explicit models map 1:1 and Mixed routes
/// the whole run to Harmonic today (per-entry bg routing is
/// the pipeline issue's seam, #154).
pub(crate) fn auto_backend_for(model: AutoInpaintModel) -> InpaintBackend {
    match model {
        AutoInpaintModel::Telea => InpaintBackend::Telea,
        AutoInpaintModel::Harmonic => InpaintBackend::Harmonic,
        AutoInpaintModel::Lama => InpaintBackend::Lama,
        AutoInpaintModel::Aot => InpaintBackend::Aot,
        AutoInpaintModel::Mixed => InpaintBackend::Harmonic,
    }
}

/// The inpaint context radius from one settings snapshot
/// (legacy parse: default 5, minimum 1).
pub(crate) fn radius_of(settings: &Settings) -> i32 {
    settings.inpaint_radius.parse::<i32>().unwrap_or(5).max(1)
}

/// Vertical global offsets for a page stack: offsets[i] is
/// the global y of page i's top edge. Verbatim port of the
/// legacy helper (src/app/inpaint.rs).
pub(crate) fn inpaint_global_offsets(page_hs: &[f32]) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(page_hs.len());
    let mut cur = 0.0f32;
    for h in page_hs {
        offsets.push(cur);
        cur += h.max(0.0);
    }
    offsets
}

/// Split one entry quad owned by owner_idx across every page
/// its global bounds intersect, translating into each page's
/// local pixel space. Verbatim port of the legacy helper;
/// engine-pool stitching then supplies cross-seam context
/// for each resulting per-page job.
pub(crate) fn split_quad_global(
    quad: Quad,
    owner_idx: usize,
    page_ws: &[f32],
    page_hs: &[f32],
    offsets: &[f32],
) -> Vec<(usize, Quad)> {
    let n = page_ws.len().min(page_hs.len()).min(offsets.len());
    if owner_idx >= n {
        return Vec::new();
    }
    let [vx0, vy0, vx1, vy1] = quad.bounds();
    if !(vx0.is_finite() && vy0.is_finite() && vx1.is_finite() && vy1.is_finite()) {
        return Vec::new();
    }
    if vx1 <= vx0 || vy1 <= vy0 {
        return vec![(owner_idx, quad)];
    }
    let owner_g0 = offsets[owner_idx];
    let owner_w = page_ws[owner_idx];
    if owner_w <= 1.0 {
        return vec![(owner_idx, quad)];
    }
    let gy0 = owner_g0 + vy0;
    let gy1 = owner_g0 + vy1;
    let mut out = Vec::new();
    for (i, ((w, h), g0)) in page_ws.iter().zip(page_hs.iter()).zip(offsets.iter()).enumerate() {
        if i >= n {
            break;
        }
        let page_g0 = *g0;
        let page_g1 = page_g0 + h.max(0.0);
        let scale_x = if (owner_w - *w).abs() > 0.5 && *w > 1.0 {
            *w / owner_w
        } else {
            1.0
        };
        let gx0 = vx0 * scale_x;
        let gx1 = vx1 * scale_x;
        if gx1 <= 0.0 || gx0 >= *w || gy1 <= page_g0 || gy0 >= page_g1 {
            continue;
        }
        let dy = owner_g0 - page_g0;
        let mut q = quad;
        for p in &mut q.points {
            p[0] *= scale_x;
            p[1] += dy;
        }
        out.push((i, q));
    }
    out
}

/// Single-job anchor variant of split_quad_global: the one
/// page with the largest global y overlap, translated into
/// that page's local space (legacy background-stitch flow).
pub(crate) fn anchor_quad_global(
    quad: Quad,
    owner_idx: usize,
    page_ws: &[f32],
    page_hs: &[f32],
    offsets: &[f32],
) -> Option<(usize, Quad)> {
    let parts = split_quad_global(quad, owner_idx, page_ws, page_hs, offsets);
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return Some(parts.into_iter().next().unwrap());
    }
    let [_, vy0, _, vy1] = quad.bounds();
    let owner_g0 = offsets[owner_idx];
    let gy0 = owner_g0 + vy0;
    let gy1 = owner_g0 + vy1;
    let mut best: Option<(usize, Quad, f32)> = None;
    for (i, q) in parts {
        let page_g0 = offsets[i];
        let page_g1 = page_g0 + page_hs[i].max(0.0);
        let overlap = gy1.min(page_g1) - gy0.max(page_g0);
        if best.is_none_or(|(_, _, b)| overlap > b) {
            best = Some((i, q, overlap));
        }
    }
    best.map(|(i, q, _)| (i, q))
}

/// Previous/next page source paths for an auto job index
/// (seam context for run_auto_inpaint_job), from model order.
fn neighbor_paths(project: &Project, index: usize) -> (Option<String>, Option<String>) {
    let images = project.images();
    let prev = if index > 0 {
        images.get(index - 1).map(|m| m.path.clone())
    } else {
        None
    };
    let next = images.get(index + 1).map(|m| m.path.clone());
    (prev, next)
}

/// Build the auto-inpaint job list for a whole project:
/// every visible entry on every page, globally split so a
/// seam-straddling quad yields one job per intersected page
/// in that page's local pixels (legacy dispatch_auto_solo
/// collection, minus its style clearing, which the styling
/// working copy owns in the GPUI editor).
pub(crate) fn build_auto_jobs(project: &Project) -> Vec<InpaintAutoJob> {
    let images = project.images();
    let page_ws: Vec<f32> = images.iter().map(|m| m.width).collect();
    let page_hs: Vec<f32> = images.iter().map(|m| m.height).collect();
    let offsets = inpaint_global_offsets(&page_hs);
    let mut jobs = Vec::new();
    for (index, meta) in images.iter().enumerate() {
        let entries: Vec<_> = project.visible_for(meta.id).collect();
        for entry in entries {
            let vquad = project.view_quad(entry);
            for (page_idx, tquad) in split_quad_global(vquad, index, &page_ws, &page_hs, &offsets) {
                let Some(target) = images.get(page_idx) else {
                    continue;
                };
                if target.path.is_empty() {
                    continue;
                }
                jobs.push(InpaintAutoJob {
                    index: page_idx,
                    id: entry.id,
                    path: target.path.clone(),
                    quad: tquad,
                });
            }
        }
    }
    jobs
}

/// One manual selection, snapshotted at dispatch: the page
/// (position + stable id), its source path, the image-space
/// rect, and the view quads of entries intersecting it
/// (legacy handle_inpaint_selection data build).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ManualSelectionJob {
    pub(crate) index: usize,
    pub(crate) image_id: ImageId,
    pub(crate) path: String,
    pub(crate) rect: [f32; 4],
    pub(crate) quads: Vec<Quad>,
}

/// Build manual jobs from accumulated marquee spans (the
/// editor's take_manual_selections payload): spans with an
/// out-of-range page, an empty source path, or a degenerate
/// rect drop here exactly as at legacy intake; entry quads
/// are the view quads intersecting the rect.
pub(crate) fn build_manual_jobs(project: &Project, spans: &[ManualSpan]) -> Vec<ManualSelectionJob> {
    let mut jobs = Vec::new();
    for span in spans {
        let rect = [span.rect.x, span.rect.y, span.rect.width, span.rect.height];
        if rect[2] <= 0.0 || rect[3] <= 0.0 {
            continue;
        }
        let Some(meta) = project.images().get(span.page_index) else {
            continue;
        };
        if meta.path.is_empty() {
            continue;
        }
        let quads: Vec<Quad> = project
            .all_for(meta.id)
            .map(|e| project.view_quad(e))
            .filter(|q| q.intersects_rect(rect))
            .collect();
        jobs.push(ManualSelectionJob {
            index: span.page_index,
            image_id: meta.id,
            path: meta.path.clone(),
            rect,
            quads,
        });
    }
    jobs
}

/// One background-stitch dispatch: a single entry's quad
/// anchored to its max-overlap page (translated local), with
/// the neighbor paths the stitched exec pulls seam context
/// from. The styling panel's Inpaint Background flow.
#[derive(Debug, Clone)]
pub(crate) struct BackgroundStitchPlan {
    pub(crate) backend: InpaintBackend,
    pub(crate) job: InpaintAutoJob,
    pub(crate) prev_path: Option<String>,
    pub(crate) next_path: Option<String>,
}

/// Anchor one entry for background stitching (legacy
/// handle_style_inpaint_background reanchor): the entry must
/// belong to image_id, its view quad must be non-degenerate
/// and intersect some page, and the anchored page must have
/// a source path. None = nothing dispatchable.
pub(crate) fn build_background_plan(
    project: &Project,
    image_id: ImageId,
    entry_id: EntryId,
    backend: InpaintBackend,
) -> Option<BackgroundStitchPlan> {
    let entry = project.entry(entry_id)?;
    if entry.image_id != image_id {
        return None;
    }
    let owner_idx = project.images().iter().position(|m| m.id == image_id)?;
    let quad = project.view_quad(entry);
    let [x0, y0, x1, y1] = quad.bounds();
    if x1 - x0 <= 0.0 || y1 - y0 <= 0.0 {
        return None;
    }
    let page_ws: Vec<f32> = project.images().iter().map(|m| m.width).collect();
    let page_hs: Vec<f32> = project.images().iter().map(|m| m.height).collect();
    let offsets = inpaint_global_offsets(&page_hs);
    let (page_idx, tquad) = anchor_quad_global(quad, owner_idx, &page_ws, &page_hs, &offsets)?;
    let meta = project.images().get(page_idx)?;
    if meta.path.is_empty() {
        return None;
    }
    let (prev_path, next_path) = neighbor_paths(project, page_idx);
    Some(BackgroundStitchPlan {
        backend,
        job: InpaintAutoJob {
            index: page_idx,
            id: entry_id,
            path: meta.path.clone(),
            quad: tquad,
        },
        prev_path,
        next_path,
    })
}

/// The five typed per-backend pending queues (legacy
/// pending_auto_*_jobs fields, as run state): one slot per
/// backend holding its not-yet-dispatched auto jobs. An auto
/// run stores every backend group up front and takes them
/// in ALL_BACKENDS order, one dispatch phase each.
#[derive(Debug, Default)]
pub(crate) struct BackendQueues {
    telea: Option<Vec<InpaintAutoJob>>,
    lama: Option<Vec<InpaintAutoJob>>,
    aot: Option<Vec<InpaintAutoJob>>,
    shiftmap: Option<Vec<InpaintAutoJob>>,
    harmonic: Option<Vec<InpaintAutoJob>>,
}

impl BackendQueues {
    fn slot(&mut self, backend: InpaintBackend) -> &mut Option<Vec<InpaintAutoJob>> {
        match backend {
            InpaintBackend::Telea => &mut self.telea,
            InpaintBackend::Lama => &mut self.lama,
            InpaintBackend::Aot => &mut self.aot,
            InpaintBackend::ShiftMap => &mut self.shiftmap,
            InpaintBackend::Harmonic => &mut self.harmonic,
        }
    }

    /// Store one backend group, replacing any undispached
    /// group for it (a re-dispatch for the same backend
    /// supersedes the stale slot, legacy assignment parity).
    pub(crate) fn store(&mut self, backend: InpaintBackend, jobs: Vec<InpaintAutoJob>) {
        *self.slot(backend) = if jobs.is_empty() { None } else { Some(jobs) };
    }

    /// The next non-empty backend group, in ALL_BACKENDS
    /// order, taken out of its slot.
    pub(crate) fn take_next(&mut self) -> Option<(InpaintBackend, Vec<InpaintAutoJob>)> {
        for backend in ALL_BACKENDS {
            if let Some(jobs) = self.slot(backend).take() {
                return Some((backend, jobs));
            }
        }
        None
    }

    /// Jobs still waiting across all five slots.
    pub(crate) fn pending_count(&self) -> usize {
        [&self.telea, &self.lama, &self.aot, &self.shiftmap, &self.harmonic]
            .iter()
            .filter_map(|slot| slot.as_ref())
            .map(|jobs| jobs.len())
            .sum()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pending_count() == 0
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// One finished unit's failure, retained after the run for
/// display and retry (the entry/selection that did not land).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InpaintJobFailure {
    pub(crate) index: Option<usize>,
    pub(crate) image_id: Option<ImageId>,
    pub(crate) entry_id: Option<EntryId>,
    pub(crate) reason: String,
}

/// Which flavor a run is; drives phase launching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InpaintRunKind {
    Auto,
    Manual,
    Background,
}

/// Explicit run state. The previous outcome stays readable
/// after completion or failure; a new dispatch replaces it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum InpaintRunStatus {
    Idle,
    Running {
        run_id: u64,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        total: usize,
    },
    Completed {
        run_id: u64,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        applied: usize,
        total: usize,
        failed: usize,
    },
    Failed {
        run_id: u64,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

impl Default for InpaintRunStatus {
    fn default() -> Self {
        Self::Idle
    }
}

/// Semantic facts emitted by the run for owners that react
/// beyond redraws (status line, command policy).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum InpaintRunEvent {
    Started {
        run_id: u64,
        kind: InpaintRunKind,
        total: usize,
    },
    Finished {
        run_id: u64,
        kind: InpaintRunKind,
        applied: usize,
        total: usize,
        failed: usize,
    },
    Failed {
        run_id: u64,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        message: String,
    },
    Cancelled {
        run_id: u64,
    },
}

/// One committed patch in flight from producer to foreground:
/// the pixels plus the model coordinates they land in. The
/// image_id is resolved producer-side from the plan-time
/// page order, so a mid-run page reorder cannot misassign a
/// patch to the wrong page.
struct CommittedPatch {
    image_id: ImageId,
    image: RgbaImage,
    bounds: [f32; 4],
    quad: Option<Quad>,
}

/// One producer unit deposited in the run buffer before its
/// UnitFinished notification. Done is the terminal marker of
/// a phase: everything before it in the buffer is drained in
/// the same delivery when the consumer gets there first.
enum PatchItem {
    Patches(Vec<CommittedPatch>),
    JobFailed(InpaintJobFailure),
    Failed(String),
    Done,
}

/// The work one dispatch phase executes on its producer
/// thread. Auto phases carry the page-id table the exec
/// helper's target indices resolve through, plus each job's
/// neighbor paths (seam context).
enum PhaseWork {
    Auto {
        jobs: Vec<InpaintAutoJob>,
        image_ids: Vec<ImageId>,
        neighbors: HashMap<usize, (Option<String>, Option<String>)>,
    },
    Manual {
        jobs: Vec<ManualSelectionJob>,
    },
}

/// Deposit one item, then notify: the foreground consumer
/// may drain the buffer the moment the notification lands,
/// so the item must be visible first. Returns false when the
/// run was cancelled (receiver gone) and the producer must
/// stop.
fn push_item(
    buffer: &Arc<Mutex<Vec<PatchItem>>>,
    tx: &BridgeSender<EngineOutcome>,
    job: &QueuedJob,
    item: PatchItem,
) -> bool {
    buffer
        .lock()
        .expect("inpaint buffer mutex poisoned")
        .push(item);
    tx.send(EngineOutcome::UnitFinished {
        job_id: job.id,
        owner: job.owner,
        kind: job.kind,
    })
    .is_ok()
}

/// Cached-or-built engine for one backend (feature on):
/// the shared pool slot wins on a radius match, a miss builds
/// off-lock and caches back into the same slot every backend
/// shares between its auto and manual runs (legacy
/// shared_inpaint parity).
#[cfg(feature = "inpaint")]
fn acquire_engine(
    engines: &EngineHandle,
    backend: InpaintBackend,
    radius: i32,
) -> Result<easyscanlate_engine_pool::inpaint::Engine, String> {
    if let Some(cached) = engines.lock().shared_inpaint(backend, radius) {
        return Ok(cached);
    }
    let engine = easyscanlate_engine_pool::inpaint::Engine::build(backend, radius)?;
    engines.lock().set_shared_inpaint(backend, engine.clone());
    Ok(engine)
}

/// One dispatch phase on its producer thread: acquire the
/// engine, run each job (checking the cancel flag between
/// units), deposit results, and close with Done. A per-job
/// error becomes JobFailed and the loop continues; an engine
/// acquire failure is the terminal Failed item.
#[cfg(feature = "inpaint")]
fn produce(
    job: QueuedJob,
    _snapshot: SettingsSnapshot,
    tx: BridgeSender<EngineOutcome>,
    cancel: Arc<AtomicBool>,
    work: PhaseWork,
    engines: EngineHandle,
    backend: InpaintBackend,
    radius: i32,
    buffer: Arc<Mutex<Vec<PatchItem>>>,
) {
    let engine = match acquire_engine(&engines, backend, radius) {
        Ok(engine) => engine,
        Err(error) => {
            let _ = push_item(&buffer, &tx, &job, PatchItem::Failed(error));
            return;
        }
    };
    let pad = inpaint_pad_for(backend, radius);
    match work {
        PhaseWork::Auto {
            jobs,
            image_ids,
            neighbors,
        } => {
            for auto_job in &jobs {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let (prev, next) = neighbors
                    .get(&auto_job.index)
                    .cloned()
                    .unwrap_or((None, None));
                match run_auto_inpaint_job(&engine, auto_job, pad, prev.as_deref(), next.as_deref()) {
                    Ok(patches) => {
                        let mapped: Vec<CommittedPatch> = patches
                            .into_iter()
                            .filter_map(|(idx, image, bounds, quad)| {
                                image_ids.get(idx).map(|image_id| CommittedPatch {
                                    image_id: *image_id,
                                    image,
                                    bounds,
                                    quad,
                                })
                            })
                            .collect();
                        if !push_item(&buffer, &tx, &job, PatchItem::Patches(mapped)) {
                            break;
                        }
                    }
                    Err(reason) => {
                        let failure = InpaintJobFailure {
                            index: Some(auto_job.index),
                            image_id: image_ids.get(auto_job.index).copied(),
                            entry_id: Some(auto_job.id),
                            reason,
                        };
                        if !push_item(&buffer, &tx, &job, PatchItem::JobFailed(failure)) {
                            break;
                        }
                    }
                }
            }
        }
        PhaseWork::Manual { jobs } => {
            for sel in &jobs {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                match engine.run_blocking(&sel.path, sel.rect, &sel.quads) {
                    Ok(patches) => {
                        let mapped: Vec<CommittedPatch> = patches
                            .into_iter()
                            .map(|(image, bounds, quad)| CommittedPatch {
                                image_id: sel.image_id,
                                image,
                                bounds,
                                quad,
                            })
                            .collect();
                        if !push_item(&buffer, &tx, &job, PatchItem::Patches(mapped)) {
                            break;
                        }
                    }
                    Err(reason) => {
                        let failure = InpaintJobFailure {
                            index: Some(sel.index),
                            image_id: Some(sel.image_id),
                            entry_id: None,
                            reason,
                        };
                        if !push_item(&buffer, &tx, &job, PatchItem::JobFailed(failure)) {
                            break;
                        }
                    }
                }
            }
        }
    }
    let _ = push_item(&buffer, &tx, &job, PatchItem::Done);
}

/// Feature-off producer (lean builds): the legacy terminal
/// failure, page untouched. The shape matches the feature-on
/// producer exactly so dispatch/delivery code is shared.
#[cfg(not(feature = "inpaint"))]
fn produce(
    job: QueuedJob,
    _snapshot: SettingsSnapshot,
    tx: BridgeSender<EngineOutcome>,
    _cancel: Arc<AtomicBool>,
    _work: PhaseWork,
    _engines: EngineHandle,
    _backend: InpaintBackend,
    _radius: i32,
    buffer: Arc<Mutex<Vec<PatchItem>>>,
) {
    let _ = push_item(
        &buffer,
        &tx,
        &job,
        PatchItem::Failed("Inpaint is not available in this build.".to_string()),
    );
}

/// The inpaint-run entity owned by the project editor.
/// Data-only (no Render): the editor observes it for the
/// command policy and status, and drives it through the
/// start_* methods. The model and page-cache handles are
/// fixed at construction (both are the editor's shared
/// entities); the dispatch service attaches lazily on the
/// first start so editors built without services still
/// construct and report a clean failure instead of panicking.
pub(crate) struct InpaintRun {
    model: Entity<ProjectModel>,
    cache: Entity<PageCache>,
    owner: OwnerId,
    dispatch: Option<EngineDispatch>,
    registration: Option<OwnerRegistration>,
    run_id: u64,
    status: InpaintRunStatus,
    queues: BackendQueues,
    pending_manual: Option<Vec<ManualSelectionJob>>,
    pending_background: Option<BackgroundStitchPlan>,
    active_snapshot: Option<SettingsSnapshot>,
    active_buffer: Option<(u64, Arc<Mutex<Vec<PatchItem>>>)>,
    active_guard: Option<JobGuard>,
    repaint_replaces: Option<(ImageId, InpaintId, [f32; 4])>,
    applied: usize,
    failed: usize,
    #[cfg(test)]
    failures: Vec<InpaintJobFailure>,
}

impl InpaintRun {
    pub(crate) fn new(
        model: Entity<ProjectModel>,
        cache: Entity<PageCache>,
        owner: OwnerId,
    ) -> Self {
        Self {
            model,
            cache,
            owner,
            dispatch: None,
            registration: None,
            run_id: 0,
            status: InpaintRunStatus::Idle,
            queues: BackendQueues::default(),
            pending_manual: None,
            pending_background: None,
            active_snapshot: None,
            active_buffer: None,
            active_guard: None,
            repaint_replaces: None,
            applied: 0,
            failed: 0,
            #[cfg(test)]
            failures: Vec::new(),
        }
    }

    /// The current (or last) run id. Zero before the first
    /// dispatch; a completion is current only while the run
    /// is Running under this id.
    pub(crate) fn run_id(&self) -> u64 {
        self.run_id
    }

    pub(crate) fn status(&self) -> &InpaintRunStatus {
        &self.status
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status, InpaintRunStatus::Running { .. })
    }

    /// Patches committed by the current/last run.
    pub(crate) fn applied(&self) -> usize {
        self.applied
    }

    /// Units that failed in the current/last run.
    pub(crate) fn failed(&self) -> usize {
        self.failed
    }

    /// Per-unit failures of the current/last dispatch.
    /// Test-only: production reports failures as events.
    #[cfg(test)]
    pub(crate) fn failures(&self) -> &[InpaintJobFailure] {
        &self.failures
    }

    /// The typed pending queues (diagnostics and tests).
    pub(crate) fn queues(&self) -> &BackendQueues {
        &self.queues
    }

    fn mint_run_id(&mut self) -> u64 {
        self.run_id = self.run_id.wrapping_add(1);
        if self.run_id == 0 {
            self.run_id = 1;
        }
        self.run_id
    }

    /// Attach the shell dispatch service and register this
    /// run as its owner (once): outcomes for the run's jobs
    /// deliver through on_outcome. Re-attaching swaps the
    /// service clone but keeps the original registration.
    fn ensure_dispatch(&mut self, dispatch: &EngineDispatch, cx: &mut Context<Self>) {
        self.dispatch = Some(dispatch.clone());
        if self.registration.is_none() {
            let weak = cx.weak_entity();
            self.registration = Some(dispatch.register_owner(self.owner, weak, |run, outcome, cx| {
                run.on_outcome(outcome, cx)
            }));
        }
    }

    /// Record a dispatch that never started (no jobs, no
    /// dispatch attached, stale target). While a run is in
    /// flight this changes nothing.
    pub(crate) fn record_start_failure(
        &mut self,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if self.is_running() {
            return;
        }
        let run_id = self.run_id;
        #[cfg(test)]
        self.failures.clear();
        self.status = InpaintRunStatus::Failed {
            run_id,
            kind,
            backend,
            message: message.clone(),
        };
        cx.notify();
        cx.emit(InpaintRunEvent::Failed {
            run_id,
            kind,
            backend,
            message,
        });
    }

    fn begin(
        &mut self,
        kind: InpaintRunKind,
        backend: InpaintBackend,
        total: usize,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> u64 {
        let run_id = self.mint_run_id();
        self.applied = 0;
        self.failed = 0;
        #[cfg(test)]
        self.failures.clear();
        self.repaint_replaces = None;
        self.active_snapshot = Some(snapshot.clone());
        self.status = InpaintRunStatus::Running {
            run_id,
            kind,
            backend,
            total,
        };
        cx.notify();
        cx.emit(InpaintRunEvent::Started { run_id, kind, total });
        run_id
    }

    /// Begin an auto run from backend-grouped jobs. Returns
    /// the new run id, or None when a run is already in
    /// flight. Empty groups never occupy a queue slot.
    pub(crate) fn start_auto(
        &mut self,
        jobs_by_backend: Vec<(InpaintBackend, Vec<InpaintAutoJob>)>,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let total: usize = jobs_by_backend.iter().map(|(_, jobs)| jobs.len()).sum();
        if total == 0 {
            self.record_start_failure(
                InpaintRunKind::Auto,
                InpaintBackend::Harmonic,
                "No regions to inpaint.".to_string(),
                cx,
            );
            return None;
        }
        self.ensure_dispatch(dispatch, cx);
        self.queues.clear();
        let mut first_backend = InpaintBackend::Harmonic;
        let mut seen = false;
        for (backend, jobs) in jobs_by_backend {
            if !seen {
                first_backend = backend;
                seen = true;
            }
            self.queues.store(backend, jobs);
        }
        let run_id = self.begin(
            InpaintRunKind::Auto,
            first_backend,
            total,
            snapshot,
            cx,
        );
        self.launch_next_phase(cx);
        Some(run_id)
    }

    /// Begin an auto run for the whole project: jobs from
    /// build_auto_jobs, backend from the snapshot's
    /// auto_inpaint_model mapping.
    pub(crate) fn start_auto_from_model(
        &mut self,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let jobs = {
            let model = self.model.read(cx);
            build_auto_jobs(model.project())
        };
        let backend = auto_backend_for(snapshot.settings().auto_inpaint_model);
        self.start_auto(vec![(backend, jobs)], dispatch, snapshot, cx)
    }

    /// Begin a manual run over snapshotted selection jobs.
    /// Same busy contract as start_auto.
    pub(crate) fn start_manual(
        &mut self,
        jobs: Vec<ManualSelectionJob>,
        backend: InpaintBackend,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        if jobs.is_empty() {
            self.record_start_failure(
                InpaintRunKind::Manual,
                backend,
                "No valid selections.".to_string(),
                cx,
            );
            return None;
        }
        self.ensure_dispatch(dispatch, cx);
        let total = jobs.len();
        self.pending_manual = Some(jobs);
        let run_id = self.begin(InpaintRunKind::Manual, backend, total, snapshot, cx);
        self.launch_next_phase(cx);
        Some(run_id)
    }

    /// Begin a manual run from accumulated marquee spans:
    /// the caller drains ProjectEditor::take_manual_selections
    /// and hands the spans here; quads/paths resolve against
    /// the current model. The backend is the snapshot's
    /// manual inpaint tool backend.
    pub(crate) fn start_manual_from_spans(
        &mut self,
        spans: &[ManualSpan],
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let jobs = {
            let model = self.model.read(cx);
            build_manual_jobs(model.project(), spans)
        };
        let backend = snapshot.settings().inpaint_backend;
        self.start_manual(jobs, backend, dispatch, snapshot, cx)
    }

    /// Begin the single-job background stitch for one entry.
    pub(crate) fn start_background(
        &mut self,
        plan: BackgroundStitchPlan,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        self.ensure_dispatch(dispatch, cx);
        let backend = plan.backend;
        self.pending_background = Some(plan);
        let run_id = self.begin(InpaintRunKind::Background, backend, 1, snapshot, cx);
        self.launch_next_phase(cx);
        Some(run_id)
    }

    /// Begin a background stitch anchored from a selection:
    /// resolves the plan against the current model first.
    pub(crate) fn start_background_from_entry(
        &mut self,
        image_id: ImageId,
        entry_id: EntryId,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let backend = snapshot.settings().inpaint_backend;
        let plan = {
            let model = self.model.read(cx);
            build_background_plan(model.project(), image_id, entry_id, backend)
        };
        let Some(plan) = plan else {
            self.record_start_failure(
                InpaintRunKind::Background,
                backend,
                "Inpaint Background: box is outside all pages.".to_string(),
                cx,
            );
            return None;
        };
        self.start_background(plan, dispatch, snapshot, cx)
    }

    /// Cancel the in-flight run, if any: dropping the guard
    /// cancels the dispatch job (producer flag set, consumer
    /// dropped, weight freed), the buffer is orphaned, and
    /// every queue clears so nothing can launch or commit
    /// after this point. Committed patches stay committed.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.active_guard.take();
        self.active_buffer = None;
        self.queues.clear();
        self.pending_manual = None;
        self.pending_background = None;
        self.repaint_replaces = None;
        if let InpaintRunStatus::Running { run_id, .. } = self.status {
            self.status = InpaintRunStatus::Cancelled { run_id };
            cx.notify();
            cx.emit(InpaintRunEvent::Cancelled { run_id });
        }
    }

    fn running_parts(&self) -> Option<(u64, InpaintRunKind, InpaintBackend, usize)> {
        match self.status {
            InpaintRunStatus::Running {
                run_id,
                kind,
                backend,
                total,
            } => Some((run_id, kind, backend, total)),
            _ => None,
        }
    }

    /// Launch the next phase of the current run, or finish
    /// it when no phase remains. Auto phases take the next
    /// backend queue; manual/background runs are single-phase.
    fn launch_next_phase(&mut self, cx: &mut Context<Self>) {
        let Some((_run_id, kind, backend, _total)) = self.running_parts() else {
            return;
        };
        let Some(snapshot) = self.active_snapshot.clone() else {
            self.fail_run("Inpaint dispatch lost its settings snapshot.".to_string(), cx);
            return;
        };
        match kind {
            InpaintRunKind::Auto => {
                let Some((phase_backend, jobs)) = self.queues.take_next() else {
                    self.finish_run(cx);
                    return;
                };
                let work = {
                    let project = self.model.read(cx).project();
                    let image_ids: Vec<ImageId> =
                        project.images().iter().map(|m| m.id).collect();
                    let mut neighbors = HashMap::new();
                    for job in &jobs {
                        neighbors.entry(job.index).or_insert_with(|| {
                            neighbor_paths(project, job.index)
                        });
                    }
                    PhaseWork::Auto {
                        jobs,
                        image_ids,
                        neighbors,
                    }
                };
                if let InpaintRunStatus::Running { backend: b, .. } = &mut self.status {
                    *b = phase_backend;
                }
                self.submit_phase(phase_backend, work, &snapshot, cx);
            }
            InpaintRunKind::Manual => {
                let Some(jobs) = self.pending_manual.take() else {
                    self.finish_run(cx);
                    return;
                };
                self.submit_phase(backend, PhaseWork::Manual { jobs }, &snapshot, cx);
            }
            InpaintRunKind::Background => {
                let Some(plan) = self.pending_background.take() else {
                    self.finish_run(cx);
                    return;
                };
                let work = {
                    let project = self.model.read(cx).project();
                    let image_ids: Vec<ImageId> =
                        project.images().iter().map(|m| m.id).collect();
                    let mut neighbors = HashMap::new();
                    neighbors.insert(
                        plan.job.index,
                        (plan.prev_path.clone(), plan.next_path.clone()),
                    );
                    PhaseWork::Auto {
                        jobs: vec![plan.job],
                        image_ids,
                        neighbors,
                    }
                };
                self.submit_phase(plan.backend, work, &snapshot, cx);
            }
        }
    }

    /// Submit one phase to the dispatch service: a threaded
    /// job whose producer deposits patches into a fresh
    /// buffer and notifies per finished unit. The guard is
    /// kept in the run's task field - dropping it (cancel)
    /// cancels the phase.
    fn submit_phase(
        &mut self,
        backend: InpaintBackend,
        work: PhaseWork,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) {
        let Some(dispatch) = self.dispatch.clone() else {
            self.fail_run("Engine dispatch is not attached.".to_string(), cx);
            return;
        };
        let engines = dispatch.engines().clone();
        let radius = radius_of(snapshot.settings());
        let buffer: Arc<Mutex<Vec<PatchItem>>> = Arc::new(Mutex::new(Vec::new()));
        let producer_buffer = buffer.clone();
        let (job, guard) = dispatch.submit_threaded(
            cx,
            self.owner,
            JobKind::Inpaint(backend),
            snapshot.clone(),
            move |job, snap, tx, cancel| {
                produce(
                    job,
                    snap,
                    tx,
                    cancel,
                    work,
                    engines,
                    backend,
                    radius,
                    producer_buffer,
                )
            },
        );
        self.active_buffer = Some((job.id, buffer));
        self.active_guard = Some(guard);
    }

    /// Owner-sink delivery: drain the phase buffer for this
    /// job and commit. Outcomes for a cancelled, finished,
    /// or superseded job are dropped untouched (staleness).
    pub(crate) fn on_outcome(&mut self, outcome: EngineOutcome, cx: &mut Context<Self>) {
        let job_id = outcome.job_id();
        let buffer = match &self.active_buffer {
            Some((id, buffer)) if *id == job_id => buffer.clone(),
            _ => return,
        };
        let items: Vec<PatchItem> = {
            let mut guard = buffer.lock().expect("inpaint buffer mutex poisoned");
            std::mem::take(&mut *guard)
        };
        if items.is_empty() {
            return;
        }
        if !self.is_running() {
            return;
        }
        let mut terminal: Option<String> = None;
        let mut done = false;
        for item in items {
            match item {
                PatchItem::Patches(patches) => {
                    for patch in patches {
                        self.commit_patch(patch, cx);
                    }
                }
                PatchItem::JobFailed(_failure) => {
                    self.failed += 1;
                    #[cfg(test)]
                    self.failures.push(_failure);
                }
                PatchItem::Failed(message) => {
                    terminal = Some(message);
                }
                PatchItem::Done => {
                    done = true;
                }
            }
        }
        if let Some(message) = terminal {
            self.fail_run(message, cx);
            return;
        }
        if done {
            // The phase consumer stays alive until its channel
            // closes; retire the guard before launching the
            // next phase so its weight is already accounted by
            // the dispatch tail.
            self.active_guard.take();
            self.active_buffer = None;
            self.launch_next_phase(cx);
        } else if let Some((run_id, kind, backend, total)) = self.running_parts() {
            self.status = InpaintRunStatus::Running {
                run_id,
                kind,
                backend,
                total,
            };
            cx.notify();
        }
    }

    /// Commit one patch: pixels into the PageCache layer list
    /// first, then bounds+quad into the model (legacy commit
    /// order), one coherent foreground step per patch. A
    /// repaint's superseded patch is removed only now, after
    /// its replacement landed.
    fn commit_patch(&mut self, patch: CommittedPatch, cx: &mut Context<Self>) {
        let (width, height) = (patch.image.width(), patch.image.height());
        let buffer = crate::bgra::image_from_rgba(width, height, patch.image.into_raw())
            .unwrap_or_else(|| image::RgbaImage::new(width.max(1), height.max(1)));
        let layer = PageInpaintLayer::new(
            patch.bounds,
            patch.quad,
            Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
            width,
            height,
        );
        let image_id = patch.image_id;
        self.cache.update(cx, |cache, cx| {
            cache.append_inpaint_layer(image_id, layer, cx);
        });
        self.model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(
                image_id,
                patch.bounds,
                patch.quad,
                cx,
            );
        });
        self.applied += 1;
        if let Some((old_image, old_id, old_bounds)) = self.repaint_replaces
            && old_image == image_id
        {
            self.repaint_replaces = None;
            self.model.update(cx, |model, cx| {
                model.remove_inpaint_patch(old_id, cx);
            });
            self.cache.update(cx, |cache, cx| {
                cache.remove_inpaint_layer_by_bounds(old_image, old_bounds, cx);
            });
        }
    }

    /// Terminal failure: queues cleared, guard dropped, no
    /// patch from the failed unit was or will be written.
    /// Already-committed sibling patches stay (envelope).
    fn fail_run(&mut self, message: String, cx: &mut Context<Self>) {
        self.active_guard.take();
        self.active_buffer = None;
        self.queues.clear();
        self.pending_manual = None;
        self.pending_background = None;
        self.repaint_replaces = None;
        let (run_id, kind, backend) = match self.status {
            InpaintRunStatus::Running {
                run_id, kind, backend, ..
            } => (run_id, kind, backend),
            _ => (self.run_id, InpaintRunKind::Auto, InpaintBackend::Harmonic),
        };
        self.status = InpaintRunStatus::Failed {
            run_id,
            kind,
            backend,
            message: message.clone(),
        };
        cx.notify();
        cx.emit(InpaintRunEvent::Failed {
            run_id,
            kind,
            backend,
            message,
        });
    }

    fn finish_run(&mut self, cx: &mut Context<Self>) {
        self.active_buffer = None;
        self.repaint_replaces = None;
        let Some((run_id, kind, backend, total)) = self.running_parts() else {
            return;
        };
        let applied = self.applied;
        let failed = self.failed;
        self.status = InpaintRunStatus::Completed {
            run_id,
            kind,
            backend,
            applied,
            total,
            failed,
        };
        cx.notify();
        cx.emit(InpaintRunEvent::Finished {
            run_id,
            kind,
            applied,
            total,
            failed,
        });
    }

    /// The model patch at per-page ordinal (legacy layers
    /// panel addressing): nth patch in model order for the
    /// page. None when the ordinal is out of range.
    fn patch_at(&self, image_id: ImageId, ordinal: usize, cx: &App) -> Option<(InpaintId, [f32; 4])> {
        let project = self.model.read(cx).project();
        project
            .inpaint_patches()
            .iter()
            .filter(|p| p.image_id == image_id)
            .nth(ordinal)
            .map(|p| (p.id, p.bounds))
    }

    /// Delete one patch by per-page ordinal: model patch and
    /// cache layer go together (legacy handle_inpaint_delete
    /// parity, minus the tab-local selection bookkeeping the
    /// editor owns). False when nothing sat at that ordinal.
    pub(crate) fn delete_patch(
        &mut self,
        image_id: ImageId,
        ordinal: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((patch_id, _bounds)) = self.patch_at(image_id, ordinal, cx) else {
            return false;
        };
        self.model.update(cx, |model, cx| {
            model.remove_inpaint_patch(patch_id, cx);
        });
        self.cache.update(cx, |cache, cx| {
            cache.remove_inpaint_layer(image_id, ordinal, cx);
        });
        true
    }

    /// Repaint the patch at per-page ordinal: capture its
    /// bounds, build the single manual job over them, and
    /// replace the patch only when the fresh unit commits
    /// (cancel/failure keeps the original - see module docs).
    pub(crate) fn repaint_patch(
        &mut self,
        image_id: ImageId,
        ordinal: usize,
        dispatch: &EngineDispatch,
        snapshot: &SettingsSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let (patch_id, bounds) = self.patch_at(image_id, ordinal, cx)?;
        let job = {
            let model = self.model.read(cx);
            let project = model.project();
            let index = project.images().iter().position(|m| m.id == image_id)?;
            let meta = project.images().get(index)?;
            if meta.path.is_empty() {
                return None;
            }
            let quads: Vec<Quad> = project
                .all_for(image_id)
                .map(|e| project.view_quad(e))
                .filter(|q| q.intersects_rect(bounds))
                .collect();
            ManualSelectionJob {
                index,
                image_id,
                path: meta.path.clone(),
                rect: bounds,
                quads,
            }
        };
        let backend = snapshot.settings().inpaint_backend;
        let run_id = self.start_manual(vec![job], backend, dispatch, snapshot, cx)?;
        // No foreground poll happens between start returning
        // and this assignment, so the first commit cannot
        // precede the replacement registration.
        self.repaint_replaces = Some((image_id, patch_id, bounds));
        Some(run_id)
    }
}

impl EventEmitter<InpaintRunEvent> for InpaintRun {}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use easyscanlate_model::{EntrySource, NewEntry, Project};
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::*;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::viewer::marquee::PageRect;
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::shell::services::EngineHandle;

    fn quad(x: f32, y: f32, w: f32, h: f32) -> Quad {
        Quad {
            points: [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        }
    }

    #[test]
    fn global_offsets_stack_page_heights() {
        assert_eq!(inpaint_global_offsets(&[]), Vec::<f32>::new());
        assert_eq!(
            inpaint_global_offsets(&[100.0, 50.0, 25.0]),
            vec![0.0, 100.0, 150.0]
        );
        assert_eq!(inpaint_global_offsets(&[-10.0, 10.0]), vec![0.0, 0.0]);
    }

    #[test]
    fn split_quad_translates_across_the_seam() {
        let ws = [200.0, 200.0];
        let hs = [100.0, 100.0];
        let offsets = inpaint_global_offsets(&hs);
        // Quad straddling the seam: 20px on page 0, 30px worth
        // translated onto page 1 (local y -20..30).
        let parts = split_quad_global(quad(10.0, 80.0, 20.0, 50.0), 0, &ws, &hs, &offsets);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0, 0);
        assert_eq!(parts[0].1.bounds(), [10.0, 80.0, 30.0, 130.0]);
        assert_eq!(parts[1].0, 1);
        assert_eq!(parts[1].1.bounds(), [10.0, -20.0, 30.0, 30.0]);
        // Fully on page 0 stays one part; fully outside drops.
        let one = split_quad_global(quad(0.0, 0.0, 5.0, 5.0), 0, &ws, &hs, &offsets);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].0, 0);
        assert!(split_quad_global(quad(0.0, 500.0, 5.0, 5.0), 0, &ws, &hs, &offsets).is_empty());
        assert!(split_quad_global(quad(0.0, 0.0, 5.0, 5.0), 7, &ws, &hs, &offsets).is_empty());
    }

    #[test]
    fn anchor_picks_the_max_overlap_page() {
        let ws = [100.0, 100.0];
        let hs = [100.0, 100.0];
        let offsets = inpaint_global_offsets(&hs);
        // 20px on page 0, 30px on page 1: anchors to page 1.
        let anchored = anchor_quad_global(quad(0.0, 80.0, 10.0, 50.0), 0, &ws, &hs, &offsets)
            .expect("anchored");
        assert_eq!(anchored.0, 1);
        assert_eq!(anchored.1.bounds(), [0.0, -20.0, 10.0, 30.0]);
        // Mostly owned: anchors home.
        let home = anchor_quad_global(quad(0.0, 40.0, 10.0, 50.0), 0, &ws, &hs, &offsets)
            .expect("anchored");
        assert_eq!(home.0, 0);
    }

    #[test]
    fn auto_backend_selection_covers_every_model() {
        assert_eq!(auto_backend_for(AutoInpaintModel::Telea), InpaintBackend::Telea);
        assert_eq!(auto_backend_for(AutoInpaintModel::Harmonic), InpaintBackend::Harmonic);
        assert_eq!(auto_backend_for(AutoInpaintModel::Lama), InpaintBackend::Lama);
        assert_eq!(auto_backend_for(AutoInpaintModel::Aot), InpaintBackend::Aot);
        // Mixed routes the whole run to Harmonic (legacy parity).
        assert_eq!(auto_backend_for(AutoInpaintModel::Mixed), InpaintBackend::Harmonic);
        assert_eq!(ALL_BACKENDS.len(), 5);
    }

    #[test]
    fn radius_parsing_matches_legacy() {
        let settings = |raw: &str| Settings {
            inpaint_radius: raw.to_string(),
            ..Settings::default()
        };
        assert_eq!(radius_of(&settings("3")), 3);
        assert_eq!(radius_of(&settings("bogus")), 5);
        assert_eq!(radius_of(&settings("0")), 1);
        assert_eq!(radius_of(&settings("-2")), 1);
    }

    fn auto_job(index: usize) -> InpaintAutoJob {
        InpaintAutoJob {
            index,
            id: EntryId(1),
            path: "page.png".to_string(),
            quad: quad(0.0, 0.0, 5.0, 5.0),
        }
    }

    #[test]
    fn backend_queues_store_take_in_order_and_count() {
        let mut queues = BackendQueues::default();
        assert!(queues.is_empty());
        queues.store(InpaintBackend::Harmonic, vec![auto_job(0)]);
        queues.store(InpaintBackend::Telea, vec![auto_job(0), auto_job(1)]);
        queues.store(InpaintBackend::Lama, vec![]);
        assert_eq!(queues.pending_count(), 3);
        let (backend, jobs) = queues.take_next().expect("telea first");
        assert_eq!(backend, InpaintBackend::Telea);
        assert_eq!(jobs.len(), 2);
        let (backend, jobs) = queues.take_next().expect("harmonic next");
        assert_eq!(backend, InpaintBackend::Harmonic);
        assert_eq!(jobs.len(), 1);
        assert!(queues.take_next().is_none());
        assert!(queues.is_empty());
    }

    fn sample_project() -> (Project, ImageId, ImageId, EntryId) {
        let mut project = Project::new();
        let page0 = project.add_image("page0.png", 200.0, 100.0);
        let page1 = project.add_image("page1.png", 200.0, 100.0);
        project.append_ocr_for_image(
            page0,
            vec![NewEntry {
                source: EntrySource::AutoOcr,
                text: "bubble".to_string(),
                score: 0.9,
                quad: quad(10.0, 80.0, 20.0, 50.0),
            }],
            // append returns the count; ids read back below.
        );
        let entry_id = project
            .all_for(page0)
            .next()
            .expect("entry appended")
            .id;
        (project, page0, page1, entry_id)
    }

    #[test]
    fn build_auto_jobs_splits_seam_entries_per_page() {
        let (project, page0, _page1, entry_id) = sample_project();
        let jobs = build_auto_jobs(&project);
        assert_eq!(jobs.len(), 2, "one seam entry, two page jobs");
        assert_eq!(jobs[0].index, 0);
        assert_eq!(jobs[0].id, entry_id);
        assert_eq!(jobs[0].path, "page0.png");
        assert_eq!(jobs[1].index, 1);
        assert_eq!(jobs[1].path, "page1.png");
        assert_eq!(jobs[1].quad.bounds(), [10.0, -20.0, 30.0, 30.0]);
        let _ = page0;
    }

    #[test]
    fn build_manual_jobs_resolves_paths_quads_and_drops_junk() {
        let (project, page0, _page1, _entry_id) = sample_project();
        let spans = vec![
            ManualSpan {
                page_index: 0,
                rect: PageRect {
                    x: 0.0,
                    y: 70.0,
                    width: 50.0,
                    height: 40.0,
                },
            },
            ManualSpan {
                page_index: 9,
                rect: PageRect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
            },
            ManualSpan {
                page_index: 0,
                rect: PageRect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 10.0,
                },
            },
        ];
        let jobs = build_manual_jobs(&project, &spans);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].image_id, page0);
        assert_eq!(jobs[0].rect, [0.0, 70.0, 50.0, 40.0]);
        assert_eq!(jobs[0].quads.len(), 1, "the bubble quad intersects");
    }

    #[test]
    fn build_background_plan_anchors_and_rejects_stale_targets() {
        let (project, page0, page1, entry_id) = sample_project();
        let plan = build_background_plan(&project, page0, entry_id, InpaintBackend::Telea)
            .expect("plan");
        // Quad y 80..130: 20px page 0 vs 30px page 1, so the
        // single job anchors to page 1 in local pixels.
        assert_eq!(plan.job.index, 1);
        assert_eq!(plan.job.path, "page1.png");
        assert_eq!(plan.job.quad.bounds(), [10.0, -20.0, 30.0, 30.0]);
        assert_eq!(plan.prev_path.as_deref(), Some("page0.png"));
        assert_eq!(plan.next_path, None);
        let _ = page1;
        // Wrong owning page and unknown entry both refuse.
        assert!(build_background_plan(&project, page1, entry_id, InpaintBackend::Telea).is_none());
        assert!(
            build_background_plan(&project, page0, EntryId(999), InpaintBackend::Telea).is_none()
        );
    }

    fn snapshot() -> SettingsSnapshot {
        SettingsSnapshot::new(Settings::default())
    }

    fn dispatch() -> EngineDispatch {
        EngineDispatch::new(EngineHandle::new())
    }

    fn tiny_patch(image_id: ImageId, bounds: [f32; 4]) -> CommittedPatch {
        CommittedPatch {
            image_id,
            image: RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255])),
            bounds,
            quad: None,
        }
    }

    fn tiny_layer(bounds: [f32; 4]) -> PageInpaintLayer {
        PageInpaintLayer::new(
            bounds,
            None,
            Arc::new(RenderImage::new(vec![image::Frame::new(
                RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255])),
            )])),
            2,
            2,
        )
    }

    /// Model + cache + run with a hand-armed Running manual
    /// state and buffer, ready for synchronous on_outcome
    /// drives (no producer thread polling in tests).
    fn armed_run(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ProjectModel>,
        Entity<PageCache>,
        Entity<InpaintRun>,
        ImageId,
    ) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page0.png", 200.0, 100.0, cx)
        });
        let cache = cx.new(|_| PageCache::new());
        cache.update(cx, |cache, cx| {
            let images = model.read(cx).project().images().to_vec();
            cache.sync(&images);
        });
        let run = cx.new(|cx| {
            let mut run = InpaintRun::new(model.clone(), cache.clone(), OwnerId(42));
            run.status = InpaintRunStatus::Running {
                run_id: 7,
                kind: InpaintRunKind::Manual,
                backend: InpaintBackend::Telea,
                total: 2,
            };
            run.run_id = 7;
            run.active_snapshot = Some(snapshot());
            let buffer: Arc<Mutex<Vec<PatchItem>>> = Arc::new(Mutex::new(Vec::new()));
            run.active_buffer = Some((55, buffer));
            let _ = cx;
            run
        });
        (model, cache, run, image_id)
    }

    fn push_items(run: &Entity<InpaintRun>, cx: &mut TestAppContext, items: Vec<PatchItem>) {
        run.update(cx, |run, _cx| {
            let (_id, buffer) = run.active_buffer.as_ref().expect("armed buffer");
            buffer.lock().expect("buffer").extend(items);
        });
    }

    fn outcome(job_id: u64) -> EngineOutcome {
        EngineOutcome::UnitFinished {
            job_id,
            owner: OwnerId(42),
            kind: JobKind::Inpaint(InpaintBackend::Telea),
        }
    }

    #[gpui_kit::test]
    fn manual_commit_lands_in_model_and_cache_then_finishes(cx: &mut TestAppContext) {
        let (model, cache, run, image_id) = armed_run(cx);
        push_items(
            &run,
            cx,
            vec![
                PatchItem::Patches(vec![tiny_patch(image_id, [10.0, 10.0, 4.0, 4.0])]),
                PatchItem::Done,
            ],
        );
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));
        let patches = model.update(cx, |model, _cx| {
            model.project().inpaint_patches().to_vec()
        });
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].image_id, image_id);
        assert_eq!(patches[0].bounds, [10.0, 10.0, 4.0, 4.0]);
        let layers = cache.update(cx, |cache, _cx| {
            cache
                .get(image_id)
                .expect("page")
                .inpaint_layers()
                .len()
        });
        assert_eq!(layers, 1);
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Completed {
                run_id: 7,
                kind: InpaintRunKind::Manual,
                backend: InpaintBackend::Telea,
                applied: 1,
                total: 2,
                failed: 0,
            }
        );
    }

    #[gpui_kit::test]
    fn job_failure_keeps_sibling_success_and_the_page(cx: &mut TestAppContext) {
        let (model, _cache, run, _image_id) = armed_run(cx);
        push_items(
            &run,
            cx,
            vec![
                PatchItem::JobFailed(InpaintJobFailure {
                    index: Some(0),
                    image_id: None,
                    entry_id: None,
                    reason: "decode failed".to_string(),
                }),
                PatchItem::Patches(vec![tiny_patch(ImageId(0), [1.0, 2.0, 3.0, 4.0])]),
                PatchItem::Done,
            ],
        );
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].reason, "decode failed");
        assert_eq!(run.update(cx, |run, _cx| run.failed()), 1);
        assert_eq!(run.update(cx, |run, _cx| run.applied()), 1);
        // Only the successful unit wrote a patch.
        assert_eq!(
            model.update(cx, |model, _cx| model.project().inpaint_patches().len()),
            1
        );
    }

    #[gpui_kit::test]
    fn terminal_failure_writes_nothing_and_clears_queues(cx: &mut TestAppContext) {
        let (model, cache, run, image_id) = armed_run(cx);
        run.update(cx, |run, _cx| {
            run.queues.store(InpaintBackend::Lama, vec![auto_job(0)]);
        });
        push_items(
            &run,
            cx,
            vec![PatchItem::Failed("model file missing".to_string())],
        );
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));
        assert!(matches!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Failed { message, .. } if message == "model file missing"
        ));
        assert!(run.update(cx, |run, _cx| run.queues().is_empty()));
        assert_eq!(
            model.update(cx, |model, _cx| model.project().inpaint_patches().len()),
            0
        );
        assert_eq!(
            cache.update(cx, |cache, _cx| cache
                .get(image_id)
                .expect("page")
                .inpaint_layers()
                .len()),
            0
        );
    }

    #[gpui_kit::test]
    fn cancel_rejects_late_delivery(cx: &mut TestAppContext) {
        let (model, _cache, run, _image_id) = armed_run(cx);
        push_items(&run, cx, vec![PatchItem::Patches(vec![tiny_patch(ImageId(0), [0.0, 0.0, 2.0, 2.0])])]);
        run.update(cx, |run, cx| run.cancel(cx));
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            InpaintRunStatus::Cancelled { run_id: 7 }
        );
        // A late delivery after cancel touches nothing.
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));
        assert_eq!(
            model.update(cx, |model, _cx| model.project().inpaint_patches().len()),
            0
        );
    }

    #[gpui_kit::test]
    fn stale_job_outcome_is_ignored(cx: &mut TestAppContext) {
        let (model, _cache, run, _image_id) = armed_run(cx);
        push_items(&run, cx, vec![PatchItem::Patches(vec![tiny_patch(ImageId(0), [0.0, 0.0, 2.0, 2.0])])]);
        run.update(cx, |run, cx| run.on_outcome(outcome(999), cx));
        assert_eq!(
            model.update(cx, |model, _cx| model.project().inpaint_patches().len()),
            0
        );
        assert!(run.update(cx, |run, _cx| run.is_running()));
    }

    #[gpui_kit::test]
    fn delete_patch_removes_model_and_cache_together(cx: &mut TestAppContext) {
        let (model, cache, run, image_id) = armed_run(cx);
        model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(image_id, [1.0, 1.0, 2.0, 2.0], None, cx)
        });
        cache.update(cx, |cache, cx| {
            cache.append_inpaint_layer(
                image_id,
                PageInpaintLayer::new(
                    [1.0, 1.0, 2.0, 2.0],
                    None,
                    Arc::new(RenderImage::new(vec![image::Frame::new(
                        RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255])),
                    )])),
                    2,
                    2,
                ),
                cx,
            );
        });
        let deleted = run.update(cx, |run, cx| run.delete_patch(image_id, 0, cx));
        assert!(deleted);
        assert_eq!(
            model.update(cx, |model, _cx| model.project().inpaint_patches().len()),
            0
        );
        assert_eq!(
            cache.update(cx, |cache, _cx| cache
                .get(image_id)
                .expect("page")
                .inpaint_layers()
                .len()),
            0
        );
        assert!(!run.update(cx, |run, cx| run.delete_patch(image_id, 0, cx)));
    }

    /// Acceptance (#293): a repaint commit installs the fresh
    /// patch in the model and PageCache, then drops the
    /// superseded layer by its captured bounds - one coherent
    /// foreground step, leaving one patch and one layer with
    /// the fresh identity/coordinates.
    #[gpui_kit::test]
    fn repaint_commit_replaces_model_and_cache_together(cx: &mut TestAppContext) {
        let (model, cache, run, image_id) = armed_run(cx);
        let old_bounds = [1.0, 1.0, 2.0, 2.0];
        let old_id = model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(image_id, old_bounds, None, cx)
        });
        cache.update(cx, |cache, cx| {
            cache.append_inpaint_layer(image_id, tiny_layer(old_bounds), cx);
        });
        run.update(cx, |run, _cx| {
            run.repaint_replaces = Some((image_id, old_id, old_bounds));
        });

        let fresh_bounds = [4.0, 5.0, 6.0, 7.0];
        push_items(
            &run,
            cx,
            vec![
                PatchItem::Patches(vec![tiny_patch(image_id, fresh_bounds)]),
                PatchItem::Done,
            ],
        );
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));

        let patches = model.update(cx, |model, _cx| {
            model.project().inpaint_patches().to_vec()
        });
        assert_eq!(patches.len(), 1, "the superseded patch is gone");
        assert_ne!(patches[0].id, old_id, "the fresh patch has its own id");
        assert_eq!(patches[0].bounds, fresh_bounds);
        cache.update(cx, |cache, _cx| {
            let layers = cache.get(image_id).expect("page").inpaint_layers();
            assert_eq!(layers.len(), 1, "old layer replaced, not stacked");
            assert_eq!(layers[0].bounds(), fresh_bounds);
        });
        assert!(
            run.update(cx, |run, _cx| run.repaint_replaces.is_none()),
            "replacement registered once"
        );
    }

    /// Acceptance (#293): a cancelled or failed repaint keeps the
    /// original patch and its cached pixels (the module's
    /// replace-on-commit hardening over the legacy delete-first
    /// order).
    #[gpui_kit::test]
    fn failed_repaint_keeps_the_original_patch_and_layer(cx: &mut TestAppContext) {
        let (model, cache, run, image_id) = armed_run(cx);
        let old_bounds = [1.0, 1.0, 2.0, 2.0];
        let old_id = model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(image_id, old_bounds, None, cx)
        });
        cache.update(cx, |cache, cx| {
            cache.append_inpaint_layer(image_id, tiny_layer(old_bounds), cx);
        });
        run.update(cx, |run, _cx| {
            run.repaint_replaces = Some((image_id, old_id, old_bounds));
        });

        push_items(
            &run,
            cx,
            vec![PatchItem::Failed("model file missing".to_string())],
        );
        run.update(cx, |run, cx| run.on_outcome(outcome(55), cx));

        let patches = model.update(cx, |model, _cx| {
            model.project().inpaint_patches().to_vec()
        });
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].id, old_id, "the original keeps its identity");
        assert_eq!(patches[0].bounds, old_bounds);
        cache.update(cx, |cache, _cx| {
            let layers = cache.get(image_id).expect("page").inpaint_layers();
            assert_eq!(layers.len(), 1);
            assert_eq!(layers[0].bounds(), old_bounds);
        });
        assert!(run.update(cx, |run, _cx| run.repaint_replaces.is_none()));
    }

    /// Acceptance (#293): the run seam refuses repaint while
    /// another run owns it and when no patch sits at the
    /// ordinal, minting no new run either time.
    #[gpui_kit::test]
    fn repaint_requests_refuse_without_a_patch_or_while_busy(cx: &mut TestAppContext) {
        let (model, _cache, run, image_id) = armed_run(cx);
        let dispatch = dispatch();
        let snapshot = snapshot();
        assert_eq!(
            run.update(cx, |run, cx| run.repaint_patch(image_id, 0, &dispatch, &snapshot, cx)),
            None,
            "busy run rejects the repaint"
        );
        run.update(cx, |run, _cx| run.status = InpaintRunStatus::Idle);
        assert_eq!(
            run.update(cx, |run, cx| run.repaint_patch(image_id, 0, &dispatch, &snapshot, cx)),
            None,
            "no patch at the ordinal"
        );
        model.update(cx, |model, cx| {
            model.add_inpaint_patch_with_bounds_and_quad(
                image_id,
                [1.0, 1.0, 2.0, 2.0],
                None,
                cx,
            );
        });
        assert_eq!(
            run.update(cx, |run, cx| run.repaint_patch(image_id, 9, &dispatch, &snapshot, cx)),
            None,
            "out-of-range ordinal"
        );
        assert_eq!(run.update(cx, |run, _cx| run.run_id()), 7, "no run minted");
    }

    #[gpui_kit::test]
    fn start_auto_queues_all_backends_and_rejects_a_second_start(cx: &mut TestAppContext) {
        // Fresh idle run over a real dispatch service. The
        // producer thread runs concurrently but its deliveries
        // are never polled here (the #148 deterministic
        // pattern); assertions stay on synchronous start state.
        let run = cx.new(|cx| {
            let model = cx.new(|_| ProjectModel::new(Project::new()));
            let cache = cx.new(|_| PageCache::new());
            InpaintRun::new(model, cache, OwnerId(43))
        });
        let dispatch = dispatch();
        let started = run.update(cx, |run, cx| {
            run.start_auto(
                vec![
                    (InpaintBackend::Telea, vec![auto_job(0), auto_job(1)]),
                    (InpaintBackend::Harmonic, vec![auto_job(0)]),
                ],
                &dispatch,
                &snapshot(),
                cx,
            )
        });
        assert_eq!(started, Some(1));
        assert!(run.update(cx, |run, _cx| run.is_running()));
        assert!(
            run.update(cx, |run, _cx| run.queues().pending_count() >= 1),
            "one phase dispatched, the other backend still queued"
        );
        let second = run.update(cx, |run, cx| {
            run.start_manual(vec![], InpaintBackend::Telea, &dispatch, &snapshot(), cx)
        });
        assert_eq!(second, None, "busy run rejects a second dispatch");
        run.update(cx, |run, cx| run.cancel(cx));
    }

    #[cfg(feature = "inpaint")]
    fn temp_png(name: &str, size: u32, px: image::Rgba<u8>) -> std::path::PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-inpaint-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(name);
        image::RgbaImage::from_pixel(size, size, px)
            .save(&path)
            .expect("write png");
        path
    }

    /// Producer-direct stitch coverage (no GPUI polling): a
    /// Telea auto job whose quad crosses the page seam must
    /// deposit patches for BOTH target pages in the buffer.
    #[cfg(feature = "inpaint")]
    #[test]
    fn producer_stitches_auto_job_across_the_seam() {
        let page0 = temp_png("p0.png", 32, image::Rgba([255, 255, 255, 255]));
        let page1 = temp_png("p1.png", 32, image::Rgba([255, 255, 255, 255]));
        let buffer: Arc<Mutex<Vec<PatchItem>>> = Arc::new(Mutex::new(Vec::new()));
        let (tx, _rx) = crate::services::bridge::channel::<EngineOutcome>();
        let job = QueuedJob {
            id: 3,
            owner: OwnerId(9),
            kind: JobKind::Inpaint(InpaintBackend::Telea),
        };
        let images = vec![ImageId(1), ImageId(2)];
        let mut neighbors = HashMap::new();
        neighbors.insert(0, (None, Some(page1.to_string_lossy().into_owned())));
        produce(
            job.clone(),
            snapshot(),
            tx,
            Arc::new(AtomicBool::new(false)),
            PhaseWork::Auto {
                jobs: vec![InpaintAutoJob {
                    index: 0,
                    id: EntryId(5),
                    path: page0.to_string_lossy().into_owned(),
                    quad: quad(8.0, 24.0, 16.0, 16.0),
                }],
                image_ids: images.clone(),
                neighbors,
            },
            EngineHandle::new(),
            InpaintBackend::Telea,
            16,
            buffer.clone(),
        );
        let _ = job;
        let items = buffer.lock().expect("buffer").drain(..).collect::<Vec<_>>();
        let mut targets = Vec::new();
        let mut saw_done = false;
        for item in items {
            match item {
                PatchItem::Patches(patches) => {
                    for patch in &patches {
                        targets.push(patch.image_id);
                        assert!(patch.bounds[2] > 0.0 && patch.bounds[3] > 0.0);
                    }
                }
                PatchItem::Done => saw_done = true,
                PatchItem::JobFailed(f) => panic!("auto job failed: {}", f.reason),
                PatchItem::Failed(m) => panic!("producer failed: {m}"),
            }
        }
        assert!(saw_done);
        assert!(targets.contains(&images[0]), "page 0 patch lands");
        assert!(targets.contains(&images[1]), "seam patch lands on page 1");
    }

    /// Producer-direct manual coverage (no GPUI polling): a
    /// Telea manual run over a real PNG deposits its patch
    /// under the selection's page id.
    #[cfg(feature = "inpaint")]
    #[test]
    fn producer_runs_a_manual_selection() {
        let page = temp_png("m.png", 32, image::Rgba([0, 0, 0, 255]));
        let buffer: Arc<Mutex<Vec<PatchItem>>> = Arc::new(Mutex::new(Vec::new()));
        let (tx, _rx) = crate::services::bridge::channel::<EngineOutcome>();
        produce(
            QueuedJob {
                id: 4,
                owner: OwnerId(9),
                kind: JobKind::Inpaint(InpaintBackend::Telea),
            },
            snapshot(),
            tx,
            Arc::new(AtomicBool::new(false)),
            PhaseWork::Manual {
                jobs: vec![ManualSelectionJob {
                    index: 0,
                    image_id: ImageId(3),
                    path: page.to_string_lossy().into_owned(),
                    rect: [8.0, 8.0, 16.0, 16.0],
                    quads: vec![quad(8.0, 8.0, 16.0, 16.0)],
                }],
            },
            EngineHandle::new(),
            InpaintBackend::Telea,
            8,
            buffer.clone(),
        );
        let items = buffer.lock().expect("buffer").drain(..).collect::<Vec<_>>();
        let mut patched = false;
        for item in items {
            match item {
                PatchItem::Patches(patches) => {
                    assert_eq!(patches.len(), 1);
                    assert_eq!(patches[0].image_id, ImageId(3));
                    patched = true;
                }
                PatchItem::Done => {}
                PatchItem::JobFailed(f) => panic!("manual job failed: {}", f.reason),
                PatchItem::Failed(m) => panic!("producer failed: {m}"),
            }
        }
        assert!(patched, "manual patch deposited");
    }

    /// Feature-off producer: terminal failure, nothing in the
    /// page buffer but the failure (failure-corruption guard).
    #[cfg(not(feature = "inpaint"))]
    #[test]
    fn producer_without_feature_reports_unavailable() {
        let buffer: Arc<Mutex<Vec<PatchItem>>> = Arc::new(Mutex::new(Vec::new()));
        let (tx, _rx) = crate::services::bridge::channel::<EngineOutcome>();
        produce(
            QueuedJob {
                id: 5,
                owner: OwnerId(9),
                kind: JobKind::Inpaint(InpaintBackend::Telea),
            },
            snapshot(),
            tx,
            Arc::new(AtomicBool::new(false)),
            PhaseWork::Manual { jobs: vec![] },
            EngineHandle::new(),
            InpaintBackend::Telea,
            5,
            buffer.clone(),
        );
        let items = buffer.lock().expect("buffer").drain(..).collect::<Vec<_>>();
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], PatchItem::Failed(m) if m.contains("not available")));
    }
}