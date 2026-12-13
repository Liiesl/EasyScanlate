//! Dialog-local thumbnails for the New Project dialog
//! (issue #107, plan section 8.4).
//!
//! Pipeline: dialog.set_image_paths starts a decode generation
//! here; spawn_decode runs the pure page-decode decode_cover on
//! the background executor (96x128 cover crop, legacy parity
//! with spawn_thumbs in the Iced UI) and the foreground
//! completion converts each DecodedPage into a dialog-local
//! Arc<RenderImage>. There is deliberately no dependency on the
//! project PageCache entity and no Home thumbnail cache: the
//! strip lives and dies with the dialog entity.
//!
//! Only the first MAX_THUMBS_SHOWN candidates are decoded
//! (legacy parity: the strip showed 8). Pending and failed
//! entries render as placeholder boxes so the strip shape is
//! stable while decodes are in flight; a trailing "+N" counts
//! candidates beyond the shown window.
//!
//! Results carry the strip generation; stale completions are
//! rejected rather than overwriting newer images.

use std::path::PathBuf;
use std::sync::Arc;

use easyscanlate_page_decode::DecodedPage;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, Styled as _, StyledImage as _, div, img, px,
};

use super::dialog::NewProjectDialog;
use crate::shell::theme::TEXT_LABEL;

/// Cover-decode size for strip thumbnails (legacy: 96x128).
pub(crate) const THUMB_DECODE_WIDTH: u32 = 96;
pub(crate) const THUMB_DECODE_HEIGHT: u32 = 128;

/// Display size of one thumbnail cell (legacy: 48x64).
pub(crate) const THUMB_DISPLAY_WIDTH: f32 = 48.0;
pub(crate) const THUMB_DISPLAY_HEIGHT: f32 = 64.0;

/// How many candidate images get a decoded thumbnail.
pub(crate) const MAX_THUMBS_SHOWN: usize = 8;

/// Debug selector prefix of one strip cell; the NP-02 test reads
/// the first and last cells to assert the strip's 48px geometry
/// survives the card width.
pub(crate) const THUMB_CELL_SELECTOR_PREFIX: &str = "new-project-thumb-";

/// Debug selector of the trailing "+N" chip, so the strip test can
/// assert the overflow label still follows the fixed cells.
pub(crate) const THUMB_OVERFLOW_SELECTOR: &str = "new-project-thumb-overflow";

/// One strip entry: the decode outcome. image is None while
/// pending or after a failed decode; the failed flag
/// distinguishes the two for tests/diagnostics.
#[derive(Clone)]
pub(crate) struct ThumbnailEntry {
    pub(crate) image: Option<Arc<RenderImage>>,
    pub(crate) failed: bool,
}

/// Dialog-local thumbnail strip state.
#[derive(Default)]
pub(crate) struct ThumbnailStrip {
    entries: Vec<ThumbnailEntry>,
    /// Total candidate images (including beyond the shown cap).
    total: usize,
    generation: u64,
}

