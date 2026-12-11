//! Fake project data for the `test-ui` UI-development path
//! (issue #94, plan section 6.2).
//!
//! Legacy parity: the Iced binary's `test-ui` feature
//! (`src/app/boot.rs`) opened a white page with fake OCR entries
//! through the granular model-event path and left the tab clean
//! with a `test-ui.mmtl` path. This module is the GPUI port of
//! that fake boot: one 900x1200 page and a small batch of fake
//! OCR entries, applied exclusively through [`ProjectModel`]
//! mutators so subscribers see the same `ImageAdded` /
//! `EntriesAdded` / `EntryTextUpdated` events a real load would
//! emit. No direct `Project` mutation, no project IO, and no
//! engine dependency of any kind (only the pure model crate
//! types `ProjectModel` already wraps).
//!
//! Dev command (documented for UI iteration; verification stays
//! CI-only per the issue):
//!
//! ```text
//! cargo run -p easyscanlate-gpui --features test-ui
//! cargo test -p easyscanlate-gpui --features test-ui
//! ```
//!
//! The feature is empty in `crates/app/Cargo.toml`: it turns on
//! the shell's fake-tab host at boot (see `shell/test_ui.rs`)
//! and enables no optional dependency, so the `test-ui` graph
//! links no OCR/inpaint/styling/translation/engine crates.

use std::path::PathBuf;

use easyscanlate_model::{EntryId, EntrySource, ImageId, NewEntry, Quad};
use gpui_kit::Context;

use super::model::ProjectModel;

/// Display name of the fake project tab.
pub(crate) const FAKE_PROJECT_NAME: &str = "test-ui fake project";

/// Fake `.mmtl` path recorded on the model, mirroring the legacy
/// `test-ui.mmtl` tab path. Never opened or saved.
pub(crate) const FAKE_MMTL_PATH: &str = "test-ui.mmtl";

/// Name of the single fake page image.
pub(crate) const FAKE_PAGE_NAME: &str = "fake-white-page.png";

/// Fake page width in page coordinates (legacy fake page size).
pub(crate) const FAKE_PAGE_WIDTH: f32 = 900.0;

/// Fake page height in page coordinates (legacy fake page size).
pub(crate) const FAKE_PAGE_HEIGHT: f32 = 1200.0;

/// Status line left on the fake project, byte-identical to the
/// legacy `test-ui` boot status.
pub(crate) const FAKE_STATUS: &str =
    "TEST-UI build: fake white page with fake OCR entries and fake translation loaded.";

/// Fake translation stored on the first fake entry in the selected
/// profile, so translation display paths render without a provider.
pub(crate) const FAKE_TRANSLATION: &str = "Fake translation line.";

/// What [`populate_fake_project`] created, retained by callers
/// that need the stable ids (tests, future selection defaults).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FakeProject {
    /// Image id of the single fake page.
    pub(crate) image_id: ImageId,
    /// Entry ids in fake-OCR order (top to bottom).
    pub(crate) entry_ids: Vec<EntryId>,
}

/// Fake OCR entries for the fake page: a small batch spread over
/// the page-sized canvas, plain-ASCII stand-ins for the legacy
/// Korean lines (same count, source, score, and layout shape).
pub(crate) fn fake_ocr_entries() -> Vec<NewEntry> {
    let box_at = |cx: f32, cy: f32, bw: f32, bh: f32| Quad {
        points: [
            [cx - bw / 2.0, cy - bh / 2.0],
            [cx + bw / 2.0, cy - bh / 2.0],
            [cx + bw / 2.0, cy + bh / 2.0],
            [cx - bw / 2.0, cy + bh / 2.0],
        ],
    };
    let specs = [
        ("Fake OCR line one.", 0.50, 0.10, 0.28, 0.05),
        ("Second fake bubble text.", 0.45, 0.22, 0.32, 0.05),
        ("A third line for layout checks.", 0.55, 0.34, 0.30, 0.05),
        ("Short fake entry.", 0.35, 0.50, 0.24, 0.05),
        ("Another fake OCR entry here.", 0.60, 0.62, 0.32, 0.05),
        ("Final fake line at the bottom.", 0.45, 0.78, 0.26, 0.05),
    ];
    specs
        .into_iter()
        .map(|(text, fx, fy, fw, fh)| NewEntry {
            source: EntrySource::AutoOcr,
            text: text.to_string(),
            score: 0.9,
            quad: box_at(
                fx * FAKE_PAGE_WIDTH,
                fy * FAKE_PAGE_HEIGHT,
                fw * FAKE_PAGE_WIDTH,
                fh * FAKE_PAGE_HEIGHT,
            ),
        })
        .collect()
}

