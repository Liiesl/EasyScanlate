//! ProjectEditor: the three-pane Dock editor skeleton
//! (issue #120, plan sections 3.1, 4.2 and 8.1; ADR-0001 D4).
//!
//! ProjectEditor is the retained Render entity that owns one
//! Entity<ProjectModel> handle and the editor's whole
//! gpui-component Dock (ADR-0001: Dock now, not Resizable
//! splits and no pane_grid). The Dock is itself an entity
//! (DockArea wearing DockSkin); the editor composes it, cites
//! the default three-pane arrangement from layout.rs, and
//! keeps the last serialized DockAreaState snapshot so the
//! layout can be persisted and restored.
//!
//! Panels: Results is the real P4-06 panel entity;
//! Layers, Viewer and Styling are placeholder panel
//! entities today. Every panel implements BasePanel
//! (stable persisted panel_name) plus the component Panel
//! (tab title). Later Phase 4/5 issues replace a
//! placeholder body in place - same entity type, same
//! panel_name - so a layout saved by this skeleton restores
//! into the real panels. Panel-local state stays on the
//! panels (plan section 4.2 anti-god-entity guardrail); the
//! editor keeps only cross-cutting handles: the model, the
//! dock area, the four panel entities and the serialized
//! state cache. Panels observe the shared ProjectModel
//! themselves and redraw from it.
//!
//! Persistence seam: every panel name is registered with
//! register_panel before any load, through factories that
//! rebuild the panel bound to this editor's model handle
//! (the global registry is overwritten per editor
//! construction; loading happens synchronously inside that
//! construction or inside restore_dock_state, which
//! re-registers first, so a restored panel can never bind to
//! another editor's model). Factories also record the
//! entities they build, so the editor's retained panel
//! handles are refreshed to the restored panels after a
//! load. dump_dock_state / restore_dock_state are the
//! serialize seam; writing the snapshot to disk (debounced,
//! per the Dock guide) belongs to the open/save issue.
//!
//! The Viewer panel body is replaced in place by issue
//! #132: it hosts the static PageList over the basic
//! PageCache (the full viewer Element arrives in Phase 5).
//! Out of scope here (later issues): the remaining real
//! panel content, the viewer Element, project IO (landed
//! in io.rs), and engine runs. Nothing in this module
//! touches the legacy Iced tree.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::dock::{
    BasePanel, DockArea, DockAreaState, DockEvent, DockSkin, Panel, PanelEvent, panel_handle,
    register_panel,
};
use gpui_kit::*;

use super::layout::{self, DefaultLayoutSizes};
use super::model::ProjectModel;
use super::page_list::PageList;
use super::panels::results::ResultsPanel;
// The Results panel owns its stable persisted name and
// selector (P4-06); re-exported here so the factory seam
// and this module's tests keep citing them unchanged.
pub(crate) use super::panels::results::{RESULTS_PANEL_NAME, RESULTS_PANEL_SELECTOR};

/// DockArea id recorded in serialized layouts (the host's own
/// persistence key; never rename without a schema bump).
pub(crate) const DOCK_AREA_ID: &str = "project-editor-dock";

/// Serialized DockAreaState schema version written by this
/// editor. Bump when the panel set or the arrangement shape
/// changes incompatibly; restore refuses other versions and
/// installs the default arrangement instead.
pub(crate) const DOCK_SCHEMA_VERSION: usize = 1;

/// Stable persisted name of the Layers placeholder panel.
pub(crate) const LAYERS_PANEL_NAME: &str = "LayersPanel";
/// Stable persisted name of the Viewer placeholder panel.
pub(crate) const VIEWER_PANEL_NAME: &str = "ViewerPanel";
/// Stable persisted name of the Styling placeholder panel.
pub(crate) const STYLING_PANEL_NAME: &str = "StylingPanel";

