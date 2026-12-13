use std::{os::fd::OwnedFd, process::Stdio};

use smithay::{
    desktop::Window,
    reexports::{
        calloop::LoopHandle,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::{
        selection::SelectionTarget,
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{
            Reorder, ResizeEdge as X11ResizeEdge, WmWindowProperty, XwmId,
            settings::Value as XSettingValue,
        },
    },
};

use crate::{
    compositor::Lucompositor,
    core::{
        settings::AppearanceSettings,
        window::grabs::resize_grab::ResizeEdge,
    },
};

pub(crate) fn apply_root_cursor(wm: &mut X11Wm, cursors: &crate::frames::cursor::CursorManager) {
    let Some(image) = cursors.theme_image(smithay::input::pointer::CursorIcon::Default) else {
        return;
    };
    let (Ok(width), Ok(height), Ok(xhot), Ok(yhot)) = (
        u16::try_from(image.width),
        u16::try_from(image.height),
        u16::try_from(image.xhot),
        u16::try_from(image.yhot),
    ) else {
        return;
    };
    if let Err(error) = wm.set_cursor(&image.pixels_rgba, (width, height).into(), (xhot, yhot).into()) {
        tracing::warn!(?error, "failed to set the Xwayland root cursor");
    }
}

pub(crate) fn apply_xsettings(wm: &mut X11Wm, appearance: &AppearanceSettings) {
    let settings: [(String, XSettingValue); 4] = [
        (
            "Net/ThemeName".to_string(),
            appearance.gtk_theme.clone().into(),
        ),
        (
            "Net/IconThemeName".to_string(),
            appearance.icon_theme.clone().into(),
        ),
        (
            "Gtk/CursorThemeName".to_string(),
            appearance.cursor_theme.clone().into(),
        ),
        (
            "Gtk/CursorThemeSize".to_string(),
            (appearance.cursor_size as i32).into(),
        ),
    ];
    if let Err(error) = wm.set_xsettings(settings.into_iter()) {
        tracing::warn!(?error, "failed to apply appearance settings to XSETTINGS");
    }
}

pub(crate) fn resize_edge_from_x11(edge: X11ResizeEdge) -> ResizeEdge {
    match edge {
        X11ResizeEdge::Top => ResizeEdge::TOP,
        X11ResizeEdge::Bottom => ResizeEdge::BOTTOM,
        X11ResizeEdge::Left => ResizeEdge::LEFT,
        X11ResizeEdge::Right => ResizeEdge::RIGHT,
        X11ResizeEdge::TopLeft => ResizeEdge::TOP_LEFT,
        X11ResizeEdge::TopRight => ResizeEdge::TOP_RIGHT,
        X11ResizeEdge::BottomLeft => ResizeEdge::BOTTOM_LEFT,
        X11ResizeEdge::BottomRight => ResizeEdge::BOTTOM_RIGHT,
    }
}

pub(crate) fn apply_configure_request(
    current: Rectangle<i32, Logical>,
    x: Option<i32>,
    y: Option<i32>,
    w: Option<u32>,
    h: Option<u32>,
) -> Rectangle<i32, Logical> {
    let mut geometry = current;
    if let Some(x) = x {
        geometry.loc.x = x;
    }
    if let Some(y) = y {
        geometry.loc.y = y;
    }
    if let Some(w) = w {
        geometry.size.w = (w as i32).max(1);
    }
    if let Some(h) = h {
        geometry.size.h = (h as i32).max(1);
    }
    geometry
}

impl XWaylandShellHandler for Lucompositor {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _xwm: XwmId, wl_surface: WlSurface, window: X11Surface) {
        if window.is_override_redirect() {
            return;
        }
        self.window_workspaces
            .entry(wl_surface.clone())
            .or_insert(self.active_workspace);
        self.record_window_mru(&wl_surface);
        self.toplevel_list.add(&wl_surface, &window.title(), &window.class());
        self.foreign_toplevel_state.new_toplevel::<Self>(
            wl_surface.clone(),
            window.title(),
            window.class(),
        );
        self.focus_window(&wl_surface);
    }
}

impl Lucompositor {
    fn element_for_x11(&self, window: &X11Surface) -> Option<Window> {
        self.all_windows()
            .find(|element| element.x11_surface() == Some(window))
    }

    fn x11_managed_surface(&self, window: &X11Surface) -> Option<WlSurface> {
        if window.is_override_redirect() {
            return None;
        }
        window.wl_surface()
    }

    fn forget_x11_window(&mut self, window: &X11Surface) {
        if let Some(surface) = self.x11_managed_surface(window) {
            self.destroy_window(&surface);
        }
        if let Some(element) = self.element_for_x11(window) {
            self.space.unmap_elem(&element);
        }
    }
}

