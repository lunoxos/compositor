use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{Resource, protocol::wl_output::WlOutput},
    },
    utils::Rectangle,
    wayland::shell::xdg::ToplevelSurface,
};

use crate::compositor::Lucompositor;

use super::super::types::FullscreenWindow;
use super::set_tiled_states;

impl Lucompositor {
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

        let tile_restore = self
            .tiled_windows
            .remove(&wl_surface)
            .map(|tiled| tiled.restore_geometry);
        let existing = self.fullscreen_windows.remove(&wl_surface);
        let was_maximized = existing
            .as_ref()
            .map(|fullscreen| fullscreen.was_maximized)
            .unwrap_or_else(|| self.maximized_windows.contains_key(&wl_surface));
        let restore_geometry = existing
            .map(|fullscreen| fullscreen.restore_geometry)
            .or(tile_restore)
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
        set_tiled_states(surface, None);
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
            let window = fullscreen.window;
            self.space
                .map_element(window.clone(), fullscreen.restore_geometry.loc, true);
            self.sync_attached_children_positions(&window);
            self.raise_with_attached(&window);
        }
        surface.send_pending_configure();
    }
}
