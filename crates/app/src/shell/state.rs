//! View state owned by the application shell.
//!
//! The shell is a thin composition layer (guide: coding-guides.md,
//! Architecture): it owns which placeholder feature view is active, but no
//! feature logic. Feature state lives in the feature views that replace
//! these placeholders in later Phase 1+ issues. This module is deliberately
//! context-free so the switching rules are unit-testable as pure data; the
//! owning `AppShell` entity receives the `Context` and is responsible for
//! notifying exactly once when [`ShellState::set_active_view`] reports a
//! change.

/// The placeholder feature view currently hosted by the shell.
///
/// Render dispatch in `shell/mod.rs` matches on this enum; later issues
/// replace each placeholder with the real feature view (onboarding gate,
/// Home, project editor) without changing the shell's switching methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ActiveView {
    /// First-run onboarding gate. Default until a later issue reads the
    /// persisted onboarding state from settings (plan section 4.1).
    #[default]
    Onboarding,
    /// Home: project list / recent projects placeholder.
    Home,
    /// Project editor placeholder; real editor tabs arrive later.
    Editor,
}

impl ActiveView {
    /// All views in tab-bar display order.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 3] = [Self::Onboarding, Self::Home, Self::Editor];

    /// Position in the placeholder tab bar (the `TabBar` selected index).
    #[cfg(test)]
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Onboarding => 0,
            Self::Home => 1,
            Self::Editor => 2,
        }
    }

    /// Inverse of [`Self::index`]; `None` for an out-of-range tab index.
    #[cfg(test)]
    pub(crate) fn from_index(index: usize) -> Option<Self> {
        Self::ALL.iter().find(|view| view.index() == index).copied()
    }

    /// Short display name for the placeholder tab and view heading.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Onboarding => "Onboarding",
            Self::Home => "Home",
            Self::Editor => "Editor",
        }
    }
}

/// Retained shell state: which view is active. Kept separate from the
/// `AppShell` entity so the transition rules stay pure; the entity owns the
/// context and the notify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ShellState {
    active_view: ActiveView,
}

impl ShellState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn active_view(&self) -> ActiveView {
        self.active_view
    }

    /// Switch the active view. Returns `true` when the view changed (the
    /// owner must notify once) and `false` for a same-view no-op, so a
    /// redundant switch never schedules a spurious render.
    pub(crate) fn set_active_view(&mut self, view: ActiveView) -> bool {
        if self.active_view == view {
            return false;
        }
        self.active_view = view;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{ActiveView, ShellState};

    #[test]
    fn defaults_to_onboarding() {
        assert_eq!(ShellState::new().active_view(), ActiveView::Onboarding);
    }

    #[test]
    fn switch_reports_change_once() {
        let mut state = ShellState::new();
        assert!(state.set_active_view(ActiveView::Home));
        assert_eq!(state.active_view(), ActiveView::Home);
        // Same-view switch is a no-op: the owner must not notify again.
        assert!(!state.set_active_view(ActiveView::Home));
        assert!(state.set_active_view(ActiveView::Editor));
        assert!(state.set_active_view(ActiveView::Onboarding));
    }

    #[test]
    fn index_round_trips_every_view() {
        for view in ActiveView::ALL {
            assert_eq!(ActiveView::from_index(view.index()), Some(view));
        }
        assert_eq!(ActiveView::from_index(ActiveView::ALL.len()), None);
    }
}
