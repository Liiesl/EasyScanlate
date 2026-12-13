//! Viewer inline overlay editor (issue #145, plan 7.4 and
//! 8.3): the floating TextareaState session over a
//! double-clicked entry, positioned by a rect computed
//! in render.
//!
//! Render-computed rect (plan 7.4, the frame-order
//! constraint): GPUI runs render, then layout, then
//! prepaint, then paint, so a parent render cannot
//! consume a rect produced by the child element
//! prepaint in the same frame. editing_rect therefore
//! recomputes the entry rect on every ViewerPanel
//! render from retained, already-current inputs only:
//! the fresh PageView snapshot, ViewerState scroll
//! offset (mutated in event handlers, hence current
//! before render), and the last measured viewport
//! bounds ViewerState published from prepaint
//! (sanctioned measurement, plan 7.2). No rect is ever
//! stored: a stored rect would go stale on the first
//! scroll, drag, or zoom frame. The one accepted lag
//! is window resize: the first frame after a resize
//! still reads the previous measured bounds, prepaint
//! publishes the new bounds that frame, and the rect
//! self-corrects on the next render (the legacy Iced
//! viewer had the equivalent one-message lag).
//!
//! The maths is the pure hit-test seam (#138): tile
//! spans come from the element layout_tiles choke
//! point (the same stacking prepaint paints), the
//! entry region from hit_test resolve_entry_region
//! (the same ordered-quad bounds the #140 text
//! placements are built from in prepaint), so the
//! editor rect and the painted entry can never drift
//! apart geometrically. The placement itself is not
//! read: build_placement returns None for the entry
//! being edited (hide_text, so the floating editor
//! owns the box), and a prepaint placement would be
//! one frame stale by construction.
//!
//! Session lifecycle is not reimplemented here: the
//! panel holds the shared edit_session PanelEditSession
//! (#131, one session per surface, created on open,
//! taken out on close), whose open/commit contract the
//! overlay reuses verbatim (seed selected all; Enter
//! inserts a newline; Ctrl+Enter / secondary PressEnter,
//! Escape, or blur commit through ProjectModel exactly
//! once; focus restores to the owning panel handle on
//! every close path). This module owns only the pure
//! rect, the overlay element, and its selector.
//!
//! IME composition is the kit TextareaState native
//! path: the overlay is a plain Textarea over that
//! retained state (the same state type the panel
//! editor uses), so platform IME preedit/commit is
//! handled by gpui-kit's input stack, never by
//! application key handling. The session leaves
//! submit_on_enter off, so Enter edits like Iced; a
//! secondary PressEnter (Ctrl+Enter) is the submit
//! gesture, exactly like the panel session.

use std::rc::Rc;

use easyscanlate_model::{EntryId, apply_caps};
use gpui_kit::InteractiveElement as _;
use gpui_kit::IntoElement as _;
use gpui_kit::ParentElement as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{
    AnyElement, App, Bounds, Entity, Hsla, KeyDownEvent, MouseButton, Pixels, Styled as _, Window,
    div, point, px, size,
};

use super::compare::{CompareConfig, PaneKind};
use super::element::{PageView, layout_tiles};
use super::hit_test::resolve_entry_region;
use super::text::{EntryTextData, gpui_font_for, shape_entry_text};
use super::text_cache::TextCache;
use crate::shell::theme::hsla;

/// Stable debug selector for the inline overlay editor
/// of an entry, derived from its EntryId like the panel
/// edit selector: the same entry keeps the same
/// selector across frames, scrolls, and resizes.
pub fn inline_editor_selector(entry: EntryId) -> String {
    format!("viewer-inline-editor-{}", entry.0)
}

/// One render-current editing frame: the entry's
/// window-space rect (the AABB of its ordered quad, the
/// same source the hit test and text placement use) and
/// the tile scale that maps image px to window px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditingFrame {
    pub rect: Bounds<Pixels>,
    /// Tile scale (tile width / source width).
    pub scale: f32,
}

