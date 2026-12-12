//! Engine/translation run entities for the project editor
//! (plan section 4.2: one run entity per kind, created per
//! editor and owned by it, each owning its Task handles and a
//! run id for staleness rejection).
//!
//! Phase 6 (issue #148) generalizes the thread-to-async bridge
//! and pipeline orchestration. This module holds the
//! translation run seam from issue #133, the OCR run entity
//! from issue #149, the SFX-filter run entity from issue
//! #150, the style run entity from issue #151, the inpaint
//! run from issue #152, and the raster export run from
//! issue #153.

pub(crate) mod availability;
pub(crate) mod export;
pub(crate) mod inpaint;
pub(crate) mod ocr;
pub(crate) mod segment;
pub(crate) mod staleness;
pub(crate) mod style;
pub(crate) mod translate;
