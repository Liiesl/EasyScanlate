//! Advanced settings tab (issue #116, plan section 8.5).
//!
//! Serves the Advanced and Updates navigation tabs (the
//! #110 registration in tabs/mod.rs). This replaces the
//! #110 stub with the real controls for every advanced /
//! paths / updates setting the legacy Iced cards and the
//! settings crate actually have (ui/src/settings.rs
//! 'advanced_cards' / 'updates_cards', settings/src/lib.rs
//! 'Settings'), in legacy order within each section.
//!
//! Parity checklist (checked against the legacy cards and
//! the settings crate; anything without backing is named
//! here instead of being invented):
//!
//! - 'auto_check_updates: bool' (default true) -- legacy
//!   Updates-card checkbox "Check for updates on startup".
//!   Switch here; each change writes once through the
//!   shell-owned 'Entity<SettingsState>' (ADR-0001 D7).
//!   Yes.
//! - Current version + manual check -- legacy Updates
//!   card lines ("Current version: ...", "Check again" /
//!   "Check for updates", "Checks GitHub for new
//!   releases."). The version and the check come from the
//!   shell-owned 'UpdaterHandle' (#102 services: stateless
//!   Velopack port behind windows/updates, stub elsewhere).
//!   With no wired flow the check runs here status-only
//!   (#116 boundary); the shell wires its UpdateFlow
//!   (#158, set_update_flow) and this card then delegates
//!   check/download/apply to that one flow and mirrors its
//!   machine status (including offline failures). Yes.
//! - Update channel -- no backing: 'Settings' has no
//!   channel field and the services updater's GitHub
//!   source is a single fixed release feed with no channel
//!   argument. There is no channel control to port; the
//!   Updates card keeps the legacy helper text instead.
//! - Model / cache / output paths -- no backing as
//!   persisted settings: 'Settings' contains no path
//!   fields at all (verified field by field), and there is
//!   no output-directory setting (export destinations are
//!   chosen per export). The derived locations the app
//!   really uses are shown read-only instead:
//!   'models_dir()' (model downloads), 'autosave_root()'
//!   (the autosave store, the cache-like location), and
//!   'config_file_path()'. A folder/file picker would have
//!   no persisted destination to write into, so each row
//!   gets an Open action plus inline validation (exists /
//!   not created yet / wrong kind) rather than a fake
//!   picker. Yes, as derived-path display.
//! - File association -- no 'Settings' field; the state
//!   lives in the per-user registry via the preflight
//!   assoc port ('--check-assoc' / '--register' /
//!   '--unregister', crates/app/src/preflight.rs). The
//!   Switch reflects that seam's current state and toggles
//!   through register/unregister; stub builds (non-Windows
//!   or file-assoc off) show the seam's error inline and
//!   keep the reflected state. This issue builds no
//!   association implementation of its own (out of scope);
//!   it consumes the existing port. Yes.
//! - Log level -- no backing: no 'Settings' field, and the
//!   GPUI binary configures no logger (no env_logger /
//!   tracing / LevelFilter setup under crates/app/src or
//!   settings/src). Nothing exists to represent; no dead
//!   select is invented for it.
//! - Diagnostics actions -- legacy has no diagnostics
//!   card; the GPUI tab adds the two safe, useful ones:
//!   Copy diagnostics (version + paths + toggle states to
//!   the clipboard for a bug report) and Open per path
//!   row. Yes.
//! - Legacy Advanced "Translation transfer" (export /
//!   import a profile as XML) is an action on the open
//!   project, not a setting: 'advanced_cards' reads
//!   'UiState::project()' (profiles, visible entries) and
//!   the transfer events. 'SettingsView' holds no project
//!   handle and the GPUI tree has no transfer
//!   implementation yet, so it cannot be represented here
//!   without new project wiring owned elsewhere. Named
//!   here as the one legacy Advanced behavior this tab
//!   does not port.
//!
//! Ownership (ADR-0001 D7, plan section 8.5): 'AdvancedTab'
//! is a retained entity, not the #110 RenderOnce stub --
//! SettingsView owns the one handle, created once there
//! with the shell-owned settings entity and a copy of the
//! shell-owned 'UpdaterHandle'. The section (Advanced vs
//! Updates) follows the active navigation tab through
//! 'set_section'. Values live in the shell-owned
//! 'Entity<SettingsState>'; the only persisted write here
//! is 'auto_check_updates', through 'SettingsState::update'
//! (one call persists once, notifies once; a no-change
//! toggle writes nothing). The tab subscribes to settings
//! Changed and re-renders; the Switch is controlled from
//! the snapshot at render time, so external changes show
//! up without retained control state to sync.
//!
//! The #110 'AdvancedTabStub' below is retained only so
//! tabs::render_stub_by_id stays uniform for the modules
//! that are still stubs (Inpaint precedent); it constructs
//! nothing and reads nothing. SettingsView renders this
//! entity directly for the Advanced and Updates tabs.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::InteractiveElement as _;
use gpui_kit::*;

use crate::platform::updater::{FailurePhase, UpdateFlow, UpdatePhase};
use crate::settings_state::{SettingsState, SettingsStateEvent};
use crate::shell::services::UpdaterHandle;

use super::super::navigation::SettingsTab;
use super::super::registry::{ControlKind, FieldDescriptor, FieldValidation, FieldValue};

/// Tab heading (legacy Advanced card title).
pub(crate) const TAB_TITLE: &str = "Advanced";
/// Updates heading (legacy Updates card title).
pub(crate) const UPDATES_TITLE: &str = "Updates";
/// Paths card heading.
const PATHS_CARD_TITLE: &str = "Paths";
/// Paths card subtitle.
const PATHS_CARD_SUBTITLE: &str = "Where EasyScanlate keeps its files";
/// 'models_dir' row label.
const MODELS_LABEL: &str = "Models folder";
/// 'autosave_root' row label.
const AUTOSAVE_LABEL: &str = "Autosave folder";
/// 'config_file_path' row label.
const CONFIG_LABEL: &str = "Config file";
/// File-association card heading.
const ASSOC_CARD_TITLE: &str = "File association";
/// File-association card subtitle.
const ASSOC_CARD_SUBTITLE: &str = "Open .mmtl projects with EasyScanlate";
/// 'file_association' control label.
const ASSOC_LABEL: &str = "Associate .mmtl files";
/// File-association helper (legacy CLI wording).
const ASSOC_HELPER: &str =
    "Double-clicking a .mmtl project opens it in EasyScanlate.";