/// Compute the window-space editing frame for entry in
/// render (plan 7.4): the axis-aligned bounds of the
/// entry ordered quad at the current tile geometry.
///
/// Inputs are render-current only (see the module
/// doc): the per-frame page snapshot, the last
/// measured viewport bounds (None before the first
/// prepaint, which yields None so the overlay simply
/// waits one frame), the retained scroll offset, and
/// the compare presentation (the editor lives in the
/// current pane, right in Compare, mirroring the
/// element measure pane).
///
/// Returns None when there is no measurement yet, the
/// entry is not in the snapshot, or the tile/source
/// geometry is degenerate (the resolve_entry_region
/// rejects). Scroll is frame-accurate because the offset
/// is read this render; only a window resize lags one
/// frame, until prepaint publishes the new bounds.
pub fn editing_frame(
    pages: &[PageView],
    viewport_bounds: Option<Bounds<Pixels>>,
    scroll_offset_y: Pixels,
    compare: CompareConfig,
    entry: EntryId,
) -> Option<EditingFrame> {
    let viewport = viewport_bounds?;
    if f32::from(viewport.size.width) <= 0.0 {
        return None;
    }
    let current = compare
        .panes(viewport)
        .into_iter()
        .find(|pane| pane.kind == PaneKind::Current)?;
    let (spans, _content_height, width) = layout_tiles(pages, current.bounds.size.width);
    for (page_index, page) in pages.iter().enumerate() {
        let Some(data) = page.entries.iter().find(|data| data.id == entry) else {
            continue;
        };
        let span = &spans[page_index];
        let tile = Bounds {
            origin: point(
                current.bounds.origin.x,
                current.bounds.origin.y + span.y - scroll_offset_y,
            ),
            size: size(width, span.height),
        };
        let region = resolve_entry_region(page_index, entry, data.quad, tile, page.width)?;
        return Some(EditingFrame {
            rect: region.bounds,
            scale: f32::from(width) / page.width,
        });
    }
    None
}

/// Back-compat helper: the rect half of `editing_frame`.
pub fn editing_rect(
    pages: &[PageView],
    viewport_bounds: Option<Bounds<Pixels>>,
    scroll_offset_y: Pixels,
    compare: CompareConfig,
    entry: EntryId,
) -> Option<Bounds<Pixels>> {
    editing_frame(pages, viewport_bounds, scroll_offset_y, compare, entry).map(|frame| frame.rect)
}

/// Fitted text metrics for the floating editor, in window
/// px: the font size and line height the canvas text uses
/// (auto fit or fixed style size scaled by the tile
/// scale), and the wrapped block height that sets the
/// editor box (legacy edit.rs fit_font_metrics /
/// measure_text).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorMetrics {
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub content_height: Pixels,
}

/// Fitted editor metrics for the entry's display text in
/// rect. Measured through the same shaping choke point the
/// canvas uses (`shape_entry_text`), so auto size, line
/// height, caps and the wrap width all agree with the
/// painted entry. Fixed sizes are image px in the model,
/// so they scale with the tile exactly like the canvas
/// text (the Iced editor reused the raw image size, which
/// broke WYSIWYG under zoom).
pub fn editor_metrics(
    data: &EntryTextData,
    rect: Bounds<Pixels>,
    scale: f32,
    rem_size: Pixels,
    window: &mut Window,
) -> EditorMetrics {
    let style = &data.style;
    let line_height_rel = style.line_height.clamp(0.5, 3.0);
    let fallback_font = if style.auto_size {
        px(8.0)
    } else {
        px((style.font_size.max(1.0) * scale.max(0.0)).max(8.0))
    };
    if scale.is_finite() && scale > 0.0 {
        // The fit runs in image px (legacy resolution-
        // independent fitting); the rect is the AABB of the
        // entry quad, the same box the Iced editor fitted.
        let box_img = [
            (f32::from(rect.size.width) / scale).max(8.0),
            (f32::from(rect.size.height) / scale).max(1.0),
        ];
        let mut shape = data.clone();
        shape.hide_text = false;
        let mut cache = TextCache::new();
        if let Some(cached) = shape_entry_text(&mut cache, &shape, box_img, scale, rem_size, window)
        {
            // Iced clamps the editor's fitted size to 8px
            // after fitting; keep the same floor and at
            // least one caret row.
            let font_size = cached.font_size.max(px(8.0));
            let line_height = px(f32::from(font_size) * line_height_rel);
            let content_height = cached.total_height.max(line_height);
            return EditorMetrics {
                font_size,
                line_height,
                content_height,
            };
        }
    }
    let line_height = px(f32::from(fallback_font) * line_height_rel);
    EditorMetrics {
        font_size: fallback_font,
        line_height,
        content_height: line_height,
    }
}

/// The floating editor's layout: the visible Iced box,
/// the absolute Textarea element inside it, and where
/// the text viewport is expected to land.
///
/// The box matches Iced edit.rs: the fitted text block
/// plus `pad = (size * 0.2).clamp(4, 8)` on every side
/// and an extra right reserve `(size * 0.12).clamp(2, 5)`
/// for the caret/selection, with the block vertically
/// centred in the entry rect.
///
/// Two kit details are compensated so the editor wraps
/// where the canvas text was fitted:
/// - the component Textarea's Size::XSmall editor
///   padding (4px left/right, 0 top/bottom);
/// - gpui-base's soft-wrap width, which is the element
///   width minus its 10px RIGHT_MARGIN, plus the 0.5
///   image-px slack in the canvas fit (2 window px).
/// The text viewport therefore starts on the entry rect
/// and wraps at `entry width + 2`, which no canvas line
/// can exceed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorLayout {
    /// Visible box including padding (the 2px accent
    /// border is painted over the outer edge, as Iced's
    /// border was painted inside its bounds).
    pub bounds: Bounds<Pixels>,
    /// The Textarea element (absolutely placed inside
    /// bounds; it may extend into the clipped right
    /// padding so its wrap width can reach the entry
    /// rect).
    pub textarea_bounds: Bounds<Pixels>,
    /// Where the text viewport lands: the raw entry rect,
    /// vertically centred when the fitted block is shorter,
    /// plus the wrapping compensation.
    pub text_bounds: Bounds<Pixels>,
}

