//! Manual selection input (issue #143, plan 7.3/7.4):
//! the retained drag machine for the manual OCR and
//! manual inpaint multi-select modes, stored in
//! ViewerState beside PointerInput (state.rs) and driven
//! by the element listeners the same way.
//!
//! Exclusive tool state stays schema-simple: the mode is
//! the toolbar's ManualToolMode (None/Ocr/Inpaint, one
//! enum so both can never be active at once, #124/#130),
//! owned by ProjectEditor and synced into this machine
//! per frame by the element prepaint. Switching modes
//! (or exiting to None) drops any in-flight drag cleanly,
//! mirroring legacy handle_enter/handle_cancel. The
//! completed selections themselves are NOT stored here:
//! ProjectEditor owns the one accumulated list (the
//! legacy manual_selections_snapshot mirror is dropped,
//! plan 7.3) and reads them directly; this machine only
//! tracks the drag in flight and emits exactly one
//! ManualEvent::SelectionCompleted per finished drag via
//! ViewerState (plan 7.4 events replace callbacks).
//! Running the selections (legacy ManualModeStart) is
//! the P6 run seam, not this machine: no OCR/inpaint
//! execution happens here.

use gpui_kit::{Bounds, EventEmitter, Modifiers, Pixels, Point};

use crate::features::project::toolbar::ManualToolMode;
use crate::features::project::viewer::marquee::{ManualSpan, adjust_points, normalized_bounds};
use crate::features::project::viewer::state::ViewerState;

/// Semantic event emitted by ViewerState when a manual
/// marquee drag ends (plan 7.4). Emitted once per drag,
/// only with the spans the release conversion accepted
/// (never for a click, a sub-minimum drag, or a drag
/// cancelled by a mode switch). The editor subscribes
/// and appends the spans to its own selection list.
#[derive(Debug, Clone, PartialEq)]
pub enum ManualEvent {
    SelectionCompleted {
        mode: ManualToolMode,
        spans: Vec<ManualSpan>,
    },
}

impl EventEmitter<ManualEvent> for ViewerState {}

/// One in-flight marquee drag in window coordinates:
/// the page it started on and the press/current points.
/// Conversion to image-space spans happens once, at
/// release, through marquee.rs (zoom-independent).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveMarquee {
    pub page_index: usize,
    pub start: Point<Pixels>,
    pub current: Point<Pixels>,
}

impl ActiveMarquee {
    /// Painted rubber-band bounds (legacy
    /// adjust_selection_points with the drag's latest
    /// modifiers: Shift square, Alt centred), normalized
    /// regardless of drag direction. The caller clamps
    /// to the viewport when painting.
    pub fn adjusted_bounds(self, modifiers: Modifiers) -> Bounds<Pixels> {
        let (start, current) =
            adjust_points(self.start, self.current, modifiers.shift, modifiers.alt);
        normalized_bounds(start, current)
    }
}

/// Retained manual-drag state: the synced exclusive
/// mode, the active drag if any, and the latest pointer
/// modifiers (updated on every drag event the element
/// routes here, the manual twin of PointerInput's
/// modifier tracking). Pure transitions only; the
/// element applies outcomes (notify, emit).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ManualInput {
    mode: ManualToolMode,
    active: Option<ActiveMarquee>,
    modifiers: Modifiers,
}

