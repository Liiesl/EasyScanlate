//! Viewer pointer input (issue #138, plan 7.2/7.4): the
//! retained drag/hover/modifier state machine plus the
//! pure hit-region resolver the element listeners feed.
//!
//! The machine mirrors the legacy Iced interaction slot
//! (ui/src/main_area/viewer/interaction.rs): one active
//! press at a time, an entry press stays pending until
//! the pointer crosses DRAG_THRESHOLD, a scrollbar press
//! grabs immediately with the legacy grab offset, and
//! release ends the gesture exactly once. Drag start/end
//! and entry clicks are emitted as ViewerEvents from
//! ViewerState (plan 7.4); consumers that exist today
//! are the element itself (scrollbar scrolling),
//! subscribing to ViewerState and applying the same
//! seams the legacy callbacks used is editor work for
//! the issues that paint entries/handles (#140/#141).
//!
//! All transitions are pure PointerInput methods over
//! resolved geometry: no window, no entity. The element
//! paint listeners convert GPUI mouse events into these
//! calls with the prepaint hitboxes gating hover/press
//! positions, apply any scroll target through the
//! ViewerState scroll seams (#137), emit the returned
//! event, and notify only on notify=true outcomes
//! (scroll moves and gesture transitions), never on
//! hover-only changes.
//!
//! Wheel and trackpad scrolling (#257) joins the same
//! seam: the element's capture-phase scroll listener turns
//! the GPUI ScrollEvent delta into a content-space offset
//! delta through wheel_scroll_delta and applies it with
//! ViewerState::scroll_by, so wheel, scrollbar drag, and
//! reveal all move the one retained offset and clamp
//! through the same scroll maths.

use easyscanlate_model::EntryId;
use gpui_kit::{Bounds, CursorStyle, EventEmitter, Modifiers, Pixels, Point, ScrollDelta, px};

use super::hit_test::{
    EntryHitRegion, OverlayButton, ResizeHandle, hit_entry, hit_handle, hit_overlay_button,
    hit_toolbar_button, scrollbar_grab_offset, scrollbar_offset_for_pointer, toolbar_rect,
};
use super::scroll::ScrollbarGeometry;
use super::state::ViewerState;

/// Pointer travel in window px before a pending entry
/// press becomes a drag (legacy DRAG_THRESHOLD). The
/// squared comparison in on_move is the legacy test.
pub(crate) const DRAG_THRESHOLD: f32 = 3.0;

/// Semantic events emitted by ViewerState for pointer
/// gestures (plan 7.4: events replace the legacy
/// callback closures). DragStarted fires once when a
/// gesture becomes a drag (immediately for the
/// scrollbar, at threshold crossing for an entry) and
/// DragEnded once on release of a started drag; a press
/// released before starting emits EntryClicked instead
/// for entry regions and nothing for other regions.
/// Entry presses normally go to the move/resize machine
/// (#141), so the element forwards that machine's click
/// outcome here with its platform click count; the editor
/// opens the inline editor on a count of 2 (P8 VW-08).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ViewerEvent {
    EntryClicked {
        page_index: usize,
        id: EntryId,
        click_count: usize,
    },
    DragStarted {
        kind: ViewerDragKind,
        press_point: Point<Pixels>,
    },
    DragEnded {
        kind: ViewerDragKind,
        press_point: Point<Pixels>,
    },
}

/// Which drag a gesture belongs to. Toolbar/handle/
/// overlay presses are click actions, not drags, and
/// never produce these kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewerDragKind {
    Scrollbar,
    Entry { page_index: usize, id: EntryId },
}

impl EventEmitter<ViewerEvent> for ViewerState {}

