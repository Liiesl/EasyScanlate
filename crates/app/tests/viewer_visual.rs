#![allow(dead_code)]

//! Viewer visual / interaction / zoom gate (issue #147, plan
//! sections 13.1 and 15): the consolidated suite over the merged
//! Phase 5 viewer surface (viewer/{element,state,scroll,
//! hit_test,paint_pages,text,text_cache,compare,mode_pill,
//! inline_editor,focus,toolbar,context_menu,handles,
//! interaction/*}.rs).
//!
//! Seam: src/lib.rs exposes the binary's module tree as a
//! library target (additive pub visibility in the viewer
//! subtree only; see lib.rs). This integration crate links
//! that lib built without cfg(test), so the modules' inner
//! unit suites run exactly once in the bin harness, as on
//! main, and the tests below target only the gaps they do
//! not cover:
//! the 14/18/24 px zoom matrix (flush layout, scroll anchor +
//! layout revision, shaping-cache invalidation, editor rect),
//! cross-feature mounted sequences (reveal-then-click on a later
//! page, move-drag preview stability across a mid-drag scroll,
//! marquee geometry when a manual mode forces View out of a
//! stored Compare), and light/dark screenshot determinism.
//!
//! CI-only verification (issue rule): never run cargo locally.


use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{EntryId, EntryStyle, ImageId, Quad};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Bounds, Pixels, point, px, size};

use easyscanlate_gpui::bootstrap::init_app;
use easyscanlate_gpui::features::project::commands::EditorViewMode;
use easyscanlate_gpui::features::project::toolbar::ManualToolMode;
use easyscanlate_gpui::features::project::viewer::ManualBanner;
use easyscanlate_gpui::features::project::viewer::compare::CompareConfig;
use easyscanlate_gpui::features::project::viewer::element::{PageView, ViewerElement, layout_tiles};
use easyscanlate_gpui::features::project::viewer::inline_editor::editing_rect;
use easyscanlate_gpui::features::project::viewer::interaction::manual::ManualEvent;
use easyscanlate_gpui::features::project::viewer::interaction::move_resize::MoveResizeEvent;
use easyscanlate_gpui::features::project::viewer::marquee::{ManualSpan, PageRect};
use easyscanlate_gpui::features::project::viewer::scroll;
use easyscanlate_gpui::features::project::viewer::state::ViewerState;
use easyscanlate_gpui::features::project::viewer::text::{EntryTextData, shape_entry_text};
use easyscanlate_gpui::features::project::viewer::text_cache::TextCache;

/// The three base sizes from the issue zoom matrix (settings
/// ui_font_size values, which become the window rem size).
const ZOOM_REMS: [f32; 3] = [14.0, 18.0, 24.0];

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

fn approx(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= 0.05
}

fn blank_page(id: u64, width: f32, height: f32) -> PageView {
    PageView {
        image_id: ImageId(id),
        width,
        height,
        image: None,
        thumb: None,
        full: None,
        thumb_failed: false,
        inpaint_layers: Vec::new(),
        entries: Vec::new(),
    }
}

fn entry_data(id: u64, quad: Quad) -> EntryTextData {
    EntryTextData {
        id: EntryId(id),
        text: "alpha".to_string(),
        quad,
        style: EntryStyle::default(),
        hide_text: false,
    }
}

/// Acceptance (zoom matrix, VW-02): zoom never reintroduces
/// page insets or inter-page gaps. The content width is the
/// 124 px viewport minus the fixed 10 px scrollbar gutter at
/// every base size, the first page sits at y 0, and pages
/// stack flush.
#[test]
fn zoom_matrix_flush_pages_and_scrollbar_gutter() {
    for rem in ZOOM_REMS {
        let pages = vec![blank_page(0, 100.0, 100.0)];
        let (spans, _height, width) = layout_tiles(&pages, px(124.0));
        assert!(
            approx(f32::from(width), 114.0),
            "content width at rem {rem}: {width:?}"
        );
        assert_eq!(spans[0].y, px(0.0), "first page flush at rem {rem}");
    }
}

/// Acceptance (zoom matrix, VW-02): stacked tile geometry is
/// rem-independent because pages fill the 114 px column
/// flush: 100x100 pages are 114 px tall, each starts where
/// the previous one ended, and the content height is the sum.
#[test]
fn zoom_matrix_layout_tiles() {
    let pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 100.0, 100.0)).collect();
    for rem in ZOOM_REMS {
        let (spans, height, width) = layout_tiles(&pages, px(124.0));
        assert!(approx(f32::from(width), 114.0), "rem {rem} width {width:?}");
        assert_eq!(spans.len(), 3);
        for (index, span) in spans.iter().enumerate() {
            let want_y = index as f32 * 114.0;
            assert!(
                approx(f32::from(span.y), want_y),
                "rem {rem} span {index} y {:?} vs {want_y}",
                span.y
            );
            assert!(
                approx(f32::from(span.height), 114.0),
                "rem {rem} span {index} height {:?}",
                span.height
            );
        }
        assert!(
            approx(f32::from(height), 342.0),
            "rem {rem} content height {height:?}"
        );
    }
}

/// Acceptance (VW-02 visual gate): pages stack flush at the
/// leading edge with no inter-page gap, reserving only the
/// legacy 10 px scrollbar gutter (8 px track + 2 px margin).
/// In Compare the pair gap is therefore the legacy 12 px
/// (left pane gutter + 2 px row gap), not an extra
/// 2 x 0.75 rem inset. A mounted marquee pressed 2 px inside
/// the page's leading edge selects there, proving the page
/// actually starts at the viewport edge.
#[gpui_kit::test]
fn pages_stack_flush_with_scrollbar_gutter(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::scroll::{SCROLLBAR_MARGIN, SCROLLBAR_WIDTH};
    use gpui_kit::{Modifiers, MouseButton, point};

    let gutter = SCROLLBAR_WIDTH + SCROLLBAR_MARGIN;
    let pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 100.0, 100.0)).collect();
    for viewport_width in [124.0_f32, 412.0, 800.0] {
        let (spans, content, width) = layout_tiles(&pages, px(viewport_width));
        assert!(
            approx(f32::from(width), viewport_width - gutter),
            "content width {width:?} at viewport {viewport_width}"
        );
        assert_eq!(spans[0].y, px(0.0), "first page flush at the content top");
        for pair in spans.windows(2) {
            assert_eq!(
                pair[1].y,
                pair[0].y + pair[0].height,
                "no inter-page gap at viewport {viewport_width}"
            );
        }
        assert!(
            approx(f32::from(content), f32::from(width) * 3.0),
            "content height is the stacked sum at {viewport_width}"
        );
    }

    // Compare: split over a 320 px viewport, then confirm the
    // pair gap is the left pane's gutter plus the row gap.
    let compare = CompareConfig {
        mode: EditorViewMode::Compare,
        ..CompareConfig::default()
    };
    let panes = compare.panes(bounds(0.0, 0.0, 320.0, 600.0));
    assert_eq!(panes.len(), 2, "compare splits into two panes");
    let left_width = panes[0].bounds.size.width;
    let (_, _, left_content) = layout_tiles(&pages, left_width);
    let left_page_right = panes[0].bounds.origin.x + left_content;
    let pair_gap = panes[1].bounds.origin.x - left_page_right;
    assert!(
        approx(f32::from(pair_gap), 12.0),
        "compare pair gap is gutter + pane gap: {pair_gap:?}"
    );
    for pane in &panes {
        let (_, _, width) = layout_tiles(&pages, pane.bounds.size.width);
        assert!(
            approx(f32::from(width), f32::from(pane.bounds.size.width) - gutter),
            "each pane reserves only the scrollbar gutter"
        );
    }

    // Mounted: a marquee 2 px inside the page's left/top edge
    // captures the drag, so the raster is flush, not inset.
    cx.update(init_app);
    let state = cx.new(|_| ViewerState::new());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = seen.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &ManualEvent, _app| {
            record.borrow_mut().push(event.clone());
        })
    });
    let host_pages = Rc::new(vec![blank_page(0, 100.0, 100.0)]);
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::Ocr,
        compare: CompareConfig::default(),
        selected: None,
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    let content = 124.0 - gutter;
    let scale = content / 100.0;
    let press = point(viewport.origin.x + px(2.0), viewport.origin.y + px(2.0));
    let release = point(viewport.origin.x + px(20.0), viewport.origin.y + px(20.0));
    vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    let events = seen.borrow();
    assert_eq!(events.len(), 1, "flush press starts one marquee: {events:?}");
    let ManualEvent::SelectionCompleted { spans, .. } = &events[0] else {
        panic!("expected SelectionCompleted, got {:?}", events[0]);
    };
    assert_eq!(spans.len(), 1);
    assert!(
        approx(spans[0].rect.x, 2.0 / scale),
        "selection anchors at x 2 px from the viewport edge: {:?}",
        spans[0].rect
    );
    assert!(
        approx(spans[0].rect.y, 2.0 / scale),
        "selection anchors at y 2 px from the content top: {:?}",
        spans[0].rect
    );
}

/// Acceptance (zoom): the retained scroll anchor and the
/// layout revision across the full 14 -> 18 -> 24 -> 24 -> 14
/// sequence. With flush pages the content height no longer
/// changes with rem, so a zoom keeps the absolute offset and
/// bumps the revision exactly once (cached text layout is
/// rem-keyed); a repeat at the same rem bumps nothing and
/// keeps the offset. A real content height change (resize /
/// Compare) restores the centre anchor, and content that
/// fits the viewport clamps the offset to zero.
#[test]
fn zoom_matrix_anchor_revision_and_clamp() {
    let pages: Vec<PageView> = (0..10).map(|id| blank_page(id, 100.0, 100.0)).collect();
    let frame = bounds(0.0, 0.0, 124.0, 224.0);
    let viewport_height = px(224.0);
    let content = layout_tiles(&pages, px(124.0)).1;
    assert!(approx(f32::from(content), 1140.0), "ten flush pages: {content:?}");

    let mut state = ViewerState::new();
    let offset14 = state.resolve_offset_for_measurement(px(400.0), frame, content, px(14.0));
    assert_eq!(state.layout_revision(), 1, "first measurement lays out");
    assert_eq!(state.last_rem_size(), Some(px(14.0)));
    assert!(approx(f32::from(offset14), 400.0), "offset starts at 400: {offset14:?}");

    // 14 -> 18: same content height, offset kept, revision
    // bumped once so rem-keyed text layout re-derives.
    let offset18 = state.resolve_offset_for_measurement(offset14, frame, content, px(18.0));
    assert!(
        approx(f32::from(offset18), 400.0),
        "flush layout keeps the offset across a zoom: {offset18:?}"
    );
    assert_eq!(state.layout_revision(), 2, "rem change bumps revision once");
    assert_eq!(state.last_rem_size(), Some(px(18.0)));

    // Repeat at 18: no revision bump, offset kept.
    let again18 = state.resolve_offset_for_measurement(offset18, frame, content, px(18.0));
    assert!(approx(f32::from(again18), f32::from(offset18)), "same rem keeps offset");
    assert_eq!(state.layout_revision(), 2, "same rem does not relayout");

    let offset24 = state.resolve_offset_for_measurement(offset18, frame, content, px(24.0));
    assert!(approx(f32::from(offset24), 400.0), "rem 24 keeps the offset");
    assert_eq!(state.layout_revision(), 3);
    let offset_back14 = state.resolve_offset_for_measurement(offset24, frame, content, px(14.0));
    assert!(approx(f32::from(offset_back14), 400.0), "zoom back keeps the offset");
    assert_eq!(state.layout_revision(), 4, "zooming back to 14 is a new change");
    assert_eq!(state.last_rem_size(), Some(px(14.0)));

    // A content height change restores the centre anchor
    // (a Compare split halves every page).
    let anchor = scroll::normalized_center_anchor(offset_back14, content, viewport_height);
    let halved = px(f32::from(content) * 0.5);
    let restored =
        state.resolve_offset_for_measurement(offset_back14, frame, halved, px(14.0));
    let want = scroll::offset_from_normalized_anchor(anchor, halved, viewport_height);
    assert!(
        approx(f32::from(restored), f32::from(want)),
        "content change restores anchor: {restored:?} vs {want:?}"
    );
    assert!(
        !approx(f32::from(restored), 400.0),
        "anchor restoration actually moved the offset"
    );

    // Clamp: content shorter than the viewport pins offset 0
    // at every rem.
    let short: Vec<PageView> = vec![blank_page(0, 100.0, 100.0)];
    let mut clamped = ViewerState::new();
    for rem in ZOOM_REMS {
        let content = layout_tiles(&short, px(124.0)).1;
        let offset = clamped.resolve_offset_for_measurement(px(500.0), frame, content, px(rem));
        assert_eq!(offset, px(0.0), "short content clamps at rem {rem}");
    }
}

/// Acceptance (editor-rect, zoom): the inline editor rect is
/// frame-accurate at 14/18/24 px and follows scroll at each
/// size. With flush pages the rect is rem-independent: the
/// page starts at the viewport edge and only the 10 px
/// scrollbar gutter narrows it.
#[test]
fn zoom_matrix_editor_rect_follows_scroll() {
    let pages = vec![{
        let mut page = blank_page(0, 200.0, 200.0);
        page.entries = vec![entry_data(1, Quad::from_xyxy(20.0, 40.0, 120.0, 80.0))];
        page
    }];
    let viewport = bounds(0.0, 0.0, 224.0, 300.0);
    let scale = (224.0 - 10.0) / 200.0;
    for rem in ZOOM_REMS {
        for scroll in [0.0_f32, 30.0] {
            let rect = editing_rect(
                &pages,
                Some(viewport),
                px(scroll),
                CompareConfig::default(),
                EntryId(1),
            )
            .expect("entry resolves at every zoom");
            assert!(
                approx(f32::from(rect.origin.x), 20.0 * scale),
                "rem {rem} scroll {scroll} x {:?}",
                rect.origin.x
            );
            assert!(
                approx(f32::from(rect.origin.y), 40.0 * scale - scroll),
                "rem {rem} scroll {scroll} y {:?}",
                rect.origin.y
            );
            assert!(
                approx(f32::from(rect.size.width), 100.0 * scale),
                "rem {rem} scroll {scroll} w {:?}",
                rect.size.width
            );
            assert!(
                approx(f32::from(rect.size.height), 40.0 * scale),
                "rem {rem} scroll {scroll} h {:?}",
                rect.size.height
            );
        }
    }
    // No measurement yet: no rect (the overlay waits a frame
    // instead of drawing stale).
    assert!(
        editing_rect(
            &pages,
            None,
            px(0.0),
            CompareConfig::default(),
            EntryId(1),
        )
        .is_none(),
        "unmeasured viewport yields no editor rect"
    );
}

