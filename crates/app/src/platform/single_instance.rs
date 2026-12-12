//! Single-instance IPC consumer bridge (issue #156, plan
//! sections 6.3/11.1/13 Phase 7).
//!
//! Wire protocol is unchanged from the legacy binary and the
//! #87 preflight port (`crate::preflight`): the primary binds
//! `127.0.0.1:34763`, a secondary launch connects, sends its
//! .mmtl path newline-delimited (or a bare newline when it has
//! none), waits for the `OK` ack, and exits 0. The preflight
//! `IpcListener::poll` owns the socket work (non-blocking
//! accept, bounded lossy reads, ack, best-effort Win32
//! bring-to-front); this module owns everything downstream:
//! the producer thread that polls it off the UI thread, and
//! the pure routing of each drained batch into an
//! [`IpcForward`].
//!
//! Shape follows the plan section 6.1 bridge and the merged
//! onboarding-download precedent (features/onboarding/
//! downloads.rs): producer thread -> `std::sync::mpsc` ->
//! one foreground `cx.spawn` consumer task owned by the app
//! shell. The shell feeds each forward into the same
//! pending-open funnel as `HomeEvent::OpenProject` and the
//! Explorer drop (#157): dedup-activate in
//! `open_document_path`, `io::open_path` load, Editor view.
//!
//! Routing rules (legacy `Message::IpcPoll` parity):
//! - An empty payload entry is the secondary's "just focus"
//!   sentinel: focus the existing window, open nothing.
//! - A non-empty entry naming a .mmtl file (case-insensitive,
//!   quotes trimmed, directories excluded via the shared
//!   `platform::file_drop` routing) opens as a project, in
//!   arrival order. Duplicate paths are kept here; the shell
//!   funnel dedups against open tabs.
//! - Anything else (non-.mmtl names, junk bytes already
//!   lossy-decoded by `poll`) is malformed input: dropped,
//!   never opened, never a panic. Any accepted connection
//!   still focuses the window, matching `poll`'s
//!   bring-to-front on every accepted connection.
//! - An empty batch (no connection arrived) forwards nothing.
//!
//! Shutdown: [`ListenerBridge`] owns the producer thread.
//! Dropping it sets the stop flag and joins the thread; the
//! thread checks the flag between poll slices (10 ms), so
//! shutdown is prompt and bounded by one in-flight `poll`
//! (whose reads carry their own protocol timeouts). The
//! thread also exits on its own when the mpsc receiver is
//! dropped (consumer gone), so a leaked bridge cannot spin.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

/// Producer poll cadence and foreground-consumer drain
/// cadence: the legacy 250 ms `IpcPoll` subscription,
/// unchanged (plan section 6.3).
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Stop-flag check slice inside the producer wait, so bridge
/// shutdown joins promptly instead of sleeping a full poll
/// interval first.
const STOP_SLICE: Duration = Duration::from_millis(10);

/// One consumer-bound forward from the listener thread: the
/// projects to open (arrival order) plus whether the primary
/// window should be activated. `focus` is set for every
/// accepted connection (see module docs); an all-default
/// forward (empty batch) never reaches the consumer.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct IpcForward {
    pub projects: Vec<PathBuf>,
    pub focus: bool,
}

impl IpcForward {
    /// Whether this forward carries neither a project nor a
    /// focus request (the consumer treats it as a no-op).
    pub(crate) fn is_empty(&self) -> bool {
        self.projects.is_empty() && !self.focus
    }
}

/// Route one raw `IpcListener::poll` batch into a forward.
/// Pure except the shared directory test in
/// `file_drop::project_paths_in`; entries are re-trimmed and
/// de-quoted so synthetic/malformed batches route the same
/// way socket batches do.
pub(crate) fn parse_forwarded(raw: &[String]) -> IpcForward {
    if raw.is_empty() {
        return IpcForward::default();
    }
    let mut candidates = Vec::new();
    for entry in raw {
        let cleaned = entry.trim().trim_matches('"').trim();
        if !cleaned.is_empty() {
            candidates.push(PathBuf::from(cleaned));
        }
    }
    IpcForward {
        // Shared app-level routing (#157): case-insensitive
        // .mmtl test, directories named .mmtl excluded,
        // drop/arrival order preserved, junk skipped.
        projects: crate::platform::file_drop::project_paths_in(&candidates),
        // Any accepted connection focuses the primary window
        // (legacy parity); malformed payloads only ever
        // contribute the focus, never an open.
        focus: true,
    }
}

