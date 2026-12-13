//! Translation import/export for the GPUI editor
//! (issue #134): the single-profile XML exchange with
//! the kept-verbatim `easyscanlate-mmtl` translation
//! format, ported from the legacy Settings → Advanced
//! flow (`src/app/advanced.rs`) onto the `ProjectModel`
//! entity seams.
//!
//! Format (no new formats, issue scope): one
//! `<translation-export profile="...">` document, one
//! `<line entry_id file>` per visible entry with the
//! immutable OCR `<source>` and the profile-resolved
//! `<text>`. Import also accepts the legacy
//! `<delta><translation>` rows the mmtl parser already
//! handles. Translators edit `<text>` outside the app;
//! import writes it back as profile deltas and clears
//! deltas for entries the file does not list (legacy
//! overwrite semantics, counts reported in the status).
//!
//! Threading (guide task.md, io.rs precedent): the
//! pure planning/serialization helpers take owned
//! snapshots; blocking file reads/writes run on
//! `background_spawn`; picker dialogs run on the
//! foreground executor via `cx.spawn`
//! (`rfd::AsyncFileDialog`, plan section 11.1); results
//! are applied back through the (weak) model handle.
//! Errors keep the io module's status-line record *and*
//! raise the platform error dialog (Copy details, retry),
//! matching the legacy Advanced handlers.
//!
//! The picker entry points are the seams the Settings
//! Advanced transfer card binds (legacy `adv_export_profile`
//! / `adv_import_target` / `adv_import_name` state maps
//! to their parameters); the `*_to` / `*_from` seams are
//! what tests and that card call directly.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use easyscanlate_mmtl::translation::{TranslationLine, from_xml_str, to_xml_string};
use easyscanlate_model::{EntryId, ProfileId, Project};
use gpui_kit::{App, AppContext as _, Context, Entity};

use super::super::model::ProjectModel;
use super::super::project_settings::project_title;
use crate::platform::errors::{
    ErrorDialogSpec, ErrorRetry, show_error_dialog_with_retry_on_active_window,
};

/// Async/IO result of reading + parsing a translation
/// XML file: `(file_profile_name, lines)`.
pub(crate) type TranslationImportResult = Result<(String, Vec<TranslationLine>), String>;

/// Legacy `sanitize_filename` (`src/app/advanced.rs`):
/// keep alphanumerics and `-_. `, map everything else to
/// `_`, spaces become `_`, capped at 80 bytes (on a char
/// boundary, so multibyte titles cannot panic), empty
/// falls back to `"profile"`.
pub(crate) fn sanitize_filename(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    let t = out.trim().replace(' ', "_");
    if t.is_empty() {
        "profile".to_string()
    } else if t.len() > 80 {
        let mut end = 80;
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        t[..end].to_string()
    } else {
        t
    }
}

/// Every visible line as the AI receives it: image
/// order, `visible_for` per image, OCR `<source>` plus
/// the profile-resolved `<text>` (legacy `collect_lines`
/// parity). `None` when the profile no longer exists.
pub(crate) fn collect_lines(
    project: &Project,
    pid: ProfileId,
) -> Option<(String, Vec<TranslationLine>)> {
    let profile = project.profiles.iter().find(|p| p.id == pid)?;
    let pname = profile.name.clone();
    let mut lines = Vec::new();
    for image in project.images() {
        let filename = project
            .image(image.id)
            .map(|m| easyscanlate_translation::file_tag(&m.path))
            .unwrap_or_default();
        for entry in project.visible_for(image.id) {
            let text = project
                .resolved_text_for(pid, entry.id)
                .unwrap_or(&entry.text)
                .to_string();
            lines.push(TranslationLine {
                id: entry.id.0,
                file: filename.clone(),
                source: entry.text.clone(),
                text,
            });
        }
    }
    Some((pname, lines))
}

/// Resolve the export profile (legacy `resolve_export`):
/// the requested profile when it still exists, else the
/// selected one. Returns `(profile_id, name, total
/// visible, translated-in-that-profile)`.
pub(crate) fn resolve_export_profile(
    project: &Project,
    requested: Option<ProfileId>,
) -> Option<(ProfileId, String, usize, usize)> {
    let pid = requested
        .filter(|id| project.profiles.iter().any(|p| p.id == *id))
        .unwrap_or_else(|| project.profiles.selected_id());
    let profile = project.profiles.iter().find(|p| p.id == pid)?;
    let name = profile.name.clone();
    let total = project.visible_entries().count();
    let translated = project
        .visible_entries()
        .filter(|e| profile.translation_of(e.id).is_some())
        .count();
    Some((pid, name, total, translated))
}

/// Legacy default export file name:
/// `{sanitized title}_{sanitized profile}.xml`.
pub(crate) fn export_default_filename(title: &str, profile_name: &str) -> String {
    format!(
        "{}_{}.xml",
        sanitize_filename(title),
        sanitize_filename(profile_name)
    )
}

/// Serialize one profile's lines to the exchange XML
/// (blocking-free pure step; callers run file IO
/// off-thread).
pub(crate) fn serialize_export(profile: &str, lines: &[TranslationLine]) -> Result<String, String> {
    to_xml_string(profile, lines)
}