/// Debug selector for the whole editor surface.
pub(crate) const EDITOR_SELECTOR: &str = "project-editor";
/// Debug selector for the Layers placeholder panel body.
pub(crate) const LAYERS_PANEL_SELECTOR: &str = "project-editor-layers-panel";
/// Debug selector for the Viewer placeholder panel body.
pub(crate) const VIEWER_PANEL_SELECTOR: &str = "project-editor-viewer-panel";
/// Debug selector for the Styling placeholder panel body.
pub(crate) const STYLING_PANEL_SELECTOR: &str = "project-editor-styling-panel";

/// One of the remaining editor placeholder panels. The macro is
/// the skeleton seam: a later issue replaces the invocation
/// body (render and panel-local state) while keeping the
/// entity type and panel_name, so persisted layouts restore
/// into the real panel.
macro_rules! placeholder_panel {
    (
        $(#[$meta:meta])*
        $name:ident, $panel_name:expr, $label:expr, $selector:expr, $detail:expr
    ) => {
        $(#[$meta])*
        pub(crate) struct $name {
            model: Entity<ProjectModel>,
            focus_handle: FocusHandle,
            _observation: Subscription,
        }

        impl $name {
            pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
                let observation = cx.observe(&model, |_this, _model, cx| cx.notify());
                Self {
                    model,
                    focus_handle: cx.focus_handle(),
                    _observation: observation,
                }
            }

            /// The shared project model this panel renders from.
            pub(crate) fn model(&self) -> &Entity<ProjectModel> {
                &self.model
            }
        }

        impl EventEmitter<PanelEvent> for $name {}

        impl Focusable for $name {
            fn focus_handle(&self, _cx: &App) -> FocusHandle {
                self.focus_handle.clone()
            }
        }

        impl BasePanel for $name {
            fn panel_name(&self) -> &'static str {
                $panel_name
            }
        }

        impl Panel for $name {
            fn tab_name(&self, _cx: &App) -> Option<SharedString> {
                Some(SharedString::from($label))
            }

            fn title(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                div().child($label)
            }
        }

        impl Render for $name {
            fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                // Owned counts first: cloning them out of the
                // model read ends the borrow before elements
                // are built (shell/test_ui.rs pattern).
                let (image_count, entry_count) = {
                    let model = self.model.read(cx);
                    let project = model.project();
                    (project.image_count(), project.visible_entries().count())
                };
                div()
                    .debug_selector(|| $selector.to_string())
                    .flex()
                    .flex_1()
                    .flex_col()
                    .gap_2()
                    .size_full()
                    .p_3()
                    .child(div().child($label))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child($detail),
                    )
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{image_count} page(s), {entry_count} entries")),
                    )
            }
        }
    };
}

// ResultsPanel is the real panel entity
// (super::panels::results, P4-06), not macro-built here:
// its body owns retained list/selection state the
// placeholder shape cannot express. Same entity role and
// persisted name as the placeholder it replaces.
placeholder_panel!(
    /// Layers placeholder panel (its real issue replaces the body).
    LayersPanel, LAYERS_PANEL_NAME, "Layers", LAYERS_PANEL_SELECTOR,
    "Inpaint layers arrive in a later issue."
);
/// Viewer panel entity (issue #132; the Phase 5 custom
/// viewer Element replaces this body in place, keeping the
/// entity type and panel_name). Today it hosts the static
/// PageList: the model-ordered column of page images
/// decoded off-thread into the basic PageCache. The panel
/// keeps the shared model handle its tests and factories
/// bind through; PageList observes the model itself.
pub(crate) struct ViewerPanel {
    model: Entity<ProjectModel>,
    page_list: Entity<PageList>,
    focus_handle: FocusHandle,
}

impl ViewerPanel {
    pub(crate) fn new(model: Entity<ProjectModel>, cx: &mut Context<Self>) -> Self {
        let page_list = cx.new(|cx| PageList::new(model.clone(), cx));
        Self {
            model,
            page_list,
            focus_handle: cx.focus_handle(),
        }
    }

    /// The shared project model this panel renders from.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// The static page list hosted in the viewer (basic
    /// seam; Phase 5 paints pages from the same cache).
    pub(crate) fn page_list(&self) -> &Entity<PageList> {
        &self.page_list
    }
}

