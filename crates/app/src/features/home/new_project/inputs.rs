//! Retained text inputs and pure validation for the New Project
//! dialog (issue #106, plan section 8.4).
//!
//! The three InputState entities are created exactly once, in
//! NewProjectInputs::new, and owned by
//! super::dialog::NewProjectDialog for its whole lifetime. The
//! dialog's Render only reads those handles, so re-renders never
//! reset typed text (the legacy stringly-typed intents collapsed
//! into this one retained shape; plan section 8.4).
//!
//! Validation lives here as a pure function over the field values
//! plus the caller-supplied lists (existing project names for the
//! duplicate check, candidate source images for the
//! unsupported-image check) and the chosen destination (NP-01:
//! parity with Iced's "Save to" field). Field errors are per-field
//! so the dialog can show each message under its own control and
//! block submit until every field passes.
//!
//! Boundaries owned by later issues, deliberately not built here:
//!
//! - Image/folder/paste intake (#107) fills the candidate image
//!   list via NewProjectDialog::set_image_paths and validates a
//!   pasted file-vs-folder path itself; this module only checks
//!   the typed path is present and every candidate image has a
//!   supported extension.
//! - Series assignment (#108) lives in super::series: the
//!   picker entity owns the combobox selection and the inline
//!   create-series input, and the create request reads its
//!   pending selection normalized through the unified settings
//!   series service (easyscanlate_settings::series), never
//!   through local trimming rules (issue #100). This module
//!   therefore has no series input.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::InputState;
use gpui_kit::{App, AppContext as _, Entity, SharedString, Window};

/// Original languages offered by the legacy dialog
/// (ui/src/new_project.rs: the Korean/Japanese/Chinese pills,
/// default Korean). The GPUI dialog keeps them as validated
/// values of the language input instead of pill buttons.
pub(crate) const SUPPORTED_LANGUAGES: [&str; 3] = ["Korean", "Japanese", "Chinese"];

/// Default value of the language input (legacy default).
pub(crate) const DEFAULT_LANGUAGE: &str = "Korean";

/// Supported source-image extensions, lower-case without the dot.
/// Mirrors IMAGE_FILTERS in the legacy UI (ui/src/layout.rs);
/// the GPUI binary cannot depend on the Iced UI crate, so the
/// list is restated here with that parity note.
pub(crate) const SUPPORTED_IMAGE_EXTENSIONS: [&str; 8] = [
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "tiff", "avif",
];

/// The three retained inputs of the New Project dialog, created
/// once in NewProjectInputs::new. (Series assignment is the
/// picker entity in super::series, issue #108.)
pub(crate) struct NewProjectInputs {
    name: Entity<InputState>,
    path: Entity<InputState>,
    language: Entity<InputState>,
}

impl NewProjectInputs {
    /// Create the three input states once. Callers retain this
    /// struct on the dialog entity; rendering must never call
    /// this again.
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Project name..."));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("Image or folder path"));
        let language = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Korean")
                .default_value(DEFAULT_LANGUAGE)
        });
        Self { name, path, language }
    }

    /// Project-name input handle.
    pub(crate) fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    /// Source-path input handle (typed image/folder path; the
    /// pickers that fill candidate images land in #107).
    pub(crate) fn path(&self) -> &Entity<InputState> {
        &self.path
    }

    /// Original-language input handle.
    pub(crate) fn language(&self) -> &Entity<InputState> {
        &self.language
    }

    /// Current project-name text (untrimmed; validation and
    /// request building trim it).
    pub(crate) fn name_value(&self, cx: &App) -> SharedString {
        self.name.read(cx).value()
    }

    /// Current typed source-path text.
    pub(crate) fn path_value(&self, cx: &App) -> SharedString {
        self.path.read(cx).value()
    }

    /// Current language text.
    pub(crate) fn language_value(&self, cx: &App) -> SharedString {
        self.language.read(cx).value()
    }
}

/// One form field of the dialog, for field-specific errors and
/// focus targeting after a failed submit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewProjectField {
    Name,
    Path,
    Destination,
    Series,
    Language,
    Images,
}

