//! New Project dialog feature module (issue #106, plan section 8.4).
//!
//! The dialog entity and its retained inputs live here so later
//! issues extend the same feature through sibling modules instead
//! of scattering state: image/folder/paste intake, thumbnails and
//! the drop-zone (#107, in intake.rs/thumbnails.rs/drop_zone.rs),
//! the source summary card (NP-04, summary.rs), the original-language
//! pill row (NP-05, language.rs), and the series assignment flow
//! (#108, series.rs). The #106
//! core is the entity, its inputs, validation, and the Root
//! dialog lifecycle they attach to.
//!
//! The dialog emits a create request; it never creates the
//! project itself. #251 wires the workflow: the shell retains one
//! dialog, opens it from Home's New Project event, and turns
//! `CreateRequested` into a saved project through create.rs.

pub(crate) mod create;
pub(crate) mod dialog;
pub(crate) mod drop_zone;
pub(crate) mod inputs;
pub(crate) mod intake;
pub(crate) mod language;
pub(crate) mod series;
pub(crate) mod summary;
pub(crate) mod thumbnails;

// Re-exported as the feature boundary for the shell consumer
// (same precedent as features::project).
pub(crate) use create::{CreatedProject, create_project};
pub(crate) use dialog::{NewProjectCreateRequest, NewProjectDialog, NewProjectDialogEvent};
