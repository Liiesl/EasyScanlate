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
//!   Checkbox here too (#303); each change writes once
//!   through the shell-owned 'Entity<SettingsState>'
//!   (ADR-0001 D7). Yes.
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
//!   The live block mirrors the rest of the legacy card:
//!   "Update available: vX → vY", the scrollable
//!   release-notes inset, the download progress bar, and
//!   Download / Dismiss or Restart & Update / Later rows.
//!   Download downloads in place; Dismiss/Later hide a
//!   showing popup first, then clear the offer (ST-12).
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
//!   import a profile as XML): ported as the transfer card
//!   below. It is an action on the open project, not a
//!   setting, so the shell hands the active project model
//!   in through 'AdvancedTab::set_project' whenever it
//!   opens this dialog (SettingsView itself owns no project
//!   handle). Export resolves the card's picker profile (the
//!   project selection until it chooses another), and the
//!   description follows that pick; import keeps the legacy
//!   precedence (typed name, then picked overwrite target, then
//!   the file's profile), with Enter in the name field running
//!   the Import action (legacy text_input on_submit). The native
//!   file pickers and the off-thread XML read/write stay in
//!   'project::io::translation_io'; its model status line
//!   (success, refusal, cancel, or failure) is shown inside
//!   this card.
//!
//! Ownership (ADR-0001 D7, plan section 8.5): 'AdvancedTab'
//! is a retained entity, not the #110 RenderOnce stub --
//! SettingsView owns the one handle, created once there
//! with the shell-owned settings entity and a copy of the
//! shell-owned 'UpdaterHandle'; the shell also hands it the
//! active project model at every dialog opening (see the
//! transfer bullet). The section (Advanced vs
//! Updates) follows the active navigation tab through
//! 'set_section'. Values live in the shell-owned
//! 'Entity<SettingsState>'; the only persisted write here
//! is 'auto_check_updates', through 'SettingsState::update'
//! (one call persists once, notifies once; a no-change
//! toggle writes nothing). The tab subscribes to settings
//! Changed and re-renders; each control is controlled from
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
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::InteractiveElement as _;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::*;

use easyscanlate_model::{ProfileId, Project};

use crate::features::project::io::translation_io::{
    pick_and_export_translation, pick_and_import_translation, resolve_export_profile,
};
use crate::shell::theme::TEXT_LABEL;
#[cfg(test)]
use crate::features::project::io::translation_io::{
    export_translation_to as export_translation_to_path,
    import_translation_from as import_translation_from_path,
};
use crate::features::project::model::ProjectModel;
use crate::platform::updater::{FailurePhase, UpdateFlow, UpdatePhase};
use crate::settings_state::{SettingsState, SettingsStateEvent};
use crate::shell::services::UpdaterHandle;

use super::super::navigation::SettingsTab;
use super::super::registry::{
    ControlKind, FieldDescriptor, FieldValidation, any_field_matches,
};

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
/// Retry label after a successful check found nothing (legacy
/// Updates card wording).
const CHECK_AGAIN_LABEL: &str = "Check again";
/// Download helper (legacy Updates card wording).
const DOWNLOAD_HELPER: &str =
    "We only download what's changed when we can, so it's quick.";
/// Ready helper (legacy Updates card wording).
const READY_HELPER: &str =
    "The app will restart and install the update \u{2014} no admin rights needed.";

/// Debug selector for the models-folder path row.
pub(crate) const MODELS_PATH_SELECTOR: &str = "advanced-models-path";
/// Debug selector for the autosave-folder path row.
pub(crate) const AUTOSAVE_PATH_SELECTOR: &str = "advanced-autosave-path";
/// Debug selector for the config-file path row.
pub(crate) const CONFIG_PATH_SELECTOR: &str = "advanced-config-path";
/// Debug selector for the Updates card.
pub(crate) const UPDATES_CARD_SELECTOR: &str = "advanced-updates-card";
/// Debug selector for the Updates auto-check checkbox.
pub(crate) const AUTO_CHECK_SELECTOR: &str = "advanced-auto-check-updates";
/// Debug selector for the flow Download action (Updates card).
pub(crate) const DOWNLOAD_UPDATE_SELECTOR: &str = "advanced-download-update";
/// Debug selector for the flow Restart action (Updates card).
pub(crate) const RESTART_UPDATE_SELECTOR: &str = "advanced-restart-update";
/// Debug selector for the flow Cancel-download action.
pub(crate) const CANCEL_UPDATE_SELECTOR: &str = "advanced-cancel-update";
/// Debug selector for the flow Retry action (Updates card).
pub(crate) const RETRY_UPDATE_SELECTOR: &str = "advanced-retry-update";
/// Debug selector wrapping the Updates live-state block.
pub(crate) const UPDATE_LIVE_SELECTOR: &str = "advanced-update-live";
/// Debug selector for the update version/status line.
pub(crate) const UPDATE_VERSION_SELECTOR: &str = "advanced-update-version";
/// Debug selector for the scrollable release-notes box.
pub(crate) const UPDATE_NOTES_SELECTOR: &str = "advanced-update-notes";
/// Debug selector for the download progress bar.
pub(crate) const UPDATE_PROGRESS_SELECTOR: &str = "advanced-update-progress";
/// Debug selector for the card Dismiss action.
pub(crate) const DISMISS_UPDATE_SELECTOR: &str = "advanced-dismiss-update";
/// Debug selector for the ready-state Later action.
pub(crate) const LATER_UPDATE_SELECTOR: &str = "advanced-later-update";
/// Debug selector for the Advanced (paths) section.
pub(crate) const ADVANCED_SECTION_SELECTOR: &str = "advanced-paths-section";
/// Debug selector for the translation transfer card.
pub(crate) const TRANSFER_CARD_SELECTOR: &str = "advanced-translation-transfer";
/// Debug selector wrapping the export-profile picker.
pub(crate) const EXPORT_PROFILE_SELECTOR: &str = "advanced-export-profile";
/// Debug selector wrapping the import-target picker.
pub(crate) const IMPORT_TARGET_SELECTOR: &str = "advanced-import-target";
/// Debug selector wrapping the new-profile-name input.
pub(crate) const IMPORT_NAME_SELECTOR: &str = "advanced-import-name";
/// Debug selector wrapping the Export action.
pub(crate) const EXPORT_TRANSLATION_SELECTOR: &str = "advanced-export-translation";
/// Debug selector wrapping the Import action.
pub(crate) const IMPORT_TRANSLATION_SELECTOR: &str = "advanced-import-translation";
/// Debug selector wrapping the export description line.
pub(crate) const TRANSFER_DESCRIPTION_SELECTOR: &str = "advanced-transfer-description";
/// Debug selector wrapping the transfer status/error line.
pub(crate) const TRANSFER_STATUS_SELECTOR: &str = "advanced-transfer-status";

/// Translation transfer card heading (legacy wording).
const TRANSFER_CARD_TITLE: &str = "Translation transfer";
/// Translation transfer card subtitle (legacy wording).
const TRANSFER_CARD_SUBTITLE: &str =
    "Export one profile to a file, or import one back";
/// Translation transfer card subtitle without an open project
/// (legacy wording; Iced swapped the subtitle, not just the body).
const TRANSFER_CARD_SUBTITLE_NO_PROJECT: &str =
    "Save a translation profile to a file \u{2014} or bring one back";
/// Shown instead of the transfer controls without a project.
const TRANSFER_NO_PROJECT: &str =
    "Open or create a project first, then you can export or import its translations.";