/// Field-specific validation messages. None per field means the
/// field passed (or has not been validated yet); the dialog only
/// populates these on a submit attempt, then keeps them current
/// as the user edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NewProjectFieldErrors {
    pub(crate) name: Option<SharedString>,
    pub(crate) path: Option<SharedString>,
    pub(crate) destination: Option<SharedString>,
    pub(crate) series: Option<SharedString>,
    pub(crate) language: Option<SharedString>,
    pub(crate) images: Option<SharedString>,
}

impl NewProjectFieldErrors {
    /// Whether every field passed validation.
    pub(crate) fn is_valid(&self) -> bool {
        self.name.is_none()
            && self.path.is_none()
            && self.destination.is_none()
            && self.series.is_none()
            && self.language.is_none()
            && self.images.is_none()
    }

    /// The error message for one field, if any.
    pub(crate) fn get(&self, field: NewProjectField) -> Option<&SharedString> {
        match field {
            NewProjectField::Name => self.name.as_ref(),
            NewProjectField::Path => self.path.as_ref(),
            NewProjectField::Destination => self.destination.as_ref(),
            NewProjectField::Series => self.series.as_ref(),
            NewProjectField::Language => self.language.as_ref(),
            NewProjectField::Images => self.images.as_ref(),
        }
    }

    /// Clear one field's error. Returns whether an error was
    /// actually cleared (so callers notify only on a real change).
    pub(crate) fn clear(&mut self, field: NewProjectField) -> bool {
        let slot = match field {
            NewProjectField::Name => &mut self.name,
            NewProjectField::Path => &mut self.path,
            NewProjectField::Destination => &mut self.destination,
            NewProjectField::Series => &mut self.series,
            NewProjectField::Language => &mut self.language,
            NewProjectField::Images => &mut self.images,
        };
        slot.take().is_some()
    }

    /// Set one field's error (None clears it). Returns whether
    /// the stored error changed.
    pub(crate) fn set(&mut self, field: NewProjectField, error: Option<SharedString>) -> bool {
        let slot = match field {
            NewProjectField::Name => &mut self.name,
            NewProjectField::Path => &mut self.path,
            NewProjectField::Destination => &mut self.destination,
            NewProjectField::Series => &mut self.series,
            NewProjectField::Language => &mut self.language,
            NewProjectField::Images => &mut self.images,
        };
        let changed = *slot != error;
        *slot = error;
        changed
    }

    /// First field (in tab order) carrying an error, for focus
    /// targeting after a blocked submit.
    pub(crate) fn first_error_field(&self) -> Option<NewProjectField> {
        [
            NewProjectField::Name,
            NewProjectField::Path,
            NewProjectField::Destination,
            NewProjectField::Series,
            NewProjectField::Language,
            NewProjectField::Images,
        ]
        .into_iter()
        .find(|field| self.get(*field).is_some())
    }
}

/// Canonical casing of a supported original language, matched
/// case-insensitively after trimming (legacy parity: the pills
/// only ever produced these three spellings).
pub(crate) fn canonical_language(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    SUPPORTED_LANGUAGES
        .into_iter()
        .find(|lang| lang.eq_ignore_ascii_case(trimmed))
}

/// Whether path names a supported image by extension
/// (case-insensitive). Files without an extension are not
/// supported images.
pub(crate) fn is_supported_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SUPPORTED_IMAGE_EXTENSIONS
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(ext))
        })
}

