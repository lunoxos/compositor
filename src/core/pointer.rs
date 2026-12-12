use smithay::{
    backend::input::InputTime,
    input::pointer::{
        CursorIcon, CursorImageStatus, MotionEvent, PointerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        compositor::RegionAttributes,
        pointer_constraints::{PointerConstraint, with_pointer_constraint},
    },
};

use crate::{
    compositor::Lucompositor,
    core::{
        input::{clamp_pointer_to_outputs, output_geometries},
        window::{grabs::resize_grab::ResizeEdge, managed_surface},
    },
};

#[derive(Debug, Clone)]
pub(crate) enum ActiveConstraint {
    Locked,
    Confined(Option<RegionAttributes>),
}

pub(crate) fn resize_cursor_icon(edges: ResizeEdge) -> CursorIcon {
    match edges {
        ResizeEdge::TOP => CursorIcon::NResize,
        ResizeEdge::BOTTOM => CursorIcon::SResize,
        ResizeEdge::LEFT => CursorIcon::WResize,
        ResizeEdge::RIGHT => CursorIcon::EResize,
        ResizeEdge::TOP_LEFT => CursorIcon::NwResize,
        ResizeEdge::TOP_RIGHT => CursorIcon::NeResize,
        ResizeEdge::BOTTOM_LEFT => CursorIcon::SwResize,
        ResizeEdge::BOTTOM_RIGHT => CursorIcon::SeResize,
        _ => CursorIcon::Default,
    }
}

pub(crate) fn confined_motion_allowed(
    region: Option<&RegionAttributes>,
    stays_on_surface: bool,
    target_in_surface: Point<f64, Logical>,
) -> bool {
    stays_on_surface && region.is_none_or(|region| region.contains(target_in_surface.to_i32_round()))
}

fn active_constraint(
    surface: &WlSurface,
    pointer: &PointerHandle<Lucompositor>,
    position_in_surface: Point<f64, Logical>,
) -> Option<ActiveConstraint> {
    with_pointer_constraint(surface, pointer, |constraint| {
        let constraint = constraint.filter(|constraint| constraint.is_active())?;
        let inside = constraint
            .region()
            .is_none_or(|region| region.contains(position_in_surface.to_i32_round()));
        if !inside {
            return None;
        }
        Some(match &*constraint {
            PointerConstraint::Locked(_) => ActiveConstraint::Locked,
            PointerConstraint::Confined(confined) => {
                ActiveConstraint::Confined(confined.region().cloned())
            }
        })
    })
}

impl Lucompositor {
    pub(crate) fn pointer_moved(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        target: Point<f64, Logical>,
        time: InputTime,
    ) {
        let outputs = output_geometries(&self.space);
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let current = pointer.current_location();
        let under = self.surface_under(current);
        let constraint = under
            .as_ref()
            .and_then(|(surface, origin)| active_constraint(surface, &pointer, current - *origin));

        pointer.relative_motion(
            self,
            under.clone(),
            &RelativeMotionEvent {
                delta,
                delta_unaccel,
                time,
            },
        );

        if matches!(constraint, Some(ActiveConstraint::Locked)) {
            pointer.frame(self);
            return;
        }
        let Some(location) = clamp_pointer_to_outputs(target, &outputs) else {
            pointer.frame(self);
            return;
        };
        let new_under = self.surface_under(location);

        if let (Some(ActiveConstraint::Confined(region)), Some((surface, origin))) =
            (&constraint, &under)
        {
            let stays_on_surface = new_under.as_ref().map(|(candidate, _)| candidate) == Some(surface);
            if !confined_motion_allowed(region.as_ref(), stays_on_surface, location - *origin) {
                pointer.frame(self);
                return;
            }
        }

        if under.is_none() && new_under.is_some() && !pointer.is_grabbed() {
            self.cursor_status = CursorImageStatus::default_named();
        }
        pointer.motion(
            self,
            new_under.clone(),
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);

        let over_compositor_area = new_under.is_none();
        match new_under {
            Some((surface, origin)) => {
                self.activate_pointer_constraint(&surface, &pointer, location - origin)
            }
            None => self.show_compositor_cursor(location, &pointer),
        }
        self.decoration_hover = if over_compositor_area && !pointer.is_grabbed() && !self.is_locked() {
            self.titlebar_button_at(location)
                .and_then(|(window, button)| managed_surface(&window).map(|surface| (surface, button)))
        } else {
            None
        };
    }

    pub(crate) fn activate_pointer_constraint(
        &self,
        surface: &WlSurface,
        pointer: &PointerHandle<Lucompositor>,
        position_in_surface: Point<f64, Logical>,
    ) {
        with_pointer_constraint(surface, pointer, |constraint| {
            if let Some(constraint) = constraint
                && !constraint.is_active()
                && constraint
                    .region()
                    .is_none_or(|region| region.contains(position_in_surface.to_i32_round()))
            {
                constraint.activate();
            }
        });
    }

    pub(crate) fn surface_origin_under_pointer(
        &self,
        surface: &WlSurface,
        pointer: &PointerHandle<Lucompositor>,
    ) -> Option<Point<f64, Logical>> {
        self.surface_under(pointer.current_location())
            .filter(|(candidate, _)| candidate == surface)
            .map(|(_, origin)| origin)
    }

    fn show_compositor_cursor(
        &mut self,
        location: Point<f64, Logical>,
        pointer: &PointerHandle<Lucompositor>,
    ) {
        if pointer.is_grabbed() {
            return;
        }
        if self.is_locked() {
            self.cursor_status = CursorImageStatus::default_named();
            return;
        }
        let icon = self
            .resize_edge_window_at(location)
            .map(|(_, edges)| resize_cursor_icon(edges))
            .unwrap_or(CursorIcon::Default);
        self.cursor_status = CursorImageStatus::Named(icon);
    }

    pub(crate) fn show_grab_cursor(&mut self, icon: CursorIcon) {
        self.cursor_status = CursorImageStatus::Named(icon);
    }
}

#[cfg(test)]
#[path = "../../tests/pointer.rs"]
mod tests;
