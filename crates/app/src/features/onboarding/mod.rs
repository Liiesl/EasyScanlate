//! Onboarding feature (plan section 3.2: module-first inside the
//! GPUI binary until a crate boundary pays off): the retained
//! onboarding wizard entity (issue #118, plan section 8.5).
//!
//! `OnboardingView` is the real view behind the shell gate
//! (shell/mod.rs maps incomplete onboarding to it): a blocking
//! state machine - welcome, models, preferences, translation,
//! done - rendered with a display-only `Stepper` (navigation
//! goes through the Back/Next row so the models gate cannot be
//! skipped by clicking a step), model rows with `Progress`,
//! and the shared connect form body reused from Settings.
//! Step bodies live in steps.rs, the pure step/preference
//! rules in state.rs, and the per-model download state and
//! producer-thread bridge in downloads.rs.
//!
//! Completion semantics: preference and connection writes
//! persist immediately through the shell-owned
//! `Entity<SettingsState>` write-through store. The completion
//! flag itself is persisted ONLY by Finish on the Done step,
//! after re-validating that every mandatory model is present
//! (legacy parity); it then emits `OnboardingEvent::Completed`
//! so the shell re-renders and its per-render gate read sees
//! the stored flag flip and unblocks Home. The translation
//! step's Skip advances to Done without connecting (and
//! without completing). The models step cannot be advanced
//! past until all mandatory downloads are Done.
//!
//! Focus: tracked handles for the nav/download/provider
//! buttons are created once in `new`; step changes focus the
//! primary nav button, selecting a provider focuses the first
//! connect field, and a successful connect or form cancel
//! returns focus to the primary nav button / invoking row
//! button (guide: coding-guides focus section). Nothing
//! requests focus from render.

use std::collections::BTreeMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement, SharedString, Styled as _, Subscription, Window, div, px,
};

use easyscanlate_translation_session::{SUPPORTED_PROVIDERS, TranslationSession, is_local};

use crate::features::settings_ui::connect::{
    CUSTOM_PROVIDER_IDS, build_connection, fields_for_provider,
};
use crate::settings_state::SettingsState;
use crate::shell::theme::TEXT_SMALL;

pub(crate) mod downloads;
pub(crate) mod state;
pub(crate) mod steps;

use downloads::ModelDownloads;
use state::{AutoPreference, OnboardingStep, mark_completed, next_font_size};

/// Debug selector / element id of the primary nav button
/// (Get started / Next / Finish per step).
pub(crate) const NEXT_SELECTOR: &str = "onboarding-next";
/// Debug selector / element id of the Back button.
pub(crate) const BACK_SELECTOR: &str = "onboarding-back";
/// Debug selector / element id of the translation Skip button.
pub(crate) const SKIP_SELECTOR: &str = "onboarding-skip";
/// Debug selector / element id of the wizard card surface.
pub(crate) const CARD_SELECTOR: &str = "onboarding-card";
/// Debug selector / element id of the scrollable step body.
pub(crate) const STEP_BODY_SELECTOR: &str = "onboarding-step-body";

/// Wizard card width: the legacy wizard card is a fixed 560px
/// wide (ui/src/onboarding.rs:1209-1221).
const WIZARD_WIDTH: gpui_kit::Pixels = px(560.);
/// Wizard card height; the step body scrolls inside.
const WIZARD_HEIGHT: gpui_kit::Pixels = px(520.);
/// Wizard card corner radius: the legacy card uses 12, not the
/// kit theme radius (6).
const WIZARD_RADIUS: f32 = 12.0;

/// Semantic events emitted by the wizard. The shell subscribes
/// to `Completed` to re-render through its gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnboardingEvent {
    /// Finish persisted the completion flag; the shell gate
    /// now unblocks (its read flips on the next frame).
    Completed,
}