/// One resolved interactive region (hit_test.rs maths,
/// input.rs precedence). Regions exist in this order of
/// precedence in resolve_hit; see there for the legacy
/// cursor-function parity notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HitRegion {
    OverlayButton(OverlayButton),
    ScrollbarThumb,
    ScrollbarTrack,
    ToolbarButton {
        page_index: usize,
        id: EntryId,
        button: usize,
    },
    ResizeHandle {
        page_index: usize,
        id: EntryId,
        handle: ResizeHandle,
    },
    Entry {
        page_index: usize,
        id: EntryId,
    },
    Tile {
        page_index: usize,
    },
    Viewport,
}

impl HitRegion {
    /// Drag kind for regions that start drags, if any.
    fn drag_kind(self) -> Option<ViewerDragKind> {
        match self {
            Self::ScrollbarThumb | Self::ScrollbarTrack => Some(ViewerDragKind::Scrollbar),
            Self::Entry { page_index, id } => Some(ViewerDragKind::Entry { page_index, id }),
            Self::OverlayButton(_)
            | Self::ToolbarButton { .. }
            | Self::ResizeHandle { .. }
            | Self::Tile { .. }
            | Self::Viewport => None,
        }
    }
}

/// The selected entry context handle/toolbar hit-tests
/// need, in window space (the element builds it from
/// the selected entry quad at prepaint once entries
/// paint, #140).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SelectedHit {
    pub(crate) page_index: usize,
    pub(crate) id: EntryId,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) quad: [Point<Pixels>; 4],
}

/// Everything resolve_hit needs for one pointer
/// position: the viewport, the visible tile rects in
/// paint order (page index + window rect), resolved
/// entry regions, the selected-entry context, and the
/// scrollbar geometry. Entry/handle/toolbar slices are
/// empty until those layers paint (#139/#140); the
/// branches resolve in the same precedence either way.
pub(crate) struct HitContext<'a> {
    pub(crate) viewport: Bounds<Pixels>,
    pub(crate) tiles: &'a [(usize, Bounds<Pixels>)],
    pub(crate) entries: &'a [EntryHitRegion],
    pub(crate) selected: Option<&'a SelectedHit>,
    pub(crate) scrollbar: Option<ScrollbarGeometry>,
    pub(crate) show_overlay_buttons: bool,
}

/// Resolve a window-space pointer position to its
/// interactive region. Precedence follows the legacy
/// mouse_interaction order with one documented change:
/// the scrollbar (painted last, front-most) claims its
/// strip before the toolbar/handle sliver under it.
/// Overlay buttons first, then scrollbar thumb/track,
/// then the selected entry toolbar and resize handles,
/// then entries (exact quad), then page tiles, then the
/// bare viewport (padding/gaps). Outside the viewport:
/// None.
pub(crate) fn resolve_hit(ctx: &HitContext, position: Point<Pixels>) -> Option<HitRegion> {
    if !ctx.viewport.contains(&position) {
        return None;
    }
    if ctx.show_overlay_buttons
        && let Some(button) = hit_overlay_button(ctx.viewport, position)
    {
        return Some(HitRegion::OverlayButton(button));
    }
    if let Some(scrollbar) = ctx.scrollbar {
        if scrollbar.thumb.contains(&position) {
            return Some(HitRegion::ScrollbarThumb);
        }
        if scrollbar.track.contains(&position) {
            return Some(HitRegion::ScrollbarTrack);
        }
    }
    if let Some(selected) = ctx.selected {
        let toolbar = toolbar_rect(selected.bounds, ctx.viewport);
        if let Some(button) = hit_toolbar_button(toolbar, position) {
            return Some(HitRegion::ToolbarButton {
                page_index: selected.page_index,
                id: selected.id,
                button,
            });
        }
        if let Some(handle) = hit_handle(position, selected.quad) {
            return Some(HitRegion::ResizeHandle {
                page_index: selected.page_index,
                id: selected.id,
                handle,
            });
        }
    }
    if let Some((page_index, id)) = hit_entry(ctx.entries, position) {
        return Some(HitRegion::Entry { page_index, id });
    }
    for (page_index, rect) in ctx.tiles {
        if rect.contains(&position) {
            return Some(HitRegion::Tile {
                page_index: *page_index,
            });
        }
    }
    Some(HitRegion::Viewport)
}

