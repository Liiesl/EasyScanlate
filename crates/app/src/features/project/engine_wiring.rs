//! Engine wiring handed to every ProjectEditor by the shell
//! (issue #250, the P6 production seam).
//!
//! P6-02..P6-08 (#149-#155) delivered the run entities, the
//! thread bridge, the dispatch service, the pipeline
//! orchestration and their tests, but no production caller
//! reached them: Start OCR, Manual Start and Export only
//! emitted commands, and the run entities stayed dead code.
//! This type is the missing handoff. The shell builds one
//! instance over its long-lived services and installs a clone
//! in every editor it creates (boot editor and each document
//! tab); the editor consults it when a Start/Stop/Manual/Export
//! command runs.
//!
//! The settings entity is a handle, not a snapshot: each start
//! takes a fresh `SettingsSnapshot` at submit time (ADR-0001
//! D7), so a queued job runs against the settings the user
//! started it with. Producers are built once with
//! `PipelineProducers::real` over the shell engine handle, so
//! a feature-gated build reports its missing stage instead of
//! inventing work.

use gpui_kit::{App, Entity};

use crate::services::engine_dispatch::EngineDispatch;
use crate::settings_state::{SettingsSnapshot, SettingsState};
use crate::shell::services::EngineHandle;

use super::pipeline::PipelineProducers;
use super::runs::style::StyleClassifier;

/// The shell-owned engine services a ProjectEditor needs to
/// start real runs. Cloneable: clones share the one dispatch
/// service, settings entity and producer closures.
#[derive(Clone)]
pub(crate) struct EngineWiring {
    dispatch: EngineDispatch,
    settings: Entity<SettingsState>,
    producers: PipelineProducers,
}

impl EngineWiring {
    /// Production wiring over the shell's one engine pool and
    /// settings entity. `PipelineProducers::real` resolves the
    /// OCR/style producers for the compiled feature set; the
    /// engine crates still load lazily at dispatch.
    pub(crate) fn real(
        dispatch: EngineDispatch,
        engines: &EngineHandle,
        settings: Entity<SettingsState>,
    ) -> Self {
        Self {
            producers: PipelineProducers::real(engines),
            dispatch,
            settings,
        }
    }

    /// Explicit producers (tests): the same wiring shape as
    /// `real`, with caller-supplied stage closures so a shell
    /// test can drive the production path deterministically.
    #[cfg(test)]
    pub(crate) fn with_producers(
        dispatch: EngineDispatch,
        settings: Entity<SettingsState>,
        producers: PipelineProducers,
    ) -> Self {
        Self {
            dispatch,
            settings,
            producers,
        }
    }

    /// The dispatch service every run submits through.
    pub(crate) fn dispatch(&self) -> &EngineDispatch {
        &self.dispatch
    }

    /// The injected stage producers for a pipeline start.
    pub(crate) fn producers(&self) -> &PipelineProducers {
        &self.producers
    }

    /// The styling classifier a manual Auto Detect start
    /// (#292) submits: the same producer closure the
    /// pipeline's style stage uses. None when this build has
    /// no styling engine (the run then records the build
    /// refusal instead of dispatching).
    pub(crate) fn style_classifier(&self) -> Option<StyleClassifier> {
        self.producers.style_classifier.clone()
    }

    /// The shell-owned settings entity every start snapshots.
    /// Foreground writers (the Styling panel's inpaint-backend
    /// menu, #263) update this entity so the next submit
    /// snapshot carries their change.
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// Submit-time settings snapshot (ADR-0001 D7): taken now,
    /// owned by the job for its whole lifetime. This is the one
    /// production snapshot seam (#301): the shell bundle exposes
    /// no snapshot helper of its own.
    pub(crate) fn snapshot(&self, cx: &App) -> SettingsSnapshot {
        self.settings.read(cx).snapshot()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::pipeline::PipelineProducers;
    use super::EngineWiring;
    use crate::services::engine_dispatch::EngineDispatch;
    use crate::settings_state::SettingsState;
    use crate::shell::services::EngineHandle;

    #[gpui_kit::test]
    fn snapshot_reads_the_live_settings_entity(cx: &mut TestAppContext) {
        let settings = cx.new(|_| SettingsState::new(easyscanlate_settings::Settings::default()));
        let wiring = EngineWiring::with_producers(
            EngineDispatch::new(EngineHandle::new()),
            settings.clone(),
            PipelineProducers::new(None, None),
        );

        // A fresh wiring snapshots the entity it was built over.
        let boot = cx.update(|app| wiring.snapshot(app));
        assert_eq!(boot.revision(), 0);
        assert_eq!(
            boot.settings().ui_font_size,
            easyscanlate_settings::Settings::default().ui_font_size
        );

        // A foreground replacement is carried by the next
        // submit-time snapshot, stamped with the new revision.
        let replacement = easyscanlate_settings::Settings {
            ui_font_size: 22,
            ..easyscanlate_settings::Settings::default()
        };
        settings.update(cx, |state, cx| state.replace(replacement, cx));

        let snapshot = cx.update(|app| wiring.snapshot(app));
        assert_eq!(snapshot.revision(), 1);
        assert_eq!(snapshot.settings().ui_font_size, 22);
    }
}