/// Textarea's XSmall editor padding (Size::input_px):
/// 4px left and right, none vertically.
const TEXTAREA_INTERNAL_PADDING_X: f32 = 4.0;

/// gpui-base TextElement's soft-wrap right margin (10px)
/// plus the canvas fit's 0.5-image-px slack (2 window px
/// at typical zoom), so a line the canvas accepted cannot
/// wrap again inside the editor.
const TEXTAREA_WRAP_COMPENSATION: f32 = 12.0;

pub fn editor_layout(rect: Bounds<Pixels>, metrics: EditorMetrics) -> EditorLayout {
    let font_px = f32::from(metrics.font_size);
    let pad = (font_px * 0.2).clamp(4.0, 8.0);
    let right_extra = (font_px * 0.12).clamp(2.0, 5.0);
    let right_pad = pad + right_extra;
    let content_height = f32::from(metrics.content_height);
    let centre = (f32::from(rect.size.height) - content_height).max(0.0) / 2.0;
    let text_top = f32::from(rect.origin.y) + centre;
    let bounds = Bounds {
        origin: point(px(f32::from(rect.origin.x) - pad), px(text_top - pad)),
        size: size(
            px(f32::from(rect.size.width) + pad + right_pad),
            px(content_height + pad * 2.0),
        ),
    };
    // The textarea's own content is wider than the visible
    // box; the wrapper clips the surplus right padding.
    let textarea_width =
        f32::from(rect.size.width) + TEXTAREA_INTERNAL_PADDING_X * 2.0 + TEXTAREA_WRAP_COMPENSATION;
    EditorLayout {
        bounds,
        textarea_bounds: Bounds {
            origin: point(
                px(f32::from(rect.origin.x) - TEXTAREA_INTERNAL_PADDING_X),
                px(text_top),
            ),
            size: size(px(textarea_width), px(content_height)),
        },
        text_bounds: Bounds {
            origin: point(rect.origin.x, px(text_top)),
            size: size(
                px(f32::from(rect.size.width) + TEXTAREA_WRAP_COMPENSATION),
                px(content_height),
            ),
        },
    }
}

