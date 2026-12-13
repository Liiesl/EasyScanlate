//! Onboarding model downloads: per-model rows, owned download
//! tasks, and the producer-thread bridge (issue #118, plan
//! sections 6.1/8.5).
//!
//! Ownership: `ModelDownloads` is plain state owned by the
//! retained `OnboardingView`. Each started download is a
//! per-download owned GPUI `Task` (stored in `tasks` until the
//! next start/cancel for that model replaces it) plus a
//! producer thread. The producer thread runs the model-store
//! async download API (`ensure_model_with_sender`, consumed
//! read-only) on its own current-thread Tokio runtime and
//! forwards progress over a std mpsc channel; the view's
//! consumer task (mod.rs) polls that channel on a timer and
//! applies progress/outcome through the generation-guarded
//! methods here. This is the plan section 6.1 bridge
//! (thread -> std mpsc -> cx.spawn consumer) applied to the
//! legacy onboarding download/poll pair.
//!
//! Cancellation: cancelling a download sets the model's
//! `Arc<AtomicBool>` flag and bumps its generation. The
//! producer's select loop observes the flag, drops the
//! download future, and its runtime shutdown drops the
//! underlying fast-down tasks (.part/.fd sidecars survive for
//! resume, legacy parity). Dropping the consumer task stops
//! foreground polls; the generation bump rejects any late
//! outcome. Retry is a fresh `begin_download` (new generation,
//! new producer chain).
//!
//! Mandatory set (legacy parity): every available registered
//! model except the optional AOT inpaint model. In builds
//! without the `models` feature the list is empty, so the
//! wizard is immediately complete there (legacy stub parity).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui_kit::Task;

/// The optional model excluded from the mandatory first-run set
/// (legacy parity: AOT downloads lazily on first AOT use).
pub(crate) const OPTIONAL_MODEL_ID: &str = "aot-inpaint";

/// Consumer poll cadence while a download runs (legacy
/// onboarding poll subscription parity).
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Progress tuple forwarded by the model-store sender API:
/// (percent 0..=100, downloaded bytes, total bytes).
pub(crate) type DownloadProgressTuple = (f32, u64, u64);

/// Terminal outcome of one producer-thread download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DownloadOutcome {
    /// The model file landed in the models directory.
    Done,
    /// The download failed; payload is the readable error.
    Failed(String),
    /// The cancel flag stopped the download before completion.
    Cancelled,
}

/// One mandatory model's download state. Pure data: the view
/// renders rows from these and the manager applies transitions.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelDownloadRow {
    /// Stable model id (model-store registry id).
    pub(crate) id: String,
    /// Human description (registry copy).
    pub(crate) description: String,
    /// Current download state.
    pub(crate) status: DownloadStatus,
}

/// Per-model download state (legacy `ModelDownloadStatus`
/// parity, plus an explicit Cancelled state).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DownloadStatus {
    /// Not started yet.
    NotStarted,
    /// Download in flight with the latest progress sample.
    Downloading {
        /// Percent 0.0..=100.0.
        percent: f32,
        /// Bytes downloaded so far.
        downloaded: u64,
        /// Total bytes (0 while unknown).
        total: u64,
    },
    /// Present on disk / download finished.
    Done,
    /// Last attempt failed; payload is the readable error.
    Failed(String),
    /// User cancelled the in-flight attempt (.part kept).
    Cancelled,
}

impl DownloadStatus {
    /// Fraction complete for the row Progress bar (0..=1).
    pub(crate) fn fraction(&self) -> f32 {
        match self {
            Self::Done => 1.0,
            Self::Downloading { percent, .. } => (percent / 100.0).clamp(0.0, 1.0),
            Self::NotStarted | Self::Failed(_) | Self::Cancelled => 0.0,
        }
    }

    /// Row status text next to the Progress bar (legacy
    /// wording: percent plus MB sizes while downloading).
    pub(crate) fn label(&self) -> String {
        match self {
            Self::NotStarted => "Not started".to_string(),
            Self::Downloading {
                percent,
                downloaded,
                total,
            } => {
                if *total > 0 {
                    format!(
                        "{percent:.0}% ({:.1}/{:.1} MB)",
                        *downloaded as f64 / 1_000_000.0,
                        *total as f64 / 1_000_000.0
                    )
                } else if *downloaded > 0 {
                    format!("{percent:.0}% ({:.1} MB)", *downloaded as f64 / 1_000_000.0)
                } else {
                    format!("{percent:.0}%")
                }
            }
            Self::Done => "Ready".to_string(),
            Self::Failed(message) => format!("Failed: {message}"),
            Self::Cancelled => "Cancelled".to_string(),
        }
    }

