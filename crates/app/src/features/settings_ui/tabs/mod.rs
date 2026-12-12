//! Settings tab modules: registration table and stub dispatch
//! (issue #110, plan section 8.5).
//!
//! Registration is the parallel-safety seam for #111-#116:
//! each tab module owns its fields, its 'DESCRIPTORS' slice,
//! and its body render; this file only lists the six modules
//! in 'REGISTERED_TABS' (order here is the registry order --
//! do not reorder or rename entries) and dispatches a
//! navigation tab to its module's stub. A tab issue therefore
//! edits only its own file: fill 'DESCRIPTORS', replace the
//! stub body with the real controls, done.
//!
//! Navigation mapping (navigation.rs has the eight legacy
//! sidebar tabs from #109; #110 pre-creates six modules):
//!
//! - 'general' serves General *and* Appearance (#111 owns
//!   both in general.rs: theme/font/aurora are Appearance
//!   fields of the same module).
//! - 'ocr' serves its namesake; since #112 its body is a
//!   retained 'ocr::OcrTab' entity owned and rendered by
//!   SettingsView (field states are created once there),
//!   so the stub dispatch below returns None for OCR.
//! - 'inpaint' serves its namesake; since #113 its body
//!   is a retained entity rendered by SettingsView (its
//!   stub is retained for by-id dispatch).
//! - 'translation' serves its namesake; since #115 its
//!   body is a retained entity rendered by SettingsView
//!   (its stub is likewise retained for by-id dispatch) and
//!   it owns the retained Connect dialog (connect.rs).
//! - 'advanced' serves Advanced *and* Updates (#116 owns
//! - 'advanced' serves Advanced *and* Updates (#116 owns
//!   both in advanced.rs); since #116 its body is a
//!   retained entity rendered by SettingsView for both
//!   tabs (its stub is retained for by-id dispatch), with
//!   the entity's section following the active tab.
//! - 'styling' serves no navigation tab (the #114
//!   mapping decision): the legacy sidebar has no Styling
//!   tab and Appearance navigation stays owned by
//!   general/#111, so this module remains registered by
//!   id with no sidebar entry invented. #114's retained
//!   'styling::StylingTab' entity is hosted by
//!   SettingsView as a section on the Appearance page
//!   below the General entity, and its descriptors home
//!   on Appearance; the stub dispatch below returns None
//!   for styling (entity-rendered, like OCR/General).
//! - 'project' is registered since ST-02 (#356): its
//!   descriptors carry the legacy `project_cards` search
//!   vocabulary (project/series/group/sidebar). Its body is
//!   the retained 'project::ProjectTab' entity rendered by
//!   SettingsView (#261), so 'render_tab_stub' still returns
//!   None for it and no stub is invented.

pub(crate) mod advanced;
pub(crate) mod general;
pub(crate) mod inpaint;
pub(crate) mod ocr;
pub(crate) mod project;
pub(crate) mod styling;
pub(crate) mod translation;

use gpui_kit::{AnyElement, IntoElement};

use super::navigation::SettingsTab;
use super::registry::TabDescriptor;

/// The six registered tab modules, in registry order. Each
/// entry points at the owning module's own 'DESCRIPTORS'
/// slice, so filling a tab (#111-#116) never edits this list.
pub(crate) const REGISTERED_TABS: &[TabDescriptor] = &[
    TabDescriptor {
        id: "general",
        navigation_tabs: &[SettingsTab::General, SettingsTab::Appearance],
        descriptors: general::DESCRIPTORS,
    },
    TabDescriptor {
        id: "ocr",
        navigation_tabs: &[SettingsTab::Ocr],
        descriptors: ocr::DESCRIPTORS,
    },
    TabDescriptor {
        id: "inpaint",
        navigation_tabs: &[SettingsTab::Inpaint],
        descriptors: inpaint::DESCRIPTORS,
    },
    TabDescriptor {
        id: "styling",
        navigation_tabs: &[],
        descriptors: styling::DESCRIPTORS,
    },
    TabDescriptor {
        id: "translation",
        navigation_tabs: &[SettingsTab::Translation],
        descriptors: translation::DESCRIPTORS,
    },
    TabDescriptor {
        id: "advanced",
        navigation_tabs: &[SettingsTab::Advanced, SettingsTab::Updates],
        descriptors: advanced::DESCRIPTORS,
    },
    TabDescriptor {
        id: "project",
        navigation_tabs: &[SettingsTab::Project],
        descriptors: project::DESCRIPTORS,
    },
];

/// The registered descriptor slice serving navigation tab
/// 'tab', or an empty slice when no module serves it
/// (Project). Registry order is preserved by construction:
/// the first registered module serving 'tab' wins, and the
/// two-tab modules above are the only overlaps.
pub(crate) fn descriptors_for(tab: SettingsTab) -> &'static [super::registry::FieldDescriptor] {
    for registered in REGISTERED_TABS {
        if registered.serves(tab) {
            return registered.descriptors;
        }
    }
    &[]
}

