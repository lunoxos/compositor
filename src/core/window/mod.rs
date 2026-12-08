pub mod grabs;

use smithay::{
    backend::input::InputTime,
    desktop::{Space, Window, layer_map_for_output},
    input::pointer::MotionEvent,
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Resource,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    compositor::Lucompositor,
    core::placement::{self, PlacementPolicy},
};

pub struct MinimizedWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
}

pub struct FullscreenWindow {
    pub window: Window,
    pub output: Output,
    pub restore_geometry: Rectangle<i32, Logical>,
    pub was_maximized: bool,
}

impl Lucompositor {
    pub(crate) fn window_for_surface(&self, wl_surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
            })
            .cloned()
    }

    pub(crate) fn toplevel_for_surface(&self, wl_surface: &WlSurface) -> Option<ToplevelSurface> {
        self.xdg_shell_state
            .toplevel_surfaces()
            .iter()
            .find(|toplevel| toplevel.wl_surface() == wl_surface)
            .cloned()
    }

    pub(crate) fn output_for_window(&self, window: &Window) -> Option<Output> {
        let window_geometry = self.space.element_geometry(window)?;
        let window_center = window_center(window_geometry);
        self.space
            .output_under(window_center)
            .next()
            .cloned()
            .or_else(|| self.space.outputs().next().cloned())
    }

    pub(crate) fn output_geometry_for_window(
        &self,
        window: &Window,
    ) -> Option<Rectangle<i32, Logical>> {
        self.output_for_window(window)
            .and_then(|output| self.space.output_geometry(&output))
    }

    /// Output area left after layer-shell exclusive zones (panels), in space coordinates.
    pub(crate) fn usable_geometry_for_output(
        &self,
        output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.space.output_geometry(output)?;
        let zone = layer_map_for_output(output).non_exclusive_zone();
        Some(Rectangle::new(geometry.loc + zone.loc, zone.size))
    }

    pub(crate) fn map_new_window(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let window = Window::new_wayland_window(surface);
        let location = match self
            .output_for_new_window()
            .and_then(|output| self.space.output_geometry(&output))
        {
            Some(geometry) => geometry.loc,
            None => {
                tracing::warn!("new toplevel created without an available output");
                (0, 0).into()
            }
        };
        self.space.map_element(window.clone(), location, false);
        // The window's size is unknown until its first buffer: it is placed then.
        self.pending_placement.insert(wl_surface);
        self.focus_window_from_pointer(window, SERIAL_COUNTER.next_serial());
    }

    /// The output under the pointer, else the first one.
    fn output_for_new_window(&self) -> Option<Output> {
        self.seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .and_then(|location| self.space.output_under(location).next())
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    /// Place a new window once it has a size, on its first buffer commit.
    pub(crate) fn place_new_window_if_ready(&mut self, surface: &WlSurface) {
        if !self.pending_placement.contains(surface) {
            return;
        }
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        self.pending_placement.remove(surface);
        // Maximized and fullscreen windows already have their position.
        if self.maximized_windows.contains_key(surface)
            || self.fullscreen_windows.contains_key(surface)
        {
            return;
        }
        if let Some(location) = self.new_window_location(&window, size) {
            self.space.map_element(window, location, false);
        }
    }

    fn new_window_location(
        &mut self,
        window: &Window,
        size: Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        // A dialog opens centered on its parent, whatever the placement setting.
        let parent = window
            .toplevel()
            .and_then(|toplevel| toplevel.parent())
            .and_then(|parent| self.window_for_surface(&parent));
        if let Some(parent) = parent {
            let parent_geometry = self.space.element_geometry(&parent);
            let area = self
                .output_for_window(&parent)
                .and_then(|output| self.usable_geometry_for_output(&output));
            if let (Some(parent_geometry), Some(area)) = (parent_geometry, area) {
                return Some(placement::center_on(parent_geometry, size, area));
            }
        }

        let area = self
            .output_for_new_window()
            .and_then(|output| self.usable_geometry_for_output(&output))?;
        let pointer = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location().to_i32_round())
            .unwrap_or_default();
        let policy = self.settings.window_placement();
        let mut cascade_index = 0;
        if policy == PlacementPolicy::Cascade {
            // Start over once the screen is empty again.
            if self.space.elements().count() <= 1 {
                self.cascade_index = 0;
            }
            cascade_index = self.cascade_index;
            self.cascade_index += 1;
        }
        Some(placement::place(policy, size, area, pointer, cascade_index))
    }

    pub(crate) fn maximize_window(&mut self, surface: &ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        if self.fullscreen_windows.contains_key(&wl_surface) {
            self.leave_fullscreen(surface);
        }
        let Some(window) = self.window_for_surface(&wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(output_geometry) = self
            .output_for_window(&window)
            .and_then(|output| self.usable_geometry_for_output(&output))
        else {
            return;
        };

        self.maximized_windows
            .entry(wl_surface)
            .or_insert_with(|| Rectangle::new(location, window.geometry().size));

        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
            state.size = Some(output_geometry.size);
        });
        surface.send_pending_configure();
        self.space.map_element(window, output_geometry.loc, true);
    }

    pub(crate) fn restore_maximized_window(
        &mut self,
        surface: &ToplevelSurface,
        pointer_location: Option<Point<f64, Logical>>,
    ) -> Option<Point<i32, Logical>> {
        let wl_surface = surface.wl_surface();
        let restore_geometry = self.maximized_windows.remove(wl_surface);
        let restore_size = restore_geometry.as_ref().map(|geometry| geometry.size);

        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = restore_size;
        });
        surface.send_pending_configure();

        let window = self.window_for_surface(wl_surface)?;
        let geometry = restore_geometry?;
        let location = if let Some(pointer) = pointer_location {
            let maximized_location = self.space.element_location(&window)?;
            let maximized_width = window.geometry().size.w;
            maximized_drag_restore_location(
                pointer,
                maximized_location,
                maximized_width,
                geometry,
            )
        } else {
            geometry.loc
        };

        self.space.map_element(window, location, true);
        Some(location)
    }

    pub(crate) fn fullscreen_window(
        &mut self,
        surface: &ToplevelSurface,
        requested_output: Option<WlOutput>,
    ) {
        let wl_surface = surface.wl_surface().clone();
        let Some(window) = self.window_for_surface(&wl_surface) else {
            surface.send_configure();
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            surface.send_configure();
            return;
        };
        let output = requested_output
            .as_ref()
            .and_then(|requested| {
                self.space
                    .outputs()
                    .find(|output| output.owns(requested))
                    .cloned()
            })
            .or_else(|| self.output_for_window(&window));
        let Some(output) = output else {
            surface.send_configure();
            return;
        };
        let Some(output_geometry) = self.space.output_geometry(&output) else {
            surface.send_configure();
            return;
        };

        let replaced_surface = self
            .fullscreen_window_for_output(&output)
            .and_then(|fullscreen| fullscreen.window.toplevel())
            .map(|toplevel| toplevel.wl_surface().clone())
            .filter(|fullscreen_surface| fullscreen_surface != &wl_surface);
        if let Some(replaced_surface) = replaced_surface {
            if let Some(previous) = self.toplevel_for_surface(&replaced_surface) {
                self.leave_fullscreen(&previous);
            } else {
                self.fullscreen_windows.remove(&replaced_surface);
            }
        }

        let existing = self.fullscreen_windows.remove(&wl_surface);
        let was_maximized = existing
            .as_ref()
            .map(|fullscreen| fullscreen.was_maximized)
            .unwrap_or_else(|| self.maximized_windows.contains_key(&wl_surface));
        let restore_geometry = existing
            .map(|fullscreen| fullscreen.restore_geometry)
            .unwrap_or_else(|| Rectangle::new(location, window.geometry().size));
        let client_output = self
            .display_handle
            .get_client(wl_surface.id())
            .ok()
            .and_then(|client| output.client_outputs(&client).next());

        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.states.set(xdg_toplevel::State::Fullscreen);
            state.size = Some(output_geometry.size);
            state.fullscreen_output = client_output;
        });
        surface.send_pending_configure();
        self.space.map_element(window.clone(), output_geometry.loc, true);
        self.fullscreen_windows.insert(
            wl_surface,
            FullscreenWindow {
                window,
                output,
                restore_geometry,
                was_maximized,
            },
        );
    }

    pub(crate) fn leave_fullscreen(&mut self, surface: &ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        let fullscreen = self.fullscreen_windows.remove(wl_surface);
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Fullscreen);
            state.fullscreen_output = None;
            if let Some(fullscreen) = fullscreen.as_ref() {
                state.size = Some(fullscreen.restore_geometry.size);
                if fullscreen.was_maximized {
                    state.states.set(xdg_toplevel::State::Maximized);
                } else {
                    state.states.unset(xdg_toplevel::State::Maximized);
                }
            } else {
                state.size = None;
            }
        });
        if let Some(fullscreen) = fullscreen {
            self.space
                .map_element(fullscreen.window, fullscreen.restore_geometry.loc, true);
        }
        surface.send_pending_configure();
    }

    pub(crate) fn minimize_window(&mut self, wl_surface: &WlSurface) {
        if self.fullscreen_windows.contains_key(wl_surface) {
            if let Some(toplevel) = self.toplevel_for_surface(wl_surface) {
                self.leave_fullscreen(&toplevel);
            }
        }
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(toplevel) = window.toplevel() else {
            return;
        };

        window.set_activated(false);
        toplevel.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Suspended);
        });
        toplevel.send_pending_configure();

        self.space.unmap_elem(&window);
        self.minimized_windows.insert(
            wl_surface.clone(),
            MinimizedWindow { window, location },
        );
        self.foreign_toplevel_state
            .set_minimized(wl_surface, true);
        self.foreign_toplevel_state
            .set_activated(wl_surface, false);

        if let Some(pointer) = self.seat.get_pointer() {
            let location = pointer.current_location();
            let focus = self.surface_under(location);
            let serial = SERIAL_COUNTER.next_serial();
            let time = InputTime::now();
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }

        self.focus_topmost_window();
    }

    pub(crate) fn restore_window(&mut self, wl_surface: &WlSurface) {
        let Some(minimized) = self.minimized_windows.remove(wl_surface) else {
            return;
        };
        let Some(toplevel) = minimized.window.toplevel() else {
            return;
        };
        toplevel.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Suspended);
        });
        toplevel.send_pending_configure();
        self.space
            .map_element(minimized.window, minimized.location, true);
        self.foreign_toplevel_state
            .set_minimized(wl_surface, false);
        self.activate_window(wl_surface);
    }

    pub(crate) fn activate_window(&mut self, wl_surface: &WlSurface) {
        if self.minimized_windows.contains_key(wl_surface) {
            self.restore_window(wl_surface);
            return;
        }

        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        self.space.map_element(window, location, true);
        self.focus_window(wl_surface);
    }

    pub(crate) fn close_window(&self, wl_surface: &WlSurface) {
        if let Some(toplevel) = self.toplevel_for_surface(wl_surface) {
            toplevel.send_close();
        }
    }

    pub(crate) fn destroy_window(&mut self, wl_surface: &WlSurface) {
        if let Some(window) = self.window_for_surface(wl_surface) {
            self.space.unmap_elem(&window);
        }
        self.pending_placement.remove(wl_surface);
        self.maximized_windows.remove(wl_surface);
        self.minimized_windows.remove(wl_surface);
        self.fullscreen_windows.remove(wl_surface);
        self.foreign_toplevel_state.remove_toplevel(wl_surface);

        self.focus_topmost_window();
    }

    pub(crate) fn focus_topmost_window(&mut self) {
        let focused = self
            .space
            .elements()
            .last()
            .and_then(|window| window.toplevel())
            .map(|toplevel| toplevel.wl_surface().clone());
        if let Some(surface) = focused.as_ref() {
            self.focus_window(surface);
        } else {
            let serial = SERIAL_COUNTER.next_serial();
            self.dismiss_popup_grab(serial);
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(self, Option::<WlSurface>::None, serial);
            }
        }
    }

    pub(crate) fn focus_window(&mut self, wl_surface: &WlSurface) {
        let serial = SERIAL_COUNTER.next_serial();
        self.dismiss_popup_grab(serial);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };

        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(toplevel) = window.toplevel() else {
                continue;
            };
            let activated = toplevel.wl_surface() == wl_surface;
            window.set_activated(activated);
            toplevel.send_pending_configure();
            self.foreign_toplevel_state
                .set_activated(toplevel.wl_surface(), activated);
        }
        keyboard.set_focus(self, Some(wl_surface.clone()), serial);
    }

    pub(crate) fn focus_window_from_pointer(&mut self, window: Window, serial: Serial) {
        self.space.raise_element(&window, true);
        self.dismiss_popup_grab(serial);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        keyboard.set_focus(self, Some(toplevel.wl_surface().clone()), serial);
        self.space.elements().for_each(|window| {
            // The initial configure of a new window is sent from its first commit.
            if let Some(toplevel) = window.toplevel().filter(|t| t.is_initial_configure_sent()) {
                toplevel.send_pending_configure();
            }
        });
        self.sync_foreign_activated(Some(toplevel.wl_surface()));
    }

    /// Tell foreign-toplevel clients (the taskbar) which window is active.
    fn sync_foreign_activated(&mut self, active: Option<&WlSurface>) {
        let surfaces: Vec<_> = self
            .space
            .elements()
            .filter_map(|window| window.toplevel().map(|toplevel| toplevel.wl_surface().clone()))
            .collect();
        for surface in surfaces {
            let activated = Some(&surface) == active;
            self.foreign_toplevel_state.set_activated(&surface, activated);
        }
    }

    pub(crate) fn clear_window_focus(&mut self, serial: Serial) {
        self.space.elements().for_each(|window| {
            window.set_activated(false);
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
        });
        self.dismiss_popup_grab(serial);
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Option::<WlSurface>::None, serial);
        }
        self.sync_foreign_activated(None);
    }

    pub(crate) fn resize_maximized_windows_for_output(&mut self, output: &Output) {
        let Some(output_geometry) = self.usable_geometry_for_output(output) else {
            return;
        };
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(toplevel) = window.toplevel() else {
                continue;
            };
            let surface = toplevel.wl_surface().clone();
            if !self.maximized_windows.contains_key(&surface) {
                continue;
            }

            toplevel.with_pending_state(|pending| {
                pending.size = Some(output_geometry.size);
            });
            toplevel.send_pending_configure();
            self.space.map_element(window, output_geometry.loc, true);
        }
    }

    pub fn fullscreen_window_for_output(&self, output: &Output) -> Option<&FullscreenWindow> {
        self.fullscreen_windows
            .values()
            .find(|fullscreen| fullscreen.output == *output)
    }

    pub fn fullscreen_space_for_output(&self, output: &Output) -> Option<Space<Window>> {
        let fullscreen = self.fullscreen_window_for_output(output)?;
        let output_geometry = self.space.output_geometry(output)?;
        let mut space = Space::default();
        space.map_output(output, output_geometry.loc);
        space.map_element(fullscreen.window.clone(), output_geometry.loc, false);
        Some(space)
    }
}

