//! Static page list for the GPUI editor (issues #132/#135,
//! plan sections 4.2 and 7.3): the Viewer panel's page
//! column, rendering each project page as a static image
//! from the PageCache entity (page_cache.rs).
//!
//! PageList is a retained Render entity: it observes the
//! shared ProjectModel and the PageCache entity. On every
//! model change it forwards the model's image list to the
//! cache's sync and re-reports the visible range (the whole
//! list until a host reports a real range through
//! report_visible_range, as the Phase 5 Viewer panel now
//! does from the viewer element's prepaint measurement);
//! the cache entity owns the settle timer, the
//! background decode loop, and generation-guarded applies,
//! so late results are rejected rather than overwriting
//! newer pages (guide task.md).
//!
//! Rendering is deliberately static (scope of #132):
//! this column remains the standalone/tests surface,
//! while the Viewer panel paints through the Phase 5
//! ViewerElement (#136) over the same cache. The column
//! is a plain vertical column in model order, each page
//! an img() of its best retained tier (full when decoded,
//! thumb otherwise) inside a box reserved by the page's
//! aspect ratio, keyed in debug selectors by stable
//! ImageId. No overlays, selection, or scroll
//! virtualization here; those belong to the viewer
//! element's later Phase 5 issues.

use std::ops::Range;

use easyscanlate_model::{ImageId, ImageMeta};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement as _, Render, StatefulInteractiveElement,
    Styled as _, StyledImage as _, Subscription, Window, div, img,
};

use super::model::ProjectModel;
use super::page_cache::PageCache;

/// Debug selector for the whole page list surface.
pub(crate) const PAGE_LIST_SELECTOR: &str = "project-page-list";
/// Element id of the scrolling column (owned scroll region;
/// .id() first because overflow_y_scroll lives on the
/// stateful div wrapper).
const PAGE_LIST_SCROLL_ID: &str = "project-page-list-scroll";
/// Debug selector prefix for one page cell (suffixed with
/// the stable ImageId, never the list position).
const PAGE_ENTRY_SELECTOR_PREFIX: &str = "project-page-list-page-";

fn page_selector(image_id: ImageId) -> String {
    format!("{PAGE_ENTRY_SELECTOR_PREFIX}{}", image_id.0)
}

/// Snapshot of the model's image list (ImageId, path, and
/// geometry) for one cache sync.
fn image_metas(model: &Entity<ProjectModel>, cx: &App) -> Vec<ImageMeta> {
    model.read(cx).project().images().to_vec()
}

/// Clamp a reported range to a list length (an inverted
/// range collapses to empty at the clamped start).
fn clamped_range(range: Range<usize>, len: usize) -> Range<usize> {
    let start = range.start.min(len);
    let end = range.end.min(len).max(start);
    start..end
}

/// The static page column: observes the project model and
/// renders its pages from the retained PageCache. See the
/// module docs for the decode and cancellation contracts.
pub(crate) struct PageList {
    model: Entity<ProjectModel>,
    /// The PageCache entity: retained tiers, schedule, and
    /// decode tasks live there; this list only forwards
    /// model syncs and visible ranges into it and renders
    /// what it holds.
    cache: Entity<PageCache>,
    /// Last range reported to the cache (real range from
    /// the Phase 5 viewer via report_visible_range; None
    /// until then, meaning the whole list). Model syncs
    /// re-report this range clamped to the new length
    /// instead of resetting the window to the whole list.
    visible_range: Option<Range<usize>>,
    _observation: Subscription,
    _cache_observation: Subscription,
}

