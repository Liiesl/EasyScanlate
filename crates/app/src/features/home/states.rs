//! Explicit list states for Home (issue #105): boot/reload
//! loading, ready, and a recoverable load failure.
//!
//! HomeView retains one [`HomeListState`] beside its snapshot.
//! The synchronous first snapshot from construction means the
//! very first frame already has rows (P3-01 fast-first-frame
//! parity), so `Loading` covers the boot-maintenance flight and
//! every explicit reload: while loading with rows already in
//! hand the rows stay on screen (stale-while-revalidate), and
//! only an empty list shows the loading placeholder. `Failed`
//! replaces the list body with the error and a Retry button -
//! the recovery path is always one click (or one `retry()` call)
//! away, and a successful reload lands back in `Ready` through
//! the same apply path as any snapshot refresh.
//!
//! The empty-list copy itself stays in `rows.rs`
//! (`HomeEmptyState`, legacy wording from #104); this module owns
//! only the states #104 did not have. No state here is a second
//! copy of the snapshot: `Failed` carries only the message.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::*;

use crate::shell::theme::{panel_muted, panel_text};

/// Loading placeholder copy.
pub(crate) const LOADING_MESSAGE: &str = "Loading projects\u{2026}";
/// Load-failure heading (legacy error-dialog wording pattern:
/// "Couldn't <verb> ...").
pub(crate) const ERROR_TITLE: &str = "Couldn't load projects";
/// Retry button label.
pub(crate) const RETRY_LABEL: &str = "Retry";
/// Stable id of the error-state Retry button.
pub(crate) const RETRY_ID: &str = "home-retry";

/// Intent handler for the error state's Retry button.
pub(crate) type RetryHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Retained list-load state of the Home surface. Transitions are
/// HomeView's: construction and `reload()` enter `Loading`, a
/// completed load enters `Ready`, a failed load enters `Failed`
/// (from which only `reload()`/`retry()` exits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeListState {
    /// A snapshot load is in flight (boot maintenance or reload).
    Loading,
    /// The retained snapshot is settled and renderable.
    Ready,
    /// The last load failed; carries the failure message for the
    /// error state. Recoverable via retry.
    Failed(SharedString),
}

impl Default for HomeListState {
    fn default() -> Self {
        Self::Ready
    }
}

impl HomeListState {
    pub(crate) fn is_loading(&self) -> bool {
        matches!(self, HomeListState::Loading)
    }

    pub(crate) fn is_ready(&self) -> bool {
        matches!(self, HomeListState::Ready)
    }

    /// The failure message when in the `Failed` state.
    pub(crate) fn error_message(&self) -> Option<&SharedString> {
        match self {
            HomeListState::Failed(message) => Some(message),
            HomeListState::Loading | HomeListState::Ready => None,
        }
    }
}

/// Loading placeholder: the kit spinner plus copy, centered in
/// the flexible list area (the same slot as the empty state).
#[derive(IntoElement)]
pub(crate) struct HomeLoadingState;

impl HomeLoadingState {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for HomeLoadingState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(panel_muted())
            .child(Spinner::new())
            .child(LOADING_MESSAGE)
    }
}

/// Load-failure state: the failure message plus a Retry button
/// wired to HomeView's reload. Value-like (`RenderOnce`): the
/// message and handler arrive from the entity each frame.
#[derive(IntoElement)]
pub(crate) struct HomeErrorState {
    message: SharedString,
    on_retry: RetryHandler,
}

impl HomeErrorState {
    pub(crate) fn new(message: SharedString, on_retry: RetryHandler) -> Self {
        Self { message, on_retry }
    }
}

impl RenderOnce for HomeErrorState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let on_retry = self.on_retry.clone();
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(panel_muted())
            .child(div().text_color(panel_text()).child(ERROR_TITLE))
            .child(self.message)
            .child(
                Button::new(RETRY_ID)
                    .label(RETRY_LABEL)
                    .on_click(move |event, window, cx| on_retry(event, window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ERROR_TITLE, HomeErrorState, HomeListState, LOADING_MESSAGE, RETRY_ID, RETRY_LABEL,
    };
    use gpui_kit::SharedString;
    use std::rc::Rc;

    #[test]
    fn list_state_predicates_follow_the_variant() {
        assert!(HomeListState::Loading.is_loading());
        assert!(!HomeListState::Loading.is_ready());
        assert!(HomeListState::Ready.is_ready());
        assert!(!HomeListState::Ready.is_loading());
        let failed = HomeListState::Failed("disk gone".into());
        assert!(!failed.is_loading());
        assert!(!failed.is_ready());
        assert_eq!(
            failed.error_message().map(|m| m.as_ref()),
            Some("disk gone")
        );
        assert_eq!(HomeListState::Ready.error_message(), None);
        assert_eq!(HomeListState::Loading.error_message(), None);
        assert_eq!(HomeListState::default(), HomeListState::Ready);
    }

    #[test]
    fn state_copy_and_retry_identity_are_pinned() {
        assert_eq!(LOADING_MESSAGE, "Loading projects\u{2026}");
        assert_eq!(ERROR_TITLE, "Couldn't load projects");
        assert_eq!(RETRY_LABEL, "Retry");
        assert_eq!(RETRY_ID, "home-retry");
    }

    #[test]
    fn error_state_carries_the_failure_message() {
        let handler: super::RetryHandler = Rc::new(|_event, _window, _cx| {});
        let state = HomeErrorState::new(SharedString::from("series.toml unreadable"), handler);
        assert_eq!(state.message.as_ref(), "series.toml unreadable");
    }
}
