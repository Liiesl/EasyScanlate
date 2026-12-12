//! Project settings snapshot and apply step (issue #121, plan
//! section 4.2): the metadata a project carries in its own
//! `.mmtl` file - display title, series assignment, and target
//! (selected) translation profile.
//!
//! Title has no field in the pure `Project` (legacy parity: the
//! tab title was always the `.mmtl` file stem), so it is derived
//! here from the model path and is display-only in the snapshot:
//! renaming a project is a save-as to the new file name, not a
//! settings edit. Series and target profile are real document
//! state - `project.xml` serializes both - so applying them
//! marks the model dirty (series via the wrapper's dirty+notify
//! path, mirroring legacy `apply_series_change`; profile via
//! the existing `ProfileSelected` event path) and a subsequent
//! save persists them. The round-trip test in io.rs proves both
//! survive save -> load.
//!
//! No dialog lives here: the Settings Project tab (#261,
//! settings_ui/tabs/project.rs) renders the series and
//! target-profile controls and commits through this module's
//! snapshot/apply contract.

use std::path::Path;

use easyscanlate_model::{ProfileId, Project};
use gpui_kit::{Context, SharedString};

use super::model::ProjectModel;

/// Display title of a project at `path`: the file stem, or
/// "Untitled project" before the first save (legacy tab-title
/// derivation; the shell tab-bar placeholder uses the same
/// words).
pub(crate) fn project_title(path: Option<&Path>) -> SharedString {
    match path.and_then(|p| p.file_stem()).and_then(|s| s.to_str()) {
        Some(stem) if !stem.trim().is_empty() => SharedString::from(stem.to_owned()),
        _ => SharedString::from("Untitled project"),
    }
}

/// Editable project metadata snapshot (see module docs for the
/// title caveat).
#[derive(Debug, Clone)]
pub(crate) struct ProjectSettings {
    /// Derived from the `.mmtl` path stem; display-only.
    pub(crate) title: SharedString,
    /// Series assignment (`None` = standalone), normalized with
    /// the settings store's one series normalization on apply.
    pub(crate) series: Option<String>,
    /// Selected (target) translation profile.
    pub(crate) target_profile: ProfileId,
}

impl ProjectSettings {
    /// Snapshot the settings currently carried by `model`.
    pub(crate) fn from_model(model: &ProjectModel) -> Self {
        Self::from_project(model.project(), model.mmtl_path())
    }

    /// Snapshot the settings carried by a pure `project` loaded
    /// from `path` (`None` path = never saved).
    pub(crate) fn from_project(project: &Project, path: Option<&Path>) -> Self {
        Self {
            title: project_title(path),
            series: project.series().map(str::to_owned),
            target_profile: project.profiles.selected_id(),
        }
    }