/// Acceptance (zoom, shaping invalidation): shaping the same
/// entry at 14 -> 14 -> 18 -> 24 -> 18 -> 18 px misses on
/// every rem change (including zooming back, since the cache
/// holds the last key per entry), hits on repeats, and the
/// shaped font size is rem-independent (shaping runs in image
/// px; rem exists in the key only so a zoom never reuses a
/// layout from the previous rem).
#[gpui_kit::test]
fn shaping_cache_invalidates_at_14_18_24(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};

    struct EmptyHost;
    impl Render for EmptyHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(200.0)).h(px(200.0))
        }
    }

    cx.update(init_app);
    let (_host, vcx) = cx.add_window_view(|_, _| EmptyHost);
    vcx.update(|window, cx| window.render_frame(cx));

    let entry = EntryTextData {
        id: EntryId(3),
        text: "hello world".to_string(),
        quad: Quad::from_xyxy(0.0, 0.0, 200.0, 100.0),
        style: EntryStyle::default(),
        hide_text: false,
    };
    let (font_sizes, misses, hits) = vcx.update(|window, _cx| {
        let mut cache = TextCache::new();
        let mut sizes = Vec::new();
        for rem in [14.0_f32, 14.0, 18.0, 24.0, 18.0, 18.0] {
            let shaped = shape_entry_text(&mut cache, &entry, [200.0, 100.0], 0.5, px(rem), window)
                .expect("visible text shapes");
            sizes.push(f32::from(shaped.font_size));
        }
        (sizes, cache.misses(), cache.hits())
    });
    assert_eq!(misses, 4, "one miss per rem change (14, 18, 24, back to 18)");
    assert_eq!(hits, 2, "repeats at the same rem hit");
    assert!(
        font_sizes.iter().all(|size| *size == font_sizes[0]),
        "shaped size is rem-independent: {font_sizes:?}"
    );
    assert!(font_sizes[0] > 0.0, "entries actually shaped");
}

/// Test host mirroring the element.rs mounted fixtures: the
/// production ViewerElement in a fixed 124x224 window over a
/// retained ViewerState, with the frame's manual mode,
/// compare config, and selected entry forwarded per render.
struct ViewerHost {
    pages: Rc<Vec<PageView>>,
    state: gpui_kit::Entity<ViewerState>,
    manual_mode: ManualToolMode,
    compare: CompareConfig,
    selected: Option<EntryId>,
    overlay_text_hidden: bool,
}

impl gpui_kit::Render for ViewerHost {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::{ParentElement as _, Styled as _, div};
        div()
            .w(px(124.0))
            .h(px(224.0))
            .child(
                ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    self.manual_mode,
                    Rc::new(Vec::new()),
                )
                .with_compare_config(self.compare)
                .with_selected_entry(self.selected)
                .with_overlay_text_hidden(self.overlay_text_hidden),
            )
    }
}

/// Acceptance (interaction sequence): reveal a later page's
/// entry through the retained state, repaint, then click it:
/// exactly one EntryClicked naming page 2 (the page the entry
/// lives on after the scroll), no move/resize commit.
#[gpui_kit::test]
fn reveal_then_click_selects_entry_on_second_page(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let mut pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 100.0, 100.0)).collect();
    pages[2].entries = vec![entry_data(9, Quad::from_xyxy(10.0, 10.0, 90.0, 90.0))];
    let pages = Rc::new(pages);
    let state = cx.new(|_| ViewerState::new());

    let seen_events = Rc::new(RefCell::new(Vec::new()));
    let seen = seen_events.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
            seen.borrow_mut().push(*event);
        })
    });

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::None,
        compare: CompareConfig::default(),
        selected: None,
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let (spans, _content, column_width) = layout_tiles(&pages, px(124.0));

    // Reveal page 2 through the retained seam, then repaint.
    let revealed = vcx.update(|_window, cx| {
        state.update(cx, |state, cx| {
            state.reveal_content_rect(spans[2].y, spans[2].height, cx)
        })
    });
    assert!(revealed, "page 2 starts below the fold and reveals");
    vcx.update(|window, cx| window.render_frame(cx));

    let visible = state
        .read_with(vcx, |state, _cx| state.visible_range())
        .expect("range published after reveal");
    assert!(visible.contains(&2), "page 2 in the visible range: {visible:?}");
    let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("viewport published");

    // Entry centre in window space through the same tile
    // geometry prepaint used (quad centre 50,50 of 100x100,
    // page flush at the viewport leading edge).
    let scale = f32::from(column_width) / 100.0;
    let centre = point(
        viewport.origin.x + px(50.0 * scale),
        viewport.origin.y + px(f32::from(spans[2].y) - f32::from(offset) + 50.0 * scale),
    );
    vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    let events = seen_events.borrow();
    assert_eq!(
        *events,
        vec![MoveResizeEvent::EntryClicked {
            page_index: 2,
            id: EntryId(9),
        }],
        "click after reveal selects the page-2 entry once: {events:?}"
    );
}

/// Acceptance (LY-02 interaction): while a patch selection hides
/// the OCR overlays, an entry press in the old text hits nothing;
/// clearing the hide restores both the painted text and its hit
/// region, so the feedback cannot silently disable the canvas.
#[gpui_kit::test]
fn patch_selection_hides_entry_overlays_and_hits(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let mut pages = vec![blank_page(0, 100.0, 300.0)];
    pages[0].entries = vec![entry_data(9, Quad::from_xyxy(10.0, 10.0, 90.0, 90.0))];
    let pages = Rc::new(pages);
    let state = cx.new(|_| ViewerState::new());

    let seen_events = Rc::new(RefCell::new(Vec::new()));
    let seen = seen_events.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
            seen.borrow_mut().push(*event);
        })
    });

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::None,
        compare: CompareConfig::default(),
        selected: None,
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    // VW-02: flush pages; only the 10px scrollbar gutter
    // narrows the tile column.
    let (spans, _content, column_width) = layout_tiles(&pages, px(124.0));
    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("viewport published");
    let offset = state.read_with(vcx, |state, _cx| state.scroll_offset_y());
    let scale = f32::from(column_width) / 100.0;
    let centre = point(
        viewport.origin.x + px(50.0 * scale),
        viewport.origin.y + px(f32::from(spans[0].y) - f32::from(offset) + 50.0 * scale),
    );
    let click = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };

    click(vcx);
    assert_eq!(
        *seen_events.borrow(),
        vec![MoveResizeEvent::EntryClicked {
            page_index: 0,
            id: EntryId(9),
        }],
        "the entry receives presses while overlays are shown"
    );

    vcx.update(|_window, cx| {
        host.update(cx, |host, cx| {
            host.overlay_text_hidden = true;
            cx.notify();
        });
    });
    vcx.update(|window, cx| window.render_frame(cx));
    click(vcx);
    assert_eq!(
        seen_events.borrow().len(),
        1,
        "a selected patch hides the entry hit region"
    );

    vcx.update(|_window, cx| {
        host.update(cx, |host, cx| {
            host.overlay_text_hidden = false;
            cx.notify();
        });
    });
    vcx.update(|window, cx| window.render_frame(cx));
    click(vcx);
    assert_eq!(
        seen_events.borrow().len(),
        2,
        "clearing the patch selection restores the entry hits"
    );
}

