//! Project translation glue (issue #133): planning batch
//! and single-entry retranslate dispatches from the pure
//! project plus the results-panel payload snapshot,
//! resolving the provider snapshot from the shared
//! translation session, applying completions back through
//! the ProjectModel entity, and the offline provider-listing
//! cache (load at editor boot, save on refresh).
//!
//! Dispatch flow: the results panel emits its payload
//! events (#126) and the editor's Translate /
//! RetranslateEntry actions (#124) converge here. Both
//! build one owned plan (target snapshot, entry jobs with
//! base-profile source text, provider snapshot) and hand
//! it to the editor-owned TranslateRun entity, which owns
//! the task and the run id. Nothing here reads a live
//! settings entity inside background work (ADR-0001 D7):
//! the session is read synchronously at dispatch on the
//! foreground thread, and only owned snapshots cross into
//! the run's async work.
//!
//! Offline boot: provider model listings are cached on
//! disk per cloud provider by the pure translation
//! service. The editor spawns a load task at build time
//! (disk reads on the background executor, no network)
//! and merges a still-current result into the shared
//! session, so the model picker paints from cache while
//! offline; a later refresh completion persists the
//! selected provider's fresh listing back through the
//! same cache. The session entity does not expose its
//! full fetched-listing map, so the save seam persists
//! the selected provider (the listing translation runs
//! actually use); other providers' files refresh when
//! they are selected and a refresh completes.

use std::collections::HashMap;

use easyscanlate_model::{EntryId, ImageId, OcrEntry, ProfileId, Project};
use easyscanlate_translation::{Provider, TranslateItem};
use easyscanlate_translation_session::TranslationSession;
use gpui_kit::{App, AppContext as _, Context, Entity, Task};

use super::model::ProjectModel;
use super::panels::results::{TargetProfileSelection, TranslatePayload};
use super::runs::translate::{
    BatchPlan, EntryFailure, ProviderSnapshot, RetranslatePlan, TranslateJob, TranslateRun,
    TranslateTargetSnapshot,
};

/// Outcome of applying one batch completion to the model:
/// how many entries were stored, and the per-entry failures
/// (empty/missing translations and stale jobs) retained for
/// display and retry. Successful entries stay stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchOutcome {
    pub(crate) saved: usize,
    pub(crate) failures: Vec<EntryFailure>,
}

/// Outcome of applying one retranslate completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetranslateOutcome {
    pub(crate) saved: bool,
    pub(crate) failure: Option<EntryFailure>,
}

/// Source text for one entry under an optional base
/// profile: the base profile's translation when set, else
/// the OCR text (legacy translate/retranslate parity).
fn source_text(project: &Project, base: Option<ProfileId>, entry: &OcrEntry) -> String {
    base.and_then(|profile_id| project.resolved_text_for(profile_id, entry.id))
        .map(str::to_string)
        .unwrap_or_else(|| entry.text.clone())
}

/// Resolve the profile name results land in from the
/// payload selection. An existing selection that is the
/// base profile falls back to the language placeholder, and
/// a placeholder naming the base profile is refused: writing
/// translations into the base profile would overwrite the
/// source text they were translated from.
fn target_profile_name(
    project: &Project,
    payload: &TranslatePayload,
) -> Result<String, String> {
    let placeholder = format!("{}(auto)", payload.lang.as_str());
    let name = match &payload.target {
        TargetProfileSelection::Existing(id) => {
            if Some(*id) == payload.base {
                placeholder
            } else {
                project
                    .profiles
                    .iter()
                    .find(|profile| profile.id == *id)
                    .map(|profile| profile.name.clone())
                    .unwrap_or(placeholder)
            }
        }
        TargetProfileSelection::AutoPlaceholder(name) => name.clone(),
    };
    if let Some(base_id) = payload.base
        && project.profiles.find_by_name(&name) == Some(base_id)
    {
        return Err("Target profile is the base profile.".to_string());
    }
    Ok(name)
}

fn target_snapshot(
    project: &Project,
    payload: &TranslatePayload,
) -> Result<TranslateTargetSnapshot, String> {
    Ok(TranslateTargetSnapshot {
        provider_id: payload.provider_id.clone(),
        model_id: payload.model_id.clone(),
        lang: payload.lang.clone(),
        target_profile_name: target_profile_name(project, payload)?,
        base: payload.base,
    })
}

fn job_for(
    project: &Project,
    base: Option<ProfileId>,
    image_id: ImageId,
    entry: &OcrEntry,
) -> TranslateJob {
    let filename = project
        .image(image_id)
        .map(|image| easyscanlate_translation::file_tag(&image.path))
        .unwrap_or_default();
    TranslateJob {
        image_id,
        entry_id: entry.id,
        filename,
        source_text: source_text(project, base, entry),
    }
}

