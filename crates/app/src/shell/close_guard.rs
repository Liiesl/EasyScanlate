//! Window/tab close guard state machine and its dialogs (issue #123, plan section 3.3).
//!
//! The shell owns one 'close_pending' (here: 'ClosePending'). The platform close guard registered
//! in 'AppShell::new' ('window.on_window_should_close') returns false whenever any tab is dirty and
//! records a 'CloseRequest::Window'; per-tab closes (tab-bar X, Ctrl+W, Close Others, Close All)
//! record the matching request instead of dropping work silently. One Root-hosted dialog (the
//! Dialog primitive AlertDialog builds on, via 'window.open_dialog' - the settings-dialog
//! precedent) names the dirty tabs and offers:
//! - Save All: save every dirty target; only when all complete
//! clean does the close execute (window removal for Window, tab removal otherwise). Any failure
//! keeps the dialog open with the error inline ('ClosePhase::Failed').
//! - Close Without Saving: execute immediately;
//! 'window.remove_window()' bypasses the guard by design (guide window.md) once the user explicitly
//! chose it.
//! - Cancel: clear the pending request; the guard's false
//! already cancelled the platform close.
//!
//! This module owns the pure state ('CloseRequest', 'ClosePhase', 'ClosePending', 'AutosavePrompt')
//! and the two dialog builders; 'AppShell' (shell/mod.rs) owns the transitions, the save task, and
//! the autosave lifecycle. Builders stay cheap/idempotent (dialog guide): they read current shell
//! state on every rebuild and never spawn work.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogEntrance, DialogFooter, DialogId};
use gpui_kit::*;

use super::tab_bar::DocumentTabId;
use crate::features::project::autosave::AutosaveFound;
use crate::shell::AppShell;
use crate::shell::theme::TEXT_LABEL;

/// Debug selector wrapping the Save All button.
pub(crate) const CLOSE_SAVE_ALL_SELECTOR: &str = "shell-close-save-all";
/// Debug selector wrapping the Close Without Saving button.
pub(crate) const CLOSE_WITHOUT_SELECTOR: &str = "shell-close-without-saving";
/// Debug selector wrapping the Cancel button.
pub(crate) const CLOSE_CANCEL_SELECTOR: &str = "shell-close-cancel";
/// Debug selector wrapping the close dialog's body (footer alignment anchor).
pub(crate) const CLOSE_BODY_SELECTOR: &str = "shell-close-body";
/// Debug selector wrapping the dirty-close consequence line.
pub(crate) const CLOSE_CONSEQUENCE_SELECTOR: &str = "shell-close-consequence";
/// Debug selector prefix for one quoted tab row when several block.
const CLOSE_TAB_ROW_SELECTOR_PREFIX: &str = "shell-close-tab-row";
/// Debug selector wrapping the Load autosave button.
pub(crate) const AUTOSAVE_LOAD_SELECTOR: &str = "shell-autosave-load";
/// Debug selector wrapping the Discard autosave button.
pub(crate) const AUTOSAVE_DISCARD_SELECTOR: &str = "shell-autosave-discard";
/// Debug selector wrapping the Later (dismiss) button.
pub(crate) const AUTOSAVE_LATER_SELECTOR: &str = "shell-autosave-later";
/// Debug selector wrapping the autosave dialog's body (footer alignment anchor).
pub(crate) const AUTOSAVE_BODY_SELECTOR: &str = "shell-autosave-body";
/// Debug selector wrapping the autosave prompt's found-timestamp line.
pub(crate) const AUTOSAVE_TIMESTAMP_SELECTOR: &str = "shell-autosave-timestamp";
/// Debug selector wrapping the autosave prompt's consequence line.
pub(crate) const AUTOSAVE_CONSEQUENCE_SELECTOR: &str = "shell-autosave-consequence";