/// Export profile picker label (legacy wording).
const EXPORT_PROFILE_LABEL: &str = "Export profile";
/// Import overwrite picker label (legacy wording).
const IMPORT_TARGET_LABEL: &str = "Overwrite profile";
/// New-profile-name placeholder (legacy wording).
const IMPORT_NAME_PLACEHOLDER: &str = "New profile name\u{2026}";
/// Import name/overwrite helper (legacy wording).
const IMPORT_HELPER: &str = "Type a name to create a new profile \u{2014} or overwrite an existing one with that name. Leave it empty to overwrite the profile chosen above. Overwriting Default creates a copy instead.";
/// Import overwrite-semantics helper (legacy wording).
const IMPORT_OVERWRITE_HELPER: &str = "Lines missing from the file are removed, and lines the file doesn't recognize are skipped. Save the project afterwards to keep the changes.";

/// One profile choice for the transfer card pickers: the
/// profile's stable id plus its display name (the results
/// panel's profile option shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransferProfileOption {
    pub(crate) id: ProfileId,
    pub(crate) name: SharedString,
}

impl SearchableListItem for TransferProfileOption {
    type Value = ProfileId;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

/// Retained Select state over the transfer profile options.
type TransferProfileSelect = SelectState<SearchableVec<TransferProfileOption>>;
/// Select event for the transfer profile pickers.
type TransferProfileSelectEvent = SelectEvent<SearchableVec<TransferProfileOption>>;

/// Every profile as a transfer option, in project order.
fn transfer_profile_options(project: &Project) -> Vec<TransferProfileOption> {
    project
        .profiles
        .iter()
        .map(|profile| TransferProfileOption {
            id: profile.id,
            name: SharedString::from(profile.name.clone()),
        })
        .collect()
}

/// The transfer card subtitle for the current project state;
/// Iced swapped the wording (not only the body) when no project
/// was open.
fn transfer_card_subtitle(has_project: bool) -> &'static str {
    if has_project {
        TRANSFER_CARD_SUBTITLE
    } else {
        TRANSFER_CARD_SUBTITLE_NO_PROJECT
    }
}

/// The export description and line count for the profile the
/// Export picker resolved to. Iced read the picker's profile
/// first and fell back to the project-selected one only when the
/// picker held no valid profile, so the copy must follow the
/// picker rather than always describe the project selection.
fn transfer_export_summary(project: &Project, requested: Option<ProfileId>) -> (usize, String) {
    let Some((_id, profile_name, total, translated)) =
        resolve_export_profile(project, requested)
    else {
        return (0, "No profiles yet.".to_string());
    };
    if profile_name.is_empty() {
        (total, "No profiles yet.".to_string())
    } else if total == 0 {
        (total, "Run OCR first \u{2014} there are no lines to export.".to_string())
    } else {
        let line_word = if total == 1 { "line" } else { "lines" };
        (
            total,
            format!(
                "Exports {total} {line_word} in reading order \u{2014} the original OCR text plus the \u{201c}{profile_name}\u{201d} translation ({translated} already done)."
            ),
        )
    }
}

/// The transfer status/error line to show in the card, or
/// no line for any status this card's actions did not write
/// (an unrelated model status never leaks into the card).
fn transfer_status_line(status: &str) -> Option<&str> {
    const PREFIXES: [&str; 6] = [
        "Exported ",
        "Export failed:",
        "Export cancelled.",
        "Imported ",
        "Import failed:",
        "Import cancelled.",
    ];
    if PREFIXES.iter().any(|prefix| status.starts_with(*prefix))
        || status == "Run OCR first."
        || status == "Open a project first."
    {
        Some(status)
    } else {
        None
    }
}

/// Whether a transfer status line reports a failure (danger
/// styling); cancellations and success stay muted.
fn transfer_status_is_error(status: &str) -> bool {
    status.starts_with("Export failed:") || status.starts_with("Import failed:")
}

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

/// The available-state live line on the Updates card
/// (legacy "Update available: vX → vY").
fn update_available_line(current: &str, target: &str) -> String {
    if target.is_empty() {
        return STATUS_AVAILABLE.to_string();
    }
    if current.is_empty() {
        format!("Update available: v{target}")
    } else {
        format!("Update available: v{current} \u{2192} v{target}")
    }
}

/// The ready-state version line (legacy "Ready: vX → vY").
fn update_ready_line(current: &str, target: &str) -> String {
    if current.is_empty() {
        format!("Ready: v{target}")
    } else {
        format!("Ready: v{current} \u{2192} v{target}")
    }
}

/// The 72px scrollable release-notes inset (legacy Updates
/// card and popup parity; the 800-char cap is applied when the
/// descriptor is extracted, see platform::updater::short_notes).
fn update_notes_box(notes: SharedString, muted: Hsla, background: Hsla) -> impl IntoElement {
    div()
        .id(UPDATE_NOTES_SELECTOR)
        .debug_selector(|| UPDATE_NOTES_SELECTOR.to_string())
        .w_full()
        .h(px(72.))
        .p(px(6.))
        .rounded(px(6.))
        .bg(background)
        .overflow_y_scroll()
        .child(div().text_size(TEXT_LABEL).text_color(muted).child(notes))
}

/// Card Dismiss/Later (legacy handle_dismiss): while the popup
/// is showing, only hide it and keep the offer; otherwise clear
/// the offer so the card returns to its idle one-line status.
fn dismiss_update_offer(flow: &Entity<UpdateFlow>, cx: &mut App) {
    let popup_showing = flow.read(cx).popup_requested();
    let _ = flow.downgrade().update(cx, |flow, cx| {
        if popup_showing {
            flow.dismiss_popup(cx);
        } else {
            flow.dismiss_available(cx);
        }
    });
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
    },
    FieldDescriptor {
        id: "autosave_root",
        label: "Autosave folder",
        tab: SettingsTab::Advanced,
        keywords: &["advanced", "paths", "autosave", "cache", "folder"],
        control_kind: ControlKind::PathInput,
        validation: FieldValidation::NonEmpty,
    },
    FieldDescriptor {
        id: "config_file_path",
        label: "Config file",
        tab: SettingsTab::Advanced,
        keywords: &["advanced", "paths", "config", "settings", "file"],
        control_kind: ControlKind::PathInput,
        validation: FieldValidation::NonEmpty,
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
    },
    FieldDescriptor {
        id: "export_translation",
        label: "Export translation",
        tab: SettingsTab::Advanced,
        keywords: &[
            "advanced",
            "export",
            "save",
            "translation",
            "profile",
            "xml",
            "file",
            "backup",
        ],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
    },
    FieldDescriptor {
        id: "import_translation",
        label: "Import translation",
        tab: SettingsTab::Advanced,
        keywords: &[
            "advanced",
            "import",
            "load",
            "translation",
            "profile",
            "xml",
            "file",
            "overwrite",
        ],
        control_kind: ControlKind::Action,
        validation: FieldValidation::None,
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
        control_kind: ControlKind::Checkbox,
        validation: FieldValidation::None,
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
    },
];

