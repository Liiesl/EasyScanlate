//! Framework-independent startup preflight for the GPUI binary.
//!
//! Ports the legacy Iced binary's pre-window startup path
//! (`src/main.rs` + `src/crash.rs` + `src/assoc.rs` +
//! `src/single_instance.rs`) so the GPUI `application().run()` only
//! starts after crash reporting, CLI flags, headless mode, the
//! Velopack lifecycle, and single-instance acquire have been handled.
//! The legacy binary is untouched; this is a new-package port, not a
//! shared refactor. Behaviour (help/version text, headless JSON
//! schema, file-association keys, single-instance port and wire
//! format) is kept byte-compatible with the old binary.

use std::path::PathBuf;

#[cfg(all(windows, feature = "updates"))]
use velopack::VelopackApp;

pub(crate) use single_instance::Listener as IpcListener;

/// Result of a preflight that should continue into the GPUI shell.
/// `None` from [`run`] means preflight already handled the process
/// (help/version, crash-reporter child, `--headless`, ...): the
/// caller returns from `main` immediately.
pub(crate) struct PreflightOutcome {
    /// First `.mmtl` path from the CLI (double-click association),
    /// de-quoted; `None` for a plain launch.
    pub initial_mmtl_path: Option<PathBuf>,
    /// Primary-instance IPC listener, kept alive for the process
    /// lifetime. The app shell (P1-03) polls it and opens forwarded
    /// projects; until then `main` simply holds it.
    pub ipc_listener: Option<IpcListener>,
}

/// Run every pre-GPUI startup step, in the legacy order. Must be
/// called before `gpui_kit::application().run(...)` (and before
/// `gpui_kit::init(cx)`), so fast CLI paths never pay GPUI startup.
pub(crate) fn run(args: Vec<String>) -> Option<PreflightOutcome> {
    // ---- Crash reporter child (must be first: no hook, no Velopack,
    // no single-instance forwarding — just show the dialog and exit) ----
    if crash::run_reporter_if_requested(&args).is_some() {
        return None;
    }
    // ---- Panic hook (catches everything below; release has no console so
    // without this a panic would vanish silently). The hook only writes the
    // crash log and spawns a `--crash-report` child for the dialog — it never
    // blocks on UI itself (that deadlocks the GPUI thread). ----
    crash::install_hook();
    if args.iter().any(|a| a == crash::CRASH_TEST_ARG) {
        panic!("crash-test: intentional panic to exercise the panic panel");
    }
    // ---- Hidden "--error-test" self-test (legacy parity, #161): shows
    // the sample non-panic error dialog sync, before GPUI starts, and
    // exits. Kept in the legacy position (after the "--crash-test"
    // panic check, before the CLI fast paths) so flag precedence
    // matches the old binary exactly. ----
    if error_test::run_error_test_if_requested(&args).is_some() {
        return None;
    }
    // ---- CLI flags (fast path: before Velopack / single-instance / GPUI) ----
    // Keep these above `VelopackApp::run()` so `--help`/`--version`/headless
    // never pay update-lifecycle init when called by another program.
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--help") || has("-h") {
        print_help();
        return None;
    }
    if has("--version") || has("-V") {
        print_version();
        return None;
    }
    if has("--register") {
        attach_parent_console();
        match assoc::register() {
            Ok(()) => println!(
                "Registered .mmtl → {} for {}",
                assoc::PROG_ID,
                std::env::current_exe()
                    .unwrap_or_else(|_| PathBuf::from("this exe"))
                    .display()
            ),
            Err(e) => {
                eprintln!("Register failed: {e}");
                std::process::exit(1);
            }
        }
        let _ = std::io::Write::flush(&mut std::io::stdout());
        return None;
    }
    if has("--unregister") {
        attach_parent_console();
        match assoc::unregister() {
            Ok(()) => println!("Removed per-user .mmtl association ({})", assoc::PROG_ID),
            Err(e) => {
                eprintln!("Unregister failed: {e}");
                std::process::exit(1);
            }
        }
        let _ = std::io::Write::flush(&mut std::io::stdout());
        return None;
    }
    if has("--check-assoc") {
        attach_parent_console();
        println!(
            "{}",
            if assoc::is_registered() {
                "registered"
            } else {
                "not-registered"
            }
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
        return None;
    }
    if has("--headless") {
        run_headless(&args);
    }

    // ---- Velopack lifecycle (handles install/update/uninstall and exits) ----
    // Skipped when the `updates` feature is off (e.g. test-ui builds).
    // Fast hooks run during install/update/uninstall (also on --silent installs:
    // --silent only skips the final auto-launch, not the hooks). They must be
    // fast, show no UI, and never fail the install, so registry writes are
    // best-effort. HKCU needs no elevation, unlike the legacy HKLM NSIS keys.
    #[cfg(all(windows, feature = "updates", feature = "file-assoc"))]
    VelopackApp::build()
        .on_after_install_fast_callback(|_| {
            let _ = assoc::register();
        })
        .on_after_update_fast_callback(|_| {
            let _ = assoc::register();
        })
        .on_before_uninstall_fast_callback(|_| {
            let _ = assoc::unregister();
        })
        .run();
    #[cfg(all(windows, feature = "updates", not(feature = "file-assoc")))]
    VelopackApp::build().run();

    // ---- Initial .mmtl path (first non-flag .mmtl arg, like ManhwaOCR main.py:216) ---
    let initial_mmtl_str = single_instance::parse_initial_mmtl(&args);
    let initial_mmtl_path: Option<PathBuf> = initial_mmtl_str
        .clone()
        .map(|s| PathBuf::from(s.trim().trim_matches('"').to_string()));

    // ---- Single-instance: secondary forwards and exits, primary keeps listener ---
    // `--no-single-instance` (headless/programmatic callers) skips the
    // loopback handshake entirely so a hung primary can never block startup.
    let ipc_listener = if has("--no-single-instance") {
        None
    } else {
        single_instance::acquire_or_forward(initial_mmtl_str.clone())
    };

    Some(PreflightOutcome {
        initial_mmtl_path,
        ipc_listener,
    })
}

fn attach_parent_console() {
    // GUI-subsystem exe has no console: attach to the parent so piped
    // callers (`subprocess.PIPE`, `CreateProcess` pipes) still capture
    // stdout/stderr. Best-effort, no-op when there is no parent console.
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(dwProcessId: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = 0xFFFFFFFF;
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        let _ = std::ptr::null::<c_void>();
    }
}

