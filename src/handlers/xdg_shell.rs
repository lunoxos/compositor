// src/handlers/xdg_shell.rs
use smithay::{
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space,
        Window, find_popup_root_surface, get_popup_toplevel_coords,
    },
    input::{
        Seat,
        pointer::{Focus, GrabStartData as PointerGrabStartData, MotionEvent},
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Resource,
            protocol::{wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};


use crate::{
    Lucompositor,
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
};

impl XdgShellHandler for Lucompositor {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let (title, app_id) = with_states(surface.wl_surface(), |states| {
            let attributes = states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .unwrap()
                .lock()
                .unwrap();
            (
                attributes.title.clone().unwrap_or_default(),
                attributes.app_id.clone().unwrap_or_default(),
            )
        });
        self.foreign_toplevel_state
            .new_toplevel::<Self>(surface.wl_surface().clone(), title, app_id);

        let window = Window::new_wayland_window(surface);
        let output = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .and_then(|location| self.space.output_under(location).next())
            .or_else(|| self.space.outputs().next());
        let location = match output.and_then(|output| self.space.output_geometry(output)) {
            Some(geometry) => geometry.loc,
            None => {
                tracing::warn!("new toplevel created without an available output");
                (0, 0).into()
            }
        };
        self.space.map_element(window, location, false);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        if self.fullscreen_windows.contains_key(&wl_surface) {
            self.leave_fullscreen(&surface);
        }
        let Some(window) = self
            .space
            .elements()
            .find(|window| window.toplevel().unwrap().wl_surface() == &wl_surface)
            .cloned()
        else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(window_geometry) = self.space.element_geometry(&window) else {
            return;
        };
        let window_center = Point::from((
            window_geometry.loc.x + window_geometry.size.w / 2,
            window_geometry.loc.y + window_geometry.size.h / 2,
        ))
        .to_f64();
        let output_geometry = self
            .space
            .output_under(window_center)
            .next()
            .or_else(|| self.space.outputs().next())
            .and_then(|output| self.space.output_geometry(output));
        let Some(output_geometry) = output_geometry else {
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

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.restore_maximized_window(&surface, None);
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        requested_output: Option<WlOutput>,
    ) {
        let wl_surface = surface.wl_surface().clone();
        let Some(window) = self
            .space
            .elements()
            .find(|window| window.toplevel().unwrap().wl_surface() == &wl_surface)
            .cloned()
        else {
            surface.send_configure();
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            surface.send_configure();
            return;
        };
        let Some(window_geometry) = self.space.element_geometry(&window) else {
            surface.send_configure();
            return;
        };
        let window_center = Point::from((
            window_geometry.loc.x + window_geometry.size.w / 2,
            window_geometry.loc.y + window_geometry.size.h / 2,
        ))
        .to_f64();
        let output = requested_output
            .as_ref()
            .and_then(|requested| {
                self.space
                    .outputs()
                    .find(|output| output.owns(requested))
                    .cloned()
            })
            .or_else(|| self.space.output_under(window_center).next().cloned())
            .or_else(|| self.space.outputs().next().cloned());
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
            .map(|fullscreen| fullscreen.window.toplevel().unwrap().wl_surface().clone())
            .filter(|fullscreen_surface| fullscreen_surface != &wl_surface);
        if let Some(replaced_surface) = replaced_surface {
            if let Some(previous) = self
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .find(|toplevel| toplevel.wl_surface() == &replaced_surface)
                .cloned()
            {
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
            crate::state::FullscreenWindow {
                window,
                output,
                restore_geometry,
                was_maximized,
            },
        );
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.leave_fullscreen(&surface);
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        self.minimize_window(surface.wl_surface());
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(error) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!(?error, "failed to track xdg popup");
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface();

        // Find the window in Space that owns this surface
        let window = self
            .space
            .elements()
            .find(|w| {
                w.toplevel()
                    .map(|t| t.wl_surface() == wl_surface)
                    .unwrap_or(false)
            })
            .cloned();

        if let Some(window) = window {
            self.space.unmap_elem(&window);
        }
        self.maximized_windows.remove(wl_surface);
        self.minimized_windows.remove(wl_surface);
        self.fullscreen_windows.remove(wl_surface);
        self.foreign_toplevel_state.remove_toplevel(wl_surface);

        self.focus_topmost_window();
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let window = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == wl_surface)
                .unwrap()
                .clone();
            let initial_window_location = self.space.element_location(&window).unwrap();

            let grab = MoveSurfaceGrab {
                start_data,
                window,
                initial_window_location,
                started: false,
            };

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let window = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == wl_surface)
                .unwrap()
                .clone();
            let initial_window_location = self.space.element_location(&window).unwrap();
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            tracing::warn!("ignoring popup grab for an unknown seat");
            return;
        };

        let popup_surface = surface.wl_surface().clone();
        let popup_client = popup_surface.client();
        let popup = PopupKind::Xdg(surface);
        let root = match find_popup_root_surface(&popup) {
            Ok(root) => root,
            Err(error) => {
                tracing::warn!(?error, "cannot find the root surface for popup grab");
                return;
            }
        };

        let mut grab = match self.popups.grab_popup(root, popup, &seat, serial) {
            Ok(grab) => grab,
            Err(error) => {
                tracing::warn!(?error, "failed to establish popup grab");
                return;
            }
        };

        let keyboard = seat.get_keyboard();
        let pointer = seat.get_pointer();
        let previous_serial = grab.previous_serial().unwrap_or(serial);
        let previous_pointer_serial = grab.previous_serial().unwrap_or_else(|| grab.serial());
        if let Some(pointer) = pointer.as_ref() {
            let foreign_grab = pointer.is_grabbed()
                && !pointer.has_grab(serial)
                && !pointer.has_grab(previous_pointer_serial)
                && pointer
                    .grab_start_data()
                    .and_then(|data| data.focus)
                    .and_then(|(focus, _): (WlSurface, Point<f64, Logical>)| focus.client())
                    .is_some_and(|holder| Some(&holder) != popup_client.as_ref());
            if foreign_grab {
                let _ = grab.ungrab(PopupUngrabStrategy::All);
                tracing::warn!("rejecting popup grab while pointer is grabbed by another client");
                return;
            }
        }

        if let Some(keyboard) = keyboard.as_ref() {
            let foreign_grab = keyboard.is_grabbed()
                && !keyboard.has_grab(serial)
                && !keyboard.has_grab(previous_serial)
                && keyboard
                    .current_focus()
                    .and_then(|focus: WlSurface| focus.client())
                    .is_some_and(|holder| Some(&holder) != popup_client.as_ref());
            if foreign_grab {
                let _ = grab.ungrab(PopupUngrabStrategy::All);
                tracing::warn!("rejecting popup grab while keyboard is grabbed by another client");
                return;
            }
        }

        self.popup_grab = Some(grab.clone());

        if let Some(keyboard) = keyboard {
            if keyboard.is_grabbed()
                && !keyboard.has_grab(serial)
                && !keyboard.has_grab(previous_serial)
            {
                // A dismissed popup's keyboard grab may remain until another input event.
                keyboard.unset_grab(self);
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }

        if let Some(pointer) = pointer {
            if pointer.is_grabbed()
                && !pointer.has_grab(serial)
                && !pointer.has_grab(previous_pointer_serial)
            {
                pointer.unset_grab(
                    self,
                    serial,
                    smithay::backend::input::InputTime::from_millis(0),
                );
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }
}

fn check_grab(
    seat: &Seat<Lucompositor>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Lucompositor>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    // If the focus was for a different surface, ignore the request.
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

/// Should be called on `WlSurface::commit`
pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    // Handle toplevel commits.
    if let Some(window) = space
        .elements()
        .find(|w| w.toplevel().unwrap().wl_surface() == surface)
        .cloned()
    {
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .unwrap()
                .lock()
                .unwrap()
                .initial_configure_sent
        });

        if !initial_configure_sent {
            window.toplevel().unwrap().send_configure();
        }
    }

    // Handle popup commits.
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    // NOTE: This should never fail as the initial configure is always
                    // allowed.
                    xdg.send_configure().expect("initial configure failed");
                }
            }
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

