//! Update-available popup dialog (issue #158, plan sections
//! 4.1/11.3; guide: component/dialog.md, component/progress.md,
//! component/root.md).
//!
//! One Root-hosted dialog (window.open_dialog on the window's
//! Root layer - the shell never renders overlay layers itself)
//! shows the pending update from the shell-owned UpdateFlow
//! (platform/updater.rs): version line, release notes, and the
//! phase actions Download / Cancel / Later / Restart and
//! Update / Retry, mirroring the legacy blocking popup
//! (ui/src/dialog/update.rs) without its screenshot-blur
//! backdrop (ADR-0001 D1: Root's themed scrim replaces it).
//!
//! Ownership follows the close-guard precedent
//! (shell/close_guard.rs): this module owns the dialog builder
//! and the pure popup gate; AppShell owns the transitions and
//! opens/closes the dialog by id from its render-top pass
//! (process_dialogs). The builder is cheap and idempotent: it
//! re-reads flow state on every rebuild and never spawns work;
//! buttons dispatch back to the flow entity, which owns every
//! task. Later hides the popup and keeps the update offered
//! (legacy parity); during a download Later also keeps the
//! download running in the background, while Cancel stops
//! observing it and returns to Available for retry.
//!
//! Precedence (legacy update_popup should_show parity): the
//! popup never covers onboarding, a pending close confirm, an
//! autosave prompt, the Settings dialog (Manage Models and
//! Connect nest above it), the New Project dialog, the active
//! project's loading splash, or an in-flight export - those
//! win - and it opens only once per request (the shell tracks
//! the dialog id). A popup that arrives while one of them is up
//! waits in the flow and opens once the surface clears.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::*;

use crate::platform::updater::{
    FailurePhase, UpdateDescriptor, UpdateFlow, UpdateMachine, UpdatePhase,
};
use crate::shell::theme::TEXT_LABEL;

/// Debug selector wrapping the Download button.
pub(crate) const UPDATE_DOWNLOAD_SELECTOR: &str = "shell-update-download";
/// Debug selector wrapping the Restart and Update button.
pub(crate) const UPDATE_APPLY_SELECTOR: &str = "shell-update-apply";
/// Debug selector wrapping the Later button.
pub(crate) const UPDATE_LATER_SELECTOR: &str = "shell-update-later";
/// Debug selector wrapping the Cancel (download) button.
pub(crate) const UPDATE_CANCEL_SELECTOR: &str = "shell-update-cancel";
/// Debug selector wrapping the Retry button.
pub(crate) const UPDATE_RETRY_SELECTOR: &str = "shell-update-retry";
/// Debug selector wrapping the update dialog's body (footer alignment anchor).
pub(crate) const UPDATE_BODY_SELECTOR: &str = "shell-update-body";
/// Debug selector wrapping the release-notes well.
pub(crate) const UPDATE_NOTES_SELECTOR: &str = "shell-update-notes";
/// Debug selector wrapping the Velopack footnote (Available phase).
pub(crate) const UPDATE_FOOTNOTE_SELECTOR: &str = "shell-update-footnote";

/// Popup card size (legacy update.rs UPDATE_W/UPDATE_H).
const UPDATE_W: f32 = 480.0;
const UPDATE_H: f32 = 320.0;
/// Release-notes well height (legacy update.rs short_notes cap).
const NOTES_WELL_H: f32 = 72.0;
/// Notes are cut so the fixed card keeps its shape (legacy 800
/// bytes on a char boundary; this port counts characters).
const NOTES_MAX_CHARS: usize = 800;

/// Clamp release notes for the fixed card: trim, cut at the cap on
/// a character boundary, drop trailing whitespace, add an ellipsis
/// (legacy update.rs short_notes).
fn short_notes(notes: &str) -> String {
    let trimmed = notes.trim();
    if trimmed.chars().count() <= NOTES_MAX_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(NOTES_MAX_CHARS).collect();
    while out.ends_with(char::is_whitespace) {
        out.pop();
    }
    out.push('\u{2026}');
    out
}

