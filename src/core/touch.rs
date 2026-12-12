use smithay::{
    backend::input::{AbsolutePositionEvent, Event, InputBackend, TouchEvent},
    input::touch::{DownEvent, MotionEvent, UpEvent},
    output::Output,
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::compositor::Lucompositor;

pub(crate) fn touchscreen_output_name(names: &[String]) -> Option<&str> {
    names
        .iter()
        .find(|name| name.starts_with("eDP") || name.starts_with("DSI"))
        .or_else(|| names.first())
        .map(String::as_str)
}

impl Lucompositor {
    fn touch_location<B: InputBackend, E: AbsolutePositionEvent<B>>(&self, event: &E) -> Option<Point<f64, Logical>> {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let names: Vec<String> = outputs.iter().map(Output::name).collect();
        let name = touchscreen_output_name(&names)?;
        let output = outputs.iter().find(|output| output.name() == name)?;
        let geometry = self.space.output_geometry(output)?;
        let transform = output.current_transform();
        let size = transform.invert().transform_size(geometry.size);
        Some(transform.transform_point_in(event.position_transformed(size), &size.to_f64()) + geometry.loc.to_f64())
    }

    pub(crate) fn on_touch_down<B: InputBackend>(&mut self, event: B::TouchDownEvent) {
        let Some(touch) = self.seat.get_touch() else {
            return;
        };
        let Some(location) = self.touch_location::<B, _>(&event) else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        if self.layer_surface_under(location).is_none()
            && let Some(window) = self.space.element_under(location).map(|(window, _)| window.clone())
        {
            self.focus_window_from_pointer(window, serial);
        }
        let under = self.surface_under(location);
        touch.down(
            self,
            under,
            &DownEvent {
                slot: event.slot(),
                location,
                serial,
                time: Event::time(&event),
            },
        );
    }

    pub(crate) fn on_touch_motion<B: InputBackend>(&mut self, event: B::TouchMotionEvent) {
        let Some(touch) = self.seat.get_touch() else {
            return;
        };
        let Some(location) = self.touch_location::<B, _>(&event) else {
            return;
        };
        let under = self.surface_under(location);
        touch.motion(
            self,
            under,
            &MotionEvent {
                slot: event.slot(),
                location,
                time: Event::time(&event),
            },
        );
    }

    pub(crate) fn on_touch_up<B: InputBackend>(&mut self, event: B::TouchUpEvent) {
        let Some(touch) = self.seat.get_touch() else {
            return;
        };
        touch.up(
            self,
            &UpEvent {
                slot: event.slot(),
                serial: SERIAL_COUNTER.next_serial(),
                time: Event::time(&event),
            },
        );
    }

    pub(crate) fn on_touch_frame(&mut self) {
        if let Some(touch) = self.seat.get_touch() {
            touch.frame(self);
        }
    }

    pub(crate) fn on_touch_cancel(&mut self) {
        if let Some(touch) = self.seat.get_touch() {
            touch.cancel(self);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/touch.rs"]
mod tests;