impl Lucompositor {
    pub(crate) fn popup_grab_targets_other_client(&self, surface: Option<&WlSurface>) -> bool {
        self.popup_grab
            .as_ref()
            .filter(|grab| !grab.has_ended())
            .is_some_and(|grab| {
                let grabbed_client = grab.current_grab().and_then(|surface| surface.client());
                let target_client = surface.and_then(|surface| surface.client());
                grabbed_client != target_client
            })
    }

    pub(crate) fn dismiss_popup_grab(&mut self, serial: Serial) {
        let Some(mut grab) = self.popup_grab.take() else {
            return;
        };
        if grab.has_ended() {
            return;
        }

        let _ = grab.ungrab(PopupUngrabStrategy::All);
        if let Some(pointer) = self.seat.get_pointer() {
            let matches_grab = pointer.has_grab(grab.serial())
                || grab
                    .previous_serial()
                    .is_some_and(|serial| pointer.has_grab(serial));
            if pointer.is_grabbed() && matches_grab {
                pointer.unset_grab(
                    self,
                    serial,
                    smithay::backend::input::InputTime::from_millis(0),
                );
            }
        }
    }

    fn leave_fullscreen(&mut self, surface: &ToplevelSurface) {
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
            if let Some(toplevel) = self
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .find(|toplevel| toplevel.wl_surface() == wl_surface)
                .cloned()
            {
                self.leave_fullscreen(&toplevel);
            }
        }
        let Some(window) = self
            .space
            .elements()
            .find(|window| window.toplevel().unwrap().wl_surface() == wl_surface)
            .cloned()
        else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let toplevel = window.toplevel().unwrap();