fn help_text() -> String {
    format!(
        r#"EasyScanlate — EasyScanlate (EasyScanlate.exe)

Usage:
  easyscanlate [OPTIONS] [PATH]

Arguments:
  PATH   Optional .mmtl project to open. Double-click association passes
         the file as the first argument (e.g. easyscanlate "C:\path\to\proj.mmtl").

Options:
  -h, --help          Show this help and exit
  -V, --version       Show version and exit
       --register      Register .mmtl with this executable (per-user HKCU, no admin)
       --unregister    Remove per-user .mmtl file association
       --check-assoc   Print whether .mmtl is currently associated with this exe
       --headless      Run without opening a window (JSON on stdout, logs on stderr)
       --no-single-instance  Skip single-instance forwarding (for headless callers)
       --input <PATH>  Headless input (.mmtl path; also accepts bare PATH)
       --output <DIR>  Headless output dir (default: input parent)
       --format <FMT>  Headless output format: json (default)

File association (Windows, per-user):
  Writes HKCU\Software\Classes\.mmtl → EasyScanlate.MMTLFile and
  HKCU\Software\Classes\EasyScanlate.MMTLFile\shell\open\command →
  "<exe>" "%1" (mirrors ManhwaOCR installer.nsi but without elevation).

Single-instance:
  A second launch with a .mmtl path forwards the path to the running
  instance via localhost TCP (port {}) and exits. The primary opens the
  project in a new tab. Headless callers should pass --no-single-instance
  to avoid the ~1.8s worst-case forward block and get machine-readable output.

Examples:
  easyscanlate project.mmtl
  easyscanlate --register
  easyscanlate --check-assoc
  easyscanlate --headless --input project.mmtl --output out/
  easyscanlate --headless --no-single-instance project.mmtl
"#,
        single_instance::SINGLE_INSTANCE_PORT
    )
}

fn print_help() {
    attach_parent_console();
    println!("{}", help_text());
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

fn version_text() -> String {
    format!("easyscanlate {}", env!("CARGO_PKG_VERSION"))
}

fn print_version() {
    attach_parent_console();
    println!("{}", version_text());
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// Value for `--name value` / `--name=value` style flags.
fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix(&format!("{name}=")) {
            return Some(v.to_string());
        }
    }
    None
}

/// Byte-stable headless success schema:
/// `{ok,input,exists,image_count,output,format,version}`.
fn headless_result_json(
    input: &str,
    exists: bool,
    image_count: Option<usize>,
    output: &Option<String>,
    format: &str,
) -> String {
    let ok = exists && image_count.is_some();
    format!(
        "{{\"ok\":{},\"input\":{},\"exists\":{},\"image_count\":{},\"output\":{},\"format\":{},\"version\":{}}}",
        if ok { "true" } else { "false" },
        serde_json::to_string(input).unwrap_or_default(),
        if exists { "true" } else { "false" },
        match image_count {
            Some(n) => n.to_string(),
            None => "null".to_string(),
        },
        serde_json::to_string(output).unwrap_or_default(),
        serde_json::to_string(format).unwrap_or_default(),
        serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap_or_default(),
    )
}

/// Byte-stable headless load-failure schema: `{ok,input,error}`.
fn headless_error_json(input: &str, error: &str) -> String {
    format!(
        "{{\"ok\":false,\"input\":{},\"error\":{}}}",
        serde_json::to_string(input).unwrap_or_default(),
        serde_json::to_string(error).unwrap_or_default(),
    )
}

/// Minimal headless mode for external callers: validates the input without
/// touching single-instance, settings-window, GPUI, GPU, fonts, or update
/// checks, prints one JSON object on stdout, and exits. Heavy pipeline work
/// (OCR/translate/export) stays in-process via the library crates when flags
/// are added later; today this path only inspects the project header fast.
fn run_headless(args: &[String]) -> ! {
    attach_parent_console();
    // Accept `--input X`, `--input=X`, or a bare `.mmtl` PATH.
    let mut input = flag_value(args, "--input");
    if input.is_none() {
        input = single_instance::parse_initial_mmtl(args);
    }
    let output = flag_value(args, "--output");
    let format = flag_value(args, "--format").unwrap_or_else(|| "json".to_string());
    let input_str = input.unwrap_or_default();
    let ok_exists = !input_str.is_empty() && std::path::Path::new(&input_str).exists();
    let image_count: Option<usize> = if ok_exists {
        // Fast header-only probe off the critical path: read the zip central
        // directory via `load_mmtl` in this short-lived process. On failure
        // report the error instead of opening a window.
        match easyscanlate_mmtl::load_mmtl(std::path::Path::new(&input_str)) {
            Ok(res) => Some(res.project.image_count()),
            Err(e) => {
                eprintln!("headless load failed: {e}");
                println!("{}", headless_error_json(&input_str, &e.to_string()));
                let _ = std::io::Write::flush(&mut std::io::stdout());
                std::process::exit(1);
            }
        }
    } else {
        None
    };
    let ok = ok_exists && image_count.is_some();
    // Keep schema stable for callers: {ok,input,exists,image_count,output,format,version}.
    println!(
        "{}",
        headless_result_json(&input_str, ok_exists, image_count, &output, &format)
    );
    let _ = std::io::Write::flush(&mut std::io::stdout());
    std::process::exit(if ok { 0 } else { 1 });
}

// ---------------------------------------------------------------------------
// File association (ported verbatim from legacy `src/assoc.rs`)
// ---------------------------------------------------------------------------

mod assoc {
    //! Per-user file association for `.mmtl` → `EasyScanlate.MMTLFile`.
    //! Mirrors `ManhwaOCR/dev/installer/installer.nsi:109-117` but writes to
    //! `HKCU\Software\Classes` so no elevation is required. Reuses the original
    //! ProgID so an existing install upgrades cleanly when the repo is merged.
    //!
    //! Keys written (HKCU\Software\Classes):
    //!   .mmtl                                   → EasyScanlate.MMTLFile
    //!   EasyScanlate.MMTLFile                   → "EasyScanlate Project"
    //!   EasyScanlate.MMTLFile\DefaultIcon       → "\"<exe>\",0"
    //!   EasyScanlate.MMTLFile\shell\open\command→ "\"<exe>\" \"%1\""
    //!
    //! Unregister removes the ProgID tree and the `.mmtl` key only when it
    //! still points at our ProgID.

    pub const PROG_ID: &str = "EasyScanlate.MMTLFile";
    // Used in tests + future multi-drop; `dead_code` fires for `cargo clippy`
    // without `--all-targets` since `#[cfg(test)]` is excluded.
    #[allow(dead_code)]
    pub const EXT: &str = ".mmtl";
    pub const PROG_DESC: &str = "EasyScanlate Project";

    #[cfg(all(windows, feature = "file-assoc"))]
    mod imp {
        use super::{PROG_DESC, PROG_ID};
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        fn exe_string() -> Result<String, String> {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Ok(exe.to_string_lossy().into_owned())
        }

        pub fn register() -> Result<(), String> {
            let exe = exe_string()?;
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);

            // .mmtl → ProgID
            let (ext_key, _) = hkcu
                .create_subkey(r"Software\Classes\.mmtl")
                .map_err(|e| e.to_string())?;
            ext_key.set_value("", &PROG_ID).map_err(|e| e.to_string())?;

            // ProgID → description
            let (prog_key, _) = hkcu
                .create_subkey(format!(r"Software\Classes\{}", PROG_ID))
                .map_err(|e| e.to_string())?;
            prog_key
                .set_value("", &PROG_DESC)
                .map_err(|e| e.to_string())?;