/// One blocked close: which dirty tabs block it, and what executes once they are saved or
/// discarded.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CloseRequest {
    /// Platform window close: every dirty tab blocks; on confirm the window is removed.
    Window { dirty: Vec<DocumentTabId> },
    /// One tab-bar/Ctrl+W close.
    Tab(DocumentTabId),
    /// Close Others: every dirty tab except 'keep' blocks; on confirm only 'keep' remains.
    Others {
        keep: DocumentTabId,
        dirty: Vec<DocumentTabId>,
    },
    /// Close All: every dirty tab blocks; on confirm all tabs close and Home hosts.
    All { dirty: Vec<DocumentTabId> },
}

impl CloseRequest {
    /// Dirty tabs that must be saved (or discarded) first.
    pub(crate) fn dirty_ids(&self) -> Vec<DocumentTabId> {
        match self {
            CloseRequest::Window { dirty } => dirty.clone(),
            CloseRequest::Tab(id) => vec![*id],
            CloseRequest::Others { dirty, .. } => dirty.clone(),
            CloseRequest::All { dirty } => dirty.clone(),
        }
    }

    /// First dirty target (the legacy 'pending_close' name).
    #[cfg(test)]
    pub(crate) fn first_dirty(&self) -> Option<DocumentTabId> {
        self.dirty_ids().into_iter().next()
    }

    /// Whether this request removes the whole window.
    pub(crate) fn is_window(&self) -> bool {
        matches!(self, CloseRequest::Window { .. })
    }

    /// Drop targets that no longer exist; returns false when nothing meaningful remains (the
    /// pending close clears).
    pub(crate) fn retain_existing(&mut self, existing: &[DocumentTabId]) -> bool {
        match self {
            CloseRequest::Window { dirty } | CloseRequest::All { dirty } => {
                dirty.retain(|id| existing.contains(id));
                !dirty.is_empty()
            }
            CloseRequest::Tab(id) => existing.contains(id),
            CloseRequest::Others { keep, dirty } => {
                if !existing.contains(keep) {
                    return false;
                }
                dirty.retain(|id| existing.contains(id));
                true
            }
        }
    }
}

/// Dialog lifecycle for one pending close.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClosePhase {
    /// Waiting for the user's choice.
    Confirming,
    /// Save All is running; choices are inert until it lands.
    Saving,
    /// A save failed; the dialog stays open with this inline.
    Failed(SharedString),
}

/// Shell-owned blocked-close state (plan section 3.3's 'close_pending: Option<CloseRequest>' plus
/// the snapshot the dialog names and the phase it renders).
#[derive(Debug, Clone)]
pub(crate) struct ClosePending {
    pub(crate) request: CloseRequest,
    /// (tab id, display title) per dirty target, captured when the close blocked - the dialog names
    /// these, and save failures report against them.
    pub(crate) targets: Vec<(DocumentTabId, SharedString)>,
    pub(crate) phase: ClosePhase,
}

impl ClosePending {
    pub(crate) fn new(request: CloseRequest, targets: Vec<(DocumentTabId, SharedString)>) -> Self {
        Self {
            request,
            targets,
            phase: ClosePhase::Confirming,
        }
    }

    pub(crate) fn is_saving(&self) -> bool {
        matches!(self.phase, ClosePhase::Saving)
    }
}

/// First save failure formatted for the dialog's inline error ('{title}: {error}'), or None when
/// every save succeeded.
pub(crate) fn first_save_error(failures: &[(SharedString, String)]) -> Option<String> {
    failures.first().map(|(title, error)| {
        if failures.len() > 1 {
            format!("{title}: {error} (and {} more)", failures.len() - 1)
        } else {
            format!("{title}: {error}")
        }
    })
}

