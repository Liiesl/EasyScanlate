//! The one in-window error dialog service (issue #159, plan
//! section 11.1/11.3, ADR-0001 D1).
//!
//! Legacy parity (`src/app/error.rs`): a non-panic,
//! user-blocking failure interrupts with a native dialog whose
//! body stays short and whose full text reaches the clipboard
//! only when the user presses Copy. The GPUI shape keeps that
//! contract on the Root dialog layer instead of 'rfd':
//!
//! - [`show_error_dialog`] / [`show_error_dialog_with_retry`]
//!   open one Root-hosted AlertDialog ('window.open_alert_dialog',
//!   the same Root dialog layer the shell close guard in
//!   'shell/close_guard.rs' uses -- no second dialog system, and
//!   the Root scrim replaces the legacy screenshot blur per
//!   ADR-0001 D1) with a 'Copy details' Clipboard button, an
//!   optional retry button, and OK. The header's error glyph
//!   restores the legacy native 'MessageLevel::Error' icon
//!   (`src/app/error.rs:63-67`, DL-07).
//! - Nothing touches the clipboard until Copy is pressed; the
//!   copied text is the full untruncated
//!   'title / message / details' ([`ErrorDialogSpec::copy_text`]),
//!   while the dialog body caps at 'MAX_DIALOG_CHARS' with a
//!   truncation note (legacy wording, ASCII-dashed).
//! - 'rfd' TaskDialog remains only in the pre-window crash
//!   path ('crate::crash'); there is no 'rfd' message dialog in
//!   any window. Non-blocking notices (status lines, Root
//!   notifications) stay with their owning features -- this
//!   service is for terminal/user-blocking failures only, the
//!   same gate legacy 'error::show' documented.
//!
//! The builder passed to 'open_alert_dialog' is cheap and
//! idempotent (dialog guide): it clones two 'Rc' handles and
//! recomputes the two display strings (and the themed glyph)
//! from the immutable spec on every rebuild; the one side
//! effect (the '[error]' stderr line) happens once in the
//! 'show_*' entry points, never inside the builder.

use std::rc::Rc;

// Explicit imports only (no 'gpui_kit::*' glob): the glob brings
// gpui's 'test' attribute macro into scope, which shadows the
// builtin '#[test]' on the pure tests below (CI run 48946767743:
// "recursion limit reached while expanding `#[test]`"). Files
// mixing plain and gpui tests import explicitly (io.rs precedent).
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyWindowHandle, App, InteractiveElement as _, ParentElement as _, SharedString, Styled as _,
    Window, div, px,
};

/// Debug selector wrapping the dialog body text.
pub(crate) const ERROR_MESSAGE_SELECTOR: &str = "platform-error-message";
/// Debug selector wrapping the legacy error glyph.
pub(crate) const ERROR_ICON_SELECTOR: &str = "platform-error-icon";
/// Debug selector wrapping the Copy details control.
pub(crate) const ERROR_COPY_SELECTOR: &str = "platform-error-copy";
/// Debug selector on the Retry button.
pub(crate) const ERROR_RETRY_SELECTOR: &str = "platform-error-retry";
/// Debug selector on the OK (dismiss) button.
pub(crate) const ERROR_OK_SELECTOR: &str = "platform-error-ok";

const COPY_LABEL: &str = "Copy details";
/// Dialog body cap, mirroring legacy 'error::MAX_DIALOG_CHARS'
/// (and the crash reporter's own cap in 'crate::crash'). The
/// full text is never cut -- only the on-screen body is.
const MAX_DIALOG_CHARS: usize = 900;

/// One error dialog's text: a short human 'message' always,
/// plus optional long 'details' (paths, engine errors, ...)
/// kept whole for the clipboard. Blank/whitespace-only parts
/// are dropped at construction so the copy text never gains
/// empty sections (legacy 'full_text' parity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ErrorDialogSpec {
    title: SharedString,
    message: SharedString,
    details: Option<SharedString>,
}