/// Hover cursor for a region (legacy mouse_interaction
/// mapping, #305 parity decision): pointing hand for
/// buttons and the scrollbar, resize cursors for handles,
/// the crosshair over page tiles while a manual OCR or
/// inpaint mode is active (legacy hit_tile), and the
/// default arrow elsewhere. The legacy viewer has no text
/// cursor over entries, so Entry keeps the arrow rather
/// than the resolver's old IBeam. The element applies
/// this per prepaint hitbox in paint; an active press
/// overrides with the grabbing cursor (see element paint).
pub(crate) fn cursor_for_region(region: Option<HitRegion>, manual_tiles: bool) -> CursorStyle {
    match region {
        Some(
            HitRegion::ScrollbarThumb
            | HitRegion::ScrollbarTrack
            | HitRegion::ToolbarButton { .. }
            | HitRegion::OverlayButton(_),
        ) => CursorStyle::PointingHand,
        Some(HitRegion::ResizeHandle { handle, .. }) => handle.cursor(),
        Some(HitRegion::Entry { .. }) => CursorStyle::Arrow,
        Some(HitRegion::Tile { .. }) if manual_tiles => CursorStyle::Crosshair,
        Some(HitRegion::Tile { .. } | HitRegion::Viewport) | None => CursorStyle::Arrow,
    }
}

/// Content-space vertical delta for one wheel or trackpad
/// step (#257). GPUI reports deltas in content-motion
/// direction - positive y scrolls towards the content
/// start - while the viewer offset grows downwards, so the
/// sign flips exactly as the legacy `WheelScrolled` arm did
/// (`-y`). Line deltas scale by the window line height,
/// the GPUI conversion for non-precise devices (div.rs),
/// so one OS wheel step keeps the platform's scroll
/// distance; pixel deltas from trackpads apply 1:1. The
/// result clamps in ViewerState::scroll_by, not here.
pub(crate) fn wheel_scroll_delta(delta: ScrollDelta, line_height: Pixels) -> Pixels {
    let raw = f32::from(delta.pixel_delta(line_height).y);
    px(if raw.is_finite() { -raw } else { 0.0 })
}

/// Scrollbar geometry snapshot a drag move needs: the
/// track/thumb at the current offset (rebuilt per move
/// by the caller from ViewerState, as the legacy
/// ScrollerGrabbed arm rebuilt thumb_rect per move)
/// plus the content/viewport heights for the ratio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScrollDragGeometry {
    pub(crate) track: Bounds<Pixels>,
    pub(crate) thumb: Bounds<Pixels>,
    pub(crate) content_height: Pixels,
    pub(crate) viewport_height: Pixels,
}

/// Result of one pointer transition: at most one event
/// (gestures emit once by construction), an optional
/// scroll target for scrollbar drags (applied through
/// ViewerState::set_scroll_offset_y, the #137 seam), and
/// whether the hosting view should be notified (scroll
/// moves and started/ended gestures; hover-only and
/// pending moves stay silent).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointerOutcome {
    pub(crate) event: Option<ViewerEvent>,
    pub(crate) scroll_to: Option<Pixels>,
    pub(crate) notify: bool,
}

impl PointerOutcome {
    fn none() -> Self {
        Self {
            event: None,
            scroll_to: None,
            notify: false,
        }
    }
}

/// One in-flight press: the region it started on, where,
/// with which modifiers/click count, whether it has
/// become a drag, and (scrollbar only) the grab offset
/// inside the thumb at press time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ActivePress {
    region: HitRegion,
    press_point: Point<Pixels>,
    click_count: usize,
    started: bool,
    scrollbar_grab_offset: Pixels,
}