impl ThumbnailStrip {
    /// Begin a new strip for `paths`: resets entries to pending
    /// placeholders for the first MAX_THUMBS_SHOWN candidates
    /// and returns the new generation.
    pub(crate) fn begin(&mut self, paths: &[PathBuf]) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.total = paths.len();
        self.entries = paths
            .iter()
            .take(MAX_THUMBS_SHOWN)
            .map(|_| ThumbnailEntry {
                image: None,
                failed: false,
            })
            .collect();
        self.generation
    }

    /// Current generation (stale-result guard).
    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Shown entries (pending, ready, or failed), in page order.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[ThumbnailEntry] {
        &self.entries
    }

    /// Total candidate images behind this strip.
    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        self.total
    }

    /// Candidates beyond the shown window ("+N").
    pub(crate) fn hidden_count(&self) -> usize {
        self.total.saturating_sub(self.entries.len())
    }

    /// Apply background decode results aligned with entries.
    /// Returns false (no change) for a stale generation.
    pub(crate) fn apply_decoded(
        &mut self,
        generation: u64,
        decoded: Vec<Option<DecodedPage>>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        for (entry, page) in self.entries.iter_mut().zip(decoded) {
            match page.and_then(render_image) {
                Some(image) => {
                    entry.image = Some(image);
                    entry.failed = false;
                }
                None => {
                    entry.image = None;
                    entry.failed = true;
                }
            }
        }
        true
    }

    /// Render the strip row: thumbnail cells (image or
    /// placeholder), then "+N" when candidates exceed the cap.
    /// Rendering clones Arc handles only; no decode or paint
    /// work happens here.
    ///
    /// Cells keep Iced's fixed 48x64 geometry (ui/src/new_project.rs:
    /// 25-26,318-368): the kit caps the dialog at viewport - 32px, so
    /// a narrow window can squeeze the card below the strip's width.
    /// The cells and the "+N" chip are therefore flex-shrink: 0; a
    /// squeezed card clips the overflowing strip instead of
    /// compressing the thumbnails.
    pub(crate) fn render(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let mut row = div().flex().items_center().gap_2();
        for (index, entry) in self.entries.iter().enumerate() {
            let cell = div()
                .debug_selector(move || format!("{THUMB_CELL_SELECTOR_PREFIX}{index}"))
                .w(px(THUMB_DISPLAY_WIDTH))
                .h(px(THUMB_DISPLAY_HEIGHT))
                .flex_shrink_0()
                .rounded(px(4.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background);
            row = row.child(
                cell.child(match &entry.image {
                    Some(image) => img(Arc::clone(image))
                        .w(px(THUMB_DISPLAY_WIDTH))
                        .h(px(THUMB_DISPLAY_HEIGHT))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div().size_full().into_any_element(),
                }),
            );
        }
        if self.hidden_count() > 0 {
            row = row.child(
                div()
                    .debug_selector(|| THUMB_OVERFLOW_SELECTOR.to_string())
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(TEXT_LABEL)
                    .text_color(theme.muted_foreground)
                    .child(format!("+{}", self.hidden_count())),
            );
        }
        row
    }
}