            // DefaultIcon
            let (icon_key, _) = hkcu
                .create_subkey(format!(r"Software\Classes\{}\DefaultIcon", PROG_ID))
                .map_err(|e| e.to_string())?;
            let icon_val = format!(r#""{}",0"#, exe);
            icon_key.set_value("", &icon_val).map_err(|e| e.to_string())?;

            // shell\open\command
            let (cmd_key, _) = hkcu
                .create_subkey(format!(r"Software\Classes\{}\shell\open\command", PROG_ID))
                .map_err(|e| e.to_string())?;
            let cmd_val = format!(r#""{}" "%1""#, exe);
            cmd_key.set_value("", &cmd_val).map_err(|e| e.to_string())?;

            // Best-effort: also write OpenWithProgids so Explorer's "Open with" lists us.
            // This is optional; failure is ignored.
            let _ = (|| -> Result<(), String> {
                let (owp, _) = hkcu
                    .create_subkey(r"Software\Classes\.mmtl\OpenWithProgids")
                    .map_err(|e| e.to_string())?;
                owp.set_value(PROG_ID, &"").map_err(|e| e.to_string())?;
                Ok(())
            })();

            Ok(())
        }

        pub fn unregister() -> Result<(), String> {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            // Only delete .mmtl keys that point at our ProgID.
            let should_delete_ext = hkcu
                .open_subkey(r"Software\Classes\.mmtl")
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok())
                .map(|v| v == PROG_ID)
                .unwrap_or(false);

            if should_delete_ext {
                // Delete the ProgID listing under OpenWithProgids first, then the extension key if empty.
                let _ = hkcu
                    .open_subkey_with_flags(
                        r"Software\Classes\.mmtl\OpenWithProgids",
                        winreg::enums::KEY_WRITE,
                    )
                    .and_then(|k| k.delete_value(PROG_ID));
                // Try to delete the .mmtl key tree; ignore if it still has other values.
                // We attempt to delete the whole subkey - winreg delete_subkey requires empty.
                // So we try delete_subkey for OpenWithProgids subkey, then .mmtl itself if now empty/ours.
                let _ = hkcu.delete_subkey(r"Software\Classes\.mmtl\OpenWithProgids");
                // Only delete .mmtl if it still equals our ProgID (re-check) and has no other subkeys/values beyond default.
                // Instead of inspecting, just try; failure is fine.
                let _ = hkcu.delete_subkey(r"Software\Classes\.mmtl");
                // Fallback: if delete_subkey failed because key not empty, at least clear the default value's ProgID? No, keep it.
                // If the key still exists but default==ours, try to delete just the value by recreating? We leave it.
                // Safer: if delete_subkey failed, do not leave orphan - keep; user can re-register.
                // Alternative: try to delete the whole tree recursively via delete_subkey_all if available.
                // winreg 0.53 has delete_subkey_all.
                let _ = hkcu.delete_subkey_all(r"Software\Classes\.mmtl");
            }

            // Delete ProgID tree regardless (it is ours).
            let _ =
                hkcu.delete_subkey_all(format!(r"Software\Classes\{}\shell\open\command", PROG_ID));
            let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{}\shell\open", PROG_ID));
            let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{}\shell", PROG_ID));
            let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{}\DefaultIcon", PROG_ID));
            let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{}", PROG_ID));

            // Notify shell that associations changed (best-effort).
            unsafe {
                winapi_shchange();
            }

            Ok(())
        }

        #[allow(unsafe_code)]
        unsafe fn winapi_shchange() {
            // SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, NULL, NULL) to refresh Explorer.
            // Use raw winapi via windows-sys if available; fallback to no-op. We avoid adding a
            // heavy windows crate dep - try dynamic load via winapi crate not present, so just skip.
            // The association will refresh on next Explorer restart / logon anyway.
            // If we add `windows` crate later, call SHChangeNotify here.
        }

        pub fn is_registered() -> bool {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let ext_ok = hkcu
                .open_subkey(r"Software\Classes\.mmtl")
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok())
                .map(|v| v == PROG_ID)
                .unwrap_or(false);
            if !ext_ok {
                return false;
            }
            let exe = match exe_string() {
                Ok(e) => e,
                Err(_) => return false,
            };
            let expected = format!(r#""{}" "%1""#, exe);
            hkcu.open_subkey(format!(r"Software\Classes\{}\shell\open\command", PROG_ID))
                .ok()
                .and_then(|k| k.get_value::<String, _>("").ok())
                .map(|v| v == expected)
                .unwrap_or(false)
        }
    }

    #[cfg(all(windows, feature = "file-assoc"))]
    pub use imp::{is_registered, register, unregister};

    #[cfg(any(not(windows), not(feature = "file-assoc")))]
    mod stub {
        pub fn register() -> Result<(), String> {
            Err("file association is only available on Windows with --features file-assoc".to_string())
        }
        pub fn unregister() -> Result<(), String> {
            Err("file association is only available on Windows with --features file-assoc".to_string())
        }
        pub fn is_registered() -> bool {
            false
        }
    }

    #[cfg(any(not(windows), not(feature = "file-assoc")))]
    pub use stub::{is_registered, register, unregister};

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn prog_id_constants_match_original() {
            assert_eq!(PROG_ID, "EasyScanlate.MMTLFile");
            assert_eq!(EXT, ".mmtl");
            assert_eq!(PROG_DESC, "EasyScanlate Project");
        }
    }
}

/// Whether `.mmtl` is currently associated with this exe
/// (the CLI `--check-assoc` seam above). Exposed crate-
/// wide for the Settings Advanced tab (#116), which
/// reflects this state in its file-association Switch;
/// behavior is exactly the assoc port's.
pub(crate) fn file_association_registered() -> bool {
    assoc::is_registered()
}

/// Register the per-user `.mmtl` association (assoc port).
pub(crate) fn register_file_association() -> Result<(), String> {
    assoc::register()
}

/// Remove the per-user `.mmtl` association (assoc port).
pub(crate) fn unregister_file_association() -> Result<(), String> {
    assoc::unregister()
}

// ---------------------------------------------------------------------------
// Single instance (ported verbatim from legacy `src/single_instance.rs`)
// ---------------------------------------------------------------------------

mod single_instance {
    //! Single-instance IPC via localhost TCP.
    //! Primary instance binds `127.0.0.1:PORT`; secondary connects, sends `.mmtl`
    //! path(s) newline-delimited, waits for `OK`, then exits. Primary polls the
    //! listener from the app shell and opens received files.
    //!
    //! Port is stable across releases so that old + new builds still
    //! single-instance together. Chosen high and unlikely to collide.
    //! HKCU file-assoc ProgID is `EasyScanlate.MMTLFile` (reused).

    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::path::Path;
    use std::time::Duration;

    /// Stable localhost port for single-instance handshake.
    pub const SINGLE_INSTANCE_PORT: u16 = 34763;

