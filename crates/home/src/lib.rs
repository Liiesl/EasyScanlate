//! Home feature crate.
//!
//! Owns the Home surface, its recents/series snapshots, and the New Project workflow. The app
//! shell owns the one `HomeView` and `NewProjectDialog` and subscribes to their events. Home may
//! depend one-way on the project crate for the project disk seam and the shared `OpenProject`
//! action; nothing in project depends on home.

pub mod home_view;
pub mod interactions;
pub mod new_project;
pub(crate) mod rows;
pub(crate) mod series_cell;
pub mod sidebar;
pub(crate) mod states;

pub use home_view::HomeView;
pub use interactions::HomeEvent;
pub use new_project::NewProjectDialog;