impl PageList {
    /// Open the page list for model: create the cache entity,
    /// observe the model and the cache, sync the cache from
    /// the model's current images, and start decoding
    /// off-thread (the cache's own tasks).
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let cache = cx.new(|_| PageCache::new());
        let cache_observation = cx.observe(&cache, |_this, _cache, cx| {
            cx.notify();
        });
        let observation = cx.observe(&model, |this, _model, cx| {
            this.on_model_changed(cx);
        });
        let mut page_list = Self {
            model,
            cache,
            visible_range: None,
            _observation: observation,
            _cache_observation: cache_observation,
        };
        page_list.forward_sync(cx);
        page_list
    }

    /// The shared project model this list renders from.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The PageCache entity (Phase 5 reads through the same
    /// handle).
    pub(crate) fn cache(&self) -> &Entity<PageCache> {
        &self.cache
    }

    /// Forward the model's current image list to the
    /// cache: sync entries by ImageId, then re-report the
    /// visible range. Until a host reports a real range
    /// the whole list is visible (the static list's
    /// behaviour, kept for standalone use); once the
    /// Phase 5 viewer reports through
    /// report_visible_range, syncs re-report that range
    /// clamped to the new list instead of resetting the
    /// window. Unchanged windows are a no-op in the
    /// cache (no settle re-arm), so entry edits do not
    /// churn the debounce.
    fn forward_sync(&mut self, cx: &mut Context<Self>) {
        let images = image_metas(&self.model, cx);
        let len = self.cache.update(cx, |cache, _cx| {
            cache.sync(&images);
            cache.entries().len()
        });
        let range = match &self.visible_range {
            Some(range) => clamped_range(range.clone(), len),
            None => 0..len,
        };
        self.visible_range = Some(range.clone());
        self.cache
            .update(cx, |cache, cx| cache.set_visible_range(range, cx));
    }

    /// Report the host's real visible range (the Phase 5
    /// viewer's prepaint measurement, forwarded by the
    /// Viewer panel from its observer path) and remember
    /// it for later syncs. Re-reporting the same clamped
    /// range is a no-op, so observer callbacks can call
    /// this on every page-list change without churning
    /// the cache's settle window.
    pub(crate) fn report_visible_range(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let len = self.cache.read(cx).entries().len();
        let range = clamped_range(range, len);
        if self.visible_range.as_ref() == Some(&range) {
            return;
        }
        self.visible_range = Some(range.clone());
        self.cache
            .update(cx, |cache, cx| cache.set_visible_range(range, cx));
    }

    /// Reconcile with the model after a model change: the
    /// cache follows the new image order (reorders redraw in
    /// place) and decode-relevant changes restart decoding
    /// under a fresh generation inside the cache entity.
    fn on_model_changed(&mut self, cx: &mut Context<Self>) {
        self.forward_sync(cx);
        cx.notify();
    }

    /// (Re)start decoding from the cache's current plan by
    /// re-reporting the visible range: after a cancel this
    /// re-arms the settle (when it never landed) and
    /// relaunches the decode loop.
    #[cfg(test)]
    fn restart_decode(&mut self, cx: &mut Context<Self>) {
        self.forward_sync(cx);
        cx.notify();
    }

    /// Cancel the cache entity's settle timer and decode loop
    /// and orphan its generation: in-flight results are
    /// rejected on arrival and the pages keep their current
    /// tiers (or placeholders). A later model change or an
    /// explicit restart decodes again from the cache plan.
    #[cfg(test)]
    pub(crate) fn cancel_decode(&mut self, cx: &mut Context<Self>) {
        self.cache.update(cx, |cache, cx| cache.cancel_decode(cx));
        cx.notify();
    }
}