/// Retained pointer state (one slot, as the legacy
/// Interaction enum): current hover region, the active
/// press if any, and the latest modifier keys (updated
/// on every mouse event, which is how GPUI reports
/// them; the legacy ModifiersChanged stream folds into
/// the same field). Stored in ViewerState; mutated only
/// through the on_* transitions below.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PointerInput {
    hover: Option<HitRegion>,
    press: Option<ActivePress>,
    modifiers: Modifiers,
}

impl PointerInput {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Region under the last hover/press position.
    pub(crate) fn hover(&self) -> Option<HitRegion> {
        self.hover
    }

    /// Latest modifier keys seen on any mouse event.
    pub(crate) fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Region of the active press, if any.
    pub(crate) fn press_region(&self) -> Option<HitRegion> {
        self.press.map(|press| press.region)
    }

    /// Whether a press is currently held (pending or
    /// dragging). The element paints the grabbing cursor
    /// while this holds, per the legacy mapping where
    /// every non-None interaction grabs.
    pub(crate) fn is_press_active(&self) -> bool {
        self.press.is_some()
    }

    /// Left press on a resolved region. A scrollbar
    /// press starts its drag immediately (with the
    /// legacy grab offset); an entry press stays pending
    /// until on_move crosses the threshold; other
    /// regions record a pending press whose release is
    /// a click handled by future editor seams. A second
    /// press while one is active is ignored (one gesture
    /// at a time, as in legacy).
    pub(crate) fn on_down(
        &mut self,
        region: Option<HitRegion>,
        position: Point<Pixels>,
        modifiers: Modifiers,
        click_count: usize,
        scrollbar: Option<ScrollbarGeometry>,
    ) -> PointerOutcome {
        self.modifiers = modifiers;
        if self.press.is_some() {
            return PointerOutcome::none();
        }
        let Some(region) = region else {
            return PointerOutcome::none();
        };
        self.hover = Some(region);
        let grab_offset = match (region, scrollbar) {
            (HitRegion::ScrollbarThumb | HitRegion::ScrollbarTrack, Some(geometry)) => {
                scrollbar_grab_offset(position.y, geometry.thumb)
            }
            _ => px(0.0),
        };
        let started = matches!(
            region,
            HitRegion::ScrollbarThumb | HitRegion::ScrollbarTrack
        );
        self.press = Some(ActivePress {
            region,
            press_point: position,
            click_count,
            started,
            scrollbar_grab_offset: grab_offset,
        });
        let event = if started {
            region.drag_kind().map(|kind| ViewerEvent::DragStarted {
                kind,
                press_point: position,
            })
        } else {
            None
        };
        PointerOutcome {
            notify: event.is_some(),
            event,
            scroll_to: None,
        }
    }

    /// Pointer move. During a press: scrollbar drags
    /// produce a scroll target from the live geometry;
    /// entry presses cross into DragStarted once at the
    /// threshold (move application is #141, which reads
    /// the press point through the DragStarted event and
    /// subsequent moves via press_region); pending
    /// non-drag presses ignore travel. Without a press:
    /// hover follows the resolved region silently.
    pub(crate) fn on_move(
        &mut self,
        hover_region: Option<HitRegion>,
        position: Point<Pixels>,
        modifiers: Modifiers,
        drag_geometry: Option<ScrollDragGeometry>,
    ) -> PointerOutcome {
        self.modifiers = modifiers;
        let Some(press) = self.press.as_mut() else {
            self.hover = hover_region;
            return PointerOutcome::none();
        };
        match press.region {
            HitRegion::ScrollbarThumb | HitRegion::ScrollbarTrack => {
                let Some(geometry) = drag_geometry else {
                    return PointerOutcome::none();
                };
                let scroll_to = Some(scrollbar_offset_for_pointer(
                    position.y,
                    geometry.track,
                    geometry.thumb,
                    press.scrollbar_grab_offset,
                    geometry.content_height,
                    geometry.viewport_height,
                ));
                PointerOutcome {
                    event: None,
                    scroll_to,
                    notify: true,
                }
            }
            HitRegion::Entry { page_index, id }
                if !press.started && Self::crossed_threshold(press.press_point, position) =>
            {
                press.started = true;
                PointerOutcome {
                    event: Some(ViewerEvent::DragStarted {
                        kind: ViewerDragKind::Entry { page_index, id },
                        press_point: press.press_point,
                    }),
                    scroll_to: None,
                    notify: true,
                }
            }
            _ => PointerOutcome::none(),
        }
    }

