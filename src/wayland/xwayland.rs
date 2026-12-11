use std::process::Stdio;

use smithay::{
    desktop::Window,
    reexports::{
        calloop::LoopHandle,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Rectangle, SERIAL_COUNTER},
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{Reorder, ResizeEdge as X11ResizeEdge, XwmId, settings::Value as XSettingValue},
    },
};

use crate::{compositor::Lucompositor, core::settings::AppearanceSettings};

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

impl XWaylandShellHandler for Lucompositor {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _xwm: XwmId, wl_surface: WlSurface, window: X11Surface) {
        self.window_workspaces
            .entry(wl_surface.clone())
            .or_insert(self.active_workspace);
        self.record_window_mru(&wl_surface);
        self.foreign_toplevel_state.new_toplevel::<Self>(
            wl_surface.clone(),
            window.title(),
            window.class(),
        );
        self.focus_window(&wl_surface);
    }
}

impl XwmHandler for Lucompositor {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .expect("X11 window manager is not running")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if window.set_mapped(true).is_err() {
            return;
        }

        let x11_window = Window::new_x11_window(window.clone());
        let size = x11_window.geometry().size;
        let location = self
            .new_window_location(&x11_window, size)
            .unwrap_or_else(|| (0, 0).into());
        self.space
            .map_element(x11_window.clone(), location, false);

        if let Some(surface) = window.wl_surface() {
            self.window_workspaces
                .insert(surface.clone(), self.active_workspace);
            self.record_window_mru(&surface);
        }

        let _ = window.configure(Rectangle::new(location, size));
        self.focus_window_from_pointer(x11_window, SERIAL_COUNTER.next_serial());
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let location = window.last_configure().loc;
        let x11_window = Window::new_x11_window(window);
        self.space.map_element(x11_window, location, true);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = element {
            self.space.unmap_elem(&element);
        }
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = element {
            if let Some(surface) = element.x11_surface().and_then(|surface| surface.wl_surface()) {
                self.destroy_window(&surface);
            } else {
                self.space.unmap_elem(&element);
            }
        } else if let Some(surface) = window.wl_surface() {
            self.destroy_window(&surface);
        }
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _x: Option<i32>,
        _y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let mut geometry = window.last_configure();
        if let Some(w) = w {
            geometry.size.w = w as i32;
        }
        if let Some(h) = h {
            geometry.size.h = h as i32;
        }
        let _ = window.configure(geometry);
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, smithay::utils::Logical>,
        _above: Option<u32>,
    ) {
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = element {
            self.space.map_element(element, geometry.loc, false);
        }
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _edges: X11ResizeEdge,
    ) {
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    fn disconnected(&mut self, _xwm: XwmId) {
        self.xwm = None;
        self.xdisplay = None;
    }
}

impl Lucompositor {
    pub fn start_xwayland(
        &mut self,
        handle: &LoopHandle<'static, Lucompositor>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (xwayland, client) = XWayland::spawn(
            &self.display_handle,
            None::<u32>,
            std::iter::empty::<(String, String)>(),
            std::iter::empty::<String>(),
            true,
            Stdio::null(),
            Stdio::null(),
            |_| (),
        )?;

        let display_number = xwayland.display_number();
        unsafe {
            std::env::set_var("DISPLAY", format!(":{display_number}"));
        }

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
                        let appearance = state.settings.appearance();
                        apply_xsettings(&mut xwm, &appearance);
                        state.xwm = Some(xwm);
                        state.xdisplay = Some(display_number);
                        tracing::info!(display_number, "Xwayland is ready");
                    }
                    Err(error) => {
                        tracing::error!(?error, "failed to start the X11 window manager")
                    }
                }
            }
            XWaylandEvent::Error => tracing::error!("Xwayland failed to start"),
        })?;

        Ok(())
    }
}