/// Retained Advanced tab entity: the settings handle, a
/// copy of the shell-owned updater handle, the section the
/// active navigation tab selected, the reflected
/// file-association state, and the update-check lifecycle.
/// The translation transfer card additionally gets the
/// active project model from the shell via set_project
/// (SettingsView itself owns no project handle) and retains
/// its two profile pickers plus the new-profile-name input.
pub(crate) struct AdvancedTab {
    settings: Entity<SettingsState>,
    updater: UpdaterHandle,
    current_version: String,
    section: SettingsTab,
    /// Global-search filter (#355); `None` renders the
    /// selected section, `Some(query)` both sections with
    /// only the matching cards.
    search_filter: Option<String>,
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
    /// Active project handed in by the shell when it opens
    /// the settings dialog; None on Home/Onboarding (the
    /// transfer card then shows its open-a-project copy).
    project: Option<Entity<ProjectModel>>,
    /// Profile choices for the export picker (retained once).
    export_select: Entity<TransferProfileSelect>,
    /// Profile choices for the import overwrite picker.
    import_select: Entity<TransferProfileSelect>,
    /// New-profile-name field for import (retained once).
    import_name: Entity<InputState>,
    /// Profile options last pushed into both pickers; a
    /// project change re-syncs them at the next render.
    synced_profiles: Vec<TransferProfileOption>,
    /// A model notification asked for a picker re-sync.
    controls_dirty: bool,
    /// The last import request the Enter/Import path assembled
    /// (tests observe it instead of opening the native picker).
    #[cfg(test)]
    last_import_request: Option<(Option<ProfileId>, String)>,
    _project_subscription: Option<Subscription>,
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
        let empty_profiles = SearchableVec::<TransferProfileOption>::new(Vec::new());
        let export_select =
            cx.new(|cx| SelectState::new(empty_profiles.clone(), None, window, cx));
        let import_select =
            cx.new(|cx| SelectState::new(empty_profiles, None, window, cx));
        let import_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(IMPORT_NAME_PLACEHOLDER)
        });
        let export_subscription = cx.subscribe_in(
            &export_select,
            window,
            |_this, _state, event: &TransferProfileSelectEvent, _window, cx| {
                if matches!(event, SelectEvent::Confirm(_)) {
                    cx.notify();
                }
            },
        );
        let import_subscription = cx.subscribe_in(
            &import_select,
            window,
            |_this, _state, event: &TransferProfileSelectEvent, _window, cx| {
                if matches!(event, SelectEvent::Confirm(_)) {
                    cx.notify();
                }
            },
        );
        let import_name_subscription = cx.subscribe_in(
            &import_name,
            window,
            |this, _state, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => cx.notify(),
                // ST-15: the legacy text_input's on_submit made
                // Enter in this field run the Import action.
                InputEvent::PressEnter { .. } => {
                    this.submit_import_name(cx);
                }
                _ => {}
            },
        );
        Self {
            settings,
            updater,
            current_version,
            section: SettingsTab::Advanced,
            search_filter: None,
            assoc_registered,
            assoc_error: None,
            open_error: None,
            update_status: UpdateCheckStatus::Idle,
            check_task: None,
            update_flow: None,
            diagnostics_copied: false,
            project: None,
            export_select,
            import_select,
            import_name,
            synced_profiles: Vec::new(),
            controls_dirty: false,
            #[cfg(test)]
            last_import_request: None,
            _project_subscription: None,
            _subscriptions: vec![
                subscription,
                export_subscription,
                import_subscription,
                import_name_subscription,
            ],
        }
    }

    /// The shell-owned settings entity this tab edits.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// Apply the global-search filter (#355) before a render.
    /// Notify-free by design: the owning SettingsView renders
    /// this entity in the same frame.
    pub(crate) fn set_search_filter(&mut self, query: Option<String>) {
        self.search_filter = query;
    }

    /// Whether at least one of `ids` survives the active
    /// search filter; without one every card stays visible.
    fn search_matches(&self, ids: &[&str]) -> bool {
        match &self.search_filter {
            Some(query) => any_field_matches(ids, query),
            None => true,
        }
    }

    /// The navigation section currently rendered
    /// (Advanced or Updates).
    #[cfg(test)]
    pub(crate) fn section(&self) -> SettingsTab {
        self.section
    }

    /// The reflected file-association state (preflight
    /// assoc seam), as last read or toggled.
    #[cfg(test)]
    pub(crate) fn assoc_registered(&self) -> bool {
        self.assoc_registered
    }

    /// The active project model handed in by the shell, if any.
    // Read by the transfer-card tests.
    #[cfg(test)]
    pub(crate) fn project(&self) -> Option<&Entity<ProjectModel>> {
        self.project.as_ref()
    }

    /// The retained new-profile-name field (tests set its text).
    // Read by the transfer-card tests.
    #[cfg(test)]
    pub(crate) fn import_name_input(&self) -> &Entity<InputState> {
        &self.import_name
    }

    /// Point the transfer card at the active project. The shell
    /// calls this whenever it opens the settings dialog (None on
    /// Home/Onboarding); a changed model re-syncs the profile
    /// pickers and subscribes for status-line redraws, so the card
    /// always shows the project the editor is showing.
    pub(crate) fn set_project(
        &mut self,
        window: &mut Window,
        project: Option<Entity<ProjectModel>>,
        cx: &mut Context<Self>,
    ) {
        let same = match (&self.project, &project) {
            (Some(current), Some(next)) => current.entity_id() == next.entity_id(),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.project = project;
        self._project_subscription = None;
        if let Some(project) = &self.project {
            self._project_subscription = Some(cx.observe(project, |this, _model, cx| {
                this.controls_dirty = true;
                cx.notify();
            }));
        }
        self.synced_profiles.clear();
        // A new project starts from its own selected profile; a
        // same-id profile in the previous project must not leak
        // its picker choice across.
        self.export_select.update(cx, |state, cx| {
            state.set_selected_index(None, window, cx);
        });
        self.sync_transfer_profiles(window, cx);
        self.controls_dirty = false;
        cx.notify();
    }

    /// Push the project's current profile list into both pickers
    /// and keep their selections valid (the results panel's
    /// controls-sync shape). Export keeps a still-valid picker
    /// choice and otherwise falls back to the project's selected
    /// profile (legacy's filtered adv_export_profile); an import
    /// target the project no longer has is cleared.
    fn sync_transfer_profiles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (options, selected_id) = match &self.project {
            Some(project) => {
                let state = project.read(cx);
                let options = transfer_profile_options(state.project());
                let selected = resolve_export_profile(state.project(), None)
                    .map(|(id, _name, _total, _translated)| id);
                (options, selected)
            }
            None => (Vec::new(), None),
        };
        if options != self.synced_profiles {
            self.synced_profiles = options.clone();
            self.export_select.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(options.clone()), window, cx);
            });
            self.import_select.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(options.clone()), window, cx);
            });
        }
        // A picker choice that still names a real profile is the
        // user's explicit pick and survives model notifications;
        // only a missing/invalid choice falls back to the
        // project-selected profile.
        let current = self.export_select.read(cx).selected_value().copied();
        let desired = current
            .filter(|id| options.iter().any(|option| option.id == *id))
            .or(selected_id);
        match desired {
            Some(desired) => {
                if self.export_select.read(cx).selected_value() != Some(&desired) {
                    self.export_select.update(cx, |state, cx| {
                        state.set_selected_value(&desired, window, cx);
                    });
                }
            }
            None => {
                if self.export_select.read(cx).selected_value().is_some() {
                    self.export_select.update(cx, |state, cx| {
                        state.set_selected_index(None, window, cx);
                    });
                }
            }
        }
        let target = self.import_select.read(cx).selected_value().copied();
        if let Some(target) = target
            && !options.iter().any(|option| option.id == target)
        {
            self.import_select.update(cx, |state, cx| {
                state.set_selected_index(None, window, cx);
            });
        }
    }

    /// Export action: pick a destination, then write the chosen
    /// profile's XML through the project io seam. No project is a
    /// no-op (the card renders its open-a-project copy instead).
    pub(crate) fn export_translation(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let profile = self.export_select.read(cx).selected_value().copied();
        pick_and_export_translation(project, profile, cx);
    }

    /// Whether the Import action is enabled: a typed new-profile
    /// name or a picked overwrite target must exist (the legacy
    /// Import button's disabled predicate).
    fn import_ready(&self, cx: &App) -> bool {
        !self.import_name.read(cx).value().trim().is_empty()
            || self.import_select.read(cx).selected_value().is_some()
    }

    /// Enter in the new-profile-name field (legacy text_input
    /// on_submit): runs the same Import action when its predicate
    /// is satisfied, and reports whether it did.
    pub(crate) fn submit_import_name(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.import_ready(cx) {
            return false;
        }
        self.import_translation(cx);
        true
    }

    /// Import action: pick a file, then apply it through the
    /// project io seam with the card's overwrite target and typed
    /// new-profile name (legacy precedence).
    pub(crate) fn import_translation(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let target = self.import_select.read(cx).selected_value().copied();
        let new_name = self.import_name.read(cx).value().to_string();
        #[cfg(test)]
        {
            self.last_import_request = Some((target, new_name.clone()));
        }
        pick_and_import_translation(project, target, new_name, cx);
    }

    /// The last import request assembled by Enter/Import (tests
    /// observe it instead of opening the native picker).
    #[cfg(test)]
    pub(crate) fn last_import_request(&self) -> Option<&(Option<ProfileId>, String)> {
        self.last_import_request.as_ref()
    }

    /// Picker-free export continuation (the seam the Export
    /// action uses after the dialog; CI calls it directly).
    #[cfg(test)]
    pub(crate) fn export_translation_to(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let profile = self.export_select.read(cx).selected_value().copied();
        export_translation_to_path(project, profile, dest, cx);
    }

    /// Picker-free import continuation (the seam the Import
    /// action uses after the dialog; CI calls it directly).
    #[cfg(test)]
    pub(crate) fn import_translation_from(&mut self, src: PathBuf, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let target = self.import_select.read(cx).selected_value().copied();
        let new_name = self.import_name.read(cx).value().to_string();
        import_translation_from_path(project, target, new_name, src, cx);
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
                    .text_size(TEXT_LABEL)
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
            .child(div().text_size(TEXT_LABEL).child(label))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(SharedString::from(path.display().to_string())),
            )
            .child(
                div()
                    .text_size(TEXT_LABEL)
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
                paths_card.child(div().text_size(TEXT_LABEL).text_color(danger).child(error.clone()));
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
            .child(div().text_size(TEXT_LABEL).text_color(muted).child(ASSOC_HELPER));
        if let Some(error) = &self.assoc_error {
            assoc_card =
                assoc_card.child(div().text_size(TEXT_LABEL).text_color(danger).child(error.clone()));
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
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child("Diagnostics copied to the clipboard."),
            );
        }

        let searching = self.search_filter.is_some();
        let mut body = div().flex().flex_col().gap_4();
        if !searching {
            body = body.child(div().text_xl().child(TAB_TITLE));
        }
        if self.search_matches(&["models_dir", "autosave_root", "config_file_path"]) {
            body = body.child(paths_card);
        }
        if self.search_matches(&["file_association"]) {
            body = body.child(assoc_card);
        }
        if !searching {
            // Diagnostics is GPUI-only chrome with no field
            // descriptor; it belongs to the full Advanced page,
            // not to filtered search results.
            body = body.child(diagnostics_card);
        }
        if self.search_matches(&["export_translation", "import_translation"]) {
            body = body.child(self.render_transfer_card(cx));
        }
        body
    }

    /// The legacy Advanced "Translation transfer" card: export
    /// the picker's profile to XML, or import one back into a
    /// picked existing profile or a typed new name. The export
    /// copy follows the picker, and without a project the card
    /// swaps both its subtitle and body to the legacy copy. Shows
    /// the project model's transfer status/error line (written by
    /// the project io seam).
    fn render_transfer_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let border = cx.theme().border;
        let mut card = div()
            .debug_selector(|| TRANSFER_CARD_SELECTOR.to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::render_card_heading(
                TRANSFER_CARD_TITLE,
                transfer_card_subtitle(self.project.is_some()),
                cx,
            ));
        let Some(project) = &self.project else {
            return card
                .child(div().text_size(TEXT_LABEL).text_color(muted).child(TRANSFER_NO_PROJECT));
        };
        // ST-15: the description follows the Export picker (legacy
        // adv_export_profile), not always the project selection.
        let requested = self.export_select.read(cx).selected_value().copied();
        let (total, description, status) = {
            let state = project.read(cx);
            let (total, description) = transfer_export_summary(state.project(), requested);
            (total, description, state.status().clone())
        };
        let can_import = self.import_ready(cx);
        card = card
            .child(div().text_size(TEXT_LABEL).child(EXPORT_PROFILE_LABEL))
            .child(
                div()
                    .w_full()
                    .debug_selector(|| EXPORT_PROFILE_SELECTOR.to_string())
                    .child(
                        Select::new(&self.export_select)
                            .placeholder("Profile\u{2026}")
                            .accessibility_label(EXPORT_PROFILE_LABEL)
                            .w_full(),
                    ),
            )
            // The description and helper lines use the Iced 11px
            // label role (TH-03), not the kit's flattened text_sm.
            .child(
                div()
                    .debug_selector(|| TRANSFER_DESCRIPTION_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(SharedString::from(description)),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new(EXPORT_TRANSLATION_SELECTOR)
                        .debug_selector(|| EXPORT_TRANSLATION_SELECTOR.to_string())
                        .label("Export\u{2026}")
                        .disabled(total == 0)
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.export_translation(cx);
                        })),
                ),
            )
            .child(div().h(px(1.)).w_full().bg(border))
            .child(div().text_size(TEXT_LABEL).child(IMPORT_TARGET_LABEL))
            .child(
                div()
                    .w_full()
                    .debug_selector(|| IMPORT_TARGET_SELECTOR.to_string())
                    .child(
                        Select::new(&self.import_select)
                            .placeholder("Choose a profile to overwrite\u{2026}")
                            .accessibility_label(IMPORT_TARGET_LABEL)
                            .cleanable(true)
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .debug_selector(|| IMPORT_NAME_SELECTOR.to_string())
                    .child(Input::new(&self.import_name)),
            )
            .child(div().text_size(TEXT_LABEL).text_color(muted).child(IMPORT_HELPER))
            .child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(IMPORT_OVERWRITE_HELPER),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new(IMPORT_TRANSLATION_SELECTOR)
                        .debug_selector(|| IMPORT_TRANSLATION_SELECTOR.to_string())
                        .label("Import\u{2026}")
                        .disabled(!can_import)
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.import_translation(cx);
                        })),
                ),
            );
        if let Some(line) = transfer_status_line(status.as_str()) {
            let color = if transfer_status_is_error(line) {
                danger
            } else {
                muted
            };
            card = card.child(
                div()
                    .debug_selector(|| TRANSFER_STATUS_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(color)
                    .child(SharedString::from(line.to_string())),
            );
        }
        card
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = self.search_filter.is_some();
        let auto_check = self.settings.read(cx).settings().auto_check_updates;
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().primary;
        let foreground = cx.theme().foreground;
        let danger = cx.theme().danger;
        let border = cx.theme().border;
        let notes_bg = cx.theme().muted;
        let enabled = self.updater.is_enabled();
        let checking = self.update_status == UpdateCheckStatus::Checking;
        let current = self.current_version.clone();

        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .debug_selector(|| UPDATES_CARD_SELECTOR.to_string());
        if !searching {
            body = body.child(div().text_xl().child(UPDATES_TITLE));
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child("Get the latest version of EasyScanlate"),
                )
                .child(
                    div()
                        .debug_selector(|| AUTO_CHECK_SELECTOR.to_string())
                        .child(
                            Checkbox::new("advanced-auto-check-updates")
                                .label(AUTO_CHECK_LABEL)
                                .checked(auto_check)
                                .on_change(cx.listener(|this, checked, _window, cx| {
                                    this.set_auto_check_updates(*checked, cx);
                                })),
                        ),
                )
                .child(div().text_size(TEXT_LABEL).text_color(muted).child(AUTO_CHECK_HELPER))
                .child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(SharedString::from(format!(
                            "Current version: {current}"
                        ))),
                ),
        );

        // P7-03 (#158): a wired flow owns the live block (version
        // line, release notes, progress, and actions) so the card
        // mirrors the legacy Updates card; without one, the #116
        // local check and its one-line status are unchanged.
        let mut live = div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| UPDATE_LIVE_SELECTOR.to_string());
        if let Some(flow) = self.update_flow.clone() {
            let phase = flow.read(cx).machine().phase().clone();
            let line = flow.read(cx).machine().status_text(enabled);
            let descriptor = flow.read(cx).descriptor().cloned();
            let target = descriptor
                .as_ref()
                .map(|descriptor| descriptor.version.clone())
                .unwrap_or_default();
            let notes = descriptor
                .as_ref()
                .and_then(|descriptor| descriptor.notes.clone())
                .filter(|notes| !notes.trim().is_empty());

            live = live.child(div().h(px(1.)).w_full().bg(border));
            match &phase {
                UpdatePhase::Available => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(accent)
                            .child(SharedString::from(update_available_line(
                                &current, &target,
                            ))),
                    );
                    if let Some(notes) = notes.clone() {
                        live = live.child(update_notes_box(
                            SharedString::from(notes),
                            muted,
                            notes_bg,
                        ));
                    }
                    let download_flow = flow.clone();
                    let dismiss_flow = flow.clone();
                    live = live.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("advanced-download-update")
                                    .debug_selector(|| DOWNLOAD_UPDATE_SELECTOR.to_string())
                                    .primary()
                                    .label("Download")
                                    .on_click(cx.listener(
                                        move |_this, _event, _window, cx| {
                                            let _ = download_flow
                                                .downgrade()
                                                .update(cx, |flow, cx| {
                                                    flow.start_download(cx);
                                                });
                                        },
                                    )),
                            )
                            .child(
                                Button::new("advanced-dismiss-update")
                                    .debug_selector(|| DISMISS_UPDATE_SELECTOR.to_string())
                                    .outline()
                                    .label("Dismiss")
                                    .on_click(cx.listener(
                                        move |_this, _event, _window, cx| {
                                            dismiss_update_offer(&dismiss_flow, cx);
                                        },
                                    )),
                            ),
                    );
                    live = live.child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(DOWNLOAD_HELPER),
                    );
                }
                UpdatePhase::Downloading { progress } => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(accent)
                            .child(SharedString::from(format!(
                                "Downloading update \u{2014} {progress}%. Please keep the app open."
                            ))),
                    );
                    live = live.child(
                        div()
                            .w_full()
                            .debug_selector(|| UPDATE_PROGRESS_SELECTOR.to_string())
                            .child(
                                Progress::new("advanced-update-progress")
                                    .value(*progress as f32)
                                    .h(px(6.))
                                    .rounded(px(3.)),
                            ),
                    );
                    live = live.child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{progress}% \u{2014} the app will restart when it's finished."
                            ))),
                    );
                    let cancel_flow = flow.clone();
                    live = live.child(
                        div().flex().gap_2().child(
                            Button::new("advanced-cancel-update")
                                .debug_selector(|| CANCEL_UPDATE_SELECTOR.to_string())
                                .outline()
                                .label("Cancel download")
                                .on_click(cx.listener(
                                    move |_this, _event, _window, cx| {
                                        let _ = cancel_flow
                                            .downgrade()
                                            .update(cx, |flow, cx| {
                                                flow.cancel_download(cx);
                                            });
                                    },
                                )),
                        ),
                    );
                }
                UpdatePhase::ReadyToRestart => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(accent)
                            .child("Update ready \u{2014} restart to apply."),
                    );
                    if !target.is_empty() {
                        live = live.child(
                            div()
                                .text_size(TEXT_LABEL)
                                .text_color(muted)
                                .child(SharedString::from(update_ready_line(
                                    &current, &target,
                                ))),
                        );
                    }
                    if let Some(notes) = notes.clone() {
                        live = live.child(update_notes_box(
                            SharedString::from(notes),
                            muted,
                            notes_bg,
                        ));
                    }
                    let apply_flow = flow.clone();
                    let later_flow = flow.clone();
                    live = live.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("advanced-restart-update")
                                    .debug_selector(|| RESTART_UPDATE_SELECTOR.to_string())
                                    .primary()
                                    .label("Restart & Update")
                                    .on_click(cx.listener(
                                        move |_this, _event, _window, cx| {
                                            let _ = apply_flow
                                                .downgrade()
                                                .update(cx, |flow, cx| {
                                                    flow.start_apply(cx);
                                                });
                                        },
                                    )),
                            )
                            .child(
                                Button::new("advanced-later-update")
                                    .debug_selector(|| LATER_UPDATE_SELECTOR.to_string())
                                    .outline()
                                    .label("Later")
                                    .on_click(cx.listener(
                                        move |_this, _event, _window, cx| {
                                            dismiss_update_offer(&later_flow, cx);
                                        },
                                    )),
                            ),
                    );
                    live = live.child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(READY_HELPER),
                    );
                }
                UpdatePhase::Failed { phase, .. } => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(danger)
                            .child(SharedString::from(line.clone())),
                    );
                    let (label, id, selector, apply) = match phase {
                        FailurePhase::Check => {
                            (CHECK_AGAIN_LABEL, "advanced-check-updates", None, false)
                        }
                        FailurePhase::Download => (
                            "Retry download",
                            "advanced-retry-update",
                            Some(RETRY_UPDATE_SELECTOR),
                            false,
                        ),
                        FailurePhase::Apply => (
                            "Restart & Update",
                            "advanced-restart-update",
                            Some(RESTART_UPDATE_SELECTOR),
                            true,
                        ),
                    };
                    let retry_flow = flow.clone();
                    let mut button = Button::new(id).primary().label(label);
                    if let Some(selector) = selector {
                        button = button.debug_selector(move || selector.to_string());
                    }
                    live = live.child(div().flex().gap_2().child(
                        button.on_click(cx.listener(
                            move |_this, _event, _window, cx| {
                                let _ = retry_flow.downgrade().update(cx, |flow, cx| {
                                    if apply {
                                        flow.start_apply(cx);
                                    } else {
                                        flow.retry(cx);
                                    }
                                });
                            },
                        )),
                    ));
                }
                UpdatePhase::UpToDate => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(foreground)
                            .child("You're up to date."),
                    );
                    live = live.child(
                        div()
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(SharedString::from(format!("Current: v{current}"))),
                    );
                    live = live.child(self.check_button(CHECK_AGAIN_LABEL, !enabled, cx));
                    live = live.child(div().text_size(TEXT_LABEL).text_color(muted).child(STATUS_IDLE));
                }
                UpdatePhase::Idle => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(STATUS_IDLE),
                    );
                    live = live.child(self.check_button(CHECK_LABEL, !enabled, cx));
                }
                UpdatePhase::Checking => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_color(accent)
                            .child(STATUS_CHECKING),
                    );
                    live = live.child(self.check_button(CHECK_LABEL, true, cx));
                }
                UpdatePhase::Restarting => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(SharedString::from("Restarting\u{2026}")),
                    );
                }
                UpdatePhase::Disabled => {
                    live = live.child(
                        div()
                            .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                            .text_size(TEXT_LABEL)
                            .text_color(muted)
                            .child(STATUS_DISABLED),
                    );
                }
            }
        } else {
            live = live.child(
                div()
                    .debug_selector(|| UPDATE_VERSION_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(SharedString::from(update_status_text(
                        enabled,
                        self.update_status,
                    ))),
            );
            live = live.child(self.check_button(
                CHECK_LABEL,
                !enabled || checking,
                cx,
            ));
        }
        body.child(live)
    }

    /// The Updates-card manual check button (shared by the
    /// flow-delegated and local paths).
    fn check_button(
        &self,
        label: &'static str,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new("advanced-check-updates")
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.start_update_check(cx);
            }))
    }
}