/// Parse an exchange XML document into
/// `(file_profile_name, lines)` (pure step).
pub(crate) fn parse_import(text: &str) -> TranslationImportResult {
    from_xml_str(text)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to `dest` via a temporary sibling in the
/// same directory, replaced over `dest` only once
/// complete (previous file restorable until the swap), so
/// a failed export never truncates an existing file.
fn write_file_atomically(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".easyscanlate-export-{}-{n}.xml", std::process::id());
    let tmp = match dest.parent() {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    };
    let result = std::fs::write(&tmp, bytes)
        .map_err(|e| format!("write {}: {e}", dest.display()))
        .and_then(|()| {
            if dest.exists() {
                let backup = tmp.with_extension("bak.xml");
                std::fs::rename(dest, &backup)
                    .map_err(|e| format!("write {}: {e}", dest.display()))?;
                match std::fs::rename(&tmp, dest) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&backup);
                        Ok(())
                    }
                    Err(e) => {
                        let _ = std::fs::rename(&backup, dest);
                        Err(format!("write {}: {e}", dest.display()))
                    }
                }
            } else {
                std::fs::rename(&tmp, dest).map_err(|e| format!("write {}: {e}", dest.display()))
            }
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Write one profile's translation exchange file
/// (blocking; call on the background executor). The
/// success string is the legacy status wording.
pub(crate) fn write_export_to_disk(
    path: &Path,
    profile: &str,
    lines: &[TranslationLine],
) -> Result<String, String> {
    let xml = serialize_export(profile, lines)?;
    write_file_atomically(path, xml.as_bytes())?;
    Ok(format!(
        "Exported {} line(s) of “{profile}” to {}",
        lines.len(),
        path.display()
    ))
}

/// Read and parse a translation exchange file
/// (blocking; call on the background executor).
pub(crate) fn read_import_from_disk(path: &Path) -> TranslationImportResult {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse_import(&text)
}

/// A validated import, ready to apply: the resolved
/// target profile *name* (before the original-profile
/// fork), one store per known entry (imported text, or
/// `None` to clear - legacy overwrite semantics: a text
/// equal to the OCR text also stores `None`), and the
/// report counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportPlan {
    pub target_name: String,
    pub entries: Vec<(EntryId, Option<String>)>,
    pub applied: usize,
    pub cleared: usize,
    pub unknown: usize,
}

/// Plan an import against the current project (legacy
/// `handle_import_loaded` resolution, pure):
///
/// - target name: trimmed `new_name` when non-empty,
///   else the `target` profile's name, else the file's
///   profile name; empty overall is an error;
/// - duplicate ids last-win (document order);
/// - unknown ids are counted, not applied;
/// - every known entry gets a store: its imported text
///   (`None` when it equals the OCR text) or `None` to
///   clear when the file does not list it.
pub(crate) fn plan_import(
    project: &Project,
    file_profile: &str,
    lines: &[TranslationLine],
    target: Option<ProfileId>,
    new_name: &str,
) -> Result<ImportPlan, String> {
    let trimmed = new_name.trim().to_string();
    let target_name = if !trimmed.is_empty() {
        trimmed
    } else if let Some(tid) = target
        && let Some(p) = project.profiles.iter().find(|p| p.id == tid)
    {
        p.name.clone()
    } else {
        file_profile.to_string()
    };
    if target_name.trim().is_empty() {
        return Err("pick a profile or enter a name.".to_string());
    }

    let mut map: HashMap<u64, String> = HashMap::with_capacity(lines.len());
    for line in lines {
        map.insert(line.id, line.text.clone());
    }
    let known: Vec<(EntryId, String)> = project
        .all_entries()
        .iter()
        .map(|e| (e.id, e.text.clone()))
        .collect();
    let known_ids: HashSet<u64> = known.iter().map(|(id, _)| id.0).collect();
    let matched = map.keys().filter(|id| known_ids.contains(id)).count();
    let unknown = map.len().saturating_sub(matched);

    let mut entries = Vec::with_capacity(known.len());
    let mut applied = 0usize;
    for (eid, ocr_text) in &known {
        if let Some(t) = map.get(&eid.0) {
            let stored = if t == ocr_text { None } else { Some(t.clone()) };
            entries.push((*eid, stored));
            applied += 1;
        } else {
            entries.push((*eid, None));
        }
    }
    let cleared = known.len().saturating_sub(applied);
    Ok(ImportPlan {
        target_name,
        entries,
        applied,
        cleared,
        unknown,
    })
}

/// Outcome of applying an import plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportOutcome {
    /// Final profile the texts landed in (after forking
    /// off the original profile).
    pub profile_id: ProfileId,
    pub target_name: String,
    /// Legacy fork parenthetical, empty when no fork.
    pub fork_note: String,
}