    /// Left release. Ends the active press exactly once:
    /// DragEnded for a started drag, EntryClicked for an
    /// unstarted entry press, nothing otherwise (and
    /// nothing when no press is active, so repeated
    /// releases cannot re-emit). The release position
    /// does not gate the end: drags capture past the
    /// viewport edge, as in legacy.
    pub(crate) fn on_up(&mut self, modifiers: Modifiers) -> PointerOutcome {
        self.modifiers = modifiers;
        let Some(press) = self.press.take() else {
            return PointerOutcome::none();
        };
        let event = if press.started {
            press.region.drag_kind().map(|kind| ViewerEvent::DragEnded {
                kind,
                press_point: press.press_point,
            })
        } else if let HitRegion::Entry { page_index, id } = press.region {
            Some(ViewerEvent::EntryClicked {
                page_index,
                id,
                click_count: press.click_count,
            })
        } else {
            None
        };
        PointerOutcome {
            notify: event.is_some(),
            event,
            scroll_to: None,
        }
    }

    fn crossed_threshold(from: Point<Pixels>, to: Point<Pixels>) -> bool {
        let dx = f32::from(to.x) - f32::from(from.x);
        let dy = f32::from(to.y) - f32::from(from.y);
        dx * dx + dy * dy >= DRAG_THRESHOLD * DRAG_THRESHOLD
    }
}

#[cfg(test)]
mod tests {
    use easyscanlate_model::EntryId;
    use gpui_kit::{Bounds, CursorStyle, Modifiers, Point, ScrollDelta, point, px, size};

    use super::{
        HitContext, HitRegion, PointerInput, ScrollDragGeometry, SelectedHit, ViewerDragKind,
        ViewerEvent, cursor_for_region, resolve_hit, wheel_scroll_delta,
    };
    use crate::features::project::viewer::hit_test::{EntryHitRegion, OverlayButton, ResizeHandle};
    use crate::features::project::viewer::scroll::scrollbar_geometry;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn region(bounds: Bounds<gpui_kit::Pixels>) -> EntryHitRegion {
        EntryHitRegion {
            page_index: 0,
            id: EntryId(9),
            quad: [
                bounds.origin,
                point(bounds.origin.x + bounds.size.width, bounds.origin.y),
                point(
                    bounds.origin.x + bounds.size.width,
                    bounds.origin.y + bounds.size.height,
                ),
                point(bounds.origin.x, bounds.origin.y + bounds.size.height),
            ],
            bounds,
        }
    }