impl ErrorDialogSpec {
    pub(crate) fn new(
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            details: None,
        }
    }

    /// Attach long-form details; blank details are ignored
    /// (the dialog and the copy text then carry no details
    /// section at all).
    pub(crate) fn with_details(mut self, details: impl Into<SharedString>) -> Self {
        let details: SharedString = details.into();
        self.details = if details.trim().is_empty() {
            None
        } else {
            Some(details)
        };
        self
    }

    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// Full text for the clipboard: every non-blank part
    /// ('title', 'message', 'details') joined by blank lines,
    /// never truncated. Legacy 'full_text' shape:
    /// '"{title}\n\n{details}"' with the message section
    /// this API adds between them.
    pub(crate) fn copy_text(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.title.trim().is_empty() {
            parts.push(&self.title);
        }
        if !self.message.trim().is_empty() {
            parts.push(&self.message);
        }
        if let Some(details) = &self.details {
            parts.push(details);
        }
        if parts.is_empty() {
            self.title.to_string()
        } else {
            parts.join("\n\n")
        }
    }

    /// On-screen body: message (then details), capped at
    /// 'MAX_DIALOG_CHARS' with the legacy truncation note
    /// pointing at Copy. The title is already in the dialog
    /// title bar, so it only appears here when message and
    /// details are both blank.
    pub(crate) fn dialog_body(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.message.trim().is_empty() {
            parts.push(&self.message);
        }
        if let Some(details) = &self.details {
            parts.push(details);
        }
        let base = if parts.is_empty() {
            self.title.to_string()
        } else {
            parts.join("\n\n")
        };
        if base.chars().count() <= MAX_DIALOG_CHARS {
            return base;
        }
        format!(
            "{}\n\nTruncated - \"{COPY_LABEL}\" has the rest.",
            truncate_chars(&base, MAX_DIALOG_CHARS)
        )
    }
}

/// The optional retry action: a button label plus the work to
/// run when it is pressed. Pressing Retry dismisses the
/// dialog first, then runs the action with the live window/
/// app (so the action may itself open a fresh dialog),
/// matching the action-handler shape feature code already
/// uses. The caller owns whatever state the closure captures.
#[derive(Clone)]
pub(crate) struct ErrorRetry {
    label: SharedString,
    action: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl ErrorRetry {
    pub(crate) fn new(
        label: impl Into<SharedString>,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            action: Rc::new(action),
        }
    }
}

/// Show the error dialog (Copy details + OK) on the window's
/// Root layer and return its dialog id. Call from a
/// window-holding context ('&mut Window' + '&mut App'), never
/// from render: a Root-less window would panic in
/// 'open_alert_dialog' (the shell close-guard precedent).
pub(crate) fn show_error_dialog(
    window: &mut Window,
    cx: &mut App,
    spec: ErrorDialogSpec,
) -> DialogId {
    log_error(&spec);
    show_error_impl(window, cx, Rc::new(spec), None)
}

/// Show the error dialog with an additional retry button
/// between Copy details and OK.
pub(crate) fn show_error_dialog_with_retry(
    window: &mut Window,
    cx: &mut App,
    spec: ErrorDialogSpec,
    retry: ErrorRetry,
) -> DialogId {
    log_error(&spec);
    show_error_impl(window, cx, Rc::new(spec), Some(Rc::new(retry)))
}

/// Show 'spec' on the app's active window (the focused window,
/// else the first open one).
///
/// Background completions and entity updates have no
/// '&mut Window', so feature code reports blocking failures
/// through this entry point instead of holding a window. When
/// the failure is raised from inside that window's own update
/// (action/render paths), the window cannot be re-entered; the
/// dialog is deferred until the update cycle ends rather than
/// being silently dropped. Windows without the kit Root
/// (test-only 'add_window_view' fixtures) have no dialog layer,
/// so the call is a no-op there - the same gate the shell
/// close-guard dialog uses.
///
/// Returns None when no window exists, when the window has no
/// Root, or when the opening was deferred.
pub(crate) fn show_error_dialog_on_active_window(
    cx: &mut App,
    spec: ErrorDialogSpec,
) -> Option<DialogId> {
    show_error_on_window_impl(cx, spec, None)
}

/// Retry variant of [`show_error_dialog_on_active_window`].
pub(crate) fn show_error_dialog_with_retry_on_active_window(
    cx: &mut App,
    spec: ErrorDialogSpec,
    retry: ErrorRetry,
) -> Option<DialogId> {
    show_error_on_window_impl(cx, spec, Some(retry))
}