/// Render the stub body of the module registered under 'id',
/// or None for an unknown id. Value-like ('RenderOnce'
/// precedent, onboarding placeholder): construction needs no
/// window/context and creates no retained state; the stub's
/// own 'render' reads the theme at element-render time.
/// Arms unify as 'AnyElement' because each stub is a
/// distinct type (shell 'render_active_view' precedent).
/// Exception: 'ocr' (#112) is a retained entity rendered
/// by SettingsView, not a stub, so it returns None here.
pub(crate) fn render_stub_by_id(id: &str) -> Option<AnyElement> {
    match id {
        // #111: general is a retained entity owned by
        // SettingsView (it needs a window and the settings
        // handle at construction), so there is no RenderOnce
        // stub to hand out here; the view renders it directly.
        "general" => None,
        // #112: OCR is entity-rendered by SettingsView.
        "ocr" => None,
        "inpaint" => Some(inpaint::InpaintTabStub::new().into_any_element()),
        // #114: styling is a retained entity hosted by
        // SettingsView on the Appearance page (it owns
        // preset-slot component state), so there is no
        // RenderOnce stub to hand out here.
        "styling" => None,
        "translation" => Some(translation::TranslationTabStub::new().into_any_element()),
        "advanced" => Some(advanced::AdvancedTabStub::new().into_any_element()),
        _ => None,
    }
}

