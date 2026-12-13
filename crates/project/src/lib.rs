//! Project editor feature crate.
//!
//! Owns the project document capability: the `ProjectModel` entity over the pure
//! `easyscanlate-model` domain, file IO, the `ProjectEditor` view, viewer, panels, runs, and
//! editor commands. The app shell composes it; settings-ui and home may call the public entry
//! points documented on the modules below. No feature code may depend on the shell.

pub mod autosave;
pub mod color_library;
pub mod commands;
pub(crate) mod decode_scheduler;
pub(crate) mod dock_layout;
pub(crate) mod dock_skin;
pub(crate) mod edit_session;
pub mod editor_view;
pub mod engine_wiring;
pub mod fake;
pub mod io;
pub(crate) mod layout;
pub mod model;
pub mod page_cache;
pub(crate) mod page_list;
pub mod panels;
pub mod pipeline;
pub(crate) mod progress;
pub mod project_settings;
pub mod runs;
pub mod toolbar;
pub(crate) mod translation;
pub mod viewer;

pub use editor_view::ProjectEditor;
pub use model::ProjectModel;