fn show_error_on_window_impl(
    cx: &mut App,
    spec: ErrorDialogSpec,
    retry: Option<ErrorRetry>,
) -> Option<DialogId> {
    let spec = Rc::new(spec);
    let retry: Option<Rc<ErrorRetry>> = retry.map(Rc::new);
    if let Some(window) = dialog_window(cx) {
        let opened = window
            .update(cx, |_, window, cx| {
                if !has_kit_root(window) {
                    return None;
                }
                log_error(&spec);
                Some(show_error_impl(window, cx, spec.clone(), retry.clone()))
            })
            .ok()
            .flatten();
        if opened.is_some() {
            return opened;
        }
    }
    // No window yet (startup), or the window is mid-update (or
    // just went away): retry once at the end of the current
    // update cycle, when it can be borrowed again.
    cx.defer(move |cx| {
        let Some(window) = dialog_window(cx) else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| {
            if !has_kit_root(window) {
                return;
            }
            log_error(&spec);
            let _ = show_error_impl(window, cx, spec.clone(), retry.clone());
        });
    });
    None
}

fn dialog_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.active_window()
        .or_else(|| cx.windows().into_iter().next())
}

fn has_kit_root(window: &Window) -> bool {
    window
        .root::<gpui_kit::base::Root>()
        .flatten()
        .is_some()
}

/// Once per opening (never in the builder): the stderr record
/// legacy 'show' kept, useful in debug runs where release has
/// no console.
fn log_error(spec: &ErrorDialogSpec) {
    eprintln!("[error] {}: {}", spec.title(), spec.dialog_body());
}

