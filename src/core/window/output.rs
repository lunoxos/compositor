use smithay::{
    backend::input::InputTime,
    desktop::{Space, Window},
    input::pointer::MotionEvent,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{
    compositor::Lucompositor,
    core::input::{clamp_pointer_to_outputs, output_geometries},
};

use super::{
    geometry::{
        next_horizontal_output_origin, point_in_any_output, rect_contains_point,
        relocate_rect_to_area, window_center,
    },
    kind::{WindowStateUpdate, apply_window_state},
    types::FullscreenWindow,
};

impl Lucompositor {
    pub(crate) fn attach_output(&mut self, output: &Output) {
        self.resize_capture_sessions(output);
        if self.space.output_geometry(output).is_none() {
            let existing = output_geometries(&self.space);
            let origin = next_horizontal_output_origin(&existing);
            let saved = self
                .monitor_setups
                .get(&crate::core::monitors::output_key(output))
                .and_then(|setup| setup.position);
            self.space.map_output(output, saved.unwrap_or(origin));
            if saved.is_some()
                && let Some(geometry) = self.space.output_geometry(output)
                && existing.iter().any(|other| other.overlaps(geometry))
            {
                self.space.map_output(output, origin);
            }
        }
        self.update_fractional_scales_for_all_surfaces();
        self.output_configuration_changed();
    }

    pub(crate) fn detach_output(&mut self, output: &Output) {
        let fullscreen_surfaces: Vec<WlSurface> = self
            .fullscreen_windows
            .iter()
            .filter_map(|(surface, fullscreen)| {
                (fullscreen.output == *output).then_some(surface.clone())
            })
            .collect();
        for surface in fullscreen_surfaces {
            self.leave_fullscreen(&surface);
            self.fullscreen_windows.remove(&surface);
        }

        let hidden_fs_surfaces: Vec<WlSurface> = self
            .hidden_workspace_fullscreen
            .iter()
            .filter_map(|(surface, fullscreen)| {
                (fullscreen.output == *output).then_some(surface.clone())
            })
            .collect();
        for surface in hidden_fs_surfaces {
            if let Some(fullscreen) = self.hidden_workspace_fullscreen.remove(&surface) {
                apply_window_state(
                    &fullscreen.window,
                    WindowStateUpdate {
                        fullscreen: Some(false),
                        maximized: fullscreen.was_maximized.then_some(true),
                        size: Some(Some(fullscreen.restore_geometry.size)),
                        ..Default::default()
                    },
                );
                if let Some(hidden) = self.hidden_workspace_windows.get_mut(&surface) {
                    hidden.location = fullscreen.restore_geometry.loc;
                }
            }
        }

        self.space.unmap_output(output);
        self.disabled_outputs.retain(|disabled| disabled != output);
        self.relayout_outputs_horizontally();
        self.evacuate_windows_outside_outputs();
        self.clamp_pointer_into_outputs();
        self.update_fractional_scales_for_all_surfaces();
        self.output_configuration_changed();
    }

    pub(crate) fn relayout_outputs_horizontally(&mut self) {
        let mut outputs: Vec<(Output, Rectangle<i32, Logical>)> = self
            .space
            .outputs()
            .filter_map(|output| {
                self.space
                    .output_geometry(output)
                    .map(|geo| (output.clone(), geo))
            })
            .collect();
        outputs.sort_by_key(|(_, geo)| (geo.loc.x, geo.loc.y));

        let mut next_x = 0;
        let mut targets = Vec::new();
        for (output, old_geo) in outputs {
            targets.push((output, Point::from((next_x, 0))));
            next_x += old_geo.size.w;
        }
        self.place_outputs(targets);
    }

    pub(crate) fn place_outputs(&mut self, targets: Vec<(Output, Point<i32, Logical>)>) {
        let mut shifts: Vec<(Rectangle<i32, Logical>, Point<i32, Logical>)> = Vec::new();
        for (output, target) in targets {
            let Some(old_geo) = self.space.output_geometry(&output) else {
                continue;
            };
            if old_geo.loc != target {
                shifts.push((old_geo, target - old_geo.loc));
                self.space.map_output(&output, target);
            }
        }

        if shifts.is_empty() {
            return;
        }

        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for window in mapped {
            let Some(geo) = self.space.element_geometry(&window) else {
                continue;
            };
            let center = window_center(geo).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                self.relocate_window(&window, geo.loc + *delta);
            }
        }

        for minimized in self.minimized_windows.values_mut() {
            let size = minimized.window.geometry().size;
            let center = window_center(Rectangle::new(minimized.location, size)).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                minimized.location += *delta;
            }
        }
        for hidden in self.hidden_workspace_windows.values_mut() {
            let size = hidden.window.geometry().size;
            let center = window_center(Rectangle::new(hidden.location, size)).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                hidden.location += *delta;
            }
        }
        for restore in self.maximized_windows.values_mut() {
            let center = window_center(*restore).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                restore.loc += *delta;
            }
        }
        for tiled in self.tiled_windows.values_mut() {
            let center = window_center(tiled.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                tiled.restore_geometry.loc += *delta;
            }
        }
        for fullscreen in self.fullscreen_windows.values_mut() {
            let center = window_center(fullscreen.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                fullscreen.restore_geometry.loc += *delta;
            }
        }
        for fullscreen in self.hidden_workspace_fullscreen.values_mut() {
            let center = window_center(fullscreen.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                fullscreen.restore_geometry.loc += *delta;
            }
        }
    }

    pub(crate) fn evacuate_windows_outside_outputs(&mut self) {
        let Some(fallback) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(fallback_area) = self.usable_geometry_for_output(&fallback) else {
            return;
        };
        let surviving = output_geometries(&self.space);

        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for window in mapped {
            let Some(geo) = self.space.element_geometry(&window) else {
                continue;
            };
            let center = window_center(geo).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                let target = relocate_rect_to_area(geo, fallback_area);
                self.relocate_window(&window, target);
                self.reapply_snap_geometry_for_window(&window);
            }
        }

        for minimized in self.minimized_windows.values_mut() {
            let rect = Rectangle::new(minimized.location, minimized.window.geometry().size);
            let center = window_center(rect).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                minimized.location = relocate_rect_to_area(rect, fallback_area);
            }
        }
        for hidden in self.hidden_workspace_windows.values_mut() {
            let rect = Rectangle::new(hidden.location, hidden.window.geometry().size);
            let center = window_center(rect).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                hidden.location = relocate_rect_to_area(rect, fallback_area);
            }
        }
        for restore in self.maximized_windows.values_mut() {
            let center = window_center(*restore).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                restore.loc = relocate_rect_to_area(*restore, fallback_area);
            }
        }
        for tiled in self.tiled_windows.values_mut() {
            let center = window_center(tiled.restore_geometry).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                tiled.restore_geometry.loc =
                    relocate_rect_to_area(tiled.restore_geometry, fallback_area);
            }
        }
    }

    pub(crate) fn clamp_pointer_into_outputs(&mut self) {
        let outputs = output_geometries(&self.space);
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let current = pointer.current_location();
        let Some(clamped) = clamp_pointer_to_outputs(current, &outputs) else {
            return;
        };
        if clamped != current {
            let focus = self.surface_under(clamped);
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location: clamped,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: InputTime::now(),
                },
            );
            pointer.frame(self);
        }
    }

    pub(crate) fn resize_maximized_windows_for_output(&mut self, output: &Output) {
        let Some(area) = self.usable_geometry_for_output(output) else {
            return;
        };
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            if self.output_for_window(&window).as_ref() == Some(output) {
                self.apply_snap_geometry(&window, area, false);
            }
        }
    }

    pub fn fullscreen_window_for_output(&self, output: &Output) -> Option<&FullscreenWindow> {
        self.fullscreen_windows
            .values()
            .find(|fullscreen| fullscreen.output == *output)
    }

    pub fn covering_fullscreen_window(&self, output: &Output) -> Option<&FullscreenWindow> {
        let fullscreen = self.fullscreen_window_for_output(output)?;
        let area = self.space.output_geometry(output)?;
        let top = self
            .space
            .elements()
            .rev()
            .filter(|window| {
                !crate::core::window::managed_surface(window)
                    .is_some_and(|surface| crate::core::window::is_always_on_top(&surface))
            })
            .find(|window| self.space.element_geometry(window).is_some_and(|geometry| geometry.overlaps(area)))?;
        (*top == fullscreen.window).then_some(fullscreen)
    }

    pub fn fullscreen_space_for_output(&self, output: &Output) -> Option<Space<Window>> {
        let fullscreen = self.covering_fullscreen_window(output)?;
        let output_geometry = self.space.output_geometry(output)?;
        let mut space = Space::default();
        space.map_output(output, output_geometry.loc);
        space.map_element(fullscreen.window.clone(), output_geometry.loc, false);
        Some(space)
    }
}