/// Plan a batch dispatch: every visible entry of every
/// image, in model order, with source text resolved
/// through the payload's base profile. An empty project
/// is the legacy "Run OCR first." refusal.
pub(crate) fn plan_batch(
    project: &Project,
    payload: &TranslatePayload,
) -> Result<BatchPlan, String> {
    let target = target_snapshot(project, payload)?;
    let mut jobs = Vec::new();
    for image in project.images() {
        for entry in project.visible_for(image.id) {
            jobs.push(job_for(project, payload.base, image.id, entry));
        }
    }
    if jobs.is_empty() {
        return Err("Run OCR first.".to_string());
    }
    Ok(BatchPlan { target, jobs })
}

/// Plan a single-entry retranslate for (ImageId, EntryId):
/// the entry must still be visible under that image, and
/// the same-image visible window (base-resolved) travels
/// as prompt context. The job's ImageId is part of the
/// plan so completion can re-check the pair.
pub(crate) fn plan_retranslate(
    project: &Project,
    payload: &TranslatePayload,
    image_id: ImageId,
    entry_id: EntryId,
) -> Result<RetranslatePlan, String> {
    let target = target_snapshot(project, payload)?;
    let Some(entry) = project.entry(entry_id) else {
        return Err("That result no longer exists.".to_string());
    };
    if entry.image_id != image_id {
        return Err("That result no longer exists.".to_string());
    }
    let job = job_for(project, payload.base, image_id, entry);
    let context: Vec<TranslateItem> = project
        .visible_for(image_id)
        .map(|neighbor| TranslateItem {
            filename: job.filename.clone(),
            id: neighbor.id.0,
            text: source_text(project, payload.base, neighbor),
        })
        .collect();
    Ok(RetranslatePlan {
        target,
        job,
        context,
    })
}

/// Plan a retry dispatch over exactly the retained
/// failures, under the failed run's target snapshot.
/// Entries that no longer exist (or moved images) drop
/// out; successful siblings are never re-translated, so
/// their stored results stay untouched.
pub(crate) fn plan_retry(
    project: &Project,
    target: &TranslateTargetSnapshot,
    failures: &[EntryFailure],
) -> Result<BatchPlan, String> {
    let jobs: Vec<TranslateJob> = failures
        .iter()
        .filter_map(|failure| {
            let entry = project.entry(failure.entry_id)?;
            if entry.image_id != failure.image_id {
                return None;
            }
            Some(job_for(project, target.base, failure.image_id, entry))
        })
        .collect();
    if jobs.is_empty() {
        return Err("That result no longer exists.".to_string());
    }
    Ok(BatchPlan {
        target: target.clone(),
        jobs,
    })
}

/// Resolve the (ImageId, EntryId) pair for a visible entry
/// (the results panel reports the EntryId alone).
pub(crate) fn resolve_entry_image(project: &Project, entry_id: EntryId) -> Option<(ImageId, EntryId)> {
    project.entry(entry_id).map(|entry| (entry.image_id, entry_id))
}

/// Provider snapshot for a payload dispatch. The payload
/// was built from the session selection at click time; if
/// the selection has since moved, the dispatch is stale
/// and refused instead of silently translating through a
/// different provider/model than the user picked.
pub(crate) fn provider_snapshot_for_payload(
    session: &TranslationSession,
    payload: &TranslatePayload,
) -> Result<ProviderSnapshot, String> {
    if payload.provider_id.is_empty() || payload.model_id.is_empty() {
        return Err("Translation service is not connected.".to_string());
    }
    if session.selected_id() != payload.provider_id
        || session.selected_model() != payload.model_id
    {
        return Err("Translation selection changed; try again.".to_string());
    }
    let provider = session
        .selected_provider()
        .ok_or_else(|| "Translation service is not connected.".to_string())?;
    Ok(ProviderSnapshot {
        provider,
        model_id: payload.model_id.clone(),
        api_key: session.selected_api_key(),
    })
}

/// Provider snapshot for a retry under a retained target.
fn provider_snapshot_for_target(
    session: &TranslationSession,
    target: &TranslateTargetSnapshot,
) -> Result<ProviderSnapshot, String> {
    let payload = TranslatePayload {
        provider_id: target.provider_id.clone(),
        model_id: target.model_id.clone(),
        lang: target.lang.clone(),
        base: target.base,
        target: TargetProfileSelection::AutoPlaceholder(target.target_profile_name.clone()),
    };
    provider_snapshot_for_payload(session, &payload)
}

/// Legacy retranslate cleanup: one layer of matching
/// surrounding quotes is stripped from a single-line
/// result.
pub(crate) fn strip_surrounding_quotes(mut text: String) -> String {
    if text.len() >= 2 {
        let quoted = (text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\''));
        if quoted {
            text = text[1..text.len() - 1].to_string();
        }
    }
    text
}

