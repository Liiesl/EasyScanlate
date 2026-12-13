//! `test-ui` fake project tab (issue #94, plan section 6.2).
//!
//! The shell hosts this view instead of the onboarding gate when
//! constructed with its test-ui constructor flag
//! (`AppShell::new_with_test_ui`), which the default
//! `AppShell::new` enables exactly when the `test-ui` cargo
//! feature is on. It renders the fake white page and fake OCR
//! entries built by `features::project::fake` through the
//! `ProjectModel` event path (`fake::populate_fake_project`),
//! so UI work (layout, styling, panels) can iterate against a
//! realistic project without real project IO or any engine.
//!
//! Dev command (verification stays CI-only per the issue):
//!
//! ```text
//! cargo run -p easyscanlate-gpui --features test-ui
//! cargo test -p easyscanlate-gpui --features test-ui
//! ```

use easyscanlate_model::{ModelEvent, Project};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::features::project::fake::{FAKE_PROJECT_NAME, populate_fake_project};
use crate::features::project::model::ProjectModel;

/// Whether a build enables the fake tab by default: exactly the
/// `test-ui` cargo feature (empty, so it links no engine crates).
pub(crate) fn test_ui_enabled_by_feature() -> bool {
    cfg!(feature = "test-ui")
}

/// Debug selector for the whole fake-tab view.
pub(crate) const TEST_UI_SELECTOR: &str = "shell-test-ui-view";

/// Debug selector for the white fake page surface inside the view.
pub(crate) const TEST_UI_PAGE_SELECTOR: &str = "shell-test-ui-fake-page";

/// Fake project tab view: owns one [`ProjectModel`] entity
/// populated with the fake project and re-renders when the
/// model changes (the same observe/subscribe shape the real
/// editor will use). Retained state lives on this entity; the
/// frame-local page markup is rebuilt per render from the
/// model snapshot (guide: elements are frame-local).
pub(crate) struct TestUiView {
    /// The fake project model, populated in `new` before any
    /// subscription exists (see there) and observed after.
    model: Entity<ProjectModel>,
    /// Typed-event subscription: counts delivered `ModelEvent`s.
    /// Kept for the view's lifetime; dropping it unsubscribes.
    _event_subscription: Subscription,
    /// Observer subscription: re-renders this view whenever the
    /// model notifies. Kept for the view's lifetime.
    _observation: Subscription,
    /// Number of `ModelEvent`s delivered since construction.
    /// Populate-at-construction events predate the subscription,
    /// so this counts only post-construction mutations.
    #[cfg(test)]
    events_received: usize,
}

impl TestUiView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        // Populate through the ProjectModel event path BEFORE
        // subscribing: the events are emitted to any present
        // subscriber of the model entity, and subscribing first
        // from inside this constructor would deliver them while
        // this view entity is still being built. The fake.rs
        // context test subscribes from outside a constructor and
        // proves the exact event sequence; here the populated
        // state is what the first frame renders, and the
        // subscriptions below cover every later mutation.
        model.update(cx, |model, cx| {
            populate_fake_project(model, cx);
        });
        let event_subscription = cx.subscribe(&model, |_this, _model, _event: &ModelEvent, _cx| {
            #[cfg(test)]
            {
                _this.events_received += 1;
            }
        });
        let observation = cx.observe(&model, |_this, _model, cx| cx.notify());
        Self {
            model,
            _event_subscription: event_subscription,
            _observation: observation,
            #[cfg(test)]
            events_received: 0,
        }
    }

    /// The retained fake project model entity.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// `ModelEvent`s delivered since construction (0 right after
    /// `new`; the construction-time populate predates the
    /// subscription by design, see `new`).
    #[cfg(test)]
    pub(crate) fn events_received(&self) -> usize {
        self.events_received
    }
}