/// Acceptance (interaction sequence): a move drag keeps its
/// press-time seed across a mid-drag scroll. The preview quad
/// captured before the scroll is unchanged by the scroll
/// itself, the drag continues press-relative afterwards, and
/// release commits exactly one EntryMoved at the final
/// preview (the seed contract in move_resize.rs: a scroll
/// mid-drag cannot shift the grab point).
#[gpui_kit::test]
fn move_drag_preview_stable_across_mid_drag_scroll(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let mut page = blank_page(0, 1000.0, 1000.0);
    page.entries = vec![entry_data(
        7,
        Quad::from_xyxy(100.0, 100.0, 300.0, 200.0),
    )];
    let pages = Rc::new(vec![page]);
    let state = cx.new(|_| ViewerState::new());

    let seen_events = Rc::new(RefCell::new(Vec::new()));
    let seen = seen_events.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
            seen.borrow_mut().push(*event);
        })
    });

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::None,
        compare: CompareConfig::default(),
        selected: Some(EntryId(7)),
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    let scale = (124.0 - 10.0) / 1000.0;
    let at_image = |x: f32, y: f32| {
        point(
            viewport.origin.x + px(x * scale),
            viewport.origin.y + px(y * scale),
        )
    };
    let centre = at_image(200.0, 150.0);
    let want_bounds = |dx: f32, dy: f32| {
        [
            100.0 + dx / scale,
            100.0 + dy / scale,
            300.0 + dx / scale,
            200.0 + dy / scale,
        ]
    };
    let preview_bounds = |vcx: &gpui_kit::VisualTestContext| {
        state
            .read_with(vcx, |state, _cx| {
                state
                    .move_resize()
                    .active()
                    .map(|active| active.current_quad().bounds())
            })
            .expect("drag in flight")
    };

    vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(
        point(centre.x + px(10.0), centre.y + px(10.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let before_scroll = preview_bounds(vcx);
    for (actual, want) in before_scroll.iter().zip(want_bounds(10.0, 10.0)) {
        assert!((actual - want).abs() <= 0.05, "preview {actual} vs {want}");
    }
    assert_eq!(seen_events.borrow().len(), 0, "no commit mid-drag");

    // Mid-drag scroll through the retained seam: the preview
    // is the press-seeded quad, so the scroll alone changes
    // nothing.
    vcx.update(|_window, cx| {
        state.update(cx, |state, cx| state.set_scroll_offset_y(px(50.0), cx));
    });
    vcx.update(|window, cx| window.render_frame(cx));
    let after_scroll = preview_bounds(vcx);
    for (actual, want) in after_scroll.iter().zip(before_scroll.iter()) {
        assert!((actual - want).abs() <= 0.05, "scroll alone must not move preview: {actual} vs {want}");
    }

    // Continue the drag press-relative and release: one
    // commit at the final preview.
    let release = point(centre.x + px(12.0), centre.y + px(20.0));
    vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    let events = seen_events.borrow();
    assert_eq!(events.len(), 1, "exactly one commit at release: {events:?}");
    match events[0] {
        MoveResizeEvent::EntryMoved {
            page_index,
            id,
            quad,
        } => {
            assert_eq!((page_index, id), (0, EntryId(7)));
            for (actual, want) in quad.bounds().iter().zip(want_bounds(12.0, 20.0)) {
                assert!((actual - want).abs() <= 0.05, "commit {actual} vs {want}");
            }
        }
        other => panic!("expected EntryMoved, got {other:?}"),
    }
}

/// Acceptance (VW-07 interaction): a started move snaps the
/// preview's box edge onto the canvas centre within the
/// legacy 6px threshold and records the pink guide; Shift
/// records its axis-lock guide and Alt disables the snap;
/// release commits the snapped preview and clears the
/// guides.
#[gpui_kit::test]
fn move_snaps_to_canvas_and_records_smart_guides(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::align::AxisLockGuide;
    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let mut page = blank_page(0, 1000.0, 1000.0);
    page.entries = vec![entry_data(
        7,
        Quad::from_xyxy(100.0, 100.0, 300.0, 200.0),
    )];
    let pages = Rc::new(vec![page]);
    let state = cx.new(|_| ViewerState::new());

    let seen_events = Rc::new(RefCell::new(Vec::new()));
    let seen = seen_events.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
            seen.borrow_mut().push(*event);
        })
    });

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::None,
        compare: CompareConfig::default(),
        selected: Some(EntryId(7)),
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    let tile_width = 124.0 - 10.0;
    let scale = tile_width / 1000.0;
    let column_center = tile_width * 0.5;
    let at_image = |x: f32, y: f32| {
        point(
            viewport.origin.x + px(x * scale),
            viewport.origin.y + px(y * scale),
        )
    };
    let centre = at_image(200.0, 150.0);
    let preview = |vcx: &gpui_kit::VisualTestContext| {
        state
            .read_with(vcx, |state, _cx| {
                state.move_resize().active().map(|active| {
                    (
                        active.current_quad().bounds(),
                        active.align_guide(),
                        active.axis_lock_guide(),
                    )
                })
            })
            .expect("drag in flight")
    };
    let close = |a: f32, b: f32| (a - b).abs() <= 0.05;

    // Plain move: the raw right edge lands 3 view px short
    // of the canvas centre (image 273.684 + 200), so the
    // preview snaps X to 300 and records the 57 px guide.
    vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(
        at_image(373.684, 150.0),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let (bounds, guide, axis) = preview(vcx);
    assert_eq!(guide, Some(px(column_center)), "guide at the column centre");
    assert_eq!(axis, None, "no axis lock without Shift");
    for (actual, want) in bounds.iter().zip([300.0, 100.0, 500.0, 200.0]) {
        assert!(close(*actual, want), "snapped preview {actual} vs {want}");
    }
    vcx.simulate_mouse_up(
        at_image(373.684, 150.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    {
        let events = seen_events.borrow();
        assert_eq!(events.len(), 1, "one snapped commit: {events:?}");
        match events[0] {
            MoveResizeEvent::EntryMoved { quad, .. } => {
                for (actual, want) in quad.bounds().iter().zip([300.0, 100.0, 500.0, 200.0]) {
                    assert!(close(*actual, want), "committed snap {actual} vs {want}");
                }
            }
            other => panic!("expected EntryMoved, got {other:?}"),
        }
    }
    assert!(
        state.read_with(vcx, |state, _cx| state.move_resize().active().is_none()),
        "release clears the drag and its guides"
    );

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // Shift horizontal: +54 window x, +10 window y keeps
    // the row and reports the horizontal guide at the
    // entry centre row.
    vcx.simulate_mouse_down(centre, MouseButton::Left, shift);
    vcx.simulate_mouse_move(
        at_image(673.684, 160.0),
        Some(MouseButton::Left),
        shift,
    );
    let (bounds, guide, axis) = preview(vcx);
    assert_eq!(guide, None, "an unsnapped horizontal move has no align guide");
    assert_eq!(
        axis,
        Some(AxisLockGuide::Horizontal(px(150.0 * scale))),
        "the locked row is guided"
    );
    for (actual, want) in bounds.iter().zip([573.684, 100.0, 773.684, 200.0]) {
        assert!(close(*actual, want), "row moved {actual} vs {want}");
    }
    vcx.simulate_mouse_up(at_image(673.684, 160.0), MouseButton::Left, shift);
    vcx.run_until_parked();

    // Shift vertical: the column freezes, the vertical
    // guide reports it, and the snap is disabled.
    vcx.simulate_mouse_down(centre, MouseButton::Left, shift);
    vcx.simulate_mouse_move(
        at_image(205.0, 250.0),
        Some(MouseButton::Left),
        shift,
    );
    let (bounds, guide, axis) = preview(vcx);
    assert_eq!(guide, None, "a frozen X never snaps");
    assert_eq!(
        axis,
        Some(AxisLockGuide::Vertical(px(200.0 * scale))),
        "the locked column is guided"
    );
    for (actual, want) in bounds.iter().zip([100.0, 200.0, 300.0, 300.0]) {
        assert!(close(*actual, want), "column locked {actual} vs {want}");
    }
    vcx.simulate_mouse_up(at_image(205.0, 250.0), MouseButton::Left, shift);
    vcx.run_until_parked();

    // Alt: the same centre-adjacent drag keeps the raw
    // 3 px offset and records no guide.
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    vcx.simulate_mouse_down(centre, MouseButton::Left, alt);
    vcx.simulate_mouse_move(
        at_image(373.684, 150.0),
        Some(MouseButton::Left),
        alt,
    );
    let (bounds, guide, axis) = preview(vcx);
    assert_eq!(guide, None, "Alt disables the snap");
    assert_eq!(axis, None);
    for (actual, want) in bounds.iter().zip([273.684, 100.0, 473.684, 200.0]) {
        assert!(close(*actual, want), "unsnapped Alt drag {actual} vs {want}");
    }
    vcx.simulate_mouse_up(at_image(373.684, 150.0), MouseButton::Left, alt);
    vcx.run_until_parked();
}

/// Acceptance (VW-07 visual gate): a started move paints
/// the legacy pink smart-guide line at the snapped canvas
/// centre (Iced ALIGN_GUIDE, 255/45/120), and the line sits
/// on the page column's centre. The page raster is a flat
/// grey so the fixed guide tone is unambiguous. Pixel
/// capture needs a real headless renderer (Linux WGPU), as
/// in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn canvas_snap_guide_paints_the_legacy_pink() {
    use easyscanlate_gpui::features::project::viewer::interaction::move_resize::MoveResizeSeed;
    use gpui_kit::{Bounds, Modifiers, RenderImage, point, px, size};

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("canvas snap guide screenshot skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|app| gpui_kit::init(app));

    let raster: Arc<RenderImage> = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));
    let mut page = blank_page(0, 1000.0, 1000.0);
    page.image = Some(Arc::clone(&raster));
    page.thumb = Some(Arc::clone(&raster));
    page.entries = vec![entry_data(7, Quad::from_xyxy(100.0, 100.0, 300.0, 200.0))];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let host_pages = pages.clone();
    let host_state = state.clone();
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages: host_pages,
                state: host_state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");

    // Content column 250 (260 minus the legacy gutter), page
    // 1000 square: the tile is 250x250 and the entry is
    // 25..75 x 25..50. Drag so the raw right edge lands 3
    // view px short of the 125 px centre; the snap pulls it
    // to 125 and the guide must paint there.
    let viewport = cx
        .update(|app| state.read(app).viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    let press = point(viewport.origin.x + px(50.0), viewport.origin.y + px(37.5));
    let target = point(viewport.origin.x + px(97.0), viewport.origin.y + px(37.5));
    let seed = MoveResizeSeed {
        page_index: 0,
        id: EntryId(7),
        quad: Quad::from_xyxy(100.0, 100.0, 300.0, 200.0),
        tile_bounds: Bounds {
            origin: viewport.origin,
            size: size(px(250.0), px(250.0)),
        },
        source_width: 1000.0,
    };
    cx.update(|app| {
        state.update(app, |state, _cx| {
            assert!(state.move_resize_mut().begin_move(seed, press, 1));
            assert!(
                state.move_resize_mut().update(target, Modifiers::default()),
                "the drag starts and snaps"
            );
            let active = state.move_resize().active().expect("drag in flight");
            assert_eq!(active.align_guide(), Some(px(125.0)), "snapped to the centre");
        });
    });
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("snapped frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Headless renders at scale 2.0 (the gates above assert
    // 520x600), and the readback's R/B order varies by
    // renderer: accept the guide colour either way round.
    let near_guide = |p: [u8; 3]| {
        let pink = |c: [u8; 3]| {
            (i32::from(c[0]) - 255).abs() <= 40
                && (i32::from(c[1]) - 45).abs() <= 40
                && (i32::from(c[2]) - 120).abs() <= 40
        };
        pink(p) || pink([p[2], p[1], p[0]])
    };
    let centre_x = ((f32::from(viewport.origin.x) + 125.0) * 2.0) as i32;
    let mut guide_pixels = 0_u64;
    let mut centre_pixels = 0_u64;
    for (x, _y, pixel) in shot.enumerate_pixels() {
        if near_guide([pixel[0], pixel[1], pixel[2]]) {
            guide_pixels += 1;
            if (x as i32 - centre_x).abs() <= 4 {
                centre_pixels += 1;
            }
        }
    }
    assert!(
        guide_pixels > 300,
        "the legacy pink guide paints over the grey raster ({guide_pixels} px)"
    );
    assert!(
        centre_pixels > 300,
        "the guide sits on the snapped centre column at {centre_x} ({centre_pixels} px)"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn canvas_snap_guide_paints_the_legacy_pink() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the guide geometry and state are asserted
    // cross-platform in move_snaps_to_canvas_and_records_smart_guides.
}

/// Acceptance (compare x manual): a stored Compare with a
/// manual mode active lays out as View (legacy effective
/// mode), so a marquee drag maps through the full-width tile,
/// not a half pane. Exiting the manual mode is the host's
/// stored-mode concern; the element never rewrites it.
#[gpui_kit::test]
fn manual_marquee_with_stored_compare_uses_view_pane(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let pages: Rc<Vec<PageView>> = Rc::new(
        (0..3)
            .map(|id| blank_page(id, 100.0, 100.0))
            .collect(),
    );
    let state = cx.new(|_| ViewerState::new());

    let seen_events = Rc::new(RefCell::new(Vec::new()));
    let seen = seen_events.clone();
    let _subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &ManualEvent, _app| {
            seen.borrow_mut().push(event.clone());
        })
    });

    let compare = CompareConfig {
        mode: EditorViewMode::Compare,
        manual_active: true,
        ..CompareConfig::default()
    };
    assert_eq!(
        compare.effective_mode(),
        EditorViewMode::View,
        "manual forces View (legacy effective mode)"
    );

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::Ocr,
        compare,
        selected: None,
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    // Full-width tile scale (124 column minus the scrollbar
    // gutter), NOT the compare half pane: the whole point of
    // the forced-View layout.
    let scale = (124.0 - 10.0) / 100.0;
    let press = point(
        viewport.origin.x + px(10.0),
        viewport.origin.y + px(10.0),
    );
    let release = point(
        viewport.origin.x + px(40.0),
        viewport.origin.y + px(35.0),
    );
    vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(release, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    let events = seen_events.borrow();
    assert_eq!(events.len(), 1, "one marquee completion: {events:?}");
    let ManualEvent::SelectionCompleted { mode, spans } = &events[0] else {
        panic!("expected SelectionCompleted, got {:?}", events[0]);
    };
    assert_eq!(*mode, ManualToolMode::Ocr);
    assert_eq!(spans.len(), 1, "single-page drag: {spans:?}");
    let expected = ManualSpan {
        page_index: 0,
        rect: PageRect {
            x: 10.0 / scale,
            y: 10.0 / scale,
            width: 30.0 / scale,
            height: 25.0 / scale,
        },
    };
    let got = spans[0];
    let close = |a: f32, b: f32| (a - b).abs() <= 0.05;
    assert_eq!(got.page_index, expected.page_index);
    assert!(
        close(got.rect.x, expected.rect.x)
            && close(got.rect.y, expected.rect.y)
            && close(got.rect.width, expected.rect.width)
            && close(got.rect.height, expected.rect.height),
        "span {got:?} vs full-width expected {expected:?} (a half-pane mapping would be ~2x off)"
    );
}

/// Acceptance (VW-09 interaction): a manual mode owns the
/// canvas. A press over the selected entry starts the marquee
/// (Iced's hit_tile runs before every entry affordance), never
/// move/resize or a selection; a press over its SE handle does
/// the same; the element publishes no toolbar bounds, so the
/// outline, the eight handles and the hosted Rename/Delete bar
/// paint nothing. Leaving the mode restores the normal entry
/// press and chrome on the same mounted element.
#[gpui_kit::test]
fn manual_mode_gates_entry_hit_testing_and_chrome(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let pages: Rc<Vec<PageView>> = Rc::new({
        let mut page = blank_page(0, 100.0, 100.0);
        page.entries = vec![entry_data(7, Quad::from_xyxy(30.0, 30.0, 70.0, 70.0))];
        vec![page]
    });
    let state = cx.new(|_| ViewerState::new());

    let move_events = Rc::new(RefCell::new(Vec::new()));
    let seen_move = move_events.clone();
    let _move_subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &MoveResizeEvent, _app| {
            seen_move.borrow_mut().push(*event);
        })
    });
    let manual_events = Rc::new(RefCell::new(Vec::new()));
    let seen_manual = manual_events.clone();
    let _manual_subscription = cx.update(|app| {
        app.subscribe(&state, move |_entity, event: &ManualEvent, _app| {
            seen_manual.borrow_mut().push(event.clone());
        })
    });

    let host_pages = pages.clone();
    let host_state = state.clone();
    let (host, mut vcx) = cx.add_window_view(move |_window, _cx| ViewerHost {
        pages: host_pages,
        state: host_state,
        manual_mode: ManualToolMode::Ocr,
        compare: CompareConfig::default(),
        selected: Some(EntryId(7)),
        overlay_text_hidden: false,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    let scale = (124.0 - 10.0) / 100.0;
    let at_image = |x: f32, y: f32| {
        point(
            viewport.origin.x + px(x * scale),
            viewport.origin.y + px(y * scale),
        )
    };
    let centre = at_image(50.0, 50.0);
    let se_handle = at_image(70.0, 70.0);

    // The stale selected-entry snapshot never publishes toolbar
    // bounds, so the outline, handles and Rename/Delete bar stay
    // off while the mode owns the canvas.
    assert!(
        state
            .read_with(vcx, |state, _cx| state.selected_entry_bounds())
            .is_none(),
        "manual mode paints no selection chrome"
    );

    // Entry press and drag: a marquee, never move/resize or an
    // EntryClicked/EntryMoved.
    vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
    assert!(
        state.read_with(vcx, |state, _cx| state.move_resize().active().is_none()),
        "manual mode starts no move/resize on an entry press"
    );
    let dragged = point(centre.x + px(8.0), centre.y + px(6.0));
    vcx.simulate_mouse_move(dragged, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_up(dragged, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert!(
        move_events.borrow().is_empty(),
        "no move/resize event in manual mode: {:?}",
        move_events.borrow()
    );
    {
        let events = manual_events.borrow();
        assert_eq!(events.len(), 1, "the entry press became one marquee: {events:?}");
        let ManualEvent::SelectionCompleted { mode, spans } = &events[0] else {
            panic!("expected SelectionCompleted, got {:?}", events[0]);
        };
        assert_eq!(*mode, ManualToolMode::Ocr);
        assert_eq!(spans.len(), 1, "single-page drag, one span: {spans:?}");
        let rect = spans[0].rect;
        for (actual, want) in [
            (rect.x, 50.0),
            (rect.y, 50.0),
            (rect.width, 8.0 / scale),
            (rect.height, 6.0 / scale),
        ] {
            assert!(
                (actual - want).abs() <= 0.1,
                "marquee started on the entry: {rect:?} vs ({want})"
            );
        }
    }

    // SE handle press: still the page marquee, never a resize.
    vcx.simulate_mouse_down(se_handle, MouseButton::Left, Modifiers::default());
    assert!(
        state.read_with(vcx, |state, _cx| state.move_resize().active().is_none()),
        "manual mode starts no resize on a handle press"
    );
    vcx.simulate_mouse_up(se_handle, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert!(
        move_events.borrow().is_empty(),
        "handle press emitted no resize: {:?}",
        move_events.borrow()
    );

    // Leaving the mode restores the normal press path: the same
    // entry press starts move/resize and clicks once, and the
    // chrome bounds publish again.
    vcx.update(|_window, cx| {
        host.update(cx, |host, cx| {
            host.manual_mode = ManualToolMode::None;
            cx.notify();
        });
    });
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.update(|window, cx| window.render_frame(cx));
    assert!(
        state
            .read_with(vcx, |state, _cx| state.selected_entry_bounds())
            .is_some(),
        "idle selection publishes toolbar bounds again"
    );
    let manual_before = manual_events.borrow().len();
    vcx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(centre, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        move_events.borrow().as_slice(),
        [MoveResizeEvent::EntryClicked {
            page_index: 0,
            id: EntryId(7)
        }],
        "the entry press selects again outside a manual mode"
    );
    assert_eq!(
        manual_events.borrow().len(),
        manual_before,
        "no marquee outside a manual mode"
    );
}

/// Acceptance (light/dark screenshots, guide test.md
/// "Verify rendering independently"): the mounted viewer
/// renders deterministically (two captures of the same frame
/// are byte-identical), the dark theme is really darker than
/// the light theme over the same scene, and the page raster
/// colour is present in both. Pixel capture needs a real
/// headless renderer (Linux WGPU per the guide; the pinned
/// platform has none on Windows): when no renderer is
/// available the capture is skipped with a diagnostic rather
/// than replaced by a fake image. Best-effort PNGs are written
/// to target/viewer-screenshots/ for artifact inspection.
#[cfg(target_os = "linux")]
#[test]
fn light_dark_screenshots_are_deterministic_and_theme_sensitive() {
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{
        Context, IntoElement, ParentElement as _, Render, RenderImage, Styled as _, Window, div,
    };

    struct ShotHost {
        pages: Rc<Vec<PageView>>,
        state: gpui_kit::Entity<ViewerState>,
    }
    impl Render for ShotHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let background = Theme::global(cx).background;
            div()
                .w(px(260.0))
                .h(px(300.0))
                .bg(background)
                .child(ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    ManualToolMode::None,
                    Rc::new(Vec::new()),
                ))
        }
    }

    // No WGPU adapter on this runner (guide: Linux needs a
    // software Vulkan adapter such as Mesa lavapipe): skip the
    // pixels, keep the suite green, say why in the log.
    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("viewer screenshots skipped: no headless renderer on this runner");
        return;
    }

    // Real platform text system (Cosmic on Linux via the
    // platform crate): current_platform is the platform-neutral
    // source the guide prescribes for HeadlessAppContext.
    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|app| gpui_kit::init(app));

    let solid = |rgba: [u8; 4]| {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)),
        )]))
    };
    let red = solid([200, 30, 90, 255]);
    let blue = solid([30, 90, 200, 255]);
    let mut first = blank_page(0, 100.0, 100.0);
    first.image = Some(Arc::clone(&red));
    first.thumb = Some(Arc::clone(&red));
    first.entries = vec![entry_data(1, Quad::from_xyxy(10.0, 10.0, 90.0, 40.0))];
    let mut second = blank_page(1, 100.0, 100.0);
    second.image = Some(Arc::clone(&blue));
    second.thumb = Some(Arc::clone(&blue));
    let pages = Rc::new(vec![first, second]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let host_pages = pages.clone();
    let host_state = state.clone();
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ShotHost {
                pages: host_pages,
                state: host_state,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();

    let mut capture = |cx: &mut gpui_kit::HeadlessAppContext, mode: ThemeMode| {
        cx.update(|app| Theme::change(mode, None, app));
        cx.update_window(any_window, |_, window, app| {
            window.render_frame(app);
        })
        .expect("frame renders");
        cx.capture_screenshot(any_window)
            .expect("screenshot captures with a renderer")
    };

    let light = capture(&mut cx, ThemeMode::Light);
    let light_again = capture(&mut cx, ThemeMode::Light);
    // The headless test platform defaults to scale factor
    // 2.0: a 260x300 logical window captures at 520x600
    // device pixels (CI run 48956084676: left 520).
    assert_eq!(
        light.width(),
        520,
        "window renders at the requested device size (2x logical)"
    );
    assert_eq!(light.height(), 600);
    assert_eq!(
        light.as_raw().as_slice(),
        light_again.as_raw().as_slice(),
        "same scene, same theme: byte-identical captures (no per-frame nondeterminism)"
    );
    let dark = capture(&mut cx, ThemeMode::Dark);

    let mean_luma = |img: &image::RgbaImage| -> f64 {
        let (mut sum, mut count) = (0.0_f64, 0_u64);
        for pixel in img.pixels() {
            sum += 0.299 * f64::from(pixel[0])
                + 0.587 * f64::from(pixel[1])
                + 0.114 * f64::from(pixel[2]);
            count += 1;
        }
        sum / count.max(1) as f64
    };
    // The WGPU headless readback returns BGRA bytes read
    // as RGBA (CI run 48958765565 palette: red [200,30,90]
    // appears as [90,30,200] over 142964 px): compare
    // un-swapped channels, near within +-16 -- volume
    // proof the raster painted -- and cross-check channel
    // dominance at the tile centres below.
    let page_color_pixels = |img: &image::RgbaImage, rgb: [u8; 3]| -> u64 {
        img.pixels()
            .filter(|p| {
                (0..3).all(|c| (i32::from(p[2 - c]) - i32::from(rgb[c])).abs() <= 16)
            })
            .count() as u64
    };
    // Device-pixel samples (scale factor 2): page 0 centre
    // at logical (130,130); page 1 strip at logical
    // (130,280) -- flush pages make its tile top logical
    // y=250 in a 260-wide window, clipped by the 300 height.
    let sample = |img: &image::RgbaImage, x: u32, y: u32| -> [u8; 3] {
        let p = img.get_pixel(x, y);
        // Un-swap BGRA readback (see page_color_pixels).
        [p[2], p[1], p[0]]
    };

    assert!(
        mean_luma(&light) > mean_luma(&dark),
        "light theme frame is brighter than dark over the same scene ({} vs {})",
        mean_luma(&light),
        mean_luma(&dark)
    );
    for (name, img) in [("light", &light), ("dark", &dark)] {
        let reds = page_color_pixels(img, [200, 30, 90]);
        assert!(
            reds > 100,
            "{name} frame paints the red page raster ({reds} near-colour pixels)"
        );
        let blues = page_color_pixels(img, [30, 90, 200]);
        assert!(
            blues > 100,
            "{name} frame paints the blue page raster ({blues} near-colour pixels)"
        );
        let red_centre = sample(img, 260, 260);
        assert!(
            i32::from(red_centre[0]) > 100
                && i32::from(red_centre[0]) > i32::from(red_centre[1]) + 30
                && i32::from(red_centre[0]) > i32::from(red_centre[2]) + 30,
            "{name} page-0 centre is red-dominant: {red_centre:?}"
        );
        let blue_centre = sample(img, 260, 560);
        assert!(
            i32::from(blue_centre[2]) > 100
                && i32::from(blue_centre[2]) > i32::from(blue_centre[0]) + 30
                && i32::from(blue_centre[2]) > i32::from(blue_centre[1]) + 30,
            "{name} page-1 strip centre is blue-dominant: {blue_centre:?}"
        );
    }

    // Best-effort artifacts for CI inspection (the workflow
    // owns any upload step; the suite only writes the files).
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/viewer-screenshots");
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = light.save(dir.join("viewer-light.png"));
        let _ = dark.save(dir.join("viewer-dark.png"));
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn light_dark_screenshots_are_deterministic_and_theme_sensitive() {
    // The pinned GPUI platform supplies headless renderers
    // only on macOS (Metal) and Linux (WGPU); see the Linux
    // implementation above and gpui-guide/docs/test.md.
}

/// Viewer chrome host for the VW-03 visual gate: the
/// production ViewerElement over one red 100x100 page,
/// either with a selected entry (outline/handles/rotate
/// decor) or with one completed manual marquee.
struct ViewerChromeHost {
    pages: Rc<Vec<PageView>>,
    state: gpui_kit::Entity<ViewerState>,
    mode: ManualToolMode,
    spans: Rc<Vec<ManualSpan>>,
    selected: Option<EntryId>,
}

impl gpui_kit::Render for ViewerChromeHost {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::component::Theme;
        use gpui_kit::{ParentElement as _, Styled as _, div};
        let background = Theme::global(cx).background;
        div()
            .w(px(260.0))
            .h(px(300.0))
            .bg(background)
            .child(
                ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    self.mode,
                    self.spans.clone(),
                )
                .with_selected_entry(self.selected),
            )
    }
}

