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

/// Gap between a floating editor card and its dock slot edge. Two
/// adjacent panels contribute one margin each, so the drawn gutter is
/// 12px (the Iced `GAP`), and the editor's own 4px outer padding brings
/// the outer frame to the Iced `OUTER_PADDING` of 10px.
pub(crate) const EDITOR_CARD_MARGIN: f32 = 6.0;
/// Top inset of the cards that sit below the viewer's Start OCR row:
/// 30px action row + 6px gap + 6px card margin = the card top every
/// column shares in the Iced shell.
pub(crate) const EDITOR_CARD_TOP: f32 = 42.0;
/// Iced `CARD_RADIUS`.
pub(crate) const EDITOR_CARD_RADIUS: f32 = 12.0;
/// Iced section/overline label size at the 12pt default
/// (scale::s(11)). Render through `crate::shell::scale::s` so the
/// panel text follows the ui_font_size rem anchor like every other
/// font-adjacent metric (P8 TH-01).
pub(crate) const PANEL_LABEL_SIZE: f32 = crate::shell::scale::TEXT_LABEL;
/// Iced body text size at the 12pt default (scale::s(12)).
pub(crate) const PANEL_BODY_SIZE: f32 = crate::shell::scale::TEXT_BODY;
/// Iced small subtitle size at the 12pt default (scale::s(10)).
pub(crate) const PANEL_SMALL_SIZE: f32 = crate::shell::scale::TEXT_SMALL;
/// Height of the Start OCR/actions strip above the centre card.
pub(crate) const ACTIONS_ROW_HEIGHT: f32 = 30.0;

#[allow(unused_imports)]
pub(crate) use layers::LayersPanel;
#[allow(unused_imports)]
pub(crate) use results::ResultsPanel;