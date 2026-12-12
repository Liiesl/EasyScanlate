//! Static page list for the GPUI editor (issue #132, plan
//! sections 4.2 and 7.3): the Viewer panel's basic page
//! column, rendering each project page as a static image
//! from the basic PageCache (page_cache.rs).
//!
//! PageList is a retained Render entity: it observes the
//! shared ProjectModel, reconciles its PageCache with the
//! model's image list on every model change, and decodes
//! missing tiers off-thread. Decode work is one foreground
//! task loop over the cache's decode plan: each job runs on
//! background_spawn (pure page-decode on owned paths) and
//! its result is applied back on the foreground thread
//! under the cache generation, replanning after every
//! apply so thumbs always land before fulls. Replacing the
//! task (a sync change) or calling cancel_decode drops the
//! handle and orphans the old generation, so late results
//! are rejected rather than overwriting newer pages
//! (guide task.md).
//!
//! Rendering is deliberately static (scope of #132): a
//! plain vertical column in model order, each page an img()
//! of its best retained tier (full when decoded, thumb
//! otherwise) inside a box reserved by the page's aspect
//! ratio, keyed in debug selectors by stable ImageId. No
//! viewer Element, overlays, inpaint layers, selection, or
//! scroll virtualization here; the tiered scheduler and
//! the painted viewer arrive in Phase 5 (#135 and later),
//! which consumes this entity's cache seam.

use std::sync::Arc;

use easyscanlate_model::{ImageId, ImageMeta};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement as _, Render, StatefulInteractiveElement,
    Styled as _, StyledImage as _, Subscription, Task, Window, div, img,
};

use super::model::ProjectModel;
use super::page_cache::{DecodeTier, PageCache, decode_full, decode_thumb};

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

/// The static page column: observes the project model and
/// renders its pages from the retained PageCache. See the
/// module docs for the decode and cancellation contracts.
pub(crate) struct PageList {
    model: Entity<ProjectModel>,
    cache: PageCache,
    /// The running decode loop; replacing or dropping it
    /// cancels the loop (late background results are then
    /// rejected by the cache generation).
    task: Option<Task<()>>,
    _observation: Subscription,
}

impl PageList {
    /// Open the page list for model: sync the cache from the
    /// model's current images, observe the model for future
    /// changes, and start decoding off-thread.
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let mut cache = PageCache::new();
        cache.sync(&image_metas(&model, cx));
        let observation = cx.observe(&model, |this, _model, cx| {
            this.on_model_changed(cx);
        });
        let mut page_list = Self {
            model,
            cache,
            task: None,
            _observation: observation,
        };
        page_list.spawn_decode(cx);
        page_list
    }

    /// The shared project model this list renders from.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The retained page cache (Phase 5 reads/evicts through
    /// the same seam).
    pub(crate) fn cache(&self) -> &PageCache {
        &self.cache
    }

    /// Reconcile with the model after a model change: the
    /// cache follows the new image order (reorders redraw in
    /// place), and decode-relevant changes restart the
    /// decode loop under a fresh generation.
    fn on_model_changed(&mut self, cx: &mut Context<Self>) {
        let changed = self.cache.sync(&image_metas(&self.model, cx));
        cx.notify();
        if changed {
            self.spawn_decode(cx);
        }
    }

    /// (Re)start the decode loop over the cache's current
    /// plan. Replacing the stored task cancels any previous
    /// loop; the fresh generation orphans its late results.
    /// No-op when the plan is empty (a running loop keeps
    /// replanning from the cache, so it stays correct).
    fn spawn_decode(&mut self, cx: &mut Context<Self>) {
        if self.cache.decode_plan().is_empty() {
            return;
        }
        let generation = self.cache.begin_generation();
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let plan = match this.update(cx, |this, _cx| this.cache.decode_plan()) {
                    Ok(plan) => plan,
                    Err(_) => break,
                };
                let Some(job) = plan.into_iter().next() else {
                    break;
                };
                let image_id = job.image_id;
                let tier = job.tier;
                let path = job.path;
                let decoded = cx
                    .background_spawn(async move {
                        match tier {
                            DecodeTier::Thumb => decode_thumb(&path),
                            DecodeTier::Full => decode_full(&path),
                        }
                    })
                    .await;
                let applied = this.update(cx, |this, cx| {
                    let applied = match tier {
                        DecodeTier::Thumb => this.cache.apply_thumb(generation, image_id, decoded),
                        DecodeTier::Full => this.cache.apply_full(generation, image_id, decoded),
                    };
                    if applied {
                        cx.notify();
                    }
                    applied
                });
                match applied {
                    Ok(true) => continue,
                    _ => break,
                }
            }
        }));
    }

    /// Cancel the running decode loop and orphan its
    /// generation: in-flight results are rejected on
    /// arrival and the pages keep their current tiers (or
    /// placeholders). A later model change or an explicit
    /// restart decodes again from the cache plan.
    pub(crate) fn cancel_decode(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.cache.cancel_decode();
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
        if self.cache.is_empty() {
            column = column.child(
                div().text_color(muted).child("No pages yet."),
            );
        }
        for entry in self.cache.entries() {
            let image_id = entry.image_id();
            let ratio = if entry.height() > 0.0 {
                entry.width() / entry.height()
            } else {
                1.0
            };
            let content = match entry.image() {
                Some(image) => img(Arc::clone(image))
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
                            if entry.thumb_failed() {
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

        list.read_with(cx, |list, _cx| {
            let cache = list.cache();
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
        let generation_at_open = list.read_with(cx, |list, _cx| list.cache().generation());

        cx.update(|_window, cx| {
            let _ = list.update(cx, |list, cx| list.cancel_decode(cx));
        });
        let generation_after_cancel = list.read_with(cx, |list, _cx| list.cache().generation());
        assert_ne!(generation_after_cancel, generation_at_open);

        cx.run_until_parked();
        cx.update(|_window, cx| {
            let _ = list.update(cx, |list, cx| list.spawn_decode(cx));
        });
        cx.run_until_parked();

        list.read_with(cx, |list, _cx| {
            let entry = &list.cache().entries()[0];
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
        list.read_with(cx, |list, _cx| {
            assert!(list.cache().is_empty());
            assert!(list.cache().decode_plan().is_empty());
        });
    }
}
