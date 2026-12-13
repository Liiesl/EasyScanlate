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
//! taken out on close), whose open/commit/cancel
//! contract the overlay reuses verbatim (seed selected
//! all, Enter/PressEnter/blur commit through
//! ProjectModel exactly once, Escape cancels, focus
//! restores to the owning panel handle on every close
//! path). This module owns only the pure rect, the
//! overlay element, and its selector.
//!
//! IME composition is the kit TextareaState native
//! path: the overlay is a plain Textarea over that
//! retained state (the same state type the panel
//! editor uses), so platform IME preedit/commit is
//! handled by gpui-kit's input stack, never by
//! application key handling. Enter submits through
//! submit_on_enter (PressEnter) exactly like the
//! panel session.

use std::rc::Rc;

use easyscanlate_model::EntryId;
use gpui_kit::InteractiveElement as _;
use gpui_kit::IntoElement as _;
use gpui_kit::ParentElement as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{
    AnyElement, App, Bounds, Entity, KeyDownEvent, MouseButton, Pixels, Styled as _, Window, div,
    point, size,
};

use super::compare::{CompareConfig, PaneKind};
use super::element::{PageView, layout_tiles};
use super::hit_test::resolve_entry_region;

/// Stable debug selector for the inline overlay editor
/// of an entry, derived from its EntryId like the panel
/// edit selector: the same entry keeps the same
/// selector across frames, scrolls, and resizes.
pub fn inline_editor_selector(entry: EntryId) -> String {
    format!("viewer-inline-editor-{}", entry.0)
}

/// Compute the window-space editing rect for entry in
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
pub fn editing_rect(
    pages: &[PageView],
    viewport_bounds: Option<Bounds<Pixels>>,
    scroll_offset_y: Pixels,
    compare: CompareConfig,
    entry: EntryId,
) -> Option<Bounds<Pixels>> {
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
        return resolve_entry_region(page_index, entry, data.quad, tile, page.width)
            .map(|region| region.bounds);
    }
    None
}