/// Render the stub body serving navigation tab 'tab' (see the
/// module mapping above), or None when no registered module
/// serves it (Project, and styling which has no navigation
/// tab yet). OCR and Project also return None here:
/// SettingsView renders their retained entities instead, and
/// falls back to its shell placeholder copy only for tabs
/// with neither.
pub(crate) fn render_tab_stub(tab: SettingsTab) -> Option<AnyElement> {
    for registered in REGISTERED_TABS {
        if registered.serves(tab) {
            return render_stub_by_id(registered.id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        REGISTERED_TABS, descriptors_for, render_stub_by_id, render_tab_stub,
    };
    use crate::features::settings_ui::navigation::SettingsTab;

    #[test]
    fn all_tab_modules_are_registered_in_order() {
        // Registry completeness (#110 acceptance): the six #110
        // modules plus Project (ST-02, #356), ids distinct,
        // order pinned (never reorder or rename).
        let ids: Vec<&str> = REGISTERED_TABS.iter().map(|tab| tab.id).collect();
        assert_eq!(
            ids,
            [
                "general",
                "ocr",
                "inpaint",
                "styling",
                "translation",
                "advanced",
                "project",
            ]
        );
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), REGISTERED_TABS.len(), "tab ids must be distinct");
    }

    #[test]
    fn every_registered_tab_renders_a_stub_by_id_except_entity_rendered_tabs() {
        for tab in REGISTERED_TABS {
            if tab.id == "ocr" {
                // #112: OCR is a retained entity owned by
                // SettingsView, not a stub.
                assert!(render_stub_by_id(tab.id).is_none(), "OCR renders via its entity");
                continue;
            }
            if tab.id == "general" {
                // #111: entity-backed, rendered by SettingsView.
                assert!(
                    render_stub_by_id(tab.id).is_none(),
                    "general has no RenderOnce stub (#111 entity)"
                );
                continue;
            }
            if tab.id == "styling" {
                // #114: entity-backed, hosted by SettingsView
                // on the Appearance page.
                assert!(
                    render_stub_by_id(tab.id).is_none(),
                    "styling has no RenderOnce stub (#114 entity)"
                );
                continue;
            }
            if tab.id == "project" {
                // ST-02: descriptors registered, body remains
                // the retained ProjectTab entity (#261).
                assert!(
                    render_stub_by_id(tab.id).is_none(),
                    "project has no RenderOnce stub (#261 entity)"
                );
                continue;
            }
            assert!(
                render_stub_by_id(tab.id).is_some(),
                "registered tab {} must render its stub",
                tab.id
            );
        }
        assert!(render_stub_by_id("project").is_none());
        assert!(render_stub_by_id("").is_none());
    }

    fn registered_id_for(tab: SettingsTab) -> Option<&'static str> {
        REGISTERED_TABS
            .iter()
            .find(|registered| registered.serves(tab))
            .map(|registered| registered.id)
    }

    #[test]
    fn navigation_tabs_dispatch_to_their_owning_module() {
        // General module also serves Appearance (#111);
        // Advanced module also serves Updates (#116).
        assert_eq!(registered_id_for(SettingsTab::General), Some("general"));
        assert_eq!(registered_id_for(SettingsTab::Appearance), Some("general"));
        assert_eq!(registered_id_for(SettingsTab::Ocr), Some("ocr"));
        assert_eq!(registered_id_for(SettingsTab::Inpaint), Some("inpaint"));
        assert_eq!(
            registered_id_for(SettingsTab::Translation),
            Some("translation")
        );
        assert_eq!(registered_id_for(SettingsTab::Advanced), Some("advanced"));
        assert_eq!(registered_id_for(SettingsTab::Updates), Some("advanced"));
        // descriptors_for returns the serving module's
        // slice (empty for the remaining #110 stubs; General
        // is filled by #111, OCR by #112, Inpaint by #113,
        // and Translation by #115). Identity is asserted via
        // the registration id above, not slice pointers:
        // const promotion may give each REGISTERED_TABS
        // expansion its own empty slice.
        for tab in [
            SettingsTab::General,
            SettingsTab::Appearance,
            SettingsTab::Inpaint,
            SettingsTab::Translation,
            SettingsTab::Advanced,
            SettingsTab::Updates,
        ] {
            if matches!(tab, SettingsTab::General | SettingsTab::Appearance) {
                // #111 fills the general slice and renders its
                // retained entity from SettingsView instead.
                assert!(
                    !descriptors_for(tab).is_empty(),
                    "{tab:?} #111 slice is filled"
                );
                assert!(
                    render_tab_stub(tab).is_none(),
                    "{tab:?} has no RenderOnce stub (#111 entity)"
                );
                continue;
            }
            if tab == SettingsTab::Inpaint {
                assert_eq!(
                    descriptors_for(tab).len(),
                    super::inpaint::DESCRIPTORS.len(),
                    "inpaint slice is filled by #113"
                );
                assert!(
                    !descriptors_for(tab).is_empty(),
                    "inpaint slice is filled by #113"
                );
            } else if matches!(tab, SettingsTab::Advanced | SettingsTab::Updates) {
                assert_eq!(
                    descriptors_for(tab).len(),
                    super::advanced::DESCRIPTORS.len(),
                    "advanced slice is filled by #116"
                );
                assert!(
                    !descriptors_for(tab).is_empty(),
                    "advanced slice is filled by #116"
                );
            } else if tab == SettingsTab::Translation {
                assert_eq!(
                    descriptors_for(tab).len(),
                    super::translation::DESCRIPTORS.len(),
                    "translation slice is filled by #115 and ST-02"
                );
                assert!(
                    !descriptors_for(tab).is_empty(),
                    "translation slice is filled by #115"
                );
            } else {
                assert!(descriptors_for(tab).is_empty(), "{tab:?} stub slice is empty");
            }
            assert!(render_tab_stub(tab).is_some(), "{tab:?} must render a stub");
        }
        // OCR (#112): filled slice, no stub (entity-rendered).
        assert_eq!(descriptors_for(SettingsTab::Ocr).len(), 7);
        assert!(render_tab_stub(SettingsTab::Ocr).is_none());
        // Project is registered since ST-02 (#356): filled
        // slice, still no RenderOnce stub (#261 entity).
        assert_eq!(registered_id_for(SettingsTab::Project), Some("project"));
        assert_eq!(
            descriptors_for(SettingsTab::Project).len(),
            super::project::DESCRIPTORS.len()
        );
        assert!(!descriptors_for(SettingsTab::Project).is_empty());
        assert!(render_tab_stub(SettingsTab::Project).is_none());
    }

    #[test]
    fn styling_is_registered_without_a_navigation_tab_yet() {
        // Pinned deliberately (see module docs): the #114
        // mapping decision keeps styling registered by id
        // with no sidebar tab (legacy parity; Appearance
        // navigation remains #111's general.rs), hosted as
        // a section on the Appearance page instead.
        let styling_tab = REGISTERED_TABS
            .iter()
            .find(|tab| tab.id == "styling")
            .expect("styling is registered");
        assert!(styling_tab.navigation_tabs.is_empty());
        assert!(
            !styling_tab.descriptors.is_empty(),
            "styling slice is filled by #114"
        );
        assert!(
            render_stub_by_id("styling").is_none(),
            "styling renders via its retained entity (#114)"
        );
        // Every registered slice is still the empty #110 stub
        // except General (#111), OCR (#112), Inpaint (#113),
        // Styling (#114), Translation (#115), and Advanced
        // (#116), filled in place; the remaining tab issues
        // do the same.
        for tab in REGISTERED_TABS {
            if tab.id == "general" {
                assert!(!tab.descriptors.is_empty(), "general #111 slice is filled");
                continue;
            }
            if tab.id == "ocr" {
                assert_eq!(tab.descriptors.len(), 7, "OCR slice is filled by #112");
            } else if tab.id == "inpaint" {
                assert!(!tab.descriptors.is_empty(), "inpaint slice is filled by #113");
            } else if tab.id == "advanced" {
                assert!(!tab.descriptors.is_empty(), "advanced slice is filled by #116");
            } else if tab.id == "styling" {
                assert!(!tab.descriptors.is_empty(), "styling slice is filled by #114");
            } else if tab.id == "translation" {
                assert_eq!(
                    tab.descriptors.len(),
                    4,
                    "translation slice is filled by #115 and ST-02"
                );
            } else if tab.id == "project" {
                assert!(
                    !tab.descriptors.is_empty(),
                    "project slice is filled by ST-02"
                );
            } else {
                assert!(tab.descriptors.is_empty(), "{} stub slice is empty", tab.id);
            }
        }
    }
}