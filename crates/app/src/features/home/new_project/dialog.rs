//! New Project dialog entity: retained inputs, validation, and
//! the Root-hosted modal lifecycle (issue #106, plan section 8.4).
//!
//! Ownership: this entity is constructed and retained by the shell
//! (the Home feature owns the "create a project" workflow; #251),
//! opened from Home's New Project event and subscribed by the shell
//! for CreateRequested/ProjectDropped/Cancelled. The reusable Dialog
//! primitive stays in GPUI Kit; the window's single Root hosts the
//! dialog layer. This module never creates a second Root and never
//! renders overlay layers itself -- open() delegates to
//! window.open_dialog, closed through the same window APIs.
//!
//! Focus contract (guide: focus.md, dialog.md):
//!
//! - open() is given the invoking control's FocusHandle (or the
//!   window's current focus is left as-is). It focuses that
//!   handle first so the Dialog layer remembers it as the
//!   pre-dialog focus target, then opens the dialog and moves
//!   focus to the first visible text field exactly once per
//!   opening: the path input while the empty drop zone shows
//!   (NP-03), otherwise the name input (a Cell guard in the
//!   builder, because open_dialog builders may run again on
//!   layer rebuilds).
//! - The Dialog layer traps focus while open.
//! - Cancel (button, Escape via on_cancel, or cancel()) closes
//!   the dialog; the Dialog layer's deferred close restores the
//!   remembered invoking focus, and cancel() additionally
//!   re-focuses the stored invoking handle when one was given.
//!
//! Submit contract: submit() validates every field, stores
//! per-field errors, and focuses the first invalid field. It
//! emits NewProjectDialogEvent::CreateRequested only when the
//! form is valid; it never creates a project, picks files, or
//! touches the series index. The shell's create flow
//! (super::create) owns those steps and subscribes to the event
//! (guide: entity/event docs: cx.emit for the semantic request,
//! cx.notify for observers).
//!
//! Intake landed in #107 (intake.rs/thumbnails.rs/drop_zone.rs):
//! pickers, pasted-path validation, background thumbnails, and
//! the Explorer drop-zone fill candidate images through
//! set_image_paths and set path errors through set_field_error.
//! Series assignment landed in #108 (series.rs): a picker
//! entity owned by this dialog replaces the plain series
//! input; its pending selection becomes the create request's
//! series, and its surfaced errors block submit. Later
//! modules extend this entity through the setters below
//! instead of duplicating state.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};

use super::intake::NewProjectIntake;

use super::inputs::{
    DEFAULT_LANGUAGE, NewProjectField, NewProjectFieldErrors, NewProjectInputs,
    SUPPORTED_LANGUAGES, validate_new_project,
};
use super::language;
use super::series::SeriesPicker;
use super::summary;

use crate::shell::theme::TEXT_LABEL;

/// Semantic events emitted by the dialog entity. Subscribers
/// retain their Subscription for their own lifetime (guide:
/// entity.md); payloads are snapshots taken at emit time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewProjectDialogEvent {
    /// The form validated and the user confirmed. Carries the
    /// normalized request; creating the project is the
    /// subscriber's job, not this dialog's.
    CreateRequested(NewProjectCreateRequest),
    /// The user cancelled (Cancel button, Escape, or cancel()).
    /// No request follows a cancellation.
    Cancelled,
    /// The user dropped an EasyScanlate project file (.mmtl)
    /// onto the dialog (#107 external drag-open). The
    /// subscriber owns opening it; this dialog never opens
    /// projects itself.
    ProjectDropped(PathBuf),
}

/// Debug selector of the "Save to" card (NP-01).
pub(crate) const NEW_PROJECT_DESTINATION_SELECTOR: &str = "new-project-destination";
/// Debug selector of the Change control that picks the save location.
pub(crate) const NEW_PROJECT_CHANGE_DESTINATION_SELECTOR: &str = "new-project-change-destination";
/// Debug selector of the pinned Cancel/Create row (NP-02).
pub(crate) const NEW_PROJECT_ACTIONS_SELECTOR: &str = "new-project-actions";
/// Debug selector of the empty-state dashed drop zone (NP-03).
pub(crate) const NEW_PROJECT_EMPTY_SELECTOR: &str = "new-project-empty-drop-zone";
/// Debug selector of the empty-state drop prompt (NP-03).
pub(crate) const NEW_PROJECT_EMPTY_PROMPT_SELECTOR: &str = "new-project-empty-prompt";
/// Debug selector of the empty-state folder/images button row (NP-03).
pub(crate) const NEW_PROJECT_EMPTY_ACTIONS_SELECTOR: &str = "new-project-empty-actions";
/// Debug selector of the empty-state path input row (NP-03).
pub(crate) const NEW_PROJECT_EMPTY_PATH_SELECTOR: &str = "new-project-empty-path";
/// Debug selector of the filled form body (NP-03).
pub(crate) const NEW_PROJECT_FORM_SELECTOR: &str = "new-project-form";
/// Debug selector of the filled form's source summary card (NP-04).
pub(crate) const NEW_PROJECT_SOURCE_SUMMARY_SELECTOR: &str = "new-project-source-summary";
/// Debug selector of the summary card's folder·count title (NP-04).
pub(crate) const NEW_PROJECT_SUMMARY_TITLE_SELECTOR: &str = "new-project-summary-title";
/// Debug selector of the summary card's pages·size·path line (NP-04).
pub(crate) const NEW_PROJECT_SUMMARY_SUBTITLE_SELECTOR: &str = "new-project-summary-subtitle";
/// Debug selector of the Change control that re-picks the source folder (NP-04).
pub(crate) const NEW_PROJECT_CHANGE_SOURCE_SELECTOR: &str = "new-project-change-source";

/// Requested card width (NP-02): Iced draws the modal at a fixed
/// 640x520 (ui/src/new_project.rs:19-20,624-626). The Dialog
/// layer caps the request at the viewport minus margins (dialog
/// guide), so a small window sees a narrower card rather than
/// one that runs off the window.
pub(crate) const NEW_PROJECT_DIALOG_WIDTH: Pixels = px(640.);

/// Requested card height (NP-02). The form keeps its own
/// scroll region and the action row stays pinned, as in the
/// legacy scrollable body plus footer.
pub(crate) const NEW_PROJECT_DIALOG_HEIGHT: Pixels = px(520.);

/// Normalized, validated create request emitted on submit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewProjectCreateRequest {
    /// Trimmed project name.
    pub(crate) name: String,
    /// Trimmed typed source path (image or folder). Empty when
    /// intake supplied candidate images instead (#107).
    pub(crate) path: String,
    /// Series resolved through the unified settings series
    /// service: None means standalone (blank always does).
    pub(crate) series: Option<String>,
    /// Chosen normalized .mmtl save path (NP-01 "Save to").
    pub(crate) destination: PathBuf,
    /// Canonical original language (Korean/Japanese/Chinese).
    pub(crate) language: SharedString,
    /// Candidate source images supplied by intake (#107);
    /// empty while only a typed path is present.
    pub(crate) images: Vec<PathBuf>,
}

