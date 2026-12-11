//! Advanced settings tab stub (issue #110; real fields land
//! in #116).
//!
//! Serves the Advanced navigation tab and, additionally,
//! Updates: #116 owns both in this file (paths, diagnostics,
//! update channel/auto-check).
//!
//! Stub only, per #110 scope: this module registers its
//! (currently empty) descriptor slice and renders placeholder
//! copy as a value-like 'RenderOnce' (onboarding placeholder
//! precedent) -- no field entities are created here and no
//! settings are read or written. #116 replaces the stub
//! body and fills 'DESCRIPTORS' in this file only; the
//! registration in 'mod.rs' and the descriptor types in
//! 'registry.rs' stay untouched, and registry entries are
//! never reordered or renamed (issue #110 integration notes).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::super::registry::FieldDescriptor;

/// Placeholder heading.
pub(crate) const STUB_TITLE: &str = "Advanced";
/// Detail copy until the real tab lands (#116).
pub(crate) const STUB_DETAIL: &str = "The Advanced settings arrive in a later issue.";
/// Field descriptors owned by this tab. Empty until #116
/// fills it with declarative entries (see 'registry.rs'):
/// labels, keywords, control kind, validation, and a value
/// accessor -- never pre-built elements or component state.
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[];

/// Value-like stub body for this tab. Owns no retained state;
/// #116 replaces it with the real controlled fields,
/// reading/writing through the shell-owned SettingsState
/// entity (ADR-0001 D7) via the #119 write helper.
#[derive(IntoElement)]
pub(crate) struct AdvancedTabStub;

impl AdvancedTabStub {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for AdvancedTabStub {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xl().child(STUB_TITLE))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(STUB_DETAIL),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{DESCRIPTORS, STUB_DETAIL, STUB_TITLE};

    #[test]
    fn stub_copy_is_stable_and_descriptors_start_empty() {
        // Pin the placeholder #116 replaces wholesale,
        // and the empty slice it fills in this file only.
        assert_eq!(STUB_TITLE, "Advanced");
        assert_eq!(
            STUB_DETAIL,
            "The Advanced settings arrive in a later issue."
        );
        assert!(
            DESCRIPTORS.is_empty(),
            "no real fields in the #110 stub; #116 fills this slice"
        );
    }
}