/// Pending autosave-recovery prompt (shell shows the dialog when a check finds a fresher backup -
/// plan section 4.1).
#[derive(Debug, Clone)]
pub(crate) struct AutosavePrompt {
    pub(crate) tab_id: DocumentTabId,
    /// Display title of the tab the backup belongs to; the prompt asks 'Load autosave for
    /// "{title}"?' (legacy autosave.rs:73-75).
    pub(crate) title: SharedString,
    pub(crate) dir: PathBuf,
    pub(crate) saved_at_display: SharedString,
    /// Inline load-failure message; files are kept on failure (legacy parity) so the user can retry
    /// or discard.
    pub(crate) error: Option<SharedString>,
    /// A Load read is in flight; choices are inert meanwhile.
    pub(crate) loading: bool,
}

impl AutosavePrompt {
    pub(crate) fn new(tab_id: DocumentTabId, title: SharedString, found: AutosaveFound) -> Self {
        Self {
            tab_id,
            title,
            dir: found.dir,
            saved_at_display: found.saved_at_display.into(),
            error: None,
            loading: false,
        }
    }
}

/// Consequence line under the autosave timestamp (legacy autosave.rs:79-81, verbatim).
pub(crate) const AUTOSAVE_CONSEQUENCE: &str =
    "Load restores the autosaved text and inpaint layers. Discard deletes the backup.";

/// Question and found line for the autosave prompt (legacy autosave.rs:73-81): the question names
/// the tab the backup belongs to, followed by the found timestamp; the load/discard consequence
/// line follows in the body.
pub(crate) fn autosave_dialog_copy(prompt: &AutosavePrompt) -> (String, String) {
    (
        format!("Load autosave for \"{}\"?", prompt.title),
        format!(
            "Unsaved changes from {} were found.",
            prompt.saved_at_display
        ),
    )
}

/// Consequence line under the dirty-close question (legacy confirm_close.rs:77-79, verbatim).
pub(crate) const CLOSE_CONSEQUENCE: &str = "Your changes will be lost if you don't save them.";

/// Debug selector for the Nth per-tab row in the close dialog's listing.
pub(crate) fn close_tab_row_selector(index: usize) -> String {
    format!("{CLOSE_TAB_ROW_SELECTOR_PREFIX}-{index}")
}

/// Title and per-tab rows for the dirty-close dialog (legacy confirm_close.rs:74-79): one quoted
/// tab name in the question when exactly one target blocks the close, a count plus one quoted row
/// per tab when several do. The consequence line goes under both.
pub(crate) fn close_dialog_copy(pending: &ClosePending) -> (String, Vec<String>) {
    if pending.targets.len() == 1 {
        let name = pending
            .targets
            .first()
            .map(|(_, title)| title.as_ref())
            .unwrap_or_default();
        (format!("Save changes to \"{name}\"?"), Vec::new())
    } else {
        let rows = pending
            .targets
            .iter()
            .map(|(_, title)| format!("\"{title}\""))
            .collect();
        (
            format!("Save changes to {} tabs?", pending.targets.len()),
            rows,
        )
    }
}

fn pending_of(shell: &Entity<AppShell>, cx: &App) -> Option<ClosePending> {
    shell.read(cx).close_pending().cloned()
}

