//! New Project dialog feature module (issue #106, plan section 8.4).
//!
//! The dialog entity and its retained inputs live here so later
//! issues extend the same feature through sibling modules instead
//! of scattering state: image/folder/paste intake, thumbnails and
//! the drop-zone (#107, in intake.rs/thumbnails.rs/drop_zone.rs)
//! and the series assignment flow (#108, series.rs). The #106
//! core is the entity, its inputs, validation, and the Root
//! dialog lifecycle they attach to.
//!
//! The dialog emits a create request; it never creates the
//! project itself.

pub(crate) mod dialog;
pub(crate) mod drop_zone;
pub(crate) mod intake;
pub(crate) mod inputs;
pub(crate) mod series;
pub(crate) mod thumbnails;

// Re-exported as the feature boundary for the Home consumer
// arriving in a later Phase 3 issue (same precedent as
// features::project).
#[allow(unused_imports)]
pub(crate) use dialog::{NewProjectCreateRequest, NewProjectDialog, NewProjectDialogEvent};