impl EventEmitter<PanelEvent> for ViewerPanel {}

impl Focusable for ViewerPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ViewerPanel {
    fn panel_name(&self) -> &'static str {
        VIEWER_PANEL_NAME
    }
}

impl Panel for ViewerPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("Viewer"))
    }

    fn title(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div().child("Viewer")
    }
}

impl Render for ViewerPanel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| VIEWER_PANEL_SELECTOR.to_string())
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .child(self.page_list.clone().into_any_element())
    }
}

placeholder_panel!(
    /// Styling placeholder panel (P4-08 replaces the body).
    StylingPanel, STYLING_PANEL_NAME, "Styling", STYLING_PANEL_SELECTOR,
    "The styling inspector arrives in a later issue."
);

/// Panel entities built by the registered factories during a
/// load, recorded so the editor can refresh its retained
/// handles to the restored panels. Cleared before every load.
#[derive(Default)]
struct CreatedPanels {
    results: Option<Entity<ResultsPanel>>,
    layers: Option<Entity<LayersPanel>>,
    viewer: Option<Entity<ViewerPanel>>,
    styling: Option<Entity<StylingPanel>>,
}

type CreatedPanelsRef = Rc<RefCell<CreatedPanels>>;

fn take_created(sink: &CreatedPanelsRef) -> CreatedPanels {
    std::mem::take(&mut *sink.borrow_mut())
}

fn make_results_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<ResultsPanel> {
    cx.new(|cx| ResultsPanel::new(model.clone(), cx))
}

fn make_layers_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<LayersPanel> {
    cx.new(|cx| LayersPanel::new(model.clone(), cx))
}

fn make_viewer_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<ViewerPanel> {
    cx.new(|cx| ViewerPanel::new(model.clone(), cx))
}

fn make_styling_panel(model: &Entity<ProjectModel>, cx: &mut App) -> Entity<StylingPanel> {
    cx.new(|cx| StylingPanel::new(model.clone(), cx))
}

/// Register the four panel factories, each rebuilding its
/// panel bound to `model` and recording the entity in `sink`.
fn register_panel_factories(
    model: &Entity<ProjectModel>,
    sink: &CreatedPanelsRef,
    cx: &mut App,
) {
    let results_model = model.clone();
    let results_sink = sink.clone();
    register_panel(cx, RESULTS_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| ResultsPanel::new(results_model.clone(), cx));
        results_sink.borrow_mut().results = Some(panel.clone());
        panel_handle(panel)
    });

    let layers_model = model.clone();
    let layers_sink = sink.clone();
    register_panel(cx, LAYERS_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| LayersPanel::new(layers_model.clone(), cx));
        layers_sink.borrow_mut().layers = Some(panel.clone());
        panel_handle(panel)
    });

    let viewer_model = model.clone();
    let viewer_sink = sink.clone();
    register_panel(cx, VIEWER_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| ViewerPanel::new(viewer_model.clone(), cx));
        viewer_sink.borrow_mut().viewer = Some(panel.clone());
        panel_handle(panel)
    });

    let styling_model = model.clone();
    let styling_sink = sink.clone();
    register_panel(cx, STYLING_PANEL_NAME, move |_ctx, _window, cx| {
        let panel = cx.new(|cx| StylingPanel::new(styling_model.clone(), cx));
        styling_sink.borrow_mut().styling = Some(panel.clone());
        panel_handle(panel)
    });
}

/// Install the default three-pane arrangement (layout.rs)
/// into an existing DockArea with the given live panels.
fn install_default_layout(
    dock_area: &Entity<DockArea>,
    results: &Entity<ResultsPanel>,
    layers: &Entity<LayersPanel>,
    viewer: &Entity<ViewerPanel>,
    styling: &Entity<StylingPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let viewport = window.viewport_size();
    let sizes = DefaultLayoutSizes::at(f32::from(viewport.width), f32::from(viewport.height));
    let layout = layout::default_layout(
        panel_handle(results.clone()),
        panel_handle(layers.clone()),
        panel_handle(viewer.clone()),
        panel_handle(styling.clone()),
        sizes,
        cx,
    );
    dock_area.update(cx, |area, cx| area.set_center(layout, window, cx));
}

