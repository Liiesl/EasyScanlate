//! Velopack update flow: check, download, apply, and their
//! foreground state machine (issue #158, plan sections 4.1, 6.1,
//! 6.2; guide: docs/auto-update.md, docs/task.md).
//!
//! Ownership: the shell constructs the one UpdateFlow entity in
//! AppShell::new (plan section 4.1: updater fields live on the
//! shell plus an owned download Task) from the shell-owned
//! UpdaterHandle (#102, shell/services.rs). The flow owns every
//! transition; shell/update_dialog.rs renders the Root-hosted
//! popup from this state and the Advanced tab (#116) mirrors it
//! in its Updates card. Legacy parity is src/updater.rs plus
//! src/app/update.rs / boot.rs (read-only): a fresh Velopack
//! manager per call behind the handle, a blocking check gated
//! on the auto_check_updates setting with a 2 s startup delay,
//! progress as i16 percents over an mpsc channel, and apply
//! running apply_updates_and_restart off the UI thread.
//!
//! The pure machine (UpdateMachine) carries the generation
//! guards and popup-request rules so every transition is tested
//! without network access; the entity (UpdateFlow) only runs
//! the blocking handle calls on background executors / a
//! producer thread and lands outcomes back on the foreground
//! (task.md bridge: producer thread -> std mpsc -> cx.spawn
//! consumer polling on a 100 ms timer, the onboarding downloads
//! precedent). Dropping the stored Task cancels the consumer;
//! the generation bump additionally rejects any late outcome.
//! Velopack has no download-cancel API, so cancelling stops
//! observation: the producer thread may finish in the
//! background and its late outcome is discarded (documented in
//! cancel_download).
//!
//! Stub builds (no Velopack linked: not Windows, or the updates
//! feature off - exactly the #102 gate): the check is disabled,
//! views show "Updates are not available in this build.", and
//! no task ever spawns network work. Linux CI exercises this
//! path plus the pure machine.

use std::sync::mpsc;
use std::time::Duration;

use gpui_kit::*;

use crate::shell::services::{UpdateInfo, UpdaterHandle};

/// Startup auto-check delay (legacy boot.rs parity: the check
/// runs 2 s after launch so first paint never waits on it).
pub(crate) const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(2);

/// Download progress poll cadence while a download runs
/// (replaces the legacy 100 ms update poll subscription; plan
/// section 6.3).
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Status line in stub builds (legacy wording, shared with the
/// #116 Updates card).
pub(crate) const STATUS_DISABLED: &str = "Updates are not available in this build.";

/// Message stored when a download fails (the handle reports a
/// plain bool, so the phase wording lives here).
const DOWNLOAD_FAILED_MESSAGE: &str =
    "Download failed. Check your connection and try again.";

/// Message stored when apply fails.
const APPLY_FAILED_MESSAGE: &str =
    "Could not apply the update. Please try again.";

/// The update a successful check found, in display form: the
/// target version and the release notes, truncated for display
/// at extraction time (legacy ui dialog parity).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct UpdateDescriptor {
    /// Target version text (Velopack Version rendered; empty in
    /// stub builds, where no update ever exists).
    pub(crate) version: String,
    /// Release notes, truncated to 800 chars by short_notes;
    /// None when the release carried no notes.
    pub(crate) notes: Option<String>,
}

/// Truncate release notes so a card/dialog keeps its size
/// (ported from legacy ui/src/dialog/update.rs short_notes).
/// Gate: only the Velopack descriptor path reads it; stub
/// builds never produce notes, and the tests assert it (#291).
#[cfg(any(all(windows, feature = "updates"), test))]
pub(crate) fn short_notes(notes: &str) -> String {
    const MAX: usize = 800;
    let trimmed = notes.trim();
    if trimmed.len() <= MAX {
        return trimmed.to_string();
    }
    let mut end = MAX;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\u{2026}", trimmed[..end].trim_end())
}

/// Display descriptor for a check result. Real builds read the
/// Velopack fields the legacy state.rs read
/// (TargetFullRelease.Version / NotesMarkdown); stub builds
/// never produce an update, so the descriptor stays empty.
#[cfg(all(windows, feature = "updates"))]
pub(crate) fn descriptor_from_info(info: &UpdateInfo) -> UpdateDescriptor {
    let notes = info.TargetFullRelease.NotesMarkdown.clone();
    UpdateDescriptor {
        version: info.TargetFullRelease.Version.to_string(),
        notes: if notes.trim().is_empty() {
            None
        } else {
            Some(short_notes(&notes))
        },
    }
}

/// Stub descriptor: no Velopack, no update (see above).
#[cfg(not(all(windows, feature = "updates")))]
pub(crate) fn descriptor_from_info(_info: &UpdateInfo) -> UpdateDescriptor {
    UpdateDescriptor::default()
}

/// Clamp one Velopack progress sample (percent, -1..=100 per the
/// handle contract) to the display range 0..=100 (legacy poll
/// parity: clamp(0, 100)).
pub(crate) fn clamp_progress(raw: i16) -> u8 {
    raw.clamp(0, 100) as u8
}