/// Ensure a profile named `name` exists and is selected
/// (the empty-entries import still creates/selects its
/// target, legacy parity).
fn ensure_profile(
    model: &mut ProjectModel,
    name: &str,
    cx: &mut Context<ProjectModel>,
) -> ProfileId {
    match model.project().profiles.find_by_name(name) {
        Some(id) => {
            let _ = model.select_profile(id, cx);
            id
        }
        None => {
            let id = model.create_profile(name.to_string(), cx);
            let _ = model.select_profile(id, cx);
            id
        }
    }
}

/// Apply a validated import plan to the model.
///
/// The original ("Default") profile never holds deltas:
/// an import targeting it forks the same way inline edits
/// do (legacy parity) instead of writing into the OCR
/// source of truth. All stores go through the one
/// multi-entry store, so profile creation/selection and
/// every text write land as one coherent batch behind
/// the plan's fork events.
pub(crate) fn apply_import(
    model: &mut ProjectModel,
    plan: &ImportPlan,
    cx: &mut Context<ProjectModel>,
) -> ImportOutcome {
    let original_id = model.project().profiles.original_id();
    let requested_id = model.project().profiles.find_by_name(&plan.target_name);
    let mut fork_note = String::new();
    let mut final_name = plan.target_name.clone();
    let mut final_id: Option<ProfileId> = None;

    if requested_id == Some(original_id) {
        let _ = model.select_profile(original_id, cx);
        match model.fork_for_edit(cx) {
            Some(fork_name) => {
                fork_note = format!(
                    " (forked from “{target}” into “{fork_name}”)",
                    target = plan.target_name
                );
                final_id = Some(model.project().profiles.selected_id());
                final_name = fork_name;
            }
            None => {
                let name = model.project().profiles.next_available_name();
                let id = model.create_profile(name.clone(), cx);
                let _ = model.select_profile(id, cx);
                fork_note = format!(
                    " (forked from “{target}” into “{name}”)",
                    target = plan.target_name
                );
                final_id = Some(id);
                final_name = name;
            }
        }
    }

    let profile_id = if plan.entries.is_empty() {
        final_id.unwrap_or_else(|| ensure_profile(model, &final_name, cx))
    } else {
        model.store_translations(&final_name, &plan.entries, cx)
    };
    debug_assert_eq!(
        model.project().profiles.selected_id(),
        profile_id,
        "overwrite must land on the resolved target profile"
    );
    ImportOutcome {
        profile_id,
        target_name: final_name,
        fork_note,
    }
}

/// Legacy import status wording.
pub(crate) fn import_status(plan: &ImportPlan, outcome: &ImportOutcome) -> String {
    format!(
        "Imported {applied} line(s) into “{target}”{fork_note} \
         ({cleared} cleared, {unknown} unknown skipped). Save to persist.",
        applied = plan.applied,
        target = outcome.target_name,
        fork_note = outcome.fork_note,
        cleared = plan.cleared,
        unknown = plan.unknown,
    )
}

/// Owned export snapshot taken on the foreground thread.
/// `Err` carries the full legacy status text.
struct ExportSnapshot {
    profile_name: String,
    lines: Vec<TranslationLine>,
}

fn export_snapshot(
    model: &ProjectModel,
    requested: Option<ProfileId>,
) -> Result<ExportSnapshot, String> {
    let project = model.project();
    let (pid, _name, total, _translated) = resolve_export_profile(project, requested)
        .ok_or_else(|| "Export failed: profile is gone.".to_string())?;
    if total == 0 {
        return Err("Run OCR first.".to_string());
    }
    let (profile_name, lines) =
        collect_lines(project, pid).ok_or_else(|| "Export failed: profile is gone.".to_string())?;
    if lines.is_empty() {
        return Err("Run OCR first.".to_string());
    }
    Ok(ExportSnapshot {
        profile_name,
        lines,
    })
}

fn apply_export_result(
    model: &mut ProjectModel,
    result: Result<String, String>,
    dest: &Path,
    profile: Option<ProfileId>,
    cx: &mut Context<ProjectModel>,
) {
    match result {
        Ok(msg) => model.set_status(msg, cx),
        Err(error) => {
            model.set_status(format!("Export failed: {error}"), cx);
            // Blocking exchange failure: the status line stays the
            // record, and the error service interrupts with Copy
            // details plus a retry of the same destination.
            let retry = ErrorRetry::new("Try again", {
                let weak = cx.weak_entity();
                let dest = dest.to_path_buf();
                move |_window, cx| {
                    if let Some(model) = weak.upgrade() {
                        export_translation_to(model, profile, dest.clone(), cx);
                    }
                }
            });
            show_error_dialog_with_retry_on_active_window(
                cx,
                ErrorDialogSpec::new("Couldn't export translations", error)
                    .with_details(dest.display().to_string()),
                retry,
            );
        }
    }
}