/// Higher-precedence surfaces the popup must never stack over
/// (legacy `update_popup::should_show`): a pending close confirm,
/// an autosave prompt, incomplete onboarding, the Settings dialog
/// (Manage Models and Connect are nested above it), the New Project
/// dialog, or the active editor's loading/export overlays.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct UpdatePopupBlockers {
    pub(crate) close_pending: bool,
    pub(crate) autosave_prompt: bool,
    pub(crate) onboarding_completed: bool,
    pub(crate) settings_open: bool,
    pub(crate) new_project_open: bool,
    pub(crate) loading: bool,
    pub(crate) exporting: bool,
}

impl UpdatePopupBlockers {
    /// Whether any higher-precedence surface is up.
    pub(crate) fn is_suppressed(&self) -> bool {
        self.close_pending
            || self.autosave_prompt
            || !self.onboarding_completed
            || self.settings_open
            || self.new_project_open
            || self.loading
            || self.exporting
    }
}

/// Pure popup gate (legacy should_show precedence): the flow
/// requested the popup, no higher-precedence surface is up, and
/// the dialog is not already open.
pub(crate) fn update_popup_should_open(
    popup_requested: bool,
    blockers: UpdatePopupBlockers,
    dialog_open: bool,
) -> bool {
    popup_requested && !blockers.is_suppressed() && !dialog_open
}

/// Snapshot of the flow fields the dialog renders, cloned out
/// of the entity read so the builder holds no borrow.
struct FlowSnapshot {
    phase: UpdatePhase,
    descriptor: Option<UpdateDescriptor>,
    current_version: SharedString,
    enabled: bool,
}

fn snapshot_of(flow: &Entity<UpdateFlow>, cx: &App) -> FlowSnapshot {
    let flow = flow.read(cx);
    FlowSnapshot {
        phase: flow.phase().clone(),
        descriptor: flow.descriptor().cloned(),
        current_version: flow.current_version().clone(),
        enabled: flow.is_enabled(),
    }
}

/// Version line (legacy popup subtitle parity).
fn version_line(current: &str, descriptor: Option<&UpdateDescriptor>) -> String {
    let available = descriptor.map(|d| d.version.as_str()).unwrap_or_default();
    if available.is_empty() {
        return "A new version is ready to download.".to_string();
    }
    if current.is_empty() {
        format!("v{available} is ready to download.")
    } else {
        format!("v{current} \u{2192} v{available} is ready to download.")
    }
}

/// The footer's primary action for a phase (Enter key via
/// on_ok and the primary button share it): download when
/// available, apply when ready, retry after a failure.
fn primary_action(flow: &Entity<UpdateFlow>, phase: &UpdatePhase, cx: &mut App) {
    let flow = flow.clone();
    let _ = flow.downgrade().update(cx, |flow, cx| match phase {
        UpdatePhase::Available => {
            flow.start_download(cx);
        }
        UpdatePhase::ReadyToRestart => {
            flow.start_apply(cx);
        }
        UpdatePhase::Failed {
            phase: FailurePhase::Download,
            ..
        } => {
            flow.start_download(cx);
        }
        UpdatePhase::Failed {
            phase: FailurePhase::Apply,
            ..
        } => {
            flow.start_apply(cx);
        }
        UpdatePhase::Failed {
            phase: FailurePhase::Check,
            ..
        } => {
            flow.start_check(cx);
        }
        _ => {}
    });
}