fn show_error_impl(
    window: &mut Window,
    cx: &mut App,
    spec: Rc<ErrorDialogSpec>,
    retry: Option<Rc<ErrorRetry>>,
) -> DialogId {
    let spec_for_builder = spec.clone();
    let retry_for_builder = retry.clone();
    window.open_alert_dialog(cx, move |alert, _window, cx| {
        let body = spec_for_builder.dialog_body();
        let copy_text = spec_for_builder.copy_text();
        // DL-07: legacy 'rfd::MessageDialog' drew the native error
        // glyph ('.set_level(rfd::MessageLevel::Error)',
        // 'src/app/error.rs:63-67'); AlertDialog carries it in the
        // header with the theme's danger tint.
        let error_icon = div()
            .debug_selector(|| ERROR_ICON_SELECTOR.to_string())
            .child(
                Icon::new(IconName::CircleX)
                    .with_size(px(32.))
                    .text_color(cx.theme().danger),
            );
        let mut footer = DialogFooter::new()
            .child(
                div()
                    .debug_selector(|| ERROR_COPY_SELECTOR.to_string())
                    .child(
                        Clipboard::new("platform-error-copy-details")
                            .label(COPY_LABEL)
                            .value(copy_text)
                            .on_copied(|_value, window, cx| {
                                window.push_notification("Error details copied", cx);
                            }),
                    ),
            );
        if let Some(retry) = &retry_for_builder {
            let retry_click = retry.clone();
            let retry_label = retry.label.clone();
            footer = footer.child(
                Button::new("platform-error-retry")
                    .debug_selector(|| ERROR_RETRY_SELECTOR.to_string())
                    .outline()
                    .label(retry_label)
                    .on_click(move |_event: &gpui_kit::ClickEvent,
                        window: &mut Window,
                        cx: &mut App| {
                        window.close_dialog(cx);
                        (retry_click.action)(window, cx);
                    }),
            );
        }
        footer = footer.child(
            Button::new("platform-error-ok")
                .debug_selector(|| ERROR_OK_SELECTOR.to_string())
                .primary()
                .label("OK")
                .on_click(|_, window, cx| {
                    window.close_dialog(cx);
                }),
        );
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .debug_selector(|| ERROR_MESSAGE_SELECTOR.to_string())
            .child(body);
        alert
            .icon(error_icon)
            .title(spec_for_builder.title.clone())
            .width(px(480.))
            .centered()
            .close_button(false)
            .child(content)
            .footer(footer)
            .on_ok(|_event, _window, _cx| true)
            .on_cancel(|_event, _window, _cx| true)
    })
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let truncated: String = s.chars().take(max.saturating_sub(3)).collect();
    format!("{truncated}...")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, IntoElement, Render, TestAppContext, VisualTestContext,
    };

    use super::*;

    fn spec_with_long_details() -> ErrorDialogSpec {
        ErrorDialogSpec::new("Couldn't open the project", "The load failed.")
            .with_details(format!("details-{}", "x".repeat(2000)))
    }

    #[test]
    fn copy_text_joins_title_message_and_details_untruncated() {
        let spec = ErrorDialogSpec::new("Couldn't save", "Save failed.")
            .with_details("disk full at C:/book.mmtl");
        assert_eq!(
            spec.copy_text(),
            "Couldn't save\n\nSave failed.\n\ndisk full at C:/book.mmtl"
        );
        let long = spec_with_long_details();
        let copied = long.copy_text();
        assert!(copied.contains(&"x".repeat(2000)), "copy text must be whole");
        assert!(copied.starts_with("Couldn't open the project"));
    }

    #[test]
    fn blank_details_and_blank_message_never_add_sections() {
        let blank_details =
            ErrorDialogSpec::new("Title", "Message").with_details("   ");
        assert_eq!(blank_details.copy_text(), "Title\n\nMessage");
        assert_eq!(blank_details.dialog_body(), "Message");
        let blank_message = ErrorDialogSpec::new("Title", "");
        assert_eq!(blank_message.copy_text(), "Title");
        assert_eq!(blank_message.dialog_body(), "Title");
    }

    #[test]
    fn dialog_body_caps_long_details_and_points_at_copy() {
        let body = spec_with_long_details().dialog_body();
        assert!(body.starts_with("The load failed."), "got: {body}");
        assert!(!body.contains(&"x".repeat(1000)), "body must be capped");
        assert!(
            body.contains("Truncated - \"Copy details\" has the rest."),
            "got: {body}"
        );
        assert!(
            body.chars().count() <= MAX_DIALOG_CHARS + 48,
            "body too long: {}",
            body.chars().count()
        );
    }

    #[test]
    fn short_body_is_verbatim_without_truncation_note() {
        let spec = ErrorDialogSpec::new("Title", "Short message.")
            .with_details("short details");
        assert_eq!(spec.dialog_body(), "Short message.\n\nshort details");
    }

    struct HostView;

    impl Render for HostView {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> impl IntoElement {
            div().size_full().child("host")
        }
    }

    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => {
                panic!("the task has not finished; run the executor first")
            }
        }
    }

    /// Open the host in a real kit window (Root present):
    /// 'add_window_view' windows have no Root layer, so
    /// 'open_alert_dialog' panics there (shell close-dialog test
    /// precedent).
    fn open_host(cx: &mut TestAppContext) -> VisualTestContext {
        use gpui_kit::WindowOptions;
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| HostView)
            })
        });
        cx.run_until_parked();
        let (handle, _view) = ready(opening).expect("host window opens");
        VisualTestContext::from_window(handle, cx)
    }

    fn render(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
    }

    fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        use gpui_kit::{Modifiers, MouseButton};
        let center = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .center();
        vcx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    }

    #[gpui_kit::test]
    fn error_dialog_draws_copy_and_ok_and_ok_dismisses(cx: &mut TestAppContext) {
        let mut vcx = open_host(cx);
        vcx.update(|window, cx| {
            let _id = show_error_dialog(window, cx, spec_with_long_details());
        });
        cx.run_until_parked();
        render(&mut vcx);
        cx.run_until_parked();
        render(&mut vcx);

        assert!(
            vcx.debug_bounds(ERROR_MESSAGE_SELECTOR).is_some(),
            "error message body is drawn"
        );
        assert!(
            vcx.debug_bounds(ERROR_COPY_SELECTOR).is_some(),
            "Copy details control is drawn"
        );
        let body = vcx
            .debug_bounds(ERROR_MESSAGE_SELECTOR)
            .expect("error message body is drawn");
        let copy = vcx
            .debug_bounds(ERROR_COPY_SELECTOR)
            .expect("Copy details control is drawn");
        let ok = vcx
            .debug_bounds(ERROR_OK_SELECTOR)
            .expect("OK button is drawn");
        // DL-07: the legacy native error glyph is drawn in the
        // AlertDialog header, ahead of the body and at the same
        // leading edge.
        let icon = vcx
            .debug_bounds(ERROR_ICON_SELECTOR)
            .expect("error glyph is drawn");
        assert!(
            (f32::from(icon.size.width) - 32.0).abs() <= 0.5
                && (f32::from(icon.size.height) - 32.0).abs() <= 0.5,
            "the glyph keeps its 32px box: {icon:?}"
        );
        assert!(
            (icon.left() - body.left()).abs() <= px(1.),
            "the glyph sits on the body's leading edge: icon {icon:?}, body {body:?}"
        );
        assert!(
            icon.bottom() <= body.top(),
            "the glyph leads the body from the header: icon {icon:?}, body {body:?}"
        );
        // DL-01: the footer group ends on the body's trailing edge
        // (DialogFooter), not at its leading edge.
        assert!(
            body.right() - ok.right() <= gpui_kit::px(1.),
            "OK ends on the trailing edge: body {body:?}, button {ok:?}"
        );
        assert!(
            copy.left() - body.left() > body.right() - ok.right(),
            "the footer group sits at the trailing edge: body {body:?}, Copy {copy:?}"
        );

        // Copy pressed: the Clipboard component copies the full
        // text (pinned purely by the copy_text tests above) and
        // confirms; the dialog itself stays open for reading.
        click(&mut vcx, ERROR_COPY_SELECTOR);
        cx.run_until_parked();
        render(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_some(),
            "dialog stays open after Copy"
        );

        click(&mut vcx, ERROR_OK_SELECTOR);
        cx.run_until_parked();
        render(&mut vcx);
        cx.run_until_parked();
        render(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "OK dismisses the dialog"
        );
    }

    #[gpui_kit::test]
    fn error_dialog_retry_runs_once_and_dismisses(cx: &mut TestAppContext) {
        let mut vcx = open_host(cx);
        let calls = Rc::new(Cell::new(0usize));
        let calls_for_retry = calls.clone();
        vcx.update(|window, cx| {
            let _id = show_error_dialog_with_retry(
                window,
                cx,
                ErrorDialogSpec::new("Couldn't translate", "The request failed."),
                ErrorRetry::new("Try again", move |_, _| {
                    calls_for_retry.set(calls_for_retry.get() + 1);
                }),
            );
        });
        cx.run_until_parked();
        render(&mut vcx);
        cx.run_until_parked();
        render(&mut vcx);

        assert!(
            vcx.debug_bounds(ERROR_RETRY_SELECTOR).is_some(),
            "Retry button is drawn"
        );
        click(&mut vcx, ERROR_RETRY_SELECTOR);
        cx.run_until_parked();
        assert_eq!(calls.get(), 1, "retry action ran exactly once");
        render(&mut vcx);
        cx.run_until_parked();
        render(&mut vcx);
        assert!(
            vcx.debug_bounds(ERROR_OK_SELECTOR).is_none(),
            "retry dismisses the dialog"
        );
    }
}

