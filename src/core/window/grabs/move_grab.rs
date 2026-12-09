//! Move grab is the state of a compositor during which a client window is being dragged around.
//!
//! Usually whenever a user clicks on an app's titlebar and starts dragging, the compositor
//! enters a `MoveSurfaceGrab` state.

use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
};

use crate::compositor::Lucompositor;

pub struct MoveSurfaceGrab {
    pub start_data: PointerGrabStartData<Lucompositor>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
    pub started: bool,
}

impl PointerGrab<Lucompositor> for MoveSurfaceGrab {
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
        if !self.started {
            let threshold = data.settings.drag_threshold() as f64;
            let distance_squared = delta.x * delta.x + delta.y * delta.y;
            if distance_squared == 0.0 || distance_squared < threshold * threshold {
                return;
            }

            self.started = true;
        }

        let Some(toplevel) = self.window.toplevel() else {
            return;
        };
        if data.maximized_windows.contains_key(toplevel.wl_surface()) {
            if !data.settings.unmaximize_on_drag() {
                return;
            }
            if let Some(location) =
                data.restore_maximized_window(toplevel, Some(self.start_data.location))
            {
                self.initial_window_location = location;
            }
        } else if data.tiled_windows.contains_key(toplevel.wl_surface()) {
            if !data.settings.unmaximize_on_drag() {
                return;
            }
            if let Some(location) =
                data.restore_tiled_window(toplevel, Some(self.start_data.location))
            {
                self.initial_window_location = location;
            }
        }

        let old_location = data.space.element_location(&self.window);
        let new_location = (self.initial_window_location.to_f64() + delta).to_i32_round();
        data.space
            .map_element(self.window.clone(), new_location, true);
        if data.settings.attach_modal_dialogs() {
            if let Some(old_location) = old_location {
                data.move_attached_descendants(&self.window, new_location - old_location);
            }
            data.raise_with_attached(&self.window);
        }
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
            let release_location = handle.current_location();
            // No more buttons are pressed, release the grab.
            handle.unset_grab(self, data, event.serial, event.time, true);
            if self.started && data.settings.edge_snapping() {
                data.snap_window_to_edge(&self.window, release_location);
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
