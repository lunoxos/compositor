//! Resize grab is the state of a compositor during which a client window is being resized.
//!
//! Usually whenever a user clicks on an app's border and starts dragging, the compositor
//! enters a `ResizeSurfaceGrab` state.

use std::cell::RefCell;

use smithay::{
    desktop::{Space, Window},
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, Size},
    wayland::{compositor, shell::xdg::SurfaceCachedState},
};

use crate::compositor::Lucompositor;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct ResizeEdge: u32 {
        const TOP          = 0b0001;
        const BOTTOM       = 0b0010;
        const LEFT         = 0b0100;
        const RIGHT        = 0b1000;

        const TOP_LEFT     = Self::TOP.bits() | Self::LEFT.bits();
        const BOTTOM_LEFT  = Self::BOTTOM.bits() | Self::LEFT.bits();

        const TOP_RIGHT    = Self::TOP.bits() | Self::RIGHT.bits();
        const BOTTOM_RIGHT = Self::BOTTOM.bits() | Self::RIGHT.bits();
    }
}

impl From<xdg_toplevel::ResizeEdge> for ResizeEdge {
    #[inline]
    fn from(x: xdg_toplevel::ResizeEdge) -> Self {
        Self::from_bits(x as u32).unwrap_or(Self::empty())
    }
}

pub struct ResizeSurfaceGrab {
    start_data: PointerGrabStartData<Lucompositor>,
    window: Window,

    edges: ResizeEdge,

    initial_rect: Rectangle<i32, Logical>,
    last_window_size: Size<i32, Logical>,
}

impl ResizeSurfaceGrab {
    pub fn start(
        start_data: PointerGrabStartData<Lucompositor>,
        window: Window,
        edges: ResizeEdge,
        initial_window_rect: Rectangle<i32, Logical>,
    ) -> Self {
        let initial_rect = initial_window_rect;

        if let Some(toplevel) = window.toplevel() {
            ResizeSurfaceState::with(toplevel.wl_surface(), |state| {
                *state = ResizeSurfaceState::Resizing { edges, initial_rect };
            });
        }

        Self {
            start_data,
            window,
            edges,
            initial_rect,
            last_window_size: initial_rect.size,
        }
    }
}

impl PointerGrab<Lucompositor> for ResizeSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus.
        handle.motion(data, None, event);

        let delta = event.location - self.start_data.location;
        let Some(xdg) = self.window.toplevel() else {
            return;
        };
        let (min_size, max_size) = compositor::with_states(xdg.wl_surface(), |states| {
            let mut guard = states.cached_state.get::<SurfaceCachedState>();
            let data = guard.current();
            (data.min_size, data.max_size)
        });

        self.last_window_size = compute_resized_size(
            self.initial_rect.size,
            delta,
            self.edges,
            min_size,
            max_size,
        );

        xdg.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });

        xdg.send_pending_configure();
    }

    fn relative_motion(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // The button is a button code as defined in the
        // Linux kernel's linux/input-event-codes.h header file, e.g. BTN_LEFT.
        const BTN_LEFT: u32 = 0x110;

        if !handle.current_pressed().contains(&BTN_LEFT) {
            // No more buttons are pressed, release the grab.
            handle.unset_grab(self, data, event.serial, event.time, true);

            if let Some(xdg) = self.window.toplevel() {
                xdg.with_pending_state(|state| {
                    state.states.unset(xdg_toplevel::State::Resizing);
                    state.size = Some(self.last_window_size);
                });

                xdg.send_pending_configure();

                ResizeSurfaceState::with(xdg.wl_surface(), |state| {
                    *state = ResizeSurfaceState::WaitingForLastCommit {
                        edges: self.edges,
                        initial_rect: self.initial_rect,
                    };
                });
            }
        }
    }

    fn axis(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Lucompositor, handle: &mut PointerInnerHandle<'_, Lucompositor>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Lucompositor> {
        &self.start_data
    }

    fn unset(&mut self, _data: &mut Lucompositor) {}
}

