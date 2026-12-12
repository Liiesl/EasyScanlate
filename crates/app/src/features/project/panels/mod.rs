//! Editor panels (issue #120 skeleton, ADR-0001 D4): each
//! panel is a retained entity bound to the editor's shared
//! ProjectModel, registered with the Dock under a stable
//! persisted name from editor_view.rs.
//!
//! P4-06 (#125) lands the results body here (the
//! virtualized entry list), P4-10 (#129) the layers body
//! (the virtualized inpaint patch list keyed by stable
//! InpaintId), P4-08 (#127) the styling inspector, and
//! P4-11 (#130) the RenderOnce actions bar (actions.rs)
//! the editor mounts above the dock. Viewer remains a
//! placeholder entity in editor_view.rs until its own
//! issue replaces the body in place.

pub(crate) mod actions;
pub(crate) mod layers;
pub(crate) mod results;
pub(crate) mod styling;

#[allow(unused_imports)]
pub(crate) use layers::LayersPanel;
#[allow(unused_imports)]
pub(crate) use results::ResultsPanel;