/// Acceptance (VW-03 visual gate): viewer chrome takes the
/// semantic brand accent (`primary`), never `accent` -- this
/// theme maps `accent` to the 8% white row-hover wash, which
/// made the selection outline, rotate stem, handle frames and
/// inpaint marquee nearly invisible. Resize handles and the
/// rotate knob keep the legacy white fill, and the manual OCR
/// marquee keeps its fixed green mode coding. Pixel capture
/// needs a real headless renderer (Linux WGPU), as in the
/// light/dark screenshot gate above.
#[cfg(target_os = "linux")]
#[test]
fn viewer_chrome_uses_the_brand_accent_not_the_hover_wash() {
    use gpui_kit::component::Theme;
    use gpui_kit::{RenderImage, Rgba};

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("viewer chrome screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|app| gpui_kit::init(app));

    // Channel-order-proof roles: the headless readback reports
    // RGBA or BGRA depending on the renderer, so the asserted
    // colours are invariant under an R/B swap. The chrome must
    // paint `primary` (pure green) and never `accent`
    // (magenta); the two OCR greens differ in their side
    // channels; white handles are swap-invariant. The old
    // handle centres painted `theme.background` (now dark)
    // instead of the legacy white fill.
    let color = |r: f32, g: f32, b: f32| -> gpui_kit::Hsla {
        Rgba { r, g, b, a: 1.0 }.into()
    };
    let primary = color(0.0, 1.0, 0.0);
    let accent = color(1.0, 0.0, 1.0);
    let background = color(0.08, 0.08, 0.08);
    cx.update(|app| {
        Theme::update(app, |theme| {
            theme.primary = primary;
            theme.accent = accent;
            theme.background = background;
        });
    });

    let solid = |rgba: [u8; 4]| {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)),
        )]))
    };
    let page_raster = solid([70, 70, 70, 255]);
    let mut selected_page = blank_page(0, 100.0, 100.0);
    selected_page.image = Some(Arc::clone(&page_raster));
    selected_page.thumb = Some(Arc::clone(&page_raster));
    selected_page.entries = vec![entry_data(1, Quad::from_xyxy(10.0, 10.0, 90.0, 40.0))];
    let selection_pages = Rc::new(vec![selected_page]);
    let mut marquee_page = blank_page(0, 100.0, 100.0);
    marquee_page.image = Some(Arc::clone(&page_raster));
    marquee_page.thumb = Some(Arc::clone(&page_raster));
    let marquee_pages = Rc::new(vec![marquee_page]);
    let span = ManualSpan {
        page_index: 0,
        rect: PageRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 20.0,
        },
    };

    let mut capture = |cx: &mut gpui_kit::HeadlessAppContext,
                       pages: Rc<Vec<PageView>>,
                       mode: ManualToolMode,
                       spans: Rc<Vec<ManualSpan>>,
                       selected: Option<EntryId>|
     -> image::RgbaImage {
        let state = cx.update(|app| app.new(|_| ViewerState::new()));
        let window = cx
            .open_window(size(px(260.0), px(300.0)), move |_window, app| {
                app.new(|_| ViewerChromeHost {
                    pages,
                    state,
                    mode,
                    spans,
                    selected,
                })
            })
            .expect("headless viewer window opens");
        let any_window: gpui_kit::AnyWindowHandle = window.into();
        cx.update_window(any_window, |_, window, app| {
            window.render_frame(app);
        })
        .expect("frame renders");
        cx.capture_screenshot(any_window)
            .expect("screenshot captures with a renderer")
    };

    let selection = capture(
        &mut cx,
        selection_pages,
        ManualToolMode::None,
        Rc::new(Vec::new()),
        Some(EntryId(1)),
    );
    let inpaint = capture(
        &mut cx,
        Rc::clone(&marquee_pages),
        ManualToolMode::Inpaint,
        Rc::new(vec![span]),
        None,
    );
    let ocr = capture(
        &mut cx,
        marquee_pages,
        ManualToolMode::Ocr,
        Rc::new(vec![span]),
        None,
    );

    // The headless platform renders the 260x300 window at
    // scale 2.0 (the light/dark gate asserts 520x600). The
    // readback's R/B order varies by renderer, hence the
    // swap-invariant colours above; the un-swap keeps the
    // sample in paint order for a stable diagnostic.
    let sample = |img: &image::RgbaImage, x: u32, y: u32| -> [u8; 3] {
        let p = img.get_pixel(x, y);
        [p[2], p[1], p[0]]
    };
    // Pure green (0, 255, 0) is R/B-swap-invariant; the
    // legacy OCR marquee keeps its 120 side channels, so the
    // two greens never alias.
    let brand_green = |c: [u8; 3]| {
        i32::from(c[1]) > 200 && i32::from(c[0]) < 80 && i32::from(c[2]) < 80
    };
    let ocr_green = |c: [u8; 3]| {
        i32::from(c[1]) > 180
            && i32::from(c[0]) > 80
            && i32::from(c[2]) > 80
            && i32::from(c[1]) > i32::from(c[0]) + 40
    };
    let white = |c: [u8; 3]| c.iter().all(|channel| *channel > 230);

    // Pages fill the 250px content column flush, so the
    // 10..90 x 10..40 image quad maps to 25..225 x 25..100.
    let outline = sample(&selection, 150, 200);
    assert!(
        brand_green(outline),
        "selection outline is the brand accent, not the hover wash: {outline:?}"
    );
    let handle_frame = sample(&selection, 43, 50);
    assert!(
        brand_green(handle_frame),
        "resize handle frame is the brand accent: {handle_frame:?}"
    );
    let handle = sample(&selection, 50, 50);
    assert!(
        white(handle),
        "resize handle centre is the legacy white fill: {handle:?}"
    );
    let stem = sample(&selection, 250, 34);
    assert!(brand_green(stem), "rotate stem is the brand accent: {stem:?}");
    let knob = sample(&selection, 250, 18);
    assert!(
        white(knob),
        "rotate knob centre is the legacy white fill: {knob:?}"
    );

    // The span maps to 25..125 x 25..75; sample the solid
    // 1px stroke on its left edge (device 51,100).
    let inpaint_edge = sample(&inpaint, 51, 100);
    assert!(
        brand_green(inpaint_edge),
        "inpaint marquee follows the brand accent: {inpaint_edge:?}"
    );
    let ocr_edge = sample(&ocr, 51, 100);
    assert!(
        ocr_green(ocr_edge),
        "OCR marquee keeps the legacy green mode coding: {ocr_edge:?}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn viewer_chrome_uses_the_brand_accent_not_the_hover_wash() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the role split itself is asserted cross-platform
    // in shell::theme's aurora-token unit test.
}