/// Retained entity for the New Project dialog. Created once by
/// its owner (Home); inputs are created once in new() and never
/// recreated by render, so typed text survives re-renders.
pub(crate) struct NewProjectDialog {
    inputs: NewProjectInputs,
    series_picker: Entity<SeriesPicker>,
    errors: NewProjectFieldErrors,
    /// True after the first submit attempt: from then on, input
    /// changes re-validate live so messages clear as fields are
    /// fixed. Before the first attempt, edits only clear their
    /// own field's error (there is normally none yet).
    attempted: bool,
    existing_project_names: Vec<SharedString>,
    image_paths: Vec<PathBuf>,
    /// Source summary metadata (NP-04, legacy refresh_source_meta):
    /// summed page size and the folder shown in the summary card.
    /// Recomputed only when the candidate list changes.
    source_total_bytes: u64,
    source_dir: Option<PathBuf>,
    /// Chosen .mmtl save path (NP-01, legacy project_location).
    /// None leaves Create gated and fails submit validation.
    destination: Option<PathBuf>,
    /// Focus target of the Change control, used when a blocked
    /// submit points at the missing destination.
    destination_focus: FocusHandle,
    /// Selected original language (NP-05, legacy original_lang):
    /// always one of SUPPORTED_LANGUAGES, set from the pill row
    /// instead of the port's free-text input.
    original_language: &'static str,
    /// Intake state (#107): drop-zone hover, thumbnail strip,
    /// generation guard, and retained picker/scan/decode tasks.
    intake: NewProjectIntake,
    invoking_focus: Option<FocusHandle>,
    dialog_id: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NewProjectDialogEvent> for NewProjectDialog {}

impl NewProjectDialog {
    /// Create the dialog entity and its retained inputs
    /// exactly once. existing_project_names feeds the
    /// duplicate-name validation; the owner refreshes it with
    /// set_existing_project_names when the tracked projects
    /// change. available_series seeds the series picker's
    /// dropdown (owner-supplied from the settings series
    /// service); refresh it with set_available_series.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        existing_project_names: Vec<SharedString>,
        available_series: Vec<String>,
    ) -> Self {
        let inputs = NewProjectInputs::new(window, cx);
        let series_picker = cx.new(|cx| SeriesPicker::new(window, cx, available_series));
        let mut subscriptions = Vec::with_capacity(2);
        for (field, input) in [
            (NewProjectField::Name, inputs.name()),
            (NewProjectField::Path, inputs.path()),
        ] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, _state, event, _window, cx| {
                    match event {
                        InputEvent::Change => this.on_input_changed(field, cx),
                        // Enter in the path field validates the
                        // typed/pasted path (#107 intake).
                        InputEvent::PressEnter { .. }
                            if field == NewProjectField::Path =>
                        {
                            super::intake::load_typed_path(this, cx);
                        }
                        _ => {}
                    }
                },
            ));
        }
        Self {
            inputs,
            series_picker,
            errors: NewProjectFieldErrors::default(),
            attempted: false,
            existing_project_names,
            image_paths: Vec::new(),
            source_total_bytes: 0,
            source_dir: None,
            destination: None,
            destination_focus: cx.focus_handle(),
            original_language: DEFAULT_LANGUAGE,
            intake: NewProjectIntake::default(),
            invoking_focus: None,
            dialog_id: None,
            _subscriptions: subscriptions,
        }
    }

    /// The retained text inputs (intake #107 renders and reads
    /// these handles; series state lives on the picker below).
    pub(crate) fn inputs(&self) -> &NewProjectInputs {
        &self.inputs
    }

    /// The retained series picker entity (combobox selection
    /// plus inline create flow, #108).
    #[cfg(test)]
    pub(crate) fn series_picker(&self) -> &Entity<SeriesPicker> {
        &self.series_picker
    }

    /// Current field-specific validation errors (empty until the
    /// first submit attempt).
    #[cfg(test)]
    pub(crate) fn errors(&self) -> &NewProjectFieldErrors {
        &self.errors
    }

    /// Candidate source images currently held for validation.
    /// Intake (#107) owns filling this list.
    pub(crate) fn image_paths(&self) -> &[PathBuf] {
        &self.image_paths
    }

    /// The chosen .mmtl save path (NP-01), if any.
    pub(crate) fn destination(&self) -> Option<&Path> {
        self.destination.as_deref()
    }

    /// The selected original language (NP-05). Always one of the
    /// legacy pill values; the create request carries it as-is.
    #[cfg(test)]
    pub(crate) fn original_language(&self) -> &'static str {
        self.original_language
    }

    /// Select one Original language pill (NP-05, legacy
    /// NewProjectOriginalLang). The selection is retained state:
    /// the next render draws the active treatment on this pill, and
    /// the next submit carries the value. The selected pill can
    /// never be invalid, so any stored language error clears.
    fn select_language(&mut self, language: &'static str, cx: &mut Context<Self>) {
        if self.original_language == language {
            return;
        }
        self.original_language = language;
        self.errors.clear(NewProjectField::Language);
        cx.notify();
    }

    /// Set the save location picked by the native dialog (NP-01,
    /// legacy handle_location_picked): the path is normalized to a
    /// .mmtl, the destination error clears, and an untouched
    /// project name is filled from the picked file stem. Notifies
    /// only when the destination actually changes.
    pub(crate) fn set_destination(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination = super::intake::normalize_destination(destination);
        if self.destination.as_deref() == Some(destination.as_path()) {
            return;
        }
        self.destination = Some(destination.clone());
        self.errors.clear(NewProjectField::Destination);
        if self.inputs.name_value(cx).trim().is_empty() {
            let stem = destination
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::trim)
                .filter(|stem| !stem.is_empty() && *stem != "project");
            if let Some(stem) = stem {
                let name_input = self.inputs.name().clone();
                name_input.update(cx, |state, cx| {
                    state.set_value(stem.to_string(), window, cx);
                });
            }
        }
        cx.notify();
    }

    /// Retained intake state (#107 pickers, paste, drop-zone,
    /// thumbnails). Intake modules read/write it through these
    /// accessors so the dialog stays the single owner.
    pub(crate) fn intake(&self) -> &NewProjectIntake {
        &self.intake
    }

    pub(crate) fn intake_mut(&mut self) -> &mut NewProjectIntake {
        &mut self.intake
    }

    /// Replace the existing project names used by the
    /// duplicate-name check. Notifies once when the list changes
    /// after a submit attempt (errors may change); owners call
    /// this when tracked projects change.
    pub(crate) fn set_existing_project_names(
        &mut self,
        names: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if names != self.existing_project_names {
            self.existing_project_names = names;
            if self.attempted {
                self.errors = self.compute_errors(cx);
            }
            cx.notify();
        }
    }

    /// Replace the series picker's known-series list (owner
    /// refresh from the settings series service when the index
    /// changes). The picker preserves its current selection
    /// and notifies once when the list actually changes.
    pub(crate) fn set_available_series(
        &mut self,
        available: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.series_picker.update(cx, |picker, cx| {
            picker.set_available_series(available, window, cx);
        });
    }

    /// Supply the candidate source images collected by intake
    /// (#107 pickers/paste/drop). Clears the images and path
    /// field errors, starts a fresh dialog-local thumbnail
    /// decode generation (thumbnails.rs, on the background
    /// executor), and notifies once when the list changes.
    pub(crate) fn set_image_paths(&mut self, images: Vec<PathBuf>, cx: &mut Context<Self>) {
        if images != self.image_paths {
            self.image_paths = images;
            // NP-04: the summary card's folder and size follow the
            // candidate list exactly like legacy refresh_source_meta.
            self.source_total_bytes = summary::total_bytes(&self.image_paths);
            self.source_dir = summary::source_dir(&self.image_paths);
            self.errors.clear(NewProjectField::Images);
            self.errors.clear(NewProjectField::Path);
            super::thumbnails::spawn_decode(self, cx);
            cx.notify();
        }
    }

    /// Set (or clear) one field's error. Seam for #107 (invalid
    /// pasted path) and #108 (series conflicts): those flows own
    /// the message wording for their dynamic states. Notifies
    /// only when the stored error actually changes.
    pub(crate) fn set_field_error(
        &mut self,
        field: NewProjectField,
        error: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.errors.set(field, error) {
            cx.notify();
        }
    }

    /// Open the dialog on the window's Root layer.
    ///
    /// invoking_focus is the control that invoked the dialog;
    /// when given, it is focused before opening so the Dialog
    /// layer remembers it for focus restoration, and it is also
    /// stored for cancel(). The builder captures the entity
    /// handle (created before opening, per the open_dialog
    /// contract) and renders this entity as the dialog content;
    /// its first invocation moves focus to the first visible text
    /// field (the path input while the empty drop zone shows,
    /// otherwise the name input) and later rebuilds leave focus
    /// alone.
    pub(crate) fn open(
        dialog: &Entity<Self>,
        invoking_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        dialog.update(cx, |this, cx| {
            this.invoking_focus = invoking_focus.clone();
            this.errors = NewProjectFieldErrors::default();
            this.attempted = false;
            // NP-06: Iced builds a fresh dialog state per opening, so
            // the series section starts collapsed again.
            this.series_picker.update(cx, |picker, cx| {
                picker.reset_section(window, cx);
            });
            cx.notify();
        });
        if let Some(handle) = &invoking_focus {
            handle.focus(window, cx);
        }
        // NP-03: the empty state draws only the drop zone, so its
        // path input is the first visible text field; the name
        // input enters the tree once intake has candidate pages.
        let initial_focus_input = {
            let dialog = dialog.read(cx);
            if dialog.image_paths().is_empty() {
                dialog.inputs().path().clone()
            } else {
                dialog.inputs().name().clone()
            }
        };
        let dialog_for_builder = dialog.clone();
        let dialog_for_ok = dialog.clone();
        let dialog_for_cancel = dialog.clone();
        let initial_focus = Cell::new(true);
        let id = window.open_dialog(cx, move |dlg, window, cx| {
            if initial_focus.replace(false) {
                initial_focus_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }
            let for_ok = dialog_for_ok.clone();
            let for_cancel = dialog_for_cancel.clone();
            let content_dialog = dialog_for_builder.clone();
            // NP-02 parity: Iced centers a fixed 640x520 card
            // (new_project.rs:19-20,624-626). Size and placement
            // are dialog props, so they apply on every rebuild;
            // the surface radius/border stay on the kit tokens.
            dlg.title("New project")
                .w(NEW_PROJECT_DIALOG_WIDTH)
                .h(NEW_PROJECT_DIALOG_HEIGHT)
                .centered()
                // NP-04: the kit body is a scroll container whose
                // content height is indefinite, so the taller form
                // stretched the card and pushed the pinned action row
                // out. The content slot is flex-constrained, giving
                // the dialog's h_full root a definite height to scroll
                // inside (ui/src/new_project.rs:302-388).
                .content(move |content, _window, _cx| {
                    content.min_h_0().child(content_dialog.clone())
                })
                .on_ok(move |_event, window, cx| {
                    for_ok.update(cx, |this, cx| this.submit(window, cx))
                })
                .on_cancel(move |_event, _window, cx| {
                    for_cancel.update(cx, |this, cx| this.request_cancel(cx));
                    true
                })
        });
        dialog.update(cx, |this, _cx| {
            this.dialog_id = Some(id);
        });
        id
    }

    /// Cancel programmatically (#108 tests, owners): emits
    /// Cancelled, closes this dialog when it is open, and
    /// restores focus to the stored invoking control when one
    /// was given. Safe to call when no dialog layer is open
    /// (event + focus restore still happen).
    pub(crate) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_cancel(cx);
        self.close_dialog(window, cx);
        if let Some(handle) = self.invoking_focus.clone() {
            handle.focus(window, cx);
        }
    }

    /// Emit Cancelled without closing. The on_cancel dialog
    /// callback uses this and returns true so the Dialog layer
    /// performs the close (and its deferred focus restore).
    fn request_cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(NewProjectDialogEvent::Cancelled);
    }

    /// Validate and, when valid, emit CreateRequested. Returns
    /// whether the dialog may close: true only on a valid form.
    /// On failure the per-field errors are stored, observers are
    /// notified once, and focus moves to the first invalid
    /// field. Nothing is created here.
    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.attempted = true;
        let mut errors = self.compute_errors(cx);
        // The picker owns series conflicts/invalid names (#108);
        // mirror its current error so it blocks submit here and
        // focus targeting below finds the series field. The
        // picker renders the message itself, so this mirror is
        // state-only and is refreshed on every submit attempt.
        errors.series = self.series_picker.read(cx).error().cloned();
        let valid = errors.is_valid();
        self.errors = errors;
        if !valid {
            cx.notify();
            self.focus_first_error(window, cx);
            return false;
        }
        let request = self.create_request(cx);
        cx.emit(NewProjectDialogEvent::CreateRequested(request));
        true
    }

    /// Close this dialog from the owner side (#251: a created
    /// project or a dropped .mmtl consumes the dialog). Same
    /// close path as the Cancel/Create buttons; safe when the
    /// dialog already closed itself or was never opened.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
    }

    /// Whether this entity currently has a Root-hosted dialog
    /// layer open. The shell reads this for the update popup's
    /// precedence (DL-06) and the dialog's tests assert it.
    pub(crate) fn is_open(&self) -> bool {
        self.dialog_id.is_some()
    }

    /// Close this dialog through the window by the id open()
    /// stored, even below a nested dialog. Closing an
    /// already-closed id is a no-op in the Dialog layer. When
    /// no id is stored this dialog is not open through open()
    /// (mounted standalone in tests, or already closed), so
    /// there is nothing to close here -- and window.close_dialog
    /// would panic on a window without the Root layer, so it
    /// must not be called speculatively.
    fn close_dialog(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(id) = self.dialog_id.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    fn compute_errors(&self, cx: &App) -> NewProjectFieldErrors {
        let name = self.inputs.name_value(cx);
        let path = self.inputs.path_value(cx);
        validate_new_project(
            &name,
            &path,
            self.destination.as_deref(),
            self.original_language,
            &self.image_paths,
            &self.existing_project_names,
        )
    }

    /// Build the normalized request from current input values.
    /// Only called after validation passed (submit path); the
    /// language is the retained pill selection, already canonical.
    fn create_request(&self, cx: &App) -> NewProjectCreateRequest {
        NewProjectCreateRequest {
            name: self.inputs.name_value(cx).trim().to_string(),
            path: self.inputs.path_value(cx).trim().to_string(),
            // The picker resolves its pending selection through
            // the unified settings series service (issue #100):
            // blank means standalone, case preserved. Never
            // trim/validate series locally.
            series: self.series_picker.read(cx).selected_series(cx),
            // Validation guarantees a destination on the submit
            // path; the empty fallback keeps the builder total.
            destination: self
                .destination()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
            language: SharedString::from(self.original_language),
            images: self.image_paths.clone(),
        }
    }

    fn focus_first_error(&self, window: &mut Window, cx: &mut App) {
        match self.errors.first_error_field() {
            Some(NewProjectField::Name) => {
                self.inputs.name().read(cx).focus_handle(cx).focus(window, cx);
            }
            Some(NewProjectField::Path) | Some(NewProjectField::Images) => {
                self.inputs.path().read(cx).focus_handle(cx).focus(window, cx);
            }
            Some(NewProjectField::Destination) => {
                self.destination_focus.focus(window, cx);
            }
            Some(NewProjectField::Series) => {
                self.series_picker
                    .update(cx, |picker, cx| picker.focus(window, cx));
            }
            // NP-05: the pill row always holds a valid language,
            // so the field can never carry an error to focus.
            Some(NewProjectField::Language) => {}
            None => {}
        }
    }

    fn on_input_changed(&mut self, field: NewProjectField, cx: &mut Context<Self>) {
        if self.attempted {
            let errors = self.compute_errors(cx);
            if errors != self.errors {
                self.errors = errors;
                cx.notify();
            }
        } else if self.errors.clear(field) {
            cx.notify();
        }
    }

    fn render_text_field(
        label: &str,
        input: &Entity<InputState>,
        error: Option<&SharedString>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut field = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_size(TEXT_LABEL).child(SharedString::from(label)))
            .child(Input::new(input));
        if let Some(error) = error {
            field = field.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        field
    }

    /// Original-language pill field (NP-05): Iced draws a 12px
    /// "Original language" label 6px above a row of three pills
    /// (ui/src/new_project.rs:390-395,547-556). The port rendered a
    /// plain text input instead, so any value outside the three
    /// legacy languages failed validation. The selected pill is
    /// dialog state; clicking another one re-renders the row.
    fn render_language_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = cx.theme().primary;
        let mut pills = div()
            .id(language::LANGUAGE_ROW_SELECTOR)
            .debug_selector(|| language::LANGUAGE_ROW_SELECTOR.to_string())
            .flex()
            .items_center()
            .gap(crate::shell::theme::design_rems(8.));
        for language in SUPPORTED_LANGUAGES {
            let on_click = cx.listener(move |this, _event, _window, cx| {
                this.select_language(language, cx);
            });
            pills = pills.child(language::language_pill(
                language,
                self.original_language == language,
                accent,
                on_click,
            ));
        }
        let mut field = div()
            .flex()
            .flex_col()
            .gap(crate::shell::theme::design_rems(6.))
            .child(
                div()
                    .id(language::LANGUAGE_LABEL_SELECTOR)
                    .debug_selector(|| language::LANGUAGE_LABEL_SELECTOR.to_string())
                    .text_size(crate::shell::theme::design_rems(12.))
                    .text_color(crate::shell::theme::panel_text())
                    .child("Original language"),
            )
            .child(pills);
        if let Some(error) = self.errors.language.as_ref() {
            field = field.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        field
    }

    /// "Save to" card (NP-01): the chosen .mmtl path (muted when
    /// still unchosen), a Change control that opens the native save
    /// dialog, and the destination validation message under it.
    fn render_destination_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let destination = self
            .destination
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let (label, color) = match destination {
            Some(path) => (path, cx.theme().foreground),
            None => (
                "No location chosen.".to_string(),
                cx.theme().muted_foreground,
            ),
        };
        let focus = self.destination_focus.clone();
        let mut field = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_size(TEXT_LABEL).child("Save to"))
            .child(
                div()
                    .id("new-project-destination")
                    .debug_selector(|| NEW_PROJECT_DESTINATION_SELECTOR.to_string())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(TEXT_LABEL)
                            .text_color(color)
                            .child(label),
                    )
                    .child(
                        Button::new("new-project-change-destination")
                            .debug_selector(|| {
                                NEW_PROJECT_CHANGE_DESTINATION_SELECTOR.to_string()
                            })
                            .ghost()
                            .label("Change")
                            .track_focus(&focus)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                super::intake::pick_destination(this, window, cx);
                            })),
                    ),
            );
        if let Some(error) = self.errors.destination.as_ref() {
            field = field.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        field
    }

    /// Filled-state source summary card (NP-04): Iced wraps the
    /// candidate strip in a card with the first folder's name and
    /// page count, the `N pages · size · full path` line, and a
    /// Change control that picks a new folder
    /// (ui/src/new_project.rs:302-388). The port had only the bare
    /// strip. Legacy card: 12px padding, 8px gap, radius 8, 1px
    /// border, and the 55% slate fill.
    fn render_source_summary(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.image_paths.len();
        let folder = summary::folder_name(self.source_dir.as_deref());
        let title = summary::summary_title(folder, count);
        let subtitle =
            summary::summary_subtitle(count, self.source_total_bytes, self.source_dir.as_deref());
        div()
            .id("new-project-source-summary")
            .debug_selector(|| NEW_PROJECT_SOURCE_SUMMARY_SELECTOR.to_string())
            .flex()
            .flex_col()
            .gap(crate::shell::theme::design_rems(8.))
            .w_full()
            .p(crate::shell::theme::design_rems(12.))
            .bg(crate::shell::theme::summary_bg())
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(crate::shell::theme::design_rems(8.))
                    .child(
                        div()
                            .id("new-project-summary-title")
                            .debug_selector(|| NEW_PROJECT_SUMMARY_TITLE_SELECTOR.to_string())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::shell::theme::design_rems(14.))
                            .text_color(cx.theme().foreground)
                            .child(title),
                    )
                    .child(
                        Button::new("new-project-change-source")
                            .debug_selector(|| NEW_PROJECT_CHANGE_SOURCE_SELECTOR.to_string())
                            .ghost()
                            .small()
                            .label("Change")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::pick_folder(this, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("new-project-summary-subtitle")
                    .debug_selector(|| NEW_PROJECT_SUMMARY_SUBTITLE_SELECTOR.to_string())
                    .text_size(crate::shell::theme::design_rems(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
            .child(self.intake.thumbnails.render(cx))
    }

    /// Empty-state drop zone (NP-03): until intake produced candidate
    /// pages, Iced shows the drop prompt instead of the form -- a
    /// dashed 1.5px rounded outline (muted, accent while an Explorer
    /// drag hovers), 36px/16px padding, the 15px prompt, the 12px
    /// format hint, centered folder/images buttons, and the 11px
    /// "…or input image / folder path below" row leading the path
    /// input (ui/src/new_project.rs:96-157,231-301). The card footer
    /// and its Cancel/Create row stay outside the dashed outline.
    fn render_empty_drop_zone(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let dash = if self.intake.drop_zone.hovered {
            cx.theme().primary
        } else {
            muted
        };
        let mut zone = div()
            .id("new-project-empty-drop-zone")
            .debug_selector(|| NEW_PROJECT_EMPTY_SELECTOR.to_string())
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .w_full()
            .px(px(16.))
            .py(px(36.))
            .border(px(1.5))
            .border_dashed()
            .border_color(dash)
            .rounded(px(10.))
            .child(
                div()
                    .id("new-project-empty-prompt")
                    .debug_selector(|| NEW_PROJECT_EMPTY_PROMPT_SELECTOR.to_string())
                    .w_full()
                    .text_center()
                    .text_size(px(15.))
                    .child("Drop a folder or images here"),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("JPG, PNG, WebP. Pages are sorted by file name."),
            )
            .child(
                div()
                    .id("new-project-empty-actions")
                    .debug_selector(|| NEW_PROJECT_EMPTY_ACTIONS_SELECTOR.to_string())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("new-project-choose-folder")
                            .small()
                            .label("Choose folder")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::pick_folder(this, cx);
                            })),
                    )
                    .child(
                        Button::new("new-project-choose-images")
                            .small()
                            .label("Choose images")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::pick_images(this, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("…or input image / folder path below"),
            )
            .child(
                div()
                    .id("new-project-empty-path")
                    .debug_selector(|| NEW_PROJECT_EMPTY_PATH_SELECTOR.to_string())
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(self.inputs.path()).small()),
                    )
                    .child(
                        Button::new("new-project-load-path")
                            .small()
                            .label("Load")
                            .w(px(90.))
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::load_typed_path(this, cx);
                            })),
                    ),
            );
        if let Some(error) = self.errors.path.as_ref() {
            zone = zone.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(danger)
                    .child(error.clone()),
            );
        }
        zone
    }

    /// Filled-state form (NP-03): once intake has candidate pages,
    /// Iced swaps the drop prompt for the summary, name, language,
    /// save, and series fields (ui/src/new_project.rs:302-388).
    /// NP-02 keeps this body in its own scroll region so the
    /// Cancel/Create row stays pinned below it.
    fn render_filled_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut fields = div()
            .id("new-project-fields")
            .debug_selector(|| NEW_PROJECT_FORM_SELECTOR.to_string())
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(self.render_source_summary(cx))
            .child(Self::render_text_field(
                "Project name",
                self.inputs.name(),
                self.errors.name.as_ref(),
                cx,
            ))
            .child(Self::render_text_field(
                "Image or folder path",
                self.inputs.path(),
                self.errors.path.as_ref(),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("new-project-choose-folder")
                            .label("Choose folder")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::pick_folder(this, cx);
                            })),
                    )
                    .child(
                        Button::new("new-project-choose-images")
                            .label("Choose images")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::pick_images(this, cx);
                            })),
                    )
                    .child(
                        Button::new("new-project-load-path")
                            .label("Load path")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                super::intake::load_typed_path(this, cx);
                            })),
                    )
                    .child(
                        Button::new("new-project-paste-path")
                            .label("Paste path")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                super::intake::load_clipboard_path(this, window, cx);
                            })),
                    ),
            )
            .child(self.render_language_field(cx))
            .child(self.render_destination_field(cx))
            .child(self.series_picker.clone());
        if let Some(images_error) = self.errors.images.clone() {
            fields = fields.child(
                div()
                    .text_size(TEXT_LABEL)
                    .text_color(cx.theme().danger)
                    .child(images_error),
            );
        }
        fields
    }
}