/// Why one snapshotted job can no longer be written, if it
/// is stale against the current project: the entry is gone
/// (or soft-deleted), it moved to another image, or its
/// base-resolved source text changed since dispatch.
fn stale_or_missing_reason(
    project: &Project,
    base: Option<ProfileId>,
    job: &TranslateJob,
) -> Option<String> {
    let entry = project.entry(job.entry_id)?;
    if entry.image_id != job.image_id {
        return Some("stale: entry is under a different image".to_string());
    }
    if source_text(project, base, entry) != job.source_text {
        return Some("stale: source text changed".to_string());
    }
    None
}

/// Apply a batch completion to the model in one coherent
/// update: every still-current, non-empty result is stored
/// through the single multi-entry store (one observer
/// notification for the whole batch); empty, missing-count,
/// and stale jobs become retained per-entry failures.
pub(crate) fn apply_batch_results(
    model: &mut ProjectModel,
    plan: &BatchPlan,
    translations: &[String],
    cx: &mut Context<ProjectModel>,
) -> BatchOutcome {
    let mut successes: Vec<(EntryId, Option<String>)> = Vec::new();
    let mut failures: Vec<EntryFailure> = Vec::new();
    {
        let project = model.project();
        for (index, job) in plan.jobs.iter().enumerate() {
            if let Some(reason) = stale_or_missing_reason(project, plan.target.base, job) {
                failures.push(EntryFailure {
                    image_id: job.image_id,
                    entry_id: job.entry_id,
                    reason,
                });
                continue;
            }
            match translations.get(index) {
                Some(translation) if !translation.trim().is_empty() => {
                    successes.push((job.entry_id, Some(translation.clone())));
                }
                Some(_) => failures.push(EntryFailure {
                    image_id: job.image_id,
                    entry_id: job.entry_id,
                    reason: "empty translation".to_string(),
                }),
                None => failures.push(EntryFailure {
                    image_id: job.image_id,
                    entry_id: job.entry_id,
                    reason: "missing translation (count mismatch)".to_string(),
                }),
            }
        }
    }
    let saved = successes.len();
    if !successes.is_empty() {
        model.store_translations(&plan.target.target_profile_name, &successes, cx);
    }
    BatchOutcome { saved, failures }
}

/// Status line for a batch outcome (legacy wording, plus
/// the retry hint while failures are retained).
pub(crate) fn batch_status(plan: &BatchPlan, outcome: &BatchOutcome) -> String {
    if outcome.failures.is_empty() {
        format!(
            "Translated {} line(s) into '{}'.",
            outcome.saved, plan.target.target_profile_name
        )
    } else {
        format!(
            "Translated {} of {} line(s) into '{}' ({} failed; retry to try again).",
            outcome.saved,
            plan.jobs.len(),
            plan.target.target_profile_name,
            outcome.failures.len()
        )
    }
}

/// Apply a retranslate completion. The text arrives with
/// surrounding quotes already stripped by the run. A
/// result equal to the OCR text stores None (the target
/// profile falls back to OCR, legacy parity); anything
/// else stores the text in the target profile.
pub(crate) fn apply_retranslate_result(
    model: &mut ProjectModel,
    plan: &RetranslatePlan,
    text: String,
    cx: &mut Context<ProjectModel>,
) -> RetranslateOutcome {
    let failure = |reason: String| RetranslateOutcome {
        saved: false,
        failure: Some(EntryFailure {
            image_id: plan.job.image_id,
            entry_id: plan.job.entry_id,
            reason,
        }),
    };
    let ocr_text = {
        let project = model.project();
        match project.entry(plan.job.entry_id) {
            None => return failure("stale: entry no longer exists".to_string()),
            Some(entry) => {
                if let Some(reason) = stale_or_missing_reason(project, plan.target.base, &plan.job) {
                    return failure(reason);
                }
                entry.text.clone()
            }
        }
    };
    if text.trim().is_empty() {
        return failure("empty translation".to_string());
    }
    let stored = if text == ocr_text { None } else { Some(text) };
    model.store_translation(
        &plan.target.target_profile_name,
        plan.job.entry_id,
        stored,
        cx,
    );
    RetranslateOutcome {
        saved: true,
        failure: None,
    }
}

/// Status line for a retranslate outcome.
pub(crate) fn retranslate_status(plan: &RetranslatePlan, outcome: &RetranslateOutcome) -> String {
    match &outcome.failure {
        None => format!(
            "Retranslated 1 line into '{}'.",
            plan.target.target_profile_name
        ),
        Some(failure) => format!(
            "Retranslate failed ({}); retry to try again.",
            failure.reason
        ),
    }
}