/// Diagnostics card heading.
const DIAGNOSTICS_CARD_TITLE: &str = "Diagnostics";
/// Diagnostics helper.
const DIAGNOSTICS_HELPER: &str =
    "Copy the app version and folder locations for a bug report.";
/// 'auto_check_updates' control label (legacy wording).
const AUTO_CHECK_LABEL: &str = "Check for updates on startup";
/// Auto-check helper (legacy wording).
const AUTO_CHECK_HELPER: &str = "When this is on, we check for a new version when the app starts and let you know when one is ready.";
/// Manual-check button label (legacy wording).
const CHECK_LABEL: &str = "Check for updates";
/// Status line when no check has run yet (legacy wording).
const STATUS_IDLE: &str = "Checks GitHub for new releases.";
/// Status line while the background check runs.
const STATUS_CHECKING: &str = "Checking for updates\u{2026}";
/// Status line after a check found nothing (legacy wording).
const STATUS_UP_TO_DATE: &str = "You're up to date.";
/// Status line after a check found a release (local
/// fallback path; the wired flow path renders its own).
const STATUS_AVAILABLE: &str = "An update is available.";
/// Status line in stub builds (no Velopack linked).
const STATUS_DISABLED: &str = "Updates are not available in this build.";

/// Debug selector for the models-folder path row.
pub(crate) const MODELS_PATH_SELECTOR: &str = "advanced-models-path";
/// Debug selector for the autosave-folder path row.
pub(crate) const AUTOSAVE_PATH_SELECTOR: &str = "advanced-autosave-path";
/// Debug selector for the config-file path row.
pub(crate) const CONFIG_PATH_SELECTOR: &str = "advanced-config-path";
/// Debug selector for the Updates card.
pub(crate) const UPDATES_CARD_SELECTOR: &str = "advanced-updates-card";
/// Debug selector for the flow Download action (Updates card).
pub(crate) const DOWNLOAD_UPDATE_SELECTOR: &str = "advanced-download-update";
/// Debug selector for the flow Restart action (Updates card).
pub(crate) const RESTART_UPDATE_SELECTOR: &str = "advanced-restart-update";
/// Debug selector for the flow Cancel-download action.
pub(crate) const CANCEL_UPDATE_SELECTOR: &str = "advanced-cancel-update";
/// Debug selector for the flow Retry action (Updates card).
pub(crate) const RETRY_UPDATE_SELECTOR: &str = "advanced-retry-update";
/// Debug selector for the Advanced (paths) section.
pub(crate) const ADVANCED_SECTION_SELECTOR: &str = "advanced-paths-section";

/// What sort of filesystem entry a shown path must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathExpectation {
    /// A directory (models / autosave folders).
    Folder,
    /// A regular file (the config file).
    File,
}

/// Inline validation outcome for a derived path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathValidation {
    /// The path exists with the expected kind.
    Exists,
    /// The path does not exist yet (created on first use).
    Missing,
    /// The path exists but as the other kind.
    WrongKind,
}

/// Validate 'path' against 'expect' on the real filesystem.
fn validate_path(path: &Path, expect: PathExpectation) -> PathValidation {
    match expect {
        PathExpectation::Folder => {
            if path.is_dir() {
                PathValidation::Exists
            } else if path.exists() {
                PathValidation::WrongKind
            } else {
                PathValidation::Missing
            }
        }
        PathExpectation::File => {
            if path.is_file() {
                PathValidation::Exists
            } else if path.exists() {
                PathValidation::WrongKind
            } else {
                PathValidation::Missing
            }
        }
    }
}

/// The inline line shown under a path row.
fn validation_message(validation: PathValidation, expect: PathExpectation) -> &'static str {
    match (validation, expect) {
        (PathValidation::Exists, _) => "Exists.",
        (PathValidation::Missing, PathExpectation::Folder) => {
            "Not created yet \u{2014} it is created on first use."
        }
        (PathValidation::Missing, PathExpectation::File) => "Not created yet.",
        (PathValidation::WrongKind, PathExpectation::Folder) => {
            "This path exists but is not a folder."
        }
        (PathValidation::WrongKind, PathExpectation::File) => {
            "This path exists but is not a file."
        }
    }
}

/// Manual update-check lifecycle shown on the Updates card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum UpdateCheckStatus {
    /// No check has run in this tab session yet.
    #[default]
    Idle,
    /// A background check is in flight.
    Checking,
    /// The last check found no newer release.
    UpToDate,
    /// The last check found a newer release.
    Available,
}

/// The Updates-card status line for 'status' in a build
/// where updates are enabled ('enabled') or stubbed out.
fn update_status_text(enabled: bool, status: UpdateCheckStatus) -> &'static str {
    if !enabled {
        return STATUS_DISABLED;
    }
    match status {
        UpdateCheckStatus::Idle => STATUS_IDLE,
        UpdateCheckStatus::Checking => STATUS_CHECKING,
        UpdateCheckStatus::UpToDate => STATUS_UP_TO_DATE,
        UpdateCheckStatus::Available => STATUS_AVAILABLE,
    }
}

/// Bug-report text copied by the Diagnostics action: the
/// version, the three derived paths, and the two toggle
/// states a supporter needs. Pure so the format is pinned
/// by tests without a clipboard.
fn diagnostics_text(
    current_version: &str,
    config_file: &Path,
    models_dir: &Path,
    autosave_root: &Path,
    auto_check_updates: bool,
    file_association: bool,
    updates_enabled: bool,
) -> String {
    format!(
        "EasyScanlate diagnostics\n\
         Version: {current_version}\n\
         Config file: {}\n\
         Models folder: {}\n\
         Autosave folder: {}\n\
         Check for updates on startup: {auto_check_updates}\n\
         .mmtl file association: {file_association}\n\
         Updates available in this build: {updates_enabled}\n",
        config_file.display(),
        models_dir.display(),
        autosave_root.display(),
    )
}