/// Test fixture shared by feature tests that assert the error
/// service is wired (io, translation exchange, pipeline): a
/// real kit window (Root present) made active, plus the frame
/// and click helpers the dialog layer needs.
#[cfg(test)]
pub(crate) mod test_support {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, ParentElement as _, Styled as _, TestAppContext, VisualTestContext,
    };

    struct HostView;

    impl gpui_kit::Render for HostView {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div().size_full().child("host")
        }
    }

    fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
        use std::future::Future as _;
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => {
                panic!("the task has not finished; run the executor first")
            }
        }
    }

    /// Open the host in a real kit window (Root present) and
    /// make it the active window, so the error service's
    /// active-window entry point resolves it.
    pub(crate) fn open_host(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| HostView)
            })
        });
        cx.run_until_parked();
        let (handle, _view) = ready(opening).expect("host window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        vcx.update(|window, _cx| window.activate_window());
        vcx
    }

    pub(crate) fn frame(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.render_frame(cx));
    }

    /// Run pending work and draw the dialog layer twice (the
    /// Root rebuilds its overlay one frame after opening).
    pub(crate) fn render_dialog(vcx: &mut VisualTestContext) {
        vcx.run_until_parked();
        frame(vcx);
        vcx.run_until_parked();
        frame(vcx);
    }

    pub(crate) fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let center = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .center();
        vcx.simulate_mouse_down(
            center,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            center,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
    }
}