/// Convert a decoded page into a GPU-ready render image.
/// Pure buffer ownership transfer plus the RGBA -> BGRA swap the
/// `RenderImage` format requires (the aurora raster precedent).
pub(crate) fn render_image(page: DecodedPage) -> Option<Arc<RenderImage>> {
    let buffer = crate::bgra::image_from_rgba(page.width(), page.height(), page.into_rgba())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// Decode the first MAX_THUMBS_SHOWN paths on the background
/// executor. Returns one aligned result per path: Some(page)
/// on success, None on any decode failure (the strip keeps a
/// placeholder for failures, legacy parity).
pub(crate) fn decode_thumbnails(paths: &[PathBuf]) -> Vec<Option<DecodedPage>> {
    paths
        .iter()
        .map(|path| {
            easyscanlate_page_decode::decode_cover(path, THUMB_DECODE_WIDTH, THUMB_DECODE_HEIGHT)
                .ok()
        })
        .collect()
}

/// Start thumbnail decoding for the dialog's current candidate
/// images. Called from dialog.set_image_paths so every intake
/// route (picker, paste, drop) syncs the strip exactly once.
/// Replacing the retained task cancels the previous decode.
pub(crate) fn spawn_decode(dialog: &mut NewProjectDialog, cx: &mut Context<NewProjectDialog>) {
    let all_paths: Vec<PathBuf> = dialog.image_paths().to_vec();
    let generation = dialog.intake_mut().thumbnails.begin(&all_paths);
    let paths: Vec<PathBuf> = all_paths.iter().take(MAX_THUMBS_SHOWN).cloned().collect();
    if paths.is_empty() {
        dialog.intake_mut().thumb_task = None;
        return;
    }
    let task = cx.spawn(async move |this, cx| {
        let decoded = cx
            .background_spawn(async move { decode_thumbnails(&paths) })
            .await;
        let _ = this.update(cx, |dialog, cx| {
            if dialog
                .intake_mut()
                .thumbnails
                .apply_decoded(generation, decoded)
            {
                cx.notify();
            }
        });
    });
    dialog.intake_mut().thumb_task = Some(task);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn decoded(width: u32, height: u32) -> DecodedPage {
        DecodedPage::from_rgba(width, height, vec![128; (width * height * 4) as usize]).unwrap()
    }

    fn fake_paths(count: usize) -> Vec<PathBuf> {
        (0..count)
            .map(|i| PathBuf::from(format!("pages/{i:03}.png")))
            .collect()
    }

    #[test]
    fn begin_caps_entries_and_records_total() {
        let mut strip = ThumbnailStrip::default();
        let generation = strip.begin(&fake_paths(12));
        assert_eq!(strip.entries().len(), MAX_THUMBS_SHOWN);
        assert_eq!(strip.total(), 12);
        assert_eq!(strip.hidden_count(), 4);
        assert!(
            strip
                .entries()
                .iter()
                .all(|e| e.image.is_none() && !e.failed)
        );
        assert_eq!(strip.generation(), generation);

        // A fresh begin supersedes the previous generation.
        let next = strip.begin(&fake_paths(2));
        assert_eq!(next, generation.wrapping_add(1));
        assert_eq!(strip.total(), 2);
        assert_eq!(strip.hidden_count(), 0);
    }

    #[test]
    fn apply_decoded_converts_and_marks_failures() {
        let mut strip = ThumbnailStrip::default();
        let generation = strip.begin(&fake_paths(3));
        let applied = strip.apply_decoded(
            generation,
            vec![Some(decoded(4, 6)), None, Some(decoded(96, 128))],
        );
        assert!(applied);
        assert!(strip.entries()[0].image.is_some());
        assert!(!strip.entries()[0].failed);
        assert!(strip.entries()[1].image.is_none());
        assert!(
            strip.entries()[1].failed,
            "decode failure keeps a placeholder"
        );
        let image = strip.entries()[2].image.as_ref().unwrap();
        assert_eq!(image.size(0).width, 96u32.into());
        assert_eq!(image.size(0).height, 128u32.into());
    }

    #[test]
    fn stale_generation_is_rejected() {
        let mut strip = ThumbnailStrip::default();
        let first = strip.begin(&fake_paths(2));
        let second = strip.begin(&fake_paths(2));
        assert_ne!(first, second);
        let applied = strip.apply_decoded(first, vec![Some(decoded(2, 2)), Some(decoded(2, 2))]);
        assert!(
            !applied,
            "stale decode must not overwrite the current strip"
        );
        assert!(strip.entries().iter().all(|e| e.image.is_none()));
        assert!(strip.apply_decoded(second, vec![Some(decoded(2, 2)), None]));
        assert!(strip.entries()[0].image.is_some());
        assert!(strip.entries()[1].failed);
    }

    #[test]
    fn render_image_preserves_dimensions() {
        let image = render_image(decoded(3, 5)).expect("valid page converts");
        assert_eq!(image.size(0).width, 3u32.into());
        assert_eq!(image.size(0).height, 5u32.into());
        assert_eq!(image.frame_count(), 1);
    }

    #[test]
    fn decode_thumbnails_aligns_failures() {
        let dir =
            std::env::temp_dir().join(format!("easyscanlate-thumbs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([10, 20, 30, 255]),
        ))
        .save(&good)
        .unwrap();
        let bad = dir.join("missing.png");

        let decoded = decode_thumbnails(&[good.clone(), bad]);
        assert_eq!(decoded.len(), 2);
        let page = decoded[0].as_ref().expect("real png decodes");
        assert_eq!(
            (page.width(), page.height()),
            (THUMB_DECODE_WIDTH, THUMB_DECODE_HEIGHT)
        );
        assert!(
            decoded[1].is_none(),
            "missing file decodes to a placeholder"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