fn window_center(geometry: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        geometry.loc.x + geometry.size.w / 2,
        geometry.loc.y + geometry.size.h / 2,
    ))
    .to_f64()
}

fn maximized_drag_restore_location(
    pointer: Point<f64, Logical>,
    maximized_location: Point<i32, Logical>,
    maximized_width: i32,
    restore_geometry: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let x = if maximized_width > 0 {
        let relative_x =
            (pointer.x - maximized_location.x as f64).clamp(0.0, maximized_width as f64);
        pointer.x - relative_x / maximized_width as f64 * restore_geometry.size.w as f64
    } else {
        restore_geometry.loc.x as f64
    };
    Point::from((x.round() as i32, maximized_location.y))
}

#[cfg(test)]
mod tests {
    use super::{maximized_drag_restore_location, window_center};
    use smithay::utils::{Point, Rectangle};

    #[test]
    fn computes_window_center() {
        let center = window_center(Rectangle::new((100, 200).into(), (800, 600).into()));
        assert_eq!(center, Point::from((500.0, 500.0)));
    }

    #[test]
    fn restores_maximized_window_proportionally_under_pointer() {
        let restore_geometry = Rectangle::new((50, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((640.0, 20.0)),
            Point::from((0, 0)),
            1280,
            restore_geometry,
        );
        assert_eq!(location, Point::from((340, 0)));
    }

    #[test]
    fn falls_back_to_saved_x_when_maximized_width_is_non_positive() {
        let restore_geometry = Rectangle::new((120, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((500.0, 40.0)),
            Point::from((10, 30)),
            0,
            restore_geometry,
        );
        assert_eq!(location, Point::from((120, 30)));
    }
}