        window.set_activated(false);
        toplevel.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Suspended);
        });
        toplevel.send_pending_configure();

        self.space.unmap_elem(&window);
        self.minimized_windows.insert(
            wl_surface.clone(),
            crate::state::MinimizedWindow { window, location },
        );
        self.foreign_toplevel_state
            .set_minimized(wl_surface, true);
        self.foreign_toplevel_state
            .set_activated(wl_surface, false);

        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        let focus = self.surface_under(location);
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        let time = smithay::backend::input::InputTime::now();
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

        self.focus_topmost_window();
    }

    pub(crate) fn restore_window(&mut self, wl_surface: &WlSurface) {
        let Some(minimized) = self.minimized_windows.remove(wl_surface) else {
            return;
        };
        let toplevel = minimized.window.toplevel().unwrap();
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

        let Some(window) = self
            .space
            .elements()
            .find(|window| window.toplevel().unwrap().wl_surface() == wl_surface)
            .cloned()
        else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        self.space.map_element(window, location, true);
        self.focus_window(wl_surface);
    }

    fn focus_topmost_window(&mut self) {
        let focused = self
            .space
            .elements()
            .last()
            .and_then(|window| window.toplevel())
            .map(|toplevel| toplevel.wl_surface().clone());
        if let Some(surface) = focused.as_ref() {
            self.focus_window(surface);
        } else {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            self.dismiss_popup_grab(serial);
            self.seat
                .get_keyboard()
                .unwrap()
                .set_focus(self, Option::<WlSurface>::None, serial);
        }
    }

    fn focus_window(&mut self, wl_surface: &WlSurface) {
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        self.dismiss_popup_grab(serial);
        let keyboard = self.seat.get_keyboard().unwrap();

        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let toplevel = window.toplevel().unwrap();
            let activated = toplevel.wl_surface() == wl_surface;
            window.set_activated(activated);
            toplevel.send_pending_configure();
            self.foreign_toplevel_state
                .set_activated(toplevel.wl_surface(), activated);
        }
        keyboard.set_focus(self, Some(wl_surface.clone()), serial);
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

        let window = self
            .space
            .elements()
            .find(|window| window.toplevel().unwrap().wl_surface() == wl_surface)
            .cloned()?;
        let geometry = restore_geometry?;
        let location = if let Some(pointer) = pointer_location {
            let maximized_location = self.space.element_location(&window)?;
            let maximized_width = window.geometry().size.w;
            let x = if maximized_width > 0 {
                let relative_x = (pointer.x - maximized_location.x as f64)
                    .clamp(0.0, maximized_width as f64);
                pointer.x - relative_x / maximized_width as f64 * geometry.size.w as f64
            } else {
                geometry.loc.x as f64
            };
            Point::from((x.round() as i32, maximized_location.y))
        } else {
            geometry.loc
        };

        self.space.map_element(window, location, true);
        Some(location)
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self
            .space
            .elements()
            .find(|w| w.toplevel().unwrap().wl_surface() == &root)
        else {
            return;
        };

        let Some(window_geo) = self.space.element_geometry(window) else {
            return;
        };
        let window_center = Point::from((
            window_geo.loc.x + window_geo.size.w / 2,
            window_geo.loc.y + window_geo.size.h / 2,
        ))
        .to_f64();
        let output_geo = self
            .space
            .output_under(window_center)
            .next()
            .or_else(|| self.space.outputs().next())
            .and_then(|output| self.space.output_geometry(output));
        let Some(output_geo) = output_geo else {
            return;
        };

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