/// Producer-thread loop: poll, route, forward; stop-flag and
/// disconnected-receiver aware. The poll closure is the seam
/// the shell binds to `IpcListener::poll` and tests bind to
/// canned batches.
fn run_listener_loop<F>(
    mut poll: F,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<IpcForward>,
) where
    F: FnMut() -> Vec<String>,
{
    while !stop.load(Ordering::SeqCst) {
        let batch = poll();
        if !batch.is_empty() && tx.send(parse_forwarded(&batch)).is_err() {
            // Consumer gone (shell dropped its task): exit
            // cleanly instead of polling a dead channel.
            return;
        }
        let mut waited = Duration::ZERO;
        while waited < POLL_INTERVAL {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(STOP_SLICE);
            waited += STOP_SLICE;
        }
    }
}

/// Handle to the listener producer thread: owns the thread
/// and its stop flag. Dropping the bridge removes the
/// single-instance primary (the thread owns the socket
/// listener inside its poll closure) after joining the
/// thread, so shutdown at process exit is clean.
pub(crate) struct ListenerBridge {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ListenerBridge {
    /// Spawn the producer thread around `poll` and return the
    /// bridge plus the receiver the shell's foreground
    /// consumer task drains.
    pub(crate) fn spawn<F>(poll: F) -> (Self, mpsc::Receiver<IpcForward>)
    where
        F: FnMut() -> Vec<String> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread = std::thread::spawn(move || {
            run_listener_loop(poll, thread_stop, tx);
        });
        (
            Self {
                stop,
                thread: Some(thread),
            },
            rx,
        )
    }
}

impl Drop for ListenerBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            // The loop checks the stop flag between 10 ms
            // slices; an in-flight poll is bounded by the
            // protocol read timeouts inside `poll`.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{IpcForward, ListenerBridge, parse_forwarded};

    #[test]
    fn forwards_mmtl_paths_in_arrival_order() {
        let raw = vec![
            "C:\\My Projects\\one.mmtl".to_string(),
            "\"b\\two.MMTL\"".to_string(),
            "  c\\three.mmtl  ".to_string(),
        ];
        let forward = parse_forwarded(&raw);
        assert_eq!(
            forward.projects,
            vec![
                PathBuf::from("C:\\My Projects\\one.mmtl"),
                PathBuf::from("b\\two.MMTL"),
                PathBuf::from("c\\three.mmtl"),
            ]
        );
        assert!(forward.focus);
    }

    #[test]
    fn empty_payload_is_focus_only() {
        // The secondary's bare-newline launch: open nothing,
        // just bring the primary window forward.
        let forward = parse_forwarded(&[String::new()]);
        assert!(forward.projects.is_empty());
        assert!(forward.focus);
        assert!(!forward.is_empty());
    }

    #[test]
    fn malformed_input_opens_nothing_and_never_panics() {
        let forward = parse_forwarded(&[
            "notes.txt".to_string(),
            "evil.png".to_string(),
            "   ".to_string(),
            "\"\"".to_string(),
        ]);
        assert!(forward.projects.is_empty(), "junk must never open");
        // A stray connection still focuses (legacy parity).
        assert!(forward.focus);
    }

    #[test]
    fn mixed_batch_keeps_projects_and_drops_junk() {
        let forward = parse_forwarded(&[
            "junk.exe".to_string(),
            "real.mmtl".to_string(),
            String::new(),
        ]);
        assert_eq!(forward.projects, vec![PathBuf::from("real.mmtl")]);
        assert!(forward.focus);
    }

    #[test]
    fn empty_batch_forwards_nothing() {
        // No connection arrived this poll: no open, no focus.
        let forward = parse_forwarded(&[]);
        assert_eq!(forward, IpcForward::default());
        assert!(forward.is_empty());
    }

    #[test]
    fn directory_named_like_a_project_is_not_forwarded() {
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-ipc-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("fake.mmtl")).unwrap();
        let raw = vec![dir.join("fake.mmtl").to_string_lossy().into_owned()];
        let forward = parse_forwarded(&raw);
        assert!(forward.projects.is_empty());
        assert!(forward.focus);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bridge_thread_forwards_batches_to_the_receiver() {
        // Canned poll seam: first poll returns one batch, the
        // rest are empty (idle primary).
        let batches = Arc::new(Mutex::new(VecDeque::from(vec![vec![
            "book.mmtl".to_string(),
        ]])));
        let poll_batches = batches.clone();
        let (bridge, rx) = ListenerBridge::spawn(move || {
            poll_batches
                .lock()
                .expect("batch lock")
                .pop_front()
                .unwrap_or_default()
        });
        let forward = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("listener thread must forward the batch");
        assert_eq!(forward.projects, vec![PathBuf::from("book.mmtl")]);
        assert!(forward.focus);
        drop(bridge);
    }

    #[test]
    fn bridge_shutdown_is_clean_and_disconnects() {
        // Idle poll: dropping the bridge sets the stop flag
        // and joins the thread; afterwards the receiver sees
        // the sender disconnect instead of hanging.
        let (bridge, rx) = ListenerBridge::spawn(|| Vec::new());
        drop(bridge);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}