/// Report a dispatch refusal with an explicit message:
/// visible in the model status line and recorded on the
/// run. Used by editor wiring for refusals decided before
/// a payload exists (no selection possible, stale entry).
pub(crate) fn fail_dispatch(
    model: &Entity<ProjectModel>,
    run: &Entity<TranslateRun>,
    message: String,
    cx: &mut App,
) {
    fail_start(model, run, message, cx);
}

/// Set the model status line only (separate from recording
/// a run failure, for notices that must not overwrite the
/// last run's outcome).
fn set_model_status(model: &Entity<ProjectModel>, message: &str, cx: &mut App) {
    model.update(cx, |model, cx| model.set_status(message.to_string(), cx));
}

/// Report a dispatch refusal: visible in the model status
/// line, and recorded on the run as its failed state.
fn fail_start(
    model: &Entity<ProjectModel>,
    run: &Entity<TranslateRun>,
    message: String,
    cx: &mut App,
) {
    set_model_status(model, &message, cx);
    run.update(cx, |run, cx| run.record_start_failure(message, cx));
}

const BUSY_MESSAGE: &str = "Wait for current task to finish.";

/// Start a batch run from a results-panel payload. Every
/// refusal (busy, not connected, selection moved, nothing
/// to translate) is surfaced on the model status line and
/// recorded on the run; no task is spawned for a refusal.
pub(crate) fn start_batch_from_payload(
    model: &Entity<ProjectModel>,
    session: &Option<Entity<TranslationSession>>,
    run: &Entity<TranslateRun>,
    payload: &TranslatePayload,
    cx: &mut App,
) {
    if run.read(cx).is_running() {
        set_model_status(model, BUSY_MESSAGE, cx);
        return;
    }
    let Some(session) = session else {
        fail_start(
            model,
            run,
            "Translation service is not connected.".to_string(),
            cx,
        );
        return;
    };
    let provider = match provider_snapshot_for_payload(session.read(cx), payload) {
        Ok(provider) => provider,
        Err(message) => {
            fail_start(model, run, message, cx);
            return;
        }
    };
    let plan = {
        let model_state = model.read(cx);
        plan_batch(model_state.project(), payload)
    };
    match plan {
        Ok(plan) => {
            let model = model.clone();
            run.update(cx, |run, cx| {
                run.start_batch(plan, provider, model, cx);
            });
        }
        Err(message) => fail_start(model, run, message, cx),
    }
}

/// Start a single-entry retranslate run from a results
/// panel payload for the resolved (ImageId, EntryId).
pub(crate) fn start_retranslate_from_payload(
    model: &Entity<ProjectModel>,
    session: &Option<Entity<TranslationSession>>,
    run: &Entity<TranslateRun>,
    image_id: ImageId,
    entry_id: EntryId,
    payload: &TranslatePayload,
    cx: &mut App,
) {
    if run.read(cx).is_running() {
        set_model_status(model, BUSY_MESSAGE, cx);
        return;
    }
    let Some(session) = session else {
        fail_start(
            model,
            run,
            "Translation service is not connected.".to_string(),
            cx,
        );
        return;
    };
    let provider = match provider_snapshot_for_payload(session.read(cx), payload) {
        Ok(provider) => provider,
        Err(message) => {
            fail_start(model, run, message, cx);
            return;
        }
    };
    let plan = {
        let model_state = model.read(cx);
        plan_retranslate(model_state.project(), payload, image_id, entry_id)
    };
    match plan {
        Ok(plan) => {
            let model = model.clone();
            run.update(cx, |run, cx| {
                run.start_retranslate(plan, provider, model, cx);
            });
        }
        Err(message) => fail_start(model, run, message, cx),
    }
}

/// Retry exactly the retained per-entry failures under the
/// failed run's target snapshot. Successful entries are not
/// part of the new plan and keep their stored results.
pub(crate) fn retry_failed_from_run(
    model: &Entity<ProjectModel>,
    session: &Option<Entity<TranslationSession>>,
    run: &Entity<TranslateRun>,
    cx: &mut App,
) {
    let (failures, target) = {
        let run_state = run.read(cx);
        (run_state.failures().to_vec(), run_state.target().cloned())
    };
    if failures.is_empty() || target.is_none() {
        set_model_status(model, "Nothing to retry.", cx);
        return;
    }
    if run.read(cx).is_running() {
        set_model_status(model, BUSY_MESSAGE, cx);
        return;
    }
    let Some(session) = session else {
        fail_start(
            model,
            run,
            "Translation service is not connected.".to_string(),
            cx,
        );
        return;
    };
    let target = target.expect("checked above");
    let provider = match provider_snapshot_for_target(session.read(cx), &target) {
        Ok(provider) => provider,
        Err(message) => {
            fail_start(model, run, message, cx);
            return;
        }
    };
    let plan = {
        let model_state = model.read(cx);
        plan_retry(model_state.project(), &target, &failures)
    };
    match plan {
        Ok(plan) => {
            let model = model.clone();
            run.update(cx, |run, cx| {
                run.start_batch(plan, provider, model, cx);
            });
        }
        Err(message) => fail_start(model, run, message, cx),
    }
}

