use smithay::{
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space,
        Window, WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords,
        layer_map_for_output,
    },
    input::{
        Seat,
        pointer::{Focus, GrabStartData as PointerGrabStartData},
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
    compositor::Lucompositor,
    core::window::{
        grabs::{MoveSurfaceGrab, ResizeSurfaceGrab, resize_grab::ResizeEdge},
        managed_surface,
    },
};

impl XdgShellHandler for Lucompositor {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let (title, app_id) = toplevel_metadata(surface.wl_surface()).unwrap_or_default();
        self.toplevel_list.add(surface.wl_surface(), &title, &app_id);
        self.foreign_toplevel_state
            .new_toplevel::<Self>(surface.wl_surface().clone(), title, app_id);

        self.map_new_window(surface);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        tracing::debug!("app asked: maximize_request");
        if self.window_for_surface(surface.wl_surface()).is_none() {
            surface.send_configure();
            return;
        }
        self.maximize_window(surface.wl_surface());
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        tracing::debug!("app asked: unmaximize_request");
        if self.window_for_surface(surface.wl_surface()).is_none() {
            surface.send_configure();
            return;
        }
        self.restore_maximized_window(surface.wl_surface(), None);
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        requested_output: Option<WlOutput>,
    ) {
        tracing::debug!("app asked: fullscreen_request");
        self.fullscreen_window(surface.wl_surface(), requested_output);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        tracing::debug!("app asked: unfullscreen_request");
        if self.window_for_surface(surface.wl_surface()).is_none() {
            surface.send_configure();
            return;
        }
        self.leave_fullscreen(surface.wl_surface());
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        tracing::debug!("app asked: minimize_request");
        self.minimize_window(surface.wl_surface());
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(error) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!(?error, "failed to track xdg popup");
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.destroy_window(surface.wl_surface());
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

    fn client_pong(&mut self, client: smithay::wayland::shell::xdg::ShellClient) {
        self.shell_client_answered(&client);
    }

    fn show_window_menu(
        &mut self,
        surface: ToplevelSurface,
        _seat: wl_seat::WlSeat,
        _serial: Serial,
        location: smithay::utils::Point<i32, smithay::utils::Logical>,
    ) {
        tracing::debug!("app asked: show_window_menu");
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(origin) = self.space.element_location(&window) else {
            return;
        };
        let at = (origin + location).to_f64();
        self.show_window_menu(&window, at);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        tracing::debug!("app asked: move_request");
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            self.begin_window_move(wl_surface, start_data, serial);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        tracing::debug!("app asked: resize_request");
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            self.begin_window_resize(wl_surface, start_data, edges.into(), serial);
        }
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.return_focus_after_panel_popup(&surface);
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        tracing::debug!("app asked: grab");
        if self.is_locked() {
            surface.send_popup_done();
            return;
        }
        let Some(seat) = Seat::from_resource(&seat) else {
            tracing::warn!("ignoring popup grab for an unknown seat");
            return;
        };

        let popup_surface = surface.wl_surface().clone();
        let popup_client = popup_surface.client();
        let from_painter = popup_client
            .as_ref()
            .and_then(|client| client.get_credentials(&self.display_handle).ok())
            .is_some_and(|credentials| self.gtk_frames.is_painter(credentials.pid));
        let popup = PopupKind::Xdg(surface);
        let root = match find_popup_root_surface(&popup) {
            Ok(root) => root,
            Err(error) => {
                tracing::warn!(?error, "cannot find the root surface for popup grab");
                return;
            }
        };

        let starts_panel_grab = self.window_for_surface(&root).is_none()
            && self.popup_grab.as_ref().is_none_or(|grab| grab.has_ended());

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
            if foreign_grab && !from_painter {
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
            if foreign_grab && !from_painter {
                let _ = grab.ungrab(PopupUngrabStrategy::All);
                tracing::warn!("rejecting popup grab while keyboard is grabbed by another client");
                return;
            }
        }

        self.popup_grab = Some(grab.clone());

        if let Some(keyboard) = keyboard {
            if starts_panel_grab {
                self.popup_return_focus = keyboard
                    .current_focus()
                    .filter(|focus| self.window_for_surface(focus).is_some());
            }
            if keyboard.is_grabbed()
                && !keyboard.has_grab(serial)
                && !keyboard.has_grab(previous_serial)
            {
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

    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

pub(crate) fn toplevel_metadata(surface: &WlSurface) -> Option<(String, String)> {
    with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|data| data.lock().ok())
            .map(|attributes| {
                (
                    attributes.title.clone().unwrap_or_default(),
                    attributes.app_id.clone().unwrap_or_default(),
                )
            })
    })
}

pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    if let Some(window) = space
        .elements()
        .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
        .cloned()
    {
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.initial_configure_sent)
        });

        if !initial_configure_sent {
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_configure();
            }
        }
    }

    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    if let Err(error) = xdg.send_configure() {
                        tracing::warn!(?error, "failed to send initial popup configure");
                    }
                }
            }
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

impl Lucompositor {
    pub(crate) fn begin_window_move(
        &mut self,
        wl_surface: &WlSurface,
        start_data: PointerGrabStartData<Lucompositor>,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let window = if self.settings.attach_modal_dialogs() {
            self.root_parent_window(&window)
        } else {
            window
        };
        if managed_surface(&window).is_some_and(|surface| self.fullscreen_windows.contains_key(&surface)) {
            return;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        self.raise_with_attached(&window);
        let grab = MoveSurfaceGrab::new(start_data, window, initial_window_location);
        pointer.set_grab(self, grab, serial, Focus::Clear);
        self.show_grab_cursor(smithay::input::pointer::CursorIcon::Grabbing);
    }

    pub(crate) fn begin_window_resize(
        &mut self,
        wl_surface: &WlSurface,
        start_data: PointerGrabStartData<Lucompositor>,
        edges: ResizeEdge,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        if self.fullscreen_windows.contains_key(wl_surface)
            || self.maximized_windows.contains_key(wl_surface)
        {
            return;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        let initial_window_size = window.geometry().size;
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });
            toplevel.send_pending_configure();
        }
        let grab = ResizeSurfaceGrab::start(
            start_data,
            window,
            edges,
            Rectangle::new(initial_window_location, initial_window_size),
        );
        pointer.set_grab(self, grab, serial, Focus::Clear);
        self.show_grab_cursor(crate::core::pointer::resize_cursor_icon(edges));
    }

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

    fn return_focus_after_panel_popup(&mut self, popup: &PopupSurface) {
        let is_outermost = popup
            .get_parent_surface()
            .is_some_and(|parent| self.popups.find_popup(&parent).is_none());
        if !is_outermost {
            return;
        }
        let Some(previous) = self.popup_return_focus.take() else {
            return;
        };

        if let Some(grab) = self.popup_grab.take()
            && let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.has_grab(grab.serial())
        {
            keyboard.unset_grab(self);
        }
        if previous.is_alive() && self.window_for_surface(&previous).is_some() {
            self.focus_window(&previous);
        } else {
            self.focus_topmost_window();
        }
    }

    pub(crate) fn dismiss_popup_grab(&mut self, serial: Serial) {
        self.popup_return_focus = None;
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

    fn popup_root_geometry(
        &self,
        root: &WlSurface,
    ) -> Option<(Rectangle<i32, Logical>, Rectangle<i32, Logical>)> {
        if let Some(window) = self.window_for_surface(root) {
            return Some((
                self.space.element_geometry(&window)?,
                self.output_geometry_for_window(&window)?,
            ));
        }
        self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let layer = map.layer_for_surface(root, WindowSurfaceType::TOPLEVEL)?;
            let layer_geometry = map.layer_geometry(layer)?;
            let output_geometry = self.space.output_geometry(output)?;
            Some((
                Rectangle::new(output_geometry.loc + layer_geometry.loc, layer_geometry.size),
                output_geometry,
            ))
        })
    }

    pub(crate) fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some((root_geometry, output_geometry)) = self.popup_root_geometry(&root) else {
            return;
        };

        let mut target = output_geometry;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= root_geometry.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

impl smithay::wayland::shell::xdg::dialog::XdgDialogHandler for Lucompositor {
    fn dialog_hint_changed(
        &mut self,
        toplevel: ToplevelSurface,
        hint: smithay::wayland::shell::xdg::dialog::ToplevelDialogHint,
    ) {
        tracing::debug!(?hint, "app changed its dialog kind");
        let Some(window) = self.window_for_surface(toplevel.wl_surface()) else {
            return;
        };
        if self.is_attached_dialog(&window) {
            self.sync_attached_position(&window);
            self.raise_with_attached(&window);
        }
    }
}