    /// Acceptance: precedence resolves every region
    /// kind, scrollbar over entry/handle slivers, apart
    /// from the outside-viewport miss.
    #[test]
    fn resolve_hit_precedence() {
        let viewport = bounds(0.0, 0.0, 400.0, 300.0);
        let tiles = [(0usize, bounds(10.0, 10.0, 380.0, 200.0))];
        let entries = [region(bounds(100.0, 100.0, 100.0, 50.0))];
        let selected = SelectedHit {
            page_index: 0,
            id: EntryId(9),
            bounds: bounds(100.0, 100.0, 100.0, 50.0),
            quad: entries[0].quad,
        };
        let scrollbar = scrollbar_geometry(viewport, px(0.0), px(1200.0));
        let ctx = HitContext {
            viewport,
            tiles: &tiles,
            entries: &entries,
            selected: Some(&selected),
            scrollbar,
            show_overlay_buttons: false,
        };
        // Toolbar button below the entry (toolbar y=155,
        // x centred 122..178).
        assert_eq!(
            resolve_hit(&ctx, point(px(130.0), px(160.0))),
            Some(HitRegion::ToolbarButton {
                page_index: 0,
                id: EntryId(9),
                button: 0,
            })
        );
        // NW handle square over the entry corner wins
        // over the entry body.
        assert_eq!(
            resolve_hit(&ctx, point(px(100.0), px(100.0))),
            Some(HitRegion::ResizeHandle {
                page_index: 0,
                id: EntryId(9),
                handle: ResizeHandle::NW,
            })
        );
        // Entry centre (away from handles) resolves Entry.
        assert_eq!(
            resolve_hit(&ctx, point(px(150.0), px(125.0))),
            Some(HitRegion::Entry {
                page_index: 0,
                id: EntryId(9),
            })
        );
        // Scrollbar thumb (top of track) over tile.
        let thumb = scrollbar.expect("scrollbar visible");
        let thumb_centre = point(
            thumb.thumb.origin.x + thumb.thumb.size.width / 2.0,
            thumb.thumb.origin.y + thumb.thumb.size.height / 2.0,
        );
        assert_eq!(
            resolve_hit(&ctx, thumb_centre),
            Some(HitRegion::ScrollbarThumb)
        );
        // Track below the thumb, tile point, bare
        // padding, and outside.
        let track_point = point(
            thumb.track.origin.x + thumb.track.size.width / 2.0,
            thumb.track.origin.y + thumb.track.size.height - px(2.0),
        );
        assert_eq!(
            resolve_hit(&ctx, track_point),
            Some(HitRegion::ScrollbarTrack)
        );
        assert_eq!(
            resolve_hit(&ctx, point(px(50.0), px(50.0))),
            Some(HitRegion::Tile { page_index: 0 })
        );
        assert_eq!(
            resolve_hit(&ctx, point(px(5.0), px(5.0))),
            Some(HitRegion::Viewport)
        );
        assert_eq!(resolve_hit(&ctx, point(px(450.0), px(50.0))), None);
    }

    #[test]
    fn resolve_hit_overlay_buttons_when_shown() {
        let ctx = HitContext {
            viewport: bounds(0.0, 0.0, 400.0, 300.0),
            tiles: &[],
            entries: &[],
            selected: None,
            scrollbar: None,
            show_overlay_buttons: true,
        };
        // GoTop circle centre: local (30, 186).
        assert_eq!(
            resolve_hit(&ctx, point(px(30.0), px(186.0))),
            Some(HitRegion::OverlayButton(OverlayButton::GoTop))
        );
    }

    /// Acceptance (#305): the legacy mapping - pointing
    /// hand for the scrollbar, entry toolbar, and overlay
    /// buttons; resize cursors for handles; crosshair for
    /// tiles in a manual OCR/inpaint mode; default arrow
    /// over entries (no legacy text cursor), view tiles,
    /// and the bare viewport.
    #[test]
    fn cursor_mapping_matches_legacy() {
        for region in [
            Some(HitRegion::ScrollbarThumb),
            Some(HitRegion::ScrollbarTrack),
            Some(HitRegion::ToolbarButton {
                page_index: 0,
                id: EntryId(1),
                button: 0,
            }),
            Some(HitRegion::OverlayButton(OverlayButton::GoTop)),
        ] {
            assert_eq!(cursor_for_region(region, false), CursorStyle::PointingHand);
        }
        assert_eq!(
            cursor_for_region(
                Some(HitRegion::ResizeHandle {
                    page_index: 0,
                    id: EntryId(1),
                    handle: ResizeHandle::SE,
                }),
                false,
            ),
            CursorStyle::ResizeUpLeftDownRight
        );
        for manual_tiles in [false, true] {
            assert_eq!(
                cursor_for_region(
                    Some(HitRegion::Entry {
                        page_index: 0,
                        id: EntryId(1),
                    }),
                    manual_tiles,
                ),
                CursorStyle::Arrow,
                "legacy has no entry text cursor"
            );
        }
        assert_eq!(
            cursor_for_region(Some(HitRegion::Tile { page_index: 0 }), true),
            CursorStyle::Crosshair,
            "manual mode paints the legacy crosshair over tiles"
        );
        assert_eq!(
            cursor_for_region(Some(HitRegion::Tile { page_index: 0 }), false),
            CursorStyle::Arrow
        );
        assert_eq!(
            cursor_for_region(Some(HitRegion::Viewport), true),
            CursorStyle::Arrow
        );
        assert_eq!(cursor_for_region(None, false), CursorStyle::Arrow);
    }