// Descriptor value accessors for the registry. The path
// accessors ignore the snapshot: the locations are derived
// by the settings crate, not stored in it (see module
// parity notes).

fn models_dir_value(_settings: &easyscanlate_settings::Settings) -> FieldValue {
    FieldValue::Text(
        easyscanlate_settings::models_dir()
            .to_string_lossy()
            .into_owned(),
    )
}

fn autosave_root_value(_settings: &easyscanlate_settings::Settings) -> FieldValue {
    FieldValue::Text(
        easyscanlate_settings::autosave_root()
            .to_string_lossy()
            .into_owned(),
    )
}

fn config_file_value(_settings: &easyscanlate_settings::Settings) -> FieldValue {
    FieldValue::Text(
        easyscanlate_settings::config_file_path()
            .to_string_lossy()
            .into_owned(),
    )
}

/// File-association descriptor reader. The live state is
/// not in 'Settings' (it is the preflight assoc seam's
/// registry state, read by the entity), so this constant
/// exists only so search can discover the field; the
/// entity Switch never reads it.
fn file_association_value(_settings: &easyscanlate_settings::Settings) -> FieldValue {
    FieldValue::Bool(false)
}

fn auto_check_updates_value(settings: &easyscanlate_settings::Settings) -> FieldValue {
    FieldValue::Bool(settings.auto_check_updates)
}

/// Field descriptors owned by this tab, in render order
/// (Advanced section first, then Updates -- legacy order).
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[
    FieldDescriptor {
        id: "models_dir",
        label: "Models folder",
        tab: SettingsTab::Advanced,
        keywords: &["advanced", "paths", "models", "model", "folder", "download"],
        control_kind: ControlKind::PathInput,
        validation: FieldValidation::NonEmpty,
        value_accessor: models_dir_value,
    },
    FieldDescriptor {
        id: "autosave_root",
        label: "Autosave folder",
        tab: SettingsTab::Advanced,
        keywords: &["advanced", "paths", "autosave", "cache", "folder"],
        control_kind: ControlKind::PathInput,
        validation: FieldValidation::NonEmpty,
        value_accessor: autosave_root_value,
    },
    FieldDescriptor {
        id: "config_file_path",
        label: "Config file",
        tab: SettingsTab::Advanced,
        keywords: &["advanced", "paths", "config", "settings", "file"],
        control_kind: ControlKind::PathInput,
        validation: FieldValidation::NonEmpty,
        value_accessor: config_file_value,
    },
    FieldDescriptor {
        id: "file_association",
        label: "Associate .mmtl files",
        tab: SettingsTab::Advanced,
        keywords: &[
            "advanced",
            "file",
            "association",
            "associate",
            "mmtl",
            "double-click",
            "register",
        ],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: file_association_value,
    },
    FieldDescriptor {
        id: "auto_check_updates",
        label: "Check for updates on startup",
        tab: SettingsTab::Updates,
        keywords: &[
            "updates",
            "update",
            "auto",
            "automatic",
            "startup",
            "check",
            "github",
            "release",
        ],
        control_kind: ControlKind::Switch,
        validation: FieldValidation::None,
        value_accessor: auto_check_updates_value,
    },
    FieldDescriptor {
        id: "check_for_updates",
        label: "Check for updates",
        tab: SettingsTab::Updates,
        keywords: &[
            "updates",
            "update",
            "version",
            "download",
            "install",
            "velopack",
            "github",
            "release",
            "check",
            "manual",
        ],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
        // Action fields point at their nearest value field
        // (registry contract); the button reads no value.
        value_accessor: auto_check_updates_value,
    },
];

/// Retained Advanced tab entity: the settings handle, a
/// copy of the shell-owned updater handle, the section the
/// active navigation tab selected, the reflected
/// file-association state, and the update-check lifecycle.
/// No InputState is retained: the shown paths are derived
/// locations rendered as validated text rows, and the only
/// persisted field (auto-check) is a controlled Switch.
pub(crate) struct AdvancedTab {
    settings: Entity<SettingsState>,
    updater: UpdaterHandle,
    current_version: String,
    section: SettingsTab,
    assoc_registered: bool,
    assoc_error: Option<String>,
    open_error: Option<String>,
    update_status: UpdateCheckStatus,
    check_task: Option<Task<()>>,
    /// Shell-owned update flow (P7-03, #158), wired by the
    /// shell after construction via set_update_flow. When
    /// present, checks/download/apply delegate to it (the
    /// same entity behind the startup check and popup); when
    /// absent (standalone mounts), the local #116
    /// status-only check above remains.
    update_flow: Option<Entity<UpdateFlow>>,
    diagnostics_copied: bool,
    _subscriptions: Vec<Subscription>,
}