/// Connected ids that have an on-disk listing cache (cloud
/// gateways only; custom slots and locals are
/// endpoint-dependent and never cached).
pub(crate) fn cacheable_ids(connected_ids: &[String]) -> Vec<String> {
    connected_ids
        .iter()
        .filter(|id| {
            !easyscanlate_translation_session::is_custom(id)
                && !easyscanlate_translation_session::is_local(id)
        })
        .cloned()
        .collect()
}

/// Load cached provider listings for ids from disk.
/// Blocking disk reads only; callers run it on the
/// background executor.
pub(crate) fn load_cached_providers(ids: &[String]) -> HashMap<String, Provider> {
    easyscanlate_translation::cache::load_cached_providers(ids)
}

/// Persist provider listings through the pure cache
/// (per-provider delta writes). Blocking disk writes;
/// callers run it on the background executor.
pub(crate) fn save_provider_listings(providers: &HashMap<String, Provider>) {
    easyscanlate_translation::cache::save_providers(providers);
}

/// Merge offline-cached listings into the session iff the
/// session generation is still the one captured when the
/// load started. A changed generation (a refresh began, or
/// a connect/disconnect landed) means fresher state owns
/// the catalog and the cached listings are dropped.
pub(crate) fn apply_offline_cache<C: gpui_kit::AppContext>(
    session: &Entity<TranslationSession>,
    providers: HashMap<String, Provider>,
    generation: u64,
    cx: &mut C,
) -> bool {
    if providers.is_empty() {
        return false;
    }
    let current = session.update(cx, |session, _cx| session.refresh_generation());
    if current != generation {
        return false;
    }
    session.update(cx, |session, cx| {
        session.apply_fetched_providers(providers, cx);
    });
    true
}