/// Pure validation of the whole form.
///
/// - name: required (after trimming) and not a duplicate of an
///   existing project name (trimmed, case-insensitive compare:
///   project names become file stems on case-insensitive
///   filesystems).
/// - path: a typed source path is required unless candidate
///   images were supplied by intake (#107 pickers fill
///   image_paths without typing a path).
/// - destination: a .mmtl save location is required (NP-01:
///   legacy Iced gated Create on the picker-selected location).
/// - language: required and one of SUPPORTED_LANGUAGES.
/// - images: every candidate image must have a supported
///   extension; the first offender is named.
/// - series: never an error here -- the picker in super::series
///   (#108) owns series conflicts and invalid names; a blank
///   selection means standalone and any other selection is
///   normalized by the settings series service.
pub(crate) fn validate_new_project(
    name: &str,
    path: &str,
    destination: Option<&Path>,
    language: &str,
    image_paths: &[PathBuf],
    existing_names: &[SharedString],
) -> NewProjectFieldErrors {
    let mut errors = NewProjectFieldErrors::default();

    let name = name.trim();
    if name.is_empty() {
        errors.name = Some(SharedString::from("Enter a project name."));
    } else if existing_names
        .iter()
        .any(|existing| existing.trim().to_lowercase() == name.to_lowercase())
    {
        errors.name = Some(SharedString::from(
            "A project with this name already exists.",
        ));
    }

    if path.trim().is_empty() && image_paths.is_empty() {
        errors.path = Some(SharedString::from(
            "Enter an image or folder path, or add images.",
        ));
    }

    if destination.is_none() {
        errors.destination = Some(SharedString::from(
            "Choose where to save the project.",
        ));
    }

    let language = language.trim();
    if language.is_empty() {
        errors.language = Some(SharedString::from("Choose the original language."));
    } else if canonical_language(language).is_none() {
        errors.language = Some(SharedString::from(
            "Original language must be Korean, Japanese, or Chinese.",
        ));
    }

    if let Some(unsupported) = image_paths
        .iter()
        .find(|candidate| !is_supported_image_path(candidate))
    {
        let file_name = unsupported
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| unsupported.to_string_lossy().into_owned());
        errors.images = Some(SharedString::from(format!(
            "Unsupported image \u{201c}{file_name}\u{201d}. Supported formats: JPG, PNG, WebP, GIF, BMP, TIFF, AVIF."
        )));
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Validate a form with a chosen location: every helper call
    /// below carries one unless the test is about the destination
    /// itself (validate_with_destination).
    fn validate(
        name: &str,
        path: &str,
        language: &str,
        images: &[&str],
        existing: &[&str],
    ) -> NewProjectFieldErrors {
        validate_with_destination(
            name,
            path,
            Some(Path::new("books/Chapter 1.mmtl")),
            language,
            images,
            existing,
        )
    }

    fn validate_with_destination(
        name: &str,
        path: &str,
        destination: Option<&Path>,
        language: &str,
        images: &[&str],
        existing: &[&str],
    ) -> NewProjectFieldErrors {
        validate_new_project(
            name,
            path,
            destination,
            language,
            &images.iter().map(|path| PathBuf::from(*path)).collect::<Vec<_>>(),
            &existing
                .iter()
                .map(|name| SharedString::from(*name))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn valid_form_has_no_errors() {
        let errors = validate("Chapter 1", "pages/", "Korean", &[], &["Other"]);
        assert!(errors.is_valid(), "unexpected errors: {errors:?}");
        assert_eq!(errors.first_error_field(), None);
    }

    #[test]
    fn empty_name_is_a_name_field_error() {
        let errors = validate("   ", "pages/", "Korean", &[], &[]);
        assert_eq!(
            errors.name.as_deref(),
            Some("Enter a project name."),
            "blank/whitespace name must be rejected on the name field"
        );
        assert_eq!(errors.first_error_field(), Some(NewProjectField::Name));
    }

    #[test]
    fn duplicate_name_is_a_name_field_error() {
        // Trimmed, case-insensitive compare against existing names.
        let errors = validate(" solo ", "pages/", "Korean", &[], &["Solo", "Other"]);
        assert_eq!(
            errors.name.as_deref(),
            Some("A project with this name already exists.")
        );
        let distinct = validate("Solo 2", "pages/", "Korean", &[], &["Solo"]);
        assert!(distinct.name.is_none());
    }

    #[test]
    fn missing_path_is_a_path_field_error_unless_images_present() {
        let errors = validate("Chapter 1", "  ", "Korean", &[], &[]);
        assert_eq!(
            errors.path.as_deref(),
            Some("Enter an image or folder path, or add images.")
        );
        // Intake-supplied images satisfy the path requirement
        // even with the typed path empty (#107 pickers).
        let with_images = validate("Chapter 1", "", "Korean", &["a.png"], &[]);
        assert!(with_images.path.is_none(), "picked images count as a path");
        assert!(with_images.is_valid());
    }

    #[test]
    fn missing_destination_is_a_destination_field_error() {
        // NP-01: Create stays gated until a save location exists;
        // submit mirrors that as a per-field error.
        let errors = validate_with_destination(
            "Chapter 1",
            "pages/",
            None,
            "Korean",
            &[],
            &[],
        );
        assert_eq!(
            errors.destination.as_deref(),
            Some("Choose where to save the project.")
        );
        assert_eq!(
            errors.first_error_field(),
            Some(NewProjectField::Destination)
        );
        assert!(!errors.is_valid());
        let chosen = validate_with_destination(
            "Chapter 1",
            "pages/",
            Some(Path::new("books/Chapter 1.mmtl")),
            "Korean",
            &[],
            &[],
        );
        assert!(chosen.destination.is_none());
        assert!(chosen.is_valid());
    }

    #[test]
    fn unsupported_image_is_an_images_field_error_naming_the_file() {
        let errors = validate("Chapter 1", "", "Korean", &["ok.png", "notes.txt"], &[]);
        let message = errors.images.as_deref().expect("images error");
        assert!(
            message.contains("notes.txt"),
            "message should name the offender: {message}"
        );
        assert_eq!(errors.first_error_field(), Some(NewProjectField::Images));
        // Extension check is case-insensitive and covers the
        // legacy filter list.
        for good in ["a.JPG", "b.Png", "c.webp", "d.jpeg", "e.gif", "f.bmp", "g.tiff", "h.avif"] {
            assert!(is_supported_image_path(Path::new(good)), "{good}");
        }
        for bad in ["a.txt", "a.pdf", "noext"] {
            assert!(!is_supported_image_path(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn language_must_be_a_supported_language() {
        let blank = validate("Chapter 1", "pages/", " ", &[], &[]);
        assert_eq!(
            blank.language.as_deref(),
            Some("Choose the original language.")
        );
        let unsupported = validate("Chapter 1", "pages/", "English", &[], &[]);
        assert_eq!(
            unsupported.language.as_deref(),
            Some("Original language must be Korean, Japanese, or Chinese.")
        );
        // Case-insensitive match keeps the legacy pill spellings.
        assert_eq!(canonical_language(" korean "), Some("Korean"));
        assert_eq!(canonical_language("JAPANESE"), Some("Japanese"));
        assert_eq!(canonical_language("Chinese"), Some("Chinese"));
        assert_eq!(canonical_language("English"), None);
    }

    #[test]
    fn multiple_errors_are_all_reported_per_field() {
        let errors = validate("", "", "English", &["x.txt"], &[]);
        assert!(errors.name.is_some());
        // A candidate image satisfies the path requirement even
        // when the typed path is empty (its own unsupported-
        // extension error is reported on the images field).
        assert!(errors.path.is_none());
        assert!(errors.language.is_some());
        assert!(errors.images.is_some());
        let missing_path = validate("Chapter 1", "", "Korean", &[], &[]);
        assert!(missing_path.path.is_some());
        assert_eq!(errors.first_error_field(), Some(NewProjectField::Name));
        assert!(!errors.is_valid());
    }

    #[test]
    fn clear_and_set_report_changes() {
        let mut errors = validate("", "", "Korean", &[], &[]);
        assert!(errors.clear(NewProjectField::Name));
        assert!(!errors.clear(NewProjectField::Name), "second clear is a no-op");
        assert!(errors.set(
            NewProjectField::Series,
            Some(SharedString::from("Series problem."))
        ));
        assert!(!errors.set(
            NewProjectField::Series,
            Some(SharedString::from("Series problem."))
        ));
        assert_eq!(
            errors.get(NewProjectField::Series).map(|s| s.as_str()),
            Some("Series problem.")
        );
    }
}