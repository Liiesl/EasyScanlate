//! Custom viewer element for the GPUI editor (plan 7.2):
//! the Phase 5 viewer that owns its viewport, computes the
//! visible page range, paints visible pages and its
//! scrollbar, and resolves scroll geometry per frame.
//! Hitboxes and pointer input (#138: pure maths in
//! hit_test.rs, the drag/hover state machine in
//! input.rs, listeners plus per-region hitboxes in
//! the element) cover the regions painted today (page
//! tiles, scrollbar). Manual marquee selection (#143:
//! span conversion in marquee.rs, the drag machine in
//! interaction/manual.rs emitting ManualEvent from
//! ViewerState) routes tile presses while a manual
//! OCR/inpaint mode is synced in; the editor owns the
//! accumulated selections and the element paints the
//! snapshot it is handed (no mirrored copy). Entry,
//! transform-handle, and
//! toolbar hit regions resolve through the same pure
//! maths and resolver once those layers paint
//! (#140); their model updates are #141 (selection
//! snapshot in selection.rs, the move/resize drag
//! machine plus legacy motion maths in
//! interaction/move_resize.rs: live preview quads
//! paint and hit-test mid-drag, one commit per drag
//! end through MoveResizeEvent). Transform handles
//! (#142: the rotate knob and gradient stop squares
//! in handles.rs, the rotate/skew/distort/gradient
//! drag machine plus legacy motion maths in
//! interaction/transform.rs, preview-only with one
//! commit per drag end through TransformEvent).
//! Painting
//! tiers, tile/viewport clipping, placeholders, and
//! inpaint patch compositing live in paint_pages.rs
//! (#139), called from the element paint phase.
//! Transformed overlay text (shaping in prepaint,
//! native glyph painting atop the page/inpaint layers)
//! lives in text.rs with its retained cache in
//! text_cache.rs (#140): placements are built per
//! pane tile in prepaint gated on the pane's
//! show_translated_overlay flag (#144 seam), ride the
//! prepaint state, and their quads feed the #138 hit
//! resolver. Compare mode (#144, compare.rs +
//! mode_pill.rs) splits the element viewport into the
//! legacy original|current panes over the same layout
//! and layers: prepaint builds per-pane tiles from the
//! current CompareConfig and paint filters each pane's
//! layers through compare::paint_pane_tile, so the
//! toggles take effect the next frame with no cached
//! layer set; the ModePill is the RenderOnce View|
//! Compare switch the hosting panel overlays.
//!
//! Ownership follows plan 7.2 and the guide retained vs
//! fresh split (gpui-guide coding-guides.md, element.md):
//!
//! - ViewerElement (element.rs) is a fresh value per
//!   render carrying a rebuilt Rc<Vec<PageView>>
//!   snapshot (metadata plus cloned Arc<RenderImage>
//!   handles from the PageCache; no pixel allocation) and a
//!   cloned handle to the retained state.
//! - ViewerState (state.rs) is the retained Entity holding
//!   the scroll offset, the last measurement, the resolved
//!   scrollbar geometry, and the rem-keyed layout revision.
//!   Pointer hover/press/modifier state (#138) also
//!   lives there, mutated only through the input.rs
//!   transitions the element listeners drive.
//!   Scroll anchoring, reveal, clamping, and rem
//!   invalidation live there over the pure maths in
//!   scroll.rs. The element reads the offset at
//!   request_layout, resolves it against the current frame
//!   geometry in prepaint (measurement resolution, not a
//!   business operation: the element never talks to the
//!   PageCache), and publishes bounds, range, and content
//!   height back. The host panel reacts to the published
//!   range from its own observer path and forwards it to
//!   the cache, so the cache settle/decode windows follow
//!   the real scroll range instead of the static list
//!   whole-list window (#135 seam). A changed publish
//!   schedules one deferred notify (end of the effect
//!   cycle), so a scroll's new range reaches the cache on
//!   the frame after the one that measured it - the
//!   one-frame measurement lag plan 7.4 accepts (#258).

pub mod compare;
pub mod context_menu;
pub mod element;
pub mod handles;
pub mod focus;
pub mod hit_test;
pub mod inline_editor;
pub mod input;
pub mod interaction {
    pub mod manual;
    pub mod move_resize;
    pub mod transform;
}
pub mod manual_banner;
pub mod marquee;
pub mod mode_pill;
pub mod paint_pages;
pub mod patch;
pub mod scroll;
pub mod selection;
pub mod state;
pub mod text;
pub mod text_cache;
pub mod toolbar;

use gpui_kit::{Pixels, px};

pub use compare::CompareConfig;
pub use element::{PageView, ViewerElement};
pub use manual_banner::ManualBanner;
pub use mode_pill::ModePill;
pub use patch::SelectedPatch;
pub use state::ViewerState;

/// Page-column inset on every side, in rem: the p_3 inset
/// the GPUI page list used (#132), expressed in rem so an
/// application zoom re-derives it and the anchor/rem
/// resolution in state.rs sees the new content height.
/// At the legacy 16px rem this is the 12px the skeleton
/// pinned; at the settings-default 12px rem it is 9px,
/// matching what the p_3 page list actually rendered.
pub const VIEWER_PAGE_PADDING_REM: f32 = 0.75;
/// Vertical spacing between stacked pages, in rem
/// (gap_3 in the page list; see VIEWER_PAGE_PADDING_REM).
pub const VIEWER_PAGE_SPACING_REM: f32 = 0.75;

/// Resolved page padding at the current rem size.
pub fn viewer_page_padding(rem_size: Pixels) -> Pixels {
    px(VIEWER_PAGE_PADDING_REM * f32::from(rem_size))
}

/// Resolved inter-page spacing at the current rem size.
pub fn viewer_page_spacing(rem_size: Pixels) -> Pixels {
    px(VIEWER_PAGE_SPACING_REM * f32::from(rem_size))
}

