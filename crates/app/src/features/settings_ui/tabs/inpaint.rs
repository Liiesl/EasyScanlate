//! Inpaint settings tab stub (issue #110; real fields land
//! in #113).
//!
//! Serves the Inpaint navigation tab. #113 fills this file
//! with backend/model/worker and advanced inpaint options
//! from the legacy Inpaint card.
//!
//! Stub only, per #110 scope: this module registers its
//! (currently empty) descriptor slice and renders placeholder
//! copy as a value-like 'RenderOnce' (onboarding placeholder
//! precedent) -- no field entities are created here and no
//! settings are read or written. #113 replaces the stub
//! body and fills 'DESCRIPTORS' in this file only; the
//! registration in 'mod.rs' and the descriptor types in
//! 'registry.rs' stay untouched, and registry entries are
//! never reordered or renamed (issue #110 integration notes).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::super::registry::FieldDescriptor;

/// Placeholder heading.
pub(crate) const STUB_TITLE: &str = "Inpaint";
/// Detail copy until the real tab lands (#113).
pub(crate) const STUB_DETAIL: &str = "The Inpaint settings arrive in a later issue.";
/// Field descriptors owned by this tab. Empty until #113
/// fills it with declarative entries (see 'registry.rs'):
/// labels, keywords, control kind, validation, and a value
/// accessor -- never pre-built elements or component state.
pub(crate) const DESCRIPTORS: &[FieldDescriptor] = &[];

/// Value-like stub body for this tab. Owns no retained state;
/// #113 replaces it with the real controlled fields,
/// reading/writing through the shell-owned SettingsState
/// entity (ADR-0001 D7) via the #119 write helper.
#[derive(IntoElement)]
pub(crate) struct InpaintTabStub;

impl InpaintTabStub {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl RenderOnce for InpaintTabStub {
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
        // Pin the placeholder #113 replaces wholesale,
        // and the empty slice it fills in this file only.
        assert_eq!(STUB_TITLE, "Inpaint");
        assert_eq!(
            STUB_DETAIL,
            "The Inpaint settings arrive in a later issue."
        );
        assert!(
            DESCRIPTORS.is_empty(),
            "no real fields in the #110 stub; #113 fills this slice"
        );
    }
}
