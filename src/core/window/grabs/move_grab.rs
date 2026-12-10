
use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    compositor::Lucompositor,
    core::window::{TileSide, window_frame_size, window_inset},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeSnap {
    Top,
    Left,
    Right,
}

#[derive(Default)]
struct EdgeResistance {
    broke_left: bool,
    broke_right: bool,
    broke_top: bool,
    broke_bottom: bool,
}

pub struct MoveSurfaceGrab {
    pub start_data: PointerGrabStartData<Lucompositor>,
    pub window: Window,
    pub initial_window_location: Point<i32, Logical>,
    pub started: bool,
    edge_resistance: EdgeResistance,
    pending_snap: Option<(EdgeSnap, Option<Output>)>,
}

impl MoveSurfaceGrab {
    pub fn new(
        start_data: PointerGrabStartData<Lucompositor>,
        window: Window,
        initial_window_location: Point<i32, Logical>,
    ) -> Self {
        Self {
            start_data,
            window,
            initial_window_location,
            started: false,
            edge_resistance: EdgeResistance::default(),
            pending_snap: None,
        }
    }
}

fn clamp_window_drag(
    raw: Point<f64, Logical>,
    delta: Point<f64, Logical>,
    window_size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
    threshold: f64,
    resistance: &mut EdgeResistance,
) -> (Point<i32, Logical>, Option<EdgeSnap>) {
    let min_x = area.loc.x as f64;
    let max_x = (area.loc.x + area.size.w - window_size.w) as f64;
    let min_y = area.loc.y as f64;
    let max_y = (area.loc.y + area.size.h - window_size.h) as f64;

    let mut touching_left = false;
    let mut touching_right = false;
    let x = if window_size.w > 0 && window_size.w < area.size.w {
        if raw.x < min_x {
            if !resistance.broke_left && (min_x - raw.x) < threshold {
                touching_left = true;
                min_x
            } else {
                resistance.broke_left = true;
                raw.x
            }
        } else if raw.x > max_x {
            if !resistance.broke_right && (raw.x - max_x) < threshold {
                touching_right = true;
                max_x
            } else {
                resistance.broke_right = true;
                raw.x
            }
        } else {
            resistance.broke_left = false;
            resistance.broke_right = false;
            if raw.x == min_x && delta.x < 0.0 {
                touching_left = true;
            } else if raw.x == max_x && delta.x > 0.0 {
                touching_right = true;
            }
            raw.x
        }
    } else {
        resistance.broke_left = false;
        resistance.broke_right = false;
        raw.x
    };

    let mut touching_top = false;
    let y = if raw.y < min_y {
        if !resistance.broke_top && (min_y - raw.y) < threshold {
            touching_top = true;
            min_y
        } else {
            resistance.broke_top = true;
            raw.y
        }
    } else if window_size.h > 0 && window_size.h < area.size.h && raw.y > max_y {
        resistance.broke_top = false;
        if !resistance.broke_bottom && (raw.y - max_y) < threshold {
            max_y
        } else {
            resistance.broke_bottom = true;
            raw.y
        }
    } else {
        resistance.broke_top = false;
        resistance.broke_bottom = false;
        if raw.y == min_y && delta.y < 0.0 {
            touching_top = true;
        }
        raw.y
    };

    let snap = if touching_top {
        Some(EdgeSnap::Top)
    } else if touching_left {
        Some(EdgeSnap::Left)
    } else if touching_right {
        Some(EdgeSnap::Right)
    } else {
        None
    };

    (Point::from((x, y)).to_i32_round(), snap)
}

impl PointerGrab<Lucompositor> for MoveSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Lucompositor,
        handle: &mut PointerInnerHandle<'_, Lucompositor>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        handle.motion(data, None, event);

        let delta = event.location - self.start_data.location;
        let Some(toplevel) = self.window.toplevel() else {
            return;
        };
        let is_maximized = data.maximized_windows.contains_key(toplevel.wl_surface());
        let is_tiled = data.tiled_windows.contains_key(toplevel.wl_surface());

        if !self.started {
            let distance_squared = delta.x * delta.x + delta.y * delta.y;
            if distance_squared == 0.0 {
                return;
            }
            if is_maximized || is_tiled {
                if !data.settings.unmaximize_on_drag() {
                    return;
                }
                let threshold = data.settings.drag_threshold() as f64;
                if distance_squared < threshold * threshold {
                    return;
                }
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
        let raw_location = self.initial_window_location.to_f64() + delta;
        let target_output = data
            .space
            .output_under(event.location)
            .next()
            .cloned()
            .or_else(|| data.output_for_window(&self.window));
        let area = target_output
            .as_ref()
            .and_then(|output| data.usable_geometry_for_output(output));

        let inset = window_inset(&self.window);
        let new_location = if let Some(area) = area {
            let threshold = data.settings.drag_threshold() as f64;
            let (clamped, snap) = clamp_window_drag(
                raw_location - inset.to_f64(),
                delta,
                window_frame_size(&self.window, self.window.geometry().size),
                area,
                threshold,
                &mut self.edge_resistance,
            );
            self.pending_snap = snap.map(|edge| (edge, target_output));
            clamped + inset
        } else {
            self.pending_snap = None;
            raw_location.to_i32_round()
        };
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

        const BTN_LEFT: u32 = 0x110;

        if !handle.current_pressed().contains(&BTN_LEFT) {
            handle.unset_grab(self, data, event.serial, event.time, true);
            if self.started && data.settings.edge_snapping() {
                let toplevel = self.window.toplevel().cloned();
                if let Some(toplevel) = toplevel {
                    match self.pending_snap.take() {
                        Some((EdgeSnap::Top, target_output)) => {
                            data.maximize_window_on_output(&toplevel, target_output);
                        }
                        Some((EdgeSnap::Left, target_output)) => {
                            data.tile_window_on_output(&toplevel, TileSide::Left, target_output);
                        }
                        Some((EdgeSnap::Right, target_output)) => {
                            data.tile_window_on_output(&toplevel, TileSide::Right, target_output);
                        }
                        None => {}
                    }
                }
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

#[cfg(test)]
#[path = "../../../../tests/move_grab.rs"]
mod tests;