    /// Seconds secondary waits for primary to accept.
    const CONNECT_TIMEOUT: Duration = Duration::from_millis(1200);
    const READ_TIMEOUT: Duration = Duration::from_millis(600);

    /// Holds the primary's `TcpListener`. Kept alive for the process
    /// lifetime and polled by the app shell. `None` on secondary
    /// (which exits before the shell exists).
    pub struct Listener {
        inner: TcpListener,
    }

    impl Listener {
        fn new(inner: TcpListener) -> Self {
            Self { inner }
        }

        /// Non-blocking drain of all pending connections. Returns the paths
        /// (trimmed, de-quoted) sent by secondaries; empty string means "just
        /// focus the existing window". Consumed by the GPUI shell
        /// (P1-03); held alive via `PreflightOutcome` until then.
        #[allow(dead_code)]
        pub fn poll(&mut self) -> Vec<String> {
            let mut out = Vec::new();
            loop {
                match self.inner.accept() {
                    Ok((mut stream, _addr)) => {
                        // Read until newline or timeout/EOF.
                        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        // Try to read up to 8 KiB or until newline.
                        let mut total = 0usize;
                        loop {
                            match stream.read(&mut tmp) {
                                Ok(0) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&tmp[..n]);
                                    total += n;
                                    if buf.contains(&b'\n') || total > 8192 {
                                        break;
                                    }
                                }
                                Err(e)
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                            if total == 0 {
                                break;
                            }
                        }
                        let text = String::from_utf8_lossy(&buf).trim().to_string();
                        if text.is_empty() {
                            out.push(String::new());
                        } else {
                            for line in text.lines() {
                                let t = line.trim().trim_matches('"').trim();
                                if !t.is_empty() {
                                    out.push(t.to_string());
                                }
                            }
                            if out.is_empty() && !text.trim().is_empty() {
                                // Fallback: treat whole payload as one path (no newline).
                                let t = text.trim().trim_matches('"').trim().to_string();
                                if !t.is_empty() {
                                    out.push(t);
                                }
                            }
                        }
                        // Ack so secondary can exit promptly.
                        let _ = stream.write_all(b"OK");
                        let _ = stream.flush();
                        bring_to_front_best_effort();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            out
        }
    }

    fn addr() -> SocketAddr {
        format!("127.0.0.1:{}", SINGLE_INSTANCE_PORT)
            .parse()
            .expect("single instance addr must parse")
    }

    /// Try to become primary. If another instance is already bound, forward
    /// `initial_mmtl` (if any) to it and return `None` (caller should exit).
    /// Otherwise return `Some(Listener)` for the primary to keep.
    ///
    /// `initial_mmtl` should be the raw CLI path string (already trimmed of
    /// surrounding quotes) or `None` if no `.mmtl` was passed.
    pub fn acquire_or_forward(initial_mmtl: Option<String>) -> Option<Listener> {
        match TcpListener::bind(addr()) {
            Ok(l) => {
                // Make non-blocking so `poll()` never blocks the UI thread.
                if let Err(e) = l.set_nonblocking(true) {
                    eprintln!("[single-instance] set_nonblocking failed: {e}");
                }
                Some(Listener::new(l))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                // Another instance is primary — forward and exit.
                let paths: Vec<String> = initial_mmtl
                    .into_iter()
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                match forward_to_primary(&paths) {
                    Ok(()) => {
                        // Give primary a moment to bring window forward via our poll ack.
                    }
                    Err(fe) => {
                        eprintln!("[single-instance] forward failed: {fe} (primary may be hung)");
                    }
                }
                // Always exit the secondary; otherwise we'd have two windows.
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("[single-instance] bind failed ({e}), running without single-instance guard");
                None
            }
        }
    }

    fn forward_to_primary(paths: &[String]) -> Result<(), String> {
        let mut stream = TcpStream::connect_timeout(&addr(), CONNECT_TIMEOUT)
            .map_err(|e| format!("connect: {e}"))?;
        stream
            .set_write_timeout(Some(Duration::from_millis(600)))
            .ok();
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        if paths.is_empty() {
            stream.write_all(b"\n").map_err(|e| format!("write: {e}"))?;
        } else {
            for p in paths {
                // Send each path on its own line (handles spaces safely).
                stream
                    .write_all(p.as_bytes())
                    .map_err(|e| format!("write: {e}"))?;
                stream.write_all(b"\n").map_err(|e| format!("write: {e}"))?;
            }
        }
        stream.flush().map_err(|e| format!("flush: {e}"))?;
        // Wait for ack; ignore failure.
        let mut ack = [0u8; 4];
        let _ = stream.read(&mut ack);
        Ok(())
    }

    /// Parse CLI args into the first `.mmtl` path (case-insensitive) and the
    /// filtered flag list. Handles quoted paths with spaces from Explorer:
    /// `EasyScanlate.exe "C:\My Projects\proj.mmtl"`.
    pub fn parse_initial_mmtl(args: &[String]) -> Option<String> {
        for raw in args.iter().skip(1) {
            let t = raw.trim().trim_matches('"').trim();
            if t.is_empty() || t.starts_with('-') {
                continue;
            }
            if t.to_ascii_lowercase().ends_with(".mmtl") {
                return Some(t.to_string());
            }
        }
        None
    }

    /// Also collect *all* .mmtl args (for future multi-drop), but current callers
    /// only need the first.
    #[allow(dead_code)]
    pub fn parse_all_mmtl(args: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for raw in args.iter().skip(1) {
            let t = raw.trim().trim_matches('"').trim();
            if t.is_empty() || t.starts_with('-') {
                continue;
            }
            if t.to_ascii_lowercase().ends_with(".mmtl") {
                out.push(t.to_string());
            }
        }
        out
    }

    #[allow(dead_code)]
    pub fn is_mmtl_path(p: &str) -> bool {
        p.trim()
            .trim_matches('"')
            .to_ascii_lowercase()
            .ends_with(".mmtl")
    }

    #[allow(dead_code)]
    pub fn is_mmtl_pathbuf(p: &Path) -> bool {
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("mmtl"))
            .unwrap_or(false)
    }

    // --- window focus helper (best-effort, Windows only) ---------------------

    #[cfg(windows)]
    fn bring_to_front_best_effort() {
        // Use raw Win32 so we avoid a `windows` crate dep. The window title is
        // "EasyScanlate" (set by the app shell). Custom frame still creates a
        // normal top-level HWND with that title for the taskbar.
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn FindWindowW(lpClassName: *const u16, lpWindowName: *const u16) -> *mut std::ffi::c_void;
            fn SetForegroundWindow(hWnd: *mut std::ffi::c_void) -> i32;
            fn ShowWindow(hWnd: *mut std::ffi::c_void, nCmdShow: i32) -> i32;
        }
        const SW_RESTORE: i32 = 9;
        unsafe {
            let title: Vec<u16> = OsStr::new("EasyScanlate")
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
    }