impl Render for AdvancedTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Project changes are observed without a Window, so
        // the picker re-sync lands here, once per notification
        // (the results panel's drift guard).
        if self.controls_dirty {
            self.sync_transfer_profiles(window, cx);
            self.controls_dirty = false;
        }
        if self.search_filter.is_some() {
            // Global search (#355) shows both owned sections,
            // each filtered to its matching cards, like the
            // legacy advanced/updates card builders.
            let mut body = div()
                .flex()
                .flex_col()
                .gap_4()
                .child(self.render_advanced(cx));
            if self.search_matches(&["auto_check_updates", "check_for_updates"]) {
                body = body.child(self.render_updates(cx));
            }
            return body.into_any_element();
        }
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
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().muted_foreground)
                    .child(STUB_DETAIL),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::{
        EntryId, EntrySource, ModelEvent, NewEntry, ProfileId, Project, Quad,
    };
    use gpui_kit::component::input::InputEvent;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use crate::features::project::io::translation_io::read_import_from_disk;
    use crate::features::project::model::ProjectModel;
    use crate::features::settings_ui::navigation::SettingsTab;
    use crate::settings_state::SettingsState;
    use crate::platform::updater::{UpdateDescriptor, UpdateFlow, UpdatePhase};
    use crate::shell::services::UpdaterHandle;

    use super::{
        ADVANCED_SECTION_SELECTOR, AUTOSAVE_PATH_SELECTOR, CONFIG_PATH_SELECTOR, DESCRIPTORS,
        DISMISS_UPDATE_SELECTOR, DOWNLOAD_UPDATE_SELECTOR, EXPORT_PROFILE_SELECTOR,
        EXPORT_TRANSLATION_SELECTOR, IMPORT_NAME_SELECTOR, IMPORT_TARGET_SELECTOR,
        IMPORT_TRANSLATION_SELECTOR, LATER_UPDATE_SELECTOR, MODELS_PATH_SELECTOR,
        PathExpectation, PathValidation, RESTART_UPDATE_SELECTOR, STUB_DETAIL, STUB_TITLE,
        TRANSFER_CARD_SELECTOR, TRANSFER_DESCRIPTION_SELECTOR, TRANSFER_STATUS_SELECTOR,
        UPDATE_LIVE_SELECTOR, UPDATE_NOTES_SELECTOR, UPDATE_PROGRESS_SELECTOR,
        UPDATE_VERSION_SELECTOR, UPDATES_CARD_SELECTOR, UpdateCheckStatus, AdvancedTab,
        diagnostics_text, transfer_card_subtitle, transfer_export_summary,
        transfer_status_is_error, transfer_status_line, update_available_line, update_ready_line,
        update_status_text, validate_path, validation_message,
    };
    use super::super::super::registry::{ControlKind, FieldValidation};

    fn custom_settings(auto_check_updates: bool) -> easyscanlate_settings::Settings {
        easyscanlate_settings::Settings {
            auto_check_updates,
            ..easyscanlate_settings::Settings::default()
        }
    }

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-advanced-transfer-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// One page with two OCR entries and an EN profile holding a
    /// delta for the first entry when 'translated' is set.
    fn sample_project(translated: bool) -> (Project, Vec<EntryId>) {
        let mut project = Project::new();
        let image_id =
            project.add_image("pages/page-1.png".to_string(), 100.0, 100.0);
        let quad = Quad {
            points: [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
        };
        let mut ids = Vec::new();
        for text in ["first ocr", "second ocr"] {
            let event = project
                .append_ocr_for_image_with_event(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: text.to_string(),
                        score: 0.9,
                        quad,
                    }],
                )
                .expect("entry appended");
            let ModelEvent::EntriesAdded { ids: added, .. } = event else {
                panic!("expected EntriesAdded, got {event:?}");
            };
            ids.extend(added);
        }
        let (en_id, _created) = project.create_profile_with_event("EN");
        let _selected = project.select_profile_with_event(en_id);
        if translated {
            let _translated = project
                .set_translation_with_event(ids[0], Some("first translated".to_string()));
        }
        (project, ids)
    }

    /// The sample page plus a second ES profile holding one line
    /// of its own; EN stays the project-selected profile.
    fn sample_project_with_two_profiles(translated: bool) -> (Project, Vec<EntryId>) {
        let (mut project, ids) = sample_project(translated);
        let en = project.profiles.find_by_name("EN").expect("EN profile");
        let (es, _created) = project.create_profile_with_event("ES");
        let _selected = project.select_profile_with_event(es);
        let _translated = project
            .set_translation_with_event(ids[1], Some("second translated".to_string()));
        let _selected = project.select_profile_with_event(en);
        (project, ids)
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

    /// Debug bounds click (settings view precedent): the button
    /// selector must already be drawn this frame.
    fn click_selector(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(
            bounds.center(),
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        cx.simulate_mouse_up(
            bounds.center(),
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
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
                "export_translation",
                "import_translation",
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
                "Export translation",
                "Import translation",
                "Check for updates on startup",
                "Check for updates",
            ]
        );
        for field in &DESCRIPTORS[..6] {
            assert_eq!(field.tab, SettingsTab::Advanced, "{} home tab", field.id);
        }
        for field in &DESCRIPTORS[6..] {
            assert_eq!(field.tab, SettingsTab::Updates, "{} home tab", field.id);
        }
        assert_eq!(DESCRIPTORS[0].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[1].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[2].control_kind, ControlKind::PathInput);
        assert_eq!(DESCRIPTORS[3].control_kind, ControlKind::Switch);
        assert_eq!(DESCRIPTORS[4].control_kind, ControlKind::Action);
        assert_eq!(DESCRIPTORS[5].control_kind, ControlKind::Action);
        assert_eq!(DESCRIPTORS[6].control_kind, ControlKind::Checkbox);
        assert_eq!(DESCRIPTORS[7].control_kind, ControlKind::Action);
        for field in &DESCRIPTORS[..3] {
            assert_eq!(field.validation, FieldValidation::NonEmpty, "{}", field.id);
        }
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
        // Transfer card vocabulary (legacy advanced card terms).
        assert!(by_id("export_translation").matches_query("export xml"));
        assert!(by_id("export_translation").matches_query("translation profile"));
        assert!(by_id("import_translation").matches_query("import overwrite"));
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
    fn update_live_copy_matches_the_legacy_card() {
        assert_eq!(
            update_available_line("1.0.0", "1.1.0"),
            "Update available: v1.0.0 → v1.1.0"
        );
        assert_eq!(
            update_available_line("", "1.1.0"),
            "Update available: v1.1.0"
        );
        assert_eq!(
            update_available_line("1.0.0", ""),
            "An update is available."
        );
        assert_eq!(
            update_ready_line("1.0.0", "1.1.0"),
            "Ready: v1.0.0 → v1.1.0"
        );
        assert_eq!(update_ready_line("", "1.1.0"), "Ready: v1.1.0");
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

    /// P7-03 (#158) + ST-12 (#367): a tab wired with the shell
    /// update flow shows the legacy live block (version line,
    /// notes, actions), and Download downloads in place instead
    /// of only reopening the popup (seeded here; no network).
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
                    notes: Some("Fixed everything.".to_string()),
                });
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        for selector in [
            UPDATE_LIVE_SELECTOR,
            UPDATE_VERSION_SELECTOR,
            UPDATE_NOTES_SELECTOR,
            DOWNLOAD_UPDATE_SELECTOR,
            DISMISS_UPDATE_SELECTOR,
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "{selector} must draw for the seeded update"
            );
        }

        // Download starts the flow's download (legacy
        // UpdateDownload), it does not merely request the popup.
        click_selector(vcx, DOWNLOAD_UPDATE_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            flow.read_with(vcx, |flow, _cx| flow.phase().clone()),
            UpdatePhase::Downloading { progress: 0 },
            "Download entered the downloading phase"
        );
        assert!(
            vcx.debug_bounds(UPDATE_PROGRESS_SELECTOR).is_some(),
            "the 6px progress bar draws while downloading"
        );
        assert!(
            vcx.debug_bounds(DOWNLOAD_UPDATE_SELECTOR).is_none(),
            "the Download action is gone while downloading"
        );
        assert!(
            vcx.debug_bounds(UPDATE_NOTES_SELECTOR).is_none(),
            "notes render only while offering or ready"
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

    /// ST-12 (#367): Dismiss/Later follow the legacy rule — a
    /// requested popup is only hidden; without one the offer is
    /// cleared, so the card returns to its check row.
    #[gpui_kit::test]
    fn updates_dismiss_and_later_follow_the_legacy_popup_rule(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        let flow = vcx.update(|_window, cx| cx.new(|_| UpdateFlow::new(UpdaterHandle::new())));
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_update_flow(flow.clone(), cx);
                tab.set_section(SettingsTab::Updates, cx);
            });
            flow.update(cx, |flow, _cx| {
                flow.seed_available_for_test(UpdateDescriptor {
                    version: "9.9.9".to_string(),
                    notes: None,
                });
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            flow.read_with(vcx, |flow, _cx| flow.popup_requested()),
            "the seeded offer requests the popup"
        );

        // First Dismiss: hide the popup, keep the offer.
        click_selector(vcx, DISMISS_UPDATE_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(!flow.read_with(vcx, |flow, _cx| flow.popup_requested()));
        assert!(
            vcx.debug_bounds(DOWNLOAD_UPDATE_SELECTOR).is_some(),
            "the offer survives while its popup is hidden"
        );

        // Second Dismiss: no popup showing, so clear the offer.
        click_selector(vcx, DISMISS_UPDATE_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            flow.read_with(vcx, |flow, _cx| flow.phase().clone()),
            UpdatePhase::Idle
        );
        assert!(vcx.debug_bounds(DOWNLOAD_UPDATE_SELECTOR).is_none());
        assert!(vcx.debug_bounds(DISMISS_UPDATE_SELECTOR).is_none());

        // ReadyToRestart offers Restart & Update and Later; Later
        // without a popup clears the ready offer (legacy parity).
        vcx.update(|_window, cx| {
            flow.update(cx, |flow, cx| {
                flow.seed_available_for_test(UpdateDescriptor {
                    version: "9.9.9".to_string(),
                    notes: Some("Ready notes.".to_string()),
                });
                flow.seed_ready_for_test();
                flow.dismiss_popup(cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        for selector in [
            UPDATE_VERSION_SELECTOR,
            UPDATE_NOTES_SELECTOR,
            RESTART_UPDATE_SELECTOR,
            LATER_UPDATE_SELECTOR,
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector} must draw");
        }
        click_selector(vcx, LATER_UPDATE_SELECTOR);
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            flow.read_with(vcx, |flow, _cx| flow.phase().clone()),
            UpdatePhase::Idle
        );
        assert!(vcx.debug_bounds(LATER_UPDATE_SELECTOR).is_none());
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

    /// ST-15: the export copy follows the Export picker's
    /// profile (legacy adv_export_profile), falling back to the
    /// project selection only for a stale pick.
    #[test]
    fn transfer_export_summary_follows_the_requested_profile() {
        let (project, _ids) = sample_project_with_two_profiles(true);
        let en = project.profiles.find_by_name("EN").expect("EN profile");
        let es = project.profiles.find_by_name("ES").expect("ES profile");
        assert_eq!(
            project.profiles.selected_id(),
            en,
            "the fixture keeps EN project-selected"
        );

        let (total, description) = transfer_export_summary(&project, Some(en));
        assert_eq!(total, 2);
        assert!(description.contains("\u{201c}EN\u{201d}"), "{description}");
        assert!(description.contains("(1 already done)"), "{description}");

        let (total, description) = transfer_export_summary(&project, Some(es));
        assert_eq!(total, 2);
        assert!(description.contains("\u{201c}ES\u{201d}"), "{description}");
        assert!(
            description.contains("(1 already done)"),
            "the count belongs to the picked profile: {description}"
        );

        // A stale pick falls back to the project selection.
        let (_, description) = transfer_export_summary(&project, Some(ProfileId(999)));
        assert!(description.contains("\u{201c}EN\u{201d}"), "{description}");

        // No OCR lines keeps the legacy pre-export copy.
        let fresh = Project::new();
        let (total, description) = transfer_export_summary(&fresh, None);
        assert_eq!(total, 0);
        assert_eq!(
            description,
            "Run OCR first \u{2014} there are no lines to export."
        );
    }

    /// ST-15: Iced swapped the transfer card subtitle when no
    /// project was open, rather than keeping the export verb.
    #[test]
    fn transfer_card_subtitle_swaps_with_the_project_state() {
        assert_eq!(
            transfer_card_subtitle(true),
            "Export one profile to a file, or import one back"
        );
        assert_eq!(
            transfer_card_subtitle(false),
            "Save a translation profile to a file \u{2014} or bring one back"
        );
    }

    /// Pure layer: only this card's statuses render in the card
    /// and only failures take the danger color.
    #[test]
    fn transfer_status_lines_are_scoped_to_the_card() {
        for line in [
            "Exported 2 line(s) of \u{201c}EN\u{201d} to out.xml",
            "Export failed: disk full",
            "Export cancelled.",
            "Imported 2 line(s) into \u{201c}EN\u{201d}",
            "Import failed: bad xml",
            "Import cancelled.",
            "Run OCR first.",
        ] {
            assert_eq!(transfer_status_line(line), Some(line), "{line}");
            assert_eq!(
                transfer_status_is_error(line),
                line.starts_with("Export failed:") || line.starts_with("Import failed:"),
                "{line}"
            );
        }
        assert_eq!(transfer_status_line("Saved"), None);
        assert_eq!(transfer_status_line(""), None);
    }

    /// The card needs a project handle: without one it draws its
    /// open-a-project copy and no actions; with one it draws the
    /// two transfer actions and the project status line.
    #[gpui_kit::test]
    fn transfer_card_requires_a_project_handle(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(TRANSFER_CARD_SELECTOR).is_some(),
            "transfer card always draws"
        );
        for selector in [
            EXPORT_PROFILE_SELECTOR,
            IMPORT_TARGET_SELECTOR,
            IMPORT_NAME_SELECTOR,
            EXPORT_TRANSLATION_SELECTOR,
            IMPORT_TRANSLATION_SELECTOR,
        ] {
            assert!(
                vcx.debug_bounds(selector).is_none(),
                "{selector} is not drawn without a project"
            );
        }

        let (project, _ids) = sample_project(true);
        let model = vcx.update(|_window, cx| cx.new(|_| ProjectModel::new(project)));
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(model.clone()), cx);
            });
        });
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab
                .project()
                .map(|project| project.entity_id())),
            Some(model.entity_id()),
            "the card holds the project handle the shell handed in"
        );
        vcx.update(|window, cx| window.render_frame(cx));
        for selector in [
            EXPORT_PROFILE_SELECTOR,
            IMPORT_TARGET_SELECTOR,
            IMPORT_NAME_SELECTOR,
            EXPORT_TRANSLATION_SELECTOR,
            IMPORT_TRANSLATION_SELECTOR,
        ] {
            assert!(
                vcx.debug_bounds(selector).is_some(),
                "{selector} draws with a project"
            );
        }

        // The card mirrors the project model's transfer status
        // and re-renders from the model notification.
        vcx.update(|_window, cx| {
            model.update(cx, |model, cx| {
                model.set_status("Export failed: disk full", cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(TRANSFER_STATUS_SELECTOR).is_some(),
            "failure status line draws inside the card"
        );
    }

    /// Acceptance (#262): export -> import round-trips the
    /// profile text through the Advanced card's action seam (the
    /// same project/profile resolution the buttons use after the
    /// native picker), and the target lands on the imported
    /// profile.
    #[gpui_kit::test]
    fn transfer_actions_round_trip_profile_text(cx: &mut TestAppContext) {
        cx.update(crate::bootstrap::init_app);
        let dir = temp_dir("roundtrip");
        let (source_project, ids) = sample_project(true);
        let source = cx.new(|_| ProjectModel::new(source_project));
        let settings = cx.new(|_| SettingsState::new(custom_settings(true)));
        let (tab, vcx) = cx.add_window_view(|window, cx| {
            AdvancedTab::new(window, cx, settings, UpdaterHandle::new())
        });
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(source.clone()), cx);
            });
        });

        let xml = dir.join("EN.xml");
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| tab.export_translation_to(xml.clone(), cx));
        });
        vcx.run_until_parked();
        source.read_with(vcx, |model, _cx| {
            assert!(
                model
                    .status()
                    .as_str()
                    .starts_with("Exported 2 line(s) of \u{201c}EN\u{201d} to "),
                "export status: {}",
                model.status()
            );
        });
        let (profile, lines) = read_import_from_disk(&xml).expect("exported file parses");
        assert_eq!(profile, "EN");
        assert_eq!(lines.len(), 2);
        assert!(
            lines.iter().any(|line| line.text == "first translated"),
            "export carries the profile text"
        );

        // Fresh model with the same construction: entry ids line
        // up, and the profile text arrives only through import.
        let (target_project, target_ids) = sample_project(false);
        assert_eq!(target_ids, ids, "fixture ids align across models");
        let target =
            vcx.update(|_window, cx| cx.new(|_| ProjectModel::new(target_project)));
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(target.clone()), cx);
            });
        });
        let input = tab.read_with(vcx, |tab, _cx| tab.import_name_input().clone());
        vcx.update(|window, cx| {
            input.update(cx, |state, cx| {
                state.set_value("Imported EN".to_string(), window, cx);
            });
        });
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| tab.import_translation_from(xml.clone(), cx));
        });
        vcx.run_until_parked();
        target.read_with(vcx, |model, _cx| {
            assert!(
                model
                    .status()
                    .as_str()
                    .starts_with("Imported 2 line(s) into \u{201c}Imported EN\u{201d}"),
                "import status: {}",
                model.status()
            );
            assert_eq!(
                model.project().display_text_for(target_ids[0]),
                Some("first translated"),
                "profile text round-trips through the card actions"
            );
            assert_eq!(
                model.project().display_text_for(target_ids[1]),
                Some("second ocr"),
                "untranslated entries keep their OCR text"
            );
            let imported = model
                .project()
                .profiles
                .find_by_name("Imported EN")
                .expect("imported profile exists");
            assert_eq!(model.project().profiles.selected_id(), imported);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ST-15: the Export picker drives the card copy, its pick
    /// survives model notifications and the actual export, and
    /// Enter in the new-profile-name field submits the Import
    /// action (legacy on_submit).
    #[gpui_kit::test]
    fn transfer_card_follows_the_export_picker_and_enters_to_import(cx: &mut TestAppContext) {
        let (tab, _settings, vcx) = mount_tab!(cx, true);
        let (project, _ids) = sample_project_with_two_profiles(true);
        let model = vcx.update(|_window, cx| cx.new(|_| ProjectModel::new(project)));
        vcx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.set_project(window, Some(model.clone()), cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(TRANSFER_DESCRIPTION_SELECTOR).is_some(),
            "the description line draws"
        );

        let en_id = model.read_with(vcx, |model, _cx| {
            model.project().profiles.find_by_name("EN").expect("EN")
        });
        let es_id = model.read_with(vcx, |model, _cx| {
            model.project().profiles.find_by_name("ES").expect("ES")
        });
        let description =
            |vcx: &gpui_kit::VisualTestContext, tab: &Entity<AdvancedTab>| {
                tab.read_with(vcx, |tab, cx| {
                    let requested = tab.export_select.read(cx).selected_value().copied();
                    let project = tab.project().expect("project").read(cx).project();
                    transfer_export_summary(project, requested).1
                })
            };
        let before = description(vcx, &tab);
        assert!(before.contains("\u{201c}EN\u{201d}"), "{before}");
        assert_eq!(
            tab.read_with(vcx, |tab, cx| tab
                .export_select
                .read(cx)
                .selected_value()
                .copied()),
            Some(en_id),
            "the picker starts on the project selection"
        );

        let export_select = tab.read_with(vcx, |tab, _cx| tab.export_select.clone());
        vcx.update(|window, cx| {
            export_select.update(cx, |state, cx| {
                state.set_selected_value(&es_id, window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let after = description(vcx, &tab);
        assert!(after.contains("\u{201c}ES\u{201d}"), "{after}");

        // A project notification (status writes included) must not
        // snap the picker back to the project selection.
        vcx.update(|_window, cx| {
            model.update(cx, |model, cx| model.set_status("Saved", cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            tab.read_with(vcx, |tab, cx| tab
                .export_select
                .read(cx)
                .selected_value()
                .copied()),
            Some(es_id),
            "the explicit pick survives a model notification"
        );
        let after_notice = description(vcx, &tab);
        assert!(after_notice.contains("\u{201c}ES\u{201d}"), "{after_notice}");

        // The export action resolves the same picked profile.
        let dir = temp_dir("picked-profile");
        let xml = dir.join("ES.xml");
        vcx.update(|_window, cx| {
            tab.update(cx, |tab, cx| tab.export_translation_to(xml.clone(), cx));
        });
        vcx.run_until_parked();
        let (profile, lines) = read_import_from_disk(&xml).expect("exported file parses");
        assert_eq!(profile, "ES");
        assert!(
            lines.iter().any(|line| line.text == "second translated"),
            "the picked profile's text was exported"
        );

        // Enter in the new-profile-name field is the legacy
        // on_submit: inert while Import is disabled, then it
        // assembles the same request the Import action sends.
        let input = tab.read_with(vcx, |tab, _cx| tab.import_name_input().clone());
        vcx.update(|_window, cx| {
            input.update(cx, |_state, cx| {
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            });
        });
        assert!(
            tab.read_with(vcx, |tab, _cx| tab.last_import_request().is_none()),
            "Enter with no name and no target is inert"
        );
        vcx.update(|window, cx| {
            input.update(cx, |state, cx| {
                state.set_value("Entered ES".to_string(), window, cx);
            });
            input.update(cx, |_state, cx| {
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            });
        });
        assert_eq!(
            tab.read_with(vcx, |tab, _cx| tab.last_import_request().cloned()),
            Some((None, "Entered ES".to_string()))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