/// Acceptance (VW-15 visual gate): a rounded + gradient
/// background paints the gradient across the rounded outline
/// instead of collapsing to the gradient midpoint's flat colour
/// (a red->blue bubble must not render solid purple). The bubble
/// spans a pure red -> blue left-to-right gradient, so two
/// interior samples must keep opposite R/B dominance and a large
/// swing; a flat midpoint would be purple on both sides. The
/// green channel stays at the gradient's zero, proving the page
/// raster does not show through, and the corner outside the
/// background radius keeps the page raster. Pixel capture needs
/// a real headless renderer (Linux WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn rounded_gradient_background_is_not_a_flat_midpoint() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("rounded gradient screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    // Production bootstrap (not bare gpui_kit::init): registers the
    // bundled entry faces, so the bubble's text shapes rather than
    // silently producing no placement (and no background).
    cx.update(init_app);

    let solid = |rgba: [u8; 4]| {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)),
        )]))
    };
    let page_raster = solid([70, 70, 70, 255]);
    let mut page = blank_page(0, 100.0, 100.0);
    page.image = Some(Arc::clone(&page_raster));
    page.thumb = Some(Arc::clone(&page_raster));
    page.entries = vec![EntryTextData {
        id: EntryId(1),
        text: "A".to_string(),
        quad: Quad::from_xyxy(10.0, 10.0, 90.0, 90.0),
        style: EntryStyle {
            auto_size: false,
            font_size: 14.0,
            text_align: easyscanlate_model::TextAlign::Center,
            bg_radius: 12.0,
            bg_gradient: true,
            bg_gradient_a: [255, 0, 0, 255],
            bg_gradient_b: [0, 0, 255, 255],
            // The unified angle convention: 90 = left -> right.
            bg_gradient_angle: 90.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    }];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Pages fill the 250px content column flush at scale 2.5, so
    // the 10..90 image quad maps to logical 25..225 (device
    // 50..450 at scale factor 2). The readback's R/B order
    // varies by renderer, so the assertions stay swap-invariant.
    let sample = |x: u32, y: u32| -> [u8; 3] {
        let p = shot.get_pixel(x, y);
        // Un-swap BGRA readback into paint order (diagnostics only).
        [p[2], p[1], p[0]]
    };
    // Device 110/390 = logical 55/195: t = 0.15 and 0.85 along
    // the left-to-right ramp (the native gradient shader).
    let left = sample(110, 250);
    let right = sample(390, 250);
    let corner = sample(54, 54);

    let green_clear = |c: [u8; 3]| i32::from(c[1]) < 60;
    assert!(
        green_clear(left) && green_clear(right),
        "bubble paints opaque over the grey raster: {left:?} / {right:?}"
    );
    let red_swing = (i32::from(left[0]) - i32::from(right[0])).abs();
    let blue_swing = (i32::from(left[2]) - i32::from(right[2])).abs();
    assert!(
        red_swing > 120 && blue_swing > 120,
        "background sweeps the gradient, not one flat midpoint colour: {left:?} vs {right:?}"
    );
    let red_left = i32::from(left[0]) > i32::from(left[2]) + 120;
    let red_right = i32::from(right[0]) > i32::from(right[2]) + 120;
    assert!(
        red_left != red_right,
        "opposite ends keep opposite R/B dominance: {left:?} vs {right:?}"
    );
    let grey = |c: [u8; 3]| c.iter().all(|channel| (i32::from(*channel) - 70).abs() <= 8);
    assert!(
        grey(corner),
        "corner outside the background radius keeps the page raster: {corner:?}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn rounded_gradient_background_is_not_a_flat_midpoint() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the clipped-band geometry itself is asserted
    // cross-platform in viewer::text's unit suite.
}

/// Acceptance (VW-18 visual gate): an entry whose text is
/// empty or whitespace-only still paints its background box.
/// Iced filled the box before shaping; the old port keyed the
/// whole placement (background included) on non-empty shaped
/// text, so these entries vanished. Both entries use the
/// swap-invariant green fill, and the first one keeps its
/// rounded corner cut (the pixel just inside the box corner
/// stays on the page raster).
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn empty_text_overlay_still_paints_its_background() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("empty text overlay screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    let solid = |rgba: [u8; 4]| {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)),
        )]))
    };
    let page_raster = solid([70, 70, 70, 255]);
    let mut page = blank_page(0, 100.0, 100.0);
    page.image = Some(Arc::clone(&page_raster));
    page.thumb = Some(Arc::clone(&page_raster));
    let green_bubble = |id: u64, text: &str, quad: Quad| EntryTextData {
        id: EntryId(id),
        text: text.to_string(),
        quad,
        style: EntryStyle {
            bg_color: [0, 255, 0, 255],
            bg_radius: 10.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    };
    page.entries = vec![
        green_bubble(1, "", Quad::from_xyxy(10.0, 10.0, 90.0, 45.0)),
        green_bubble(2, "   ", Quad::from_xyxy(10.0, 55.0, 90.0, 90.0)),
    ];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Pages fill the 250 px content column at scale 2.5, so the
    // first box (image y 10..45) maps to device y 50..225 and
    // the second (55..90) to 275..450; x is 50..450 for both.
    let sample = |x: u32, y: u32| -> [u8; 3] {
        let p = shot.get_pixel(x, y);
        [p[0], p[1], p[2]]
    };
    let green = |c: [u8; 3]| c[1] > 180 && c[0] < 100 && c[2] < 100;
    let grey = |c: [u8; 3]| c.iter().all(|channel| (i32::from(*channel) - 70).abs() <= 8);
    let empty_center = sample(250, 135);
    let whitespace_center = sample(250, 360);
    assert!(
        green(empty_center),
        "empty text paints its background box: {empty_center:?}"
    );
    assert!(
        green(whitespace_center),
        "whitespace text paints its background box: {whitespace_center:?}"
    );
    let corner = sample(54, 54);
    assert!(
        grey(corner),
        "the empty entry keeps its rounded corner cut: {corner:?}"
    );
    let gap = sample(250, 250);
    assert!(
        grey(gap),
        "the page raster shows between the two boxes: {gap:?}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn empty_text_overlay_still_paints_its_background() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the empty placement is asserted cross-platform in
    // viewer::text's empty_text_entry_still_places_its_background.
}

/// Acceptance (VW-18, cross-platform): empty/whitespace
/// entries emit their background as native PaintQuads: a
/// solid quad carrying the entry's corner radius, and a
/// linear-gradient Background for the gradient entry rather
/// than a solid colour or clipped path bands. The quad bounds
/// also prove the empty entry got a placement at all (no
/// placement, no background).
#[gpui_kit::test]
fn empty_and_gradient_overlays_paint_native_background_quads(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{Hsla, Rgba, ScaledPixels};

    cx.update(init_app);
    let mut page = blank_page(0, 100.0, 200.0);
    page.entries = vec![
        EntryTextData {
            id: EntryId(1),
            text: String::new(),
            quad: Quad::from_xyxy(10.0, 10.0, 90.0, 45.0),
            style: EntryStyle {
                bg_color: [0, 255, 0, 255],
                bg_radius: 10.0,
                ..EntryStyle::default()
            },
            hide_text: false,
        },
        EntryTextData {
            id: EntryId(2),
            text: "   ".to_string(),
            quad: Quad::from_xyxy(10.0, 55.0, 90.0, 90.0),
            style: EntryStyle {
                bg_gradient: true,
                bg_gradient_a: [255, 0, 0, 255],
                bg_gradient_b: [0, 0, 255, 255],
                bg_gradient_angle: 90.0,
                bg_radius: 4.0,
                ..EntryStyle::default()
            },
            hide_text: false,
        },
    ];
    let pages = Rc::new(vec![page]);
    let state = cx.new(|_| ViewerState::new());
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| ViewerChromeHost {
        pages,
        state,
        mode: ManualToolMode::None,
        spans: Rc::new(Vec::new()),
        selected: None,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    // The 100 px page fills the 250 px content column at tile
    // scale 2.5; the window scale factor (2 in the test
    // platform) makes the painted quads device-space.
    let quads = vcx.update(|window, _cx| window.painted_quads());
    let green = Hsla::from(Rgba {
        r: 0.0,
        g: 1.0,
        b: 0.0,
        a: 1.0,
    });
    // paint_quad splits a rounded quad into an interior
    // (zero radii, clipped bounds) plus four border strips that
    // keep the full bounds and the corner radii, so assert on a
    // strip.
    let solid = quads
        .iter()
        .find(|quad| {
            quad.background.as_solid() == Some(green)
                && quad.corner_radii.top_left.as_f32() > 0.0
        })
        .expect("the empty entry paints a rounded solid background quad");
    assert_eq!(
        solid.corner_radii.top_left.as_f32(),
        50.0,
        "10 image px radius at 2.5 tile x 2 window scale"
    );
    assert_eq!(solid.corner_radii.bottom_right.as_f32(), 50.0);
    let expected = |y: f32| gpui_kit::Bounds {
        origin: point(ScaledPixels(50.0), ScaledPixels(y)),
        size: size(ScaledPixels(400.0), ScaledPixels(175.0)),
    };
    assert_eq!(solid.bounds, expected(50.0), "the empty entry's box");

    let gradient = quads
        .iter()
        .find(|quad| {
            quad.corner_radii.top_left.as_f32() > 0.0
                && !quad.background.is_transparent()
                && quad.background.as_solid().is_none()
        })
        .expect("the gradient entry paints a rounded linear-gradient background");
    assert_eq!(
        gradient.corner_radii.top_left.as_f32(),
        20.0,
        "4 image px radius at 2.5 tile x 2 window scale"
    );
    assert_eq!(gradient.bounds, expected(275.0), "the whitespace entry's box");
}

/// Acceptance (VW-18 visual gate): an upright background
/// gradient is the GPU linear-gradient shader, not 24 flat
/// bands. A red->blue left-to-right ramp across a 200 device
/// px bubble must step at most a few channel levels per pixel;
/// the old 24-band fill stepped ~21 levels at every band edge.
/// Channel order stays unasserted (the step of R-B is
/// swap-invariant).
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn background_gradient_is_smooth_not_banded() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("background gradient screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    let raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));
    let mut page = blank_page(0, 100.0, 100.0);
    page.image = Some(Arc::clone(&raster));
    page.thumb = Some(Arc::clone(&raster));
    page.entries = vec![EntryTextData {
        id: EntryId(1),
        // Empty text still places the box (VW-18); the gradient
        // itself is the assertion here.
        text: String::new(),
        quad: Quad::from_xyxy(10.0, 10.0, 90.0, 90.0),
        style: EntryStyle {
            bg_radius: 0.0,
            bg_gradient: true,
            bg_gradient_a: [255, 0, 0, 255],
            bg_gradient_b: [0, 0, 255, 255],
            bg_gradient_angle: 90.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    }];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Device x 50..450 is the 80 image-px box at scale 2.5/2;
    // stay clear of the 2 px edge AA and walk the ramp.
    let y = 250;
    let side = |x: u32| -> i32 {
        let p = shot.get_pixel(x, y);
        i32::from(p[0]) - i32::from(p[2])
    };
    let mut max_step = 0_i32;
    let mut previous = side(60);
    for x in 61..440 {
        let current = side(x);
        max_step = max_step.max((current - previous).abs());
        previous = current;
    }
    let swing = (side(60) - side(439)).abs();
    assert!(
        swing > 300,
        "the ramp spans the stops ({swing} R/B levels)"
    );
    assert!(
        max_step <= 8,
        "the gradient is a continuous ramp, not 24 hard bands (max adjacent step {max_step})"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn background_gradient_is_smooth_not_banded() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the native-gradient branch is selected cross-platform
    // in viewer::text's is_axis_aligned unit suite.
}

/// Acceptance (VW-18 visual gate): the text gradient is
/// sampled over the shaped text block, not the entry box. A
/// 14 px glyph centred in a 180 image-px-tall box must still
/// show the full red->blue ramp across its own ink; sampling
/// the box compressed the glyph's 16.8 px block into the
/// middle ~9% of the ramp (near-purple everywhere), so every
/// ink pixel failed the dominance check. Channel order stays
/// unasserted.
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn text_gradient_spans_the_shaped_block_in_a_tall_box() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("text block gradient screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    let raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));
    let mut page = blank_page(0, 100.0, 200.0);
    page.image = Some(Arc::clone(&raster));
    page.thumb = Some(Arc::clone(&raster));
    page.entries = vec![EntryTextData {
        id: EntryId(1),
        text: "H".to_string(),
        quad: Quad::from_xyxy(10.0, 10.0, 90.0, 190.0),
        style: EntryStyle {
            auto_size: false,
            font_size: 14.0,
            line_height: 1.2,
            text_align: easyscanlate_model::TextAlign::Center,
            bg_color: [0, 0, 0, 0],
            text_gradient: true,
            gradient_a: [255, 0, 0, 255],
            gradient_b: [0, 0, 255, 255],
            gradient_angle: 180.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    }];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // The 100x200 page is 250x500 logical at scale 2.5; the
    // 16.8 image-px line block is 42 logical (84 device) px,
    // centred at image y 100 (device y 500). Grey raster has
    // R=B, so a strong |R-B| marks gradient ink.
    let mut rows: Vec<(u32, u32)> = Vec::new();
    for y in 430..580 {
        let mut first = 0_u32;
        let mut second = 0_u32;
        for x in 60..440 {
            let p = shot.get_pixel(x, y);
            let side = i32::from(p[0]) - i32::from(p[2]);
            if side.abs() > 60 {
                if side > 0 {
                    first += 1;
                } else {
                    second += 1;
                }
            }
        }
        if first + second >= 3 {
            rows.push((first, second));
        }
    }
    assert!(
        rows.len() > 30,
        "the small glyph paints gradient ink rows ({} rows)",
        rows.len()
    );
    let band = (rows.len() / 4).max(1);
    let sum = |slice: &[(u32, u32)]| -> (u32, u32) {
        slice
            .iter()
            .fold((0_u32, 0_u32), |(a, b), (first, second)| {
                (a + first, b + second)
            })
    };
    let (top_first, top_second) = sum(&rows[..band]);
    let (bottom_first, bottom_second) = sum(&rows[rows.len() - band..]);
    assert!(
        top_first.max(top_second) > 50,
        "top ink rows carry the first stop: {top_first}/{top_second}"
    );
    assert!(
        bottom_first.max(bottom_second) > 50,
        "bottom ink rows carry the second stop: {bottom_first}/{bottom_second}"
    );
    assert!(
        top_first > top_second && bottom_second > bottom_first,
        "the block-width ramp flips inside the small glyph: top {top_first}/{top_second}, \
         bottom {bottom_first}/{bottom_second}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn text_gradient_spans_the_shaped_block_in_a_tall_box() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); text_block_rect and the sampled cells are asserted
    // cross-platform in viewer::text's unit suite.
}

/// Acceptance (VW-16 visual gate): the gradient text fill
/// sweeps inside one glyph instead of taking one flat colour
/// sampled at the glyph centre. A single large "A" painted
/// with a red->blue top-to-bottom gradient must show one R/B
/// dominance at the top of its ink and the opposite at the
/// bottom; the old per-glyph sample painted the whole glyph
/// the centre colour (no dominance anywhere), so the gate
/// fails on it. Channel order stays unasserted: the test
/// only compares which side channel wins, at both ends.
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn gradient_text_sweeps_inside_one_glyph() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("gradient text screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    // Production bootstrap (not bare gpui_kit::init): registers the
    // bundled entry faces, so the glyph shapes and paints.
    cx.update(init_app);

    let raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));
    let mut page = blank_page(0, 100.0, 100.0);
    page.image = Some(Arc::clone(&raster));
    page.thumb = Some(Arc::clone(&raster));
    page.entries = vec![EntryTextData {
        id: EntryId(1),
        text: "A".to_string(),
        // 80x48 image px: the fixed 48px line (1.0 line height)
        // nearly fills the box, so one glyph spans most of the
        // gradient's 0..1 range.
        quad: Quad::from_xyxy(10.0, 10.0, 90.0, 58.0),
        style: EntryStyle {
            auto_size: false,
            font_size: 48.0,
            line_height: 1.0,
            text_align: easyscanlate_model::TextAlign::Center,
            bg_color: [0, 0, 0, 0],
            text_gradient: true,
            gradient_a: [255, 0, 0, 255],
            gradient_b: [0, 0, 255, 255],
            // The unified angle convention: 180 = top -> bottom.
            gradient_angle: 180.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    }];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Pages fill the 250px content column flush at scale 2.5, so
    // the 10..90 x 10..58 image quad maps to device 50..450 x
    // 50..290 at scale factor 2. Gradient ink is strongly
    // chromatic (one side channel beats the other); the page's
    // grey raster and the flat midpoint purple (equal channels)
    // are not. Rows are the ink rows, so a missing glyph fails
    // on the row count instead of passing vacuously.
    let mut rows: Vec<(u32, u32)> = Vec::new();
    for y in 50..290 {
        let mut first = 0_u32;
        let mut second = 0_u32;
        for x in 50..450 {
            let p = shot.get_pixel(x, y);
            let side = i32::from(p[0]) - i32::from(p[2]);
            if side.abs() > 60 && p[1] < 90 {
                if side > 0 {
                    first += 1;
                } else {
                    second += 1;
                }
            }
        }
        if first + second >= 3 {
            rows.push((first, second));
        }
    }
    assert!(
        rows.len() > 60,
        "the entry paints a tall gradient glyph ({} ink rows)",
        rows.len()
    );
    let band = rows.len() / 5;
    let sum = |slice: &[(u32, u32)]| -> (u32, u32) {
        slice
            .iter()
            .fold((0_u32, 0_u32), |(a, b), (first, second)| {
                (a + first, b + second)
            })
    };
    let (top_first, top_second) = sum(&rows[..band]);
    let (bottom_first, bottom_second) = sum(&rows[rows.len() - band..]);
    assert!(
        top_first.max(top_second) > 100 && top_first != top_second,
        "top ink rows carry the gradient's first stop: {top_first}/{top_second}"
    );
    assert!(
        bottom_first.max(bottom_second) > 100 && bottom_first != bottom_second,
        "bottom ink rows carry the gradient's second stop: {bottom_first}/{bottom_second}"
    );
    assert!(
        (top_first > top_second) != (bottom_first > bottom_second),
        "the gradient flips dominance inside one glyph: top {top_first}/{top_second}, \
         bottom {bottom_first}/{bottom_second}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn gradient_text_sweeps_inside_one_glyph() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the cell grid, mask mapping and glyph gating are
    // asserted cross-platform in viewer::text's unit suite.
}

/// Acceptance (VW-17 visual gate): Iced stroked the glyph
/// outline, giving a centred stroke; the pinned gpui-pre has
/// no glyph-outline API, so the port paints the accepted
/// eight-tap halo instead (P8 audit section 4). A large "H"
/// with a 12-image-px magenta stroke over a green fill must
/// therefore show stroke ink on all four sides of the fill's
/// ink box, roughly half the stroke width away: a halo copy
/// per cardinal direction, not a shadow or a fill tint. The
/// test does not assert joins or scalloping; those are the
/// recorded primitive residual. Colours are channel-order
/// safe (magenta keeps R=B under an R/B swap, green is
/// symmetric).
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn outline_stroke_halo_rings_glyph_ink() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("outline stroke screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    // Production bootstrap (not bare gpui_kit::init): registers the
    // bundled entry faces, so the glyph shapes and paints.
    cx.update(init_app);

    let raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));
    let mut page = blank_page(0, 100.0, 100.0);
    page.image = Some(Arc::clone(&raster));
    page.thumb = Some(Arc::clone(&raster));
    page.entries = vec![EntryTextData {
        id: EntryId(1),
        text: "H".to_string(),
        // 80x80 image px at scale 2.5: a 100 px line, centred
        // with room for the 30 px halo on every side.
        quad: Quad::from_xyxy(10.0, 10.0, 90.0, 90.0),
        style: EntryStyle {
            auto_size: false,
            font_size: 40.0,
            line_height: 1.0,
            text_align: easyscanlate_model::TextAlign::Center,
            bg_color: [0, 0, 0, 0],
            text_color: [0, 255, 0, 255],
            stroke_color: [255, 0, 255, 255],
            stroke_width: 12.0,
            ..EntryStyle::default()
        },
        hide_text: false,
    }];
    let pages = Rc::new(vec![page]);
    let state = cx.update(|app| app.new(|_| ViewerState::new()));
    let window = cx
        .open_window(size(px(260.0), px(300.0)), move |_window, app| {
            app.new(|_| ViewerChromeHost {
                pages,
                state,
                mode: ManualToolMode::None,
                spans: Rc::new(Vec::new()),
                selected: None,
            })
        })
        .expect("headless viewer window opens");
    let any_window: gpui_kit::AnyWindowHandle = window.into();
    cx.update_window(any_window, |_, window, app| {
        window.render_frame(app);
    })
    .expect("frame renders");
    let shot = cx
        .capture_screenshot(any_window)
        .expect("screenshot captures with a renderer");

    // Pages fill the 250 px content column flush at scale 2.5, so
    // the 10..90 image quad maps to device 50..450 at scale
    // factor 2. The 12 image-px stroke is 30 logical px wide, so
    // its halo copies sit 15 logical px (30 device px) from the
    // fill.
    let is_fill = |p: [u8; 4]| p[1] > 180 && p[0] < 120 && p[2] < 120;
    let is_stroke = |p: [u8; 4]| p[0] > 180 && p[2] > 180 && p[1] < 120;
    let mut fill_pixels = 0_u64;
    let mut stroke_pixels = 0_u64;
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (u32::MAX, u32::MAX, 0_u32, 0_u32);
    for y in 50..450 {
        for x in 50..450 {
            let p = shot.get_pixel(x, y);
            let p = [p[0], p[1], p[2], p[3]];
            if is_fill(p) {
                fill_pixels += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            if is_stroke(p) {
                stroke_pixels += 1;
            }
        }
    }
    assert!(
        fill_pixels > 500,
        "the glyph fill paints ({fill_pixels} px)"
    );
    assert!(
        stroke_pixels > 1000,
        "the stroke halo paints around the fill ({stroke_pixels} px)"
    );
    assert!(
        min_x < max_x && min_y < max_y,
        "the fill has an ink box: {min_x},{min_y}..{max_x},{max_y}"
    );

    // Halo copies at +-d put stroke ink outside every edge of the
    // fill box (d = 30 device px); sample the 28 px just outside
    // each edge, skipping the 2 px adjacent to the fill.
    let band = 28_u32;
    let mut above = 0_u64;
    let mut below = 0_u64;
    let mut left = 0_u64;
    let mut right = 0_u64;
    let stroke_at = |x: u32, y: u32| {
        let p = shot.get_pixel(x, y);
        is_stroke([p[0], p[1], p[2], p[3]])
    };
    for y in min_y.saturating_sub(band)..min_y.saturating_sub(2) {
        for x in min_x..=max_x {
            if stroke_at(x, y) {
                above += 1;
            }
        }
    }
    for y in (max_y + 2)..(max_y + band).min(450) {
        for x in min_x..=max_x {
            if stroke_at(x, y) {
                below += 1;
            }
        }
    }
    for x in min_x.saturating_sub(band)..min_x.saturating_sub(2) {
        for y in min_y..=max_y {
            if stroke_at(x, y) {
                left += 1;
            }
        }
    }
    for x in (max_x + 2)..(max_x + band).min(450) {
        for y in min_y..=max_y {
            if stroke_at(x, y) {
                right += 1;
            }
        }
    }
    for (side, count) in [
        ("above", above),
        ("below", below),
        ("left", left),
        ("right", right),
    ] {
        assert!(
            count > 50,
            "the stroke halo covers the {side} edge of the fill: {count} px"
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn outline_stroke_halo_rings_glyph_ink() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the eight-tap ring is asserted cross-platform in
    // viewer::text's unit suite.
}

/// Acceptance (VW-04 visual gate): a page with no decoded
/// tier paints an opaque muted tile with the legacy 16px
/// centered label, and a failed thumb decode paints the
/// danger-tinted surface with "Failed to load" -- not the
/// same translucent blank quad in both states. The theme
/// roles are set to R/B-swap-invariant test colours: muted
/// white (opaque loading surface), muted foreground black
/// (loading label), danger green (failure tint) and danger
/// foreground green (failed label). The real dark-red
/// composition of muted + danger is pinned cross-platform
/// in paint_pages' unit test.
///
/// Pixel capture needs a real headless renderer (Linux
/// WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn viewer_placeholder_labels_and_failed_tint_are_visible() {
    use gpui_kit::Rgba;
    use gpui_kit::component::Theme;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("viewer placeholder screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    // Swap-invariant roles (the readback's R/B order varies
    // by renderer): the loading tile is white, its label
    // black; the failure tint mixes green into that white
    // and the failed label is pure green. Black/white/green
    // read the same in paint or readback order.
    let color = |r: f32, g: f32, b: f32| -> gpui_kit::Hsla {
        Rgba { r, g, b, a: 1.0 }.into()
    };
    cx.update(|app| {
        Theme::update(app, |theme| {
            theme.background = color(0.0, 0.0, 0.0);
            theme.muted = color(1.0, 1.0, 1.0);
            theme.muted_foreground = color(0.0, 0.0, 0.0);
            theme.danger = color(0.0, 1.0, 0.0);
            theme.danger_foreground = color(0.0, 1.0, 0.0);
        });
    });

    let loading_pages = Rc::new(vec![blank_page(0, 100.0, 100.0)]);
    let mut failed_page = blank_page(1, 100.0, 100.0);
    failed_page.thumb_failed = true;
    let failed_pages = Rc::new(vec![failed_page]);

    let mut capture = |cx: &mut gpui_kit::HeadlessAppContext,
                       pages: Rc<Vec<PageView>>|
     -> image::RgbaImage {
        let state = cx.update(|app| app.new(|_| ViewerState::new()));
        let window = cx
            .open_window(size(px(260.0), px(300.0)), move |_window, app| {
                app.new(|_| ViewerChromeHost {
                    pages,
                    state,
                    mode: ManualToolMode::None,
                    spans: Rc::new(Vec::new()),
                    selected: None,
                })
            })
            .expect("headless viewer window opens");
        let any_window: gpui_kit::AnyWindowHandle = window.into();
        cx.update_window(any_window, |_, window, app| {
            window.render_frame(app);
        })
        .expect("frame renders");
        cx.capture_screenshot(any_window)
            .expect("screenshot captures with a renderer")
    };

    let loading = capture(&mut cx, loading_pages);
    let failed = capture(&mut cx, failed_pages);

    let sample = |img: &image::RgbaImage, x: u32, y: u32| -> [u8; 3] {
        let p = img.get_pixel(x, y);
        // Un-swap BGRA readback into paint order (diagnostics only).
        [p[2], p[1], p[0]]
    };

    // Pages fill the 250px column flush at 250px tall; the
    // window renders at scale 2, so the tile spans device
    // 0..500 and its centre is (250,250). Sample a corner
    // clear of the centered label.
    let loading_bg = sample(&loading, 20, 20);
    let failed_bg = sample(&failed, 20, 20);
    let white = |c: [u8; 3]| c.iter().all(|channel| *channel > 240);
    // White (255) + green (0,255,0) at 18%: (209,255,209);
    // green stays the max channel in either readback order.
    let tinted = |c: [u8; 3]| {
        c[1] > 240 && c[0] > 170 && c[0] < 240 && c[2] > 170 && c[2] < 240
    };
    assert!(
        white(loading_bg),
        "loading tile is the opaque muted surface: {loading_bg:?}"
    );
    assert!(
        tinted(failed_bg),
        "failed tile carries the danger tint: {failed_bg:?}"
    );

    // Locate the label ink inside the tile: present, several
    // glyphs wide, 16px-scale tall, and centered on the tile.
    let ink_box = |img: &image::RgbaImage,
                   owner: &dyn Fn([u8; 3]) -> bool|
     -> Option<(u32, u32, u32, u32, u32)> {
        let (mut min_x, mut min_y, mut max_x, mut max_y, mut count) =
            (u32::MAX, u32::MAX, 0, 0, 0u32);
        for y in 0..500u32 {
            for x in 0..500u32 {
                if owner(sample(img, x, y)) {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        }
        (count > 0).then_some((min_x, min_y, max_x, max_y, count))
    };
    let black = |c: [u8; 3]| c.iter().all(|channel| *channel < 60);
    let green = |c: [u8; 3]| c[1] > 200 && c[0] < 60 && c[2] < 60;
    let loading_ink = ink_box(&loading, &black).expect("Loading... label paints");
    let failed_ink = ink_box(&failed, &green).expect("Failed to load label paints");
    for (name, ink) in [("loading", loading_ink), ("failed", failed_ink)] {
        let (min_x, min_y, max_x, max_y, count) = ink;
        assert!(
            count > 150,
            "{name} label has visible glyphs: {count} px"
        );
        assert!(
            max_x - min_x > 60,
            "{name} label spans several glyphs: {min_x}..{max_x}"
        );
        let height = max_y - min_y;
        assert!(
            (8..=48).contains(&height),
            "{name} label is 16px-scale text: {height} px tall"
        );
        let centre_x = (min_x + max_x) / 2;
        let centre_y = (min_y + max_y) / 2;
        assert!(
            centre_x.abs_diff(250) <= 20 && centre_y.abs_diff(250) <= 20,
            "{name} label is centered on the tile: ({centre_x},{centre_y})"
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn viewer_placeholder_labels_and_failed_tint_are_visible() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the surface/label maths itself is asserted
    // cross-platform in paint_pages' unit suite.
}

/// Manual-banner host for the VW-01 visual gate: a fixed
/// 640x180 window holding the production ManualBanner over a
/// supplied mode/count/busy snapshot, recording each action
/// the banner reports in order.
struct ManualBannerHost {
    mode: ManualToolMode,
    count: usize,
    busy: bool,
    recorded: Rc<RefCell<Vec<&'static str>>>,
}

impl gpui_kit::Render for ManualBannerHost {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::{ParentElement as _, Styled as _, div};
        let recorded = self.recorded.clone();
        let start_recorded = recorded.clone();
        let reset_recorded = recorded.clone();
        div()
            .w(px(640.0))
            .h(px(180.0))
            .child(ManualBanner::new(
                self.mode,
                self.count,
                self.busy,
                Rc::new(move |_event, _window, _cx| {
                    start_recorded.borrow_mut().push("start");
                }),
                Rc::new(move |_event, _window, _cx| {
                    reset_recorded.borrow_mut().push("reset");
                }),
                Rc::new(move |_event, _window, _cx| {
                    recorded.borrow_mut().push("cancel");
                }),
            ))
    }
}

/// Acceptance (VW-01 visual gate): the manual-mode card is the
/// legacy 420px panel surface with Start/Reset/Cancel, and the
/// legacy gates leave Start/Reset inert with no selection or
/// while a bulk run is busy; Cancel always reports.
#[gpui_kit::test]
fn manual_banner_draws_legacy_card_and_dispatches(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::manual_banner::{
        MANUAL_BANNER_CANCEL_SELECTOR, MANUAL_BANNER_RESET_SELECTOR, MANUAL_BANNER_SELECTOR,
        MANUAL_BANNER_START_SELECTOR, MANUAL_BANNER_WIDTH,
    };
    use gpui_kit::{Modifiers, MouseButton};

    fn mount<'a>(
        cx: &'a mut gpui_kit::TestAppContext,
        mode: ManualToolMode,
        count: usize,
        busy: bool,
    ) -> (Rc<RefCell<Vec<&'static str>>>, &'a mut gpui_kit::VisualTestContext) {
        let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| ManualBannerHost {
            mode,
            count,
            busy,
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        (recorded, vcx)
    }

    fn click(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("action is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    cx.update(init_app);
    let (recorded, vcx) = mount(cx, ManualToolMode::Inpaint, 2, false);
    let bounds = vcx
        .debug_bounds(MANUAL_BANNER_SELECTOR)
        .expect("manual banner is drawn");
    let width = f32::from(bounds.size.width);
    assert!(
        (width - MANUAL_BANNER_WIDTH).abs() <= 2.0,
        "manual banner is the legacy 420px card: {width}"
    );
    click(vcx, MANUAL_BANNER_START_SELECTOR);
    click(vcx, MANUAL_BANNER_RESET_SELECTOR);
    click(vcx, MANUAL_BANNER_CANCEL_SELECTOR);
    assert_eq!(recorded.borrow().as_slice(), ["start", "reset", "cancel"]);
}

/// Acceptance (VW-01 gates): with no selection Start and Reset
/// are inert and Cancel alone reports; a bulk run blocks Start
/// but not Reset, as in the legacy on_press_maybe gates.
#[gpui_kit::test]
fn manual_banner_gates_actions(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::manual_banner::{
        MANUAL_BANNER_CANCEL_SELECTOR, MANUAL_BANNER_RESET_SELECTOR, MANUAL_BANNER_START_SELECTOR,
    };
    use gpui_kit::{Modifiers, MouseButton};

    fn mount<'a>(
        cx: &'a mut gpui_kit::TestAppContext,
        count: usize,
        busy: bool,
    ) -> (Rc<RefCell<Vec<&'static str>>>, &'a mut gpui_kit::VisualTestContext) {
        let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let host_recorded = recorded.clone();
        let (_host, vcx) = cx.add_window_view(move |_, _cx| ManualBannerHost {
            mode: ManualToolMode::Ocr,
            count,
            busy,
            recorded: host_recorded,
        });
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
        (recorded, vcx)
    }

    fn click(cx: &mut gpui_kit::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("action is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    cx.update(init_app);
    let (recorded, vcx) = mount(cx, 0, false);
    click(vcx, MANUAL_BANNER_START_SELECTOR);
    click(vcx, MANUAL_BANNER_RESET_SELECTOR);
    click(vcx, MANUAL_BANNER_CANCEL_SELECTOR);
    assert_eq!(
        recorded.borrow().as_slice(),
        ["cancel"],
        "no Start or Reset without a selection"
    );
}

/// Acceptance (VW-01 busy gate): a bulk run blocks Start but
/// leaves Reset available, so pending spans can be discarded.
#[gpui_kit::test]
fn manual_banner_blocks_start_while_busy(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::manual_banner::{
        MANUAL_BANNER_RESET_SELECTOR, MANUAL_BANNER_START_SELECTOR,
    };
    use gpui_kit::{Modifiers, MouseButton};

    cx.update(init_app);
    let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let host_recorded = recorded.clone();
    let (_host, vcx) = cx.add_window_view(move |_, _cx| ManualBannerHost {
        mode: ManualToolMode::Ocr,
        count: 2,
        busy: true,
        recorded: host_recorded,
    });
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.run_until_parked();

    for selector in [MANUAL_BANNER_START_SELECTOR, MANUAL_BANNER_RESET_SELECTOR] {
        let bounds = vcx.debug_bounds(selector).expect("action is drawn");
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
    }
    assert_eq!(
        recorded.borrow().as_slice(),
        ["reset"],
        "a bulk run blocks Start but not Reset"
    );
}

/// Debug selector for the instrumented save-menu item the VW-05
/// host supplies: asserts the popover opens at the chip's right
/// without depending on the production menu labels.
const QUICK_ACTIONS_TEST_ITEM_SELECTOR: &str = "viewer-quick-actions-test-item";

/// The test save menu: one fixed-size instrumented item, so the
/// drop-down anchor can be measured (the production menu builder
/// is exercised by the app, not by this visual host).
fn quick_actions_test_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    _window: &mut gpui_kit::Window,
    _cx: &mut gpui_kit::Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    use gpui_kit::{InteractiveElement as _, Styled as _, div};
    menu.item(gpui_kit::component::menu::PopupMenuItem::element(
        |_, _| {
            div()
                .debug_selector(|| QUICK_ACTIONS_TEST_ITEM_SELECTOR.to_string())
                .w(px(80.0))
                .h(px(20.0))
        },
    ))
}

/// Quick-actions host for the VW-05 gate: the production
/// ViewerElement over white pages plus the production QuickActions
/// column, positioned by the production current-pane helpers (the
/// editor's composition: inset from the current pane's bottom-left,
/// hidden in manual modes and over Compare's original pane).
struct QuickActionsHost {
    pages: Rc<Vec<PageView>>,
    state: gpui_kit::Entity<ViewerState>,
    compare: CompareConfig,
    mode: ManualToolMode,
    width: f32,
    height: f32,
    recorded: Rc<RefCell<Vec<&'static str>>>,
}

impl gpui_kit::Render for QuickActionsHost {
    fn render(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use easyscanlate_gpui::features::project::viewer::compare::PaneKind;
        use easyscanlate_gpui::features::project::viewer::quick_actions::{
            self, QUICK_ACTIONS_INSET, QuickActions,
        };
        use gpui_kit::{ParentElement as _, Styled as _, div};

        let recorded = self.recorded.clone();
        let top_recorded = recorded.clone();
        let bottom_recorded = recorded.clone();
        let mut root = div()
            .relative()
            .w(px(self.width))
            .h(px(self.height))
            .bg(gpui_kit::component::Theme::global(cx).background)
            .child(
                ViewerElement::new(
                    self.pages.clone(),
                    self.state.clone(),
                    self.mode,
                    Rc::new(Vec::new()),
                )
                .with_compare_config(self.compare),
            );
        if quick_actions::visible_for(self.compare, PaneKind::Current) {
            let rem = window.rem_size();
            let pane_left = self
                .state
                .read(cx)
                .viewport_bounds()
                .map(|viewport| {
                    quick_actions::current_pane_left(viewport, self.compare.effective_mode())
                })
                .unwrap_or_else(|| px(0.0));
            let inset = QUICK_ACTIONS_INSET.to_pixels(rem);
            let left = px(f32::from(pane_left) + f32::from(inset));
            root = root.child(
                div()
                    .absolute()
                    .left(left)
                    .bottom(inset)
                    .child(QuickActions::new(
                        Rc::new(move |_event, _window, _cx| {
                            top_recorded.borrow_mut().push("top");
                        }),
                        Rc::new(move |_event, _window, _cx| {
                            bottom_recorded.borrow_mut().push("bottom");
                        }),
                        Rc::new(quick_actions_test_menu),
                    )),
            );
        }
        root
    }
}

/// Acceptance (VW-05 visual geometry): the quick actions are the
/// legacy column -- a 36px circle, the 84x32 Save chip and a 36px
/// circle, 8px apart and 12px inset from the current pane's
/// bottom-left -- and the clicks report Up/Down while Save opens
/// its menu at the chip's right, not below it.
#[gpui_kit::test]
fn quick_actions_match_the_legacy_column(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::quick_actions::{
        QUICK_ACTIONS_BOTTOM_SELECTOR, QUICK_ACTIONS_CIRCLE, QUICK_ACTIONS_GAP,
        QUICK_ACTIONS_INSET, QUICK_ACTIONS_SAVE_HEIGHT, QUICK_ACTIONS_SAVE_SELECTOR,
        QUICK_ACTIONS_SAVE_WIDTH, QUICK_ACTIONS_SELECTOR, QUICK_ACTIONS_TOP_SELECTOR,
    };
    use gpui_kit::{Modifiers, MouseButton};

    cx.update(init_app);
    let state = cx.new(|_| ViewerState::new());
    let recorded: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let host_recorded = recorded.clone();
    let (_host, vcx) = cx.add_window_view(move |_, _cx| QuickActionsHost {
        pages: Rc::new(vec![blank_page(0, 100.0, 400.0)]),
        state,
        compare: CompareConfig::default(),
        mode: ManualToolMode::None,
        width: 300.0,
        height: 300.0,
        recorded: host_recorded,
    });
    // Production Root copies the theme base font (12pt) into the
    // window rem; the bare test host must set it explicitly.
    vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
    for _ in 0..2 {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }

    // The window rem is the theme base font; design rems resolve
    // to the legacy Iced pixels at the 12pt base and scale with the
    // application zoom, so the ratios are pinned rather than the
    // absolute pixels.
    let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
    let inset = QUICK_ACTIONS_INSET.0 * rem;
    let circle = QUICK_ACTIONS_CIRCLE.0 * rem;
    let gap = QUICK_ACTIONS_GAP.0 * rem;
    let save_w = QUICK_ACTIONS_SAVE_WIDTH.0 * rem;
    let save_h = QUICK_ACTIONS_SAVE_HEIGHT.0 * rem;
    let at_base = |value: f32| value * 12.0 / rem;
    assert!(approx(at_base(inset), 12.0), "legacy 12px inset at the 12pt base: {inset}");
    assert!(approx(at_base(circle), 36.0), "legacy 36px circles: {circle}");
    assert!(approx(at_base(save_w), 84.0), "legacy 84px Save chip: {save_w}");
    assert!(approx(at_base(save_h), 32.0), "legacy 32px Save chip: {save_h}");
    assert!(approx(at_base(gap), 8.0), "legacy 8px gap: {gap}");

    let column = vcx
        .debug_bounds(QUICK_ACTIONS_SELECTOR)
        .expect("quick actions draw");
    let top = vcx
        .debug_bounds(QUICK_ACTIONS_TOP_SELECTOR)
        .expect("GoTop draws");
    let save = vcx
        .debug_bounds(QUICK_ACTIONS_SAVE_SELECTOR)
        .expect("Save draws");
    let bottom = vcx
        .debug_bounds(QUICK_ACTIONS_BOTTOM_SELECTOR)
        .expect("GoBottom draws");

    let total = circle * 2.0 + save_h + gap * 2.0;
    assert!(
        approx(f32::from(column.size.width), save_w),
        "the column is as wide as the Save chip: {:?}",
        column.size
    );
    assert!(
        approx(f32::from(column.size.height), total),
        "the column stacks circle, Save, circle with two gaps: {:?}",
        column.size
    );
    for (name, rect, want_w, want_h) in [
        ("GoTop", top, circle, circle),
        ("Save", save, save_w, save_h),
        ("GoBottom", bottom, circle, circle),
    ] {
        assert!(
            approx(f32::from(rect.size.width), want_w)
                && approx(f32::from(rect.size.height), want_h),
            "{name} is the legacy {want_w}x{want_h}: {:?}",
            rect.size
        );
        assert!(
            approx(f32::from(rect.origin.x), f32::from(column.origin.x)),
            "{name} is left-aligned with the column"
        );
    }
    assert!(
        approx(
            f32::from(save.origin.y),
            f32::from(column.origin.y) + circle + gap
        ),
        "Save follows the GoTop circle and one gap"
    );
    assert!(
        approx(
            f32::from(bottom.origin.y),
            f32::from(save.origin.y) + save_h + gap
        ),
        "GoBottom follows Save and one gap"
    );
    assert!(
        approx(
            f32::from(bottom.origin.y + bottom.size.height),
            f32::from(column.origin.y + column.size.height)
        ),
        "GoBottom closes the column"
    );
    assert!(
        approx(
            300.0 - f32::from(bottom.origin.y + bottom.size.height),
            inset
        ),
        "the column sits the legacy 12px above the pane bottom"
    );

    let click = |vcx: &mut gpui_kit::VisualTestContext, target: gpui_kit::Point<gpui_kit::Pixels>| {
        vcx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
    };
    click(vcx, top.center());
    click(vcx, bottom.center());
    assert_eq!(
        recorded.borrow().as_slice(),
        ["top", "bottom"],
        "Up and Down report their jump intents"
    );

    // Save opens the menu: the instrumented item's origin lies to
    // the chip's right and vertically overlaps the chip (the before
    // frame placed it below).
    click(vcx, save.center());
    for _ in 0..2 {
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.run_until_parked();
    }
    let item = vcx
        .debug_bounds(QUICK_ACTIONS_TEST_ITEM_SELECTOR)
        .expect("the save menu draws");
    assert!(
        f32::from(item.origin.x) >= f32::from(save.origin.x + save.size.width),
        "the menu opens at the chip's right: item {:?}, chip {:?}",
        item,
        save
    );
    assert!(
        f32::from(item.origin.y) < f32::from(save.origin.y + save.size.height)
            && f32::from(item.origin.y + item.size.height) > f32::from(save.origin.y),
        "the menu overlaps the chip vertically instead of opening below: {:?}",
        item
    );
}

/// Acceptance (VW-05 visibility): no quick actions in a manual mode,
/// none over Compare's original pane, and the column follows the
/// current pane's left edge in Compare (the legacy right-pane inset).
#[gpui_kit::test]
fn quick_actions_hide_in_manual_and_compare_original(cx: &mut gpui_kit::TestAppContext) {
    use easyscanlate_gpui::features::project::viewer::compare::PaneKind;
    use easyscanlate_gpui::features::project::viewer::quick_actions::{
        QUICK_ACTIONS_INSET, QUICK_ACTIONS_SELECTOR, current_pane_left, visible_for,
    };

    cx.update(init_app);

    // Pure predicate: the legacy show_overlay flags per pane.
    let view = CompareConfig::default();
    let compare = CompareConfig {
        mode: EditorViewMode::Compare,
        ..CompareConfig::default()
    };
    let manual = CompareConfig {
        manual_active: true,
        ..compare
    };
    assert!(visible_for(view, PaneKind::Current));
    assert!(
        !visible_for(view, PaneKind::Original),
        "the original pane never carries quick actions"
    );
    assert!(visible_for(compare, PaneKind::Current));
    assert!(!visible_for(compare, PaneKind::Original));
    assert!(
        !visible_for(manual, PaneKind::Current),
        "a manual mode hides the quick actions"
    );
    // The element publishes the current pane's bounds: the whole
    // viewport in View, the right 149px pane at a 300px viewer in
    // Compare (so its left edge is 149 + 2 = 151).
    assert_eq!(
        current_pane_left(bounds(0.0, 0.0, 300.0, 300.0), EditorViewMode::View),
        px(0.0),
        "View's current pane starts at the viewer origin"
    );
    assert_eq!(
        current_pane_left(bounds(151.0, 0.0, 149.0, 300.0), EditorViewMode::Compare),
        px(151.0),
        "Compare's current pane follows the 149px original plus the 2px gap"
    );

    fn mount<'a>(
        cx: &'a mut gpui_kit::TestAppContext,
        config: CompareConfig,
        mode: ManualToolMode,
    ) -> &'a mut gpui_kit::VisualTestContext {
        let state = cx.new(|_| ViewerState::new());
        let (_host, vcx) = cx.add_window_view(move |_, _cx| QuickActionsHost {
            pages: Rc::new(vec![blank_page(0, 100.0, 400.0)]),
            state,
            compare: config,
            mode,
            width: 300.0,
            height: 300.0,
            recorded: Rc::new(RefCell::new(Vec::new())),
        });
        vcx.update(|window, _cx| window.set_rem_size(px(12.0)));
        for _ in 0..2 {
            vcx.update(|window, cx| window.render_frame(cx));
            vcx.run_until_parked();
        }
        vcx
    }

    // Compare, not manual: the column rides the current pane.
    let vcx = mount(cx, compare, ManualToolMode::None);
    let column = vcx
        .debug_bounds(QUICK_ACTIONS_SELECTOR)
        .expect("Compare's current pane carries the column");
    let rem = f32::from(vcx.update(|window, _cx| window.rem_size()));
    let want_left = 151.0 + QUICK_ACTIONS_INSET.0 * rem;
    assert!(
        approx(f32::from(column.origin.x), want_left),
        "the column sits over the current pane, not the card's left edge: {:?}",
        column.origin
    );

    // Manual: hidden everywhere.
    let manual_vcx = mount(cx, manual, ManualToolMode::Inpaint);
    assert!(
        manual_vcx.debug_bounds(QUICK_ACTIONS_SELECTOR).is_none(),
        "a manual mode draws no quick actions"
    );
}

/// Acceptance (VW-05 visual gate): the quick actions paint the legacy
/// dark chrome only over the current pane. In Compare the original
/// pane's bottom-left stays the page raster, while the current pane
/// carries the two 36px circles and the 84x32 Save chip with its light
/// label ink; a manual mode paints none of them. Pixel capture needs a
/// real headless renderer (Linux WGPU), as in the gates above.
#[cfg(target_os = "linux")]
#[test]
fn quick_actions_paint_current_pane_only() {
    use easyscanlate_gpui::features::project::viewer::quick_actions::{
        QUICK_ACTIONS_CIRCLE, QUICK_ACTIONS_GAP, QUICK_ACTIONS_INSET, QUICK_ACTIONS_SAVE_HEIGHT,
        QUICK_ACTIONS_SAVE_WIDTH,
    };
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("quick-action screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    let white_raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255])),
    )]));
    let mut page = blank_page(0, 100.0, 400.0);
    page.image = Some(Arc::clone(&white_raster));
    page.thumb = Some(Arc::clone(&white_raster));
    page.full = Some(Arc::clone(&white_raster));
    let pages = Rc::new(vec![page]);

    let mut capture = |cx: &mut gpui_kit::HeadlessAppContext,
                       config: CompareConfig,
                       mode: ManualToolMode|
     -> (image::RgbaImage, gpui_kit::Pixels) {
        let state = cx.update(|app| app.new(|_| ViewerState::new()));
        let host_pages = pages.clone();
        let window = cx
            .open_window(size(px(260.0), px(300.0)), move |_window, app| {
                app.new(|_| QuickActionsHost {
                    pages: host_pages,
                    state,
                    compare: config,
                    mode,
                    width: 260.0,
                    height: 300.0,
                    recorded: Rc::new(RefCell::new(Vec::new())),
                })
            })
            .expect("headless viewer window opens");
        let any_window: gpui_kit::AnyWindowHandle = window.into();
        // The production Root resolves the 12pt theme base into the
        // window rem; the bare headless host sets it explicitly.
        cx.update_window(any_window, |_, window, _| window.set_rem_size(px(12.0)))
            .expect("window rem sets");
        // Two frames: the first measures the viewer, the second
        // places the column from that measurement.
        for _ in 0..2 {
            cx.update_window(any_window, |_, window, app| {
                window.render_frame(app);
            })
            .expect("frame renders");
        }
        let rem = cx
            .update_window(any_window, |_, window, _| window.rem_size())
            .expect("window rem reads");
        let shot = cx
            .capture_screenshot(any_window)
            .expect("screenshot captures with a renderer");
        (shot, rem)
    };

    let compare_config = CompareConfig {
        mode: EditorViewMode::Compare,
        ..CompareConfig::default()
    };
    let manual_config = CompareConfig {
        manual_active: true,
        ..compare_config
    };
    let (compare, rem) = capture(&mut cx, compare_config, ManualToolMode::None);
    let (manual, _) = capture(&mut cx, manual_config, ManualToolMode::Inpaint);
    assert_eq!(compare.width(), 520, "window renders at 2x logical");
    assert_eq!(compare.height(), 600);

    let rem = f32::from(rem);
    let inset = QUICK_ACTIONS_INSET.0 * rem;
    let circle = QUICK_ACTIONS_CIRCLE.0 * rem;
    let gap = QUICK_ACTIONS_GAP.0 * rem;
    let save_h = QUICK_ACTIONS_SAVE_HEIGHT.0 * rem;
    let save_w = QUICK_ACTIONS_SAVE_WIDTH.0 * rem;
    let total = circle * 2.0 + save_h + gap * 2.0;
    // Compare split at 260: pane 129, gap 2, current pane 131..260.
    let column_x = 131.0 + inset;
    let top_y = 300.0 - inset - total + circle / 2.0;
    let save_top = 300.0 - inset - total + circle + gap;
    let save_y = save_top + save_h / 2.0;
    let bottom_y = 300.0 - inset - circle / 2.0;

    let sample = |img: &image::RgbaImage, x: f32, y: f32| -> [u8; 3] {
        let p = img.get_pixel((x * 2.0) as u32, (y * 2.0) as u32);
        // Un-swap BGRA readback into paint order (diagnostics only).
        [p[2], p[1], p[0]]
    };
    let page_white = |c: [u8; 3]| c.iter().all(|channel| *channel > 230);
    // The 70% dark chrome over the white page composites to a
    // stable mid grey (R/B-swap invariant: all channels close).
    let dark_chip = |c: [u8; 3]| {
        c.iter().all(|channel| *channel > 60 && *channel < 160)
    };

    // Original pane: the page raster, no quick actions.
    let original = sample(&compare, 20.0, top_y);
    assert!(
        page_white(original),
        "Compare's original pane keeps the page raster at the quick-action inset: {original:?}"
    );

    // Current pane: the two circles and the Save chip sit on the dark
    // legacy chrome, inset 12px from its left edge.
    for (name, y) in [("GoTop", top_y), ("Save", save_y), ("GoBottom", bottom_y)] {
        let chip = sample(&compare, column_x + 6.0, y);
        assert!(
            dark_chip(chip),
            "{name} paints the dark viewer chrome over the current pane: {chip:?}"
        );
    }

    // The Save chip carries light label ink (the icon may be absent
    // from the headless asset set; the "Save" label always shapes).
    let (mut ink, mut inside) = (0u32, 0u32);
    for y in (save_top * 2.0) as u32..((save_top + save_h) * 2.0) as u32 {
        for x in (column_x * 2.0) as u32..((column_x + save_w) * 2.0) as u32 {
            let p = compare.get_pixel(x, y);
            inside += 1;
            if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                ink += 1;
            }
        }
    }
    assert!(inside > 0, "the Save chip samples a non-empty rect");
    assert!(
        ink > 20,
        "the Save chip paints light label ink over the dark chrome: {ink} px"
    );

    // Manual Compare: the mode forces View and hides every quick action.
    for (name, y) in [("GoTop", top_y), ("Save", save_y)] {
        let empty = sample(&manual, column_x + 6.0, y);
        assert!(
            page_white(empty),
            "a manual mode paints no {name} quick action: {empty:?}"
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn quick_actions_paint_current_pane_only() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the geometry, visibility and menu anchor are asserted
    // cross-platform in the interaction gates above.
}

/// Acceptance (VW-06 visual gate): the selected-entry outline
/// strokes the entry's rounded background path at the legacy 2px
/// width, under the glyphs (the text layer paints background ->
/// outline -> text), and every decoration disappears while the
/// inline editor hides the entry: no handle centres, no accent
/// frame, no outline. Iced drew the 2px rounded stroke with the
/// entry box and returned from draw_selection_decorations for
/// hide_text; the pre-fix GPUI painted a sharp 1px quad over the
/// text and kept the eight handles during editing. Pixel capture
/// needs a real headless renderer (Linux WGPU), as in the gates
/// above.
#[cfg(target_os = "linux")]
#[test]
fn selection_outline_is_rounded_two_px_and_hides_with_editing() {
    use gpui_kit::RenderImage;

    let has_renderer = matches!(
        gpui_kit::platform::current_headless_renderer(),
        Ok(Some(_renderer))
    );
    if !has_renderer {
        eprintln!("selection chrome screenshots skipped: no headless renderer on this runner");
        return;
    }

    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(init_app);

    // Pure green brand accent (R/B-swap invariant), like the
    // VW-03 gate; the page is a flat mid grey.
    let primary: gpui_kit::Hsla = gpui_kit::Rgba {
        r: 0.0,
        g: 1.0,
        b: 0.0,
        a: 1.0,
    }
    .into();
    cx.update(|app| {
        gpui_kit::component::Theme::update(app, |theme| {
            theme.primary = primary;
        });
    });
    let page_raster = Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(4, 4, image::Rgba([70, 70, 70, 255])),
    )]));

    let page = |hide_text: bool| {
        let mut page = blank_page(0, 100.0, 100.0);
        page.image = Some(Arc::clone(&page_raster));
        page.thumb = Some(Arc::clone(&page_raster));
        page.entries = vec![EntryTextData {
            id: EntryId(1),
            text: "A".to_string(),
            quad: Quad::from_xyxy(10.0, 10.0, 90.0, 90.0),
            style: EntryStyle {
                auto_size: false,
                font_size: 14.0,
                text_align: easyscanlate_model::TextAlign::Center,
                bg_radius: 12.0,
                ..EntryStyle::default()
            },
            hide_text,
        }];
        page
    };

    let mut capture = |cx: &mut gpui_kit::HeadlessAppContext,
                       hide_text: bool|
     -> image::RgbaImage {
        let pages = Rc::new(vec![page(hide_text)]);
        let state = cx.update(|app| app.new(|_| ViewerState::new()));
        let window = cx
            .open_window(size(px(260.0), px(300.0)), move |_window, app| {
                app.new(|_| ViewerChromeHost {
                    pages,
                    state,
                    mode: ManualToolMode::None,
                    spans: Rc::new(Vec::new()),
                    selected: Some(EntryId(1)),
                })
            })
            .expect("headless viewer window opens");
        let any_window: gpui_kit::AnyWindowHandle = window.into();
        cx.update_window(any_window, |_, window, app| {
            window.render_frame(app);
        })
        .expect("frame renders");
        cx.capture_screenshot(any_window)
            .expect("screenshot captures with a renderer")
    };

    let selected = capture(&mut cx, false);
    let editing = capture(&mut cx, true);

    // The 250px content column scales the 100px page 2.5x, so the
    // 10..90 image quad maps to logical 25..225 (device 50..450
    // at the 2x headless scale factor).
    let sample = |img: &image::RgbaImage, x: u32, y: u32| -> [u8; 3] {
        let p = img.get_pixel(x, y);
        // Un-swap BGRA readback into paint order (diagnostics only).
        [p[2], p[1], p[0]]
    };
    let brand_green = |c: [u8; 3]| {
        i32::from(c[1]) > 200 && i32::from(c[0]) < 80 && i32::from(c[2]) < 80
    };
    let white = |c: [u8; 3]| c.iter().all(|channel| *channel > 230);

    // Straight bottom edge: a 2px centered stroke spans logical
    // 224..226 (device 448..452), so both 449 and 451 are accent.
    // The pre-fix 1px stroke reached only device 450.
    for y in [449u32, 451] {
        let edge = sample(&selected, 300, y);
        assert!(
            brand_green(edge),
            "outline is the legacy 2px stroke at device y {y}: {edge:?}"
        );
    }
    let outside = sample(&selected, 300, 453);
    assert!(
        !brand_green(outside),
        "the stroke stops after the legacy 2px width: {outside:?}"
    );

    // Rounded corner: the 12 image-px radius is 30 logical px at
    // this zoom, so the background path's NW arc crosses the
    // diagonal around device (64..72) - outside the 8px handle
    // square - while the pre-fix sharp quad kept that interior at
    // the background fill, never the accent.
    let arc_green = (64..=72).any(|offset| {
        brand_green(sample(&selected, offset, offset))
    });
    assert!(
        arc_green,
        "the outline follows the rounded background path"
    );

    // Handles: the NW square is brand-accent framed with the legacy
    // white centre (VW-03), while the entry is idle. Device 43 is
    // the frame's outer column, clear of the white background box.
    let handle_frame = sample(&selected, 43, 50);
    assert!(
        brand_green(handle_frame),
        "idle selection paints the accent handle frame: {handle_frame:?}"
    );
    let handle = sample(&selected, 50, 50);
    assert!(white(handle), "idle selection paints the white handle: {handle:?}");

    // Inline editing: the canvas hides the outline and every
    // decoration (legacy hide_text early return).
    let green_pixels = editing
        .pixels()
        .filter(|p| brand_green([p[2], p[1], p[0]]))
        .count();
    assert_eq!(green_pixels, 0, "no selection chrome while inline-editing");
    let hidden_handle = sample(&editing, 43, 50);
    assert!(
        !brand_green(hidden_handle),
        "no handle frame while inline-editing: {hidden_handle:?}"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn selection_outline_is_rounded_two_px_and_hides_with_editing() {
    // Headless pixel capture needs the Linux WGPU renderer (see
    // above); the visibility predicate is asserted cross-platform
    // in element.rs's unit gate.
}