/// Which trigger started a check: startup auto-checks may open
/// the popup; manual checks surface in the Updates card first
/// and open the popup only on request (legacy parity: the
/// popup never covers the open Settings window).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CheckSource {
    /// Startup check gated on auto_check_updates.
    #[default]
    Auto,
    /// Settings "Check for updates" button.
    Manual,
}

/// The phase a failure belongs to (retry routing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailurePhase {
    /// The release-source check failed (offline, bad metadata).
    Check,
    /// The download failed after a successful check.
    Download,
    /// Applying the downloaded update failed.
    Apply,
}

/// Outcome of one finished check, as landed by the entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    /// The feed has nothing newer.
    UpToDate,
    /// A newer release exists.
    Available(UpdateDescriptor),
    /// The check itself failed; payload is the readable error.
    /// Legacy collapsed this to None, but the GPUI flow must
    /// show offline/error states truthfully (issue acceptance),
    /// so the detailed handle result carries it.
    Failed(String),
}

/// Visible lifecycle of the update flow. Auto-update guide
/// starting set, narrowed to the legacy states: Idle, Checking,
/// UpToDate, Available, Downloading, ReadyToRestart, plus
/// Restarting (apply accepted) and Failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdatePhase {
    /// No check has run yet.
    Idle,
    /// A background check is in flight.
    Checking,
    /// The last check found no newer release.
    UpToDate,
    /// An update is downloaded-never-yet: ready to download.
    Available,
    /// Download in flight with the latest clamped percent.
    Downloading {
        /// Percent 0..=100.
        progress: u8,
    },
    /// Downloaded; restart applies it.
    ReadyToRestart,
    /// Apply was accepted; Velopack restarts the process. If
    /// the call returns, this terminal phase stays (the running
    /// code is still the old version until the restart lands).
    Restarting,
    /// The named phase failed; payload is the readable error.
    Failed {
        /// Which step failed.
        phase: FailurePhase,
        /// Human-readable failure (offline shows here).
        message: String,
    },
    /// This build links no updater (stub configuration).
    Disabled,
}

impl UpdatePhase {
    /// Whether a download is in flight.
    pub(crate) fn is_downloading(&self) -> bool {
        matches!(self, UpdatePhase::Downloading { .. })
    }

    /// The failure payload when this phase is Failed.
    pub(crate) fn failure(&self) -> Option<(FailurePhase, &str)> {
        match self {
            UpdatePhase::Failed { phase, message } => Some((*phase, message.as_str())),
            _ => None,
        }
    }
}

/// The pure update state machine: phase, pending descriptor,
/// generation, and popup-request flag. Every transition is a
/// method here so tests pin the rules without GPUI or network;
/// the entity below only feeds it outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateMachine {
    phase: UpdatePhase,
    descriptor: Option<UpdateDescriptor>,
    generation: u64,
    check_source: CheckSource,
    popup_requested: bool,
}

impl Default for UpdateMachine {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            descriptor: None,
            generation: 0,
            check_source: CheckSource::Auto,
            popup_requested: false,
        }
    }
}

impl UpdateMachine {
    /// Current visible phase.
    pub(crate) fn phase(&self) -> &UpdatePhase {
        &self.phase
    }

    /// The pending update descriptor, when a check found one
    /// (retained through download/apply failures so retry works).
    pub(crate) fn descriptor(&self) -> Option<&UpdateDescriptor> {
        self.descriptor.as_ref()
    }

    /// Current generation (staleness token).
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the shell should host the popup for this state.
    /// The shell additionally gates on close/autosave/onboarding
    /// precedence (update_dialog.rs).
    pub(crate) fn popup_requested(&self) -> bool {
        self.popup_requested
    }

    /// Status line for the Updates card / popup in a build
    /// where updates are enabled (enabled) or stubbed out.
    /// Legacy wording where the legacy UI had it.
    pub(crate) fn status_text(&self, enabled: bool) -> String {
        Self::status_text_for(&self.phase, enabled)
    }

    /// Status line for one phase (the single wording owner for
    /// the Updates card and the popup snapshot).
    pub(crate) fn status_text_for(phase: &UpdatePhase, enabled: bool) -> String {
        if !enabled {
            return STATUS_DISABLED.to_string();
        }
        match phase {
            UpdatePhase::Idle | UpdatePhase::Disabled => {
                "Checks GitHub for new releases.".to_string()
            }
            UpdatePhase::Checking => "Checking for updates\u{2026}".to_string(),
            UpdatePhase::UpToDate => "You're up to date.".to_string(),
            UpdatePhase::Available => "An update is available.".to_string(),
            UpdatePhase::Downloading { progress } => {
                format!("Downloading update {progress}% \u{2014} please don't close the app")
            }
            UpdatePhase::ReadyToRestart => "Update ready \u{2014} restart to apply.".to_string(),
            UpdatePhase::Restarting => "Restarting\u{2026}".to_string(),
            UpdatePhase::Failed { phase, message } => match phase {
                FailurePhase::Check => format!("Couldn't check for updates: {message}"),
                FailurePhase::Download => message.clone(),
                FailurePhase::Apply => message.clone(),
            },
        }
    }

