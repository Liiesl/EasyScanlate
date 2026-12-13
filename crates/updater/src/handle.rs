//! Velopack updater handle and update descriptor.
//!
//! Moved down from the shell services bundle (#165): the shell constructs it, the update flow,
//! the Root update popup, and the Settings Advanced tab consume it.

/// Update descriptor. Real type when Velopack is linked (Windows with the updates feature), empty
/// stub otherwise - never constructed locally, only returned by a successful check.
#[cfg(all(windows, feature = "updates"))]
pub use velopack::UpdateInfo;
#[cfg(not(all(windows, feature = "updates")))]
#[derive(Debug, Clone, Default)]
pub struct UpdateInfo;

/// Cloneable handle to the Velopack updater.
///
/// Stateless by design: the legacy updater (src/updater.rs) creates a fresh UpdateManager per call,
/// and this handle mirrors that instead of holding a manager, a receiver, or progress state. The
/// update UI and its download Task land in a later issue (plan sections 4.1, 6.1, 6.2); this handle
/// only fixes who owns the capability and keeps every call synchronous and explicit.
///
/// All methods block (network and/or disk): callers run them via background_spawn, never on the
/// foreground thread. The real implementation is gated all(windows, feature = "updates") because
/// crates/app's velopack dependency is Windows-target only (the same gate preflight.rs uses for
/// VelopackApp); every other configuration is the stub, exactly like the legacy updates feature-off
/// path.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdaterHandle;

#[cfg(all(windows, feature = "updates"))]
const GITHUB_REPO: &str = "https://github.com/Liiesl/EasyScanlate";

#[cfg(all(windows, feature = "updates"))]
fn create_update_manager() -> Option<velopack::UpdateManager> {
    let source = velopack::sources::GithubSource::new(GITHUB_REPO, None, false);
    velopack::UpdateManager::new(source, None, None).ok()
}

impl UpdaterHandle {
    pub fn new() -> Self {
        Self
    }

    /// Whether this build links the real Velopack updater.
    pub fn is_enabled(&self) -> bool {
        cfg!(all(windows, feature = "updates"))
    }

    /// Blocking: the running app's version (Velopack's view, or the package version in stub
    /// builds).
    #[cfg(all(windows, feature = "updates"))]
    pub fn current_version(&self) -> String {
        create_update_manager()
            .map(|um| um.get_current_version_as_string())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    }

    /// Blocking: the running app's version (stub builds: the package version, matching the legacy
    /// stub).
    #[cfg(not(all(windows, feature = "updates")))]
    pub fn current_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Blocking: check the GitHub release source for an update. Returns the descriptor to
    /// download/apply, or None when this build is up to date, the check failed, or updates are off.
    #[cfg(all(windows, feature = "updates"))]
    pub fn check_for_updates(&self) -> Option<UpdateInfo> {
        let um = create_update_manager()?;
        match um.check_for_updates().ok()? {
            velopack::UpdateCheck::UpdateAvailable(info) => Some(*info),
            _ => None,
        }
    }

    /// Blocking stub: updates are off in this build, so there is never an available update (legacy
    /// feature-off behavior).
    #[cfg(not(all(windows, feature = "updates")))]
    pub fn check_for_updates(&self) -> Option<UpdateInfo> {
        None
    }

    /// Blocking detailed check: distinguishes an up-to-date feed (Ok(None)) from a failed check
    /// (Err - offline, bad metadata, no manager) so the update flow can show offline/error states
    /// truthfully instead of claiming the app is up to date (issue #158). Additive beside
    /// check_for_updates, which keeps its legacy bool-shaped contract for existing callers.
    #[cfg(all(windows, feature = "updates"))]
    pub fn check_for_updates_detailed(&self) -> Result<Option<UpdateInfo>, String> {
        let Some(um) = create_update_manager() else {
            return Err("Could not create the update manager.".to_string());
        };
        match um.check_for_updates() {
            Ok(velopack::UpdateCheck::UpdateAvailable(info)) => Ok(Some(*info)),
            Ok(_) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Blocking stub detailed check: updates are off in this build, so there is no feed to succeed
    /// against.
    #[cfg(not(all(windows, feature = "updates")))]
    pub fn check_for_updates_detailed(&self) -> Result<Option<UpdateInfo>, String> {
        Err("Updates are not available in this build.".to_string())
    }

    /// Blocking: download the update described by info, reporting progress in percent (-1..=100) on
    /// the channel. The later update-task issue bridges this channel into a GPUI Task; no receiver
    /// is stored here.
    #[cfg(all(windows, feature = "updates"))]
    pub fn download_updates(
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
    pub fn download_updates(
        &self,
        _info: &UpdateInfo,
        _progress_tx: std::sync::mpsc::Sender<i16>,
    ) -> bool {
        false
    }

    /// Blocking: apply a downloaded update and restart into it.
    #[cfg(all(windows, feature = "updates"))]
    pub fn apply_updates(&self, info: &UpdateInfo) -> bool {
        let Some(um) = create_update_manager() else {
            return false;
        };
        um.apply_updates_and_restart(info).is_ok()
    }

    /// Blocking stub: updates are off, nothing applies.
    #[cfg(not(all(windows, feature = "updates")))]
    pub fn apply_updates(&self, _info: &UpdateInfo) -> bool {
        false
    }
}