    #[cfg(not(windows))]
    fn bring_to_front_best_effort() {}

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parse_skips_flags() {
            let args = vec![
                "easyscanlate".to_string(),
                "--register".to_string(),
                "a.mmtl".to_string(),
            ];
            assert_eq!(parse_initial_mmtl(&args), Some("a.mmtl".to_string()));
        }
        #[test]
        fn parse_quoted_spaces() {
            let args = vec![
                "easyscanlate".to_string(),
                "\"C:\\My Proj\\a.mmtl\"".to_string(),
            ];
            assert_eq!(
                parse_initial_mmtl(&args),
                Some("C:\\My Proj\\a.mmtl".to_string())
            );
        }
        #[test]
        fn is_mmtl_case_insensitive() {
            assert!(is_mmtl_path("a.MMTL"));
            assert!(is_mmtl_path("\"a.MmTl\""));
            assert!(!is_mmtl_path("a.png"));
        }
        #[test]
        fn single_instance_port_matches_legacy() {
            // Stable across releases so old + new builds still
            // single-instance together (header doc, legacy parity #161).
            assert_eq!(SINGLE_INSTANCE_PORT, 34763);
        }
        #[test]
        fn parse_initial_first_mmtl_only() {
            let args = vec![
                "easyscanlate".to_string(),
                "first.MMTL".to_string(),
                "second.mmtl".to_string(),
            ];
            // First match wins, extension case-insensitive (#161 matrix).
            assert_eq!(
                parse_initial_mmtl(&args),
                Some("first.MMTL".to_string())
            );
            assert_eq!(
                parse_all_mmtl(&args),
                vec!["first.MMTL".to_string(), "second.mmtl".to_string()]
            );
        }
        #[test]
        fn parse_initial_ignores_non_mmtl_bare_paths() {
            let args = vec![
                "easyscanlate".to_string(),
                "notes.txt".to_string(),
                "--headless".to_string(),
                "a.png".to_string(),
                "proj.mmtl".to_string(),
            ];
            assert_eq!(parse_initial_mmtl(&args), Some("proj.mmtl".to_string()));
        }
        #[test]
        fn parse_initial_none_without_mmtl() {
            assert_eq!(parse_initial_mmtl(&["easyscanlate".to_string()]), None);
            let flags_only = vec![
                "easyscanlate".to_string(),
                "--no-single-instance".to_string(),
                "--format".to_string(),
                "json".to_string(),
            ];
            assert_eq!(parse_initial_mmtl(&flags_only), None);
        }
        #[test]
        fn parse_initial_flag_value_quirk_is_legacy_parity() {
            // Legacy parity pin (#161): the parser skips flag tokens but
            // NOT their values, so a ".mmtl" flag value is mistaken for
            // the bare project path. Copied verbatim from the legacy
            // parser; fixing it would change the old binary's surface.
            let args = vec![
                "easyscanlate".to_string(),
                "--output".to_string(),
                "x.mmtl".to_string(),
                "y.mmtl".to_string(),
            ];
            assert_eq!(parse_initial_mmtl(&args), Some("x.mmtl".to_string()));
        }
    }
}

// ---------------------------------------------------------------------------
// Crash reporting (ported from legacy `src/crash.rs`; Iced types stripped)
// ---------------------------------------------------------------------------

mod crash {
    //! Panic panel: native crash dialog with GitHub issue-form reporting.
    //!
    //! Release builds set `windows_subsystem = "windows"` (see `main.rs`), so a
    //! panic would otherwise vanish silently.
    //!
    //! Design (deliberately split across two processes):
    //! - The panic hook [`install_hook`] does only fast, non-blocking work on the
    //!   panicking thread: capture payload + location + backtrace, write a crash
    //!   `.log` to the temp dir, and spawn a detached reporter child
    //!   (`easyscanlate --crash-report <log>`). It never shows UI itself —
    //!   blocking a `MessageBox` inside the hook deadlocks when the panicking
    //!   thread is the GPUI/winit UI thread.
    //! - The reporter child ([`run_reporter_if_requested`], handled before
    //!   Velopack / single-instance / GPUI in `main`) reads the log, shows a
    //!   minimal native dialog (`rfd`), and on "Yes" opens a prefilled
    //!   `bug_report.yml` issue form in the browser.
    //!
    //! No auto-upload: GitHub issues need user auth, so we only open a prefilled
    //! form URL (`?template=bug_report.yml&<id>=...` — `id` is the canonical
    //! prefill key for issue forms) via `open::that`. No new dependencies:
    //! only `std` + the already-present `rfd` and `open` crates.

    use std::panic::AssertUnwindSafe;
    use std::sync::atomic::{AtomicBool, Ordering};

    const ISSUE_BASE: &str = "https://github.com/Liiesl/EasyScanlate/issues/new";
    const ISSUE_TEMPLATE: &str = "bug_report.yml";
    /// CLI flag for the detached reporter child. Handled first in `main()`.
    pub const CRASH_REPORT_ARG: &str = "--crash-report";
    /// Hidden self-test flag: `easyscanlate --crash-test` panics on purpose so
    /// the hook → log → reporter dialog path can be exercised manually.
    pub const CRASH_TEST_ARG: &str = "--crash-test";
    /// Marker separating headers from the backtrace in the crash log. The
    /// reporter parses the log back with [`CrashReport::from_log_text`].
    const BACKTRACE_MARKER: &str = "\nbacktrace:\n";
    /// Browsers / GitHub reject very long URLs; keep the whole URL under this.
    const MAX_URL_LEN: usize = 8000;
    /// Traceback is the longest field — cap it first so the URL stays valid.
    /// Full backtrace is always preserved in the local crash `.log`.
    const MAX_TRACEBACK_CHARS: usize = 4000;
    /// Native dialog text must stay short; full details live in the log file.
    const MAX_DIALOG_CHARS: usize = 900;
    /// Traceback excerpt shown in the dialog body (full backtrace is in the log).
    const MAX_DIALOG_TRACEBACK_CHARS: usize = 600;
    /// Crash dialog buttons: "Report issue" opens the prefilled GitHub form,
    /// "OK" just dismisses.
    const REPORT_BUTTON: &str = "Report issue";
    const DISMISS_BUTTON: &str = "OK";

    /// Guard against recursive panics inside the hook itself (hook work must
    /// never spawn a second reporter).
    static IN_HOOK: AtomicBool = AtomicBool::new(false);

    /// Install the panic hook. Call once in `main()` after the
    /// `--crash-report` early-exit (so the reporter child never re-spawns)
    /// and before everything else, so every later panic is caught.
    pub fn install_hook() {
        std::panic::set_hook(Box::new(|info| {
            // Only one reporter ever: a nested panic just logs to stderr.
            if IN_HOOK.swap(true, Ordering::SeqCst) {
                eprintln!("[crash] recursive panic while handling: {info}");
                return;
            }
            handle_panic_info(info);
        }));
    }