/// The project editor entity: one ProjectModel handle, one
/// DockArea (entity-backed, per the guide's system rule),
/// the four panel entities, and the last serialized
/// DockAreaState snapshot.
pub(crate) struct ProjectEditor {
    model: Entity<ProjectModel>,
    dock_area: Entity<DockArea>,
    dock_skin: Rc<DockSkin>,
    results_panel: Entity<ResultsPanel>,
    layers_panel: Entity<LayersPanel>,
    viewer_panel: Entity<ViewerPanel>,
    styling_panel: Entity<StylingPanel>,
    /// Last serialized layout: dumped at construction and on
    /// every DockEvent::LayoutChanged (in-memory only; disk
    /// persistence debouncing lands with open/save).
    dock_state: Option<DockAreaState>,
    _model_observation: Subscription,
    _dock_subscription: Subscription,
}

impl ProjectEditor {
    /// Open `model` into the default three-pane Dock layout,
    /// sized from the window viewport at construction.
    pub(crate) fn new(
        window: &mut Window,
        model: Entity<ProjectModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(window, model, None, cx)
    }

    /// Open `model` restored from a serialized DockAreaState.
    /// A state from another schema version is refused and the
    /// default arrangement is installed instead.
    pub(crate) fn with_saved_dock_state(
        window: &mut Window,
        model: Entity<ProjectModel>,
        state: DockAreaState,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(window, model, Some(state), cx)
    }