    /// Begin a check. Returns the generation to tag the outcome
    /// with, or None when disabled (phase becomes Disabled), a
    /// download/apply is in flight, a check is already running,
    /// or an update is already downloaded and ready (legacy:
    /// a late check never interrupts the ready state).
    pub(crate) fn begin_check(
        &mut self,
        source: CheckSource,
        enabled: bool,
    ) -> Option<u64> {
        if !enabled {
            self.phase = UpdatePhase::Disabled;
            self.popup_requested = false;
            return None;
        }
        if matches!(
            self.phase,
            UpdatePhase::Checking
                | UpdatePhase::Downloading { .. }
                | UpdatePhase::Restarting
                | UpdatePhase::ReadyToRestart
        ) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.check_source = source;
        self.phase = UpdatePhase::Checking;
        Some(self.generation)
    }

    /// Land a finished check if it belongs to the current
    /// generation's in-flight check. Auto-check successes
    /// request the popup; manual successes wait for an explicit
    /// request (the Updates card shows availability first).
    /// A failed re-check retains any pending descriptor so the
    /// earlier update stays downloadable.
    pub(crate) fn finish_check(&mut self, generation: u64, outcome: CheckOutcome) -> bool {
        if generation != self.generation || self.phase != UpdatePhase::Checking {
            return false;
        }
        match outcome {
            CheckOutcome::UpToDate => {
                self.descriptor = None;
                self.phase = UpdatePhase::UpToDate;
                self.popup_requested = false;
            }
            CheckOutcome::Available(descriptor) => {
                self.descriptor = Some(descriptor);
                self.phase = UpdatePhase::Available;
                self.popup_requested = self.check_source == CheckSource::Auto;
            }
            CheckOutcome::Failed(message) => {
                self.phase = UpdatePhase::Failed {
                    phase: FailurePhase::Check,
                    message,
                };
                self.popup_requested = false;
            }
        }
        true
    }