/// Open the update popup on the window's Root layer. The
/// builder re-reads flow state on every rebuild (progress,
/// ready, failure copy update in place); the shell closes the
/// dialog by id when the flow stops requesting it.
pub(crate) fn show_update_dialog(
    window: &mut Window,
    cx: &mut App,
    flow: Entity<UpdateFlow>,
) -> DialogId {
    let flow_for_builder = flow.clone();
    let flow_for_ok = flow.clone();
    let flow_for_cancel = flow.clone();
    window.open_dialog(cx, move |dlg, _window, cx| {
        let snap = snapshot_of(&flow_for_builder, cx);
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let accent = cx.theme().primary;

        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .debug_selector(|| UPDATE_BODY_SELECTOR.to_string())
            .child(version_line(&snap.current_version, snap.descriptor.as_ref()));
        if let Some(notes) = snap.descriptor.as_ref().and_then(|d| d.notes.as_ref()) {
            let body = short_notes(notes);
            if !body.is_empty() {
                content = content.child(
                    div()
                        .debug_selector(|| UPDATE_NOTES_SELECTOR.to_string())
                        .w_full()
                        .h(px(NOTES_WELL_H))
                        .p(px(6.))
                        .rounded(px(6.))
                        .bg(crate::shell::theme::notes_well_bg())
                        .overflow_y_scrollbar()
                        .text_size(TEXT_LABEL)
                        .text_color(muted)
                        .child(body),
                );
            }
        }
        match &snap.phase {
            UpdatePhase::Downloading { progress } => {
                content = content
                    .child(
                        div()
                            .text_color(accent)
                            .child(UpdateMachine::status_text_for(&snap.phase, snap.enabled)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div().flex_1().child(
                                    Progress::new("shell-update-progress").value(*progress as f32),
                                ),
                            )
                            .child(
                                div()
                                    .w(px(42.))
                                    .text_size(TEXT_LABEL)
                                    .text_color(muted)
                                    .child(format!("{progress}%")),
                            ),
                    );
            }
            UpdatePhase::Failed { .. } => {
                content = content.child(
                    div()
                        .text_size(TEXT_LABEL)
                        .text_color(danger)
                        .child(UpdateMachine::status_text_for(&snap.phase, snap.enabled)),
                );
            }
            UpdatePhase::ReadyToRestart | UpdatePhase::Restarting => {
                content = content.child(
                    div()
                        .text_color(accent)
                        .child(UpdateMachine::status_text_for(&snap.phase, snap.enabled)),
                );
            }
            UpdatePhase::Checking => {
                content = content.child(UpdateMachine::status_text_for(&snap.phase, snap.enabled));
            }
            _ => {}
        }
        if matches!(snap.phase, UpdatePhase::Available) {
            content = content.child(
                div()
                    .debug_selector(|| UPDATE_FOOTNOTE_SELECTOR.to_string())
                    .text_size(TEXT_LABEL)
                    .text_color(muted)
                    .child("Downloaded via Velopack from GitHub releases (per-user, no admin)."),
            );
        }

        let flow_later = flow_for_builder.clone();
        let flow_primary = flow_for_builder.clone();
        let flow_cancel_download = flow_for_builder.clone();
        let primary_phase = snap.phase.clone();
        let footer = {
            let later_flow = flow_later.clone();
            let on_later = move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                let _ = later_flow
                    .downgrade()
                    .update(cx, |flow, cx| flow.dismiss_popup(cx));
            };
            let restarting = matches!(snap.phase, UpdatePhase::Restarting);
            let later = Button::new("shell-update-later")
                .debug_selector(|| UPDATE_LATER_SELECTOR.to_string())
                .label("Later")
                .disabled(restarting)
                .on_click(on_later);
            // Iced draws each phase's action first and "Later"
            // second, both as neutral panel buttons
            // (ui/src/dialog/update.rs:89-98,134-145;
            // ui/src/panel/mod.rs:26-52; DL-10).
            let mut footer = DialogFooter::new();
            match &snap.phase {
                UpdatePhase::Available => {
                    let on_download =
                        move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                            let _ = flow_primary
                                .downgrade()
                                .update(cx, |flow, cx| {
                                    flow.start_download(cx);
                                });
                        };
                    footer = footer.child(
                        Button::new("shell-update-download")
                            .debug_selector(|| UPDATE_DOWNLOAD_SELECTOR.to_string())
                            .label("Download")
                            .on_click(on_download),
                    );
                }
                UpdatePhase::Downloading { .. } => {
                    let on_cancel =
                        move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                            let _ = flow_cancel_download
                                .downgrade()
                                .update(cx, |flow, cx| {
                                    flow.cancel_download(cx);
                                });
                        };
                    footer = footer.child(
                        Button::new("shell-update-cancel")
                            .debug_selector(|| UPDATE_CANCEL_SELECTOR.to_string())
                            .outline()
                            .label("Cancel")
                            .on_click(on_cancel),
                    );
                }
                UpdatePhase::ReadyToRestart => {
                    let on_apply =
                        move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                            let _ = flow_primary
                                .downgrade()
                                .update(cx, |flow, cx| {
                                    flow.start_apply(cx);
                                });
                        };
                    footer = footer.child(
                        Button::new("shell-update-apply")
                            .debug_selector(|| UPDATE_APPLY_SELECTOR.to_string())
                            .label("Restart & Update")
                            .on_click(on_apply),
                    );
                }
                UpdatePhase::Failed { phase, .. } => {
                    let label = match phase {
                        FailurePhase::Check => "Check again",
                        FailurePhase::Download => "Retry download",
                        FailurePhase::Apply => "Restart & Update",
                    };
                    let on_retry_flow = flow_primary.clone();
                    let retry_phase = snap.phase.clone();
                    let on_retry =
                        move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut App| {
                            primary_action(&on_retry_flow, &retry_phase, cx);
                        };
                    footer = footer.child(
                        Button::new("shell-update-retry")
                            .debug_selector(|| UPDATE_RETRY_SELECTOR.to_string())
                            .label(label)
                            .on_click(on_retry),
                    );
                }
                _ => {}
            }
            footer.child(later)
        };

        let for_ok = flow_for_ok.clone();
        let ok_phase = primary_phase.clone();
        let for_cancel = flow_for_cancel.clone();
        dlg.title("Update available")
            .w(px(UPDATE_W))
            .h(px(UPDATE_H))
            .centered()
            // Blocking (legacy parity): Iced's popup is `opaque` with
            // no backdrop press handler (update_popup.rs:36-47), so a
            // press on the dim layer never dismisses it; Later and
            // Escape stay explicit.
            .overlay_closable(false)
            .close_button(false)
            .child(content)
            .footer(footer)
            .on_ok(move |_event, _window, cx| {
                primary_action(&for_ok, &ok_phase, cx);
                // Stay open: the shell closes by id when the
                // flow stops requesting the popup (Later), and
                // the phase copy (ready/failed) updates in place.
                false
            })
            .on_cancel(move |_event, _window, cx| {
                let _ = for_cancel
                    .downgrade()
                    .update(cx, |flow, cx| flow.dismiss_popup(cx));
                true
            })
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::AppContext as _;
    use gpui_kit::ParentElement as _;
    use gpui_kit::TestAppContext;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::test::TestWindowExt as _;

    use crate::platform::updater::{UpdateDescriptor, UpdateFlow};
    use crate::shell::services::UpdaterHandle;

    use super::{
        NOTES_MAX_CHARS, UPDATE_APPLY_SELECTOR, UPDATE_BODY_SELECTOR, UPDATE_CANCEL_SELECTOR,
        UPDATE_DOWNLOAD_SELECTOR, UPDATE_FOOTNOTE_SELECTOR, UPDATE_LATER_SELECTOR,
        UPDATE_NOTES_SELECTOR, UpdatePopupBlockers, short_notes, show_update_dialog,
        update_popup_should_open, version_line,
    };

    struct Harness {
        flow: gpui_kit::Entity<UpdateFlow>,
    }

    impl gpui_kit::Render for Harness {
        fn render(
            &mut self,
            _window: &mut gpui_kit::Window,
            _cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div().child("harness")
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

    fn click(
        vcx: &mut gpui_kit::VisualTestContext,
        cx: &mut TestAppContext,
        selector: &'static str,
    ) {
        use gpui_kit::{Modifiers, MouseButton};
        let bounds = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} must be drawn"));
        vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }

    /// Topmost non-transparent fill painted exactly over `bounds`.
    /// Kit buttons paint their variant background on the root quad,
    /// and painted quads stay unclipped in scaled pixels, so a
    /// dialog choice's fill can be asserted without rasterizing
    /// the frame. The dialog scrim spans the window and never
    /// matches an individual button's bounds.
    fn painted_button_fill(
        vcx: &mut gpui_kit::VisualTestContext,
        bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    ) -> gpui_kit::Background {
        vcx.update(|window, _cx| {
            let scaled = bounds.scale(window.scale_factor());
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == scaled && !quad.background.is_transparent())
                .max_by_key(|quad| quad.order)
                .map(|quad| quad.background)
                .unwrap_or_else(|| panic!("a button fill is painted at {bounds:?}"))
        })
    }

    #[test]
    fn popup_gate_follows_precedence() {
        // Requested, nothing pending, onboarding done, closed:
        // the only opening combination.
        let clear = UpdatePopupBlockers {
            onboarding_completed: true,
            ..UpdatePopupBlockers::default()
        };
        assert!(update_popup_should_open(true, clear, false));
        assert!(!update_popup_should_open(false, clear, false));
        assert!(!update_popup_should_open(true, clear, true));
        // Onboarding incomplete suppresses on its own.
        assert!(!update_popup_should_open(
            true,
            UpdatePopupBlockers::default(),
            false
        ));

        // Every higher-precedence surface suppresses the popup on
        // its own (legacy update_popup::should_show): close
        // confirm, autosave prompt, Settings (Manage Models and
        // Connect nest above it), New Project, loading, export.
        let blockers: [(&str, UpdatePopupBlockers); 6] = [
            (
                "close confirm",
                UpdatePopupBlockers {
                    close_pending: true,
                    ..clear
                },
            ),
            (
                "autosave prompt",
                UpdatePopupBlockers {
                    autosave_prompt: true,
                    ..clear
                },
            ),
            (
                "Settings",
                UpdatePopupBlockers {
                    settings_open: true,
                    ..clear
                },
            ),
            (
                "New Project",
                UpdatePopupBlockers {
                    new_project_open: true,
                    ..clear
                },
            ),
            (
                "loading project",
                UpdatePopupBlockers {
                    loading: true,
                    ..clear
                },
            ),
            (
                "export",
                UpdatePopupBlockers {
                    exporting: true,
                    ..clear
                },
            ),
        ];
        for (surface, blocked) in blockers {
            assert!(
                !update_popup_should_open(true, blocked, false),
                "{surface} must suppress the update popup"
            );
        }
    }

    #[test]
    fn version_line_matches_legacy_subtitle() {
        let descriptor = UpdateDescriptor {
            version: "1.2.0".to_string(),
            notes: None,
        };
        assert_eq!(
            version_line("1.1.0", Some(&descriptor)),
            "v1.1.0 \u{2192} v1.2.0 is ready to download."
        );
        assert_eq!(
            version_line("", Some(&descriptor)),
            "v1.2.0 is ready to download."
        );
        assert_eq!(version_line("1.1.0", None), "A new version is ready to download.");
    }

    #[test]
    fn short_notes_clamps_notes_and_keeps_char_boundaries() {
        assert_eq!(short_notes("  Bug fixes\n"), "Bug fixes");
        let exact = "a".repeat(NOTES_MAX_CHARS);
        assert_eq!(short_notes(&exact), exact);
        let over = format!("{}  tail", "a".repeat(NOTES_MAX_CHARS + 20));
        let cut = short_notes(&over);
        assert_eq!(cut.chars().count(), NOTES_MAX_CHARS + 1);
        assert!(cut.ends_with('\u{2026}'));
        let wide = format!("{}  tail", "\u{6f22}".repeat(NOTES_MAX_CHARS + 20));
        let wide_cut = short_notes(&wide);
        assert_eq!(wide_cut.chars().count(), NOTES_MAX_CHARS + 1);
        assert!(wide_cut.ends_with('\u{2026}'));
    }

    #[gpui_kit::test]
    fn download_cancel_later_buttons_drive_the_flow(cx: &mut TestAppContext) {
        use gpui_kit::{VisualTestContext, WindowOptions};

        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_window, cx| {
                let flow = cx.new(|_| UpdateFlow::new(UpdaterHandle::new()));
                flow.update(cx, |flow, _cx| {
                    flow.seed_available_for_test(UpdateDescriptor {
                        version: "1.2.0".to_string(),
                        notes: Some("Bug fixes".to_string()),
                    });
                });
                cx.new(|_| Harness { flow })
            })
        });
        cx.run_until_parked();
        let (handle, harness) = ready(opening).expect("harness window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let flow = harness.read_with(cx, |harness, _cx| harness.flow.clone());

        vcx.update(|window, cx|window.render_frame(cx));
        vcx.update(|window, cx| {
            show_update_dialog(window, cx, flow.clone());
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        // Settle the dialog entrance so the painted bounds and fills
        // are at rest before reading them.
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let body = vcx
            .debug_bounds(UPDATE_BODY_SELECTOR)
            .expect("dialog body drawn");
        let download = vcx
            .debug_bounds(UPDATE_DOWNLOAD_SELECTOR)
            .expect("Download drawn");
        let later = vcx
            .debug_bounds(UPDATE_LATER_SELECTOR)
            .expect("Later drawn");
        // DL-10: Iced's Available row is [Download] [Later] with both
        // as neutral panel buttons (update.rs:134-145); DL-01 keeps
        // the pair on the footer's trailing edge.
        assert!(
            download.left() < later.left(),
            "Download leads Later: Download {download:?}, Later {later:?}"
        );
        assert!(
            body.right() - later.right() <= gpui_kit::px(1.),
            "Later closes the footer at the trailing edge: body {body:?}, Later {later:?}"
        );
        let neutral_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button.into());
        let primary_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button_primary.into());
        assert_eq!(
            painted_button_fill(&mut vcx, download),
            neutral_fill,
            "Download keeps Iced's neutral panel fill"
        );
        assert_eq!(
            painted_button_fill(&mut vcx, later),
            neutral_fill,
            "Later keeps Iced's neutral panel fill"
        );
        assert_ne!(
            neutral_fill, primary_fill,
            "the neutral and primary fills are distinct"
        );
        let surface = vcx.debug_bounds("dialog-0").expect("dialog surface drawn");
        assert!(
            (surface.size.width - gpui_kit::px(super::UPDATE_W)).abs() <= gpui_kit::px(1.),
            "update card keeps the fixed 480px width: {surface:?}"
        );
        assert!(
            (surface.size.height - gpui_kit::px(super::UPDATE_H)).abs() <= gpui_kit::px(1.),
            "update card keeps the fixed 320px height: {surface:?}"
        );
        let notes = vcx
            .debug_bounds(UPDATE_NOTES_SELECTOR)
            .expect("release-notes well drawn");
        assert!(
            (notes.size.height - gpui_kit::px(super::NOTES_WELL_H)).abs() <= gpui_kit::px(1.),
            "notes well keeps the fixed 72px height: {notes:?}"
        );
        assert!(
            vcx.debug_bounds(UPDATE_FOOTNOTE_SELECTOR).is_some(),
            "Velopack footnote drawn while available"
        );

        // Download (test path: no producer) enters Downloading.
        click(&mut vcx, cx, UPDATE_DOWNLOAD_SELECTOR);
        assert!(
            flow.read_with(cx, |flow, _cx| flow.phase().is_downloading()),
            "test download in flight"
        );
        assert!(
            vcx.debug_bounds(UPDATE_FOOTNOTE_SELECTOR).is_none(),
            "the Velopack footnote only belongs to the Available phase"
        );
        assert!(
            vcx.debug_bounds(UPDATE_CANCEL_SELECTOR).is_some(),
            "Cancel drawn while downloading"
        );

        // Cancel returns to Available with the update retained.
        click(&mut vcx, cx, UPDATE_CANCEL_SELECTOR);
        assert_eq!(
            flow.read_with(cx, |flow, _cx| flow.phase().clone()),
            crate::platform::updater::UpdatePhase::Available
        );

        // Later hides the request and keeps the update.
        click(&mut vcx, cx, UPDATE_LATER_SELECTOR);
        assert!(!flow.read_with(cx, |flow, _cx| flow.popup_requested()));
        assert_eq!(
            flow.read_with(cx, |flow, _cx| flow.descriptor().map(|d| d.version.clone())),
            Some("1.2.0".to_string())
        );
    }

    /// DL-08 (#433): Iced's update popup is `opaque` and installs no
    /// backdrop press handler (update_popup.rs:36-47) - a press on the
    /// dim layer never dismisses it; Later and Escape stay explicit.
    #[gpui_kit::test]
    fn backdrop_press_does_not_dismiss_the_update_popup(cx: &mut TestAppContext) {
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, WindowOptions};

        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_window, cx| {
                let flow = cx.new(|_| UpdateFlow::new(UpdaterHandle::new()));
                flow.update(cx, |flow, _cx| {
                    flow.seed_available_for_test(UpdateDescriptor {
                        version: "1.2.0".to_string(),
                        notes: None,
                    });
                });
                cx.new(|_| Harness { flow })
            })
        });
        cx.run_until_parked();
        let (handle, harness) = ready(opening).expect("harness window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let flow = harness.read_with(cx, |harness, _cx| harness.flow.clone());

        vcx.update(|window, cx| {
            show_update_dialog(window, cx, flow.clone());
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        let surface = vcx
            .debug_bounds("dialog-0")
            .expect("the update card is drawn");

        let below = gpui_kit::point(surface.center().x, surface.bottom() + gpui_kit::px(40.));
        vcx.simulate_mouse_down(below, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(below, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        assert!(
            vcx.debug_bounds(UPDATE_BODY_SELECTOR).is_some(),
            "a backdrop press leaves the popup open (Iced blocked it)"
        );
        assert!(
            vcx.debug_bounds(UPDATE_DOWNLOAD_SELECTOR).is_some(),
            "its Available actions stay reachable"
        );
        assert!(
            flow.read_with(cx, |flow, _cx| flow.popup_requested()),
            "the popup request survives the backdrop press"
        );
    }

    #[gpui_kit::test]
    fn ready_popup_offers_restart_and_apply(cx: &mut TestAppContext) {
        use gpui_kit::{VisualTestContext, WindowOptions};

        cx.update(crate::bootstrap::init_app);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_window, cx| {
                let flow = cx.new(|_| UpdateFlow::new(UpdaterHandle::new()));
                flow.update(cx, |flow, _cx| {
                    flow.seed_available_for_test(UpdateDescriptor {
                        version: "1.2.0".to_string(),
                        notes: None,
                    });
                    flow.seed_ready_for_test();
                });
                cx.new(|_| Harness { flow })
            })
        });
        cx.run_until_parked();
        let (handle, harness) = ready(opening).expect("harness window opens");
        let mut vcx = VisualTestContext::from_window(handle, cx);
        let flow = harness.read_with(cx, |harness, _cx| harness.flow.clone());

        vcx.update(|window, cx| {
            show_update_dialog(window, cx, flow.clone());
        });
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        // Settle the dialog entrance before reading bounds and fills.
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        // DL-10: Iced's Ready row is [Restart & Update] [Later], both
        // as neutral panel buttons (update.rs:89-98).
        let apply = vcx
            .debug_bounds(UPDATE_APPLY_SELECTOR)
            .expect("Restart & Update drawn");
        let later = vcx
            .debug_bounds(UPDATE_LATER_SELECTOR)
            .expect("Later drawn");
        assert!(
            apply.left() < later.left(),
            "Restart & Update leads Later: apply {apply:?}, Later {later:?}"
        );
        let neutral_fill: gpui_kit::Background =
            vcx.update(|_window, cx| cx.theme().tokens.button.into());
        assert_eq!(
            painted_button_fill(&mut vcx, apply),
            neutral_fill,
            "Restart & Update keeps Iced's neutral panel fill"
        );
        assert_eq!(
            painted_button_fill(&mut vcx, later),
            neutral_fill,
            "Later keeps Iced's neutral panel fill"
        );
        click(&mut vcx, cx, UPDATE_APPLY_SELECTOR);
        assert_eq!(
            flow.read_with(cx, |flow, _cx| flow.phase().clone()),
            crate::platform::updater::UpdatePhase::Restarting,
            "test apply path enters Restarting without Velopack"
        );
    }
}