    /// Whether a download is currently in flight.
    pub(crate) fn is_downloading(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }
}

/// Mandatory first-run rows from the model-store registry and
/// the models directory. Disk checks happen here (view
/// construction / explicit refresh), never per render.
#[cfg(feature = "models")]
fn mandatory_rows() -> Vec<ModelDownloadRow> {
    easyscanlate_models::MODELS
        .iter()
        .filter(|spec| spec.available && spec.id != OPTIONAL_MODEL_ID)
        .map(|spec| ModelDownloadRow {
            id: spec.id.to_string(),
            description: spec.description.to_string(),
            status: if easyscanlate_models::registry::is_downloaded_with_legacy(spec) {
                DownloadStatus::Done
            } else {
                DownloadStatus::NotStarted
            },
        })
        .collect()
}

/// No models feature: nothing is mandatory (legacy stub parity).
#[cfg(not(feature = "models"))]
fn mandatory_rows() -> Vec<ModelDownloadRow> {
    Vec::new()
}

/// Overall completion fraction across rows (legacy byte-weighted
/// algorithm): downloading rows weigh by their known totals,
/// done/not-started/failed rows weigh at the average known
/// total, falling back to a plain done count when no totals
/// are known yet. An empty list is complete (1.0).
pub(crate) fn overall_progress(rows: &[ModelDownloadRow]) -> f32 {
    if rows.is_empty() {
        return 1.0;
    }
    let mut known_totals: Vec<u64> = Vec::new();
    for row in rows {
        if let DownloadStatus::Downloading { total, .. } = row.status
            && total > 0
        {
            known_totals.push(total);
        }
    }
    if !known_totals.is_empty() {
        let avg_known = known_totals.iter().sum::<u64>() as f64 / known_totals.len() as f64;
        let mut sum_w: f64 = 0.0;
        let mut sum_pw: f64 = 0.0;
        for row in rows {
            let (weight, fraction) = match row.status {
                DownloadStatus::Done => (avg_known, 1.0),
                DownloadStatus::Downloading { percent, total, .. } => {
                    let weight = if total > 0 { total as f64 } else { avg_known };
                    (weight, (percent as f64 / 100.0).clamp(0.0, 1.0))
                }
                DownloadStatus::NotStarted
                | DownloadStatus::Failed(_)
                | DownloadStatus::Cancelled => (avg_known, 0.0),
            };
            sum_w += weight;
            sum_pw += weight * fraction;
        }
        if sum_w > 0.0 {
            return (sum_pw / sum_w) as f32;
        }
    }
    let done = rows
        .iter()
        .filter(|row| matches!(row.status, DownloadStatus::Done))
        .count() as f32;
    done / rows.len() as f32
}

/// Download state owned by the onboarding view: the rows plus,
/// per in-flight model, its generation, cancel flag, and owned
/// consumer task. Dropping a stored task cancels its consumer
/// poll loop (the producer thread observes the cancel flag).
pub(crate) struct ModelDownloads {
    rows: Vec<ModelDownloadRow>,
    generations: BTreeMap<String, u64>,
    cancel_flags: BTreeMap<String, Arc<AtomicBool>>,
    tasks: BTreeMap<String, Task<()>>,
}

impl ModelDownloads {
    /// Rows snapshot from disk at view construction.
    pub(crate) fn from_disk() -> Self {
        Self {
            rows: mandatory_rows(),
            generations: BTreeMap::new(),
            cancel_flags: BTreeMap::new(),
            tasks: BTreeMap::new(),
        }
    }

    /// The current rows in registry order.
    pub(crate) fn rows(&self) -> &[ModelDownloadRow] {
        &self.rows
    }

    /// Replace the rows wholesale (tests seed synthetic states
    /// here instead of touching the real models directory).
    #[cfg(test)]
    pub(crate) fn replace_rows(&mut self, rows: Vec<ModelDownloadRow>) {
        self.rows = rows;
        self.tasks.clear();
        self.cancel_flags.clear();
    }

