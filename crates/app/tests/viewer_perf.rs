#![allow(dead_code)]

//! Viewer perf gate (issue #147, plan sections 13.1/15,
//! gpui-guide/docs/fps.md): deterministic structural budgets
//! enforced in CI for the merged Phase 5 viewer. No wall-clock
//! thresholds (runner timing is not a property of the code):
//! every budget below is a counter the production code already
//! exposes or geometry it publishes --
//!
//! - visible tile count per frame over a 100-page fixture
//!   (the paint/draw-call proxy: prepaint builds tiles only
//!   for the visible range),
//! - TextCache hits/misses per frame (each miss is one
//!   shaping pass; unchanged entries must shape nothing),
//! - TextCache length cap and exact hit/miss accounting at
//!   the cap (the memory bound for shaped text),
//! - ViewerState layout-revision bumps (identical frames
//!   must not relayout),
//! - Arc<RenderImage> strong counts (a frame snapshot clone
//!   allocates vec metadata and handles, never pixels).
//!
//! Seam: src/lib.rs exposes the binary module tree as a
//! library target (see viewer_visual.rs header); this crate
//! links it built without cfg(test), so inner unit suites
//! run once in the bin harness, as on main.
//! CI-only verification: never run cargo locally.

use std::rc::Rc;
use std::sync::Arc;

use easyscanlate_model::{EntryId, EntryStyle, ImageId, Quad};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Bounds, Pixels, RenderImage, point, px, size};

use easyscanlate_gpui::bootstrap::init_app;
use easyscanlate_gpui::features::project::toolbar::ManualToolMode;
use easyscanlate_gpui::features::project::viewer::element::{PageView, ViewerElement};
use easyscanlate_gpui::features::project::viewer::state::ViewerState;
use easyscanlate_gpui::features::project::viewer::text::EntryTextData;
use easyscanlate_gpui::features::project::viewer::text_cache::{
    CachedText, MAX_CACHED_TEXTS, TextCache, TextCacheKey,
};

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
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

fn entry_data(id: u64, text: &str, quad: Quad) -> EntryTextData {
    EntryTextData {
        id: EntryId(id),
        text: text.to_string(),
        quad,
        style: EntryStyle::default(),
        hide_text: false,
    }
}

fn solid_image(rgba: [u8; 4]) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![image::Frame::new(
        image::RgbaImage::from_pixel(2, 2, image::Rgba(rgba)),
    )]))
}

/// Mounted host identical in shape to the element.rs fixtures:
/// production ViewerElement, 124x224, retained ViewerState.
struct PerfHost {
    pages: Rc<Vec<PageView>>,
    state: gpui_kit::Entity<ViewerState>,
}

impl gpui_kit::Render for PerfHost {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::{ParentElement as _, Styled as _, div};
        div().w(px(124.0)).h(px(224.0)).child(ViewerElement::new(
            self.pages.clone(),
            self.state.clone(),
            ManualToolMode::None,
            Rc::new(Vec::new()),
        ))
    }
}

