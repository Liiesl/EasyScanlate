//! Project feature: the editor (plan section 3.2, module-first
//! inside the GPUI binary until a crate boundary pays off).
//!
//! P2-06 lands only the data-only model entity here. The
//! editor view, panels, and viewer follow in their own issues;
//! they will depend on this module, never the reverse.

pub(crate) mod model;

pub(crate) use model::ProjectModel;