    /// Early CLI handling for the detached reporter child. Call at the very top
    /// of `main()`, before Velopack / single-instance / GPUI. Returns `Some`
    /// when this process IS the reporter (caller must return immediately);
    /// `None` for normal startup.
    pub fn run_reporter_if_requested(args: &[String]) -> Option<()> {
        let pos = args.iter().position(|a| a == CRASH_REPORT_ARG)?;
        let log_path = args.get(pos + 1).cloned().unwrap_or_default();
        Some(run_reporter(&log_path))
    }

    // ---------------------------------------------------------------------------
    // Panic-hook side (fast, non-blocking — never shows UI here)
    // ---------------------------------------------------------------------------

    fn handle_panic_info(info: &std::panic::PanicHookInfo<'_>) {
        // Everything is best-effort: the hook must never panic itself.
        // (`AssertUnwindSafe`: the hook closure only reads the panic info and
        // writes a file / spawns a child — no shared mutable state involved.)
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let report = CrashReport::from_panic_info(info);
            let log_path = write_crash_log(&report.full_text());
            if let Some(path) = log_path.as_deref() {
                spawn_reporter(path);
            }
            // `eprintln!` is invisible in release (no console) but helps debug runs.
            eprintln!("[crash] {}", report.short_message());
            if let Some(path) = log_path.as_deref() {
                eprintln!("[crash] log saved to: {path}");
            }
        }));
    }

    /// Spawn a detached `easyscanlate --crash-report <log>` child that owns the
    /// dialog. Fire-and-forget: never wait, never propagate errors.
    fn spawn_reporter(log_path: &str) {
        let _ = std::panic::catch_unwind(|| {
            let exe = std::env::current_exe()?;
            std::process::Command::new(exe)
                .arg(CRASH_REPORT_ARG)
                .arg(log_path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            Ok::<(), std::io::Error>(())
        });
    }

    // ---------------------------------------------------------------------------
    // Reporter-child side (normal process context — may block on UI)
    // ---------------------------------------------------------------------------

    fn run_reporter(log_path: &str) {
        let text = std::fs::read_to_string(log_path).unwrap_or_else(|_| {
            format!(
                "EasyScanlate crash report\nversion: {}\nlocation: unknown\nmessage: (could not read log: {log_path})\n",
                app_version(),
            )
        });
        let report = CrashReport::from_log_text(&text);
        show_dialog(
            &report,
            if log_path.is_empty() {
                None
            } else {
                Some(log_path)
            },
        );
    }

    // ---------------------------------------------------------------------------
    // Report model
    // ---------------------------------------------------------------------------

    struct CrashReport {
        message: String,
        location: String,
        thread: String,
        backtrace: String,
    }

    impl CrashReport {
        fn from_panic_info(info: &std::panic::PanicHookInfo<'_>) -> Self {
            let payload = info.payload();
            let message = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "Unknown panic payload".to_string()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown location".to_string());
            let thread = std::thread::current()
                .name()
                .unwrap_or("<unnamed>")
                .to_string();
            let backtrace = std::backtrace::Backtrace::force_capture().to_string();
            Self {
                message,
                location,
                thread,
                backtrace,
            }
        }

        /// Re-parse a log written by [`CrashReport::full_text`]. All fields fall
        /// back to placeholders so a corrupt log still yields a dialog.
        fn from_log_text(text: &str) -> Self {
            let (head, backtrace) = match text.split_once(BACKTRACE_MARKER) {
                Some((h, b)) => (h, b.trim_end().to_string()),
                None => (text, String::new()),
            };
            let field = |name: &str| {
                head.lines()
                    .find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()))
            };
            Self {
                message: field("message: ").unwrap_or_else(|| "Unknown error".to_string()),
                location: field("location: ").unwrap_or_else(|| "unknown".to_string()),
                thread: field("thread: ").unwrap_or_else(|| "unknown".to_string()),
                backtrace,
            }
        }

        /// First line of the panic, capped for dialog titles / issue titles.
        fn short_message(&self) -> String {
            let first = self.message.lines().next().unwrap_or("Unknown error").trim();
            truncate_chars(first, 200)
        }

        fn full_text(&self) -> String {
            format!(
                "EasyScanlate crash report\n\
                 version: {}\n\
                 os: {} ({})\n\
                 arch: {}\n\
                 thread: {}\n\
                 location: {}\n\
                 message: {}\n\
                 {BACKTRACE_MARKER}{}\n",
                app_version(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                std::env::consts::ARCH,
                self.thread,
                self.location,
                self.message,
                self.backtrace,
            )
        }
    }

    // ---------------------------------------------------------------------------
    // Dialog + log + issue URL (best-effort side effects)
    // ---------------------------------------------------------------------------

    fn show_dialog(report: &CrashReport, log_path: Option<&str>) {
        let log_line = log_path.unwrap_or("temp dir (write failed)");
        let body = format!(
            "EasyScanlate crashed unexpectedly.\n\n{}\n\nCrash log saved to:\n{}\n\n{}",
            truncate_chars(&report.short_message(), MAX_DIALOG_CHARS),
            log_line,
            truncate_chars(report.backtrace.trim(), MAX_DIALOG_TRACEBACK_CHARS),
        );
        // `rfd` MessageBoxW is sync/native. This runs either in the reporter
        // child or after the event loop already returned — never on a panicking
        // GPUI thread — so no event-loop deadlock. Best-effort: never propagate.
        // Custom labels need rfd's `common-controls-v6` feature (TaskDialog);
        // without it this falls back to stock OK/Cancel and returns `Ok`/`Cancel`
        // instead of `Custom`, so only `Custom(REPORT_BUTTON)` reports.
        let choice = std::panic::catch_unwind(|| {
            rfd::MessageDialog::new()
                .set_title("EasyScanlate crashed")
                .set_description(&body)
                .set_level(rfd::MessageLevel::Error)
                .set_buttons(rfd::MessageButtons::OkCancelCustom(
                    REPORT_BUTTON.to_string(),
                    DISMISS_BUTTON.to_string(),
                ))
                .show()
        });
        let wants_report = matches!(
            choice,
            Ok(rfd::MessageDialogResult::Custom(ref label)) if label == REPORT_BUTTON
        );
        if wants_report {
            let url = build_issue_url(report);
            let _ = open::that(&url);
        }
    }

    /// Write the full report to `%TEMP%/easyscanlate-crash-<unix_secs>.log`.
    /// Returns the path as a string for display, or `None` on any failure.
    fn write_crash_log(full_text: &str) -> Option<String> {
        let result = std::panic::catch_unwind(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!("easyscanlate-crash-{secs}.log"));
            std::fs::write(&path, full_text)?;
            Ok::<String, std::io::Error>(path.to_string_lossy().into_owned())
        });
        result.ok().and_then(|r| r.ok())
    }

    // ---------------------------------------------------------------------------
    // Prefilled `bug_report.yml` issue-form URL
    // ---------------------------------------------------------------------------

    fn app_version() -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn running_mode() -> &'static str {
        if cfg!(debug_assertions) {
            "Self-compiled (Cargo)"
        } else {
            "Precompiled (Release)"
        }
    }

    /// Human-readable OS label matching the `os` dropdown options in
    /// `.github/ISSUE_TEMPLATE/bug_report.yml`, so the user can set the dropdown
    /// to the value shown in `additional-info`.
    fn map_os() -> &'static str {
        match std::env::consts::OS {
            "windows" => "Windows 11",
            "macos" => "macOS 14+",
            "linux" => "Linux Ubuntu 22.04+",
            _ => "Other",
        }
    }

    /// Human-readable arch label matching the `arch` dropdown options (same
    /// reason as [`map_os`]).
    fn map_arch() -> &'static str {
        match std::env::consts::ARCH {
            "x86_64" => "x86_64",
            "aarch64" => "ARM64",
            "arm" => "ARM",
            _ => "Unknown",
        }
    }

    fn build_issue_url(report: &CrashReport) -> String {
        // `id` keys are the canonical prefill keys for issue forms
        // (see `.github/ISSUE_TEMPLATE/bug_report.yml`). NOTE: only `input` and
        // `textarea` fields accept prefills — `dropdown` params (`os`, `arch`,
        // `running-mode`, `error-type`) are silently ignored by GitHub and show
        // "None", so those auto-detected values are embedded in `additional-info`
        // (a textarea) instead. Verified against the live form.
        let traceback = truncate_chars(&report.backtrace, MAX_TRACEBACK_CHARS);
        let mut fields: Vec<(&str, String)> = vec![
            ("template", ISSUE_TEMPLATE.to_string()),
            (
                "title",
                format!(
                    "[BUG] panic: {}",
                    truncate_chars(&report.short_message(), 80)
                ),
            ),
            (
                "error-details",
                format!("{}\n\nat {}", report.message, report.location),
            ),
            ("traceback", format!("```\n{traceback}\n```")),
            (
                "os-details",
                format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
            ),
            ("app-version", app_version()),
            (
                "additional-info",
                format!(
                    "Auto-detected (please set the dropdowns above to match): OS = {} [{} / {}], Architecture = {}, Running Mode = {}, Severity = critical.",
                    map_os(),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    map_arch(),
                    running_mode(),
                ),
            ),
            // NOTE: `context` ("What were you doing when the error occurred?")
            // is intentionally NOT prefilled — only the user can answer that.
        ];
        // Shrink the longest field until the whole URL fits browser limits.
        let mut url = encode_issue_url(&fields);
        while url.len() > MAX_URL_LEN {
            let Some(entry) = fields.iter_mut().find(|(k, _)| *k == "traceback") else {
                break;
            };
            if entry.1.len() < 256 {
                break;
            }
            let keep = entry.1.len() / 2;
            entry.1.truncate(keep);
            url = encode_issue_url(&fields);
        }
        url
    }

    fn encode_issue_url(fields: &[(&str, String)]) -> String {
        let mut out = String::from(ISSUE_BASE);
        out.push('?');
        for (i, (k, v)) in fields.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(k);
            out.push('=');
            out.push_str(&percent_encode(v));
        }
        out
    }

    /// Percent-encode a query value (RFC 3986 unreserved set left as-is).
    /// Local helper so the root crate needs no extra `url` dependency.
    fn percent_encode(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char);
                }
                _ => {
                    out.push('%');
                    out.push_str(&format!("{b:02X}"));
                }
            }
        }
        out
    }

    fn truncate_chars(s: &str, max: usize) -> String {
        if s.chars().count() <= max {
            return s.to_string();
        }
        let truncated: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{truncated}…")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn sample_report() -> CrashReport {
            CrashReport {
                message: "boom".to_string(),
                location: "src/main.rs:1:1".to_string(),
                thread: "main".to_string(),
                backtrace: "stack line 1\nstack line 2".to_string(),
            }
        }

        #[test]
        fn log_roundtrip_preserves_fields() {
            let report = sample_report();
            let parsed = CrashReport::from_log_text(&report.full_text());
            assert_eq!(parsed.message, report.message);
            assert_eq!(parsed.location, report.location);
            assert_eq!(parsed.thread, report.thread);
            assert_eq!(parsed.backtrace, report.backtrace);
        }

        #[test]
        fn corrupt_log_falls_back_to_placeholders() {
            let parsed = CrashReport::from_log_text("garbage");
            assert_eq!(parsed.message, "Unknown error");
            assert_eq!(parsed.location, "unknown");
            assert_eq!(parsed.thread, "unknown");
            assert_eq!(parsed.backtrace, "");
        }

        #[test]
        fn percent_encode_keeps_unreserved() {
            assert_eq!(percent_encode("a b:c/d_e-f.~"), "a%20b%3Ac%2Fd_e-f.~");
        }

        #[test]
        fn truncate_caps_with_ellipsis() {
            let out = truncate_chars("abcdef", 4);
            assert_eq!(out, "abc…");
            assert_eq!(truncate_chars("abc", 4), "abc");
        }

        #[test]
        fn issue_url_is_filled_and_capped() {
            let url = build_issue_url(&sample_report());
            assert!(url.starts_with("https://github.com/Liiesl/EasyScanlate/issues/new?"));
            assert!(url.contains("template=bug_report.yml"));
            assert!(url.contains("panic%3A%20boom") || url.contains("panic:"));
            assert!(url.len() <= MAX_URL_LEN);
        }
    }
}