impl Render for TestUiView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Owned snapshot first: cloning the status and display
        // texts out of the model read ends the borrow before
        // theme/element construction below.
        let (status, lines) = {
            let model = self.model.read(cx);
            let project = model.project();
            let lines = project
                .visible_entries()
                .map(|entry| {
                    project
                        .display_text_for(entry.id)
                        .unwrap_or(entry.text.as_str())
                        .to_owned()
                })
                .collect::<Vec<String>>();
            (model.status().clone(), lines)
        };

        div()
            .debug_selector(|| TEST_UI_SELECTOR.to_string())
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .gap_4()
            .p_4()
            .child(div().child(FAKE_PROJECT_NAME))
            .child(div().text_color(cx.theme().muted_foreground).child(status))
            .child(
                div()
                    .debug_selector(|| TEST_UI_PAGE_SELECTOR.to_string())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(
                        lines
                            .into_iter()
                            .map(|line| div().child(line))
                            .collect::<Vec<_>>(),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::TITLE_BAR_HEIGHT;
    use gpui_kit::test::TestWindowExt as _;

    use super::{TEST_UI_PAGE_SELECTOR, TEST_UI_SELECTOR, TestUiView};
    use crate::bootstrap::init_app;
    use crate::features::project::fake::FAKE_STATUS;
    use crate::preflight::PreflightOutcome;
    use crate::shell::AppShell;

    fn startup() -> PreflightOutcome {
        PreflightOutcome {
            initial_mmtl_path: None,
            ipc_listener: None,
        }
    }

    /// GPUI context layer: the view owns a populated, clean
    /// fake model, and the post-construction subscription is
    /// live (a later edit increments the delivered-event count
    /// and is observed).
    #[gpui_kit::test]
    fn test_ui_view_owns_populated_clean_fake_model(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (view, cx) = cx.add_window_view(|_window, cx| TestUiView::new(cx));
        cx.run_until_parked();

        let model = view.read_with(cx, |view, _cx| view.model().clone());
        assert_eq!(view.read_with(cx, |view, _cx| view.events_received()), 0);
        model.update(cx, |model, _cx| {
            assert!(!model.is_dirty());
            assert_eq!(model.status().as_str(), FAKE_STATUS);
            assert_eq!(
                model.mmtl_path().map(|path| path.to_path_buf()),
                Some(std::path::PathBuf::from("test-ui.mmtl"))
            );
            let project = model.project();
            assert_eq!(project.image_count(), 1);
            assert_eq!(project.visible_entries().count(), 6);
        });

        // A post-construction mutation travels the event path
        // into this view's subscription.
        let first_entry = model.update(cx, |model, _cx| {
            model
                .project()
                .visible_entries()
                .next()
                .map(|entry| entry.id)
        });
        let first_entry = first_entry.expect("fake entries exist");
        model.update(cx, |model, cx| {
            model.set_translation(first_entry, Some("Edited after boot.".to_string()), cx);
        });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |view, _cx| view.events_received()), 1);
    }

    /// Visual layer (guide: VisualTestContext): the shell
    /// constructed with the test-ui flag hosts the fake tab -
    /// page surface drawn with positive size below the chrome -
    /// instead of the gated placeholder views.
    #[gpui_kit::test]
    fn shell_with_test_ui_flag_hosts_fake_tab(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx
            .add_window_view(|window, cx| AppShell::new_with_test_ui(window, cx, startup(), true));
        cx.update(|window, cx| window.render_frame(cx));

        assert!(shell.read_with(cx, |shell, _cx| shell.is_test_ui()));
        let page = cx
            .debug_bounds(TEST_UI_PAGE_SELECTOR)
            .expect("fake white page is drawn");
        assert!(
            f32::from(page.size.width) > 0.0 && f32::from(page.size.height) > 0.0,
            "fake page has positive size: {page:?}"
        );
        assert!(
            f32::from(page.origin.y) > f32::from(TITLE_BAR_HEIGHT),
            "fake page sits below the title bar: {page:?}"
        );
        assert!(cx.debug_bounds(TEST_UI_SELECTOR).is_some());

        let model = shell.read_with(cx, |shell, _cx| {
            shell
                .test_ui_view()
                .expect("test-ui flag retains the fake view")
                .read(_cx)
                .model()
                .clone()
        });
        model.update(cx, |model, _cx| {
            assert_eq!(model.project().image_count(), 1);
            assert_eq!(model.project().visible_entries().count(), 6);
            assert!(!model.is_dirty());
        });
    }

    /// Default construction (no flag, no `test-ui` feature)
    /// keeps the production gate: no fake view is retained and
    /// nothing fake is drawn.
    #[gpui_kit::test]
    fn shell_without_test_ui_flag_hosts_no_fake_tab(cx: &mut TestAppContext) {
        cx.update(init_app);
        let (shell, cx) = cx
            .add_window_view(|window, cx| AppShell::new_with_test_ui(window, cx, startup(), false));
        cx.update(|window, cx| window.render_frame(cx));

        assert!(!shell.read_with(cx, |shell, _cx| shell.is_test_ui()));
        assert!(shell.read_with(cx, |shell, _cx| shell.test_ui_view().is_none()));
        assert!(cx.debug_bounds(TEST_UI_PAGE_SELECTOR).is_none());
        assert!(cx.debug_bounds(TEST_UI_SELECTOR).is_none());
    }
}
