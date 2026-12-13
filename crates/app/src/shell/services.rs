//! Shell-owned services (plan section 4.1, issue #102): the one
//! place long-lived app services are constructed and shared.
//!
//! AppShell::new calls ShellServices::new exactly once and keeps
//! the bundle for the process lifetime. Features never construct
//! services themselves and never read globals for them: the shell
//! clones individual handles (or the whole bundle) into feature
//! constructors. Cloning a bundle clones handles only - the engine
//! pool Arc, the settings and translation-session Entity handles,
//! and the stateless updater handle all keep referring to the one
//! constructed instance.
//!
//! Ownership and shutdown: a service is released when its last
//! strong handle drops, so dropping one feature's clone cannot
//! shut a service down under another feature. At app shutdown the
//! shell drops its subscriptions first (declared before this
//! bundle in AppShell), then this bundle in field order below:
//! settings entity, translation-session entity (dropping its last
//! handle cancels any in-flight refresh Task), engine pool, updater.
//!
//! Background jobs receive owned snapshots, never these handles
//! into GPUI state: settings go out as SettingsSnapshot clones
//! (see crate::settings_state), and engine work runs the pool's
//! plain structs on background executors through the dispatch
//! service (crate::services::engine_dispatch, issue #148).
//! No Arc<Mutex<Receiver>> polling field lives here: the updater
//! handle is stateless and starts no threads or tasks.

use std::sync::{Arc, Mutex, MutexGuard};

use gpui_kit::{App, AppContext as _, Entity};

use easyscanlate_engine_pool::EnginePool;
use easyscanlate_translation_session::TranslationSession;

use crate::services::engine_dispatch::EngineDispatch;
use crate::settings_state::SettingsState;

/// Cloneable handle to the one engine pool.
///
/// The pool itself is a plain service struct (cached engines plus
/// the dispatch queue), not view state. The Arc<Mutex<..>> wrapper
/// is the sharing seam: clones of this handle - and background
/// jobs carrying one - lock the same pool instance. Locking is for
/// short cache/queue bookkeeping only; engine execution itself
/// runs unlocked on background executors in the later dispatch
/// issues, never under this mutex.
#[derive(Clone)]
pub(crate) struct EngineHandle {
    pool: Arc<Mutex<EnginePool>>,
}

impl EngineHandle {
    pub(crate) fn new() -> Self {
        Self {
            pool: Arc::new(Mutex::new(EnginePool::new())),
        }
    }

    /// The shared pool behind this handle. Clones share the Arc.
    #[cfg(test)]
    pub(crate) fn pool(&self) -> &Arc<Mutex<EnginePool>> {
        &self.pool
    }

    /// Lock the shared pool for a short bookkeeping operation.
    ///
    /// # Panics
    ///
    /// Panics if the mutex is poisoned (a previous holder panicked
    /// while holding it), matching the settings store's lock rule.
    pub(crate) fn lock(&self) -> MutexGuard<'_, EnginePool> {
        self.pool
            .lock()
            .expect("engine pool mutex must not be poisoned")
    }
}

/// Update descriptor. Real type when Velopack is linked (Windows
/// with the updates feature), empty stub otherwise - never
/// constructed locally, only returned by a successful check.
#[cfg(all(windows, feature = "updates"))]
pub(crate) use velopack::UpdateInfo;
#[cfg(not(all(windows, feature = "updates")))]
#[derive(Debug, Clone, Default)]
pub(crate) struct UpdateInfo;

/// Cloneable handle to the Velopack updater.
///
/// Stateless by design: the legacy updater (src/updater.rs) creates
/// a fresh UpdateManager per call, and this handle mirrors that
/// instead of holding a manager, a receiver, or progress state.
/// The update UI and its download Task land in a later issue
/// (plan sections 4.1, 6.1, 6.2); this handle only fixes who owns
/// the capability and keeps every call synchronous and explicit.
///
/// All methods block (network and/or disk): callers run them via
/// background_spawn, never on the foreground thread. The real
/// implementation is gated all(windows, feature = "updates")
/// because crates/app's velopack dependency is Windows-target
/// only (the same gate preflight.rs uses for VelopackApp); every
/// other configuration is the stub, exactly like the legacy
/// updates feature-off path.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct UpdaterHandle;

#[cfg(all(windows, feature = "updates"))]
const GITHUB_REPO: &str = "https://github.com/Liiesl/EasyScanlate";

#[cfg(all(windows, feature = "updates"))]
fn create_update_manager() -> Option<velopack::UpdateManager> {
    let source = velopack::sources::GithubSource::new(GITHUB_REPO, None, false);
    velopack::UpdateManager::new(source, None, None).ok()
}

impl UpdaterHandle {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Whether this build links the real Velopack updater.
    pub(crate) fn is_enabled(&self) -> bool {
        cfg!(all(windows, feature = "updates"))
    }

    /// Blocking: the running app's version (Velopack's view, or the
    /// package version in stub builds).
    #[cfg(all(windows, feature = "updates"))]
    pub(crate) fn current_version(&self) -> String {
        create_update_manager()
            .map(|um| um.get_current_version_as_string())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    }

