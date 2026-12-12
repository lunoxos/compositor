use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{Resource, protocol::{wl_output::WlOutput, wl_surface::WlSurface}},
    },
    utils::Rectangle,
};

use crate::compositor::Lucompositor;

use super::super::{
    kind::{WindowStateUpdate, apply_window_state, managed_surface, set_tiled_states},
    types::FullscreenWindow,
};

impl Lucompositor {
    pub(crate) fn fullscreen_window(
        &mut self,
        wl_surface: &WlSurface,
        requested_output: Option<WlOutput>,
    ) {
        let reject = |state: &Self| {
            if let Some(toplevel) = state.toplevel_for_surface(wl_surface) {
                toplevel.send_configure();
            }
        };
        let Some(window) = self.window_for_surface(wl_surface) else {
            return reject(self);
        };
        let Some(location) = self.space.element_location(&window) else {
            return reject(self);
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
            return reject(self);
        };
        let Some(output_geometry) = self.space.output_geometry(&output) else {
            return reject(self);
        };

        let replaced_surface = self
            .fullscreen_window_for_output(&output)
            .and_then(|fullscreen| managed_surface(&fullscreen.window))
            .filter(|fullscreen_surface| fullscreen_surface != wl_surface);
        if let Some(replaced_surface) = replaced_surface {
            self.leave_fullscreen(&replaced_surface);
        }

        let tile_restore = self
            .tiled_windows
            .remove(wl_surface)
            .map(|tiled| tiled.restore_geometry);
        let existing = self.fullscreen_windows.remove(wl_surface);
        let was_maximized = existing
            .as_ref()
            .map(|fullscreen| fullscreen.was_maximized)
            .unwrap_or_else(|| self.maximized_windows.contains_key(wl_surface));
        let restore_geometry = existing
            .map(|fullscreen| fullscreen.restore_geometry)
            .or(tile_restore)
            .unwrap_or_else(|| Rectangle::new(location, window.geometry().size));

        if let Some(toplevel) = window.toplevel() {
            let client_output = self
                .display_handle
                .get_client(wl_surface.id())
                .ok()
                .and_then(|client| output.client_outputs(&client).next());
            toplevel.with_pending_state(|state| {
                state.states.unset(xdg_toplevel::State::Maximized);
                state.states.set(xdg_toplevel::State::Fullscreen);
                state.size = Some(output_geometry.size);
                state.fullscreen_output = client_output;
            });
            set_tiled_states(toplevel, None);
            toplevel.send_pending_configure();
        } else {
            apply_window_state(
                &window,
                WindowStateUpdate {
                    maximized: Some(false),
                    fullscreen: Some(true),
                    size: Some(Some(output_geometry.size)),
                    ..Default::default()
                },
            );
        }
        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space.map_element(window.clone(), output_geometry.loc, true);
        self.fullscreen_windows.insert(
            wl_surface.clone(),
            FullscreenWindow {
                window,
                output,
                restore_geometry,
                was_maximized,
            },
        );
    }

    pub(crate) fn leave_fullscreen(&mut self, wl_surface: &WlSurface) {
        let fullscreen = self.fullscreen_windows.remove(wl_surface);
        let Some(window) = fullscreen
            .as_ref()
            .map(|fullscreen| fullscreen.window.clone())
            .or_else(|| self.window_for_surface(wl_surface))
        else {
            return;
        };
        apply_window_state(
            &window,
            WindowStateUpdate {
                fullscreen: Some(false),
                maximized: Some(fullscreen.as_ref().is_some_and(|f| f.was_maximized)),
                size: Some(fullscreen.as_ref().map(|f| f.restore_geometry.size)),
                ..Default::default()
            },
        );
        if let Some(fullscreen) = fullscreen {
            tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
            self.space
                .map_element(window.clone(), fullscreen.restore_geometry.loc, true);
            self.sync_attached_children_positions(&window);
            self.raise_with_attached(&window);
        }
    }
}