impl XwmHandler for Lucompositor {
    fn ping_acked(&mut self, _xwm: XwmId, window: X11Surface, _timestamp: u32) {
        if let Some(surface) = window.wl_surface() {
            self.window_answered(&surface);
        }
    }

    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .expect("X11 window manager is not running")
    }

    fn allow_selection_access(&mut self, _xwm: XwmId, _selection: SelectionTarget) -> bool {
        true
    }

    fn send_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_type: String, fd: OwnedFd) {
        self.x11_wants_selection(selection, mime_type, fd);
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        self.x11_selection_changed(selection, mime_types);
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        self.x11_selection_cleared(selection);
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(error) = window.set_mapped(true) {
            tracing::warn!(?error, "failed to map X11 window");
            return;
        }

        let x11_window = Window::new_x11_window(window.clone());
        let size = window.last_configure().size;
        let location = self
            .new_window_location(&x11_window, size)
            .unwrap_or_else(|| (0, 0).into());
        self.space
            .map_element(x11_window.clone(), location, false);

        if let Err(error) = window.configure(Rectangle::new(location, size)) {
            tracing::warn!(?error, "failed to configure X11 window");
        }
        self.focus_window_from_pointer(x11_window, SERIAL_COUNTER.next_serial());
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let location = window.last_configure().loc;
        let x11_window = Window::new_x11_window(window);
        self.space.map_element(x11_window, location, true);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11_window(&window);
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11_window(&window);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let managed = self.x11_managed_surface(&window);
        let locked = managed.as_ref().is_some_and(|surface| {
            self.maximized_windows.contains_key(surface)
                || self.tiled_windows.contains_key(surface)
                || self.fullscreen_windows.contains_key(surface)
        });
        let current = window.last_configure();
        let geometry = if locked {
            current
        } else {
            apply_configure_request(current, x, y, w, h)
        };
        if let Err(error) = window.configure(geometry) {
            tracing::debug!(?error, "failed to answer X11 configure request");
        }
        if locked {
            return;
        }
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = element
            && self.space.element_location(&element) != Some(geometry.loc)
        {
            self.relocate_window(&element, geometry.loc);
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        if !window.is_override_redirect() {
            return;
        }
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = element {
            self.space.map_element(element, geometry.loc, false);
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        if !matches!(property, WmWindowProperty::Title | WmWindowProperty::Class) {
            return;
        }
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.toplevel_list.update(&surface, &window.title(), &window.class());
            self.foreign_toplevel_state
                .update_metadata(&surface, window.title(), window.class());
            self.switcher_refresh_titles();
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.maximize_window(&surface);
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.restore_maximized_window(&surface, None);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.fullscreen_window(&surface, None);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.leave_fullscreen(&surface);
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.minimize_window(&surface);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(surface) = self.x11_managed_surface(&window) {
            self.restore_window(&surface);
        }
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _button: u32,
        edges: X11ResizeEdge,
    ) {
        let Some(surface) = self.x11_managed_surface(&window) else {
            return;
        };
        let Some(start_data) = self.seat.get_pointer().and_then(|p| p.grab_start_data()) else {
            return;
        };
        self.begin_window_resize(
            &surface,
            start_data,
            resize_edge_from_x11(edges),
            SERIAL_COUNTER.next_serial(),
        );
    }

    fn move_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32) {
        let Some(surface) = self.x11_managed_surface(&window) else {
            return;
        };
        let Some(start_data) = self.seat.get_pointer().and_then(|p| p.grab_start_data()) else {
            return;
        };
        self.begin_window_move(&surface, start_data, SERIAL_COUNTER.next_serial());
    }

    fn disconnected(&mut self, _xwm: XwmId) {
        self.xwm = None;
        self.xdisplay = None;
        self.child_environment.remove("DISPLAY");
        tracing::warn!("Xwayland went away");
        self.schedule_xwayland_restart();
    }
}

impl Lucompositor {
    pub(crate) fn schedule_xwayland_restart(&mut self) {
        if self.xwayland_restart_pending || self.loop_signal_stopping {
            return;
        }
        self.xwayland_restart_pending = true;
        let delay = crate::compositor::spawn::restart_delay(self.xwayland_failures);
        self.xwayland_failures += 1;
        tracing::info!(?delay, "restarting Xwayland");
        let restart = self.handle.insert_source(
            smithay::reexports::calloop::timer::Timer::from_duration(delay),
            |_, _, state| {
                state.xwayland_restart_pending = false;
                let handle = state.handle.clone();
                if let Err(error) = state.start_xwayland(&handle) {
                    tracing::warn!(?error, "Xwayland did not restart");
                    state.schedule_xwayland_restart();
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            },
        );
        if let Err(error) = restart {
            self.xwayland_restart_pending = false;
            tracing::error!(error = %error.error, "could not schedule an Xwayland restart");
        }
    }

    pub fn start_xwayland(
        &mut self,
        handle: &LoopHandle<'static, Lucompositor>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let xwayland_env: Vec<(String, String)> = ["XCURSOR_THEME", "XCURSOR_SIZE"]
            .into_iter()
            .filter_map(|key| {
                self.child_environment
                    .get(key)
                    .map(|value| (key.to_string(), value.to_string()))
            })
            .collect();
        let (xwayland, client) = XWayland::spawn(
            &self.display_handle,
            None::<u32>,
            xwayland_env,
            std::iter::empty::<String>(),
            true,
            Stdio::null(),
            Stdio::null(),
            |_| (),
        )?;

        let display_number = xwayland.display_number();
        self.child_environment
            .set("DISPLAY", format!(":{display_number}"));

        let display_handle = self.display_handle.clone();
        let loop_handle = handle.clone();
        handle.insert_source(xwayland, move |event, _, state| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number,
            } => {
                match X11Wm::start_wm(
                    loop_handle.clone(),
                    &display_handle,
                    x11_socket,
                    client.clone(),
                ) {
                    Ok(mut xwm) => {
                        apply_xsettings(&mut xwm, &state.applied_appearance);
                        apply_root_cursor(&mut xwm, &state.cursor_manager);
                        state.xwm = Some(xwm);
                        state.xdisplay = Some(display_number);
                        tracing::info!(display_number, "Xwayland is ready");
                        state.xwayland_failures = 0;
                    }
                    Err(error) => {
                        tracing::error!(?error, "failed to start the X11 window manager")
                    }
                }
            }
            XWaylandEvent::Error => {
                state.child_environment.remove("DISPLAY");
                tracing::error!("Xwayland failed to start");
                state.schedule_xwayland_restart();
            }
        })?;

        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/xwayland.rs"]
mod tests;