/// Retained onboarding wizard entity. Constructed once by the
/// shell with the shared settings/session handles; hosted by
/// the shell gate while onboarding is incomplete (shell/mod.rs
/// dispatch). The connect inputs and every focus handle are
/// created once here and never rebuilt by render.
pub(crate) struct OnboardingView {
    /// The one shell-owned settings entity (ADR-0001 D7):
    /// preference/completion/connect writes persist through it.
    settings: Entity<SettingsState>,
    /// The one shared translation-session entity (#99):
    /// connect validation/storage and provider partitioning.
    session: Entity<TranslationSession>,
    /// Current wizard step (state.rs machine).
    step: OnboardingStep,
    /// Per-model download rows, tasks, generations, flags.
    downloads: ModelDownloads,
    /// Inline navigation/finish error line.
    error: Option<SharedString>,
    /// Provider whose inline connect form is expanded.
    connect_provider: Option<String>,
    /// Retained masked API-key input (shared form body).
    api_key_input: Entity<InputState>,
    /// Retained base-URL input.
    base_url_input: Entity<InputState>,
    /// Retained model-id input.
    model_input: Entity<InputState>,
    /// Inline connect validation error.
    connect_error: Option<SharedString>,
    /// Created-once tracked focus handles keyed by selector.
    focus_handles: BTreeMap<String, FocusHandle>,
    /// Retained scroll handle for the step body.
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OnboardingEvent> for OnboardingView {}

impl OnboardingView {
    /// Create the wizard exactly once: retained connect inputs
    /// (masked key, created like the Connect dialog's), input
    /// subscriptions (edit clears the inline error, Enter
    /// submits - ConnectDialog precedent), settings/session
    /// observation, one tracked focus handle per nav/provider
    /// button, and the model rows snapshot from disk.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Entity<SettingsState>,
        session: Entity<TranslationSession>,
    ) -> Self {
        let api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("sk-\u{2026}")
        });
        let base_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:11434/v1"));
        let model_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("llama-3.1-8b"));

        let mut subscriptions: Vec<Subscription> = Vec::new();
        for input in [&api_key_input, &base_url_input, &model_input] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _state, event, window, cx| match event {
                    InputEvent::Change => {
                        if this.connect_error.is_some() {
                            this.connect_error = None;
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.submit_connect(window, cx);
                    }
                    _ => {}
                },
            ));
        }
        subscriptions.push(cx.observe(&settings, |_this, _settings, cx| {
            cx.notify();
        }));
        subscriptions.push(cx.observe(&session, |_this, _session, cx| {
            cx.notify();
        }));

        let mut focus_handles: BTreeMap<String, FocusHandle> = BTreeMap::new();
        for key in [NEXT_SELECTOR, BACK_SELECTOR, SKIP_SELECTOR, steps::DOWNLOAD_ALL_SELECTOR] {
            focus_handles.insert(key.to_string(), cx.focus_handle().tab_stop(true));
        }
        let mut provider_ids: Vec<String> = SUPPORTED_PROVIDERS
            .iter()
            .map(|provider| provider.id.clone())
            .collect();
        provider_ids.extend(CUSTOM_PROVIDER_IDS.iter().map(|id| id.to_string()));
        for id in &provider_ids {
            for key in [
                steps::provider_connect_selector(id),
                steps::provider_reconnect_selector(id),
                steps::provider_disconnect_selector(id),
                steps::provider_close_selector(id),
                steps::download_retry_selector(id),
                steps::download_cancel_selector(id),
            ] {
                focus_handles.entry(key).or_insert_with(|| cx.focus_handle().tab_stop(true));
            }
        }

        Self {
            settings,
            session,
            step: OnboardingStep::Welcome,
            downloads: ModelDownloads::from_disk(),
            error: None,
            connect_provider: None,
            api_key_input,
            base_url_input,
            model_input,
            connect_error: None,
            focus_handles,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Current wizard step.
    #[cfg(test)]
    pub(crate) fn step(&self) -> OnboardingStep {
        self.step
    }

    /// Restart the wizard at Welcome for the Setup Wizard replay
    /// card (ST-13; legacy \`handle_replay\` builds a fresh
    /// \`OnboardingState\`): drop the previous run's step, inline
    /// errors, expanded connect form and download state, and
    /// re-snapshot the model rows from disk. The card resets the
    /// stored completion flag first, so the shell gate hosts this
    /// entity again; nothing here writes settings.
    pub(crate) fn restart(&mut self, cx: &mut Context<Self>) {
        self.step = OnboardingStep::Welcome;
        self.error = None;
        self.connect_provider = None;
        self.connect_error = None;
        self.downloads = ModelDownloads::from_disk();
        self.scroll_handle = ScrollHandle::new();
        cx.notify();
    }

    /// The download state (rows/tasks).
    #[cfg(test)]
    pub(crate) fn downloads(&self) -> &ModelDownloads {
        &self.downloads
    }

    /// The shared translation-session entity.
    #[cfg(test)]
    pub(crate) fn session(&self) -> &Entity<TranslationSession> {
        &self.session
    }

    /// The shell-owned settings entity.
    #[cfg(test)]
    pub(crate) fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// Provider whose connect form is expanded, if any.
    #[cfg(test)]
    pub(crate) fn connect_provider(&self) -> Option<&str> {
        self.connect_provider.as_deref()
    }

    /// Retained masked API-key input handle.
    #[cfg(test)]
    pub(crate) fn api_key_input(&self) -> &Entity<InputState> {
        &self.api_key_input
    }

    /// Current inline connect validation error, if any.
    #[cfg(test)]
    pub(crate) fn connect_error(&self) -> Option<&SharedString> {
        self.connect_error.as_ref()
    }

    /// Persist one settings mutation through the write-through
    /// store (ConnectDialog/ManageModels precedent). Persist
    /// failures are ignored: the in-memory session mutation
    /// that preceded the call stays the picker truth.
    fn persist_settings(
        &self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut easyscanlate_settings::Settings),
    ) {
        self.settings.update(cx, |state, cx| {
            let _ = state.update(mutate, cx);
        });
    }

    fn focus_selector(&self, selector: &str, window: &mut Window, cx: &mut App) {
        if let Some(handle) = self.focus_handles.get(selector) {
            handle.focus(window, cx);
        }
    }

    fn focus_next(&self, window: &mut Window, cx: &mut App) {
        self.focus_selector(NEXT_SELECTOR, window, cx);
    }

    /// Advance the wizard. The Done step finishes instead
    /// (see `finish`). The models step blocks with the legacy
    /// error line until every mandatory model is Done.
    pub(crate) fn go_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step == OnboardingStep::Done {
            self.finish(window, cx);
            return;
        }
        if !self.step.can_advance(self.downloads.is_all_done()) {
            self.error = Some(SharedString::from("Download all models to continue"));
            cx.notify();
            return;
        }
        self.error = None;
        self.step = self.step.next();
        cx.notify();
        self.focus_next(window, cx);
    }

    /// Step back (not offered on Welcome/Done).
    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.step.can_go_back() {
            return;
        }
        self.error = None;
        self.step = self.step.previous();
        cx.notify();
        self.focus_next(window, cx);
    }

    /// Skip the translation step: dismiss any expanded form
    /// and advance to Done. Does not connect and does not
    /// persist completion (Finish on Done does that).
    pub(crate) fn skip_translation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != OnboardingStep::Translation {
            return;
        }
        self.connect_provider = None;
        self.connect_error = None;
        self.error = None;
        self.step = OnboardingStep::Done;
        cx.notify();
        self.focus_next(window, cx);
    }

    /// Finish from the Done step: re-validate downloads, then
    /// persist completion (flag + current version) through the
    /// settings entity and emit `OnboardingEvent::Completed`.
    /// A validation failure keeps the flag unset and shows the
    /// legacy error inline.
    pub(crate) fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.downloads.is_all_done() {
            self.error = Some(SharedString::from("Cannot finish: models still missing"));
            cx.notify();
            self.focus_next(window, cx);
            return false;
        }
        self.error = None;
        self.persist_settings(cx, mark_completed);
        cx.emit(OnboardingEvent::Completed);
        cx.notify();
        true
    }

    /// Flip the aurora dark/light preference (legacy toggle).
    pub(crate) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let is_dark = self.settings.read(cx).settings().aurora_is_dark;
        self.persist_settings(cx, move |s| s.aurora_is_dark = !is_dark);
        cx.notify();
    }

    /// Step the UI font size by one point (legacy clamp).
    pub(crate) fn adjust_font_size(&mut self, increase: bool, cx: &mut Context<Self>) {
        let current = self.settings.read(cx).settings().ui_font_size;
        let next = next_font_size(current, increase);
        if next == current {
            return;
        }
        self.persist_settings(cx, move |s| s.ui_font_size = next);
        cx.notify();
    }

    /// Write one automation preference (no-op when unchanged).
    pub(crate) fn set_auto_preference(
        &mut self,
        preference: AutoPreference,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        if preference.read(self.settings.read(cx).settings()) == value {
            return;
        }
        self.persist_settings(cx, move |s| preference.apply(s, value));
        cx.notify();
    }

    /// Start (or retry) one model's download: a producer
    /// thread plus an owned consumer task polling its channel
    /// on a timer (downloads.rs bridge). In tests the thread
    /// is not spawned (the row still enters Downloading so
    /// cancel/state tests stay deterministic - the Connect
    /// refresh cfg(test) precedent); in no-models builds the
    /// row fails unavailable instead (legacy stub parity).
    pub(crate) fn start_download(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((generation, flag)) = self.downloads.begin_download(id) else {
            return;
        };
        let _ = &flag;
        #[cfg(not(feature = "models"))]
        {
            self.downloads.apply_outcome(
                id,
                generation,
                downloads::DownloadOutcome::Failed(
                    "Model downloads are unavailable in this build.".to_string(),
                ),
            );
            cx.notify();
            return;
        }
        #[cfg(all(feature = "models", test))]
        {
            cx.notify();
            return;
        }
        #[cfg(all(feature = "models", not(test)))]
        {
            use std::sync::mpsc::TryRecvError;
            let (progress_rx, outcome_rx) = downloads::spawn_producer(id, flag);
            let model_id = id.to_string();
            let task = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(downloads::POLL_INTERVAL).await;
                    let mut latest = None;
                    while let Ok(sample) = progress_rx.try_recv() {
                        latest = Some(sample);
                    }
                    let outcome = match outcome_rx.try_recv() {
                        Ok(outcome) => Some(outcome),
                        Err(TryRecvError::Disconnected) => Some(downloads::DownloadOutcome::Failed(
                            "download channel closed".to_string(),
                        )),
                        Err(TryRecvError::Empty) => None,
                    };
                    let is_terminal = outcome.is_some();
                    let updated = this.update(cx, |view, cx| {
                        if let Some((percent, downloaded, total)) = latest {
                            view.downloads.apply_progress(
                                &model_id,
                                generation,
                                percent,
                                downloaded,
                                total,
                            );
                        }
                        if let Some(outcome) = outcome {
                            view.downloads.apply_outcome(&model_id, generation, outcome);
                        }
                        cx.notify();
                    });
                    if updated.is_err() || is_terminal {
                        break;
                    }
                }
            });
            self.downloads.store_task(id, task);
            cx.notify();
        }
    }

    /// Start every missing model (Download all / Retry failed).
    pub(crate) fn download_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .downloads
            .rows()
            .iter()
            .filter(|row| {
                !matches!(
                    row.status,
                    downloads::DownloadStatus::Done | downloads::DownloadStatus::Downloading { .. }
                )
            })
            .map(|row| row.id.clone())
            .collect();
        for id in &ids {
            self.start_download(id, cx);
        }
    }

    /// Cancel one in-flight download (producer flag +
    /// generation bump + consumer task drop in downloads.rs).
    pub(crate) fn cancel_download(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.downloads.cancel(id) {
            cx.notify();
        }
    }

    /// Expand the inline connect form for 'provider_id': seed
    /// the retained inputs from the persisted connection
    /// (ConnectDialog::prepare parity: local providers start
    /// with a blank key), clear any inline error, and focus
    /// the first field. Selecting another provider reseeds.
    pub(crate) fn select_provider(
        &mut self,
        provider_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connect_provider = Some(provider_id.to_string());
        self.connect_error = None;
        let existing = self
            .settings
            .read(cx)
            .settings()
            .connections
            .get(provider_id)
            .cloned();
        let (api_key, base_url, model) = match &existing {
            Some(connection) => (
                if is_local(provider_id) {
                    String::new()
                } else {
                    connection.api_key.clone()
                },
                connection.base_url.clone().unwrap_or_default(),
                connection.model.clone().unwrap_or_default(),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        self.api_key_input
            .update(cx, |state, cx| state.set_value(api_key, window, cx));
        // Shared ConnectDialogContent parity (ST-19): the
        // base-URL example is a provider-specific placeholder,
        // reseeded whenever the selected provider changes.
        let fields = fields_for_provider(provider_id);
        self.base_url_input.update(cx, |state, cx| {
            state.set_placeholder(fields.base_url_placeholder, window, cx);
            state.set_value(base_url, window, cx);
        });
        self.model_input
            .update(cx, |state, cx| state.set_value(model, window, cx));
        cx.notify();
        let first_field = if fields.show_api_key {
            self.api_key_input.clone()
        } else {
            self.base_url_input.clone()
        };
        first_field.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Collapse the inline form without connecting, returning
    /// focus to the invoking row button (or the nav button
    /// when the invoking row no longer applies).
    pub(crate) fn cancel_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider_id = self.connect_provider.take();
        self.connect_error = None;
        cx.notify();
        if let Some(provider_id) = provider_id {
            // The collapsed action follows the row state: a
            // connected row shows Disconnect, an available one
            // Connect (legacy wizard row buttons).
            let connected = self
                .settings
                .read(cx)
                .settings()
                .connections
                .contains_key(&provider_id);
            let selector = if connected {
                steps::provider_disconnect_selector(&provider_id)
            } else {
                steps::provider_connect_selector(&provider_id)
            };
            self.focus_selector(&selector, window, cx);
        }
    }

    /// Disconnect one provider from the wizard row: remove it
    /// from the session (which reselects its fallback) and from
    /// the persisted connections, clearing 'last_provider' when
    /// it pointed at this provider (legacy TranslateDisconnect /
    /// Translation settings tab parity). Returns whether a
    /// connection was removed; a disconnected row falls back to
    /// the Available section with a Connect button.
    pub(crate) fn disconnect_provider(
        &mut self,
        provider_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let removed = self
            .session
            .update(cx, |session, cx| session.disconnect(provider_id, cx));
        if removed.is_err() {
            return false;
        }
        if self.connect_provider.as_deref() == Some(provider_id) {
            self.connect_provider = None;
        }
        let provider_id = provider_id.to_string();
        self.persist_settings(cx, move |s| {
            s.connections.remove(&provider_id);
            if s.last_provider.as_deref() == Some(provider_id.as_str()) {
                s.last_provider = None;
            }
        });
        cx.notify();
        true
    }

    /// Submit the inline form through the shared seam:
    /// `build_connection` shapes the payload, the session
    /// validates and stores it, the settings mirror persists
    /// it (plus last_provider), the session model refresh
    /// kicks, and the retained key field clears. Validation
    /// failures stay inline and write nothing (ConnectDialog
    /// precedent, minus the dialog close).
    pub(crate) fn submit_connect(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(provider_id) = self.connect_provider.clone() else {
            self.connect_error = Some(SharedString::from("Choose a provider first."));
            cx.notify();
            return false;
        };
        let connection = build_connection(
            &provider_id,
            &self.api_key_input.read(cx).value(),
            &self.base_url_input.read(cx).value(),
            &self.model_input.read(cx).value(),
        );
        let submitted = self.session.update(cx, |session, cx| {
            session.connect(provider_id.clone(), connection.clone(), cx)
        });
        if let Err(error) = submitted {
            self.connect_error = Some(SharedString::from(error.to_string()));
            cx.notify();
            return false;
        }
        self.connect_error = None;
        let stored_id = provider_id.clone();
        let stored_connection = connection.clone();
        self.persist_settings(cx, move |s| {
            s.connections.insert(stored_id.clone(), stored_connection);
            s.last_provider = Some(stored_id);
        });
        // Skipped in unit tests (ConnectDialog precedent: the
        // deterministic test scheduler cannot drive the real
        // fetch's reactive wakeups).
        #[cfg(not(test))]
        self.session.update(cx, |session, cx| session.refresh_models(cx));
        self.api_key_input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.connect_provider = None;
        cx.notify();
        self.focus_next(window, cx);
        true
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().flex().items_center().gap_2();
        if self.step.can_go_back() {
            let mut back = Button::new(BACK_SELECTOR).label("Back");
            if let Some(handle) = self.focus_handles.get(BACK_SELECTOR) {
                back = back.track_focus(handle);
            }
            nav = nav.child(
                div()
                    .debug_selector(|| BACK_SELECTOR.to_string())
                    .child(
                        back.on_click(cx.listener(|this, _event, window, cx| {
                            this.go_back(window, cx);
                        })),
                    ),
            );
        }
        nav = nav.child(div().flex_1());
        if self.step == OnboardingStep::Models && !self.downloads.is_all_done() {
            nav = nav.child(
                div()
                    .text_size(TEXT_SMALL)
                    .text_color(cx.theme().danger)
                    .child("Download all models to continue"),
            );
        }
        if self.step == OnboardingStep::Translation {
            let mut skip = Button::new(SKIP_SELECTOR).ghost().label("Skip for now");
            if let Some(handle) = self.focus_handles.get(SKIP_SELECTOR) {
                skip = skip.track_focus(handle);
            }
            nav = nav.child(
                div()
                    .debug_selector(|| SKIP_SELECTOR.to_string())
                    .child(
                        skip.on_click(cx.listener(|this, _event, window, cx| {
                            this.skip_translation(window, cx);
                        })),
                    ),
            );
        }
        let mut next = Button::new(NEXT_SELECTOR)
            .primary()
            .label(self.step.next_label())
            .disabled(
                self.step == OnboardingStep::Models && !self.downloads.is_all_done(),
            );
        if let Some(handle) = self.focus_handles.get(NEXT_SELECTOR) {
            next = next.track_focus(handle);
        }
        nav.child(
            div()
                .debug_selector(|| NEXT_SELECTOR.to_string())
                .child(
                    next.on_click(cx.listener(|this, _event, window, cx| {
                        this.go_next(window, cx);
                    })),
                ),
        )
    }
}

/// Display-only Stepper items, one per wizard step in
/// `OnboardingStep::ALL` order. `OnboardingStep::label` is the
/// single owner of the step names so the Stepper cannot drift
/// from the state machine's wording (P8 dead-code audit).
fn stepper_items() -> [StepperItem; OnboardingStep::ALL.len()] {
    OnboardingStep::ALL.map(|step| StepperItem::new().child(step.label()))
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let step_content = self.render_step_content(cx);

        // Card chrome (ON-03, #349): the legacy wizard is a
        // 560x520 PANEL_BG surface, radius 12, no border, so it
        // reads as a panel over the aurora instead of blending
        // into the page background (ui/src/onboarding.rs:1209-1221).
        let mut card = div()
            .debug_selector(|| CARD_SELECTOR.to_string())
            .flex()
            .flex_col()
            .gap_3()
            .w(WIZARD_WIDTH)
            .h(WIZARD_HEIGHT)
            .p_4()
            .rounded(px(WIZARD_RADIUS))
            .bg(crate::shell::theme::panel_bg())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(TEXT_SMALL).text_color(muted).child("Setup"))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(TEXT_SMALL)
                            .text_color(muted)
                            .child(format!(
                                "{}/{}",
                                self.step.index() + 1,
                                OnboardingStep::ALL.len()
                            )),
                    ),
            )
            .child(
                Stepper::new("onboarding-stepper")
                    .selected_index(self.step.index())
                    .disabled(true)
                    .items(stepper_items()),
            )
            // .id() first: overflow_y_scroll/track_scroll live on
            // the Stateful wrapper (SettingsView body precedent).
            .child(
                div()
                    .id("onboarding-step-body")
                    .debug_selector(|| STEP_BODY_SELECTOR.to_string())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .child(step_content),
            );
        if let Some(error) = &self.error {
            card = card.child(div().text_size(TEXT_SMALL).text_color(danger).child(error.clone()));
        }
        card = card.child(self.render_nav(cx));

        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_4()
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, size,
    };

    use easyscanlate_translation_session::TranslationSession;

    use crate::settings_state::SettingsState;

    use super::downloads::{DownloadStatus, ModelDownloadRow};
    use super::*;

    fn mount_view(
        cx: &mut TestAppContext,
    ) -> (
        Entity<OnboardingView>,
        Entity<TranslationSession>,
        Entity<SettingsState>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let settings_value = easyscanlate_settings::Settings::default();
        let for_session = settings_value.clone();
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|_| TranslationSession::from_settings(&for_session));
            let settings = cx.new(|_| SettingsState::new(settings_value.clone()));
            OnboardingView::new(window, cx, settings, session)
        });
        let (session, settings) = view.read_with(vcx, |view, _cx| {
            (view.session().clone(), view.settings().clone())
        });
        (view, session, settings, vcx)
    }

    fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect("click target is drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    }

    fn restore_store(original: easyscanlate_settings::Settings) {
        let _ = easyscanlate_settings::modify(|s| *s = original);
    }

    fn test_row(id: &str, status: DownloadStatus) -> ModelDownloadRow {
        ModelDownloadRow {
            id: id.to_string(),
            description: format!("{id} description"),
            status,
        }
    }

    /// Acceptance: the Stepper owns exactly one item per wizard
    /// step, so its labels and order cannot drift from the
    /// `OnboardingStep::ALL` state machine.
    #[test]
    fn stepper_has_one_item_per_step() {
        assert_eq!(stepper_items().len(), OnboardingStep::ALL.len());
    }

    /// Acceptance (ON-03, #349): the wizard card keeps the legacy
    /// 560x520 fixed surface (ui/src/onboarding.rs:1211-1212),
    /// centered with the page's 16px padding (ui/src/onboarding.rs:1235),
    /// so it reads as a panel over the aurora instead of a surface
    /// that blends into the page background.
    #[gpui_kit::test]
    fn wizard_card_keeps_legacy_size_and_centering(cx: &mut TestAppContext) {
        let (_view, _session, _settings, vcx) = mount_view(cx);
        vcx.simulate_resize(size(px(1024.), px(600.)));
        vcx.update(|window, cx| window.render_frame(cx));

        let card = vcx
            .debug_bounds(CARD_SELECTOR)
            .expect("the wizard card is drawn");
        assert_eq!(
            f32::from(card.size.width),
            560.0,
            "legacy card width is fixed at 560px"
        );
        assert_eq!(
            f32::from(card.size.height),
            520.0,
            "legacy card height is fixed at 520px"
        );
        // 1024x600 with p_4: (1024 - 560) / 2 and (600 - 520) / 2.
        assert!(
            (f32::from(card.origin.x) - 232.0).abs() < 0.5,
            "card is horizontally centered, got {:?}",
            card.origin
        );
        assert!(
            (f32::from(card.origin.y) - 40.0).abs() < 0.5,
            "card is vertically centered, got {:?}",
            card.origin
        );
    }

    /// Acceptance (ON-04, #350): the wizard keeps the legacy inner
    /// cards - 6% white fill, 8% white 1px border, radius 8, and the
    /// legacy padding - around the welcome benefits, every model
    /// row, Appearance/Automation, the translation sections plus
    /// Tip, and Next steps; translation section headings keep their
    /// full-width 8% rule (ui/src/onboarding.rs:22-33,44-54,
    /// 566-571,686-691,800-801,856-861,985-1113,1038-1044).
    #[gpui_kit::test]
    fn inner_cards_and_section_rules_match_legacy(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, ScrollEvent, point};

        use super::steps::{
            APPEARANCE_CARD_SELECTOR, APPEARANCE_CONTENT_SELECTOR, AUTOMATION_CARD_SELECTOR,
            AUTOMATION_CONTENT_SELECTOR, AVAILABLE_CARD_SELECTOR, CONNECTED_CARD_SELECTOR,
            NEXT_STEPS_CARD_SELECTOR, RECOMMENDED_CARD_SELECTOR, TIP_CARD_SELECTOR,
            WELCOME_BENEFITS_SELECTOR, WELCOME_CARD_SELECTOR, model_card_selector,
            section_rule_selector,
        };

        let (view, _session, _settings, vcx) = mount_view(cx);
        vcx.simulate_resize(size(px(1024.), px(600.)));
        vcx.update(|window, cx| window.render_frame(cx));
        // Legacy scale::s is base_px / 12 * the UI font size, which
        // the kit Root applies as the window rem. The test mounts the
        // view directly (no Root), so read the window rem that the
        // rendered design_rems lengths actually resolved against.
        let rem = vcx.update(|window, _cx| f32::from(window.rem_size()));
        let welcome_inset = rem + 1.0;
        let model_inset = 8.0 / 12.0 * rem + 1.0;
        let card_inset = 10.0 / 12.0 * rem + 1.0;

        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");

        // Welcome benefits: a full-width card with the legacy 12px
        // padding inside its 1px border.
        let welcome = vcx
            .debug_bounds(WELCOME_CARD_SELECTOR)
            .expect("the welcome benefits card is drawn");
        assert_eq!(
            f32::from(welcome.size.width),
            f32::from(body.size.width),
            "the welcome card fills the step body"
        );
        let benefits = vcx
            .debug_bounds(WELCOME_BENEFITS_SELECTOR)
            .expect("the welcome benefits content is drawn");
        assert!(
            (f32::from(benefits.origin.x) - f32::from(welcome.origin.x) - welcome_inset).abs()
                < 0.5,
            "the welcome card keeps its 12px padding + 1px border, got {:?} vs {:?}",
            benefits.origin,
            welcome.origin
        );
        assert!(
            (f32::from(benefits.origin.y) - f32::from(welcome.origin.y) - welcome_inset).abs()
                < 0.5,
            "the welcome card keeps its 12px padding + 1px border, got {:?} vs {:?}",
            benefits.origin,
            welcome.origin
        );

        // Models: every row is an 8px-padded card.
        view.update(vcx, |view, cx| {
            view.downloads
                .replace_rows(vec![test_row("a", DownloadStatus::NotStarted)]);
            view.step = OnboardingStep::Models;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");
        let model_card = vcx
            .debug_bounds(Box::leak(model_card_selector("a").into_boxed_str()))
            .expect("the model row card is drawn");
        let model_row = vcx
            .debug_bounds("onboarding-model-row:a")
            .expect("the model row content is drawn");
        assert_eq!(
            f32::from(model_card.size.width),
            f32::from(body.size.width),
            "the model row card fills the step body"
        );
        assert!(
            (f32::from(model_row.origin.x) - f32::from(model_card.origin.x) - model_inset)
                .abs()
                < 0.5,
            "the model row card keeps its 8px padding + 1px border"
        );
        assert!(
            (f32::from(model_row.origin.y) - f32::from(model_card.origin.y) - model_inset)
                .abs()
                < 0.5,
            "the model row card keeps its 8px padding + 1px border"
        );

        // Preferences: Appearance and Automation are 10px-padded cards.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Preferences;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let body = vcx.debug_bounds(STEP_BODY_SELECTOR).expect("step body");
        for (card_selector, content_selector) in [
            (APPEARANCE_CARD_SELECTOR, APPEARANCE_CONTENT_SELECTOR),
            (AUTOMATION_CARD_SELECTOR, AUTOMATION_CONTENT_SELECTOR),
        ] {
            let card = vcx
                .debug_bounds(card_selector)
                .expect("the preference card is drawn");
            let content = vcx
                .debug_bounds(content_selector)
                .expect("the preference card content is drawn");
            assert_eq!(
                f32::from(card.size.width),
                f32::from(body.size.width),
                "{card_selector} fills the step body"
            );
            assert!(
                (f32::from(content.origin.x) - f32::from(card.origin.x) - card_inset).abs()
                    < 0.5,
                "{card_selector} keeps its 10px padding + 1px border"
            );
            assert!(
                (f32::from(content.origin.y) - f32::from(card.origin.y) - card_inset).abs()
                    < 0.5,
                "{card_selector} keeps its 10px padding + 1px border"
            );
        }

        // Translation: section cards carry a 1px 8%-white heading
        // rule spanning the card inside its 10px padding.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Translation;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let body = vcx.debug_bounds(STEP_BODY_SELECTOR).expect("step body");
        for (card_selector, title) in [
            (CONNECTED_CARD_SELECTOR, "Connected"),
            (RECOMMENDED_CARD_SELECTOR, "Recommended"),
        ] {
            let card = vcx
                .debug_bounds(card_selector)
                .expect("the translation section card is drawn");
            assert_eq!(
                f32::from(card.size.width),
                f32::from(body.size.width),
                "{title} card fills the step body"
            );
            let rule = vcx
                .debug_bounds(Box::leak(section_rule_selector(title).into_boxed_str()))
                .expect("the section heading rule is drawn");
            assert_eq!(
                f32::from(rule.size.height),
                1.0,
                "{title} keeps its crisp 1px heading rule"
            );
            assert!(
                (f32::from(rule.size.width)
                    - (f32::from(card.size.width) - 2.0 * card_inset))
                    .abs()
                    < 0.5,
                "{title} heading rule spans the card inside its 10px padding"
            );
        }

        // The sections below the fold appear once the body scrolls.
        let body = vcx.debug_bounds(STEP_BODY_SELECTOR).expect("step body");
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let available = vcx
            .debug_bounds(AVAILABLE_CARD_SELECTOR)
            .expect("the Available card is drawn after scrolling");
        assert!(
            vcx.debug_bounds(TIP_CARD_SELECTOR).is_some(),
            "the Tip card is drawn after scrolling"
        );
        let rule = vcx
            .debug_bounds(Box::leak(
                section_rule_selector("Available").into_boxed_str(),
            ))
            .expect("the Available heading rule is drawn after scrolling");
        assert_eq!(f32::from(rule.size.height), 1.0);
        assert!(
            (f32::from(rule.size.width)
                - (f32::from(available.size.width) - 2.0 * card_inset))
                .abs()
                < 0.5,
            "the Available heading rule spans the card inside its 10px padding"
        );

        // Done: the Next steps list is a 10px-padded card.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Done;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let body = vcx.debug_bounds(STEP_BODY_SELECTOR).expect("step body");
        let next = vcx
            .debug_bounds(NEXT_STEPS_CARD_SELECTOR)
            .expect("the Next steps card is drawn");
        assert_eq!(
            f32::from(next.size.width),
            f32::from(body.size.width),
            "the Next steps card fills the step body"
        );
    }

    /// Acceptance (ON-05, #352): the wizard keeps the legacy icons
    /// instead of text bullets and plain headings - the 28px accent
    /// Sparkles on welcome/done, the 14px accent Download/Palette/
    /// Languages benefits, the Palette/Sparkles card titles, the
    /// PlugZap/Star/Globe section icons, the muted 12px Info status,
    /// and the Check/RefreshCw footer status icons
    /// (ui/src/onboarding.rs:474,549,557-565,706,720,734,784,830,
    /// 962,1010,1046,1101).
    #[gpui_kit::test]
    fn wizard_icons_match_legacy(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, ScrollEvent, point};

        use easyscanlate_translation_session::RECOMMENDED;

        use crate::shell::theme::DEFAULT_FONT_SIZE;

        use super::steps::{
            APPEARANCE_ICON_SELECTOR, AUTOMATION_ICON_SELECTOR, DONE_SPARKLES_SELECTOR,
            MODELS_DOWNLOADING_ICON_SELECTOR, MODELS_READY_ICON_SELECTOR,
            WELCOME_DOWNLOAD_ICON_SELECTOR, WELCOME_LANGUAGES_ICON_SELECTOR,
            WELCOME_PALETTE_ICON_SELECTOR, WELCOME_SPARKLES_SELECTOR, recommended_info_selector,
            section_icon_selector,
        };

        /// Assert the selector's drawn box is the legacy design size
        /// resolved through the window rem (Iced scale::s(x) = x/12
        /// of the UI font size).
        fn assert_icon_sized(vcx: &mut VisualTestContext, selector: &'static str, expected: f32) {
            let bounds = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                (f32::from(bounds.size.width) - expected).abs() < 0.5,
                "{selector} width is {expected}, got {:?}",
                bounds.size
            );
            assert!(
                (f32::from(bounds.size.height) - expected).abs() < 0.5,
                "{selector} height is {expected}, got {:?}",
                bounds.size
            );
        }

        let (view, _session, _settings, vcx) = mount_view(cx);
        vcx.simulate_resize(size(px(1024.), px(600.)));
        vcx.update(|window, cx| window.render_frame(cx));
        let rem = vcx.update(|window, _cx| f32::from(window.rem_size()));
        let icon_px = |design: f32| design / DEFAULT_FONT_SIZE as f32 * rem;

        // Welcome: the 28px Sparkles illustration heads the centered
        // column, and each benefit carries its own 14px accent icon.
        let sparkles = vcx
            .debug_bounds(WELCOME_SPARKLES_SELECTOR)
            .expect("the welcome illustration is drawn");
        assert_icon_sized(vcx, WELCOME_SPARKLES_SELECTOR, icon_px(28.0));
        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");
        let sparkles_center =
            f32::from(sparkles.origin.x) + f32::from(sparkles.size.width) / 2.0;
        let body_center = f32::from(body.origin.x) + f32::from(body.size.width) / 2.0;
        assert!(
            (sparkles_center - body_center).abs() < 0.5,
            "the legacy welcome illustration is centered"
        );
        let download = vcx
            .debug_bounds(WELCOME_DOWNLOAD_ICON_SELECTOR)
            .expect("the Download benefit icon is drawn");
        let palette = vcx
            .debug_bounds(WELCOME_PALETTE_ICON_SELECTOR)
            .expect("the Palette benefit icon is drawn");
        for selector in [
            WELCOME_DOWNLOAD_ICON_SELECTOR,
            WELCOME_PALETTE_ICON_SELECTOR,
            WELCOME_LANGUAGES_ICON_SELECTOR,
        ] {
            assert_icon_sized(vcx, selector, icon_px(14.0));
        }
        assert_eq!(
            f32::from(download.origin.x),
            f32::from(palette.origin.x),
            "the benefit icons share one leading spine"
        );
        assert_eq!(
            f32::from(
                vcx.debug_bounds(WELCOME_LANGUAGES_ICON_SELECTOR)
                    .expect("the Languages benefit icon is drawn")
                    .origin
                    .x,
            ),
            f32::from(download.origin.x),
            "the benefit icons share one leading spine"
        );

        // Models: the ready footer keeps the 14px accent Check, and
        // an in-flight row keeps the 14px accent RefreshCw.
        view.update(vcx, |view, cx| {
            view.downloads
                .replace_rows(vec![test_row("a", DownloadStatus::Done)]);
            view.step = OnboardingStep::Models;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(vcx, MODELS_READY_ICON_SELECTOR, icon_px(14.0));

        view.update(vcx, |view, cx| {
            view.downloads.replace_rows(vec![test_row(
                "a",
                DownloadStatus::Downloading {
                    percent: 25.0,
                    downloaded: 1,
                    total: 4,
                },
            )]);
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(vcx, MODELS_DOWNLOADING_ICON_SELECTOR, icon_px(14.0));

        // Preferences: the Appearance and Automation titles carry
        // their 14px accent icons.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Preferences;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(vcx, APPEARANCE_ICON_SELECTOR, icon_px(14.0));
        assert_icon_sized(vcx, AUTOMATION_ICON_SELECTOR, icon_px(14.0));

        // Translation: PlugZap/Star head the visible sections; the
        // first Recommended row carries the muted 12px Info status.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Translation;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        for title in ["Connected", "Recommended"] {
            assert_icon_sized(
                vcx,
                Box::leak(section_icon_selector(title).into_boxed_str()),
                icon_px(14.0),
            );
        }

        // The first Recommended row's status sits below its long
        // description, so bring it into view before measuring.
        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(
            vcx,
            Box::leak(recommended_info_selector(RECOMMENDED[0].id).into_boxed_str()),
            icon_px(12.0),
        );

        // Globe heads the Available section below the fold.
        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(
            vcx,
            Box::leak(section_icon_selector("Available").into_boxed_str()),
            icon_px(14.0),
        );

        // Done: the 28px Sparkles celebration icon.
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Done;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_icon_sized(vcx, DONE_SPARKLES_SELECTOR, icon_px(28.0));
    }

    /// Acceptance: the flow walks welcome -> models (gated) ->
    /// preferences -> translation (skippable) -> done, matching
    /// the Iced wizard, and Finish persists the completion
    /// flag/version the shell gate reads.
    #[gpui_kit::test]
    fn full_flow_gates_models_and_finish_persists_completion(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, _session, settings, vcx) = mount_view(cx);

        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(step, OnboardingStep::Welcome);

        click_selector(vcx, NEXT_SELECTOR);
        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(step, OnboardingStep::Models, "Get started lands on models first");

        // Seed a synthetic missing model (never the real disk).
        view.update(vcx, |view, cx| {
            view.downloads.replace_rows(vec![test_row("a", DownloadStatus::NotStarted)]);
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        // The disabled Next button does not fire; the gate logic
        // itself (go_next) blocks with the legacy error line.
        click_selector(vcx, NEXT_SELECTOR);
        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(step, OnboardingStep::Models, "models gate must block");
        vcx.update(|window, cx| view.update(cx, |view, cx| view.go_next(window, cx)));
        let (step, error) = view.read_with(vcx, |view, _cx| {
            (view.step(), view.error.clone())
        });
        assert_eq!(step, OnboardingStep::Models, "go_next must refuse to advance");
        assert_eq!(error.as_deref(), Some("Download all models to continue"));

        view.update(vcx, |view, cx| {
            view.downloads
                .replace_rows(vec![test_row("a", DownloadStatus::Done)]);
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        click_selector(vcx, NEXT_SELECTOR);
        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(
            step,
            OnboardingStep::Preferences,
            "preferences follows the model downloads"
        );

        click_selector(vcx, NEXT_SELECTOR);
        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(step, OnboardingStep::Translation);

        click_selector(vcx, SKIP_SELECTOR);
        let step = view.read_with(vcx, |view, _cx| view.step());
        assert_eq!(step, OnboardingStep::Done);
        let completed = settings.read_with(vcx, |s, _cx| s.settings().onboarding_completed);
        assert!(!completed, "skipping translation must not complete");

        click_selector(vcx, NEXT_SELECTOR);
        let (completed, version) = settings.read_with(vcx, |s, _cx| {
            (
                s.settings().onboarding_completed,
                s.settings().onboarding_version,
            )
        });
        assert!(completed, "Finish must persist the completion flag");
        assert_eq!(version, easyscanlate_settings::CURRENT_ONBOARDING_VERSION);
        // No global-store read-back assert here: the store is
        // process-global and sibling tests restore it in
        // parallel, so a read-back would race them. The entity
        // commit above writes through synchronously (the
        // SettingsState contract, covered in settings_state
        // tests), which is what the shell gate read consumes.

        restore_store(original);
    }

    /// Finish validation: with models missing it must not
    /// persist completion (legacy parity).
    #[gpui_kit::test]
    fn finish_without_models_does_not_complete(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, _session, settings, vcx) = mount_view(cx);
        view.update(vcx, |view, _cx| {
            view.downloads.replace_rows(vec![test_row("a", DownloadStatus::NotStarted)]);
            view.step = OnboardingStep::Done;
        });
        let finished = vcx.update(|window, cx| view.update(cx, |view, cx| view.finish(window, cx)));
        assert!(!finished);
        let completed = settings.read_with(vcx, |s, _cx| s.settings().onboarding_completed);
        assert!(!completed);
        restore_store(original);
    }

    /// Acceptance: preferences write through the settings
    /// entity (theme flip, clamped font steps, automation).
    #[gpui_kit::test]
    fn preferences_write_through_settings(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, _session, settings, vcx) = mount_view(cx);
        let before = settings.read_with(vcx, |s, _cx| {
            (
                s.settings().aurora_is_dark,
                s.settings().ui_font_size,
                s.settings().auto_sfx_filter,
            )
        });
        view.update(vcx, |view, cx| view.toggle_theme(cx));
        view.update(vcx, |view, cx| view.adjust_font_size(true, cx));
        view.update(vcx, |view, cx| {
            view.set_auto_preference(AutoPreference::SfxFilter, !before.2, cx)
        });
        let after = settings.read_with(vcx, |s, _cx| {
            (
                s.settings().aurora_is_dark,
                s.settings().ui_font_size,
                s.settings().auto_sfx_filter,
            )
        });
        assert_ne!(after.0, before.0);
        assert_eq!(after.1, before.1 + 1);
        assert_ne!(after.2, before.2);
        restore_store(original);
    }

    /// Acceptance: the translation step reuses the shared
    /// connect seam - a valid submit stores the connection in
    /// both the session and the settings mirror; an invalid
    /// one stays inline and writes nothing.
    #[gpui_kit::test]
    fn translation_step_connects_through_shared_seam(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, session, settings, vcx) = mount_view(cx);

        // Invalid first: cloud provider with an empty key.
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.step = OnboardingStep::Translation;
                view.select_provider("openai", window, cx);
            })
        });
        let submitted =
            vcx.update(|window, cx| view.update(cx, |view, cx| view.submit_connect(window, cx)));
        assert!(!submitted);
        assert!(!session.read_with(vcx, |s, _cx| s.has_connection("openai")));
        let error = view.read_with(vcx, |view, _cx| view.connect_error().cloned());
        assert!(error.is_some(), "validation error must show inline");

        // Valid: deepseek with a key.
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| view.select_provider("deepseek", window, cx))
        });
        let api_key = view.read_with(vcx, |view, _cx| view.api_key_input().clone());
        vcx.update(|window, cx| {
            api_key.update(cx, |state, cx| state.set_value("sk-wizard-1", window, cx))
        });
        let submitted =
            vcx.update(|window, cx| view.update(cx, |view, cx| view.submit_connect(window, cx)));
        assert!(submitted);
        assert!(session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        let (stored_key, last_provider) = settings.read_with(vcx, |s, _cx| {
            (
                s.settings()
                    .connections
                    .get("deepseek")
                    .map(|c| c.api_key.clone()),
                s.settings().last_provider.clone(),
            )
        });
        assert_eq!(stored_key.as_deref(), Some("sk-wizard-1"));
        assert_eq!(last_provider.as_deref(), Some("deepseek"));
        let (provider, key_value) = view.read_with(vcx, |view, cx| {
            (
                view.connect_provider().map(str::to_string),
                view.api_key_input().read(cx).value().to_string(),
            )
        });
        assert_eq!(provider, None, "form collapses after a successful connect");
        assert_eq!(key_value, "", "retained key field clears after submit");

        restore_store(original);
    }

    /// Download state transitions through the view surface:
    /// begin -> progress -> cancel -> retry (no producer
    /// thread in tests; rows are driven deterministically).
    #[gpui_kit::test]
    fn download_lifecycle_cancel_and_retry(cx: &mut TestAppContext) {
        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, _session, _settings, vcx) = mount_view(cx);
        view.update(vcx, |view, _cx| {
            view.downloads.replace_rows(vec![test_row("a", DownloadStatus::NotStarted)]);
        });
        view.update(vcx, |view, cx| view.start_download("a", cx));
        let status = view.read_with(vcx, |view, _cx| view.downloads().row("a").unwrap().status.clone());
        assert!(status.is_downloading());

        let generation = view.read_with(vcx, |view, _cx| view.downloads().generation("a"));
        let applied = view.update(vcx, |view, _cx| {
            view.downloads.apply_progress("a", generation, 50.0, 5, 10)
        });
        assert!(applied);

        view.update(vcx, |view, cx| view.cancel_download("a", cx));
        let status = view.read_with(vcx, |view, _cx| view.downloads().row("a").unwrap().status.clone());
        assert_eq!(status, DownloadStatus::Cancelled);

        view.update(vcx, |view, cx| view.start_download("a", cx));
        let status = view.read_with(vcx, |view, _cx| view.downloads().row("a").unwrap().status.clone());
        assert!(status.is_downloading(), "retry restarts the download");

        restore_store(original);
    }

    /// ST-13: replay restarts the wizard at Welcome and drops the
    /// previous run's errors, expanded connect form and download
    /// rows, re-snapshotting from disk like a fresh wizard.
    #[gpui_kit::test]
    fn restart_returns_the_wizard_to_a_fresh_welcome_run(cx: &mut TestAppContext) {
        let (view, _session, _settings, vcx) = mount_view(cx);
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Done;
            view.error = Some("stale error".into());
            view.connect_provider = Some("openai".to_string());
            view.connect_error = Some("stale connect error".into());
            view.downloads
                .replace_rows(vec![test_row("a", DownloadStatus::Done)]);
            view.restart(cx);
        });
        assert_eq!(
            view.read_with(vcx, |view, _cx| view.step()),
            OnboardingStep::Welcome,
            "a replay starts at the first step"
        );
        assert!(view.read_with(vcx, |view, _cx| view.error.is_none()));
        assert!(
            view.read_with(vcx, |view, _cx| view.connect_provider().is_none()),
            "the expanded connect form closes"
        );
        assert!(view.read_with(vcx, |view, _cx| view.connect_error().is_none()));
        assert!(
            view.read_with(vcx, |view, _cx| view.downloads().row("a").is_none()),
            "download rows are re-snapshotted from disk"
        );
        assert_eq!(
            view.read_with(vcx, |view, _cx| view.downloads().generation("a")),
            0,
            "stale download generations are dropped"
        );
    }

    /// Acceptance (ON-06, #353): the translation rows keep the
    /// legacy controls - a 6px status dot, Disconnect on a
    /// connected row, Close in place of the row action while the
    /// inline form is expanded, and the accent "Recommended"
    /// chip - and Close collapses instead of reseeding
    /// (ui/src/onboarding.rs:252-292,437-451).
    #[gpui_kit::test]
    fn translation_rows_keep_legacy_controls(cx: &mut TestAppContext) {
        use gpui_kit::{ScrollDelta, ScrollEvent, point};

        use easyscanlate_translation_session::RECOMMENDED;

        use crate::shell::theme::DEFAULT_FONT_SIZE;

        use super::steps::{
            provider_close_selector, provider_connect_selector, provider_disconnect_selector,
            provider_dot_selector, provider_reconnect_selector, recommended_badge_selector,
        };

        let original = easyscanlate_settings::get(|s| s.clone());
        let (view, session, settings, vcx) = mount_view(cx);
        vcx.simulate_resize(size(px(1024.), px(600.)));

        // Seed one connected provider directly (deterministic; the
        // connect seam itself is covered above).
        let connection = easyscanlate_settings::Connection {
            api_key: "sk-on-06".to_string(),
            base_url: None,
            model: None,
        };
        let seeded = connection.clone();
        session.update(vcx, |session, cx| {
            session
                .connect("deepseek".to_string(), seeded.clone(), cx)
                .expect("seed connection is valid");
        });
        let mirrored = connection;
        settings.update(vcx, |settings, cx| {
            settings
                .update(
                    |s| {
                        s.connections
                            .insert("deepseek".to_string(), mirrored.clone());
                    },
                    cx,
                )
                .expect("settings mirror writes");
        });
        view.update(vcx, |view, cx| {
            view.step = OnboardingStep::Translation;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));

        // The connected row leads with the legacy 6px status dot.
        let rem = vcx.update(|window, _cx| f32::from(window.rem_size()));
        let dot_px = 6.0 / DEFAULT_FONT_SIZE as f32 * rem;
        let dot = vcx
            .debug_bounds(Box::leak(
                provider_dot_selector("deepseek").into_boxed_str(),
            ))
            .expect("the connected row draws its status dot");
        assert!(
            (f32::from(dot.size.width) - dot_px).abs() < 0.5
                && (f32::from(dot.size.height) - dot_px).abs() < 0.5,
            "the status dot is the legacy 6px, got {:?}",
            dot.size
        );

        let disconnect = Box::leak(provider_disconnect_selector("deepseek").into_boxed_str());
        assert!(
            vcx.debug_bounds(disconnect).is_some(),
            "a connected row offers Disconnect"
        );
        assert!(
            vcx.debug_bounds(Box::leak(
                provider_reconnect_selector("deepseek").into_boxed_str()
            ))
            .is_none(),
            "the legacy connected row has no Reconnect"
        );

        // Disconnect clears both stores and swaps in Connect.
        click_selector(vcx, disconnect);
        assert!(!session.read_with(vcx, |s, _cx| s.has_connection("deepseek")));
        assert!(
            !settings.read_with(vcx, |s, _cx| s.settings().connections.contains_key("deepseek"))
        );
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(vcx.debug_bounds(disconnect).is_none());

        // The first Recommended row carries the legacy accent chip
        // and swaps Connect for Close while expanded. Scroll it just
        // below the fold into view (the legacy 200px step).
        let body = vcx
            .debug_bounds(STEP_BODY_SELECTOR)
            .expect("the step body is drawn");
        vcx.simulate_event(ScrollEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let badge = RECOMMENDED[0].id;
        assert!(
            vcx.debug_bounds(Box::leak(
                recommended_badge_selector(badge).into_boxed_str()
            ))
            .is_some(),
            "the Recommended row keeps its accent chip"
        );
        let connect = Box::leak(provider_connect_selector(badge).into_boxed_str());
        let close = Box::leak(provider_close_selector(badge).into_boxed_str());
        click_selector(vcx, connect);
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            view.read_with(vcx, |view, _cx| {
                view.connect_provider().map(str::to_string)
            }),
            Some(badge.to_string()),
            "Connect expands the row's inline form"
        );
        assert!(
            vcx.debug_bounds("onboarding-connect-form").is_some(),
            "the expanded row draws its inline form"
        );
        assert!(
            vcx.debug_bounds(close).is_some(),
            "the expanded row offers Close"
        );
        assert!(
            vcx.debug_bounds(connect).is_none(),
            "Connect is replaced while expanded"
        );

        // Close collapses the form instead of reseeding it.
        click_selector(vcx, close);
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(view.read_with(vcx, |view, _cx| view.connect_provider().is_none()));
        assert!(vcx.debug_bounds(connect).is_some());
        assert!(vcx.debug_bounds(close).is_none());

        restore_store(original);
    }

    /// Acceptance (ON-07, #354): a failed download row keeps the
    /// legacy danger tint on its progress bar, while every other
    /// state keeps the accent bar (ui/src/onboarding.rs:647-670).
    /// Failure resets the fraction to 0 in both toolkits, so the
    /// kit Progress paints the tone through the track it derives
    /// from the same bar color.
    #[gpui_kit::test]
    fn failed_download_row_tints_its_progress_bar(cx: &mut TestAppContext) {
        use gpui_kit::Background;
        use gpui_kit::component::ActiveTheme as _;

        use super::steps::download_progress_selector;

        /// The topmost non-transparent fill painted at a debug
        /// target's bounds (the Home and shell tests' read): proves
        /// the visible surface without rasterizing the frame.
        fn painted_fill(vcx: &mut VisualTestContext, selector: &'static str) -> Background {
            let bounds = vcx.debug_bounds(selector).expect("fill target is drawn");
            vcx.update(|window, _cx| {
                let scaled = bounds.scale(window.scale_factor());
                window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                    .max_by_key(|quad| quad.order)
                    .map(|quad| quad.background)
                    .unwrap_or_else(|| panic!("a fill is painted at {selector}"))
            })
        }

        let (view, _session, _settings, vcx) = mount_view(cx);
        vcx.simulate_resize(size(px(1024.), px(600.)));
        let danger = vcx.update(|_window, cx| cx.theme().danger);
        let accent = vcx.update(|_window, cx| cx.theme().tokens.progress_bar.color);

        view.update(vcx, |view, cx| {
            view.downloads.replace_rows(vec![test_row(
                "a",
                DownloadStatus::Failed("network down".to_string()),
            )]);
            view.step = OnboardingStep::Models;
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let bar = Box::leak(download_progress_selector("a").into_boxed_str());
        assert_eq!(
            painted_fill(vcx, bar),
            Background::from(danger.opacity(0.2)),
            "the failed row keeps the legacy danger bar tint"
        );

        view.update(vcx, |view, cx| {
            view.downloads
                .replace_rows(vec![test_row("a", DownloadStatus::NotStarted)]);
            cx.notify();
        });
        vcx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            painted_fill(vcx, bar),
            Background::from(accent.opacity(0.2)),
            "a non-failed row keeps the accent bar"
        );
    }
}