/// Open the dirty-close confirm dialog on the window's Root layer. The builder re-reads shell state
/// on every rebuild (titles, phase, inline error) so a failed Save All updates the copy in place;
/// buttons dispatch back to the shell entity, which owns every transition.
pub(crate) fn show_close_dialog(
    window: &mut Window,
    cx: &mut App,
    shell: Entity<AppShell>,
) -> DialogId {
    let shell_for_builder = shell.clone();
    let shell_for_ok = shell.clone();
    let shell_for_cancel = shell.clone();
    window.open_dialog(cx, move |dlg, _window, cx| {
        let pending = pending_of(&shell_for_builder, cx);
        let (title, rows, saving, error) = match &pending {
            Some(p) => {
                let (title, rows) = close_dialog_copy(p);
                let error = match &p.phase {
                    ClosePhase::Failed(msg) => Some(msg.clone()),
                    _ => None,
                };
                (title, rows, p.is_saving(), error)
            }
            None => (String::new(), Vec::new(), false, None),
        };
        let save_label = if saving { "Saving..." } else { "Save All" };
        let shell_save = shell_for_builder.clone();
        let shell_discard = shell_for_builder.clone();
        let shell_cancel = shell_for_builder.clone();
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .debug_selector(|| CLOSE_BODY_SELECTOR.to_string())
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .debug_selector(move || close_tab_row_selector(index))
                    .child(row)
            }))
            .child(
                div()
                    .debug_selector(|| CLOSE_CONSEQUENCE_SELECTOR.to_string())
                    .child(CLOSE_CONSEQUENCE.to_string()),
            );
        if let Some(error) = error {
            content = content.child(format!("Save failed: {error}"));
        }
        let for_ok = shell_for_ok.clone();
        let for_cancel = shell_for_cancel.clone();
        dlg.entrance(DialogEntrance::Fade)
            .title(title)
            .w(px(440.))
            .centered()
            // Iced routes a press on the dim layer to TabCloseCancel
            // (confirm_close.rs:143-161); choices stay inert while
            // Save All runs, so the backdrop does too.
            .overlay_closable(!saving)
            .close_button(false)
            .child(content)
            .footer({
                let s1 = shell_save.clone();
                let on_save =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        s1.downgrade().update(cx, |shell, cx| {
                            shell.confirm_save_all(cx);
                        });
                    };
                let s2 = shell_discard.clone();
                let on_discard =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        s2.downgrade().update(cx, |shell, cx| {
                            shell.confirm_close_without_saving(cx);
                        });
                    };
                let s3 = shell_cancel.clone();
                let on_cancel_btn =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        s3.downgrade().update(cx, |shell, cx| {
                            shell.cancel_close(cx);
                        });
                        // cancel_close clears the pending request;
                        // the render-top pass closes the dialog by
                        // id, so there is nothing to do here.
                    };
                DialogFooter::new()
                    .child(
                        Button::new("shell-close-cancel")
                            .debug_selector(|| CLOSE_CANCEL_SELECTOR.to_string())
                            .outline()
                            .label("Cancel")
                            .on_click(on_cancel_btn),
                    )
                    .child(
                        Button::new("shell-close-without-saving")
                            .debug_selector(|| CLOSE_WITHOUT_SELECTOR.to_string())
                            .danger()
                            .label("Close Without Saving")
                            .on_click(on_discard),
                    )
                    .child(
                        Button::new("shell-close-save-all")
                            .debug_selector(|| CLOSE_SAVE_ALL_SELECTOR.to_string())
                            .primary()
                            .label(save_label)
                            .on_click(on_save),
                    )
            })
            .on_ok(move |_event, _window, cx| {
                for_ok.downgrade().update(cx, |shell, cx| {
                    shell.confirm_save_all(cx);
                });
                false
            })
            .on_cancel(move |_event, _window, cx| {
                for_cancel.downgrade().update(cx, |shell, cx| {
                    shell.cancel_close(cx);
                });
                true
            })
    })
}