/// Budget (100 pages): no frame ever prepares more than the
/// tiles intersecting the 224px viewport. Tile pitch at the
/// fixture geometry is 114px (124px viewport minus the 10px
/// scrollbar gutter, square pages, flush stacking), so at
/// most 3 tiles intersect any 224px window;
/// the sweep proves the bound at 21 offsets across the whole
/// document and that the range walks monotonically to the
/// last page. This is the draw-call budget: ViewerPrepaint
/// carries only the visible tiles, so painted page rects per
/// frame are bounded by this count, never by page count.
#[gpui_kit::test]
fn visible_tile_budget_sweep_100_pages(cx: &mut gpui_kit::TestAppContext) {
    cx.update(init_app);
    let image = solid_image([200, 30, 90, 255]);
    let pages: Rc<Vec<PageView>> = Rc::new(
        (0..100)
            .map(|id| {
                let mut page = blank_page(id, 100.0, 100.0);
                page.image = Some(Arc::clone(&image));
                page.thumb = Some(Arc::clone(&image));
                page
            })
            .collect(),
    );
    let state = cx.new(|_| ViewerState::new());
    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| PerfHost {
        pages: host_pages,
        state: host_state,
    });
    vcx.update(|window, cx| window.render_frame(cx));

    let content_height = state.read_with(vcx, |state, _cx| state.content_height());
    let max_offset = f32::from(content_height) - 224.0;
    assert!(max_offset > 0.0, "fixture overflows the viewport");

    let mut previous_start = 0_usize;
    let mut max_len = 0_usize;
    for step in 0..=20_u32 {
        let offset = px(max_offset * step as f32 / 20.0);
        vcx.update(|_window, cx| {
            state.update(cx, |state, cx| state.set_scroll_offset_y(offset, cx));
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let visible = state
            .read_with(vcx, |state, _cx| state.visible_range())
            .expect("prepaint publishes a range every frame");
        assert!(
            visible.len() <= 3,
            "step {step} offset {offset:?}: {} tiles prepared, budget 3 (range {visible:?})",
            visible.len()
        );
        assert!(
            visible.start >= previous_start && visible.end <= 100,
            "step {step}: range {visible:?} walks monotonically within the document"
        );
        previous_start = visible.start;
        max_len = max_len.max(visible.len());
        if step == 0 {
            assert_eq!(visible, 0..2, "top frame prepares the first two pages");
        }
        if step == 20 {
            assert_eq!(visible.end, 100, "bottom frame ends at the last page");
            assert!(visible.contains(&99), "last page painted at the bottom");
        }
    }
    assert_eq!(
        max_len, 3,
        "the sweep really straddles a third tile somewhere"
    );
}

/// Budget (shaping): only entries on visible pages shape.
#[gpui_kit::test]
fn shaping_budget_visible_only_then_stable(cx: &mut gpui_kit::TestAppContext) {
    cx.update(init_app);
    // 3 pages x 4 entries at a 1:1 tile scale (114x114
    // sources in the 114px flush column), so the shaping
    // box is bit-stable across scroll frames. The 124x224
    // host shows pages 0..2, so frame 1 shapes exactly
    // pages 0-1 (8).
    let mut pages: Vec<PageView> = (0..3).map(|id| blank_page(id, 114.0, 114.0)).collect();
    for (page_index, page) in pages.iter_mut().enumerate() {
        page.entries = (0..4_u64)
            .map(|i| {
                let top = 5.0 + i as f32 * 20.0;
                entry_data(
                    page_index as u64 * 4 + i + 1,
                    "bubble text",
                    Quad::from_xyxy(5.0, top, 60.0, top + 15.0),
                )
            })
            .collect();
    }
    let pages = Rc::new(pages);
    let state = cx.new(|_| ViewerState::new());
    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| PerfHost {
        pages: host_pages,
        state: host_state,
    });

    let counters = |vcx: &gpui_kit::VisualTestContext| {
        state.read_with(vcx, |state, _cx| {
            (
                state.text_cache().len(),
                state.text_cache().misses(),
                state.text_cache().hits(),
            )
        })
    };

    vcx.update(|window, cx| window.render_frame(cx));
    let (cached, misses, _hits) = counters(vcx);
    assert_eq!(
        misses, 8,
        "frame 1 shapes only the 8 entries on visible pages"
    );
    assert_eq!(cached, 8, "cache holds exactly the shaped visible entries");

    // Frame 2, nothing changed: zero new shaping passes.
    vcx.update(|window, cx| window.render_frame(cx));
    let (_cached, misses2, hits2) = counters(vcx);
    assert_eq!(misses2, misses, "unchanged frame shapes nothing");
    assert!(
        hits2 >= 8,
        "frame 2 served every visible entry from cache: {hits2}"
    );

    // Scroll to the bottom: page 1 hits, page 2 shapes (4 new
    // misses), total never exceeds the entry count.
    let content_height = state.read_with(vcx, |state, _cx| state.content_height());
    let bottom = px(f32::from(content_height) - 224.0);
    vcx.update(|_window, cx| {
        state.update(cx, |state, cx| state.set_scroll_offset_y(bottom, cx));
    });
    vcx.update(|window, cx| window.render_frame(cx));
    let (cached3, misses3, _hits3) = counters(vcx);
    assert_eq!(
        misses3, 12,
        "only the newly visible page shapes at the bottom"
    );
    assert_eq!(
        cached3, 12,
        "every entry shaped at most once across both views"
    );
}

/// Budget (shaping): hidden and empty entries cost zero
/// shaping passes (shape_entry_text returns before touching
/// the cache, and prepaint never caches them).
#[gpui_kit::test]
fn hidden_and_empty_entries_cost_no_shaping(cx: &mut gpui_kit::TestAppContext) {
    cx.update(init_app);
    let mut hidden = entry_data(3, "secret", Quad::from_xyxy(5.0, 45.0, 60.0, 60.0));
    hidden.hide_text = true;
    let mut page = blank_page(0, 100.0, 100.0);
    page.entries = vec![
        entry_data(1, "visible one", Quad::from_xyxy(5.0, 5.0, 60.0, 20.0)),
        entry_data(2, "visible two", Quad::from_xyxy(5.0, 25.0, 60.0, 40.0)),
        hidden,
        entry_data(4, "", Quad::from_xyxy(5.0, 65.0, 60.0, 80.0)),
    ];
    let pages = Rc::new(vec![page]);
    let state = cx.new(|_| ViewerState::new());
    let host_pages = pages.clone();
    let host_state = state.clone();
    let (_host, vcx) = cx.add_window_view(move |_window, _cx| PerfHost {
        pages: host_pages,
        state: host_state,
    });
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.update(|window, cx| window.render_frame(cx));

    let (cached, misses, hits) = state.read_with(vcx, |state, _cx| {
        (
            state.text_cache().len(),
            state.text_cache().misses(),
            state.text_cache().hits(),
        )
    });
    assert_eq!(cached, 2, "only the two visible entries are cached");
    assert_eq!(misses, 2, "hidden/empty entries never reach a shaping pass");
    assert!(
        hits >= 2,
        "second frame hits for both visible entries: {hits}"
    );
}

