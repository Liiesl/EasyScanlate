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

use gpui_kit::Rems;

use crate::shell::theme::design_rems;

pub(crate) mod actions;
pub(crate) mod layers;
pub(crate) mod results;
pub(crate) mod styling;

/// Gap between a floating editor card and its dock slot edge. Two
/// adjacent panels contribute one margin each, so the drawn gutter is
/// 12px (the Iced `GAP`), and the editor's own 4px outer padding brings
/// the outer frame to the Iced `OUTER_PADDING` of 10px.
pub(crate) const EDITOR_CARD_MARGIN: f32 = 6.0;
/// Legacy top inset of the Results card (ED-02): the 30px actions row +
/// 6px gap + 6px card margin that the Iced left column never applied.
/// The actions row is an editor-level dock sibling again (ED-01), so no
/// panel sits below it; Results' inset is follow-up work.
pub(crate) const EDITOR_CARD_TOP: f32 = 42.0;
/// Iced `GAP`: the gutter between the editor chrome (rail, actions row)
/// and the dock grid, and between dock cards (one margin each side).
pub(crate) const EDITOR_GAP: f32 = 12.0;
/// Iced `CARD_RADIUS`.
pub(crate) const EDITOR_CARD_RADIUS: f32 = 12.0;
/// Iced section/overline label size (scale::s(11)) as a rem so the
/// application zoom (window rem size) scales it with the row chrome.
pub(crate) const PANEL_LABEL_SIZE: Rems = design_rems(11.0);
/// Iced body text size (scale::s(12)) as a rem.
pub(crate) const PANEL_BODY_SIZE: Rems = design_rems(12.0);
/// Iced small subtitle size (scale::s(10)) as a rem.
pub(crate) const PANEL_SMALL_SIZE: Rems = design_rems(10.0);
/// Height of the Start OCR/actions strip above the centre card.
pub(crate) const ACTIONS_ROW_HEIGHT: f32 = 30.0;

#[allow(unused_imports)]
pub(crate) use layers::LayersPanel;
#[allow(unused_imports)]
pub(crate) use results::ResultsPanel;