/// Populate `model` with the fake white page and fake OCR
/// entries through the [`ProjectModel`] event path, then leave
/// it clean like a freshly loaded project: dirty cleared, fake
/// `.mmtl` path recorded, fake status set (legacy boot parity).
///
/// Emits, in order, `ImageAdded`, `EntriesAdded`, and one
/// `EntryTextUpdated` for the fake translation on the first
/// entry; subscribers registered before this call observe all
/// three.
pub(crate) fn populate_fake_project(
    model: &mut ProjectModel,
    cx: &mut Context<ProjectModel>,
) -> FakeProject {
    let image_id = model.add_image(FAKE_PAGE_NAME, FAKE_PAGE_WIDTH, FAKE_PAGE_HEIGHT, cx);
    let entry_ids = model
        .append_ocr_for_image(image_id, fake_ocr_entries(), cx)
        .expect("fake entry batch is non-empty");
    model.set_translation(entry_ids[0], Some(FAKE_TRANSLATION.to_string()), cx);
    model.set_status(FAKE_STATUS, cx);
    model.mark_saved(PathBuf::from(FAKE_MMTL_PATH), cx);
    FakeProject {
        image_id,
        entry_ids,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use easyscanlate_model::{EntrySource, ModelEvent, Project};
    use gpui_kit::{AppContext as _, Context, Entity, Subscription, TestAppContext};

    use super::{
        FAKE_MMTL_PATH, FAKE_PAGE_HEIGHT, FAKE_PAGE_NAME, FAKE_PAGE_WIDTH, FAKE_PROJECT_NAME,
        FAKE_STATUS, FAKE_TRANSLATION, fake_ocr_entries, populate_fake_project,
    };
    use crate::features::project::model::ProjectModel;

    /// Test observer standing in for a future editor view:
    /// records every typed event payload delivered after
    /// subscription.
    struct Recorder {
        events: Vec<ModelEvent>,
        _subscriptions: Vec<Subscription>,
    }

    impl Recorder {
        fn new(model: &Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
            let subscribed = cx.subscribe(model, |this, _model, event: &ModelEvent, _cx| {
                this.events.push(event.clone());
            });
            Self {
                events: Vec::new(),
                _subscriptions: vec![subscribed],
            }
        }
    }

    /// Pure layer (guide: lowest layer that proves the
    /// behavior): the fake batch shape is stable, in-page, and
    /// top-to-bottom.
    #[test]
    fn fake_entries_are_a_stable_in_page_batch() {
        let entries = fake_ocr_entries();
        assert_eq!(entries.len(), 6);
        let mut previous_top = f32::NEG_INFINITY;
        let mut texts = Vec::new();
        for entry in &entries {
            assert_eq!(entry.source, EntrySource::AutoOcr);
            assert_eq!(entry.score, 0.9);
            assert!(!entry.text.is_empty());
            texts.push(entry.text.as_str());
            for [x, y] in entry.quad.points {
                assert!((0.0..=FAKE_PAGE_WIDTH).contains(&x), "quad x in page: {x}");
                assert!(
                    (0.0..=FAKE_PAGE_HEIGHT).contains(&y),
                    "quad y in page: {y}"
                );
            }
            let top = entry
                .quad
                .points
                .iter()
                .map(|point| point[1])
                .fold(f32::INFINITY, f32::min);
            assert!(top > previous_top, "entries ordered top to bottom");
            previous_top = top;
        }
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), entries.len(), "fake texts are distinct");
        assert_eq!(FAKE_PROJECT_NAME, "test-ui fake project");
    }

    /// GPUI context layer: populating through the ProjectModel
    /// event path emits the three model events in order and
    /// ends clean with the fake path/status, like a loaded
    /// project.
    #[gpui_kit::test]
    fn populate_fake_project_emits_events_and_ends_clean(cx: &mut TestAppContext) {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let recorder = {
            let model = model.clone();
            cx.new(move |cx| Recorder::new(&model, cx))
        };

        let fake = model.update(cx, |model, cx| populate_fake_project(model, cx));
        cx.run_until_parked();

        let profile_id =
            model.update(cx, |model, _cx| model.project().profiles.selected_id());
        let events = recorder.update(cx, |recorder, _cx| recorder.events.clone());
        assert_eq!(
            events,
            vec![
                ModelEvent::ImageAdded {
                    image_id: fake.image_id
                },
                ModelEvent::EntriesAdded {
                    image_id: fake.image_id,
                    ids: fake.entry_ids.clone(),
                },
                ModelEvent::EntryTextUpdated {
                    id: fake.entry_ids[0],
                    profile: profile_id,
                },
            ]
        );

        model.update(cx, |model, _cx| {
            assert!(!model.is_dirty(), "fake project ends clean");
            assert_eq!(model.mmtl_path(), Some(Path::new(FAKE_MMTL_PATH)));
            assert_eq!(model.status().as_str(), FAKE_STATUS);
            let project = model.project();
            assert_eq!(project.image_count(), 1);
            assert_eq!(project.images()[0].path, FAKE_PAGE_NAME);
            assert_eq!(project.images()[0].width, FAKE_PAGE_WIDTH);
            assert_eq!(project.images()[0].height, FAKE_PAGE_HEIGHT);
            assert_eq!(project.visible_count_for(fake.image_id), 6);
            assert_eq!(
                project.display_text_for(fake.entry_ids[0]),
                Some(FAKE_TRANSLATION)
            );
            assert_eq!(
                project.display_text_for(fake.entry_ids[1]),
                Some("Second fake bubble text.")
            );
        });

        // The recorded path is the literal legacy fake path.
        assert_eq!(
            PathBuf::from(FAKE_MMTL_PATH),
            PathBuf::from("test-ui.mmtl")
        );
    }
}