impl ManualInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// The synced exclusive tool mode (None = manual
    /// input inactive; tile presses route to the normal
    /// pointer machine).
    pub fn mode(&self) -> ManualToolMode {
        self.mode
    }

    /// Whether a manual mode is active and tile presses
    /// start marquee drags.
    pub fn is_active(&self) -> bool {
        self.mode != ManualToolMode::None
    }

    /// The drag in flight, if any. The element paints
    /// its adjusted bounds and converts it at release.
    pub fn active(&self) -> Option<ActiveMarquee> {
        self.active
    }

    /// Latest modifiers seen on drag events (drives the
    /// Shift/Alt rubber-band adjustment while painting).
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Sync the editor-owned mode (called from element
    /// prepaint with the frame snapshot). A change drops
    /// any in-flight drag: switching OCR <-> inpaint or
    /// exiting mid-drag cancels the rubber band cleanly
    /// instead of completing it under the wrong mode.
    /// Returns whether the mode changed.
    pub fn set_mode(&mut self, mode: ManualToolMode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.active = None;
        true
    }

    /// Left press on a page tile in an active manual
    /// mode: starts the drag at the press point. Ignored
    /// with no mode active and while a drag is already
    /// in flight (one gesture at a time). Returns
    /// whether a drag started.
    pub fn begin(
        &mut self,
        page_index: usize,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) -> bool {
        self.modifiers = modifiers;
        if !self.is_active() || self.active.is_some() {
            return false;
        }
        self.active = Some(ActiveMarquee {
            page_index,
            start: position,
            current: position,
        });
        true
    }

    /// Drag move: advances the current point (and the
    /// tracked modifiers). Returns whether the painted
    /// rect changed, so hover-only moves stay silent.
    pub fn update(&mut self, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        self.modifiers = modifiers;
        match self.active.as_mut() {
            Some(active) if active.current != position => {
                active.current = position;
                true
            }
            _ => false,
        }
    }

    /// Left release: takes the finished drag out exactly
    /// once (a repeated release returns None) together
    /// with the mode it belongs to, for the element to
    /// convert and emit. None when no drag is active -
    /// including after a mode switch cancelled it.
    pub fn finish(&mut self) -> Option<(ManualToolMode, ActiveMarquee)> {
        let drag = self.active.take()?;
        Some((self.mode, drag))
    }

    /// Cancel the in-flight drag without emitting (the
    /// keyboard/escape twin of a mode switch). Returns
    /// whether a drag was dropped.
    pub fn cancel(&mut self) -> bool {
        self.active.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Modifiers, Pixels, Point, point, px};

    use super::{ActiveMarquee, ManualInput};
    use crate::features::project::toolbar::ManualToolMode;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    /// Acceptance: manual OCR/inpaint modes are
    /// exclusive and switch cleanly. One enum slot means
    /// entering the other mode replaces the first, and a
    /// switch (or exit) mid-drag drops the rubber band
    /// instead of completing it.
    #[test]
    fn modes_are_exclusive_and_switch_drops_the_drag() {
        let mut manual = ManualInput::new();
        assert_eq!(manual.mode(), ManualToolMode::None);
        assert!(!manual.is_active());

        assert!(manual.set_mode(ManualToolMode::Ocr));
        assert!(manual.is_active());
        assert!(manual.begin(0, at(10.0, 10.0), Modifiers::default()));
        assert!(manual.active().is_some());

        // Switch OCR -> inpaint mid-drag: drag dropped,
        // new mode active, nothing to finish.
        assert!(manual.set_mode(ManualToolMode::Inpaint));
        assert_eq!(manual.mode(), ManualToolMode::Inpaint);
        assert_eq!(manual.active(), None, "switch cancels the in-flight drag");
        assert_eq!(manual.finish(), None);

        // Exit to None mid-drag: same clean drop.
        assert!(manual.begin(1, at(20.0, 20.0), Modifiers::default()));
        assert!(manual.set_mode(ManualToolMode::None));
        assert!(!manual.is_active());
        assert_eq!(manual.active(), None);

        // Re-syncing the same mode is a no-op and keeps
        // a running drag (per-frame snapshot sync).
        assert!(manual.set_mode(ManualToolMode::Ocr));
        assert!(manual.begin(0, at(5.0, 5.0), Modifiers::default()));
        assert!(!manual.set_mode(ManualToolMode::Ocr));
        assert!(manual.active().is_some(), "same-mode sync keeps the drag");
    }

    /// Press/move/release lifecycle: begin only in an
    /// active mode and once per gesture, update tracks
    /// the current point, finish hands the drag out
    /// exactly once, cancel drops without finishing.
    #[test]
    fn drag_lifecycle_finishes_once_and_cancel_drops() {
        let mut manual = ManualInput::new();
        // No mode: presses are not marquee starts.
        assert!(!manual.begin(0, at(10.0, 10.0), Modifiers::default()));

        manual.set_mode(ManualToolMode::Inpaint);
        assert!(manual.begin(2, at(10.0, 10.0), Modifiers::default()));
        // Second press while dragging: ignored.
        assert!(!manual.begin(3, at(30.0, 30.0), Modifiers::default()));
        assert_eq!(manual.active().unwrap().page_index, 2);

        // Stationary updates are silent; motion reports.
        assert!(!manual.update(at(10.0, 10.0), Modifiers::default()));
        assert!(manual.update(at(40.0, 25.0), Modifiers::default()));
        assert!(!manual.update(at(40.0, 25.0), Modifiers::default()));

        let (mode, drag) = manual.finish().expect("active drag finishes");
        assert_eq!(mode, ManualToolMode::Inpaint);
        assert_eq!(
            drag,
            ActiveMarquee {
                page_index: 2,
                start: at(10.0, 10.0),
                current: at(40.0, 25.0),
            }
        );
        assert_eq!(manual.finish(), None, "finish hands out exactly once");
        assert!(!manual.update(at(90.0, 90.0), Modifiers::default()));

        // Cancel twin: drops without a finish.
        assert!(manual.begin(0, at(1.0, 1.0), Modifiers::default()));
        assert!(manual.cancel());
        assert_eq!(manual.finish(), None);
        assert!(!manual.cancel());
    }

    /// The painted bounds honour Shift (square) and Alt
    /// (centred) through the latest drag modifiers.
    #[test]
    fn adjusted_bounds_follow_modifiers() {
        let drag = ActiveMarquee {
            page_index: 0,
            start: at(10.0, 10.0),
            current: at(50.0, 20.0),
        };
        let plain = drag.adjusted_bounds(Modifiers::default());
        assert_eq!(plain.origin, at(10.0, 10.0));
        assert_eq!(f32::from(plain.size.width), 40.0);
        assert_eq!(f32::from(plain.size.height), 10.0);

        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let squared = drag.adjusted_bounds(shift);
        assert_eq!(f32::from(squared.size.width), 40.0);
        assert_eq!(
            f32::from(squared.size.height),
            40.0,
            "shift squares the band"
        );

        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let centred = drag.adjusted_bounds(alt);
        assert_eq!(centred.origin, at(-30.0, 0.0), "alt centres on the start");
        assert_eq!(
            f32::from(centred.size.width),
            80.0,
            "alt doubles the x travel"
        );
        assert_eq!(
            f32::from(centred.size.height),
            20.0,
            "alt doubles the y travel"
        );
    }
}
