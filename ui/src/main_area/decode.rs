//! Iced adapter over the pure page-decode crate.
//!
//! The pure page types ([`DecodedPage`], [`Tier`], [`PageDecode`]) and the
//! pure policy type [`Scheduler`] live in `easyscanlate-page-decode` and are
//! re-exported here so the legacy `easyscanlate_ui::main_area::decode::...`
//! paths keep working. This module (and `ui/` generally) must not define
//! page-decode types again. Guard, which must print nothing:
//!
//! `rg -n "pub (struct|enum) (LoadedImage|PageDecode|DecodedPage|Tier|Scheduler)" ui/src`
//!
//! The `no_page_decode_definitions_in_ui` test below enforces the same
//! check from inside the tree.
//!
//! What remains Iced-specific here:
//! - [`IcedScheduler`]: spawns the debounce timer and decode tasks while
//!   delegating every policy decision to the pure [`Scheduler`].
//! - [`iced_handle`]: the one-time pure-RGBA to Iced `Handle` conversion.
//!   `Handle::from_rgba` mints a unique id per call, so callers must cache
//!   the result per decoded page (the viewer does; see `viewer::state`).

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use iced::Task;
use iced::widget::image::Handle;

use easyscanlate_model::Project;

use crate::loaded::LoadedImage;

pub use easyscanlate_page_decode::{
    DECODE_PRELOAD, DecodedPage, FULL_KEEP_MARGIN, MAX_DECODE_EDGE, PageDecode, SETTLE_DEBOUNCE,
    THUMB_DECODE_EDGE, Tier, decode_cover, decode_page,
};
/// The pure scheduler, re-exported under its canonical name. The Iced
/// task-spawning wrapper is [`IcedScheduler`].
pub use easyscanlate_page_decode::Scheduler;

/// Converts a pure decoded page into an Iced image handle.
///
/// The caller must cache the result per page: `Handle::from_rgba`
/// assigns a unique id on every call, so converting on every frame
/// would re-upload the pixels each time.
pub fn iced_handle(page: &DecodedPage) -> Handle {
    Handle::from_rgba(
        page.width(),
        page.height(),
        Bytes::copy_from_slice(page.rgba()),
    )
}

/// Decodes `path` through the tokio blocking pool; the CPU-bound decode
/// never starves the runtime's worker threads (timers, message dispatch).
async fn decode_async(path: String, max_edge: u32) -> Result<Arc<DecodedPage>, String> {
    tokio::task::spawn_blocking(move || decode_page(Path::new(&path), max_edge).map(Arc::new))
        .await
        .map_err(|e| format!("decode task cancelled: {e}"))?
}

/// The Iced task-spawning scheduler: debounces visible-range changes
/// (`TilesVisible`), backs the settled window with full-res decodes and
/// evicts far-away full caches. All range/tier policy is delegated to
/// the pure [`Scheduler`]; this wrapper only owns the timer and the
/// background decode tasks. The app owns one of these per tab and
/// forwards the visible-range / settle-elapsed / scroll-ended /
/// decode-finished messages.
#[derive(Debug, Default)]
pub struct IcedScheduler {
    inner: Scheduler,
}