/// Budget (memory + counters at the cap): the shaped-text
/// store never holds more than MAX_CACHED_TEXTS entries, the
/// retained window after 3000 inserts is exactly the newest
/// 2048 keys (all hits), every evicted key misses, and a rem
/// change misses even inside the retained window. Counters
/// are exact: this is the cache's per-frame shaping budget
/// made assertable.
#[test]
fn text_cache_counter_budget_at_cap() {
    fn key(id: u64, rem: f32) -> TextCacheKey {
        TextCacheKey {
            entry_id: EntryId(id),
            style_rev: 1,
            rem_size: px(rem),
        }
    }
    fn value() -> CachedText {
        CachedText {
            lines: Vec::new(),
            font_size: px(14.0),
            line_height: px(16.8),
            total_height: px(0.0),
        }
    }

    let mut cache = TextCache::new();
    for id in 0..3000_u64 {
        cache.insert(key(id, 16.0), value());
        assert!(
            cache.len() <= MAX_CACHED_TEXTS,
            "cap holds after insert {id}: {} > {MAX_CACHED_TEXTS}",
            cache.len()
        );
    }
    assert_eq!(cache.len(), MAX_CACHED_TEXTS);

    for id in 952..3000_u64 {
        assert!(
            cache.get(&key(id, 16.0)).is_some(),
            "newest window retained: {id}"
        );
    }
    assert_eq!(cache.hits(), 2048, "every retained key hits exactly once");
    assert_eq!(cache.misses(), 0);

    for id in 0..952_u64 {
        assert!(
            cache.get(&key(id, 16.0)).is_none(),
            "evicted key misses: {id}"
        );
    }
    assert_eq!(cache.misses(), 952, "every evicted key misses exactly once");

    // Zoom invalidation still applies inside the window.
    assert!(
        cache.get(&key(2999, 24.0)).is_none(),
        "rem change misses even for a retained entry"
    );
    assert_eq!(cache.misses(), 953);
}

/// Budget (relayout): 100 identical measurements bump the
/// layout revision exactly once (the first). Geometry or rem
/// changes bump once each; repeats never do. This is the
/// frame-budget instrumentation for prepaint: a steady frame
/// must not re-derive layout.
#[test]
fn identical_measurements_do_not_relayout() {
    let mut state = ViewerState::new();
    let frame = bounds(0.0, 0.0, 400.0, 224.0);
    for _ in 0..100 {
        let offset = state.scroll_offset_y();
        state.resolve_offset_for_measurement(offset, frame, px(1200.0), px(16.0));
    }
    assert_eq!(
        state.layout_revision(),
        1,
        "100 identical frames lay out once"
    );
    assert_eq!(state.last_rem_size(), Some(px(16.0)));

    let offset = state.scroll_offset_y();
    state.resolve_offset_for_measurement(offset, frame, px(1300.0), px(16.0));
    assert_eq!(state.layout_revision(), 2, "content change lays out once");
    state.resolve_offset_for_measurement(offset, frame, px(1300.0), px(16.0));
    assert_eq!(state.layout_revision(), 2, "repeat does not relayout");

    let offset = state.scroll_offset_y();
    state.resolve_offset_for_measurement(offset, frame, px(1300.0), px(18.0));
    assert_eq!(state.layout_revision(), 3, "rem change lays out once");
    state.resolve_offset_for_measurement(offset, frame, px(1300.0), px(18.0));
    assert_eq!(
        state.layout_revision(),
        3,
        "repeat at the new rem does not relayout"
    );
}

/// Budget (allocation): a 100-page frame snapshot shares the
/// decoded image handles. Cloning the Rc snapshot allocates
/// no handles at all; rebuilding the Vec clones exactly two
/// Arc handles per page (image + thumb) and zero pixels --
/// strong counts below are exact, so any hidden per-page
/// allocation (image clone, pixel copy) breaks them.
#[test]
fn page_snapshot_clones_share_image_handles() {
    let image = solid_image([10, 20, 30, 255]);
    assert_eq!(Arc::strong_count(&image), 1);

    let pages: Rc<Vec<PageView>> = Rc::new(
        (0..100)
            .map(|id| {
                let mut page = blank_page(id, 100.0, 100.0);
                page.image = Some(Arc::clone(&image));
                page.thumb = Some(Arc::clone(&image));
                page
            })
            .collect(),
    );
    assert_eq!(
        Arc::strong_count(&image),
        201,
        "one test handle + image/thumb per page"
    );

    let snapshot = pages.clone();
    assert!(
        Rc::ptr_eq(&snapshot, &pages),
        "snapshot is the same allocation"
    );
    assert_eq!(
        Arc::strong_count(&image),
        201,
        "Rc snapshot clone allocates no image handles"
    );

    let rebuilt: Vec<PageView> = (*pages).clone();
    assert_eq!(
        Arc::strong_count(&image),
        401,
        "Vec rebuild clones handles only: +2 per page, +0 pixels"
    );
    assert!(
        rebuilt
            .iter()
            .all(|page| Arc::ptr_eq(page.image.as_ref().expect("image"), &image)),
        "every rebuilt page shares the source decoded image"
    );
}