impl Render for PageList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let background = theme.background;
        // .id() first: overflow_y_scroll lives on the
        // stateful div wrapper (settings body precedent).
        // Rendering clones Arc<RenderImage> handles only;
        // no decode or cache mutation happens here.
        let mut column = div()
            .id(PAGE_LIST_SCROLL_ID)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .p_3()
            .overflow_y_scroll()
            .debug_selector(|| PAGE_LIST_SELECTOR.to_string());
        // Snapshot the cache entity's entries (owned Arc
        // handles, ids, aspects, failure flags) so element
        // building never holds a cache read borrow.
        let snapshot: Vec<_> = self
            .cache
            .read(cx)
            .entries()
            .iter()
            .map(|entry| {
                let ratio = if entry.height() > 0.0 {
                    entry.width() / entry.height()
                } else {
                    1.0
                };
                (
                    entry.image_id(),
                    ratio,
                    entry.image().cloned(),
                    entry.thumb_failed(),
                )
            })
            .collect();
        if snapshot.is_empty() {
            column = column.child(
                div().text_color(muted).child("No pages yet."),
            );
        }
        for (image_id, ratio, image, thumb_failed) in snapshot {
            let content = match image {
                Some(image) => img(image)
                    .w_full()
                    .aspect_ratio(ratio)
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div()
                    .w_full()
                    .aspect_ratio(ratio)
                    .bg(background)
                    .border_1()
                    .border_color(border)
                    .child(
                        div().p_3().text_sm().text_color(muted).child(
                            if thumb_failed {
                                "Page failed to load"
                            } else {
                                ""
                            },
                        ),
                    )
                    .into_any_element(),
            };
            column = column.child(
                div()
                    .debug_selector(move || page_selector(image_id))
                    .w_full()
                    .child(content),
            );
        }
        column
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use easyscanlate_model::Project;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::{PAGE_LIST_SELECTOR, PageList, page_selector};
    use crate::bootstrap::init_app;
    use crate::features::project::model::ProjectModel;

    fn write_test_png(tag: &str, width: u32, height: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "easyscanlate-page-list-test-{}-{tag}.png",
            std::process::id()
        ));
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([200, 30, 90, 255]),
        ))
        .save(&path)
        .unwrap();
        path
    }

    fn model_with_pages(
        cx: &mut TestAppContext,
        pages: &[(PathBuf, f32, f32)],
    ) -> (Entity<ProjectModel>, Vec<easyscanlate_model::ImageId>) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let ids = model.update(cx, |model, cx| {
            pages
                .iter()
                .map(|(path, width, height)| {
                    model.add_image(path.to_string_lossy().into_owned(), *width, *height, cx)
                })
                .collect::<Vec<_>>()
        });
        (model, ids)
    }

    /// Acceptance: pages added to the model render in order
    /// as static images decoded off-thread (thumb then
    /// full), each reserved by its page aspect ratio.
    #[gpui_kit::test]
    fn pages_render_in_order_and_decode_off_thread(cx: &mut TestAppContext) {
        cx.update(init_app);
        let pages = vec![
            (write_test_png("a", 8, 12), 8.0, 12.0),
            (write_test_png("b", 10, 10), 10.0, 10.0),
            (write_test_png("c", 6, 14), 6.0, 14.0),
        ];
        let (model, ids) = model_with_pages(cx, &pages);
        let (list, cx) = cx.add_window_view(|_window, cx| PageList::new(model.clone(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let cache_entity = list.read_with(cx, |list, _cx| list.cache().clone());
        cache_entity.read_with(cx, |cache, _cx| {
            let cached_ids: Vec<_> = cache.entries().iter().map(|e| e.image_id()).collect();
            assert_eq!(cached_ids, ids, "pages cached in model order");
            for (entry, (_path, width, height)) in cache.entries().iter().zip(&pages) {
                assert!(entry.thumb().is_some(), "thumb decoded for {}", entry.image_id().0);
                assert!(entry.full().is_some(), "full tier decoded for {}", entry.image_id().0);
                assert_eq!(entry.thumb_bytes(), (*width as u64) * (*height as u64) * 4);
                assert_eq!(entry.full_bytes(), (*width as u64) * (*height as u64) * 4);
            }
        });

        // debug_bounds takes a &'static str selector; this
        // fixture's fresh model assigns ids 0, 1, 2 in order.
        for id in &ids {
            let selector = match id.0 {
                0 => "project-page-list-page-0",
                1 => "project-page-list-page-1",
                2 => "project-page-list-page-2",
                other => panic!("unexpected fixture page id {other}"),
            };
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("page {} is drawn", id.0));
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "page {} has positive size: {bounds:?}",
                id.0
            );
        }
    }

    /// Cancellation: cancelling between spawn and completion
    /// orphans the generation, and a later restart decodes
    /// the same pages cleanly (the pure generation rejection
    /// itself is pinned in page_cache tests).
    #[gpui_kit::test]
    fn cancel_decode_orphans_in_flight_work_and_restart_recovers(cx: &mut TestAppContext) {
        cx.update(init_app);
        let pages = vec![(write_test_png("cancel", 8, 12), 8.0, 12.0)];
        let (model, _ids) = model_with_pages(cx, &pages);
        let (list, cx) = cx.add_window_view(|_window, cx| PageList::new(model.clone(), cx));
        let generation_at_open = {
            let cache = list.read_with(cx, |list, _cx| list.cache().clone());
            cache.read_with(cx, |cache, _cx| cache.generation())
        };

        cx.update(|_window, cx| {
            let _ = list.update(cx, |list, cx| list.cancel_decode(cx));
        });
        let generation_after_cancel = {
            let cache = list.read_with(cx, |list, _cx| list.cache().clone());
            cache.read_with(cx, |cache, _cx| cache.generation())
        };
        assert_ne!(generation_after_cancel, generation_at_open);

        cx.run_until_parked();
        cx.update(|_window, cx| {
            let _ = list.update(cx, |list, cx| list.restart_decode(cx));
        });
        cx.run_until_parked();

        let cache_entity = list.read_with(cx, |list, _cx| list.cache().clone());
        cache_entity.read_with(cx, |cache, _cx| {
            let entry = &cache.entries()[0];
            assert!(entry.thumb().is_some(), "restart decodes the thumb");
            assert!(entry.full().is_some(), "restart decodes the full tier");
        });
    }

    /// Empty project: the list draws its placeholder surface
    /// and holds an empty cache.
    #[gpui_kit::test]
    fn empty_project_renders_placeholder(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (list, cx) = cx.add_window_view(|_window, cx| PageList::new(model, cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let bounds = cx
            .debug_bounds(PAGE_LIST_SELECTOR)
            .expect("page list surface is drawn");
        assert!(f32::from(bounds.size.width) > 0.0);
        let cache_entity = list.read_with(cx, |list, _cx| list.cache().clone());
        cache_entity.read_with(cx, |cache, _cx| {
            assert!(cache.is_empty());
            assert!(cache.decode_plan().is_empty());
        });
    }
}