impl Render for NewProjectDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The whole card is the drop zone (#107, ADR-0001 D3):
        // Explorer drags highlight its border while hovering and a
        // drop anywhere on it routes into the dialog. Handlers live
        // in drop_zone.rs; state lives in intake.
        let empty = self.image_paths.is_empty();
        let drop_border = if self.intake.drop_zone.hovered {
            cx.theme().primary
        } else {
            cx.theme().border
        };
        // NP-03 parity: Iced shows the dashed empty drop zone until
        // pages exist and only then the full form
        // (ui/src/new_project.rs:96-157,302-388). The port drew the
        // form immediately, so the drop target carried no prompt,
        // dashed outline, or hover emphasis.
        let body: AnyElement = if empty {
            div()
                .id("new-project-empty-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(self.render_empty_drop_zone(cx))
                .into_any_element()
        } else {
            self.render_filled_form(cx).into_any_element()
        };
        let mut zone = div()
            .flex()
            .flex_col()
            .gap_3()
            .h_full()
            .id("new-project-drop-zone")
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    super::drop_zone::on_drag_move(this, event, cx);
                },
            ))
            .on_drop(cx.listener(
                |this, paths: &ExternalPaths, _window, cx| {
                    super::drop_zone::on_drop(this, paths, cx);
                },
            ))
            .on_file_drop_exit(cx.listener(|this, _event, _window, cx| {
                super::drop_zone::on_file_drop_exit(this, cx);
            }));
        zone = if empty {
            // The empty body draws its own dashed outline; Iced keeps
            // the footer outside it (new_project.rs:96-157,610-630).
            zone.child(body)
        } else {
            // The bordered drop zone spans the scrolling fields and
            // the pinned action row, so a drop anywhere on the card
            // still routes into the dialog (#107, ADR-0001 D3).
            zone.border_1()
                .border_color(drop_border)
                .rounded(cx.theme().radius)
                .p_3()
                .child(body)
        };
        zone.child(
            div()
                .id("new-project-actions")
                .debug_selector(|| NEW_PROJECT_ACTIONS_SELECTOR.to_string())
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("new-project-cancel")
                        .label("Cancel")
                        .on_click(cx.listener(|this, _event, window, cx| {
                            this.cancel(window, cx);
                        })),
                )
                .child(
                    Button::new("new-project-create")
                        .primary()
                        .label("Create project")
                        // NP-01 / Iced parity: Create stays gated
                        // until "Save to" has a location.
                        .disabled(self.destination.is_none())
                        .on_click(cx.listener(|this, _event, window, cx| {
                            if this.submit(window, cx) {
                                this.close_dialog(window, cx);
                            }
                        })),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::component::button::Button;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, Entity, FocusHandle, Focusable as _, Modifiers, MouseButton,
        ParentElement as _, Render, SharedString, Styled as _, Subscription, TestAppContext,
        VisualTestContext, WindowOptions, div, px, size,
    };

    use super::super::inputs::NewProjectField;
    use super::super::language::{
        LANGUAGE_LABEL_SELECTOR, LANGUAGE_ROW_SELECTOR, language_pill_selector,
    };
    use super::*;

    /// Test subscriber standing in for the future Home owner: it
    /// retains its subscription and records every dialog event.
    struct Recorder {
        events: Vec<NewProjectDialogEvent>,
        _subscription: Subscription,
    }

    impl Recorder {
        fn new(dialog: &Entity<NewProjectDialog>, cx: &mut Context<Self>) -> Self {
            let subscribed =
                cx.subscribe(dialog, |this, _dialog, event, _cx| {
                    this.events.push(event.clone());
                });
            Self {
                events: Vec::new(),
                _subscription: subscribed,
            }
        }
    }

    fn setup<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<NewProjectDialog>, Entity<Recorder>, &'a mut VisualTestContext) {
        // Production init sequence first (kit init + settings +
        // theme sync), as in bootstrap's own test, so render can
        // read theme tokens.
        cx.update(crate::bootstrap::init_app);
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            NewProjectDialog::new(
                window,
                cx,
                vec![SharedString::from("Existing")],
                vec!["Solo".to_string(), "Other".to_string()],
            )
        });
        let recorder = {
            let dialog = dialog.clone();
            cx.new(move |cx| Recorder::new(&dialog, cx))
        };
        (dialog, recorder, cx)
    }

    fn set_input(
        cx: &mut VisualTestContext,
        dialog: &Entity<NewProjectDialog>,
        field: NewProjectField,
        value: &str,
    ) {
        let input = dialog.read_with(cx, |dialog, cx| {
            let inputs = dialog.inputs();
            match field {
                NewProjectField::Name => inputs.name().clone(),
                // The Save to card is a picker, not a text input;
                // tests drive it through set_destination below.
                NewProjectField::Destination => inputs.name().clone(),
                NewProjectField::Path => inputs.path().clone(),
                // Series text now lives on the picker's inline
                // create input (#108).
                NewProjectField::Series => {
                    dialog.series_picker().read(cx).create_input().clone()
                }
                // NP-05: the language is picked from the pill row;
                // tests click a pill with click_language.
                NewProjectField::Language => {
                    panic!("select the original language by clicking a pill")
                }
                NewProjectField::Images => inputs.path().clone(),
            }
        });
        let value = value.to_string();
        cx.update(|window, cx| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        });
    }

    /// Click one Original language pill (NP-05) through the painted
    /// row and assert it became the dialog's selection.
    fn click_language(
        cx: &mut VisualTestContext,
        dialog: &Entity<NewProjectDialog>,
        language: &'static str,
    ) {
        cx.update(|window, cx| window.render_frame(cx));
        let bounds = cx
            .debug_bounds(language_pill_selector(language))
            .unwrap_or_else(|| panic!("{language} pill is drawn"));
        let target = bounds.center();
        cx.simulate_mouse_down(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            dialog.read_with(cx, |dialog, _cx| dialog.original_language()),
            language,
            "the clicked pill becomes the selection"
        );
    }

    fn set_destination(
        cx: &mut VisualTestContext,
        dialog: &Entity<NewProjectDialog>,
        path: &str,
    ) {
        let path = PathBuf::from(path);
        cx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| {
                dialog.set_destination(path, window, cx)
            });
        });
    }

    fn select_series(
        cx: &mut VisualTestContext,
        dialog: &Entity<NewProjectDialog>,
        series: Option<String>,
    ) {
        let picker = dialog.read_with(cx, |dialog, _cx| dialog.series_picker().clone());
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.select_series(series, window, cx))
        });
    }

    fn submit(cx: &mut VisualTestContext, dialog: &Entity<NewProjectDialog>) -> bool {
        cx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.submit(window, cx)))
    }

    fn events(
        cx: &mut VisualTestContext,
        recorder: &Entity<Recorder>,
    ) -> Vec<NewProjectDialogEvent> {
        recorder.update(cx, |recorder, _cx| recorder.events.clone())
    }

    fn errors(
        cx: &mut VisualTestContext,
        dialog: &Entity<NewProjectDialog>,
    ) -> NewProjectFieldErrors {
        dialog.read_with(cx, |dialog, _cx| dialog.errors().clone())
    }

    #[gpui_kit::test]
    fn inputs_survive_rerenders_without_resetting(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        let ids_before = dialog.read_with(cx, |dialog, _cx| {
            let inputs = dialog.inputs();
            (inputs.name().entity_id(), inputs.path().entity_id())
        });

        set_input(cx, &dialog, NewProjectField::Name, "Chapter 1");
        set_input(cx, &dialog, NewProjectField::Path, "pages/vol1");
        // The language pill keeps its Korean default; typed values
        // above must survive repeated renders untouched.
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| window.render_frame(cx));

        let ids_after = dialog.read_with(cx, |dialog, _cx| {
            let inputs = dialog.inputs();
            (inputs.name().entity_id(), inputs.path().entity_id())
        });
        assert_eq!(ids_before, ids_after, "input entities must not be recreated");
        let values = dialog.read_with(cx, |dialog, cx| {
            let inputs = dialog.inputs();
            (
                inputs.name_value(cx).to_string(),
                inputs.path_value(cx).to_string(),
            )
        });
        assert_eq!(
            values,
            ("Chapter 1".to_string(), "pages/vol1".to_string())
        );
        assert_eq!(
            dialog.read_with(cx, |dialog, _cx| dialog.original_language()),
            "Korean",
            "re-renders must not change the selected language"
        );
        assert!(events(cx, &recorder).is_empty());
    }

    #[gpui_kit::test]
    fn submit_blocks_on_empty_name_and_missing_path(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        assert!(!submit(cx, &dialog), "empty form must not submit");
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty(), "no create request may fire");
        let errors = errors(cx, &dialog);
        assert_eq!(errors.name.as_deref(), Some("Enter a project name."));
        assert_eq!(
            errors.path.as_deref(),
            Some("Enter an image or folder path, or add images.")
        );
        assert!(errors.language.is_none(), "default Korean is valid");
        assert_eq!(errors.first_error_field(), Some(NewProjectField::Name));
    }

    #[gpui_kit::test]
    fn submit_blocks_on_duplicate_name(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, " existing ");
        set_input(cx, &dialog, NewProjectField::Path, "pages/");
        assert!(!submit(cx, &dialog));
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty());
        let errors = errors(cx, &dialog);
        assert_eq!(
            errors.name.as_deref(),
            Some("A project with this name already exists.")
        );
        assert!(errors.path.is_none());
    }

    /// NP-01 / Iced parity: a valid form without a chosen "Save to"
    /// location must not create anything, and the destination error
    /// owns focus.
    #[gpui_kit::test]
    fn submit_blocks_until_a_destination_is_chosen(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "Chapter 1");
        set_input(cx, &dialog, NewProjectField::Path, "pages/");
        assert!(!submit(cx, &dialog), "no save location, no create");
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty(), "no create request may fire");
        let errors = errors(cx, &dialog);
        assert_eq!(
            errors.destination.as_deref(),
            Some("Choose where to save the project.")
        );
        assert_eq!(
            errors.first_error_field(),
            Some(NewProjectField::Destination)
        );
    }

    /// NP-01 / Iced handle_location_picked: the picked file stem
    /// fills an untouched name, the path gains .mmtl, and the form
    /// submits with that exact destination.
    #[gpui_kit::test]
    fn destination_pick_autofills_name_and_unblocks_create(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Path, "pages/");
        set_destination(cx, &dialog, "C:/books/Chapter 1");

        let name = dialog.read_with(cx, |dialog, cx| {
            dialog.inputs().name_value(cx).to_string()
        });
        assert_eq!(name, "Chapter 1", "empty name must fill from the pick");
        let destination = dialog.read_with(cx, |dialog, _cx| {
            dialog.destination().map(|path| path.to_path_buf())
        });
        assert_eq!(
            destination,
            Some(PathBuf::from("C:/books/Chapter 1.mmtl"))
        );

        assert!(submit(cx, &dialog), "a chosen destination unblocks create");
        cx.run_until_parked();
        let binding = events(cx, &recorder);
        let [NewProjectDialogEvent::CreateRequested(request)] = binding.as_slice() else {
            panic!("expected exactly one create request");
        };
        assert_eq!(
            request.destination,
            PathBuf::from("C:/books/Chapter 1.mmtl"),
            "the request must carry the chosen Save to path"
        );
    }

    /// A name the user already typed is never overwritten by the
    /// destination pick (Iced only fills an empty name).
    #[gpui_kit::test]
    fn destination_pick_keeps_a_typed_name(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "Custom name");
        set_destination(cx, &dialog, "C:/books/Chapter 1.mmtl");
        let name = dialog.read_with(cx, |dialog, cx| {
            dialog.inputs().name_value(cx).to_string()
        });
        assert_eq!(name, "Custom name");
    }

    /// The "Save to" card and its Change control are part of the
    /// rendered filled form (NP-01 visual coverage); the empty state
    /// shows only the drop zone until intake has candidate pages
    /// (NP-03).
    #[gpui_kit::test]
    fn save_to_row_and_change_control_are_drawn(cx: &mut TestAppContext) {
        let (dialog, _recorder, cx) = setup(cx);
        // The Root plugin normally copies theme.font_size (12pt)
        // into the window rem size; a standalone dialog test must
        // match that base for the rem-based geometry below.
        cx.update(|window, _cx| window.set_rem_size(px(12.)));
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("pages/001.png")], cx);
        });
        set_destination(cx, &dialog, "C:/books/Chapter 1.mmtl");
        cx.update(|window, cx| window.render_frame(cx));
        let save = cx
            .debug_bounds(NEW_PROJECT_DESTINATION_SELECTOR)
            .expect("the Save to card must be drawn");
        assert!(
            cx.debug_bounds(NEW_PROJECT_CHANGE_DESTINATION_SELECTOR).is_some(),
            "the Change control must be drawn"
        );

        // NP-05: Iced puts a 12px "Original language" label 6px
        // above three pills in 7/14 padding with an 8px gap
        // (ui/src/new_project.rs:22,187-217,390-395); the port drew
        // a free-text input instead.
        let label = cx
            .debug_bounds(LANGUAGE_LABEL_SELECTOR)
            .expect("the Original language label is painted");
        let row = cx
            .debug_bounds(LANGUAGE_ROW_SELECTOR)
            .expect("the language pill row is painted");
        let korean = cx
            .debug_bounds(language_pill_selector("Korean"))
            .expect("the Korean pill is painted");
        let japanese = cx
            .debug_bounds(language_pill_selector("Japanese"))
            .expect("the Japanese pill is painted");
        let chinese = cx
            .debug_bounds(language_pill_selector("Chinese"))
            .expect("the Chinese pill is painted");

        assert!(
            row.bottom() < save.top(),
            "the language row leads Save to: {row:?} vs {save:?}"
        );
        let label_gap = row.top() - label.bottom();
        assert!(
            label_gap >= px(5.) && label_gap <= px(7.),
            "the row keeps the 6px label gap: {row:?} vs {label:?}"
        );
        assert_eq!(
            korean.left(),
            row.left(),
            "the row starts at the form's content edge"
        );
        let first_gap = japanese.left() - korean.right();
        let second_gap = chinese.left() - japanese.right();
        assert!(
            (first_gap - px(8.)).abs() <= px(0.5)
                && (second_gap - px(8.)).abs() <= px(0.5),
            "pills keep the 8px gap: {first_gap:?} then {second_gap:?}"
        );
        assert_eq!(
            korean.size.height, japanese.size.height,
            "pills share one line height"
        );
        assert_eq!(
            japanese.size.height, chinese.size.height,
            "pills share one line height"
        );
        assert!(
            korean.size.height >= px(26.) && korean.size.height <= px(38.),
            "7px vertical padding wraps one 12px line: {korean:?}"
        );
        assert!(
            korean.size.width > px(28.) && korean.size.width < px(140.),
            "14px horizontal padding wraps the 12px label: {korean:?}"
        );
        assert!(
            (korean.center().y - japanese.center().y).abs() <= px(1.)
                && (japanese.center().y - chinese.center().y).abs() <= px(1.),
            "all three pills sit on one row"
        );
    }

    #[gpui_kit::test]
    fn submit_blocks_on_unsupported_image(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "Chapter 1");
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("notes.txt")], cx);
        });
        assert!(!submit(cx, &dialog));
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty());
        let errors = errors(cx, &dialog);
        let message = errors.images.as_deref().expect("images field error");
        assert!(message.contains("notes.txt"), "got: {message}");
    }

    #[gpui_kit::test]
    fn valid_submit_emits_normalized_create_request_once(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "  Chapter 1 ");
        set_input(cx, &dialog, NewProjectField::Path, " pages/vol1 ");
        set_destination(cx, &dialog, "C:/books/Chapter 1.mmtl");
        select_series(cx, &dialog, Some("Solo".to_string()));
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("pages/vol1/001.png")], cx);
        });
        // NP-05: the filled form's Japanese pill replaces the
        // legacy-typed "japanese"; the request carries the pill value.
        click_language(cx, &dialog, "Japanese");
        assert!(submit(cx, &dialog), "valid form must submit");
        cx.run_until_parked();
        assert_eq!(
            events(cx, &recorder),
            vec![NewProjectDialogEvent::CreateRequested(NewProjectCreateRequest {
                name: "Chapter 1".to_string(),
                path: "pages/vol1".to_string(),
                // Normalized through the settings series service:
                // trimmed, case preserved.
                series: Some("Solo".to_string()),
                destination: PathBuf::from("C:/books/Chapter 1.mmtl"),
                // The clicked language pill's exact legacy spelling.
                language: SharedString::from("Japanese"),
                images: vec![PathBuf::from("pages/vol1/001.png")],
            })]
        );
        assert!(errors(cx, &dialog).is_valid());
    }

    #[gpui_kit::test]
    fn blank_series_means_standalone_in_the_request(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "Chapter 1");
        set_input(cx, &dialog, NewProjectField::Path, "pages/");
        set_destination(cx, &dialog, "C:/books/Chapter 1.mmtl");
        assert!(submit(cx, &dialog));
        cx.run_until_parked();
        let binding = events(cx, &recorder);
        let [NewProjectDialogEvent::CreateRequested(request)] = binding.as_slice()
        else {
            panic!("expected exactly one create request");
        };
        assert_eq!(request.series, None);
        assert_eq!(request.language.as_str(), "Korean");
    }

    #[gpui_kit::test]
    fn picker_series_error_blocks_submit_until_cancelled(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        set_input(cx, &dialog, NewProjectField::Name, "Chapter 1");
        set_input(cx, &dialog, NewProjectField::Path, "pages/");
        set_destination(cx, &dialog, "C:/books/Chapter 1.mmtl");

        // Drive the picker into its duplicate-name error state:
        // "Solo" is already a known series (#108).
        let picker = dialog.read_with(cx, |dialog, _cx| dialog.series_picker().clone());
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.start_create(window, cx))
        });
        set_input(cx, &dialog, NewProjectField::Series, "Solo");
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.confirm_create(window, cx))
        });

        assert!(!submit(cx, &dialog), "picker error must block submit");
        cx.run_until_parked();
        assert!(events(cx, &recorder).is_empty(), "no create request may fire");
        let errors = errors(cx, &dialog);
        let message = errors.series.as_deref().expect("series field error");
        assert!(message.contains("already exists"), "got: {message}");

        // Cancelling the inline create clears the picker error;
        // the form then submits as standalone.
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| picker.cancel_create(window, cx))
        });
        assert!(submit(cx, &dialog));
        cx.run_until_parked();
        let binding = events(cx, &recorder);
        let [NewProjectDialogEvent::CreateRequested(request)] = binding.as_slice()
        else {
            panic!("expected exactly one create request");
        };
        assert_eq!(request.series, None);
    }

    #[gpui_kit::test]
    fn cancel_emits_once_and_restores_invoking_focus(cx: &mut TestAppContext) {
        let (dialog, recorder, cx) = setup(cx);
        let invoking: FocusHandle = cx.update(|_window, cx| cx.focus_handle());
        // Store an invoking target the way open() would.
        dialog.update(cx, |dialog, _cx| {
            dialog.invoking_focus = Some(invoking.clone());
        });
        cx.update(|window, cx| {
            invoking.focus(window, cx);
            // Move focus away first so the restore is observable.
            let other = cx.focus_handle();
            other.focus(window, cx);
            assert!(other.is_focused(window));
        });
        cx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| dialog.cancel(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _cx| {
            assert!(invoking.is_focused(window), "cancel must restore focus");
        });
        assert_eq!(events(cx, &recorder), vec![NewProjectDialogEvent::Cancelled]);
    }

    /// Minimal host for the real Root dialog test: a tracked
    /// invoking button plus the dialog entity, opened through
    /// NewProjectDialog::open exactly as Home will.
    struct HostView {
        dialog: Entity<NewProjectDialog>,
        invoking: FocusHandle,
        events: Vec<NewProjectDialogEvent>,
        _subscription: Subscription,
    }

    impl HostView {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let dialog = cx.new(|cx| NewProjectDialog::new(window, cx, Vec::new(), Vec::new()));
            let subscribed = cx.subscribe(&dialog, |this, _dialog, event, _cx| {
                this.events.push(event.clone());
            });
            Self {
                dialog,
                invoking: cx.focus_handle(),
                events: Vec::new(),
                _subscription: subscribed,
            }
        }
    }

    impl Render for HostView {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let invoking = self.invoking.clone();
            div()
                .flex()
                .child(
                    Button::new("open-new-project")
                        .label("New project")
                        .track_focus(&invoking)
                        .on_click(cx.listener(|this, _event, window, cx| {
                            let dialog = this.dialog.clone();
                            let invoking = this.invoking.clone();
                            NewProjectDialog::open(&dialog, Some(invoking), window, cx);
                        })),
                )
        }
    }

    /// The output of a task the test has already run to
    /// completion (same helper shape as bootstrap's test).
    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("the task has not finished; run the executor first"),
        }
    }

    #[gpui_kit::test]
    fn root_dialog_initial_focus_and_cancel_restores_invoking_control(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let (dialog, invoking) = host.read_with(cx, |host, _cx| {
            (host.dialog.clone(), host.invoking.clone())
        });
        let name_input = dialog.read_with(cx, |dialog, _cx| dialog.inputs().name().clone());
        // NP-03: with candidate pages the filled form is visible, so
        // the name input remains the initial focus target.
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("pages/001.png")], cx);
        });

        // The invoking control holds focus when the dialog opens.
        vcx.update(|window, cx| {
            invoking.focus(window, cx);
            window.render_frame(cx);
        });

        vcx.update(|window, cx| {
            NewProjectDialog::open(&dialog, Some(invoking.clone()), window, cx);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, cx| {
            assert!(
                name_input.read(cx).focus_handle(cx).is_focused(window),
                "opening must focus the name input once"
            );
        });

        // Typed text must survive the open-dialog rebuilds.
        vcx.update(|window, cx| {
            name_input.update(cx, |state, cx| {
                state.set_value("Chapter 1", window, cx);
            });
        });
        vcx.update(|window, cx| window.render_frame(cx));
        let kept = dialog.read_with(cx, |dialog, cx| {
            dialog.inputs().name_value(cx).to_string()
        });
        assert_eq!(kept, "Chapter 1");

        vcx.update(|window, cx| {
            dialog.update(cx, |dialog, cx| dialog.cancel(window, cx));
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.update(|window, _cx| {
            assert!(
                invoking.is_focused(window),
                "cancel must restore focus to the invoking control"
            );
        });
        let host_events = host.read_with(cx, |host, _cx| host.events.clone());
        assert_eq!(host_events, vec![NewProjectDialogEvent::Cancelled]);
    }

    /// NP-02 parity: Iced centers a fixed 640x520 card
    /// (ui/src/new_project.rs:19-20,624-626). The port kept the
    /// kit's 448px top-anchored default, which squeezed the
    /// eight-cell strip (8x48 + 7x8 = 440px) below the ~390px
    /// content width and cramped the four intake buttons. Open
    /// through the real Root layer and assert the painted card
    /// keeps the legacy geometry, that the strip keeps its full
    /// cell width, and that the action row stays pinned inside
    /// the card while the taller form scrolls.
    #[gpui_kit::test]
    fn root_dialog_keeps_the_legacy_fixed_centered_geometry(cx: &mut TestAppContext) {
        use super::super::thumbnails::{
            MAX_THUMBS_SHOWN, THUMB_DISPLAY_HEIGHT, THUMB_DISPLAY_WIDTH,
        };

        cx.update(|cx| {
            crate::bootstrap::init_app(cx);
            // The card must rest at its centered position before
            // the geometry assertions; the entrance slides down.
            cx.set_reduce_motion(true);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let dialog = host.read_with(cx, |host, _cx| host.dialog.clone());

        // Fill the strip's shown window: placeholders keep the
        // cells laid out while the background decodes settle.
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(
                (0..MAX_THUMBS_SHOWN)
                    .map(|index| PathBuf::from(format!("pages/{index:03}.png")))
                    .collect(),
                cx,
            );
        });

        vcx.update(|window, cx| {
            NewProjectDialog::open(&dialog, None, window, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the dialog surface is painted");
        let viewport = vcx.update(|window, _cx| window.viewport_size());
        assert_eq!(
            surface.size.width, NEW_PROJECT_DIALOG_WIDTH,
            "the card keeps the legacy width"
        );
        assert_eq!(
            surface.size.height, NEW_PROJECT_DIALOG_HEIGHT,
            "the card keeps the legacy height"
        );
        assert_eq!(
            surface.origin.x,
            (viewport.width - NEW_PROJECT_DIALOG_WIDTH) * 0.5,
            "the card is horizontally centered"
        );
        assert_eq!(
            surface.origin.y,
            (viewport.height - NEW_PROJECT_DIALOG_HEIGHT) * 0.5,
            "the card is vertically centered"
        );

        // The strip keeps its fixed 48x64 cells inside the card
        // instead of shrinking below them at the old 448px
        // content width.
        let first = vcx
            .debug_bounds("new-project-thumb-0")
            .expect("first strip cell is painted");
        let last = vcx
            .debug_bounds("new-project-thumb-7")
            .expect("last strip cell is painted");
        assert_eq!(
            first.size.width,
            px(THUMB_DISPLAY_WIDTH),
            "cells keep the legacy 48px width"
        );
        assert_eq!(
            last.size.height,
            px(THUMB_DISPLAY_HEIGHT),
            "cells keep the legacy 64px height"
        );
        assert!(
            first.left() >= surface.left() && last.right() <= surface.right(),
            "the strip stays inside the card: {first:?}..{last:?} vs {surface:?}"
        );

        // The scrolling fields must not push the action row out of
        // the fixed-height card: Iced pins it below the body.
        let actions = vcx
            .debug_bounds(NEW_PROJECT_ACTIONS_SELECTOR)
            .expect("the action row is painted");
        assert!(
            actions.top() >= surface.top() && actions.bottom() <= surface.bottom(),
            "the action row stays inside the card: {actions:?} vs {surface:?}"
        );
        assert!(
            surface.bottom() - actions.bottom() <= px(40.),
            "the action row stays pinned at the bottom: {actions:?} vs {surface:?}"
        );
    }

    /// NP-07 parity: Iced draws a fixed eight-cell thumbnail strip
    /// (48x64 each, ui/src/new_project.rs:25-26,318-368). The kit
    /// caps a dialog at viewport - 32px, so a window below 672px
    /// squeezes the card under the strip's ~458px width. The cells
    /// and the +N chip must keep their geometry and clip as a unit
    /// instead of flex-shrinking; at the legacy 640px card the +N
    /// must still be visible after the eighth cell.
    #[gpui_kit::test]
    fn thumbnail_strip_keeps_fixed_cells_and_overflow_when_squeezed(cx: &mut TestAppContext) {
        use super::super::thumbnails::{
            MAX_THUMBS_SHOWN, THUMB_DISPLAY_HEIGHT, THUMB_DISPLAY_WIDTH, THUMB_OVERFLOW_SELECTOR,
        };

        cx.update(|cx| {
            crate::bootstrap::init_app(cx);
            // The card must rest at its centered position before
            // the geometry assertions; the entrance slides down.
            cx.set_reduce_motion(true);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let dialog = host.read_with(cx, |host, _cx| host.dialog.clone());

        // One candidate beyond the shown window: eight fixed cells
        // followed by the +1 chip. Placeholders keep the cells laid
        // out while the background decodes settle.
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(
                (0..=MAX_THUMBS_SHOWN)
                    .map(|index| PathBuf::from(format!("pages/{index:03}.png")))
                    .collect(),
                cx,
            );
        });

        vcx.update(|window, cx| {
            NewProjectDialog::open(&dialog, None, window, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the dialog surface is painted");
        let last = vcx
            .debug_bounds("new-project-thumb-7")
            .expect("the eighth cell is painted");
        let overflow = vcx
            .debug_bounds(THUMB_OVERFLOW_SELECTOR)
            .expect("the +N chip is painted at the legacy width");
        assert_eq!(
            last.size.width,
            px(THUMB_DISPLAY_WIDTH),
            "the eighth cell keeps the legacy 48px width"
        );
        assert!(
            overflow.left() >= last.right() && overflow.right() <= surface.right(),
            "the +N chip follows the cells inside the card: {overflow:?} vs {last:?} / {surface:?}"
        );

        // Squeeze the window below the 640px card: the kit caps the
        // dialog at viewport - 32px, so the strip no longer fits.
        vcx.simulate_resize(size(px(448.), px(520.)));
        vcx.update(|window, cx| window.render_frame(cx));

        let squeezed = vcx
            .debug_bounds("dialog-0")
            .expect("the squeezed dialog surface is painted");
        assert_eq!(
            squeezed.size.width,
            px(416.),
            "the kit caps the card at the viewport minus its 16px margins"
        );
        let first = vcx
            .debug_bounds("new-project-thumb-0")
            .expect("the first cell is painted in the squeezed card");
        assert_eq!(
            first.size.width,
            px(THUMB_DISPLAY_WIDTH),
            "the squeezed card must not shrink the cell below 48px"
        );
        assert_eq!(
            first.size.height,
            px(THUMB_DISPLAY_HEIGHT),
            "the squeezed card keeps the 64px cell height"
        );
        // The strip is wider than the squeezed card; the fourth cell
        // still resolves at the fixed 48px width instead of
        // compressing the row.
        let fourth = vcx
            .debug_bounds("new-project-thumb-3")
            .expect("the fourth cell is painted in the squeezed card");
        assert_eq!(
            fourth.size.width,
            px(THUMB_DISPLAY_WIDTH),
            "every laid-out cell keeps the legacy width"
        );
    }

    /// NP-03 parity: Iced shows a dashed empty-state drop zone -- 36px
    /// vertical / 16px horizontal padding with the drop prompt, the
    /// format hint, centered folder/images buttons, and the path row --
    /// until candidate pages arrive; only then does the full form
    /// appear (ui/src/new_project.rs:96-157,231-301). Open through the
    /// real Root layer so the card and its content are painted.
    #[gpui_kit::test]
    fn empty_state_draws_the_dashed_drop_zone_until_pages_arrive(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::bootstrap::init_app(cx);
            // The card must rest at its centered position before the
            // geometry assertions; the entrance slides down.
            cx.set_reduce_motion(true);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| HostView::new(window, cx))
            })
        });
        cx.run_until_parked();
        let (handle, host) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let dialog = host.read_with(cx, |host, _cx| host.dialog.clone());

        vcx.update(|window, cx| {
            NewProjectDialog::open(&dialog, None, window, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));

        // The empty state's first visible text field (the path input)
        // owns initial focus, so typing is never invisible (NP-03).
        let path_input = dialog.read_with(cx, |dialog, _cx| dialog.inputs().path().clone());
        vcx.update(|window, cx| {
            assert!(
                path_input.read(cx).focus_handle(cx).is_focused(window),
                "the empty state focuses its visible path input"
            );
        });

        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the dialog surface is painted");
        let zone = vcx
            .debug_bounds(NEW_PROJECT_EMPTY_SELECTOR)
            .expect("the empty dashed drop zone is painted");
        assert!(
            vcx.debug_bounds(NEW_PROJECT_FORM_SELECTOR).is_none(),
            "the full form stays hidden until pages arrive"
        );
        assert!(
            zone.left() >= surface.left() && zone.right() <= surface.right(),
            "the empty drop zone stays inside the card: {zone:?} vs {surface:?}"
        );

        let prompt = vcx
            .debug_bounds(NEW_PROJECT_EMPTY_PROMPT_SELECTOR)
            .expect("the drop prompt is painted");
        let buttons = vcx
            .debug_bounds(NEW_PROJECT_EMPTY_ACTIONS_SELECTOR)
            .expect("the folder/images buttons are painted");
        let path = vcx
            .debug_bounds(NEW_PROJECT_EMPTY_PATH_SELECTOR)
            .expect("the path row is painted");

        // Iced pads the drop zone 36px vertically and 16px
        // horizontally (new_project.rs:280-284); the 1.5px border sits
        // outside that padding.
        assert!(
            prompt.top() >= zone.top() + px(36.)
                && prompt.top() <= zone.top() + px(39.),
            "the prompt keeps the 36px top padding: {prompt:?} vs {zone:?}"
        );
        assert!(
            prompt.left() >= zone.left() + px(16.)
                && prompt.left() <= zone.left() + px(19.),
            "the prompt keeps the 16px side padding: {prompt:?} vs {zone:?}"
        );
        assert!(
            path.bottom() <= zone.bottom() - px(36.)
                && path.bottom() >= zone.bottom() - px(39.),
            "the path row keeps the 36px bottom padding: {path:?} vs {zone:?}"
        );

        // Iced centers the folder/images row and orders the prompt,
        // buttons, and path row top to bottom (new_project.rs:262-301).
        assert!(
            buttons.center().x >= zone.center().x - px(1.)
                && buttons.center().x <= zone.center().x + px(1.),
            "the folder/images row is centered: {buttons:?} vs {zone:?}"
        );
        assert!(
            prompt.bottom() < buttons.top() && buttons.bottom() < path.top(),
            "prompt, buttons, and path row keep Iced's order"
        );

        assert!(
            vcx.debug_bounds(NEW_PROJECT_SOURCE_SUMMARY_SELECTOR)
                .is_none(),
            "the empty state has no source summary card"
        );

        // Intake candidates swap the empty state for the full form.
        dialog.update(cx, |dialog, cx| {
            dialog.set_image_paths(vec![PathBuf::from("pages/001.png")], cx);
        });
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        assert!(
            vcx.debug_bounds(NEW_PROJECT_EMPTY_SELECTOR).is_none(),
            "the empty drop zone gives way to the form"
        );
        assert!(
            vcx.debug_bounds(NEW_PROJECT_FORM_SELECTOR).is_some(),
            "the filled form is painted once pages exist"
        );
        assert!(
            vcx.debug_bounds("new-project-thumb-0").is_some(),
            "the candidate thumbnail keeps the strip painted"
        );

        // NP-04: the strip sits in a source summary card with the
        // folder·count title, the pages·size·path line, and a Change
        // control (ui/src/new_project.rs:302-388).
        let form = vcx
            .debug_bounds(NEW_PROJECT_FORM_SELECTOR)
            .expect("the filled form is painted");
        let card = vcx
            .debug_bounds(NEW_PROJECT_SOURCE_SUMMARY_SELECTOR)
            .expect("the source summary card is painted");
        let title = vcx
            .debug_bounds(NEW_PROJECT_SUMMARY_TITLE_SELECTOR)
            .expect("the folder·count title is painted");
        let subtitle = vcx
            .debug_bounds(NEW_PROJECT_SUMMARY_SUBTITLE_SELECTOR)
            .expect("the pages·size·path line is painted");
        let change = vcx
            .debug_bounds(NEW_PROJECT_CHANGE_SOURCE_SELECTOR)
            .expect("the Change control is painted");
        let first = vcx
            .debug_bounds("new-project-thumb-0")
            .expect("the first strip cell is painted");

        // The card spans the form width and starts the filled form,
        // matching Iced's FillLength summary above the fields.
        assert_eq!(card.left(), form.left(), "the card spans the form width");
        assert_eq!(card.right(), form.right(), "the card spans the form width");
        assert!(
            card.top() >= form.top() && card.top() <= form.top() + px(1.),
            "the card leads the filled form: {card:?} vs {form:?}"
        );
        assert!(card.bottom() <= form.bottom());

        // Title row: padded 12px, Change on the trailing edge and
        // centered on the title line.
        assert!(
            title.top() >= card.top() + px(12.) && title.top() <= card.top() + px(14.),
            "the title keeps the 12px top padding: {title:?} vs {card:?}"
        );
        assert!(
            title.left() >= card.left() + px(12.) && title.left() <= card.left() + px(14.),
            "the title keeps the 12px side padding: {title:?} vs {card:?}"
        );
        assert!(
            change.left() >= title.right(),
            "Change trails the title on its row: {change:?} vs {title:?}"
        );
        assert!(
            change.right() <= card.right() - px(12.),
            "Change keeps the 12px trailing padding: {change:?} vs {card:?}"
        );
        assert!(
            (change.center().y - title.center().y).abs() <= px(2.),
            "Change centers on the title line: {change:?} vs {title:?}"
        );

        // Subtitle sits under the title row; the strip follows it
        // inside the same card (Iced's summary column).
        assert!(
            subtitle.top() > title.bottom(),
            "the pages line follows the title: {subtitle:?} vs {title:?}"
        );
        assert!(
            first.top() > subtitle.bottom(),
            "the strip follows the pages line: {first:?} vs {subtitle:?}"
        );
        let strip_left = first.left() - card.left();
        assert!(
            strip_left >= px(12.) && strip_left <= px(14.),
            "the strip keeps the 12px side padding: {first:?} vs {card:?}"
        );
        let strip_bottom = card.bottom() - first.bottom();
        assert!(
            strip_bottom >= px(12.) && strip_bottom <= px(14.),
            "the strip keeps the 12px bottom padding: {first:?} vs {card:?}"
        );
        assert!(
            first.right() <= card.right() - px(12.),
            "the strip stays inside the card: {first:?} vs {card:?}"
        );
    }
}