/// The floating overlay editor element: an absolutely
/// placed box at layout.bounds (panel-local coordinates,
/// the hosting panel converts the window-space editing
/// frame by its measured origin) holding the retained
/// TextareaState over the same text viewport the canvas
/// entry occupies.
///
/// Keydowns route to the owner (Escape commits via the
/// session close path; Enter inserts a newline in the
/// textarea) and stop propagation so caret keys never
/// reach the viewer or editor command handlers; mouse
/// presses inside the
/// box stop propagation too (caret placement belongs
/// to the session, never to a viewer press or a
/// click-away blur commit from the element below).
///
/// WYSIWYG (VW-10, legacy edit.rs): the text uses the
/// entry's font, fitted size, line height and colour on
/// the entry's background, and the entry rect is the
/// text wrap width, so the caret sits where the painted
/// glyphs sit. The box keeps Iced's 2px accent border
/// (theme `primary`, not the `accent` hover wash) and
/// fitted padding; the border is a paint-only overlay so
/// it does not consume layout and the text keeps Iced's
/// inset over arbitrary page art.
pub fn render_overlay(
    state: Entity<TextareaState>,
    entry: EntryId,
    data: &EntryTextData,
    rect: Bounds<Pixels>,
    scale: f32,
    window: &mut Window,
    on_key_down: Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>,
    cx: &mut App,
) -> AnyElement {
    let metrics = editor_metrics(data, rect, scale, window.rem_size(), window);
    let layout = editor_layout(rect, metrics);
    let font = gpui_font_for(&data.style, &apply_caps(&data.text, data.style.caps));
    let text_color: Hsla = hsla(data.style.text_color);
    let background: Hsla = hsla(data.style.bg_color);
    let border_color = cx.theme().primary;
    let selector = inline_editor_selector(entry);
    // Absolute placement inside the visible box: the
    // textarea is wider than the box so its own soft-wrap
    // margin cannot narrow the entry's wrap width.
    let textarea_left =
        f32::from(layout.textarea_bounds.origin.x) - f32::from(layout.bounds.origin.x);
    let textarea_top =
        f32::from(layout.textarea_bounds.origin.y) - f32::from(layout.bounds.origin.y);
    let textarea = Textarea::new(&state)
        .xsmall()
        .appearance(false)
        .w_full()
        .h_full()
        .font(font.clone())
        .text_size(metrics.font_size)
        .line_height(metrics.line_height)
        .text_color(text_color);
    div()
        .id(("viewer-inline-editor", entry.0))
        .debug_selector(move || selector.clone())
        .absolute()
        .left(layout.bounds.origin.x)
        .top(layout.bounds.origin.y)
        .w(layout.bounds.size.width)
        .h(layout.bounds.size.height)
        .overflow_hidden()
        .bg(background)
        .font(font)
        .text_size(metrics.font_size)
        .line_height(metrics.line_height)
        .text_color(text_color)
        .on_key_down(move |event, window, cx| {
            on_key_down(event, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .absolute()
                .left(px(textarea_left))
                .top(px(textarea_top))
                .w(layout.textarea_bounds.size.width)
                .h(layout.textarea_bounds.size.height)
                .child(textarea),
        )
        // Paint-only accent border: absolute so it does
        // not consume layout (Iced painted its border
        // inside the box, over the padding).
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .w(layout.bounds.size.width)
                .h(layout.bounds.size.height)
                .border_2()
                .border_color(border_color),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::{EntryId, EntrySource, EntryStyle, NewEntry, Project, Quad};
    use gpui_kit::component::input::TextareaState;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Bounds, Entity, Focusable as _, Modifiers, MouseButton, MouseDownEvent,
        TestAppContext, VisualTestContext, point, px, size,
    };

    use super::{editing_rect, inline_editor_selector};
    use crate::bootstrap::init_app;
    use crate::features::project::editor_view::ViewerPanel;
    use crate::features::project::model::ProjectModel;
    use crate::features::project::viewer::text::EntryTextData;
    use crate::features::project::viewer::{CompareConfig, PageView};

    fn entry_data(id: u64) -> EntryTextData {
        EntryTextData {
            id: EntryId(id),
            text: "alpha".to_string(),
            quad: Quad::from_xyxy(20.0, 40.0, 120.0, 80.0),
            style: EntryStyle::default(),
            // Hidden like a live edit: the rect must not
            // depend on a shaped placement existing.
            hide_text: true,
        }
    }

    fn page(id: u64, entries: Vec<EntryTextData>) -> PageView {
        PageView {
            image_id: easyscanlate_model::ImageId(id),
            width: 200.0,
            height: 200.0,
            image: None,
            thumb: None,
            full: None,
            thumb_failed: false,
            inpaint_layers: Vec::new(),
            entries,
        }
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.05
    }

    /// Acceptance (pure): the rect follows the entry
    /// across pages and scrolls frame-accurately (the
    /// offset is read this render), and missing
    /// measurements or entries yield no rect instead
    /// of a stale one.
    #[test]
    fn rect_follows_scroll_and_second_page() {
        let pages = vec![page(0, vec![entry_data(1)]), page(1, vec![entry_data(2)])];
        let viewport = bounds(0.0, 0.0, 224.0, 300.0);
        // VW-02 flush layout: content width 224 - 10
        // scrollbar gutter = 214, so a 200px page scales
        // by 1.07 and the second tile starts at y 214.
        let rect = editing_rect(
            &pages,
            Some(viewport),
            px(0.0),
            CompareConfig::default(),
            EntryId(2),
        )
        .expect("second-page entry resolves");
        assert!(approx(f32::from(rect.origin.x), 21.4), "x {rect:?}");
        assert!(approx(f32::from(rect.origin.y), 256.8), "y {rect:?}");
        assert!(approx(f32::from(rect.size.width), 107.0), "w {rect:?}");
        assert!(approx(f32::from(rect.size.height), 42.8), "h {rect:?}");

        let scrolled = editing_rect(
            &pages,
            Some(viewport),
            px(100.0),
            CompareConfig::default(),
            EntryId(2),
        )
        .expect("scrolled entry resolves");
        assert!(
            approx(f32::from(scrolled.origin.y), 156.8),
            "scroll shifts the rect this render: {scrolled:?}"
        );

        assert_eq!(
            editing_rect(
                &pages,
                Some(viewport),
                px(0.0),
                CompareConfig::default(),
                EntryId(99),
            ),
            None,
            "unknown entry has no rect"
        );
        assert_eq!(
            editing_rect(&pages, None, px(0.0), CompareConfig::default(), EntryId(1),),
            None,
            "no measurement yet has no rect (overlay waits a frame)"
        );
    }

    /// Acceptance (pure): the rect comes from the
    /// current (right) pane in Compare and re-derives
    /// from new bounds after a resize (the render-side
    /// half of the one-frame settle: once prepaint
    /// publishes the new bounds, the next render rect
    /// uses them).
    #[test]
    fn rect_uses_current_pane_and_new_bounds() {
        let pages = vec![page(0, vec![entry_data(1)])];
        let viewport = bounds(10.0, 20.0, 224.0, 300.0);
        let mut compare = CompareConfig::default();
        compare.mode = crate::features::project::commands::EditorViewMode::Compare;
        let rect = editing_rect(&pages, Some(viewport), px(0.0), compare, EntryId(1))
            .expect("compare entry resolves");
        // Right pane origin x 123, width 111, content
        // 101 after the scrollbar gutter at scale 0.505:
        // x 123+10.1, y 20+20.2 (pages flush at 0).
        assert!(approx(f32::from(rect.origin.x), 133.1), "pane x {rect:?}");
        assert!(approx(f32::from(rect.origin.y), 40.2), "y {rect:?}");
        assert!(approx(f32::from(rect.size.width), 50.5), "w {rect:?}");

        // Resize: new measured bounds (424 wide) give
        // content 414 at scale 2.07.
        let resized = editing_rect(
            &pages,
            Some(bounds(0.0, 0.0, 424.0, 300.0)),
            px(0.0),
            CompareConfig::default(),
            EntryId(1),
        )
        .expect("resized entry resolves");
        assert!(
            approx(f32::from(resized.origin.x), 41.4),
            "resized x {resized:?}"
        );
        assert!(
            approx(f32::from(resized.origin.y), 82.8),
            "resized y {resized:?}"
        );
        assert!(
            approx(f32::from(resized.size.width), 207.0),
            "resized w {resized:?}"
        );
    }

    /// Acceptance (pure, VW-10): Iced editor box
    /// geometry: pad = (size * 0.2).clamp(4, 8), the
    /// extra right reserve (size * 0.12).clamp(2, 5),
    /// the fitted block centred in the entry rect, and
    /// the text viewport exactly on the entry rect once
    /// the textarea's own 4px horizontal padding is
    /// compensated.
    #[test]
    fn editor_layout_matches_iced_padding_and_centring() {
        let rect = bounds(100.0, 50.0, 200.0, 80.0);
        let layout = super::editor_layout(
            rect,
            super::EditorMetrics {
                font_size: px(20.0),
                line_height: px(24.0),
                content_height: px(72.0),
            },
        );
        assert!(approx(f32::from(layout.bounds.origin.x), 96.0));
        assert!(approx(f32::from(layout.bounds.origin.y), 50.0));
        assert!(approx(f32::from(layout.bounds.size.width), 210.4));
        assert!(approx(f32::from(layout.bounds.size.height), 80.0));
        // Textarea element: 4px editor padding left/right
        // plus the 10px wrap margin and 2px fit slack.
        let area = layout.textarea_bounds;
        assert!(approx(f32::from(area.origin.x), 96.0));
        assert!(approx(f32::from(area.origin.y), 54.0));
        assert!(approx(f32::from(area.size.width), 220.0));
        assert!(approx(f32::from(area.size.height), 72.0));
        let text = layout.text_bounds;
        assert!(approx(f32::from(text.origin.x), 100.0));
        assert!(approx(f32::from(text.origin.y), 54.0));
        assert!(approx(f32::from(text.size.width), 212.0));
        assert!(approx(f32::from(text.size.height), 72.0));

        // Large type clamps the padding at 8 and the
        // right reserve at 4.8; a full-height block sits
        // flush at the entry top.
        let large = super::editor_layout(
            rect,
            super::EditorMetrics {
                font_size: px(40.0),
                line_height: px(48.0),
                content_height: px(80.0),
            },
        );
        assert!(approx(f32::from(large.bounds.origin.x), 92.0));
        assert!(approx(f32::from(large.bounds.origin.y), 42.0));
        assert!(approx(f32::from(large.bounds.size.width), 220.8));
        assert!(approx(f32::from(large.bounds.size.height), 96.0));
        assert!(approx(f32::from(large.textarea_bounds.origin.x), 96.0));
        assert!(approx(f32::from(large.textarea_bounds.origin.y), 50.0));
        assert!(approx(f32::from(large.text_bounds.origin.y), 50.0));
    }

    fn model_with_entry(cx: &mut TestAppContext) -> (Entity<ProjectModel>, EntryId) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id = model.update(cx, |model, cx| {
            model.add_image("page.png", 200.0, 800.0, cx)
        });
        let ids = model
            .update(cx, |model, cx| {
                model.append_ocr_for_image(
                    image_id,
                    vec![NewEntry {
                        source: EntrySource::AutoOcr,
                        text: "alpha".to_string(),
                        score: 0.9,
                        quad: Quad::from_xyxy(20.0, 40.0, 120.0, 80.0),
                    }],
                    cx,
                )
            })
            .expect("non-empty entry batch");
        (model, ids[0])
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    // Post-mount helpers drive entities through the
    // VisualTestContext: add_window_view ties it to the
    // TestAppContext borrow, so the TestAppContext handle
    // cannot be mutated again while the window is live
    // (the element/editor test shadow pattern).
    fn viewer_state_of(
        vcx: &mut VisualTestContext,
        panel: &Entity<ViewerPanel>,
    ) -> Entity<crate::features::project::viewer::ViewerState> {
        vcx.update(|_window, cx| panel.update(cx, |panel, _cx| panel.viewer_state().clone()))
    }

    fn editing(vcx: &mut VisualTestContext, panel: &Entity<ViewerPanel>) -> Option<EntryId> {
        vcx.update(|_window, cx| panel.update(cx, |panel, _cx| panel.editing_entry()))
    }

    fn edit_state(
        vcx: &mut VisualTestContext,
        panel: &Entity<ViewerPanel>,
    ) -> Entity<TextareaState> {
        vcx.update(|_window, cx| panel.update(cx, |panel, _cx| panel.edit_state()))
            .expect("overlay session open")
    }

    fn display_text(
        vcx: &mut VisualTestContext,
        model: &Entity<ProjectModel>,
        id: EntryId,
    ) -> String {
        vcx.update(|_window, cx| {
            model.update(cx, |model, _cx| {
                model
                    .project()
                    .display_text_for(id)
                    .unwrap_or("")
                    .to_string()
            })
        })
    }

    fn selector(id: EntryId) -> &'static str {
        Box::leak(inline_editor_selector(id).into_boxed_str())
    }

    /// Acceptance (visual, issue scope): the overlay
    /// opens over the correct entry, its rect follows
    /// a scroll in the same frame, settles to the new
    /// geometry by the second frame after a window
    /// resize, plain Enter inserts a newline without
    /// committing, and Ctrl+Enter commits through the
    /// shared session (model written once, focus restored
    /// to the viewer panel; VW-11 / Iced edit.rs key
    /// semantics).
    #[gpui_kit::test]
    fn overlay_rect_follows_scroll_and_resize_then_ctrl_enter_commits(cx: &mut TestAppContext) {
        let (model, id) = model_with_entry(cx);
        cx.update(init_app);
        let (panel, mut vcx) =
            cx.add_window_view(|_window, cx| ViewerPanel::new(model.clone(), cx));
        vcx.simulate_resize(size(px(324.0), px(300.0)));
        draw(vcx);
        draw(vcx);

        let state = viewer_state_of(vcx, &panel);
        let measured = state.read_with(vcx, |state, _cx| state.viewport_bounds());
        assert!(measured.is_some(), "prepaint published viewport bounds");

        vcx.update(|window, cx| {
            panel.update(cx, |this, cx| this.start_inline_edit(id, window, cx));
        });
        draw(vcx);

        assert_eq!(editing(vcx, &panel), Some(id), "overlay session open");
        let editor_state = edit_state(vcx, &panel);
        let editor_focused =
            vcx.update(|window, cx| editor_state.read(cx).focus_handle(cx).is_focused(window));
        assert!(editor_focused, "focus moved into the overlay editor");

        // VW-02: the page is flush at the panel origin and
        // only the 10px scrollbar gutter is reserved.
        let scale = (324.0 - 10.0) / 200.0;
        let entry_rect = bounds(20.0 * scale, 40.0 * scale, 100.0 * scale, 40.0 * scale);
        // VW-10: the floating editor is a styled box, not
        // a stock Textarea: the fitted text sits on the
        // entry rect inside Iced's padding and border.
        // Use the same resolved snapshot inputs the panel
        // feeds the overlay (display text, style, quad).
        let text = display_text(vcx, &model, id);
        let (style, quad) = vcx.update(|_window, cx| {
            model.update(cx, |model, _cx| {
                let project = model.project();
                let entry = project.entry(id).expect("entry exists");
                (project.entry_style(id), project.view_quad(entry))
            })
        });
        let data = EntryTextData {
            id,
            text,
            quad,
            style,
            hide_text: false,
        };
        let (metrics, layout) = vcx.update(|window, _cx| {
            let rem_size = window.rem_size();
            let metrics = super::editor_metrics(&data, entry_rect, scale, rem_size, window);
            (metrics, super::editor_layout(entry_rect, metrics))
        });
        let overlay = vcx
            .debug_bounds(selector(id))
            .expect("overlay editor drawn over the entry");
        // Layout bounds are device-rounded at each nesting
        // level (the test platform runs at 2x), so compare
        // within a logical pixel.
        let close = |actual: f32, expected: f32| (actual - expected).abs() <= 1.0;
        assert!(
            close(
                f32::from(overlay.origin.x),
                f32::from(layout.bounds.origin.x)
            ),
            "overlay x {} vs expected {}",
            f32::from(overlay.origin.x),
            f32::from(layout.bounds.origin.x)
        );
        assert!(
            close(
                f32::from(overlay.origin.y),
                f32::from(layout.bounds.origin.y)
            ),
            "overlay y {} vs expected {}",
            f32::from(overlay.origin.y),
            f32::from(layout.bounds.origin.y)
        );
        assert!(
            close(
                f32::from(overlay.size.width),
                f32::from(layout.bounds.size.width)
            ),
            "overlay w {} vs expected {}",
            f32::from(overlay.size.width),
            f32::from(layout.bounds.size.width)
        );
        assert!(
            close(
                f32::from(overlay.size.height),
                f32::from(layout.bounds.size.height)
            ),
            "overlay h {} vs expected {}",
            f32::from(overlay.size.height),
            f32::from(layout.bounds.size.height)
        );
        // The text viewport lands exactly on the entry
        // rect (the canvas text's wrap box and origin),
        // at the entry's fitted line height. The extra
        // frame lets the textarea's auto-grow settle to
        // the now-known wrap width.
        draw(vcx);
        draw(vcx);
        let text_box = editor_state
            .read_with(vcx, |state, _cx| state.text_bounds())
            .expect("editor text laid out");
        assert!(
            close(
                f32::from(text_box.origin.x),
                f32::from(layout.text_bounds.origin.x)
            ),
            "text x {} vs entry {}",
            f32::from(text_box.origin.x),
            f32::from(layout.text_bounds.origin.x)
        );
        assert!(
            close(
                f32::from(text_box.origin.y),
                f32::from(layout.text_bounds.origin.y)
            ),
            "text y {} vs entry {}",
            f32::from(text_box.origin.y),
            f32::from(layout.text_bounds.origin.y)
        );
        assert!(
            close(
                f32::from(text_box.size.width),
                f32::from(layout.text_bounds.size.width)
            ),
            "text viewport keeps the entry wrap width: {} vs {}",
            f32::from(text_box.size.width),
            f32::from(layout.text_bounds.size.width)
        );
        assert!(
            close(
                f32::from(text_box.size.height),
                f32::from(layout.text_bounds.size.height)
            ),
            "text block height {} vs fitted {}",
            f32::from(text_box.size.height),
            f32::from(layout.text_bounds.size.height)
        );
        let editor_line_height = editor_state
            .read_with(vcx, |state, _cx| state.line_height())
            .expect("editor line height laid out");
        assert!(
            close(
                f32::from(editor_line_height),
                f32::from(metrics.line_height)
            ),
            "textarea line height {} vs entry {}",
            f32::from(editor_line_height),
            f32::from(metrics.line_height)
        );

        // Scroll: the retained offset changes in the
        // event handler, so the very next render rect
        // shifts by the full delta (no stale rect).
        vcx.update(|_window, cx| {
            state.update(cx, |state, cx| state.set_scroll_offset_y(px(50.0), cx));
        });
        draw(vcx);
        let scrolled = vcx.debug_bounds(selector(id)).expect("overlay still drawn");
        assert!(
            close(
                f32::from(scrolled.origin.y),
                f32::from(layout.bounds.origin.y) - 50.0
            ),
            "scroll moves the overlay this frame: {} vs {}",
            f32::from(scrolled.origin.y),
            f32::from(layout.bounds.origin.y) - 50.0
        );
        let scrolled_text = editor_state
            .read_with(vcx, |state, _cx| state.text_bounds())
            .expect("editor text follows scroll");
        assert!(
            close(
                f32::from(scrolled_text.origin.y),
                f32::from(layout.text_bounds.origin.y) - 50.0
            ),
            "scroll keeps the text on the entry: {} vs {}",
            f32::from(scrolled_text.origin.y),
            f32::from(layout.text_bounds.origin.y) - 50.0
        );

        // Resize: the first frame reads the previous
        // measured bounds; by the second frame prepaint
        // has published the new bounds and the rect
        // has settled to the new scale.
        vcx.simulate_resize(size(px(424.0), px(300.0)));
        draw(vcx);
        draw(vcx);
        let settled = vcx
            .debug_bounds(selector(id))
            .expect("overlay after resize");
        let settled_scale = (424.0 - 10.0) / 200.0;
        let settled_rect = bounds(
            20.0 * settled_scale,
            40.0 * settled_scale,
            100.0 * settled_scale,
            40.0 * settled_scale,
        );
        let settled_layout = vcx.update(|window, _cx| {
            let rem_size = window.rem_size();
            let metrics =
                super::editor_metrics(&data, settled_rect, settled_scale, rem_size, window);
            super::editor_layout(settled_rect, metrics)
        });
        assert!(
            close(
                f32::from(settled.size.width),
                f32::from(settled_layout.bounds.size.width)
            ),
            "box settled to the fitted width after resize: {} vs {}",
            f32::from(settled.size.width),
            f32::from(settled_layout.bounds.size.width)
        );
        assert!(
            !approx(f32::from(settled.size.width), f32::from(overlay.size.width)),
            "width actually changed with the resize"
        );
        let settled_text = editor_state
            .read_with(vcx, |state, _cx| state.text_bounds())
            .expect("editor text after resize");
        assert!(
            close(
                f32::from(settled_text.size.width),
                f32::from(settled_layout.text_bounds.size.width)
            ),
            "text keeps the entry wrap width after resize: {} vs {}",
            f32::from(settled_text.size.width),
            f32::from(settled_layout.text_bounds.size.width)
        );

        // Enter edits: the Iced binding inserts a newline
        // and leaves the session open (VW-11).
        vcx.update(|window, cx| {
            editor_state.update(cx, |state, cx| {
                state.set_value("alpha edited".to_string(), window, cx);
            });
        });
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        draw(vcx);

        assert_eq!(
            editing(vcx, &panel),
            Some(id),
            "plain Enter kept the session open"
        );
        assert_eq!(
            display_text(vcx, &model, id),
            "alpha",
            "plain Enter did not commit"
        );
        let draft = editor_state.read_with(vcx, |state, _cx| state.value().to_string());
        assert!(
            draft.contains('\n'),
            "plain Enter inserted a newline: {draft:?}"
        );

        // Ctrl+Enter (secondary PressEnter) commits through
        // the shared session, exactly like Iced.
        vcx.update(|window, cx| {
            editor_state.update(cx, |state, cx| {
                state.set_value("alpha edited".to_string(), window, cx);
            });
        });
        vcx.simulate_keystrokes("ctrl-enter");
        vcx.run_until_parked();
        draw(vcx);

        assert_eq!(
            display_text(vcx, &model, id),
            "alpha edited",
            "Ctrl+Enter committed"
        );
        assert_eq!(editing(vcx, &panel), None, "session closed on commit");
        let panel_focused = vcx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.focus_handle(cx).is_focused(window))
        });
        assert!(panel_focused, "focus restored to the viewer panel");
    }

    /// Acceptance (visual, VW-08): a real entry double-click
    /// (the platform reports click_count 2 on the second
    /// press; entry presses go through the move/resize
    /// machine, whose click outcome carries the count)
    /// opens the overlay through the ProjectEditor
    /// subscription (plan 7.4), and Escape commits the
    /// draft (Iced edit.rs binds Escape to submit),
    /// restoring focus to the viewer panel.
    #[gpui_kit::test]
    fn double_click_opens_and_escape_commits(cx: &mut TestAppContext) {
        let (model, id) = model_with_entry(cx);
        cx.update(init_app);
        let (editor, mut vcx) = cx.add_window_view(|window, cx| {
            crate::features::project::editor_view::ProjectEditor::new(window, model.clone(), cx)
        });
        draw(vcx);
        draw(vcx);

        let viewer_panel = vcx
            .update(|_window, cx| editor.update(cx, |editor, _cx| editor.viewer_panel().clone()));
        let viewer_state = viewer_state_of(vcx, &viewer_panel);
        let viewport = viewer_state
            .read_with(vcx, |state, _cx| state.viewport_bounds())
            .expect("prepaint published viewport bounds");
        // The entry quad is 20..120 x 40..80 on the 200px
        // page; VW-02 flush layout maps it through content
        // width (viewport minus the 10px scrollbar gutter).
        let scale = (f32::from(viewport.size.width) - 10.0) / 200.0;
        let centre = point(
            viewport.origin.x + px(70.0 * scale),
            viewport.origin.y + px(60.0 * scale),
        );

        // First press: a normal single click selects but
        // must not open the editor.
        vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
        draw(vcx);
        assert_eq!(
            editing(vcx, &viewer_panel),
            None,
            "a single click only selects"
        );

        // Second press: the platform reports click_count 2
        // and the move/resize click outcome forwards it to
        // the editor's inline-edit subscriber.
        vcx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: centre,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        vcx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
        draw(vcx);
        draw(vcx);

        assert_eq!(
            editing(vcx, &viewer_panel),
            Some(id),
            "double-click opened the overlay session"
        );
        assert!(
            vcx.debug_bounds(selector(id)).is_some(),
            "overlay editor drawn"
        );

        let state = edit_state(vcx, &viewer_panel);
        vcx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_value("discard me".to_string(), window, cx);
            });
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        draw(vcx);

        assert_eq!(
            display_text(vcx, &model, id),
            "discard me",
            "Escape committed the draft"
        );
        assert_eq!(
            editing(vcx, &viewer_panel),
            None,
            "session closed on commit"
        );
        let panel_focused = vcx.update(|window, cx| {
            viewer_panel.update(cx, |panel, cx| panel.focus_handle(cx).is_focused(window))
        });
        assert!(panel_focused, "focus restored to the viewer panel");
    }
}