/// Open the autosave-recovery prompt on the window's Root layer. Load merges the backup (dirty,
/// files kept until the next manual save); Discard deletes it; Later/Escape/overlay dismisses
/// without deleting (legacy parity).
pub(crate) fn show_autosave_dialog(
    window: &mut Window,
    cx: &mut App,
    shell: Entity<AppShell>,
) -> DialogId {
    let shell_for_builder = shell.clone();
    let shell_for_ok = shell.clone();
    let shell_for_cancel = shell.clone();
    window.open_dialog(cx, move |dlg, _window, cx| {
        let prompt = shell_for_builder.read(cx).autosave_prompt().cloned();
        let (title, found_line, error, loading) = match &prompt {
            Some(p) => {
                let (title, found_line) = autosave_dialog_copy(p);
                (title, found_line, p.error.clone(), p.loading)
            }
            None => (String::new(), String::new(), None, false),
        };
        let load_label = if loading {
            "Loading..."
        } else {
            "Load autosave"
        };
        let muted = cx.theme().muted_foreground;
        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .debug_selector(|| AUTOSAVE_BODY_SELECTOR.to_string())
            .child(
                div()
                    .debug_selector(|| AUTOSAVE_TIMESTAMP_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(found_line),
            )
            .child(
                div()
                    .debug_selector(|| AUTOSAVE_CONSEQUENCE_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child(AUTOSAVE_CONSEQUENCE),
            );
        if let Some(error) = error {
            content = content.child(format!("Couldn't restore the autosave: {error}"));
        }
        let shell_load = shell_for_builder.clone();
        let shell_discard = shell_for_builder.clone();
        let shell_later = shell_for_builder.clone();
        let for_ok = shell_for_ok.clone();
        let for_cancel = shell_for_cancel.clone();
        dlg.entrance(DialogEntrance::Fade)
            .title(title)
            .w(px(440.))
            .centered()
            .overlay_closable(true)
            .close_button(false)
            .child(content)
            .footer({
                let s1 = shell_load.clone();
                let on_load =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        s1.downgrade().update(cx, |shell, cx| {
                            shell.load_autosave(cx);
                        });
                    };
                let s2 = shell_discard.clone();
                let on_discard =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        s2.downgrade().update(cx, |shell, cx| {
                            shell.discard_autosave(cx);
                        });
                    };
                let s3 = shell_later.clone();
                let on_later =
                    move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                        let _ = s3.downgrade().update(cx, |shell, cx| {
                            shell.dismiss_autosave_prompt(cx);
                        });
                    };
                DialogFooter::new()
                    .child(
                        Button::new("shell-autosave-later")
                            .debug_selector(|| AUTOSAVE_LATER_SELECTOR.to_string())
                            .outline()
                            .label("Later")
                            .on_click(on_later),
                    )
                    .child(
                        Button::new("shell-autosave-discard")
                            .debug_selector(|| AUTOSAVE_DISCARD_SELECTOR.to_string())
                            .danger()
                            .label("Discard")
                            .on_click(on_discard),
                    )
                    .child(
                        Button::new("shell-autosave-load")
                            .debug_selector(|| AUTOSAVE_LOAD_SELECTOR.to_string())
                            .primary()
                            .label(load_label)
                            .on_click(on_load),
                    )
            })
            .on_ok(move |_event, _window, cx| {
                for_ok.downgrade().update(cx, |shell, cx| {
                    shell.load_autosave(cx);
                });
                false
            })
            .on_cancel(move |_event, _window, cx| {
                for_cancel.downgrade().update(cx, |shell, cx| {
                    shell.dismiss_autosave_prompt(cx);
                });
                true
            })
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::SharedString;

    use super::{
        AUTOSAVE_CONSEQUENCE, AutosavePrompt, CLOSE_CONSEQUENCE, ClosePending, ClosePhase,
        CloseRequest, autosave_dialog_copy, close_dialog_copy, first_save_error,
    };
    use crate::features::project::autosave::AutosaveFound;
    use crate::shell::tab_bar::DocumentTabId;

    #[test]
    fn dirty_ids_cover_every_request_shape() {
        assert_eq!(
            CloseRequest::Window {
                dirty: vec![DocumentTabId(1), DocumentTabId(2)]
            }
            .dirty_ids(),
            vec![DocumentTabId(1), DocumentTabId(2)]
        );
        assert_eq!(
            CloseRequest::Tab(DocumentTabId(3)).dirty_ids(),
            vec![DocumentTabId(3)]
        );
        assert_eq!(
            CloseRequest::Others {
                keep: DocumentTabId(9),
                dirty: vec![DocumentTabId(1)]
            }
            .dirty_ids(),
            vec![DocumentTabId(1)]
        );
        assert_eq!(
            CloseRequest::All {
                dirty: vec![DocumentTabId(4)]
            }
            .first_dirty(),
            Some(DocumentTabId(4))
        );
        assert!(CloseRequest::Window { dirty: vec![] }.is_window());
        assert!(!CloseRequest::Tab(DocumentTabId(1)).is_window());
    }

    #[test]
    fn retain_existing_drops_gone_targets_and_clears_empty() {
        let existing = vec![DocumentTabId(1), DocumentTabId(3)];
        let mut window = CloseRequest::Window {
            dirty: vec![DocumentTabId(1), DocumentTabId(2)],
        };
        assert!(window.retain_existing(&existing));
        assert_eq!(window.dirty_ids(), vec![DocumentTabId(1)]);

        let mut tab = CloseRequest::Tab(DocumentTabId(2));
        assert!(!tab.retain_existing(&existing), "gone tab clears");

        let mut others = CloseRequest::Others {
            keep: DocumentTabId(3),
            dirty: vec![DocumentTabId(2)],
        };
        assert!(others.retain_existing(&existing));
        assert!(others.dirty_ids().is_empty());

        let mut gone_keep = CloseRequest::Others {
            keep: DocumentTabId(9),
            dirty: vec![DocumentTabId(1)],
        };
        assert!(!gone_keep.retain_existing(&existing));
    }

    #[test]
    fn close_dialog_copy_quotes_a_single_tab_and_lists_several() {
        let single = ClosePending::new(
            CloseRequest::Tab(DocumentTabId(1)),
            vec![(DocumentTabId(1), SharedString::from("chapter"))],
        );
        let (title, rows) = close_dialog_copy(&single);
        assert_eq!(title, "Save changes to \"chapter\"?");
        assert!(rows.is_empty(), "one tab is named by the title alone");
        assert_eq!(
            CLOSE_CONSEQUENCE,
            "Your changes will be lost if you don't save them."
        );

        let multi = ClosePending::new(
            CloseRequest::All {
                dirty: vec![DocumentTabId(1), DocumentTabId(2)],
            },
            vec![
                (DocumentTabId(1), SharedString::from("one")),
                (DocumentTabId(2), SharedString::from("two")),
            ],
        );
        let (title, rows) = close_dialog_copy(&multi);
        assert_eq!(title, "Save changes to 2 tabs?");
        assert_eq!(rows, vec![String::from("\"one\""), String::from("\"two\"")]);
    }

    #[test]
    fn autosave_dialog_copy_names_the_tab_and_keeps_the_consequence() {
        let prompt = AutosavePrompt::new(
            DocumentTabId(1),
            SharedString::from("chapter"),
            AutosaveFound {
                dir: PathBuf::from("autosave"),
                saved_at_display: "2024-01-01 00:00:00 UTC".to_string(),
            },
        );
        let (title, found_line) = autosave_dialog_copy(&prompt);
        assert_eq!(title, "Load autosave for \"chapter\"?");
        assert_eq!(
            found_line,
            "Unsaved changes from 2024-01-01 00:00:00 UTC were found."
        );
        assert_eq!(
            AUTOSAVE_CONSEQUENCE,
            "Load restores the autosaved text and inpaint layers. Discard deletes the backup."
        );
    }

    #[test]
    fn pending_starts_confirming_and_first_error_names_the_tab() {
        let pending = ClosePending::new(
            CloseRequest::Tab(DocumentTabId(1)),
            vec![(DocumentTabId(1), SharedString::from("chapter"))],
        );
        assert_eq!(pending.phase, ClosePhase::Confirming);
        assert!(!pending.is_saving());

        assert_eq!(first_save_error(&[]), None);
        let failures = vec![(SharedString::from("chapter"), "disk full".to_string())];
        assert_eq!(
            first_save_error(&failures).as_deref(),
            Some("chapter: disk full")
        );
        let two = vec![
            (SharedString::from("a"), "e1".to_string()),
            (SharedString::from("b"), "e2".to_string()),
        ];
        assert_eq!(
            first_save_error(&two).as_deref(),
            Some("a: e1 (and 1 more)")
        );
    }
}