    fn build(
        window: &mut Window,
        model: Entity<ProjectModel>,
        saved: Option<DockAreaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Factories first: a load below rebuilds panels
        // through them, bound to this editor's model.
        let sink: CreatedPanelsRef = Rc::new(RefCell::new(CreatedPanels::default()));
        register_panel_factories(&model, &sink, cx);

        let (dock_area, dock_skin) =
            DockSkin::dock_area(DOCK_AREA_ID, Some(DOCK_SCHEMA_VERSION), window, cx);
        dock_skin.set_close_button_visible(true, cx);

        let results_panel = make_results_panel(&model, cx);
        let layers_panel = make_layers_panel(&model, cx);
        let viewer_panel = make_viewer_panel(&model, cx);
        let styling_panel = make_styling_panel(&model, cx);

        let restored = match saved.filter(|s| s.version == Some(DOCK_SCHEMA_VERSION)) {
            Some(state) => {
                *sink.borrow_mut() = CreatedPanels::default();
                let mut loaded = false;
                dock_area.update(cx, |area, cx| {
                    loaded = area.load(state, window, cx).is_ok();
                });
                loaded
            }
            None => false,
        };
        if !restored {
            install_default_layout(
                &dock_area,
                &results_panel,
                &layers_panel,
                &viewer_panel,
                &styling_panel,
                window,
                cx,
            );
        }

        // Refresh retained handles to whatever the factories
        // built during a load; panels a saved layout closed
        // keep their previous (now undocked) entity.
        let created = take_created(&sink);
        let results_panel = created.results.unwrap_or(results_panel);
        let layers_panel = created.layers.unwrap_or(layers_panel);
        let viewer_panel = created.viewer.unwrap_or(viewer_panel);
        let styling_panel = created.styling.unwrap_or(styling_panel);

        let dock_state = Some(dock_area.read(cx).dump(cx));
        let model_observation = cx.observe(&model, |_this, _model, cx| cx.notify());
        let dock_subscription =
            cx.subscribe(&dock_area, |this, area, event: &DockEvent, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.dock_state = Some(area.read(cx).dump(cx));
                }
            });

        Self {
            model,
            dock_area,
            dock_skin,
            results_panel,
            layers_panel,
            viewer_panel,
            styling_panel,
            dock_state,
            _model_observation: model_observation,
            _dock_subscription: dock_subscription,
        }
    }

    /// The shared project model this editor renders.
    pub(crate) fn model(&self) -> &Entity<ProjectModel> {
        &self.model
    }

    /// Open a project via the native file picker (P4-02,
    /// io::pick_and_open). The consumer surface (actions in
    /// #124, toolbar in #130) does not exist yet, hence the
    /// allow - the methods are the seam those issues bind to.
    #[allow(dead_code)]
    pub(crate) fn open_project(&self, cx: &mut App) {
        super::io::pick_and_open(self.model.clone(), cx);
    }

    /// Save the project to its recorded path, falling through
    /// to the save-as picker when never saved (P4-02, io::save).
    #[allow(dead_code)]
    pub(crate) fn save_project(&self, cx: &mut App) {
        super::io::save(self.model.clone(), cx);
    }

    /// Save the project under a picked new path (P4-02,
    /// io::pick_and_save_as).
    #[allow(dead_code)]
    pub(crate) fn save_project_as(&self, cx: &mut App) {
        super::io::pick_and_save_as(self.model.clone(), cx);
    }

    /// The DockArea entity (drag, dock, zoom and dump/load
    /// operations live there).
    pub(crate) fn dock_area(&self) -> &Entity<DockArea> {
        &self.dock_area
    }

    /// The DockSkin handle, for later appearance settings.
    pub(crate) fn dock_skin(&self) -> &Rc<DockSkin> {
        &self.dock_skin
    }

    /// The live Results panel entity (refreshed on restore).
    pub(crate) fn results_panel(&self) -> &Entity<ResultsPanel> {
        &self.results_panel
    }

    /// The live Layers panel entity (refreshed on restore).
    pub(crate) fn layers_panel(&self) -> &Entity<LayersPanel> {
        &self.layers_panel
    }

    /// The live Viewer panel entity (refreshed on restore).
    pub(crate) fn viewer_panel(&self) -> &Entity<ViewerPanel> {
        &self.viewer_panel
    }

    /// The live Styling panel entity (refreshed on restore).
    pub(crate) fn styling_panel(&self) -> &Entity<StylingPanel> {
        &self.styling_panel
    }

    /// The last serialized DockAreaState snapshot (construction,
    /// last LayoutChanged, or last restore - whichever is newest).
    pub(crate) fn dock_state(&self) -> Option<&DockAreaState> {
        self.dock_state.as_ref()
    }

    /// Serialize the current Dock layout. Slot sizes come back
    /// resolved to the pixels the split is actually drawn at.
    pub(crate) fn dump_dock_state(&self, cx: &App) -> DockAreaState {
        self.dock_area.read(cx).dump(cx)
    }

    /// Restore a serialized layout into this editor, rebuilding
    /// every panel through the factories (bound to this
    /// editor's model) and refreshing the retained panel
    /// handles. Returns false - installing the default
    /// arrangement with the current panels - when the state
    /// carries a foreign schema version or fails to load.
    pub(crate) fn restore_dock_state(
        &mut self,
        state: DockAreaState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if state.version != Some(DOCK_SCHEMA_VERSION) {
            self.install_default(window, cx);
            return false;
        }
        let sink: CreatedPanelsRef = Rc::new(RefCell::new(CreatedPanels::default()));
        register_panel_factories(&self.model, &sink, cx);
        let mut loaded = false;
        self.dock_area.update(cx, |area, cx| {
            loaded = area.load(state, window, cx).is_ok();
        });
        if !loaded {
            self.install_default(window, cx);
            return false;
        }
        let created = take_created(&sink);
        if let Some(panel) = created.results {
            self.results_panel = panel;
        }
        if let Some(panel) = created.layers {
            self.layers_panel = panel;
        }
        if let Some(panel) = created.viewer {
            self.viewer_panel = panel;
        }
        if let Some(panel) = created.styling {
            self.styling_panel = panel;
        }
        self.dock_state = Some(self.dock_area.read(cx).dump(cx));
        true
    }

    /// Re-install the default three-pane arrangement with the
    /// current panel entities (schema-mismatch fallback).
    fn install_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        install_default_layout(
            &self.dock_area,
            &self.results_panel,
            &self.layers_panel,
            &self.viewer_panel,
            &self.styling_panel,
            window,
            cx,
        );
        self.dock_state = Some(self.dock_area.read(cx).dump(cx));
    }
}