/// State of the resize operation.
///
/// It is stored inside of WlSurface,
/// and can be accessed using [`ResizeSurfaceState::with`]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum ResizeSurfaceState {
    #[default]
    Idle,
    Resizing {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
    /// Resize is done, we are now waiting for last commit, to do the final move
    WaitingForLastCommit {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
}

impl ResizeSurfaceState {
    fn with<F, T>(surface: &WlSurface, cb: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        compositor::with_states(surface, |states| {
            states.data_map.insert_if_missing(RefCell::<Self>::default);
            let state = states
                .data_map
                .get::<RefCell<Self>>()
                .expect("ResizeSurfaceState was just inserted");

            cb(&mut state.borrow_mut())
        })
    }

    fn commit(&mut self) -> Option<(ResizeEdge, Rectangle<i32, Logical>)> {
        match *self {
            Self::Resizing { edges, initial_rect } => Some((edges, initial_rect)),
            Self::WaitingForLastCommit { edges, initial_rect } => {
                // The resize is done, let's go back to idle
                *self = Self::Idle;

                Some((edges, initial_rect))
            }
            Self::Idle => None,
        }
    }
}

/// Should be called on `WlSurface::commit`
pub fn handle_commit(space: &mut Space<Window>, surface: &WlSurface) -> Option<()> {
    let window = space
        .elements()
        .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
        .cloned()?;

    let mut window_loc = space.element_location(&window)?;
    let geometry = window.geometry();

    let new_loc: Point<Option<i32>, Logical> = ResizeSurfaceState::with(surface, |state| {
        state
            .commit()
            .map(|(edges, initial_rect)| {
                compute_resized_location(edges, initial_rect, geometry.size)
            })
            .unwrap_or_default()
    });

    if let Some(new_x) = new_loc.x {
        window_loc.x = new_x;
    }
    if let Some(new_y) = new_loc.y {
        window_loc.y = new_y;
    }

    if new_loc.x.is_some() || new_loc.y.is_some() {
        // If TOP or LEFT side of the window got resized, we have to move it
        space.map_element(window, window_loc, false);
    }

    Some(())
}

fn compute_resized_size(
    initial_size: Size<i32, Logical>,
    mut delta: Point<f64, Logical>,
    edges: ResizeEdge,
    min_size: Size<i32, Logical>,
    max_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    let mut new_width = initial_size.w;
    let mut new_height = initial_size.h;

    if edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
        if edges.intersects(ResizeEdge::LEFT) {
            delta.x = -delta.x;
        }
        new_width = (initial_size.w as f64 + delta.x) as i32;
    }

    if edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
        if edges.intersects(ResizeEdge::TOP) {
            delta.y = -delta.y;
        }
        new_height = (initial_size.h as f64 + delta.y) as i32;
    }

    let min_width = min_size.w.max(1);
    let min_height = min_size.h.max(1);
    let max_width = if max_size.w == 0 { i32::MAX } else { max_size.w };
    let max_height = if max_size.h == 0 { i32::MAX } else { max_size.h };

    Size::from((
        new_width.clamp(min_width, max_width),
        new_height.clamp(min_height, max_height),
    ))
}

fn compute_resized_location(
    edges: ResizeEdge,
    initial_rect: Rectangle<i32, Logical>,
    current_size: Size<i32, Logical>,
) -> Point<Option<i32>, Logical> {
    if !edges.intersects(ResizeEdge::TOP_LEFT) {
        return Point::default();
    }

    let new_x = edges
        .intersects(ResizeEdge::LEFT)
        .then_some(initial_rect.loc.x + (initial_rect.size.w - current_size.w));
    let new_y = edges
        .intersects(ResizeEdge::TOP)
        .then_some(initial_rect.loc.y + (initial_rect.size.h - current_size.h));

    (new_x, new_y).into()
}

#[cfg(test)]
mod tests {
    use super::{
        ResizeEdge, ResizeSurfaceState, compute_resized_location, compute_resized_size,
    };
    use smithay::utils::{Point, Rectangle, Size};

    #[test]
    fn resizes_and_clamps_within_min_and_max_bounds() {
        let size = compute_resized_size(
            Size::from((400, 300)),
            Point::from((-350.0, 500.0)),
            ResizeEdge::BOTTOM_RIGHT,
            Size::from((200, 150)),
            Size::from((600, 500)),
        );
        assert_eq!(size, Size::from((200, 500)));
    }

    #[test]
    fn adjusts_location_only_when_top_or_left_edges_resize() {
        let initial_rect = Rectangle::new((100, 200).into(), (400, 300).into());
        assert_eq!(
            compute_resized_location(ResizeEdge::TOP_LEFT, initial_rect, (350, 250).into()),
            Point::from((Some(150), Some(250)))
        );
        assert_eq!(
            compute_resized_location(ResizeEdge::BOTTOM_RIGHT, initial_rect, (500, 400).into()),
            Point::from((None, None))
        );
    }

    #[test]
    fn resize_surface_state_resets_after_waiting_for_last_commit() {
        let initial_rect = Rectangle::new((10, 20).into(), (300, 200).into());
        let mut state = ResizeSurfaceState::WaitingForLastCommit {
            edges: ResizeEdge::LEFT,
            initial_rect,
        };
        assert_eq!(state.commit(), Some((ResizeEdge::LEFT, initial_rect)));
        assert_eq!(state, ResizeSurfaceState::Idle);
        assert_eq!(state.commit(), None);
    }
}