/// Spawn the offline-boot cache load for session: read
/// the connected cloud listings from disk off-thread (no
/// network), then merge them generation-guarded. The
/// returned task handle is the load's lifetime; the editor
/// retains it.
pub(crate) fn spawn_offline_cache_load(
    session: Entity<TranslationSession>,
    cx: &mut App,
) -> Task<()> {
    let ids = cacheable_ids(session.read(cx).connected_ids());
    let generation = session.read(cx).refresh_generation();
    cx.spawn(async move |cx| {
        if ids.is_empty() {
            return;
        }
        let providers = cx
            .background_spawn(async move { load_cached_providers(&ids) })
            .await;
        apply_offline_cache(&session, providers, generation, cx);
    })
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntrySource, NewEntry, ProfileId, Quad};
    use easyscanlate_translation::{CompatKind, Model, ModelWire};
    use easyscanlate_translation_session::TranslationSession as SessionEntity;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::super::editor_view::ProjectEditor;
    use super::super::runs::translate::TranslateRunStatus;
    use super::*;

    fn quad() -> Quad {
        Quad {
            points: [[0.0, 0.0], [10.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
        }
    }

    fn new_entry(text: &str) -> NewEntry {
        NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: quad(),
        }
    }

    /// A project with two images (one entry, then two) so
    /// planning order across images is observable. Entry
    /// ids are read back from the visible entries because
    /// the pure append returns only a count.
    fn project() -> (Project, ImageId, ImageId, Vec<EntryId>) {
        let mut project = Project::new();
        let first = project.add_image("pages/p1.png", 100.0, 200.0);
        let second = project.add_image("p2.png", 100.0, 200.0);
        project.append_ocr_for_image(first, vec![new_entry("one")]);
        project.append_ocr_for_image(second, vec![new_entry("two"), new_entry("three")]);
        let ids: Vec<EntryId> = project.visible_entries().map(|entry| entry.id).collect();
        (project, first, second, ids)
    }

    fn payload(base: Option<ProfileId>) -> TranslatePayload {
        TranslatePayload {
            provider_id: "deepseek".to_string(),
            model_id: "deepseek-chat".to_string(),
            lang: "Korean".into(),
            base,
            target: TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string()),
        }
    }

    #[test]
    fn batch_plan_resolves_base_text_and_model_order() {
        let (mut project, first, second, ids) = project();
        let base = project.profiles.selected_id();
        project.store_translation("Default", ids[0], Some("uno-base".to_string()));

        let plan = plan_batch(&project, &payload(Some(base))).expect("batch plan");
        assert_eq!(plan.target.target_profile_name, "Korean(auto)");
        assert_eq!(plan.jobs.len(), 3);
        assert_eq!(plan.jobs[0].image_id, first);
        assert_eq!(plan.jobs[0].source_text, "uno-base");
        assert_eq!(plan.jobs[0].filename, "p1.png");
        assert_eq!(plan.jobs[1].image_id, second);
        assert_eq!(plan.jobs[1].source_text, "two");
        assert_eq!(plan.jobs[2].entry_id, ids[2]);
    }

    #[test]
    fn batch_plan_refuses_an_empty_project() {
        let empty = Project::new();
        assert_eq!(
            plan_batch(&empty, &payload(None)),
            Err("Run OCR first.".to_string())
        );
    }

    #[test]
    fn target_name_falls_back_when_existing_selection_is_the_base() {
        let (mut project, _first, _second, _ids) = project();
        let base = project.profiles.selected_id();
        let mut dispatch = payload(Some(base));
        dispatch.target = TargetProfileSelection::Existing(base);
        let plan = plan_batch(&project, &dispatch).expect("plan");
        assert_eq!(plan.target.target_profile_name, "Korean(auto)");

        let existing = project.profiles.add("Korean(custom)");
        dispatch.target = TargetProfileSelection::Existing(existing);
        let plan = plan_batch(&project, &dispatch).expect("plan");
        assert_eq!(plan.target.target_profile_name, "Korean(custom)");
    }

    #[test]
    fn retranslate_plan_carries_context_and_rejects_wrong_image() {
        let (project, first, second, ids) = project();
        let plan =
            plan_retranslate(&project, &payload(None), second, ids[1]).expect("retranslate plan");
        assert_eq!(plan.job.image_id, second);
        assert_eq!(plan.job.source_text, "two");
        assert_eq!(plan.context.len(), 2);
        assert_eq!(plan.context[0].text, "two");
        assert_eq!(plan.context[1].text, "three");

        assert_eq!(
            plan_retranslate(&project, &payload(None), first, ids[1]).unwrap_err(),
            "That result no longer exists."
        );
        assert_eq!(
            plan_retranslate(&project, &payload(None), first, EntryId(999)).unwrap_err(),
            "That result no longer exists."
        );
    }

    #[test]
    fn retry_plan_covers_only_failed_entries() {
        let (project, first, _second, ids) = project();
        let batch = plan_batch(&project, &payload(None)).expect("batch");
        let failures = vec![EntryFailure {
            image_id: first,
            entry_id: ids[0],
            reason: "empty translation".to_string(),
        }];
        let retry = plan_retry(&project, &batch.target, &failures).expect("retry plan");
        assert_eq!(retry.jobs.len(), 1);
        assert_eq!(retry.jobs[0].entry_id, ids[0]);
        assert_eq!(retry.target, batch.target);
    }

    #[test]
    fn quote_stripping_matches_the_legacy_single_line_rule() {
        assert_eq!(strip_surrounding_quotes("\"abc\"".to_string()), "abc");
        assert_eq!(strip_surrounding_quotes("'abc'".to_string()), "abc");
        assert_eq!(strip_surrounding_quotes("abc".to_string()), "abc");
        assert_eq!(strip_surrounding_quotes("\"abc".to_string()), "\"abc");
    }

    #[test]
    fn cacheable_ids_keep_only_cloud_gateways() {
        let ids = vec![
            "deepseek".to_string(),
            "custom-openai".to_string(),
            "ollama".to_string(),
            "openai".to_string(),
        ];
        assert_eq!(
            cacheable_ids(&ids),
            vec!["deepseek".to_string(), "openai".to_string()]
        );
    }

    /// A session whose selected provider has no base URL
    /// (custom slot without one), so a parked run fails
    /// fast locally with no network.
    fn custom_session(cx: &mut TestAppContext) -> Entity<SessionEntity> {
        cx.update(|cx| {
            let mut settings = easyscanlate_settings::Settings::default();
            let mut connection = easyscanlate_settings::Connection::default();
            connection.api_key = "test-key".to_string();
            settings
                .connections
                .insert("custom-openai".to_string(), connection);
            cx.new(|_| SessionEntity::from_settings(&settings))
        })
    }

    fn model_with_entries(cx: &mut TestAppContext) -> (Entity<ProjectModel>, ImageId, EntryId) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let entry_id = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![new_entry("one")], cx)
            })
            .expect("one entry")[0];
        (model, image_id, entry_id)
    }

    /// Two entries on one image, so a partial batch failure can
    /// retain exactly one failure and leave one success.
    fn model_with_two_entries(
        cx: &mut TestAppContext,
    ) -> (Entity<ProjectModel>, ImageId, Vec<EntryId>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page1.png", 100.0, 200.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(image_id, vec![new_entry("one"), new_entry("two")], cx)
            })
            .expect("two entries");
        (model, image_id, ids)
    }

    fn custom_payload(session: &Entity<SessionEntity>, cx: &mut TestAppContext) -> TranslatePayload {
        let (provider_id, model_id) = cx.update(|cx| {
            let session = session.read(cx);
            (
                session.selected_id().to_string(),
                session.selected_model().to_string(),
            )
        });
        TranslatePayload {
            provider_id,
            model_id,
            lang: "Korean".into(),
            base: None,
            target: TargetProfileSelection::AutoPlaceholder("Korean(auto)".to_string()),
        }
    }

    #[gpui_kit::test]
    fn provider_snapshot_rejects_a_moved_selection(cx: &mut TestAppContext) {
        let session = custom_session(cx);
        let mut dispatch = custom_payload(&session, cx);
        dispatch.model_id = "some-other-model".to_string();
        let result = cx.update(|cx| provider_snapshot_for_payload(session.read(cx), &dispatch));
        assert_eq!(
            result.unwrap_err(),
            "Translation selection changed; try again."
        );
    }

    fn cached_provider(id: &str, model_id: &str) -> Provider {
        Provider {
            id: id.to_string(),
            name: id.to_string(),
            api: "https://example.test/v1".to_string(),
            kind: CompatKind::OpenAI,
            api_key_env: "TEST_API_KEY".to_string(),
            models: vec![Model {
                id: model_id.to_string(),
                name: model_id.to_string(),
                free: false,
                family: None,
                release_date: None,
                last_updated: None,
                wire: ModelWire::Chat,
            }],
        }
    }

    #[gpui_kit::test]
    fn offline_cache_applies_only_for_the_current_generation(cx: &mut TestAppContext) {
        let session = {
            let mut settings = easyscanlate_settings::Settings::default();
            settings.connections.insert(
                "deepseek".to_string(),
                easyscanlate_settings::Connection {
                    api_key: "test-key".to_string(),
                    base_url: None,
                    model: None,
                },
            );
            cx.update(|cx| cx.new(|_| SessionEntity::from_settings(&settings)))
        };
        let generation = cx.update(|cx| session.read(cx).refresh_generation());
        let cached = || {
            HashMap::from([(
                "deepseek".to_string(),
                cached_provider("deepseek", "cached-model"),
            )])
        };

        let stale = cx.update(|cx| apply_offline_cache(&session, cached(), generation + 1, cx));
        assert!(!stale, "a stale generation is dropped");
        let models_before = cx.update(|cx| session.read(cx).models().to_vec());
        assert!(
            !models_before.iter().any(|model| model == "cached-model"),
            "stale cache did not leak into the picker"
        );

        let applied = cx.update(|cx| apply_offline_cache(&session, cached(), generation, cx));
        assert!(applied, "the current generation applies offline");
        let models = cx.update(|cx| session.read(cx).models().to_vec());
        assert!(
            models.iter().any(|model| model == "cached-model"),
            "cached listing paints the picker without network"
        );
    }

    #[gpui_kit::test]
    fn dispatch_without_a_session_reports_not_connected(cx: &mut TestAppContext) {
        let (model, _image_id, _entry_id) = model_with_entries(cx);
        let run = cx.new(|_| TranslateRun::new());
        let dispatch = payload(None);
        cx.update(|cx| {
            start_batch_from_payload(&model, &None, &run, &dispatch, cx);
        });
        let status = model.update(cx, |model, _cx| model.status().to_string());
        assert_eq!(status, "Translation service is not connected.");
        assert_eq!(
            run.update(cx, |run, _cx| run.status().clone()),
            super::super::runs::translate::TranslateRunStatus::Failed {
                run_id: 0,
                message: "Translation service is not connected.".to_string()
            }
        );
    }

    /// End-to-end through the editor seam: the panel's
    /// TranslateRequested payload (via request_translate)
    /// starts a run against the empty-base-URL custom
    /// provider, which fails fast offline; the failure is
    /// recorded per entry and the model keeps its text.
    #[gpui_kit::test]
    fn editor_panel_translate_dispatch_fails_offline_and_records_entries(
        cx: &mut TestAppContext,
    ) {
        let (model, _image_id, entry_id) = model_with_entries(cx);
        let session = custom_session(cx);
        cx.update(crate::bootstrap::init_app);
        let (editor, _vcx) =
            cx.add_window_view(|window, cx| {
                ProjectEditor::new_with_session(window, model.clone(), session.clone(), cx)
            });

        let panel = editor.update(cx, |editor, _cx| editor.results_panel().clone());
        panel.update(cx, |panel, cx| panel.request_translate(cx));
        cx.run_until_parked();

        let run = editor.update(cx, |editor, _cx| editor.translate_run().clone());
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].entry_id, entry_id);
        assert!(
            failures[0].reason.contains("base URL"),
            "offline provider failure reason: {}",
            failures[0].reason
        );
        let status = model.update(cx, |model, _cx| model.status().to_string());
        assert!(status.contains("base URL"), "status line: {status}");
        let still = model.update(cx, |model, _cx| {
            model
                .project()
                .entry(entry_id)
                .map(|entry| entry.text.clone())
        });
        assert_eq!(still.as_deref(), Some("one"));
    }

    #[gpui_kit::test]
    fn editor_panel_retranslate_dispatch_records_the_single_entry(cx: &mut TestAppContext) {
        let (model, _image_id, entry_id) = model_with_entries(cx);
        let session = custom_session(cx);
        cx.update(crate::bootstrap::init_app);
        let (editor, _vcx) =
            cx.add_window_view(|window, cx| {
                ProjectEditor::new_with_session(window, model.clone(), session.clone(), cx)
            });

        let panel = editor.update(cx, |editor, _cx| editor.results_panel().clone());
        panel.update(cx, |panel, cx| panel.request_retranslate(entry_id, cx));
        cx.run_until_parked();

        let run = editor.update(cx, |editor, _cx| editor.translate_run().clone());
        let failures = run.update(cx, |run, _cx| run.failures().to_vec());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].entry_id, entry_id);
        assert!(failures[0].reason.contains("base URL"));
    }

    /// Acceptance (#297): a partial batch failure retains one
    /// entry failure; the panel's Retry failed action
    /// re-dispatches exactly that entry under the run's
    /// retained target. The busy gate clears when the retry
    /// completes, even though the retry failed again, so a
    /// second retry stays available and the successful sibling
    /// is never re-translated.
    #[gpui_kit::test]
    fn editor_panel_retry_failed_redispatches_only_failures_and_clears_busy(
        cx: &mut TestAppContext,
    ) {
        let (model, _image_id, ids) = model_with_two_entries(cx);
        let session = custom_session(cx);
        cx.update(crate::bootstrap::init_app);
        let (editor, mut vcx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new_with_session(window, model.clone(), session.clone(), cx)
        });

        let panel = editor.read_with(vcx, |editor, _cx| editor.results_panel().clone());
        panel.update(vcx, |panel, cx| panel.request_translate(cx));

        let run = editor.read_with(vcx, |editor, _cx| editor.translate_run().clone());
        let first_run = run.read_with(vcx, |run, _cx| run.run_id());
        let accepted = run.update(vcx, |run, cx| {
            run.finish_batch(
                first_run,
                Ok(vec![String::new(), "dos".to_string()]),
                &model,
                cx,
            )
        });
        assert!(accepted, "the first batch completes with one failure");

        // The editor pushes the run's retained failures into the
        // results panel at the top of its render.
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _cx| {
            assert_eq!(panel.translation_failures().len(), 1);
            assert!(panel.retry_failed_enabled(), "idle retry is available");
        });

        panel.update(vcx, |panel, cx| panel.request_retry_failed(cx));
        let retry_run = run.read_with(vcx, |run, _cx| run.run_id());
        assert_eq!(retry_run, first_run + 1);
        assert_eq!(
            run.read_with(vcx, |run, _cx| run.status().clone()),
            TranslateRunStatus::Running {
                run_id: retry_run,
                total: 1,
            },
            "only the retained failure re-dispatches"
        );

        // Complete the retry as a second failure so the retained
        // row survives to prove the busy gate released.
        let accepted = run.update(vcx, |run, cx| {
            run.finish_batch(retry_run, Ok(vec![String::new()]), &model, cx)
        });
        assert!(accepted, "the retry completes");
        assert!(
            !editor.read_with(vcx, |editor, cx| editor.translate_running(cx)),
            "the translation run is no longer busy"
        );

        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _cx| {
            assert_eq!(panel.translation_failures().len(), 1);
            assert!(
                panel.retry_failed_enabled(),
                "busy cleared, so retry is available again"
            );
        });

        let target_profile = run.read_with(vcx, |run, _cx| {
            run.target()
                .map(|target| target.target_profile_name.clone())
                .expect("retained target")
        });
        model.read_with(vcx, |model, _cx| {
            let project = model.project();
            let profile_id = project
                .profiles
                .find_by_name(&target_profile)
                .expect("target profile");
            let profile = project
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .expect("profile");
            assert_eq!(profile.translation_of(ids[0]), None);
            assert_eq!(
                profile.translation_of(ids[1]),
                Some("dos"),
                "the successful sibling is never re-translated"
            );
        });
        run.update(vcx, |run, cx| run.cancel(cx));
    }
}