fn apply_import_result(
    model: &mut ProjectModel,
    target: Option<ProfileId>,
    new_name: &str,
    src: &Path,
    result: TranslationImportResult,
    cx: &mut Context<ProjectModel>,
) {
    let (file_profile, lines) = match result {
        Ok(v) => v,
        Err(error) => {
            model.set_status(format!("Import failed: {error}"), cx);
            // Legacy Advanced parity: a read/parse failure is
            // blocking; plan/validation refusals below stay on the
            // status line only.
            let retry = ErrorRetry::new("Try again", {
                let weak = cx.weak_entity();
                let src = src.to_path_buf();
                let new_name = new_name.to_string();
                move |_window, cx| {
                    if let Some(model) = weak.upgrade() {
                        import_translation_from(model, target, new_name.clone(), src.clone(), cx);
                    }
                }
            });
            show_error_dialog_with_retry_on_active_window(
                cx,
                ErrorDialogSpec::new("Couldn't import translations", error)
                    .with_details(src.display().to_string()),
                retry,
            );
            return;
        }
    };
    match plan_import(model.project(), &file_profile, &lines, target, new_name) {
        Ok(plan) => {
            let outcome = apply_import(model, &plan, cx);
            let status = import_status(&plan, &outcome);
            model.set_status(status, cx);
        }
        Err(e) => model.set_status(format!("Import failed: {e}"), cx),
    }
}

/// Export the resolved profile's translations to `dest`
/// without a picker (the picker's continuation and tests
/// call this seam shape). The snapshot is taken on the
/// foreground thread; the file write runs off-thread.
/// Refusals change no model state and stay on the status
/// line; a failed write keeps the status and raises the
/// error dialog with a retry of the same destination.
pub(crate) fn export_translation_to(
    model: Entity<ProjectModel>,
    profile: Option<ProfileId>,
    dest: PathBuf,
    cx: &mut App,
) {
    let snapshot = model.update(cx, |model, _cx| export_snapshot(model, profile));
    match snapshot {
        Err(status) => {
            let _ = model.update(cx, |model, cx| model.set_status(status, cx));
        }
        Ok(snapshot) => {
            let weak = model.downgrade();
            cx.spawn(async move |cx| {
                let dest_for_write = dest.clone();
                let result = cx
                    .background_spawn(async move {
                        write_export_to_disk(
                            &dest_for_write,
                            &snapshot.profile_name,
                            &snapshot.lines,
                        )
                    })
                    .await;
                let _ = weak.update(cx, |model, cx| {
                    apply_export_result(model, result, &dest, profile, cx)
                });
            })
            .detach();
        }
    }
}

/// Import translations from `src` without a picker.
/// `target`/`new_name` are the legacy Settings Advanced
/// selections (explicit name wins, then target profile,
/// then the file's profile). The read/parse runs
/// off-thread; a failed read changes no model state,
/// reports in the status line, and raises the error
/// dialog with a retry of the same file. Plan/validation
/// refusals stay status-only.
pub(crate) fn import_translation_from(
    model: Entity<ProjectModel>,
    target: Option<ProfileId>,
    new_name: String,
    src: PathBuf,
    cx: &mut App,
) {
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let src_for_read = src.clone();
        let result = cx
            .background_spawn(async move { read_import_from_disk(&src_for_read) })
            .await;
        let _ = weak.update(cx, |model, cx| {
            apply_import_result(model, target, &new_name, &src, result, cx)
        });
    })
    .detach();
}

/// Pick a translation XML destination with the native
/// dialog (foreground task), then export off-thread.
/// Legacy pre-picker refusals (`Run OCR first.`) happen
/// before the dialog; cancelling reports
/// `Export cancelled.` in the status line.
pub(crate) fn pick_and_export_translation(
    model: Entity<ProjectModel>,
    profile: Option<ProfileId>,
    cx: &mut App,
) {
    let (pid_name_total, title) = {
        let model_ref = model.read(cx);
        let resolved = resolve_export_profile(model_ref.project(), profile);
        let title = project_title(model_ref.mmtl_path()).to_string();
        (resolved, title)
    };
    let Some((_pid, profile_name, total, _translated)) = pid_name_total else {
        let _ = model.update(cx, |model, cx| {
            model.set_status("Open a project first.", cx)
        });
        return;
    };
    if total == 0 {
        let _ = model.update(cx, |model, cx| model.set_status("Run OCR first.", cx));
        return;
    }
    let default_name = export_default_filename(&title, &profile_name);
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let picked = rfd::AsyncFileDialog::new()
            .add_filter("Translation XML (.xml)", &["xml"])
            .set_file_name(&default_name)
            .save_file()
            .await;
        let Some(file) = picked else {
            let _ = weak.update(cx, |model, cx| model.set_status("Export cancelled.", cx));
            return;
        };
        let dest = file.path().to_path_buf();
        // Re-resolve and re-collect at pick time (legacy parity).
        let snapshot = weak.update(cx, |model, _cx| export_snapshot(model, profile));
        let Ok(snapshot) = snapshot else {
            return;
        };
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(status) => {
                let _ = weak.update(cx, |model, cx| model.set_status(status, cx));
                return;
            }
        };
        let dest_for_write = dest.clone();
        let result = cx
            .background_spawn(async move {
                write_export_to_disk(&dest_for_write, &snapshot.profile_name, &snapshot.lines)
            })
            .await;
        let _ = weak.update(cx, |model, cx| {
            apply_export_result(model, result, &dest, profile, cx)
        });
    })
    .detach();
}