// ---------------------------------------------------------------------------
// Error-test self-test (ported from legacy "src/app/error.rs")
// ---------------------------------------------------------------------------

mod error_test {
    //! Hidden "--error-test" self-test: shows the sample non-panic
    //! error dialog sync, before GPUI starts, and exits (legacy
    //! "run_error_test_if_requested" with Iced types stripped; the
    //! in-window error dialogs themselves live in the shell, #160).
    //! Kept in the legacy position in "run" -- after the
    //! "--crash-test" panic check, before the CLI fast paths -- so
    //! precedence matches the old binary exactly. This was the one
    //! legacy "main" step the #87 port dropped (#161 parity audit).

    /// Hidden self-test flag: "easyscanlate --error-test" shows a sample
    /// non-panic error dialog (sync, before GPUI starts — safe) and exits.
    pub const ERROR_TEST_ARG: &str = "--error-test";
    /// "Copy details" custom button label.
    const COPY_BUTTON: &str = "Copy details";
    /// Dismiss button label.
    const DISMISS_BUTTON: &str = "OK";
    /// Native dialog text must stay short; full details go to stderr.
    /// Mirrors legacy error.rs (and crash.rs MAX_DIALOG_CHARS).
    const MAX_DIALOG_CHARS: usize = 900;

    /// Whether "--error-test" was passed (pure predicate; the dialog
    /// itself blocks on a native window and never runs in CI).
    pub fn requested(args: &[String]) -> bool {
        args.iter().any(|a| a == ERROR_TEST_ARG)
    }