    /// Blocking: the running app's version (stub builds: the
    /// package version, matching the legacy stub).
    #[cfg(not(all(windows, feature = "updates")))]
    pub(crate) fn current_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Blocking: check the GitHub release source for an update.
    /// Returns the descriptor to download/apply, or None when this
    /// build is up to date, the check failed, or updates are off.
    #[cfg(all(windows, feature = "updates"))]
    pub(crate) fn check_for_updates(&self) -> Option<UpdateInfo> {
        let um = create_update_manager()?;
        match um.check_for_updates().ok()? {
            velopack::UpdateCheck::UpdateAvailable(info) => Some(*info),
            _ => None,
        }
    }

    /// Blocking stub: updates are off in this build, so there is
    /// never an available update (legacy feature-off behavior).
    #[cfg(not(all(windows, feature = "updates")))]
    pub(crate) fn check_for_updates(&self) -> Option<UpdateInfo> {
        None
    }

    /// Blocking detailed check: distinguishes an up-to-date
    /// feed (Ok(None)) from a failed check (Err - offline, bad
    /// metadata, no manager) so the update flow can show
    /// offline/error states truthfully instead of claiming the
    /// app is up to date (issue #158). Additive beside
    /// check_for_updates, which keeps its legacy bool-shaped
    /// contract for existing callers.
    #[cfg(all(windows, feature = "updates"))]
    pub(crate) fn check_for_updates_detailed(&self) -> Result<Option<UpdateInfo>, String> {
        let Some(um) = create_update_manager() else {
            return Err("Could not create the update manager.".to_string());
        };
        match um.check_for_updates() {
            Ok(velopack::UpdateCheck::UpdateAvailable(info)) => Ok(Some(*info)),
            Ok(_) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Blocking stub detailed check: updates are off in this
    /// build, so there is no feed to succeed against.
    #[cfg(not(all(windows, feature = "updates")))]
    pub(crate) fn check_for_updates_detailed(&self) -> Result<Option<UpdateInfo>, String> {
        Err("Updates are not available in this build.".to_string())
    }

    /// Blocking: download the update described by info, reporting
    /// progress in percent (-1..=100) on the channel. The later
    /// update-task issue bridges this channel into a GPUI Task;
    /// no receiver is stored here.
    #[cfg(all(windows, feature = "updates"))]
    pub(crate) fn download_updates(
        &self,
        info: &UpdateInfo,
        progress_tx: std::sync::mpsc::Sender<i16>,
    ) -> bool {
        let Some(um) = create_update_manager() else {
            return false;
        };
        um.download_updates(info, Some(progress_tx)).is_ok()
    }

    /// Blocking stub: updates are off, nothing downloads.
    #[cfg(not(all(windows, feature = "updates")))]
    pub(crate) fn download_updates(
        &self,
        _info: &UpdateInfo,
        _progress_tx: std::sync::mpsc::Sender<i16>,
    ) -> bool {
        false
    }

    /// Blocking: apply a downloaded update and restart into it.
    #[cfg(all(windows, feature = "updates"))]
    pub(crate) fn apply_updates(&self, info: &UpdateInfo) -> bool {
        let Some(um) = create_update_manager() else {
            return false;
        };
        um.apply_updates_and_restart(info).is_ok()
    }

    /// Blocking stub: updates are off, nothing applies.
    #[cfg(not(all(windows, feature = "updates")))]
    pub(crate) fn apply_updates(&self, _info: &UpdateInfo) -> bool {
        false
    }
}

/// The long-lived services owned by the shell, constructed once per
/// app in AppShell::new (plan section 4.1).
///
/// Feature constructors take this bundle (or the individual handles
/// below) by clone; no feature reconstructs a service and none
/// reads them from a GPUI Global. Field order is the shutdown
/// order for the shell's own handles: settings, then the
/// translation session, then engines, then updater. Other clones
/// keep each service alive independently (see module docs).
#[derive(Clone)]
pub(crate) struct ShellServices {
    settings: Entity<SettingsState>,
    translation_session: Entity<TranslationSession>,
    engines: EngineHandle,
    /// EngineQueue dispatch service (issue #148): built over a
    /// clone of the one EngineHandle above, so dispatch and
    /// direct handle clones lock the same pool. Declared after
    /// engines so it drops after the handle at shutdown.
    engine_dispatch: EngineDispatch,
    updater: UpdaterHandle,
}

impl ShellServices {
    /// Construct every service once. This is the only constructor:
    /// the settings entity is built from the persisted store
    /// snapshot (bootstrap already initialized and synced theme
    /// from the same store), and the translation session is built
    /// from that same snapshot's settings value, mirroring the
    /// legacy boot sync. The engine pool starts empty - engines
    /// load lazily on first dispatch in later issues - and the
    /// updater handle is stateless.
    pub(crate) fn new(cx: &mut App) -> Self {
        let settings = cx.new(|_| SettingsState::from_store());
        let boot_settings = settings.read(cx).settings().clone();
        let translation_session =
            cx.new(move |_| TranslationSession::from_settings(&boot_settings));
        let engines = EngineHandle::new();
        // Dispatch service over a clone of the one handle:
        // clones of this bundle share the pool through both.
        let engine_dispatch = EngineDispatch::new(engines.clone());
        Self {
            settings,
            translation_session,
            engines,
            engine_dispatch,
            updater: UpdaterHandle::new(),
        }
    }

    /// Handle to the one GPUI-owned settings entity. Background
    /// jobs snapshot it through the production submit seam
    /// (EngineWiring::snapshot, #301), never through the bundle.
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// Handle to the one shared translation-session entity.
    pub(crate) fn translation_session(&self) -> &Entity<TranslationSession> {
        &self.translation_session
    }

    /// Handle to the one engine pool.
    pub(crate) fn engines(&self) -> &EngineHandle {
        &self.engines
    }

    /// The EngineQueue dispatch service over the one pool
    /// (issue #148): run entities submit jobs here instead of
    /// touching the queue through the raw handle.
    pub(crate) fn engine_dispatch(&self) -> &EngineDispatch {
        &self.engine_dispatch
    }

    /// Handle to the updater (stateless; clone freely).
    pub(crate) fn updater(&self) -> &UpdaterHandle {
        &self.updater
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::TestAppContext;

    use easyscanlate_engine_pool::{JobKind, OwnerId};

    use super::{EngineHandle, ShellServices, UpdaterHandle};

    #[test]
    fn engine_handle_clones_share_one_pool() {
        let handle = EngineHandle::new();
        let clone = handle.clone();
        assert!(Arc::ptr_eq(handle.pool(), clone.pool()));

        clone.lock().queue.enqueue(OwnerId(7), JobKind::Segment);

        // The enqueue through the clone is visible through the
        // original: both handles lock the same pool instance.
        assert_eq!(handle.lock().queue.pending_len(), 1);
    }

    #[test]
    fn updater_handle_stub_reports_disabled_without_velopack() {
        let handle = UpdaterHandle::new();
        let clone = handle.clone();
        assert_eq!(handle.is_enabled(), clone.is_enabled());
        assert!(!handle.current_version().is_empty());
        if !handle.is_enabled() {
            // Stub configuration (Linux CI, updates feature off):
            // no update is ever available, matching legacy.
            assert!(handle.check_for_updates().is_none());
            assert_eq!(handle.current_version(), env!("CARGO_PKG_VERSION"));
        }
    }

    #[gpui_kit::test]
    fn shell_services_construct_once_share_clones_and_release_on_last_drop(
        cx: &mut TestAppContext,
    ) {
        let services = cx.update(|cx| ShellServices::new(cx));
        let clone = services.clone();

        // Single construction: clones are handles to the same
        // one settings entity, translation session, and pool.
        assert_eq!(
            services.settings().entity_id(),
            clone.settings().entity_id()
        );
        assert_eq!(
            services.translation_session().entity_id(),
            clone.translation_session().entity_id()
        );
        assert!(Arc::ptr_eq(
            services.engines().pool(),
            clone.engines().pool()
        ));
        // The dispatch service (issue #148) holds its own clone
        // of the same EngineHandle in each bundle, so the pool
        // Arc has four strong refs here (2 bundles x handle +
        // dispatch) and drops to two when the clone bundle goes.
        assert!(Arc::ptr_eq(
            services.engines().pool(),
            services.engine_dispatch().engines().pool()
        ));
        assert_eq!(Arc::strong_count(services.engines().pool()), 4);

        // A replacement through the settings clone is visible
        // through the original bundle, and a snapshot taken from
        // the shared entity carries it (the production seam is
        // EngineWiring::snapshot over this same entity, #301).
        let replacement = easyscanlate_settings::Settings {
            ui_font_size: 20,
            ..easyscanlate_settings::Settings::default()
        };
        clone
            .settings()
            .update(cx, |state, cx| state.replace(replacement, cx));
        assert_eq!(services.settings().read_with(cx, |s, _cx| s.revision()), 1);
        let snapshot = services
            .settings()
            .read_with(cx, |state, _cx| state.snapshot());
        assert_eq!(snapshot.revision(), 1);
        assert_eq!(snapshot.settings().ui_font_size, 20);

        // Engine bookkeeping through the clone lands in the one pool.
        clone
            .engines()
            .lock()
            .queue
            .enqueue(OwnerId(1), JobKind::Styling);
        assert_eq!(services.engines().lock().queue.pending_len(), 1);

        // Shutdown order, part one: dropping a clone releases only
        // that clone. The entities stay alive through the shell's
        // bundle and the pool keeps its one remaining handle.
        let weak_settings = services.settings().downgrade();
        let weak_session = services.translation_session().downgrade();
        drop(clone);
        assert_eq!(Arc::strong_count(services.engines().pool()), 2);
        assert!(weak_settings.upgrade().is_some());
        assert!(weak_session.upgrade().is_some());

        // Shutdown order, part two: dropping the last strong
        // handles (the bundle's) releases both entities.
        drop(services);
        assert!(weak_settings.upgrade().is_none());
        assert!(weak_session.upgrade().is_none());
    }
}