    /// Apply series + target profile to `model`, marking it
    /// dirty only where something actually changed. Returns
    /// whether anything changed.
    ///
    /// Re-applying the current values is a no-op (no dirty flip,
    /// no event, no status change): the profile leg checks the
    /// selected id first because the pure layer emits
    /// `ProfileSelected` even when re-selecting the current
    /// profile, which would flip dirty spuriously. Unknown
    /// profile ids are silent no-ops (wrapper contract). A
    /// series change also sets the status line to the shared
    /// assignment label, byte-identical to the legacy
    /// `apply_series_change` status.
    pub(crate) fn apply_to_model(
        &self,
        model: &mut ProjectModel,
        cx: &mut Context<ProjectModel>,
    ) -> bool {
        let series = easyscanlate_settings::series::normalize_series(self.series.clone());
        let mut changed = false;
        if model.set_series(series.clone(), cx) {
            changed = true;
            model.set_status(
                easyscanlate_settings::series::assignment_label(series.as_deref()),
                cx,
            );
        }
        if self.target_profile != model.project().profiles.selected_id()
            && model.select_profile(self.target_profile, cx)
        {
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyscanlate_model::{ModelEvent, ProfileId, Project};
    use gpui_kit::{AppContext as _, Context, Entity, Subscription, TestAppContext};

    use super::{ProjectSettings, project_title};
    use crate::features::project::model::ProjectModel;

    /// Test observer recording typed model events, so the apply
    /// contract (event only on a real profile change) is proven,
    /// not just the dirty flag.
    struct Recorder {
        events: Vec<ModelEvent>,
        _subscriptions: Vec<Subscription>,
    }

    impl Recorder {
        fn new(model: &Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
            let subscribed = cx.subscribe(model, |this, _model, event: &ModelEvent, _cx| {
                this.events.push(event.clone());
            });
            Self {
                events: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    /// Pure layer: title is the file stem (legacy derivation),
    /// untitled before the first save; snapshot reads series and
    /// selected profile out of the pure project.
    #[test]
    fn title_and_snapshot_derive_from_path_and_project() {
        assert_eq!(
            project_title(Some(std::path::Path::new("C:/books/solo.mmtl"))).as_str(),
            "solo"
        );
        assert_eq!(project_title(None).as_str(), "Untitled project");
        assert_eq!(
            project_title(Some(std::path::Path::new("   .mmtl"))).as_str(),
            "Untitled project"
        );

        let mut project = Project::new();
        project.set_series(Some("  Solo Leveling ".to_string()));
        let (en_id, _created) = project.create_profile_with_event("EN");
        let _selected = project.select_profile_with_event(en_id);

        let settings = ProjectSettings::from_project(
            &project,
            Some(std::path::Path::new("chapter-7.mmtl")),
        );
        assert_eq!(settings.title.as_str(), "chapter-7");
        assert_eq!(settings.series.as_deref(), Some("Solo Leveling"));
        assert_eq!(settings.target_profile, en_id);
    }

    /// GPUI layer (issue #121 acceptance): applying changed
    /// settings marks dirty and selects the target profile (with
    /// the event); re-applying the same values is a no-op that
    /// leaves a clean model clean; unknown profile ids change
    /// nothing.
    #[gpui_kit::test]
    fn apply_marks_dirty_only_on_change(cx: &mut TestAppContext) {
        let model = cx.new(|_| {
            ProjectModel::with_mmtl_path(Project::new(), PathBuf::from("chapter.mmtl"))
        });
        let recorder = {
            let model = model.clone();
            cx.new(move |cx| Recorder::new(&model, cx))
        };
        // A second profile to target; end clean like a loaded file.
        let target = model.update(cx, |model, cx| {
            let en_id = model.create_profile("EN", cx);
            model.mark_saved(PathBuf::from("chapter.mmtl"), cx);
            en_id
        });
        cx.run_until_parked();
        recorder.update(cx, |recorder, _cx| recorder.events.clear());
        assert!(
            !model.update(cx, |model, _cx| model.is_dirty()),
            "setup ends clean"
        );

        // Identical snapshot: no-op, stays clean, no events.
        let unchanged = model.update(cx, |model, cx| {
            let settings = ProjectSettings::from_model(model);
            settings.apply_to_model(model, cx)
        });
        cx.run_until_parked();
        assert!(!unchanged);
        assert!(!model.update(cx, |model, _cx| model.is_dirty()));
        assert!(
            recorder.update(cx, |recorder, _cx| recorder.events.is_empty()),
            "no-op apply emits nothing"
        );

        // Changed series + profile: dirty, event, status label.
        let changed = model.update(cx, |model, cx| {
            let mut settings = ProjectSettings::from_model(model);
            settings.series = Some("Solo Leveling".to_string());
            settings.target_profile = target;
            settings.apply_to_model(model, cx)
        });
        cx.run_until_parked();
        assert!(changed);
        model.update(cx, |model, _cx| {
            assert!(model.is_dirty(), "settings change marks dirty");
            assert_eq!(model.project().series(), Some("Solo Leveling"));
            assert_eq!(model.project().profiles.selected_id(), target);
            assert_eq!(
                model.status().as_str(),
                easyscanlate_settings::series::assignment_label(Some("Solo Leveling"))
            );
        });
        assert_eq!(
            recorder.update(cx, |recorder, _cx| recorder.events.clone()),
            vec![ModelEvent::ProfileSelected { id: target }]
        );

        // Unknown profile id (series unchanged): silent no-op.
        recorder.update(cx, |recorder, _cx| recorder.events.clear());
        let changed_unknown = model.update(cx, |model, cx| {
            let mut settings = ProjectSettings::from_model(model);
            settings.target_profile = ProfileId(999);
            settings.apply_to_model(model, cx)
        });
        cx.run_until_parked();
        assert!(!changed_unknown);
        assert!(
            recorder.update(cx, |recorder, _cx| recorder.events.is_empty()),
            "unknown profile emits nothing"
        );
        assert_eq!(
            model.update(cx, |model, _cx| model.project().profiles.selected_id()),
            target
        );
    }
}