    /// Early CLI handling for "--error-test". Called in "run" after the
    /// crash-test check, before GPUI starts (sync dialog is safe there —
    /// no event loop to deadlock). Returns "Some" when the flag was
    /// present (the caller then exits without starting the shell).
    pub fn run_error_test_if_requested(args: &[String]) -> Option<()> {
        if !requested(args) {
            return None;
        }
        let title = "Sample error";
        let body = dialog_body(
            title,
            "This is what a failure dialog looks like. Real details appear here.",
        );
        let choice = rfd::MessageDialog::new()
            .set_title(title)
            .set_description(&body)
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::OkCancelCustom(
                COPY_BUTTON.to_string(),
                DISMISS_BUTTON.to_string(),
            ))
            .show();
        if matches!(
            choice,
            rfd::MessageDialogResult::Custom(ref label) if label == COPY_BUTTON
        ) {
            eprintln!("[error-test] Copy pressed (no clipboard before GPUI starts)");
        }
        Some(())
    }

    /// Dialog body: details only (the title is already in the title
    /// bar); a truncation note appears only when the text was cut.
    /// Ported from legacy "src/app/error.rs" dialog_body.
    fn dialog_body(title: &str, details: &str) -> String {
        let base = if details.trim().is_empty() {
            title
        } else {
            details
        };
        if base.chars().count() <= MAX_DIALOG_CHARS {
            return base.to_string();
        }
        format!(
            "{}\n\nTruncated — “{COPY_BUTTON}” has the rest.",
            truncate_chars(base, MAX_DIALOG_CHARS)
        )
    }

    fn truncate_chars(s: &str, max: usize) -> String {
        if s.chars().count() <= max {
            return s.to_string();
        }
        let truncated: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{truncated}…")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn error_test_arg_matches_legacy() {
            assert_eq!(ERROR_TEST_ARG, "--error-test");
        }

        #[test]
        fn requested_detects_flag_anywhere() {
            let with = vec!["easyscanlate".to_string(), "--error-test".to_string()];
            assert!(requested(&with));
            let without = vec!["easyscanlate".to_string(), "--help".to_string()];
            assert!(!requested(&without));
        }

        #[test]
        fn dialog_body_short_details_pass_through() {
            // Legacy dialog_body: short details are the body verbatim.
            assert_eq!(
                dialog_body("Sample error", "Real details appear here."),
                "Real details appear here."
            );
            // Empty/blank details fall back to the title.
            assert_eq!(dialog_body("Sample error", "  "), "Sample error");
        }

        #[test]
        fn dialog_body_truncation_note_only_when_cut() {
            let long = "x".repeat(MAX_DIALOG_CHARS + 10);
            let body = dialog_body("Sample error", &long);
            // Legacy dialog_body verbatim: truncate_chars keeps
            // MAX_DIALOG_CHARS - 1 chars plus the ellipsis, then the
            // truncation note (which can make the body longer than a
            // barely-over-limit input — that is the legacy shape).
            let expected = format!(
                "{}…\n\nTruncated — “{COPY_BUTTON}” has the rest.",
                "x".repeat(MAX_DIALOG_CHARS - 1)
            );
            assert_eq!(body, expected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_text_matches_legacy_format() {
        assert_eq!(
            version_text(),
            format!("easyscanlate {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn help_text_lists_all_cli_flags() {
        let help = help_text();
        for flag in [
            "-h, --help",
            "-V, --version",
            "--register",
            "--unregister",
            "--check-assoc",
            "--headless",
            "--no-single-instance",
            "--input <PATH>",
            "--output <DIR>",
            "--format <FMT>",
        ] {
            assert!(help.contains(flag), "help text missing {flag}");
        }
        assert!(
            help.contains(&single_instance::SINGLE_INSTANCE_PORT.to_string()),
            "help text must name the single-instance port"
        );
    }

    #[test]
    fn flag_value_accepts_space_and_equals_forms() {
        let args: Vec<String> = ["easyscanlate", "--input", "a.mmtl", "--output=out/"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(flag_value(&args, "--input").as_deref(), Some("a.mmtl"));
        assert_eq!(flag_value(&args, "--output").as_deref(), Some("out/"));
        assert_eq!(flag_value(&args, "--format"), None);
    }

    #[test]
    fn headless_result_json_existing_file_is_byte_stable() {
        let out = headless_result_json("proj.mmtl", true, Some(3), &None, "json");
        assert_eq!(
            out,
            format!(
                "{{\"ok\":true,\"input\":\"proj.mmtl\",\"exists\":true,\"image_count\":3,\"output\":null,\"format\":\"json\",\"version\":\"{}\"}}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn headless_result_json_missing_input_is_byte_stable() {
        let out = headless_result_json("", false, None, &Some("out/".to_string()), "json");
        assert_eq!(
            out,
            format!(
                "{{\"ok\":false,\"input\":\"\",\"exists\":false,\"image_count\":null,\"output\":\"out/\",\"format\":\"json\",\"version\":\"{}\"}}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn headless_error_json_is_byte_stable() {
        assert_eq!(
            headless_error_json("x.mmtl", "bad zip"),
            "{\"ok\":false,\"input\":\"x.mmtl\",\"error\":\"bad zip\"}"
        );
    }

    #[test]
    fn flag_value_missing_and_empty_values() {
        // "--input" as the last token has no value (legacy get_value
        // returned the next token or None); "--input=" is Some("").
        let trailing: Vec<String> = ["easyscanlate", "--input"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(flag_value(&trailing, "--input"), None);
        let empty_eq: Vec<String> = ["easyscanlate", "--input="]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(flag_value(&empty_eq, "--input").as_deref(), Some(""));
    }

    #[test]
    fn flag_value_consumes_next_token_even_if_flag_like() {
        // Legacy parity pin (#161): values are the next token verbatim,
        // even when it looks like another flag. The old binary's
        // get_value closure behaved exactly this way.
        let args: Vec<String> = ["easyscanlate", "--input", "--output", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            flag_value(&args, "--input").as_deref(),
            Some("--output")
        );
    }

    #[test]
    fn headless_result_json_existing_but_unreadable_is_not_ok() {
        // ok requires exists AND a loaded image_count (#161 matrix):
        // an existing file whose load failed the probe is not ok.
        let out = headless_result_json("proj.mmtl", true, None, &None, "json");
        assert_eq!(
            out,
            format!(
                "{{\"ok\":false,\"input\":\"proj.mmtl\",\"exists\":true,\"image_count\":null,\"output\":null,\"format\":\"json\",\"version\":\"{}\"}}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn headless_result_json_escapes_input() {
        let out = headless_result_json("a\"b.mmtl", false, None, &None, "json");
        assert!(
            out.contains("\"input\":\"a\\\"b.mmtl\""),
            "input must be JSON-escaped: {out}"
        );
    }

    #[test]
    fn crash_hidden_arg_constants_match_legacy() {
        assert_eq!(crash::CRASH_REPORT_ARG, "--crash-report");
        assert_eq!(crash::CRASH_TEST_ARG, "--crash-test");
    }
}