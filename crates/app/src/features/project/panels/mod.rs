//! Editor panels (issue #120 skeleton, ADR-0001 D4): each
//! panel is a retained entity bound to the editor's shared
//! ProjectModel, registered with the Dock under a stable
//! persisted name from editor_view.rs.
//!
//! P4-06 (#125) lands the first real panel body here:
//! results (the virtualized entry list). Layers, Viewer,
//! and Styling remain placeholder entities in editor_view.rs
//! until their own issues replace their bodies in place.
//! P4-11 (#130) adds the RenderOnce actions bar (actions.rs)
//! the editor mounts above the dock.

pub(crate) mod actions;
pub(crate) mod results;

#[allow(unused_imports)]
pub(crate) use results::ResultsPanel;