impl AdvancedTab {
    /// Create the tab once from the shell-owned settings
    /// entity and updater handle. The section starts on
    /// Advanced; the SettingsView tab selection moves it.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
        updater: UpdaterHandle,
    ) -> Self {
        let current_version = updater.current_version();
        let assoc_registered = crate::preflight::file_association_registered();
        let subscription = cx.subscribe_in(
            &settings,
            window,
            |_this, _state, event, _window, cx| {
                if matches!(event, SettingsStateEvent::Changed { .. }) {
                    cx.notify();
                }
            },
        );
        Self {
            settings,
            updater,
            current_version,
            section: SettingsTab::Advanced,
            assoc_registered,
            assoc_error: None,
            open_error: None,
            update_status: UpdateCheckStatus::Idle,
            check_task: None,
            update_flow: None,
            diagnostics_copied: false,
            _subscriptions: vec![subscription],
        }
    }

    /// The shell-owned settings entity this tab edits.
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// The navigation section currently rendered
    /// (Advanced or Updates).
    pub(crate) fn section(&self) -> SettingsTab {
        self.section
    }

    /// The reflected file-association state (preflight
    /// assoc seam), as last read or toggled.
    pub(crate) fn assoc_registered(&self) -> bool {
        self.assoc_registered
    }

    /// Point the tab at the section for navigation 'tab':
    /// Updates stays Updates, everything else is Advanced.
    /// Returns whether the section changed.
    pub(crate) fn set_section(&mut self, tab: SettingsTab, cx: &mut Context<Self>) -> bool {
        let next = if tab == SettingsTab::Updates {
            SettingsTab::Updates
        } else {
            SettingsTab::Advanced
        };
        if next == self.section {
            return false;
        }
        self.section = next;
        cx.notify();
        true
    }

    /// Wire the shell-owned update flow (#158): subscribe so
    /// flow changes (check lands, download progress, failure)
    /// re-render the card, and mirror the current phase at
    /// once. Mirrors set_section: the shell calls this once
    /// after constructing the settings shell and the flow.
    pub(crate) fn set_update_flow(&mut self, flow: Entity<UpdateFlow>, cx: &mut Context<Self>) {
        self.update_flow = Some(flow.clone());
        let subscription = cx.observe(&flow, |this, _flow, cx| {
            this.sync_from_flow(cx);
        });
        self._subscriptions.push(subscription);
        self.sync_from_flow(cx);
    }

    /// The wired update flow, when the shell provided one.
    pub(crate) fn update_flow(&self) -> Option<&Entity<UpdateFlow>> {
        self.update_flow.as_ref()
    }

    /// Flow changed: re-read it at render; the only retained
    /// work is the re-render itself.
    fn sync_from_flow(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Write through the settings entity: one update call
    /// persists once and notifies once. On failure the
    /// entity value is unchanged (SettingsState contract),
    /// so the controlled Switch simply re-renders the
    /// stored value.
    fn write_settings(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) {
        if let Err(error) = self.settings.update(cx, |state, cx| state.update(f, cx)) {
            eprintln!("[settings] advanced setting not saved: {error}");
        }
    }

    /// Switch handler: persist 'auto_check_updates'. A
    /// no-change request writes nothing and notifies
    /// nothing (Inpaint precedent).
    pub(crate) fn set_auto_check_updates(&mut self, value: bool, cx: &mut Context<Self>) {
        if self.settings.read(cx).settings().auto_check_updates == value {
            return;
        }
        self.write_settings(cx, |settings| settings.auto_check_updates = value);
    }

    /// File-association switch handler: register or
    /// unregister through the preflight assoc port, then
    /// re-read the reflected state. A seam error (stub
    /// builds) is shown inline and the Switch reverts to
    /// the reflected state.
    pub(crate) fn set_association(&mut self, value: bool, cx: &mut Context<Self>) {
        if value == self.assoc_registered {
            return;
        }
        let result = if value {
            crate::preflight::register_file_association()
        } else {
            crate::preflight::unregister_file_association()
        };
        match result {
            Ok(()) => self.assoc_error = None,
            Err(error) => self.assoc_error = Some(error),
        }
        self.assoc_registered = crate::preflight::file_association_registered();
        cx.notify();
    }

    /// Diagnostics action: copy the version, derived
    /// paths, and toggle states to the clipboard.
    pub(crate) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let auto_check = self.settings.read(cx).settings().auto_check_updates;
        let text = diagnostics_text(
            &self.current_version,
            &easyscanlate_settings::config_file_path(),
            &easyscanlate_settings::models_dir(),
            &easyscanlate_settings::autosave_root(),
            auto_check,
            self.assoc_registered,
            self.updater.is_enabled(),
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.diagnostics_copied = true;
        cx.notify();
    }

    /// Path-row Open action: hand the derived location to
    /// the OS shell. Failures surface inline under the
    /// Paths card (legacy handle_open_url precedent).
    pub(crate) fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match open::that(&path) {
            Ok(()) => {}
            Err(error) => {
                self.open_error = Some(format!("Could not open {}: {error}", path.display()));
                cx.notify();
            }
        }
    }

    /// Updates action: when the shell wired its update flow,
    /// delegate the check to it (#158 - the same entity the
    /// startup auto-check and the popup use, so an available
    /// update carries its Velopack info into download/apply);
    /// standalone mounts keep the #116 local check. Returns
    /// whether a check was started; disabled builds and an
    /// already-running check are no-ops.
    pub(crate) fn start_update_check(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(flow) = self.update_flow.clone() {
            return flow.update(cx, |flow, cx| flow.start_check(cx));
        }
        if !self.updater.is_enabled()
            || self.update_status == UpdateCheckStatus::Checking
            || self.check_task.is_some()
        {
            return false;
        }
        self.update_status = UpdateCheckStatus::Checking;
        let updater = self.updater;
        self.check_task = Some(cx.spawn(async move |this, cx| {
            let available = cx
                .background_spawn(async move { updater.check_for_updates().is_some() })
                .await;
            let _ = this.update(cx, |this, cx| this.finish_update_check(available, cx));
        }));
        cx.notify();
        true
    }

    /// Foreground landing for a finished background check.
    fn finish_update_check(&mut self, available: bool, cx: &mut Context<Self>) {
        self.check_task = None;
        self.update_status = if available {
            UpdateCheckStatus::Available
        } else {
            UpdateCheckStatus::UpToDate
        };
        cx.notify();
    }

    fn render_card_heading(
        title: &'static str,
        subtitle: &'static str,
        cx: &mut App,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_base().child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
    }

    /// One derived-path row: label, path text, inline
    /// validation line, and an Open action. 'selector' is
    /// the row debug identity for tests.
    fn render_path_row(
        label: &'static str,
        path: &Path,
        expect: PathExpectation,
        button_id: &'static str,
        selector: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let validation = validate_path(path, expect);
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let validation_color = if validation == PathValidation::WrongKind {
            danger
        } else {
            muted
        };
        let open_path = path.to_path_buf();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .debug_selector(move || selector.to_string())
            .child(div().text_sm().child(label))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(SharedString::from(path.display().to_string())),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(validation_color)
                    .child(validation_message(validation, expect)),
            )
            .child(
                div().flex().gap_2().child(
                    Button::new(button_id).label("Open").on_click(
                        cx.listener(move |this, _event, _window, cx| {
                            this.open_path(open_path.clone(), cx);
                        }),
                    ),
                ),
            )
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;

        let mut paths_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| ADVANCED_SECTION_SELECTOR.to_string())
            .child(Self::render_card_heading(
                PATHS_CARD_TITLE,
                PATHS_CARD_SUBTITLE,
                cx,
            ))
            .child(Self::render_path_row(
                MODELS_LABEL,
                &easyscanlate_settings::models_dir(),
                PathExpectation::Folder,
                "advanced-open-models",
                MODELS_PATH_SELECTOR,
                cx,
            ))
            .child(Self::render_path_row(
                AUTOSAVE_LABEL,
                &easyscanlate_settings::autosave_root(),
                PathExpectation::Folder,
                "advanced-open-autosave",
                AUTOSAVE_PATH_SELECTOR,
                cx,
            ))
            .child(Self::render_path_row(
                CONFIG_LABEL,
                &easyscanlate_settings::config_file_path(),
                PathExpectation::File,
                "advanced-open-config",
                CONFIG_PATH_SELECTOR,
                cx,
            ));
        if let Some(error) = &self.open_error {
            paths_card =
                paths_card.child(div().text_sm().text_color(danger).child(error.clone()));
        }

        let mut assoc_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::render_card_heading(
                ASSOC_CARD_TITLE,
                ASSOC_CARD_SUBTITLE,
                cx,
            ))
            .child(
                Switch::new("advanced-file-association")
                    .label(ASSOC_LABEL)
                    .checked(self.assoc_registered)
                    .on_change(cx.listener(|this, checked, _window, cx| {
                        this.set_association(*checked, cx);
                    })),
            )
            .child(div().text_sm().text_color(muted).child(ASSOC_HELPER));
        if let Some(error) = &self.assoc_error {
            assoc_card =
                assoc_card.child(div().text_sm().text_color(danger).child(error.clone()));
        }

        let mut diagnostics_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::render_card_heading(
                DIAGNOSTICS_CARD_TITLE,
                DIAGNOSTICS_HELPER,
                cx,
            ))
            .child(
                div().flex().gap_2().child(
                    Button::new("advanced-copy-diagnostics")
                        .label("Copy diagnostics")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.copy_diagnostics(cx);
                        })),
                ),
            );
        if self.diagnostics_copied {
            diagnostics_card = diagnostics_card.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Diagnostics copied to the clipboard."),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().child(TAB_TITLE))
            .child(paths_card)
            .child(assoc_card)
            .child(diagnostics_card)
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let auto_check = self.settings.read(cx).settings().auto_check_updates;
        let muted = cx.theme().muted_foreground;
        let enabled = self.updater.is_enabled();
        let checking = self.update_status == UpdateCheckStatus::Checking;

        // P7-03 (#158): with a wired flow, the status line and
        // actions come from the one shell-owned UpdateFlow
        // (the same entity behind the startup check and the
        // popup, machine wording included); without one, the
        // #116 local check and its button are unchanged.
        let mut actions = div().flex().gap_2();
        let status_line: String = if let Some(flow) = &self.update_flow {
            let flow = flow.clone();
            let phase = flow.read(cx).machine().phase().clone();
            let line = flow.read(cx).machine().status_text(enabled);
            match &phase {
                UpdatePhase::Available => {
                    let download_flow = flow.clone();
                    actions = actions.child(
                        Button::new("advanced-download-update")
                            .debug_selector(|| DOWNLOAD_UPDATE_SELECTOR.to_string())
                            .primary()
                            .label("Download")
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = download_flow.downgrade().update(cx, |flow, cx| {
                                    flow.request_popup(cx);
                                });
                            })),
                    );
                }
                UpdatePhase::Downloading { .. } => {
                    let cancel_flow = flow.clone();
                    actions = actions.child(
                        Button::new("advanced-cancel-update")
                            .debug_selector(|| CANCEL_UPDATE_SELECTOR.to_string())
                            .outline()
                            .label("Cancel download")
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = cancel_flow.downgrade().update(cx, |flow, cx| {
                                    flow.cancel_download(cx);
                                });
                            })),
                    );
                }
                UpdatePhase::ReadyToRestart => {
                    let apply_flow = flow.clone();
                    actions = actions.child(
                        Button::new("advanced-restart-update")
                            .debug_selector(|| RESTART_UPDATE_SELECTOR.to_string())
                            .primary()
                            .label("Restart & Update")
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = apply_flow.downgrade().update(cx, |flow, cx| {
                                    flow.start_apply(cx);
                                });
                            })),
                    );
                }
                UpdatePhase::Failed {
                    phase: FailurePhase::Download,
                    ..
                } => {
                    let retry_flow = flow.clone();
                    actions = actions.child(
                        Button::new("advanced-retry-update")
                            .debug_selector(|| RETRY_UPDATE_SELECTOR.to_string())
                            .primary()
                            .label("Retry download")
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = retry_flow.downgrade().update(cx, |flow, cx| {
                                    flow.retry(cx);
                                });
                            })),
                    );
                }
                UpdatePhase::Failed {
                    phase: FailurePhase::Apply,
                    ..
                } => {
                    let retry_flow = flow.clone();
                    actions = actions.child(
                        Button::new("advanced-restart-update")
                            .debug_selector(|| RESTART_UPDATE_SELECTOR.to_string())
                            .primary()
                            .label("Restart & Update")
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = retry_flow.downgrade().update(cx, |flow, cx| {
                                    flow.retry(cx);
                                });
                            })),
                    );
                }
                _ => {
                    // Idle / Checking / UpToDate / Failed-check:
                    // the manual check (delegates to the flow).
                    let check_flow = flow.clone();
                    let busy = matches!(phase, UpdatePhase::Checking);
                    actions = actions.child(
                        Button::new("advanced-check-updates")
                            .label(CHECK_LABEL)
                            .disabled(!enabled || busy)
                            .on_click(cx.listener(move |_this, _event, _window, cx| {
                                let _ = check_flow.downgrade().update(cx, |flow, cx| {
                                    flow.start_check(cx);
                                });
                            })),
                    );
                }
            }
            line
        } else {
            actions = actions.child(
                Button::new("advanced-check-updates")
                    .label(CHECK_LABEL)
                    .disabled(!enabled || checking)
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.start_update_check(cx);
                    })),
            );
            update_status_text(enabled, self.update_status).to_string()
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .debug_selector(|| UPDATES_CARD_SELECTOR.to_string())
            .child(div().text_xl().child(UPDATES_TITLE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Get the latest version of EasyScanlate"),
                    )
                    .child(
                        Switch::new("advanced-auto-check-updates")
                            .label(AUTO_CHECK_LABEL)
                            .checked(auto_check)
                            .on_change(cx.listener(|this, checked, _window, cx| {
                                this.set_auto_check_updates(*checked, cx);
                            })),
                    )
                    .child(div().text_sm().text_color(muted).child(AUTO_CHECK_HELPER))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "Current version: {}",
                                self.current_version
                            ))),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(SharedString::from(status_line)),
                    )
                    .child(actions),
            )
    }
}