impl Render for ProjectEditor {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| EDITOR_SELECTOR.to_string())
            .flex()
            .flex_1()
            .size_full()
            .child(self.dock_area.clone().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::Project;
    use gpui_kit::component::dock::{
        DockAreaState, DockPlacement, InsertTarget, PanelId, PanelState,
    };
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};

    use super::{
        DOCK_SCHEMA_VERSION, EDITOR_SELECTOR, LAYERS_PANEL_NAME, LAYERS_PANEL_SELECTOR,
        ProjectEditor, RESULTS_PANEL_NAME, RESULTS_PANEL_SELECTOR, STYLING_PANEL_NAME,
        STYLING_PANEL_SELECTOR, VIEWER_PANEL_NAME, VIEWER_PANEL_SELECTOR,
    };
    use crate::bootstrap::init_app;
    use crate::features::project::fake::populate_fake_project;
    use crate::features::project::model::ProjectModel;

    /// Leaf panel names of a serialized DockAreaState in
    /// traversal order (stack/tab containers have no leaf name
    /// in the four-name filter).
    fn panel_names(state: &DockAreaState) -> Vec<String> {
        fn walk(panel: &PanelState, out: &mut Vec<String>) {
            if [
                RESULTS_PANEL_NAME,
                LAYERS_PANEL_NAME,
                VIEWER_PANEL_NAME,
                STYLING_PANEL_NAME,
            ]
            .contains(&panel.panel_name.as_str())
            {
                out.push(panel.panel_name.clone());
            }
            for child in &panel.children {
                walk(child, out);
            }
        }
        let mut names = Vec::new();
        walk(&state.center, &mut names);
        for dock in [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
        {
            walk(dock.panel(), &mut names);
        }
        names
    }

    fn default_names() -> Vec<String> {
        vec![
            RESULTS_PANEL_NAME.to_string(),
            LAYERS_PANEL_NAME.to_string(),
            VIEWER_PANEL_NAME.to_string(),
            STYLING_PANEL_NAME.to_string(),
        ]
    }

    fn fake_model(cx: &mut TestAppContext) -> Entity<ProjectModel> {
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        model.update(cx, |model, cx| {
            populate_fake_project(model, cx);
        });
        model
    }

    fn assert_all_panels_drawn(cx: &mut VisualTestContext) {
        for selector in [
            EDITOR_SELECTOR,
            RESULTS_PANEL_SELECTOR,
            LAYERS_PANEL_SELECTOR,
            VIEWER_PANEL_SELECTOR,
            STYLING_PANEL_SELECTOR,
        ] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
                "{selector} has positive size: {bounds:?}"
            );
        }
    }

    /// Acceptance: the fake project opens into the three-pane
    /// Dock layout - editor and all four placeholder panels
    /// draw, every panel is bound to the fake model, and the
    /// serialized layout lists the panels in default order.
    #[gpui_kit::test]
    fn fake_project_opens_into_three_pane_dock(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        assert_all_panels_drawn(cx);

        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.model().entity_id(), model.entity_id());
            let model_id = model.entity_id();
            assert_eq!(
                editor.results_panel().read(cx).model().entity_id(),
                model_id
            );
            assert_eq!(editor.layers_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(editor.viewer_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(
                editor.styling_panel().read(cx).model().entity_id(),
                model_id
            );
            let cached = editor.dock_state().expect("state cached at construction");
            assert_eq!(cached.version, Some(DOCK_SCHEMA_VERSION));
        });

        let state = editor.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        assert_eq!(panel_names(&state), default_names());
    }

    /// Acceptance: the default arrangement matches the legacy
    /// ratios at 1024x600. Width shares are measured between
    /// the drawn panels (left column vs right side, Viewer vs
    /// Styling) so divider/padding pixels cannot skew them;
    /// exact slot pixels are pinned by the pure layout tests.
    #[gpui_kit::test]
    fn default_arrangement_matches_ratios_at_1024x600(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (_editor, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::new(window, model.clone(), cx)
        });
        cx.simulate_resize(size(px(1024.), px(600.)));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let results = cx.debug_bounds(RESULTS_PANEL_SELECTOR).expect("results drawn");
        let layers = cx.debug_bounds(LAYERS_PANEL_SELECTOR).expect("layers drawn");
        let viewer = cx.debug_bounds(VIEWER_PANEL_SELECTOR).expect("viewer drawn");
        let styling = cx.debug_bounds(STYLING_PANEL_SELECTOR).expect("styling drawn");

        let results_w = f32::from(results.size.width);
        let viewer_w = f32::from(viewer.size.width);
        let styling_w = f32::from(styling.size.width);
        let results_h = f32::from(results.size.height);
        let layers_h = f32::from(layers.size.height);

        // Column order: left column, then Viewer, then Styling.
        assert!(f32::from(results.origin.x) < f32::from(viewer.origin.x));
        assert!(f32::from(viewer.origin.x) < f32::from(styling.origin.x));
        assert!(
            (f32::from(layers.origin.x) - f32::from(results.origin.x)).abs() < 2.0,
            "layers sits in the results column"
        );
        assert!(f32::from(layers.origin.y) > f32::from(results.origin.y));

        let left_share = results_w / (results_w + viewer_w + styling_w);
        assert!(
            (left_share - 0.30).abs() < 0.02,
            "left column share is 0.30, got {left_share}"
        );
        let viewer_share = viewer_w / (viewer_w + styling_w);
        assert!(
            (viewer_share - 0.55).abs() < 0.02,
            "viewer share of right side is 0.55, got {viewer_share}"
        );
        let results_share = results_h / (results_h + layers_h);
        assert!(
            (results_share - 0.70).abs() < 0.04,
            "results share of left column is 0.70, got {results_share}"
        );
    }

    /// Acceptance: Dock persistence. The serialized state
    /// round-trips through serde_json, a second editor opens
    /// restored from it (panels rebuilt by the factories,
    /// bound to the same model), and dumps back the same
    /// panel arrangement.
    #[gpui_kit::test]
    fn dock_persistence_roundtrips_through_serialized_state(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = fake_model(cx);
        let (editor, cx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let state = editor.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        let json = serde_json::to_string_pretty(&state).expect("state serializes");
        let parsed: DockAreaState =
            serde_json::from_str(&json).expect("serialized state parses back");
        assert_eq!(parsed.version, Some(DOCK_SCHEMA_VERSION));
        assert_eq!(panel_names(&parsed), default_names());
        assert_eq!(panel_names(&parsed), panel_names(&state));

        let (restored, cx) = cx.add_window_view(|window, cx| {
            ProjectEditor::with_saved_dock_state(window, model.clone(), parsed, cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        assert_all_panels_drawn(cx);

        let state2 = restored.read_with(cx, |editor, cx| editor.dump_dock_state(cx));
        assert_eq!(panel_names(&state2), default_names());
        restored.read_with(cx, |editor, cx| {
            let model_id = model.entity_id();
            assert_eq!(editor.results_panel().read(cx).model().entity_id(), model_id);
            assert_eq!(editor.viewer_panel().read(cx).model().entity_id(), model_id);
        });
    }

    /// Panels can be re-docked: moving Results into the
    /// Viewer tab group (the edit a tab drag applies) puts
    /// both panels in one group with Results active, the
    /// moved layout serializes in that shape, and restoring
    /// it rebuilds fresh panel entities bound to the same
    /// model. A foreign schema version is refused and falls
    /// back to the default arrangement.
    #[gpui_kit::test]
    fn panels_can_be_redocked_and_restored(cx: &mut TestAppContext) {
        cx.update(init_app);
        let model = cx.new(|_| ProjectModel::new(Project::new()));
        let (editor, cx) =
            cx.add_window_view(|window, cx| ProjectEditor::new(window, model.clone(), cx));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();

        let original_results = editor.read_with(cx, |e, _cx| e.results_panel().entity_id());

        // Move Results beside Viewer (same move_panel edit
        // the Dock applies on a tab drop).
        cx.update(|window, cx| {
            let (results_id, viewer_node) = editor.update(cx, |editor, cx| {
                let results_id = PanelId::from(editor.results_panel().entity_id());
                let viewer_id = PanelId::from(editor.viewer_panel().entity_id());
                let area = editor.dock_area().read(cx);
                let tree = area.layout(DockPlacement::Center).expect("center tree");
                let node = tree.find_panel_node(viewer_id).expect("viewer node");
                (results_id, node)
            });
            editor.update(cx, |editor, cx| {
                editor.dock_area().update(cx, |area, cx| {
                    area.move_panel(
                        results_id,
                        InsertTarget::Tabs {
                            node: viewer_node,
                            ix: None,
                            activate: true,
                        },
                        window,
                        cx,
                    );
                });
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // One group now holds both; Results (activated) draws,
        // Viewer (inactive tab) does not.
        editor.read_with(cx, |e, cx| {
            let area = e.dock_area().read(cx);
            let tree = area.layout(DockPlacement::Center).expect("center tree");
            let results_node = tree
                .find_panel_node(PanelId::from(e.results_panel().entity_id()))
                .expect("results node");
            let viewer_node = tree
                .find_panel_node(PanelId::from(e.viewer_panel().entity_id()))
                .expect("viewer node");
            assert_eq!(results_node, viewer_node, "results re-docked beside viewer");
        });
        assert!(cx.debug_bounds(RESULTS_PANEL_SELECTOR).is_some());
        assert!(cx.debug_bounds(VIEWER_PANEL_SELECTOR).is_none());

        let moved_state = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        assert_eq!(
            panel_names(&moved_state),
            vec![
                LAYERS_PANEL_NAME.to_string(),
                VIEWER_PANEL_NAME.to_string(),
                RESULTS_PANEL_NAME.to_string(),
                STYLING_PANEL_NAME.to_string(),
            ]
        );

        // Restore the moved layout: factories rebuild panels
        // (new entities, same model) in the moved arrangement.
        let restored = cx.update(|window, cx| {
            editor.update(cx, |e, cx| e.restore_dock_state(moved_state, window, cx))
        });
        assert!(restored);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let rebuilt_results = editor.read_with(cx, |e, cx| {
            assert_eq!(
                e.results_panel().read(cx).model().entity_id(),
                model.entity_id()
            );
            e.results_panel().entity_id()
        });
        assert_ne!(
            rebuilt_results, original_results,
            "restore rebuilds the panel through its factory"
        );
        editor.read_with(cx, |e, cx| {
            let area = e.dock_area().read(cx);
            let tree = area.layout(DockPlacement::Center).expect("center tree");
            let results_node = tree
                .find_panel_node(PanelId::from(e.results_panel().entity_id()))
                .expect("results node");
            let viewer_node = tree
                .find_panel_node(PanelId::from(e.viewer_panel().entity_id()))
                .expect("viewer node");
            assert_eq!(results_node, viewer_node, "restored layout keeps the group");
        });

        // Foreign schema version: refused, default arrangement back.
        let mut foreign = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        foreign.version = Some(DOCK_SCHEMA_VERSION + 99);
        let restored = cx.update(|window, cx| {
            editor.update(cx, |e, cx| e.restore_dock_state(foreign, window, cx))
        });
        assert!(!restored);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_all_panels_drawn(cx);
        let state = editor.read_with(cx, |e, cx| e.dump_dock_state(cx));
        assert_eq!(panel_names(&state), default_names());
    }
}