    /// Acceptance: drag start/end fire once per gesture
    /// (scrollbar). Press at the thumb centre starts;
    /// a second press is ignored; moves produce scroll
    /// targets without re-emitting start; release ends
    /// once and a repeated release emits nothing.
    #[test]
    fn scrollbar_gesture_emits_start_and_end_once() {
        let viewport = bounds(0.0, 0.0, 400.0, 200.0);
        let geometry = scrollbar_geometry(viewport, px(0.0), px(1200.0)).expect("visible");
        let press_y = geometry.thumb.origin.y + geometry.thumb.size.height / 2.0;
        let press_at: Point<gpui_kit::Pixels> = point(px(394.0), press_y);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let mut pointer = PointerInput::new();

        let down = pointer.on_down(
            Some(HitRegion::ScrollbarThumb),
            press_at,
            shift,
            1,
            Some(geometry),
        );
        assert_eq!(
            down.event,
            Some(ViewerEvent::DragStarted {
                kind: ViewerDragKind::Scrollbar,
                press_point: press_at,
            })
        );
        assert!(pointer.modifiers().shift, "modifiers tracked at press");
        assert!(pointer.is_press_active());

        // Second press while active: ignored, no event.
        let again = pointer.on_down(
            Some(HitRegion::Tile { page_index: 0 }),
            press_at,
            shift,
            1,
            None,
        );
        assert_eq!(again.event, None);
        assert_eq!(pointer.press_region(), Some(HitRegion::ScrollbarThumb));

        // Move to y=100: grab was thumb-centre, so the
        // ratio lands at the halfway travel point and
        // the target is half the max offset (500).
        let drag = ScrollDragGeometry {
            track: geometry.track,
            thumb: geometry.thumb,
            content_height: px(1200.0),
            viewport_height: px(200.0),
        };
        let moved = pointer.on_move(None, point(px(394.0), px(100.0)), shift, Some(drag));
        assert_eq!(moved.event, None, "no second start during the gesture");
        let target = moved.scroll_to.expect("scrollbar move targets an offset");
        assert!(
            (f32::from(target) - 500.0).abs() <= 0.01,
            "halfway target {target:?}"
        );
        assert!(moved.notify);

        let up = pointer.on_up(Modifiers::default());
        assert_eq!(
            up.event,
            Some(ViewerEvent::DragEnded {
                kind: ViewerDragKind::Scrollbar,
                press_point: press_at,
            })
        );
        assert!(!pointer.is_press_active());
        let up_again = pointer.on_up(Modifiers::default());
        assert_eq!(up_again.event, None, "release emits end exactly once");
    }