/// The floating overlay editor element: an absolutely
/// placed box at rect (panel-local coordinates, the
/// hosting panel converts the window-space rect from
/// editing_rect by its measured origin) holding the
/// retained TextareaState at the rect size.
///
/// Keydowns route to the owner (Enter commits, Escape
/// cancels via the session close paths) and stop
/// propagation so caret keys never reach the viewer or
/// editor command handlers; mouse presses inside the
/// box stop propagation too (caret placement belongs
/// to the session, never to a viewer press or a
/// click-away blur commit from the element below).
/// The theme background and brand-accent border keep
/// the box legible over arbitrary page art (legacy
/// parity: edit.rs's 2px accent() border, the semantic
/// `primary` role, not the `accent` hover wash).
pub fn render_overlay(
    state: Entity<TextareaState>,
    entry: EntryId,
    rect: Bounds<Pixels>,
    on_key_down: Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let selector = inline_editor_selector(entry);
    div()
        .id(("viewer-inline-editor", entry.0))
        .debug_selector(move || selector.clone())
        .absolute()
        .left(rect.origin.x)
        .top(rect.origin.y)
        .w(rect.size.width)
        .h(rect.size.height)
        .bg(theme.background)
        .border_2()
        .border_color(theme.primary)
        .on_key_down(move |event, window, cx| {
            on_key_down(event, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation();
        })
        .child(Textarea::new(&state).small().w(rect.size.width).h(rect.size.height))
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
        let pages = vec![
            page(0, vec![entry_data(1)]),
            page(1, vec![entry_data(2)]),
        ];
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
            editing_rect(
                &pages,
                None,
                px(0.0),
                CompareConfig::default(),
                EntryId(1),
            ),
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
        assert!(approx(f32::from(resized.origin.x), 41.4), "resized x {resized:?}");
        assert!(approx(f32::from(resized.origin.y), 82.8), "resized y {resized:?}");
        assert!(approx(f32::from(resized.size.width), 207.0), "resized w {resized:?}");
    }

    fn model_with_entry(cx: &mut TestAppContext) -> (Entity<ProjectModel>, EntryId) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let image_id =
            model.update(cx, |model, cx| model.add_image("page.png", 200.0, 800.0, cx));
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
                model.project().display_text_for(id).unwrap_or("").to_string()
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
    /// resize, and Enter commits through the shared
    /// session (model written once, focus restored to
    /// the viewer panel).
    #[gpui_kit::test]
    fn overlay_rect_follows_scroll_and_resize_then_enter_commits(cx: &mut TestAppContext) {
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
        let editor_focused = vcx.update(|window, cx| {
            editor_state.read(cx).focus_handle(cx).is_focused(window)
        });
        assert!(editor_focused, "focus moved into the overlay editor");

        // VW-02: the page is flush at the panel origin and
        // only the 10px scrollbar gutter is reserved.
        let scale = (324.0 - 10.0) / 200.0;
        let expected = bounds(
            20.0 * scale,
            40.0 * scale,
            100.0 * scale,
            40.0 * scale,
        );
        let overlay = vcx
            .debug_bounds(selector(id))
            .expect("overlay editor drawn over the entry");
        // debug_bounds reports device-rounded geometry (the
        // test platform runs at 2x), so positions compare
        // within half a logical pixel.
        let close = |actual: f32, expected: f32| (actual - expected).abs() <= 0.5;
        assert!(
            close(f32::from(overlay.origin.x), f32::from(expected.origin.x)),
            "overlay x {} vs expected {}",
            f32::from(overlay.origin.x),
            f32::from(expected.origin.x)
        );
        assert!(
            close(f32::from(overlay.origin.y), f32::from(expected.origin.y)),
            "overlay y {} vs expected {}",
            f32::from(overlay.origin.y),
            f32::from(expected.origin.y)
        );
        assert!(
            approx(f32::from(overlay.size.width), f32::from(expected.size.width)),
            "overlay w {} vs expected {}",
            f32::from(overlay.size.width),
            f32::from(expected.size.width)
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
            approx(
                f32::from(scrolled.origin.y),
                f32::from(overlay.origin.y) - 50.0
            ),
            "scroll moves the overlay this frame: {} vs {}",
            f32::from(scrolled.origin.y),
            f32::from(overlay.origin.y) - 50.0
        );

        // Resize: the first frame reads the previous
        // measured bounds; by the second frame prepaint
        // has published the new bounds and the rect
        // has settled to the new scale.
        vcx.simulate_resize(size(px(424.0), px(300.0)));
        draw(vcx);
        draw(vcx);
        let settled = vcx.debug_bounds(selector(id)).expect("overlay after resize");
        let settled_scale = (424.0 - 10.0) / 200.0;
        assert!(
            approx(
                f32::from(settled.size.width),
                100.0 * settled_scale
            ),
            "rect settled to new width after resize: {} vs {}",
            f32::from(settled.size.width),
            100.0 * settled_scale
        );
        assert!(
            !approx(f32::from(settled.size.width), f32::from(overlay.size.width)),
            "width actually changed with the resize"
        );

        // Enter commits through the shared session.
        vcx.update(|window, cx| {
            editor_state.update(cx, |state, cx| {
                state.set_value("alpha edited".to_string(), window, cx);
            });
        });
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        draw(vcx);

        assert_eq!(display_text(vcx, &model, id), "alpha edited", "Enter committed");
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
    /// subscription (plan 7.4), and Escape cancels
    /// without touching the model, restoring focus to
    /// the viewer panel.
    #[gpui_kit::test]
    fn double_click_opens_and_escape_cancels(cx: &mut TestAppContext) {
        let (model, id) = model_with_entry(cx);
        cx.update(init_app);
        let (editor, mut vcx) = cx.add_window_view(|window, cx| {
            crate::features::project::editor_view::ProjectEditor::new(window, model.clone(), cx)
        });
        draw(vcx);
        draw(vcx);

        let viewer_panel =
            vcx.update(|_window, cx| editor.update(cx, |editor, _cx| editor.viewer_panel().clone()));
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

        assert_eq!(display_text(vcx, &model, id), "alpha", "Escape left the model untouched");
        assert_eq!(editing(vcx, &viewer_panel), None, "session closed on cancel");
        let panel_focused = vcx.update(|window, cx| {
            viewer_panel.update(cx, |panel, cx| panel.focus_handle(cx).is_focused(window))
        });
        assert!(panel_focused, "focus restored to the viewer panel");
    }
}