impl Render for AdvancedTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.section == SettingsTab::Updates {
            self.render_updates(cx).into_any_element()
        } else {
            self.render_advanced(cx).into_any_element()
        }
    }
}

/// Placeholder heading.
pub(crate) const STUB_TITLE: &str = "Advanced";
/// Detail copy for the by-id stub (see module docs).
pub(crate) const STUB_DETAIL: &str = "Advanced settings are edited on the Advanced tab.";

/// Value-like stub retained for the tabs::render_stub_by_id
/// dispatch seam (see module docs). SettingsView renders
/// the AdvancedTab entity directly; this stub constructs
/// no retained state and reads no settings.
#[derive(IntoElement)]
pub(crate) struct AdvancedTabStub;

impl AdvancedTabStub {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for AdvancedTabStub {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xl().child(STUB_TITLE))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(STUB_DETAIL),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};

    use crate::features::settings_ui::navigation::SettingsTab;
    use crate::settings_state::SettingsState;
    use crate::platform::updater::{UpdateDescriptor, UpdateFlow, UpdatePhase};
    use crate::shell::services::UpdaterHandle;

    use super::{
        ADVANCED_SECTION_SELECTOR, AUTOSAVE_PATH_SELECTOR, CONFIG_PATH_SELECTOR, DESCRIPTORS,
        MODELS_PATH_SELECTOR, PathExpectation, PathValidation, STUB_DETAIL, STUB_TITLE,
        DOWNLOAD_UPDATE_SELECTOR, UPDATES_CARD_SELECTOR,
        UpdateCheckStatus, AdvancedTab, diagnostics_text,
        update_status_text, validate_path, validation_message,
    };
    use super::super::super::registry::{ControlKind, FieldValidation, FieldValue};

    fn custom_settings(auto_check_updates: bool) -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            auto_check_updates,
            ..easyscanlate_settings::Settings::default()
        }
    }

    /// Inline mount (Inpaint precedent): add_window_view
    /// returns a borrowed VisualTestContext, so the setup
    /// expands at each test instead of returning it.
    macro_rules! mount_tab {
        ($cx:expr, $auto_check_updates:expr) => {{
            $cx.update(crate::bootstrap::init_app);
            let settings =
                $cx.new(|_| SettingsState::new(custom_settings($auto_check_updates)));
            let (tab, vcx) = $cx.add_window_view(|window, cx| {
                AdvancedTab::new(window, cx, settings.clone(), UpdaterHandle::new())
            });
            (tab, settings, vcx)
        }};
    }

    #[test]
    fn descriptors_cover_every_advanced_and_update_field_in_order() {
        // Parity checklist (module docs): derived paths,
        // association, then the Updates fields, Advanced
        // section first.
        let ids: Vec<&str> = DESCRIPTORS.iter().map(|field| field.id).collect();
        assert_eq!(
            ids,
            [
                "models_dir",
                "autosave_root",
                "config_file_path",
                "file_association",
                "auto_check_updates",
                "check_for_updates",
            ]
        );
        let labels: Vec<&str> = DESCRIPTORS.iter().map(|field| field.label).collect();
        assert_eq!(
            labels,
            [
                "Models folder",
                "Autosave folder",
                "Config file",
                "Associate .mmtl files",
                "Check for updates on startup",
                "Check for updates",
            ]
        );
        for field in &DESCRIPTORS[..4] {
            assert_eq!(field.tab, SettingsTab::Advanced, "{} home tab", field.id);
        }
        for field in &DESCRIPTORS[4..] {
            assert_eq!(field.tab, SettingsTab::Updates, "{} home tab", field.id);
        }
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[1].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[2].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[3].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[4].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[5].control_kind, ControlKind::Action);
        for field in &DESCRIPTORS[..3] {
            assert_eq!(field.validation, FieldValidation::NonEmpty, "{}", field.id);
        }
    }

    #[test]
    fn descriptor_accessors_read_snapshot_and_derived_paths() {
        let settings = custom_settings(false);
        assert_eq!(
            DESCRIPTORS[0].value(&settings),
            FieldValue::Text(
                easyscanlate_settings::models_dir()
                    .to_string_lossy()
                    .into_owned()
            ),
            "models path derives from the settings crate, not the snapshot"
        );
        assert_eq!(
            DESCRIPTORS[1].value(&settings),
            FieldValue::Text(
                easyscanlate_settings::autosave_root()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert_eq!(
            DESCRIPTORS[2].value(&settings),
            FieldValue::Text(
                easyscanlate_settings::config_file_path()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        // Live association state comes from the preflight
        // seam, never the snapshot; the descriptor reader
        // is the documented constant.
        assert_eq!(DESCRIPTORS[3].value(&settings), FieldValue::Bool(false));
        assert_eq!(DESCRIPTORS[4].value(&settings), FieldValue::Bool(false));
        let settings = custom_settings(true);
        assert_eq!(DESCRIPTORS[4].value(&settings), FieldValue::Bool(true));
        assert_eq!(
            DESCRIPTORS[5].value(&settings),
            FieldValue::Bool(true),
            "action descriptor reads its nearest value field"
        );
    }

    #[test]
    fn descriptor_search_matches_legacy_terms() {
        let by_id = |id: &str| DESCRIPTORS.iter().find(|field| field.id == id).unwrap();
        // Legacy updates_cards search terms.
        assert!(by_id("auto_check_updates").matches_query("startup"));
        assert!(by_id("auto_check_updates").matches_query("updates"));
        assert!(by_id("check_for_updates").matches_query("velopack"));
        assert!(by_id("check_for_updates").matches_query("github release"));
        // Path and association vocabulary from the issue.
        assert!(by_id("models_dir").matches_query("models folder"));
        assert!(by_id("autosave_root").matches_query("cache"));
        assert!(by_id("config_file_path").matches_query("config"));
        assert!(by_id("file_association").matches_query("mmtl association"));
        assert!(!by_id("models_dir").matches_query("velopack"));
    }

    #[test]
    fn validate_path_reports_exists_missing_and_wrong_kind() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root: PathBuf =
            std::env::temp_dir().join(format!("easyscanlate-advanced-test-{}-{nanos}", std::process::id()));
        let folder = root.join("folder");
        let file = root.join("file.txt");
        std::fs::create_dir_all(&folder).expect("fixture folder");
        std::fs::write(&file, b"x").expect("fixture file");

        assert_eq!(
            validate_path(&folder, PathExpectation::Folder),
            PathValidation::Exists
        );
        assert_eq!(
            validate_path(&file, PathExpectation::File),
            PathValidation::Exists
        );
        assert_eq!(
            validate_path(&root.join("missing"), PathExpectation::Folder),
            PathValidation::Missing
        );
        assert_eq!(
            validate_path(&root.join("missing.txt"), PathExpectation::File),
            PathValidation::Missing
        );
        assert_eq!(
            validate_path(&file, PathExpectation::Folder),
            PathValidation::WrongKind,
            "a file where a folder belongs is an inline error"
        );
        assert_eq!(
            validate_path(&folder, PathExpectation::File),
            PathValidation::WrongKind
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn validation_messages_cover_every_outcome() {
        assert_eq!(
            validation_message(PathValidation::Exists, PathExpectation::Folder),
            "Exists."
        );
        assert!(validation_message(PathValidation::Missing, PathExpectation::Folder).contains("first use"));
        assert_eq!(
            validation_message(PathValidation::Missing, PathExpectation::File),
            "Not created yet."
        );
        assert!(validation_message(PathValidation::WrongKind, PathExpectation::Folder).contains("not a folder"));
        assert!(validation_message(PathValidation::WrongKind, PathExpectation::File).contains("not a file"));
    }

    #[test]
    fn diagnostics_text_carries_version_paths_and_states() {
        let text = diagnostics_text(
            "9.9.9",
            std::path::Path::new("/tmp/easyscanlate/config.toml"),
            std::path::Path::new("/tmp/easyscanlate/models"),
            std::path::Path::new("/tmp/easyscanlate/autosave"),
            true,
            false,
            false,
        );
        assert!(text.contains("Version: 9.9.9"), "{text}");
        assert!(text.contains("config.toml"), "{text}");
        assert!(text.contains("models"), "{text}");
        assert!(text.contains("autosave"), "{text}");
        assert!(text.contains("Check for updates on startup: true"), "{text}");
        assert!(text.contains(".mmtl file association: false"), "{text}");
        assert!(text.contains("Updates available in this build: false"), "{text}");
    }

    #[test]
    fn update_status_text_matches_the_legacy_lines() {
        assert_eq!(
            update_status_text(true, UpdateCheckStatus::Idle),
            "Checks GitHub for new releases."
        );
        assert_eq!(
            update_status_text(true, UpdateCheckStatus::UpToDate),
            "You're up to date."
        );
        assert_eq!(
            update_status_text(true, UpdateCheckStatus::Available),
            "An update is available."
        );
        assert!(update_status_text(true, UpdateCheckStatus::Checking).starts_with("Checking"));
        for status in [
            UpdateCheckStatus::Idle,
            UpdateCheckStatus::Checking,
            UpdateCheckStatus::UpToDate,
            UpdateCheckStatus::Available,
        ] {
            assert_eq!(
                update_status_text(false, status),
                "Updates are not available in this build.",
                "stub builds report disabled for every state"
            );
        }
    }

    #[test]
    fn stub_copy_is_stable_for_by_id_dispatch() {
        assert_eq!(STUB_TITLE, "Advanced");
        assert_eq!(STUB_DETAIL, "Advanced settings are edited on the Advanced tab.");
    }

    #[gpui_kit::test]
    fn auto_check_toggle_persists_once_per_change(cx: &mut TestAppContext) {
        let (tab, settings, vcx) = mount_tab!(cx, true);

        // Initial section and reflected association state.
        let initial = tab.read_with(vcx, |tab, _cx| {
            (
                tab.section(),
                tab.assoc_registered(),
                tab.settings().entity_id(),
            )
        });
        assert_eq!(initial.0, SettingsTab::Advanced);
        assert_eq!(
            initial.1,
            crate::preflight::file_association_registered(),
            "the Switch mirrors the preflight assoc seam"
        );

        // Toggle handler flips the stored value exactly
        // once; repeating the same value persists nothing.
        vcx.update(|_window, cx| tab.update(cx, |tab, cx| tab.set_auto_check_updates(false, cx)));
        assert!(
            !settings.read_with(vcx, |state, _cx| state.settings().auto_check_updates)
        );
        assert_eq!(settings.read_with(vcx, |state, _cx| state.revision()), 1);
        vcx.update(|_window, cx| tab.update(cx, |tab, cx| tab.set_auto_check_updates(false, cx)));
        assert_eq!(
            settings.read_with(vcx, |state, _cx| state.revision()),
            1,
            "unchanged writes must not persist or notify again"
        );
    }

    #[gpui_kit::test]
    fn sections_follow_the_navigation_tab(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(ADVANCED_SECTION_SELECTOR).is_some(), "paths section draws first");
        assert!(vcx.debug_bounds(UPDATES_CARD_SELECTOR).is_none());

        // Updates navigation lands on the Updates section.
        let mut changed = false;
        vcx.update(|_window, cx| {
            changed = tab.update(cx, |tab, cx| tab.set_section(SettingsTab::Updates, cx));
        });
        assert!(changed);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(UPDATES_CARD_SELECTOR).is_some(), "updates card draws");
        assert!(vcx.debug_bounds(ADVANCED_SECTION_SELECTOR).is_none());

        // Re-selecting Updates is a no-change; Advanced and
        // any other tab normalize back to the Advanced
        // section.
        vcx.update(|_window, cx| {
            changed = tab.update(cx, |tab, cx| tab.set_section(SettingsTab::Updates, cx));
        });
        assert!(!changed, "re-selecting the same section is a no-change");
        vcx.update(|_window, cx| {
            changed = tab.update(cx, |tab, cx| tab.set_section(SettingsTab::Advanced, cx));
        });
        assert!(changed);
        let section = tab.read_with(vcx, |tab, _cx| tab.section());
        assert_eq!(section, SettingsTab::Advanced);
        vcx.update(|_window, cx| {
            changed = tab.update(cx, |tab, cx| tab.set_section(SettingsTab::General, cx));
        });
        assert!(!changed, "other tabs normalize to the current Advanced section");
    }

    #[gpui_kit::test]
    fn path_rows_draw_with_validation(cx: &mut TestAppContext) {
        let (_tab, _settings, vcx) = mount_tab!(cx, true);
        vcx.update(|window, cx| window.render_frame(cx));
        for selector in [MODELS_PATH_SELECTOR, AUTOSAVE_PATH_SELECTOR, CONFIG_PATH_SELECTOR] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector} must draw");
        }
    }

    #[gpui_kit::test]
    fn update_check_lifecycle_transitions_without_network(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);

        // Disabled builds (Linux CI stub): starting a check
        // is a no-op and the status stays Idle.
        let updater = UpdaterHandle::new();
        if !updater.is_enabled() {
            vcx.update(|_window, cx| {
                let started = tab.update(cx, |tab, cx| tab.start_update_check(cx));
                assert!(!started, "stub builds never start a check");
            });
        }

        // Landing results (the foreground half of a real
        // check, driven directly so no network is needed):
        // available -> Available, none -> UpToDate.
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.update_status = UpdateCheckStatus::Checking;
                tab.finish_update_check(true, cx);
                assert_eq!(tab.update_status, UpdateCheckStatus::Available);
                assert!(tab.check_task.is_none());
                tab.finish_update_check(false, cx);
                assert_eq!(tab.update_status, UpdateCheckStatus::UpToDate);
            });
        });

        // An in-flight check cannot be started twice.
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.update_status = UpdateCheckStatus::Checking;
                assert!(!tab.start_update_check(cx));
                assert_eq!(tab.update_status, UpdateCheckStatus::Checking);
            });
        });
    }

    /// P7-03 (#158): a tab wired with the shell update flow
    /// delegates its check to the flow and shows the flow's
    /// actions (seeded Available here; no network).
    #[gpui_kit::test]
    fn wired_flow_drives_the_updates_card(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        // vcx borrows cx for the mount's lifetime, so flow
        // creation/seeding go through vcx.update (existing
        // lifecycle-test precedent).
        let flow = vcx.update(|_window, cx| cx.new(|_| UpdateFlow::new(UpdaterHandle::new())));
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_update_flow(flow.clone(), cx);
                // The tab mounts on Advanced; the Updates
                // card (and its Download action) renders only
                // on the Updates section.
                tab.set_section(SettingsTab::Updates, cx);
            });
        });
        vcx.update(|_window, cx| {
            flow.update(cx, |flow, _cx| {
                flow.seed_available_for_test(UpdateDescriptor {
                    version: "9.9.9".to_string(),
                    notes: None,
                });
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(DOWNLOAD_UPDATE_SELECTOR).is_some(),
            "Download action drawn for the seeded update"
        );
        // The tab's check delegates to the flow (stub builds
        // refuse and land Disabled, as the #116 lifecycle test
        // pins for the local path).
        if !UpdaterHandle::new().is_enabled() {
            vcx.update(|_window, cx| {
                let started = tab.update(cx, |tab, cx| tab.start_update_check(cx));
                assert!(!started, "stub flow refuses the delegated check");
            });
            assert_eq!(
                flow.read_with(vcx, |flow, _cx| flow.phase().clone()),
                UpdatePhase::Disabled
            );
        }
    }

    #[gpui_kit::test]
    fn association_toggle_on_stub_builds_errors_inline(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        // Where the assoc seam is a stub (non-Windows or
        // file-assoc off, i.e. Linux CI), toggling on must
        // fail inline and the reflected state stays off.
        // On a real Windows file-assoc build the toggle
        // would write the registry, so this test only
        // pins the initial reflection there.
        if !cfg!(all(windows, feature = "file-assoc")) {
            vcx.update(|_window, cx| {
                tab.update(cx, |tab, cx| {
                    tab.set_association(true, cx);
                    assert!(!tab.assoc_registered());
                    let error = tab.assoc_error.clone().expect("stub error shown inline");
                    assert!(error.contains("file association"), "{error}");
                });
            });
        }
    }

    #[gpui_kit::test]
    fn copy_diagnostics_marks_the_action_done(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                assert!(!tab.diagnostics_copied);
                tab.copy_diagnostics(cx);
                assert!(tab.diagnostics_copied);
            });
        });
    }
}