    /// Acceptance: entry drag starts once at the 3px
    /// threshold and ends once; sub-threshold travel and
    /// repeated moves emit nothing.
    #[test]
    fn entry_drag_crosses_threshold_once() {
        let entry = HitRegion::Entry {
            page_index: 2,
            id: EntryId(5),
        };
        let mut pointer = PointerInput::new();
        let start: Point<gpui_kit::Pixels> = point(px(50.0), px(50.0));
        let down = pointer.on_down(Some(entry), start, Modifiers::default(), 1, None);
        assert_eq!(down.event, None, "entry press starts pending");
        assert!(pointer.is_press_active());

        let under = pointer.on_move(None, point(px(52.0), px(50.0)), Modifiers::default(), None);
        assert_eq!(under.event, None, "2px travel stays pending");

        let crossed = pointer.on_move(None, point(px(54.0), px(50.0)), Modifiers::default(), None);
        assert_eq!(
            crossed.event,
            Some(ViewerEvent::DragStarted {
                kind: ViewerDragKind::Entry {
                    page_index: 2,
                    id: EntryId(5),
                },
                press_point: start,
            })
        );
        let further = pointer.on_move(None, point(px(90.0), px(50.0)), Modifiers::default(), None);
        assert_eq!(further.event, None, "start fires once per gesture");

        let up = pointer.on_up(Modifiers::default());
        assert_eq!(
            up.event,
            Some(ViewerEvent::DragEnded {
                kind: ViewerDragKind::Entry {
                    page_index: 2,
                    id: EntryId(5),
                },
                press_point: start,
            })
        );
        assert_eq!(pointer.on_up(Modifiers::default()).event, None);
    }

    /// Entry press released under the threshold is a
    /// click carrying the platform click count, with no
    /// drag events.
    #[test]
    fn entry_press_release_is_a_click() {
        let mut pointer = PointerInput::new();
        let at: Point<gpui_kit::Pixels> = point(px(10.0), px(10.0));
        pointer.on_down(
            Some(HitRegion::Entry {
                page_index: 1,
                id: EntryId(3),
            }),
            at,
            Modifiers::default(),
            2,
            None,
        );
        let up = pointer.on_up(Modifiers::default());
        assert_eq!(
            up.event,
            Some(ViewerEvent::EntryClicked {
                page_index: 1,
                id: EntryId(3),
                click_count: 2,
            })
        );
        assert!(up.notify);
    }

    /// Hover follows moves without a press (silently)
    /// and freezes during one; modifiers update on moves.
    #[test]
    fn hover_tracks_moves_and_freezes_during_press() {
        let mut pointer = PointerInput::new();
        let tile = HitRegion::Tile { page_index: 0 };
        let hovered = pointer.on_move(
            Some(tile),
            point(px(20.0), px(20.0)),
            Modifiers::default(),
            None,
        );
        assert!(!hovered.notify, "hover-only moves do not notify");
        assert_eq!(pointer.hover(), Some(tile));

        pointer.on_down(
            Some(tile),
            point(px(20.0), px(20.0)),
            Modifiers::default(),
            1,
            None,
        );
        pointer.on_move(
            Some(HitRegion::Viewport),
            point(px(21.0), px(20.0)),
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
            None,
        );
        assert_eq!(pointer.hover(), Some(tile), "hover frozen while pressed");
        assert!(pointer.modifiers().alt, "modifiers still tracked mid-press");
        pointer.on_up(Modifiers::default());
    }

    /// Acceptance (#257): wheel deltas convert to
    /// content-space scrolling with the legacy sign
    /// flip; line deltas scale by the line height and
    /// pixel deltas pass through 1:1.
    #[test]
    fn wheel_scroll_delta_flips_sign_and_scales_lines() {
        let line = px(20.0);
        // A downward wheel (negative GPUI delta) scrolls
        // the viewer towards later content.
        assert_eq!(
            wheel_scroll_delta(ScrollDelta::Pixels(point(px(0.0), px(-40.0))), line),
            px(40.0)
        );
        assert_eq!(
            wheel_scroll_delta(ScrollDelta::Pixels(point(px(0.0), px(40.0))), line),
            px(-40.0)
        );
        assert_eq!(
            wheel_scroll_delta(ScrollDelta::Lines(point(0.0, -3.0)), line),
            px(60.0)
        );
        assert_eq!(
            wheel_scroll_delta(ScrollDelta::Lines(point(0.0, 2.0)), line),
            px(-40.0)
        );
        // Horizontal-only motion never moves the page
        // column.
        assert_eq!(
            wheel_scroll_delta(ScrollDelta::Pixels(point(px(-30.0), px(0.0))), line),
            px(0.0)
        );
    }
}