    /// One row by stable model id.
    #[cfg(test)]
    pub(crate) fn row(&self, id: &str) -> Option<&ModelDownloadRow> {
        self.rows.iter().find(|row| row.id == id)
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut ModelDownloadRow> {
        self.rows.iter_mut().find(|row| row.id == id)
    }

    /// Whether every row is Done (vacuously true for an empty
    /// list, e.g. no-models builds).
    pub(crate) fn is_all_done(&self) -> bool {
        self.rows
            .iter()
            .all(|row| matches!(row.status, DownloadStatus::Done))
    }

    /// Whether any download is in flight.
    pub(crate) fn is_any_downloading(&self) -> bool {
        self.rows.iter().any(|row| row.status.is_downloading())
    }

    /// Whether any row failed (drives the Download-all label).
    pub(crate) fn has_failure(&self) -> bool {
        self.rows
            .iter()
            .any(|row| matches!(row.status, DownloadStatus::Failed(_)))
    }

    /// Overall completion fraction (see `overall_progress`).
    pub(crate) fn overall_progress(&self) -> f32 {
        overall_progress(&self.rows)
    }

    /// Current generation for a model (0 before its first start).
    pub(crate) fn generation(&self, id: &str) -> u64 {
        self.generations.get(id).copied().unwrap_or(0)
    }

    /// Begin one download attempt: mark the row Downloading at
    /// 0%, mint a fresh generation, and return it with the
    /// producer cancel flag. No-op (None) for unknown, Done, or
    /// already-downloading rows. The caller spawns the producer
    /// thread and the consumer task, then calls `store_task`.
    pub(crate) fn begin_download(&mut self, id: &str) -> Option<(u64, Arc<AtomicBool>)> {
        let row = self.row_mut(id)?;
        if matches!(
            row.status,
            DownloadStatus::Done | DownloadStatus::Downloading { .. }
        ) {
            return None;
        }
        row.status = DownloadStatus::Downloading {
            percent: 0.0,
            downloaded: 0,
            total: 0,
        };
        // Dropping the previous consumer task cancels its loop;
        // its producer (if any) was already flag-cancelled or
        // finished before a retry could begin.
        self.tasks.remove(id);
        let generation = self.generation(id).wrapping_add(1);
        self.generations.insert(id.to_string(), generation);
        let flag = Arc::new(AtomicBool::new(false));
        self.cancel_flags.insert(id.to_string(), flag.clone());
        Some((generation, flag))
    }

    /// Retain the consumer task for a started download.
    pub(crate) fn store_task(&mut self, id: &str, task: Task<()>) {
        self.tasks.insert(id.to_string(), task);
    }

    /// Apply one progress sample if it belongs to the current
    /// generation's in-flight attempt. Returns whether applied.
    pub(crate) fn apply_progress(
        &mut self,
        id: &str,
        generation: u64,
        percent: f32,
        downloaded: u64,
        total: u64,
    ) -> bool {
        if self.generation(id) != generation {
            return false;
        }
        let Some(row) = self.row_mut(id) else {
            return false;
        };
        if !row.status.is_downloading() {
            return false;
        }
        row.status = DownloadStatus::Downloading {
            percent: percent.clamp(0.0, 100.0),
            downloaded,
            total,
        };
        true
    }

    /// Apply a terminal outcome if it belongs to the current
    /// generation's in-flight attempt. A cancel already bumped
    /// the generation and set Cancelled, so late outcomes from
    /// the cancelled producer are rejected here.
    pub(crate) fn apply_outcome(
        &mut self,
        id: &str,
        generation: u64,
        outcome: DownloadOutcome,
    ) -> bool {
        if self.generation(id) != generation {
            return false;
        }
        let Some(row) = self.row_mut(id) else {
            return false;
        };
        if !row.status.is_downloading() {
            return false;
        }
        row.status = match outcome {
            DownloadOutcome::Done => DownloadStatus::Done,
            DownloadOutcome::Failed(message) => DownloadStatus::Failed(message),
            DownloadOutcome::Cancelled => DownloadStatus::Cancelled,
        };
        true
    }

    /// Cancel the in-flight download for one model: set its
    /// producer flag, bump the generation (late outcomes become
    /// stale), drop the consumer task, and mark the row
    /// Cancelled. Returns whether a download was cancelled.
    pub(crate) fn cancel(&mut self, id: &str) -> bool {
        let Some(row) = self.row_mut(id) else {
            return false;
        };
        if !row.status.is_downloading() {
            return false;
        }
        row.status = DownloadStatus::Cancelled;
        if let Some(flag) = self.cancel_flags.get(id) {
            flag.store(true, Ordering::SeqCst);
        }
        let generation = self.generation(id).wrapping_add(1);
        self.generations.insert(id.to_string(), generation);
        self.tasks.remove(id);
        true
    }
}

/// Spawn the producer thread for one download attempt and
/// return its progress/outcome receivers. The thread owns a
/// current-thread Tokio runtime running the model-store sender
/// download; the cancel flag drops that future (and, on
/// runtime shutdown, the underlying download tasks).
#[cfg(feature = "models")]
pub(crate) fn spawn_producer(
    id: &str,
    cancel: Arc<AtomicBool>,
) -> (
    mpsc::Receiver<DownloadProgressTuple>,
    mpsc::Receiver<DownloadOutcome>,
) {
    let (progress_tx, progress_rx) = mpsc::channel();
    let (outcome_tx, outcome_rx) = mpsc::channel();
    let id = id.to_string();
    std::thread::spawn(move || {
        let outcome = run_download(&id, progress_tx, cancel);
        let _ = outcome_tx.send(outcome);
    });
    (progress_rx, outcome_rx)
}

/// Producer body: one Tokio runtime, one selected download.
#[cfg(feature = "models")]
fn run_download(
    id: &str,
    progress_tx: mpsc::Sender<DownloadProgressTuple>,
    cancel: Arc<AtomicBool>,
) -> DownloadOutcome {
    let Some(spec) = easyscanlate_models::get_model(id) else {
        return DownloadOutcome::Failed(format!("unknown model: {id}"));
    };
    let spec = *spec;
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return DownloadOutcome::Failed(format!("download runtime failed: {error}"));
        }
    };
    runtime.block_on(async move {
        tokio::select! {
            result = easyscanlate_models::ensure_model_with_sender(&spec, progress_tx) => {
                match result {
                    Ok(_) => DownloadOutcome::Done,
                    Err(message) => DownloadOutcome::Failed(message),
                }
            }
            _ = wait_for_cancel(cancel) => DownloadOutcome::Cancelled,
        }
    })
}