    /// Begin a download from Available (or retry after a
    /// download failure). Returns the generation, or None from
    /// any other phase or without a descriptor.
    pub(crate) fn begin_download(&mut self) -> Option<u64> {
        let allowed = matches!(self.phase, UpdatePhase::Available)
            || matches!(
                &self.phase,
                UpdatePhase::Failed {
                    phase: FailurePhase::Download,
                    ..
                }
            );
        if !allowed || self.descriptor.is_none() {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = UpdatePhase::Downloading { progress: 0 };
        self.popup_requested = true;
        Some(self.generation)
    }

    /// Apply one progress sample to the current generation's
    /// download. Progress never completes the phase by itself:
    /// only the producer outcome does (a 100 sample is followed
    /// immediately by the outcome in practice).
    pub(crate) fn apply_progress(&mut self, generation: u64, raw: i16) -> bool {
        if generation != self.generation {
            return false;
        }
        if !matches!(self.phase, UpdatePhase::Downloading { .. }) {
            return false;
        }
        self.phase = UpdatePhase::Downloading {
            progress: clamp_progress(raw),
        };
        true
    }

    /// Land a download outcome for the current generation.
    /// Success requests the popup afresh (a ready-to-restart
    /// update is worth surfacing even if the user pressed Later
    /// mid-download); failure keeps the descriptor for retry.
    pub(crate) fn finish_download(&mut self, generation: u64, ok: bool) -> bool {
        if generation != self.generation
            || !matches!(self.phase, UpdatePhase::Downloading { .. })
        {
            return false;
        }
        if ok {
            self.phase = UpdatePhase::ReadyToRestart;
        } else {
            self.phase = UpdatePhase::Failed {
                phase: FailurePhase::Download,
                message: DOWNLOAD_FAILED_MESSAGE.to_string(),
            };
        }
        self.popup_requested = true;
        true
    }

    /// Begin apply from ReadyToRestart (or retry after an
    /// apply failure). Returns the generation, or None else.
    pub(crate) fn begin_apply(&mut self) -> Option<u64> {
        let allowed = matches!(self.phase, UpdatePhase::ReadyToRestart)
            || matches!(
                &self.phase,
                UpdatePhase::Failed {
                    phase: FailurePhase::Apply,
                    ..
                }
            );
        if !allowed {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = UpdatePhase::Restarting;
        self.popup_requested = true;
        Some(self.generation)
    }

    /// Land an apply outcome. Success is terminal Restarting
    /// (Velopack restarts the process; see UpdatePhase docs);
    /// failure keeps the descriptor so Restart retries.
    pub(crate) fn finish_apply(&mut self, generation: u64, ok: bool) -> bool {
        if generation != self.generation || self.phase != UpdatePhase::Restarting {
            return false;
        }
        if !ok {
            self.phase = UpdatePhase::Failed {
                phase: FailurePhase::Apply,
                message: APPLY_FAILED_MESSAGE.to_string(),
            };
            self.popup_requested = true;
        }
        true
    }

    /// Cancel the in-flight download: back to Available with
    /// the descriptor retained, generation bumped so the
    /// producer's late outcome is stale.
    pub(crate) fn cancel_download(&mut self) -> bool {
        if !matches!(self.phase, UpdatePhase::Downloading { .. }) {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = UpdatePhase::Available;
        self.popup_requested = true;
        true
    }

    /// Hide the popup without losing the update (legacy Later:
    /// the update stays offered in Settings).
    pub(crate) fn dismiss_popup(&mut self) {
        self.popup_requested = false;
    }

    /// Clear the offered update from the Settings card (legacy
    /// handle_dismiss when no popup is showing): back to Idle
    /// with no descriptor, so a later Download cannot start
    /// without a fresh check. Available and ReadyToRestart both
    /// qualify, matching the legacy card's Dismiss/Later pair.
    pub(crate) fn dismiss_available(&mut self) -> bool {
        if !matches!(
            self.phase,
            UpdatePhase::Available | UpdatePhase::ReadyToRestart
        ) {
            return false;
        }
        self.descriptor = None;
        self.popup_requested = false;
        self.phase = UpdatePhase::Idle;
        true
    }

    /// Ask the shell to host the popup (Updates card Download
    /// button). Only phases with something to show qualify.
    pub(crate) fn request_popup(&mut self) -> bool {
        let qualifies = matches!(
            self.phase,
            UpdatePhase::Available
                | UpdatePhase::Downloading { .. }
                | UpdatePhase::ReadyToRestart
        ) || matches!(
            &self.phase,
            UpdatePhase::Failed {
                phase: FailurePhase::Download | FailurePhase::Apply,
                ..
            }
        );
        if qualifies {
            self.popup_requested = true;
        }
        qualifies
    }
}

/// Retained update-flow entity (shell-owned, plan section 4.1):
/// the machine, the pending Velopack descriptor the download /
/// apply calls need, and the one owned foreground Task for the
/// in-flight check, download consumer, or apply. Observers (the
/// shell, the Advanced tab) re-render on every machine change.
pub(crate) struct UpdateFlow {
    updater: UpdaterHandle,
    machine: UpdateMachine,
    pending_info: Option<UpdateInfo>,
    current_version: SharedString,
    task: Option<Task<()>>,
}

impl UpdateFlow {
    /// Create the flow from the shell-owned updater handle.
    /// The current version is read once here (the handle reads
    /// it synchronously without network, as the #116 tab did).
    pub(crate) fn new(updater: UpdaterHandle) -> Self {
        let current_version = SharedString::from(updater.current_version());
        Self {
            updater,
            machine: UpdateMachine::default(),
            pending_info: None,
            current_version,
            task: None,
        }
    }

    /// The pure machine behind this flow (read-only snapshot
    /// source for views).
    pub(crate) fn machine(&self) -> &UpdateMachine {
        &self.machine
    }

    /// Current visible phase.
    pub(crate) fn phase(&self) -> &UpdatePhase {
        self.machine.phase()
    }

    /// The pending update descriptor, when one exists.
    pub(crate) fn descriptor(&self) -> Option<&UpdateDescriptor> {
        self.machine.descriptor()
    }

    /// Whether the shell should host the popup now.
    pub(crate) fn popup_requested(&self) -> bool {
        self.machine.popup_requested()
    }

    /// Whether this build links the real updater.
    pub(crate) fn is_enabled(&self) -> bool {
        self.updater.is_enabled()
    }

    /// Running app version, as displayed by the legacy popup /
    /// Updates card.
    pub(crate) fn current_version(&self) -> &SharedString {
        &self.current_version
    }

    /// Startup auto-check (legacy boot parity): after the 2 s
    /// delay, one blocking check on the background executor.
    /// The shell calls this once at construction when the
    /// persisted auto_check_updates setting is on. Returns
    /// whether a check was scheduled. Failures land as a
    /// visible Failed state; startup never blocks on them.
    pub(crate) fn start_auto_check(&mut self, cx: &mut Context<Self>) -> bool {
        self.start_check_inner(CheckSource::Auto, Some(STARTUP_CHECK_DELAY), cx)
    }

    /// Manual check (Updates card): no delay, same landing.
    /// Returns whether a check was started.
    pub(crate) fn start_check(&mut self, cx: &mut Context<Self>) -> bool {
        self.start_check_inner(CheckSource::Manual, None, cx)
    }

    fn start_check_inner(
        &mut self,
        source: CheckSource,
        delay: Option<Duration>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(generation) = self.machine.begin_check(source, self.updater.is_enabled())
        else {
            if !self.updater.is_enabled() {
                cx.notify();
            }
            return false;
        };
        // Dropping any previous handle cancels its consumer;
        // begin_check only succeeds from a non-busy phase, so
        // the previous operation already landed.
        self.task = None;
        let updater = self.updater;
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            let result = cx
                .background_spawn(async move { updater.check_for_updates_detailed() })
                .await;
            let _ = this.update(cx, |flow, cx| flow.finish_check_outcome(generation, result, cx));
        }));
        cx.notify();
        true
    }

    /// Foreground landing for a finished background check:
    /// retain the Velopack info for download/apply, then feed
    /// the machine the matching outcome.
    fn finish_check_outcome(
        &mut self,
        generation: u64,
        result: Result<Option<UpdateInfo>, String>,
        cx: &mut Context<Self>,
    ) {
        self.task = None;
        let outcome = match result {
            Ok(Some(info)) => {
                let descriptor = descriptor_from_info(&info);
                self.pending_info = Some(info);
                CheckOutcome::Available(descriptor)
            }
            Ok(None) => {
                self.pending_info = None;
                CheckOutcome::UpToDate
            }
            // A failed re-check keeps any pending info: the
            // machine retains the descriptor the same way.
            Err(error) => CheckOutcome::Failed(error),
        };
        self.machine.finish_check(generation, outcome);
        cx.notify();
    }

