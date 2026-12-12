//! Home feature (plan section 3.2: module-first inside the GPUI
//! binary until a crate boundary pays off).
//!
//! #104 (P3-01) lands the real Home surface here, replacing the
//! P1-08 placeholder: `home_view.rs` is the retained `HomeView`
//! entity (recents/series snapshots, sidebar selection, selected
//! path), `sidebar.rs` renders the Recent + collapsible Series
//! sidebar from snapshot data, and `rows.rs` renders the truncating
//! project rows. The shell owns the one `Entity<HomeView>` and
//! hosts it behind the onboarding gate; feature logic stays behind
//! this boundary.
//!
//! #105 (P3-02) adds the interaction layer on the same entity:
//! `interactions.rs` (the one mouse-down counting helper, row
//! action commands, and the pure keyboard-navigation model) and
//! `states.rs` (explicit loading/ready/failed list states with
//! retry), wired through `home_view.rs` and `rows.rs`.
//!
//! The New Project dialog (`new_project/`, #106) is retained
//! there as a sibling; #251 wires the workflow. HomeView's New
//! Project button emits `HomeEvent::NewProject`; the shell owns
//! the one retained dialog, its `CreateRequested` consumer
//! (`new_project/create.rs` builds and saves the project), the
//! dialog's dropped-project routing, and the document tab that
//! opens the result.

pub(crate) mod home_view;
pub(crate) mod interactions;
pub(crate) mod rows;
pub(crate) mod series_cell;
pub(crate) mod sidebar;
pub(crate) mod states;

// Re-exported as the feature boundary for the shell, which owns
// the one HomeView entity and mounts it for the Home view.
pub(crate) use home_view::HomeView;

// P3-03 (#106) New Project dialog entity and its #251 create
// consumer, retained under new_project/ as the sibling #104
// anticipated. The shell owns the dialog instance and subscribes
// to its events (see new_project/mod.rs).
pub(crate) mod new_project;