/// Poll the cancel flag until set (the select partner above).
#[cfg(feature = "models")]
async fn wait_for_cancel(cancel: Arc<AtomicBool>) {
    loop {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// No models feature: no producer exists. Receivers are
/// immediately disconnected; the view never starts downloads
/// in this build (it marks rows failed-unavailable instead),
/// so this stub only keeps the signature compiling.
#[cfg(not(feature = "models"))]
pub(crate) fn spawn_producer(
    _id: &str,
    _cancel: Arc<AtomicBool>,
) -> (
    mpsc::Receiver<DownloadProgressTuple>,
    mpsc::Receiver<DownloadOutcome>,
) {
    let (progress_tx, progress_rx) = mpsc::channel();
    let (outcome_tx, outcome_rx) = mpsc::channel();
    drop(progress_tx);
    drop(outcome_tx);
    (progress_rx, outcome_rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, status: DownloadStatus) -> ModelDownloadRow {
        ModelDownloadRow {
            id: id.to_string(),
            description: format!("{id} description"),
            status,
        }
    }

    fn downloading(percent: f32, downloaded: u64, total: u64) -> DownloadStatus {
        DownloadStatus::Downloading {
            percent,
            downloaded,
            total,
        }
    }

    #[test]
    fn mandatory_set_excludes_optional_aot() {
        #[cfg(feature = "models")]
        {
            let rows = mandatory_rows();
            assert!(!rows.iter().any(|row| row.id == OPTIONAL_MODEL_ID));
            assert!(rows.len() > 1, "registry carries several mandatory models");
            assert!(
                rows.iter()
                    .all(|row| easyscanlate_models::get_model(&row.id).is_some())
            );
        }
        #[cfg(not(feature = "models"))]
        {
            assert!(mandatory_rows().is_empty());
        }
    }

    #[test]
    fn status_labels_and_fractions_match_legacy_wording() {
        assert_eq!(DownloadStatus::NotStarted.label(), "Not started");
        assert_eq!(DownloadStatus::Done.label(), "Ready");
        assert_eq!(
            DownloadStatus::Failed("boom".into()).label(),
            "Failed: boom"
        );
        assert_eq!(DownloadStatus::Cancelled.label(), "Cancelled");
        assert_eq!(
            downloading(50.0, 5_000_000, 10_000_000).label(),
            "50% (5.0/10.0 MB)"
        );
        assert_eq!(downloading(50.0, 5_000_000, 0).label(), "50% (5.0 MB)");
        assert_eq!(downloading(50.0, 0, 0).label(), "50%");
        assert_eq!(DownloadStatus::Done.fraction(), 1.0);
        assert_eq!(downloading(25.0, 0, 0).fraction(), 0.25);
        assert_eq!(DownloadStatus::Failed("x".into()).fraction(), 0.0);
    }

    #[test]
    fn overall_progress_empty_done_and_count_fallback() {
        assert_eq!(overall_progress(&[]), 1.0);
        let rows = vec![
            row("a", DownloadStatus::Done),
            row("b", DownloadStatus::NotStarted),
        ];
        assert_eq!(overall_progress(&rows), 0.5);
        let rows = vec![
            row("a", DownloadStatus::Done),
            row("b", DownloadStatus::Done),
        ];
        assert_eq!(overall_progress(&rows), 1.0);
    }

    #[test]
    fn overall_progress_weights_by_known_totals() {
        // One done row (weight = avg known total = 100) plus one
        // downloading row at 50% of 100: (100 + 50) / 200 = 0.75.
        let rows = vec![
            row("a", DownloadStatus::Done),
            row("b", downloading(50.0, 50, 100)),
        ];
        assert_eq!(overall_progress(&rows), 0.75);
    }

    #[test]
    fn begin_progress_outcome_and_generation_guards() {
        let mut downloads = ModelDownloads::from_disk();
        downloads.replace_rows(vec![row("a", DownloadStatus::NotStarted)]);
        assert!(!downloads.is_all_done());

        let (generation, _flag) = downloads.begin_download("a").expect("begin");
        assert!(matches!(
            downloads.row("a").unwrap().status,
            DownloadStatus::Downloading { percent: 0.0, .. }
        ));
        assert!(
            downloads.begin_download("a").is_none(),
            "already downloading"
        );

        // Stale-generation samples/outcomes are rejected.
        assert!(!downloads.apply_progress("a", generation + 1, 10.0, 1, 10));
        assert!(downloads.apply_progress("a", generation, 40.0, 4, 10));
        assert_eq!(downloads.row("a").unwrap().status, downloading(40.0, 4, 10));
        assert!(!downloads.apply_outcome("a", generation + 1, DownloadOutcome::Done));
        assert!(downloads.apply_outcome("a", generation, DownloadOutcome::Done));
        assert!(downloads.is_all_done());
        assert!(
            downloads.begin_download("a").is_none(),
            "done rows never restart"
        );
    }

    #[test]
    fn failure_then_retry_and_cancel_supersedes_late_outcomes() {
        let mut downloads = ModelDownloads::from_disk();
        downloads.replace_rows(vec![row("a", DownloadStatus::NotStarted)]);

        let (gen1, _flag1) = downloads.begin_download("a").expect("begin 1");
        assert!(downloads.apply_outcome("a", gen1, DownloadOutcome::Failed("boom".into())));
        assert_eq!(
            downloads.row("a").unwrap().status,
            DownloadStatus::Failed("boom".into())
        );
        assert!(downloads.has_failure());

        // Retry mints a new generation; the old outcome is stale.
        let (gen2, flag2) = downloads.begin_download("a").expect("retry");
        assert_ne!(gen1, gen2);
        assert!(!downloads.apply_outcome("a", gen1, DownloadOutcome::Done));

        // Cancel: flag set, row Cancelled, late outcome rejected.
        assert!(downloads.cancel("a"));
        assert!(flag2.load(Ordering::SeqCst), "producer flag must be set");
        assert_eq!(
            downloads.row("a").unwrap().status,
            DownloadStatus::Cancelled
        );
        assert!(!downloads.apply_outcome("a", gen2, DownloadOutcome::Done));
        assert!(!downloads.cancel("a"), "second cancel is a no-op");
    }
}