impl IcedScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// The pages a settled visible range gets backed with full decodes: the
    /// range itself plus [`DECODE_PRELOAD`] pages on each side.
    pub fn full_window(len: usize, range: &Range<usize>) -> Range<usize> {
        Scheduler::full_window(len, range)
    }

    /// Records the pending settle in the pure scheduler and spawns the
    /// debounce task; `map` turns the generation into the app's message.
    pub fn schedule<T>(
        &mut self,
        range: Range<usize>,
        map: impl Fn(u64) -> T + Send + Clone + 'static,
    ) -> Task<T>
    where
        T: Send + 'static,
    {
        let seq = self.inner.schedule(range);
        Task::perform(
            async move {
                tokio::time::sleep(SETTLE_DEBOUNCE).await;
                seq
            },
            map,
        )
    }

    /// True when `seq` is the pending generation (stale debounces no-op).
    pub fn accept_elapsed(&self, seq: u64) -> bool {
        self.inner.accept_elapsed(seq)
    }

    /// The settled range, if any.
    pub fn settled(&self) -> Option<&Range<usize>> {
        self.inner.settled()
    }

    /// The pending visible range, if any.
    pub fn pending_range(&self) -> Option<&Range<usize>> {
        self.inner.pending_range()
    }

    /// Whether `index` lies outside the settled window (needs a settle).
    pub fn needs_settle(&self, index: usize, len: usize) -> bool {
        self.inner.needs_settle(index, len)
    }

    /// Whether a full decode for `index` should be kept (inside the settled
    /// window + preload) — used by the `FullDecoded` handler.
    pub fn keep_full(&self, len: usize, index: usize) -> bool {
        self.inner.keep_full(len, index)
    }

    /// Spawns full-res decodes for the pending settle window (visible pages
    /// first, then preload pages outward) and evicts far-away full caches.
    /// No-op when no settle is pending. Paths are resolved against an empty
    /// project, so pages whose path cannot be found are marked failed;
    /// production callers use [`Self::settle_with_project`]. `map` turns
    /// `(index, result)` into the app's message.
    pub fn settle<T>(
        &mut self,
        images: &mut [LoadedImage],
        map: impl Fn(usize, Result<Arc<DecodedPage>, String>) -> T + Send + Clone + 'static,
    ) -> Task<T>
    where
        T: Send + 'static,
    {
        self.settle_with_project(images, &Project::new(), map)
    }

    /// Like [`Self::settle`] but resolves `path` via `project.image(image_id)`.
    pub fn settle_with_project<T>(
        &mut self,
        images: &mut [LoadedImage],
        project: &Project,
        map: impl Fn(usize, Result<Arc<DecodedPage>, String>) -> T + Send + Clone + 'static,
    ) -> Task<T>
    where
        T: Send + 'static,
    {
        let Some(range) = self.inner.settle() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for index in Scheduler::decode_order(images.len(), &range) {
            let image = &mut images[index];
            if image.decode.thumb_failed() || !image.decode.full().is_absent() {
                continue;
            }
            image.decode.set_full(Tier::Decoding);
            let path = project
                .image(image.image_id)
                .map(|m| m.path.clone())
                .unwrap_or_default();
            if path.is_empty() {
                image.decode.set_full(Tier::Failed);
                continue;
            }
            let map = map.clone();
            tasks.push(Task::perform(
                decode_async(path, MAX_DECODE_EDGE),
                move |result| map(index, result),
            ));
        }
        let keep = Scheduler::keep_range(images.len(), &range);
        for (index, image) in images.iter_mut().enumerate() {
            if index < keep.start || index >= keep.end {
                image.decode.set_full(Tier::Absent);
            }
        }
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    /// Spawns thumb decodes for every undecoded image (used on image load).
    /// Paths are resolved against an empty project; production callers use
    /// [`Self::decode_thumbs_with_project`].
    pub fn decode_thumbs<T>(
        &mut self,
        images: &mut [LoadedImage],
        map: impl Fn(usize, Result<Arc<DecodedPage>, String>) -> T + Send + Clone + 'static,
    ) -> Task<T>
    where
        T: Send + 'static,
    {
        self.decode_thumbs_with_project(images, &Project::new(), map)
    }

    /// Like [`Self::decode_thumbs`] but resolves `path` via
    /// `project.image(image_id)`.
    pub fn decode_thumbs_with_project<T>(
        &mut self,
        images: &mut [LoadedImage],
        project: &Project,
        map: impl Fn(usize, Result<Arc<DecodedPage>, String>) -> T + Send + Clone + 'static,
    ) -> Task<T>
    where
        T: Send + 'static,
    {
        let tasks: Vec<Task<T>> = images
            .iter_mut()
            .enumerate()
            .map(|(index, image)| {
                image.decode.set_thumb(Tier::Decoding);
                let path = project
                    .image(image.image_id)
                    .map(|m| m.path.clone())
                    .unwrap_or_default();
                let map = map.clone();
                if path.is_empty() {
                    image.decode.set_thumb(Tier::Failed);
                    return Task::perform(
                        async { Err("missing image path".to_string()) },
                        move |r| map(index, r),
                    );
                }
                Task::perform(decode_async(path, THUMB_DECODE_EDGE), move |result| {
                    map(index, result)
                })
            })
            .collect();
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyscanlate_model::Project;

    fn test_project_and_images(n: usize) -> (Project, Vec<LoadedImage>) {
        let mut project = Project::new();
        let mut images = Vec::new();
        for _ in 0..n {
            let image_id = project.add_image("x.png", 100.0, 100.0);
            images.push(LoadedImage {
                image_id,
                decode: PageDecode::default(),
                inpaint: Vec::new(),
            });
        }
        (project, images)
    }

    #[test]
    fn needs_settle_and_keep_full_follow_the_settled_window() {
        let (project, mut images) = test_project_and_images(10);
        let mut scheduler = IcedScheduler::new();
        assert!(scheduler.needs_settle(3, 10));
        assert!(!scheduler.keep_full(10, 4));
        let _task = scheduler.schedule(3..6, |seq| seq);
        let _task = scheduler.settle_with_project(&mut images, &project, |_i, _r| ());
        assert_eq!(scheduler.settled(), Some(&(3..6)));
        assert!(!scheduler.needs_settle(3, 10));
        assert!(scheduler.needs_settle(1, 10));
        assert!(scheduler.keep_full(10, 4));
        assert!(scheduler.keep_full(10, 1));
        assert!(!scheduler.keep_full(10, 0));
    }

    #[test]
    fn settle_takes_the_pending_range_and_records_it() {
        let (project, mut images) = test_project_and_images(10);
        let mut scheduler = IcedScheduler::new();
        let _task = scheduler.schedule(2..4, |seq| seq);
        let _task = scheduler.settle_with_project(&mut images, &project, |_i, _r| ());
        assert_eq!(scheduler.settled(), Some(&(2..4)));
        assert!(scheduler.pending_range().is_none());
        // Full decodes were requested for the window around 2..4 (0..6);
        // pages beyond the keep range (0..8) stay absent.
        assert!(images[1].decode.full().is_decoding());
        assert!(images[5].decode.full().is_decoding());
        assert!(images[9].decode.full().is_absent());
        // No pending settle left: a second settle is a no-op.
        let _task = scheduler.settle_with_project(&mut images, &project, |_i, _r| ());
        assert_eq!(scheduler.settled(), Some(&(2..4)));
    }
}

/// Grep guard for issue #97: no page-decode type or function definitions
/// may (re)appear under `ui/src`; the pure definitions live in
/// `easyscanlate-page-decode`. Needles are assembled with `concat!` so
/// this test's own literals do not match themselves.
#[cfg(test)]
mod source_guard_tests {
    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn no_page_decode_definitions_in_ui() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src, &mut files);
        assert!(!files.is_empty(), "no ui sources found under {src:?}");
        let needles = [
            concat!("pub struct ", "LoadedImage"),
            concat!("pub struct ", "PageDecode"),
            concat!("pub struct ", "DecodedPage"),
            concat!("pub enum ", "Tier"),
            concat!("pub struct ", "Scheduler"),
            concat!("pub fn ", "decode_page"),
            concat!("pub fn ", "decode_cover"),
            concat!("pub const ", "MAX_DECODE_EDGE"),
            concat!("pub const ", "THUMB_DECODE_EDGE"),
            concat!("pub const ", "DECODE_PRELOAD"),
            concat!("pub const ", "SETTLE_DEBOUNCE"),
            concat!("pub const ", "FULL_KEEP_MARGIN"),
        ];
        let mut offenders = Vec::new();
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            for (index, line) in text.lines().enumerate() {
                if needles.iter().any(|needle| line.contains(needle)) {
                    offenders.push(format!(
                        "{}:{}: {}",
                        file.display(),
                        index + 1,
                        line.trim()
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "page-decode definitions found in ui/:\n{}",
            offenders.join("\n")
        );
    }
}
