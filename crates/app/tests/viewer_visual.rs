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


use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{EntryId, EntryStyle, ImageId, Quad};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Bounds, Pixels, point, px, size};

use easyscanlate_gpui::bootstrap::init_app;
use easyscanlate_gpui::features::project::commands::EditorViewMode;
use easyscanlate_gpui::features::project::toolbar::ManualToolMode;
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

/// Acceptance (VW-02): pages stack flush with only the
/// legacy 10px scrollbar gutter, so the tile column width
/// is 124 - 10 at every rem instead of shrinking with the
/// app zoom (ui/src/main_area/viewer/layout.rs).
#[test]
fn zoom_matrix_flush_pages_ignore_rem() {
    for rem in ZOOM_REMS {
        let pages = vec![blank_page(0, 100.0, 100.0)];
        let (_spans, _height, width) = layout_tiles(&pages, px(124.0));
        assert!(
            approx(f32::from(width), 114.0),
            "content width at rem {rem}: {width:?}"
        );
    }
}

/// Acceptance (VW-02): stacked tile geometry is rem-free.
/// Three 100x100 pages in a 124 px column: width 114,
/// each tile 114 tall, spans at 0/114/228 and content
/// height 342 at every base size.
#[test]
fn zoom_matrix_layout_tiles() {
    let pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 100.0, 100.0)).collect();
    for rem in ZOOM_REMS {
        let (spans, height, width) = layout_tiles(&pages, px(124.0));
        assert!(approx(f32::from(width), 114.0), "rem {rem} width {width:?}");
        assert_eq!(spans.len(), 3);
        for (index, span) in spans.iter().enumerate() {
            assert!(
                approx(f32::from(span.y), index as f32 * 114.0),
                "rem {rem} span {index} y {:?}",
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

/// Acceptance (VW-02 + #137): page geometry is rem-free, so
/// a zoom keeps the offset while still bumping the layout
/// revision (shaped overlay text must re-derive), and a
/// real column-width change restores the centre anchor.
/// Content that fits the viewport clamps the offset to zero.
#[test]
fn zoom_matrix_anchor_revision_and_clamp() {
    let pages: Vec<PageView> = (0..10).map(|id| blank_page(id, 100.0, 100.0)).collect();
    let frame = bounds(0.0, 0.0, 124.0, 224.0);
    let viewport_height = px(224.0);
    let content_at = |width: f32| layout_tiles(&pages, px(width)).1;

    let mut state = ViewerState::new();
    let content124 = content_at(124.0);
    assert_eq!(content124, px(1140.0), "ten 114px pages");
    let offset14 = state.resolve_offset_for_measurement(px(400.0), frame, content124, px(14.0));
    assert_eq!(state.layout_revision(), 1, "first measurement lays out");
    assert_eq!(state.last_rem_size(), Some(px(14.0)));
    assert!(approx(f32::from(offset14), 400.0), "offset starts at 400: {offset14:?}");

    // 14 -> 18 at the same page geometry: the offset is
    // kept (no page padding to lose) but the revision
    // bumps because rem-derived text caches must reset.
    let offset18 = state.resolve_offset_for_measurement(offset14, frame, content124, px(18.0));
    assert!(
        approx(f32::from(offset18), 400.0),
        "flush pages keep the offset across a zoom: {offset18:?}"
    );
    assert_eq!(state.layout_revision(), 2, "rem change bumps revision once");
    assert_eq!(state.last_rem_size(), Some(px(18.0)));

    // Repeat at 18: no revision bump, offset kept.
    let again18 = state.resolve_offset_for_measurement(offset18, frame, content124, px(18.0));
    assert!(approx(f32::from(again18), f32::from(offset18)), "same rem keeps offset");
    assert_eq!(state.layout_revision(), 2, "same rem does not relayout");

    // A real column shrink (124 -> 100 wide) changes every
    // page height: the previous centre anchor is restored.
    let anchor18 = scroll::normalized_center_anchor(offset18, content124, viewport_height);
    let content100 = content_at(100.0);
    assert_eq!(content100, px(900.0), "ten 90px pages");
    let offset100 = state.resolve_offset_for_measurement(offset18, frame, content100, px(18.0));
    let want100 = scroll::offset_from_normalized_anchor(anchor18, content100, viewport_height);
    assert!(
        approx(f32::from(offset100), f32::from(want100)),
        "column resize restores the anchor: {offset100:?} vs {want100:?}"
    );
    assert!(
        !approx(f32::from(offset100), 400.0),
        "anchor restoration actually moved the offset from the stale value"
    );
    assert_eq!(state.layout_revision(), 3);

    // 18 -> 24 -> 14 with the new geometry: offset kept,
    // revision bumps on each rem change only.
    let offset24 = state.resolve_offset_for_measurement(offset100, frame, content100, px(24.0));
    assert!(approx(f32::from(offset24), f32::from(offset100)), "rem 24 keeps offset");
    assert_eq!(state.layout_revision(), 4);
    let offset_back14 = state.resolve_offset_for_measurement(offset24, frame, content100, px(14.0));
    assert!(
        approx(f32::from(offset_back14), f32::from(offset24)),
        "zoom back to 14 keeps offset"
    );
    assert_eq!(state.layout_revision(), 5, "zooming back to 14 is a new change");
    assert_eq!(state.last_rem_size(), Some(px(14.0)));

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

/// Acceptance (VW-02, editor-rect): the inline editor rect is
/// frame-accurate, follows scroll, and is rem-independent now
/// that pages are flush (offset read this render; only a
/// window resize lags one frame, pinned by the
/// inline_editor suite).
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
                .with_selected_entry(self.selected),
            )
    }
}

/// Acceptance (VW-02, visual): the mounted page starts at
/// the viewport origin, so a pointer 2px inside the top-left
/// corner lands on page 0's entry instead of the bare
/// viewport. The port used to inset every page by 0.75rem,
/// which missed this press entirely.
#[gpui_kit::test]
fn flush_page_starts_at_the_viewport_origin(cx: &mut gpui_kit::TestAppContext) {
    use std::cell::RefCell;

    use gpui_kit::{Modifiers, MouseButton, point};

    cx.update(init_app);
    let mut page = blank_page(0, 100.0, 100.0);
    page.entries = vec![entry_data(4, Quad::from_xyxy(0.0, 0.0, 100.0, 100.0))];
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
        selected: None,
    });
    vcx.update(|window, cx| window.render_frame(cx));
    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");

    // 2 window px inside the pane's top-left corner: inside
    // page 0 only when the pages are flush.
    let press = point(viewport.origin.x + px(2.0), viewport.origin.y + px(2.0));
    vcx.simulate_mouse_down(press, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(press, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        *seen_events.borrow(),
        vec![MoveResizeEvent::EntryClicked {
            page_index: 0,
            id: EntryId(4),
        }],
        "the flush page starts at the viewport origin"
    );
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
    let mut pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 100.0, 300.0)).collect();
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
    // geometry prepaint used (quad centre 50,50 of 100x300).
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
        point(centre.x + px(20.0), centre.y + px(10.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let before_scroll = preview_bounds(vcx);
    for (actual, want) in before_scroll.iter().zip(want_bounds(20.0, 10.0)) {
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
    let release = point(centre.x + px(30.0), centre.y + px(20.0));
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
            for (actual, want) in quad.bounds().iter().zip(want_bounds(30.0, 20.0)) {
                assert!((actual - want).abs() <= 0.05, "commit {actual} vs {want}");
            }
        }
        other => panic!("expected EntryMoved, got {other:?}"),
    }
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
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let viewport = state
        .read_with(vcx, |state, _cx| state.viewport_bounds())
        .expect("prepaint publishes viewport bounds");
    // Full-width tile scale (124 column minus the 10px
    // scrollbar gutter), NOT the compare half pane: the
    // whole point of the forced-View layout.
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
    // (130,280) -- flush pages give a 250px tile, so page 1
    // starts at logical y=250 in a 260-wide window (clipped
    // by the 300 height).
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