/// Pick a translation XML file with the native dialog
/// (foreground task), then import off-thread.
/// Cancelling reports `Import cancelled.` in the status
/// line (legacy parity).
pub(crate) fn pick_and_import_translation(
    model: Entity<ProjectModel>,
    target: Option<ProfileId>,
    new_name: String,
    cx: &mut App,
) {
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let picked = rfd::AsyncFileDialog::new()
            .add_filter("Translation XML (.xml)", &["xml"])
            .pick_file()
            .await;
        let Some(file) = picked else {
            let _ = weak.update(cx, |model, cx| model.set_status("Import cancelled.", cx));
            return;
        };
        let src = file.path().to_path_buf();
        let src_for_read = src.clone();
        let result = cx
            .background_spawn(async move { read_import_from_disk(&src_for_read) })
            .await;
        let _ = weak.update(cx, |model, cx| {
            apply_import_result(model, target, &new_name, &src, result, cx)
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyscanlate_model::{
        EntryId, EntrySource, ModelEvent, NewEntry, ProfileId, Project, Quad,
    };
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{
        ExportSnapshot, apply_import, collect_lines, export_default_filename, export_snapshot,
        export_translation_to, import_status, import_translation_from, plan_import,
        read_import_from_disk, resolve_export_profile, sanitize_filename, write_export_to_disk,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;
    use crate::platform::errors::test_support::{click, open_host, render_dialog};
    use crate::platform::errors::{ERROR_MESSAGE_SELECTOR, ERROR_OK_SELECTOR};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "easyscanlate-translation-io-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Two images (2 + 1 entries) and an `EN` profile
    /// holding a delta for the first entry only.
    fn sample_project() -> (Project, Vec<EntryId>, ProfileId, ProfileId) {
        let mut project = Project::new();
        let original_id = project.profiles.original_id();
        let img1 = project.add_image("pages/page-1.png".to_string(), 100.0, 100.0);
        let img2 = project.add_image("pages/page-2.png".to_string(), 100.0, 100.0);
        let quad = Quad {
            points: [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
        };
        let mut ids = Vec::new();
        for (image_id, texts) in [
            (img1, vec!["first ocr", "second ocr"]),
            (img2, vec!["third ocr"]),
        ] {
            let entries: Vec<NewEntry> = texts
                .iter()
                .map(|text| NewEntry {
                    source: EntrySource::AutoOcr,
                    text: text.to_string(),
                    score: 0.9,
                    quad,
                })
                .collect();
            let event = project
                .append_ocr_for_image_with_event(image_id, entries)
                .expect("entry appended");
            let ModelEvent::EntriesAdded { ids: added, .. } = event else {
                panic!("expected EntriesAdded, got {event:?}");
            };
            ids.extend(added);
        }
        let (en_id, _created) = project.create_profile_with_event("EN");
        let _selected = project.select_profile_with_event(en_id);
        let _translated =
            project.set_translation_with_event(ids[0], Some("first translated".to_string()));
        (project, ids, en_id, original_id)
    }

    fn line_fields(
        lines: &[easyscanlate_mmtl::translation::TranslationLine],
    ) -> Vec<(u64, String, String, String)> {
        lines
            .iter()
            .map(|l| (l.id, l.file.clone(), l.source.clone(), l.text.clone()))
            .collect()
    }

    /// Pure layer: collect falls back to OCR text where a
    /// profile has no delta, keeps image/entry order and
    /// file tags, and hides soft-deleted entries.
    #[test]
    fn collect_lines_resolves_text_and_skips_deleted() {
        let (mut project, ids, en_id, _original) = sample_project();
        let _deleted = project.delete_entry_with_event(ids[1]);

        let (name, lines) = collect_lines(&project, en_id).expect("profile exists");
        assert_eq!(name, "EN");
        assert_eq!(
            line_fields(&lines),
            vec![
                (
                    ids[0].0,
                    "page-1.png".to_string(),
                    "first ocr".to_string(),
                    "first translated".to_string()
                ),
                (
                    ids[2].0,
                    "page-2.png".to_string(),
                    "third ocr".to_string(),
                    "third ocr".to_string()
                ),
            ],
            "deleted entry hidden, OCR fallback where no delta"
        );
        assert!(collect_lines(&project, ProfileId(999)).is_none());
    }

    /// Pure layer: export resolution falls back to the
    /// selected profile for missing/stale requests and
    /// counts translated-vs-total visible entries.
    #[test]
    fn resolve_export_profile_falls_back_to_selected() {
        let (project, _ids, en_id, _original) = sample_project();
        for requested in [None, Some(ProfileId(999))] {
            let (pid, name, total, translated) =
                resolve_export_profile(&project, requested).expect("resolves");
            assert_eq!(pid, en_id);
            assert_eq!(name, "EN");
            assert_eq!(total, 3);
            assert_eq!(translated, 1);
        }
    }

    /// Pure layer: legacy filename sanitizing, including
    /// the multibyte-safe 80-byte cap.
    #[test]
    fn sanitize_filename_matches_legacy() {
        assert_eq!(sanitize_filename("Solo Leveling"), "Solo_Leveling");
        assert_eq!(sanitize_filename("a/b:c*d"), "a_b_c_d");
        assert_eq!(sanitize_filename(""), "profile");
        assert_eq!(sanitize_filename("   "), "profile");
        let long = "x".repeat(120);
        assert_eq!(sanitize_filename(&long).len(), 80);
        let unicode = "é".repeat(100);
        let sanitized = sanitize_filename(&unicode);
        assert!(
            sanitized.len() <= 80,
            "byte cap respected: {}",
            sanitized.len()
        );
        assert_eq!(
            export_default_filename("My Chapter!", "EN (auto)"),
            "My_Chapter__EN__auto_.xml"
        );
    }

    /// Acceptance (pure layer): an exported file parses
    /// back to the same profile and lines, special
    /// characters included (existing fixture shape).
    #[test]
    fn export_file_round_trips_through_disk() {
        let dir = temp_dir("roundtrip");
        let (mut project, ids, en_id, _original) = sample_project();
        let _special = project
            .set_translation_with_event(ids[2], Some("Tom & \"Jerry\" <tag> 'quoted'".to_string()));
        let (name, lines) = collect_lines(&project, en_id).expect("collect");
        let dest = dir.join("EN.xml");

        let msg = write_export_to_disk(&dest, &name, &lines).expect("write export");
        assert_eq!(
            msg,
            format!("Exported 3 line(s) of “EN” to {}", dest.display())
        );

        let (profile, parsed) = read_import_from_disk(&dest).expect("parse export");
        assert_eq!(profile, "EN");
        assert_eq!(line_fields(&parsed), line_fields(&lines));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Legacy rows: `<delta><translation>` documents and
    /// the missing-profile validation error.
    #[test]
    fn parse_import_accepts_legacy_delta_rows() {
        let text = "<translation-export version=\"1\" profile=\"EN\">\n\
                    <delta entry_id=\"7\"><translation>hello</translation></delta>\n\
                    </translation-export>";
        let (profile, lines) = super::parse_import(text).expect("legacy rows parse");
        assert_eq!(profile, "EN");
        assert_eq!(
            line_fields(&lines),
            vec![(7, String::new(), String::new(), "hello".to_string())]
        );

        let err =
            super::parse_import("<translation-export><line entry_id=\"1\"/></translation-export>")
                .expect_err("missing profile must fail");
        assert!(err.contains("profile"), "validation reported: {err}");
    }

    /// Pure layer: import target-name precedence is the
    /// legacy order (explicit name > target profile >
    /// file profile), with the empty-name refusal.
    #[test]
    fn plan_import_resolves_target_name_by_precedence() {
        let (project, _ids, en_id, _original) = sample_project();
        let lines: Vec<easyscanlate_mmtl::translation::TranslationLine> = Vec::new();

        let plan = plan_import(&project, "FileProfile", &lines, Some(en_id), "  New Name  ")
            .expect("plan");
        assert_eq!(plan.target_name, "New Name");

        let plan = plan_import(&project, "FileProfile", &lines, Some(en_id), "  ").expect("plan");
        assert_eq!(plan.target_name, "EN");

        let plan =
            plan_import(&project, "FileProfile", &lines, ProfileId(999).into(), "").expect("plan");
        assert_eq!(plan.target_name, "FileProfile");

        let err = plan_import(&project, "", &lines, None, " ").expect_err("empty name refused");
        assert!(err.contains("pick a profile"), "refusal reported: {err}");
    }

    /// Pure layer: duplicates last-win, unknown ids are
    /// counted, unlisted entries clear, and text equal to
    /// the OCR source stores `None` while still counting
    /// as applied (legacy overwrite semantics).
    #[test]
    fn plan_import_last_wins_unknown_and_clearing() {
        let (project, ids, _en, _original) = sample_project();
        let mk = |id: u64, text: &str| easyscanlate_mmtl::translation::TranslationLine {
            id,
            file: "page-1.png".to_string(),
            source: String::new(),
            text: text.to_string(),
        };
        let lines = vec![
            mk(ids[0].0, "stale duplicate"),
            mk(ids[0].0, "final text"),
            mk(ids[1].0, "second ocr"), // equals OCR -> stored None
            mk(9999, "unknown"),
        ];
        let plan = plan_import(&project, "EN", &lines, None, "").expect("plan");
        assert_eq!(plan.target_name, "EN");
        assert_eq!(plan.applied, 2);
        assert_eq!(plan.cleared, 1);
        assert_eq!(plan.unknown, 1);
        assert_eq!(
            plan.entries,
            vec![
                (ids[0], Some("final text".to_string())),
                (ids[1], None),
                (ids[2], None),
            ]
        );
    }

    fn model_with_sample(
        cx: &mut TestAppContext,
    ) -> (
        gpui_kit::Entity<ProjectModel>,
        Vec<EntryId>,
        ProfileId,
        ProfileId,
    ) {
        let (project, ids, en_id, original_id) = sample_project();
        let model = cx.new(|_| ProjectModel::new(project));
        (model, ids, en_id, original_id)
    }

    /// Acceptance (entity layer): the export seam writes
    /// a parseable file off-thread and reports the legacy
    /// success status; a missing-folder failure reports
    /// in the status and dirties nothing.
    #[gpui_kit::test]
    fn export_seam_writes_file_and_reports(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("exportseam");
        let (model, _ids, _en, _original) = model_with_sample(cx);
        let dest = dir.join("out.xml");

        cx.update(|cx| export_translation_to(model.clone(), None, dest.clone(), cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(
                model
                    .status()
                    .as_str()
                    .starts_with("Exported 3 line(s) of “EN” to "),
                "legacy success status: {}",
                model.status()
            );
            assert!(!model.is_dirty(), "export never dirties the model");
        });
        let (profile, lines) = read_import_from_disk(&dest).expect("exported file parses");
        assert_eq!(profile, "EN");
        assert_eq!(lines.len(), 3);

        let bad = dir.join("missing").join("out.xml");
        cx.update(|cx| export_translation_to(model.clone(), None, bad, cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(
                model.status().as_str().starts_with("Export failed:"),
                "failure reported in status: {}",
                model.status()
            );
            assert!(!model.is_dirty());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: export -> import -> `.mmtl` save ->
    /// reopen preserves the translated text (both
    /// round-trips in one flow).
    #[gpui_kit::test]
    fn import_then_mmtl_save_reopens_translations(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("fullroundtrip");
        let png = dir.join("page.png");
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        image::DynamicImage::ImageRgba8(img)
            .save(&png)
            .expect("write tiny png");

        // Source model exports its EN profile.
        let (source, ids, _en, _original) = model_with_sample(cx);
        let xml_path = dir.join("exchange.xml");
        cx.update(|cx| export_translation_to(source.clone(), None, xml_path.clone(), cx));
        cx.run_until_parked();

        // Fresh model imports into a new profile name,
        // then saves to .mmtl through the io seam. The
        // bare project replays the same construction
        // (one real page image, three OCR entries), so
        // entry ids line up with the source model's.
        let mut bare = Project::new();
        let image_id = bare.add_image(png.to_string_lossy().into_owned(), 2.0, 2.0);
        let quad = Quad {
            points: [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
        };
        for text in ["first ocr", "second ocr", "third ocr"] {
            let _ = bare.append_ocr_for_image_with_event(
                image_id,
                vec![NewEntry {
                    source: EntrySource::AutoOcr,
                    text: text.to_string(),
                    score: 0.9,
                    quad,
                }],
            );
        }
        let target_model = cx.new(|_| ProjectModel::new(bare));
        // The imported ids must match the fresh model's
        // entry ids (same construction order on both).
        let target_ids: Vec<EntryId> = target_model.update(cx, |model, _cx| {
            model.project().all_entries().iter().map(|e| e.id).collect()
        });
        assert_eq!(target_ids, ids, "fixture ids align across models");

        cx.update(|cx| {
            import_translation_from(
                target_model.clone(),
                None,
                "Imported EN".to_string(),
                xml_path,
                cx,
            )
        });
        cx.run_until_parked();
        target_model.update(cx, |model, _cx| {
            assert_eq!(
                model.status().as_str(),
                "Imported 3 line(s) into “Imported EN” (0 cleared, 0 unknown skipped). Save to persist.",
                "legacy import status"
            );
            assert!(model.is_dirty(), "import marks the model dirty");
            assert_eq!(
                model.project().display_text_for(target_ids[0]),
                Some("first translated")
            );
        });

        let mmtl_dest = dir.join("saved.mmtl");
        cx.update(|cx| {
            super::super::save_as_to(target_model.clone(), mmtl_dest.clone(), Vec::new(), cx)
        });
        cx.run_until_parked();
        let loaded =
            super::super::mmtl::load_project_from_disk(&mmtl_dest).expect("reopen saved .mmtl");
        let reopened_ids: Vec<EntryId> =
            loaded.project.all_entries().iter().map(|e| e.id).collect();
        assert_eq!(reopened_ids, target_ids);
        assert_eq!(
            loaded.project.display_text_for(target_ids[0]),
            Some("first translated"),
            "imported translation survives .mmtl save + reopen"
        );
        assert_eq!(
            loaded.project.display_text_for(target_ids[1]),
            Some("second ocr"),
            "untranslated entries keep their OCR text"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: importing into the original profile
    /// forks (legacy parity) - the original holds no
    /// deltas, the fork is selected and holds the texts,
    /// and the fork note lands in the status.
    #[gpui_kit::test]
    fn import_into_original_profile_forks(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("forkimport");
        let (project, ids, _en, original_id) = sample_project();
        let lines: Vec<easyscanlate_mmtl::translation::TranslationLine> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| easyscanlate_mmtl::translation::TranslationLine {
                id: id.0,
                file: "page-1.png".to_string(),
                source: String::new(),
                text: format!("forked text {i}"),
            })
            .collect();
        let profile_name = "Default";
        let xml_path = dir.join("default.xml");
        write_export_to_disk(&xml_path, &profile_name, &lines).expect("write fixture");

        // Fresh entity over the same pure project shape,
        // original profile selected.
        let model = cx.new(|_| ProjectModel::new(project));
        cx.update(|cx| import_translation_from(model.clone(), None, String::new(), xml_path, cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            let project = model.project();
            let original = project
                .profiles
                .iter()
                .find(|p| p.id == original_id)
                .expect("original exists");
            for id in &ids {
                assert_eq!(
                    original.translation_of(*id),
                    None,
                    "original never holds deltas"
                );
            }
            let selected = project.profiles.selected();
            assert_ne!(selected.id, original_id, "fork is selected");
            assert_eq!(selected.translation_of(ids[0]), Some("forked text 0"));
            assert!(
                model
                    .status()
                    .as_str()
                    .contains("forked from “Default” into"),
                "fork note in status: {}",
                model.status()
            );
            assert!(model.is_dirty());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance: import failures (missing file,
    /// malformed XML) report in the status and leave the
    /// model untouched - not dirty, no text changes.
    #[gpui_kit::test]
    fn import_failures_leave_model_untouched(cx: &mut TestAppContext) {
        cx.update(init_app);
        let dir = temp_dir("importfail");
        let (model, ids, _en, _original) = model_with_sample(cx);

        cx.update(|cx| {
            import_translation_from(model.clone(), None, String::new(), dir.join("gone.xml"), cx)
        });
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(
                model.status().as_str().starts_with("Import failed:"),
                "missing file reported: {}",
                model.status()
            );
            assert!(!model.is_dirty());
            assert_eq!(
                model.project().display_text_for(ids[0]),
                Some("first translated")
            );
        });

        let bad = dir.join("bad.xml");
        std::fs::write(&bad, "not xml at all").expect("write malformed fixture");
        cx.update(|cx| import_translation_from(model.clone(), None, String::new(), bad, cx));
        cx.run_until_parked();
        model.update(cx, |model, _cx| {
            assert!(
                model.status().as_str().starts_with("Import failed:"),
                "malformed file reported: {}",
                model.status()
            );
            assert!(!model.is_dirty());
            assert_eq!(
                model.project().display_text_for(ids[0]),
                Some("first translated")
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Acceptance (apply layer): unlisted entries are
    /// cleared in the target profile and the counts land
    /// in the status (legacy overwrite semantics).
    #[gpui_kit::test]
    fn import_clears_unlisted_entries(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (model, ids, en_id, _original) = model_with_sample(cx);
        model.update(cx, |model, cx| {
            let plan = plan_import(
                model.project(),
                "EN",
                &[easyscanlate_mmtl::translation::TranslationLine {
                    id: ids[0].0,
                    file: "page-1.png".to_string(),
                    source: "first ocr".to_string(),
                    text: "only first".to_string(),
                }],
                None,
                "",
            )
            .expect("plan");
            let _ = apply_import(model, &plan, cx);
        });
        model.update(cx, |model, cx| {
            let en = model
                .project()
                .profiles
                .iter()
                .find(|p| p.id == en_id)
                .expect("EN exists");
            assert_eq!(en.translation_of(ids[0]), Some("only first"));
            assert_eq!(en.translation_of(ids[1]), None);
            assert_eq!(en.translation_of(ids[2]), None);
            let status = import_status(
                &plan_import(model.project(), "EN", &[], None, "").expect("plan"),
                &super::ImportOutcome {
                    profile_id: en_id,
                    target_name: "EN".to_string(),
                    fork_note: String::new(),
                },
            );
            let _ = cx;
            assert!(status.contains("(3 cleared, 0 unknown skipped)"));
        });
    }

    /// Pure snapshot refusals carry the legacy status
    /// texts (empty project export).
    #[test]
    fn export_snapshot_refuses_empty_project() {
        let model_project = Project::new();
        let model = ProjectModel::new(model_project);
        let err = match export_snapshot(&model, None) {
            Ok(ExportSnapshot { .. }) => panic!("empty project must refuse"),
            Err(status) => status,
        };
        assert_eq!(err, "Run OCR first.");
    }

    /// Acceptance (#260): a failed export write opens the
    /// in-window error dialog while the status keeps the legacy
    /// "Export failed:" record; OK dismisses it.
    #[gpui_kit::test]
    fn failing_export_opens_dialog_and_ok_dismisses(cx: &mut TestAppContext) {
        let dir = temp_dir("exportdialog");
        let bad = dir.join("missing").join("out.xml");
        let mut vcx = open_host(cx);
        let (model, _ids, _en, _original) = model_with_sample(&mut vcx);

        vcx.update(|_, cx| export_translation_to(model.clone(), None, bad.clone(), cx));
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "export failure draws the dialog body"
        );
        assert!(
            vcx.update(|_, cx| model.read(cx).status().starts_with("Export failed:")),
            "status keeps the persistent export record"
        );

        click(&mut vcx, ERROR_OK_SELECTOR);
        render_dialog(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the export dialog"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