    /// Start (or retry) the download of the pending update.
    /// Returns whether a download was started. In tests no
    /// producer thread spawns (the onboarding precedent): the
    /// machine still enters Downloading so cancel/progress
    /// state tests stay deterministic without threads.
    pub(crate) fn start_download(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(generation) = self.machine.begin_download() else {
            return false;
        };
        let Some(info) = self.pending_info.clone() else {
            // Available without Velopack info can only happen
            // from a seeded test state on a real build; fail
            // visibly instead of pretending to download.
            self.machine.finish_download(generation, false);
            cx.notify();
            return true;
        };
        // Test builds return before the producer spawn below.
        let _ = &info;
        #[cfg(test)]
        {
            cx.notify();
            return true;
        }
        #[cfg(not(test))]
        {
            use std::sync::mpsc::TryRecvError;
            let (progress_tx, progress_rx) = mpsc::channel::<i16>();
            let (outcome_tx, outcome_rx) = mpsc::channel::<bool>();
            let updater = self.updater;
            // Producer thread: the blocking Velopack download
            // with its i16 progress channel (legacy bridge,
            // plan section 6.1). The outcome rides a second
            // channel so the consumer copes with a producer
            // that dies without reporting.
            std::thread::spawn(move || {
                let ok = updater.download_updates(&info, progress_tx);
                let _ = outcome_tx.send(ok);
            });
            self.task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL_INTERVAL).await;
                    let mut latest: Option<i16> = None;
                    while let Ok(sample) = progress_rx.try_recv() {
                        latest = Some(sample);
                    }
                    let outcome = match outcome_rx.try_recv() {
                        Ok(ok) => Some(ok),
                        Err(TryRecvError::Disconnected) => Some(false),
                        Err(TryRecvError::Empty) => None,
                    };
                    let is_terminal = outcome.is_some();
                    let updated = this.update(cx, |flow, cx| {
                        if let Some(raw) = latest {
                            flow.machine.apply_progress(generation, raw);
                        }
                        if let Some(ok) = outcome {
                            flow.finish_download_outcome(generation, ok, cx);
                            return;
                        }
                        cx.notify();
                    });
                    if updated.is_err() || is_terminal {
                        break;
                    }
                }
            }));
            cx.notify();
            true
        }
    }

    /// Foreground landing for a finished download.
    fn finish_download_outcome(&mut self, generation: u64, ok: bool, cx: &mut Context<Self>) {
        self.task = None;
        self.machine.finish_download(generation, ok);
        cx.notify();
    }

    /// Cancel the in-flight download observation: the consumer
    /// task drops and the generation bump rejects the producer
    /// outcome when it lands. Velopack's blocking download has
    /// no cancel hook, so the detached producer thread may run
    /// to completion in the background (its progress sends fail
    /// silently once the receiver drops); the update stays
    /// Available and a retry starts a fresh download.
    pub(crate) fn cancel_download(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.machine.cancel_download() {
            return false;
        }
        self.task = None;
        cx.notify();
        true
    }

    /// Apply the downloaded update and restart into it
    /// (legacy: off-thread so the button never freezes the UI
    /// while Velopack finalizes). Returns whether apply was
    /// started. In tests the apply call is skipped (onboarding
    /// precedent) and the flow stays Restarting.
    pub(crate) fn start_apply(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(generation) = self.machine.begin_apply() else {
            return false;
        };
        let Some(info) = self.pending_info.clone() else {
            self.machine.finish_apply(generation, false);
            cx.notify();
            return true;
        };
        // Test builds return before the apply spawn below.
        let _ = &info;
        #[cfg(test)]
        {
            cx.notify();
            return true;
        }
        #[cfg(not(test))]
        {
            let updater = self.updater;
            self.task = Some(cx.spawn(async move |this, cx| {
                let ok = cx
                    .background_spawn(async move { updater.apply_updates(&info) })
                    .await;
                let _ = this.update(cx, |flow, cx| flow.finish_apply_outcome(generation, ok, cx));
            }));
            cx.notify();
            true
        }
    }

    /// Foreground landing for a finished apply attempt.
    fn finish_apply_outcome(&mut self, generation: u64, ok: bool, cx: &mut Context<Self>) {
        self.task = None;
        self.machine.finish_apply(generation, ok);
        cx.notify();
    }

    /// Retry whatever failed, routed by failure phase:
    /// check failures re-check, download failures re-download,
    /// apply failures re-apply. Returns whether a retry began.
    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) -> bool {
        match self.machine.phase().failure() {
            Some((FailurePhase::Check, _)) => self.start_check(cx),
            Some((FailurePhase::Download, _)) => self.start_download(cx),
            Some((FailurePhase::Apply, _)) => self.start_apply(cx),
            None => false,
        }
    }

    /// Later: hide the popup, keep the update (legacy parity).
    pub(crate) fn dismiss_popup(&mut self, cx: &mut Context<Self>) {
        self.machine.dismiss_popup();
        cx.notify();
    }

    /// Settings card Dismiss/Later without a popup showing:
    /// clear the offer and its Velopack payload (legacy
    /// handle_dismiss parity). Returns whether anything was
    /// cleared.
    pub(crate) fn dismiss_available(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.machine.dismiss_available() {
            return false;
        }
        self.pending_info = None;
        cx.notify();
        true
    }

    /// Ask the shell to host the popup (see machine).
    pub(crate) fn request_popup(&mut self, cx: &mut Context<Self>) -> bool {
        let requested = self.machine.request_popup();
        if requested {
            cx.notify();
        }
        requested
    }

    /// Seed an Available state for dialog/flow tests (no
    /// network, no Velopack info on real builds). The pending
    /// info exists only where the stub UpdateInfo can be
    /// constructed; the download then follows the test paths
    /// above (Downloading with no producer).
    #[cfg(test)]
    pub(crate) fn seed_available_for_test(&mut self, descriptor: UpdateDescriptor) {
        self.machine.generation = self.machine.generation.wrapping_add(1);
        self.machine.descriptor = Some(descriptor);
        self.machine.phase = UpdatePhase::Available;
        self.machine.popup_requested = true;
        #[cfg(not(all(windows, feature = "updates")))]
        {
            self.pending_info = Some(UpdateInfo::default());
        }
        #[cfg(all(windows, feature = "updates"))]
        {
            self.pending_info = None;
        }
    }

    /// Seed the ReadyToRestart state on top of a seeded
    /// Available (dialog apply-path tests).
    #[cfg(test)]
    pub(crate) fn seed_ready_for_test(&mut self) {
        if matches!(self.machine.phase, UpdatePhase::Available) {
            self.machine.phase = UpdatePhase::ReadyToRestart;
            self.machine.popup_requested = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AppContext as _;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    // Explicit imports, not super::*: a glob here would drag
    // gpui_kit's test macro into scope and recurse #[test]
    // (the advanced.rs tests precedent).
    use super::{
        CheckOutcome, CheckSource, FailurePhase, STATUS_DISABLED, UpdateDescriptor, UpdateFlow,
        UpdateMachine, UpdatePhase, clamp_progress, descriptor_from_info, short_notes,
    };
    use crate::shell::services::{UpdateInfo, UpdaterHandle};

    fn descriptor() -> UpdateDescriptor {
        UpdateDescriptor {
            version: "1.2.0".to_string(),
            notes: Some("Bug fixes".to_string()),
        }
    }

    fn available_machine(source: CheckSource) -> UpdateMachine {
        let mut machine = UpdateMachine::default();
        let generation = machine.begin_check(source, true).expect("check begins");
        assert!(machine.finish_check(generation, CheckOutcome::Available(descriptor())));
        machine
    }

    #[test]
    fn short_notes_truncates_on_a_char_boundary() {
        assert_eq!(short_notes("  hello  "), "hello");
        let long = "a".repeat(900);
        let truncated = short_notes(&long);
        assert_eq!(truncated.chars().count(), 801);
        assert!(truncated.ends_with('\u{2026}'));
        // Multi-byte content truncates without splitting a char.
        let wide = "\u{20ac}".repeat(400);
        let truncated = short_notes(&wide);
        assert!(truncated.ends_with('\u{2026}'));
        assert!(truncated.is_char_boundary(truncated.len() - '\u{2026}'.len_utf8()));
    }

    #[test]
    fn clamp_progress_matches_the_legacy_poll() {
        assert_eq!(clamp_progress(-1), 0);
        assert_eq!(clamp_progress(0), 0);
        assert_eq!(clamp_progress(42), 42);
        assert_eq!(clamp_progress(100), 100);
        assert_eq!(clamp_progress(101), 100);
    }

    #[test]
    fn disabled_build_cannot_begin_a_check() {
        let mut machine = UpdateMachine::default();
        assert_eq!(machine.begin_check(CheckSource::Auto, false), None);
        assert_eq!(*machine.phase(), UpdatePhase::Disabled);
        assert_eq!(machine.status_text(false), STATUS_DISABLED);
    }

    #[test]
    fn manual_check_success_waits_for_a_popup_request() {
        let machine = available_machine(CheckSource::Manual);
        assert_eq!(*machine.phase(), UpdatePhase::Available);
        assert!(!machine.popup_requested(), "manual finds wait in the card");

        let mut machine = machine;
        assert!(machine.request_popup());
        assert!(machine.popup_requested());
    }

    #[test]
    fn auto_check_success_requests_the_popup() {
        let machine = available_machine(CheckSource::Auto);
        assert_eq!(*machine.phase(), UpdatePhase::Available);
        assert!(machine.popup_requested());
    }

    #[test]
    fn stale_check_outcomes_are_rejected() {
        let mut machine = UpdateMachine::default();
        let generation = machine.begin_check(CheckSource::Auto, true).unwrap();
        assert!(!machine.finish_check(generation + 1, CheckOutcome::UpToDate));
        assert_eq!(*machine.phase(), UpdatePhase::Checking);
        assert!(machine.finish_check(generation, CheckOutcome::UpToDate));
        assert_eq!(*machine.phase(), UpdatePhase::UpToDate);
        assert_eq!(machine.descriptor(), None);
        // A second landing of the same generation is stale too.
        assert!(!machine.finish_check(generation, CheckOutcome::UpToDate));
    }

    #[test]
    fn failed_check_is_visible_and_recovers() {
        let mut machine = UpdateMachine::default();
        let generation = machine.begin_check(CheckSource::Manual, true).unwrap();
        assert!(machine.finish_check(
            generation,
            CheckOutcome::Failed("offline".to_string()),
        ));
        let (phase, message) = machine.phase().failure().expect("check failure shown");
        assert_eq!(phase, FailurePhase::Check);
        assert_eq!(message, "offline");
        assert_eq!(
            machine.status_text(true),
            "Couldn't check for updates: offline"
        );
        // Retry begins a fresh check.
        let generation = machine.begin_check(CheckSource::Manual, true).expect("retry begins");
        assert!(!machine.finish_check(generation + 1, CheckOutcome::UpToDate));
        assert!(machine.finish_check(generation, CheckOutcome::UpToDate));
    }

    #[test]
    fn download_progress_clamps_and_outcome_completes() {
        let mut machine = available_machine(CheckSource::Auto);
        let generation = machine.begin_download().expect("download begins");
        assert_eq!(
            *machine.phase(),
            UpdatePhase::Downloading { progress: 0 }
        );
        assert!(machine.apply_progress(generation, -1));
        assert_eq!(
            *machine.phase(),
            UpdatePhase::Downloading { progress: 0 }
        );
        assert!(machine.apply_progress(generation, 55));
        assert_eq!(
            *machine.phase(),
            UpdatePhase::Downloading { progress: 55 }
        );
        // 100 by itself does not complete; the outcome does.
        assert!(machine.apply_progress(generation, 100));
        assert!(matches!(machine.phase(), UpdatePhase::Downloading { .. }));
        assert!(!machine.apply_progress(generation + 1, 10));
        assert!(machine.finish_download(generation, true));
        assert_eq!(*machine.phase(), UpdatePhase::ReadyToRestart);
        assert!(machine.popup_requested());
    }

    #[test]
    fn failed_download_retains_descriptor_for_retry() {
        let mut machine = available_machine(CheckSource::Auto);
        let generation = machine.begin_download().unwrap();
        machine.dismiss_popup();
        assert!(!machine.popup_requested());
        assert!(machine.finish_download(generation, false));
        let (phase, _) = machine.phase().failure().expect("download failure shown");
        assert_eq!(phase, FailurePhase::Download);
        assert_eq!(
            machine.descriptor().map(|d| d.version.as_str()),
            Some("1.2.0"),
            "retry keeps the pending update"
        );
        assert!(machine.popup_requested(), "failure surfaces in the popup");
        let generation = machine.begin_download().expect("retry begins");
        assert!(machine.finish_download(generation, true));
    }

    #[test]
    fn cancel_download_returns_to_available_and_rejects_late_outcome() {
        let mut machine = available_machine(CheckSource::Auto);
        let generation = machine.begin_download().unwrap();
        assert!(machine.cancel_download());
        assert_eq!(*machine.phase(), UpdatePhase::Available);
        assert!(!machine.finish_download(generation, true));
        assert!(!machine.apply_progress(generation, 50));
        assert!(!machine.cancel_download(), "nothing left to cancel");
    }

    #[test]
    fn apply_guards_and_failure_retry() {
        let mut machine = available_machine(CheckSource::Auto);
        assert_eq!(machine.begin_apply(), None, "apply needs a download first");
        let generation = machine.begin_download().unwrap();
        assert!(machine.finish_download(generation, true));
        let generation = machine.begin_apply().expect("apply begins");
        assert_eq!(*machine.phase(), UpdatePhase::Restarting);
        assert!(!machine.finish_apply(generation + 1, false), "stale rejected");
        assert!(machine.finish_apply(generation, false));
        let (phase, _) = machine.phase().failure().expect("apply failure shown");
        assert_eq!(phase, FailurePhase::Apply);
        // Retry from the apply failure.
        let generation = machine.begin_apply().expect("apply retry begins");
        assert!(machine.finish_apply(generation, true));
        assert_eq!(
            *machine.phase(),
            UpdatePhase::Restarting,
            "accepted apply is terminal (the process restarts)"
        );
    }

    #[test]
    fn later_dismiss_keeps_the_update_offered() {
        let mut machine = available_machine(CheckSource::Auto);
        assert!(machine.popup_requested());
        machine.dismiss_popup();
        assert!(!machine.popup_requested());
        assert_eq!(machine.descriptor().map(|d| d.version.as_str()), Some("1.2.0"));
        assert!(machine.request_popup(), "the card can re-open it");
    }

    #[test]
    fn settings_dismiss_clears_the_offer_and_ready_state() {
        // Available: Dismiss clears the descriptor so no stale
        // Download can start without a fresh check.
        let mut machine = available_machine(CheckSource::Manual);
        assert!(machine.dismiss_available());
        assert_eq!(*machine.phase(), UpdatePhase::Idle);
        assert_eq!(machine.descriptor(), None);
        assert!(!machine.popup_requested());
        assert_eq!(machine.begin_download(), None, "nothing left to download");
        assert!(!machine.dismiss_available(), "nothing left to dismiss");

        // ReadyToRestart: Later without a popup also clears the
        // offer (legacy handle_dismiss parity).
        let mut machine = available_machine(CheckSource::Manual);
        let generation = machine.begin_download().expect("download begins");
        assert!(machine.finish_download(generation, true));
        assert_eq!(*machine.phase(), UpdatePhase::ReadyToRestart);
        assert!(machine.dismiss_available());
        assert_eq!(*machine.phase(), UpdatePhase::Idle);
        assert_eq!(machine.descriptor(), None);
    }

    #[test]
    fn busy_phases_refuse_new_work() {
        let mut machine = UpdateMachine::default();
        let generation = machine.begin_check(CheckSource::Auto, true).unwrap();
        assert_eq!(machine.begin_check(CheckSource::Manual, true), None);
        assert_eq!(machine.begin_download(), None);
        assert!(machine.finish_check(generation, CheckOutcome::Available(descriptor())));
        let generation = machine.begin_download().unwrap();
        assert_eq!(machine.begin_check(CheckSource::Manual, true), None);
        assert_eq!(machine.begin_apply(), None);
        assert!(machine.finish_download(generation, true));
        assert_eq!(
            machine.begin_check(CheckSource::Manual, true),
            None,
            "a ready update is never interrupted by a new check"
        );
    }

    #[test]
    fn stub_descriptor_is_empty() {
        #[cfg(not(all(windows, feature = "updates")))]
        {
            let descriptor = descriptor_from_info(&UpdateInfo::default());
            assert!(descriptor.version.is_empty());
            assert_eq!(descriptor.notes, None);
        }
    }

    #[gpui_kit::test]
    fn flow_entity_starts_idle_and_stub_check_is_a_noop(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let flow = cx.new(|_| UpdateFlow::new(UpdaterHandle::new()));
        assert_eq!(flow.read_with(cx, |f, _cx| f.phase().clone()), UpdatePhase::Idle);
        let version = flow.read_with(cx, |f, _cx| f.current_version().clone());
        assert!(!version.is_empty());

        // Stub builds (Linux CI): no check starts, phase shows
        // Disabled. Enabled builds would start one; only the
        // stub half is network-free to assert here.
        if !UpdaterHandle::new().is_enabled() {
            let started = flow.update(cx, |flow, cx| flow.start_check(cx));
            assert!(!started);
            assert_eq!(
                flow.read_with(cx, |f, _cx| f.phase().clone()),
                UpdatePhase::Disabled
            );
            // Download/apply/cancel/retry are no-ops from here.
            let acted = flow.update(cx, |flow, cx| {
                flow.start_download(cx)
                    || flow.start_apply(cx)
                    || flow.cancel_download(cx)
                    || flow.retry(cx)
            });
            assert!(!acted);
        }
    }

    #[gpui_kit::test]
    fn seeded_flow_downloads_cancels_and_applies_in_tests(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let flow = cx.new(|_cx| {
            let mut flow = UpdateFlow::new(UpdaterHandle::new());
            flow.seed_available_for_test(descriptor());
            flow
        });
        // Test download: enters Downloading without a producer.
        let started = flow.update(cx, |flow, cx| flow.start_download(cx));
        assert!(started);
        if let UpdatePhase::Downloading { progress } = flow.read_with(cx, |f, _cx| f.phase().clone()) {
            assert_eq!(progress, 0);
        } else {
            panic!("download must be in flight");
        }
        let cancelled = flow.update(cx, |flow, cx| flow.cancel_download(cx));
        assert!(cancelled);
        assert_eq!(
            flow.read_with(cx, |f, _cx| f.phase().clone()),
            UpdatePhase::Available
        );
        // Re-download, land the outcome through the machine,
        // then apply (test path stays Restarting).
        let flow_view = flow.clone();
        flow_view.update(cx, |flow, cx| {
            assert!(flow.start_download(cx));
            let generation = flow.machine.generation();
            assert!(flow.machine.finish_download(generation, true));
            assert!(flow.start_apply(cx));
            cx.notify();
        });
        assert_eq!(
            flow.read_with(cx, |f, _cx| f.phase().clone()),
            UpdatePhase::Restarting
        );
    }

    #[gpui_kit::test]
    fn flow_dismiss_available_clears_the_pending_info(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let flow = cx.new(|_cx| {
            let mut flow = UpdateFlow::new(UpdaterHandle::new());
            flow.seed_available_for_test(descriptor());
            flow
        });
        let dismissed = flow.update(cx, |flow, cx| flow.dismiss_available(cx));
        assert!(dismissed);
        assert_eq!(
            flow.read_with(cx, |f, _cx| f.phase().clone()),
            UpdatePhase::Idle
        );
        assert!(flow.read_with(cx, |f, _cx| f.descriptor().is_none()));
        // The seed's payload is gone too, so no download starts.
        assert!(!flow.update(cx, |flow, cx| flow.start_download(cx)));
    }
}
