// src/handlers/compositor.rs
use crate::{Lucompositor, grabs::resize_grab, state::ClientState};
use smithay::{
    desktop::{layer_map_for_output, WindowSurfaceType},
    backend::renderer::utils::on_commit_buffer_handler,
    reexports::wayland_server::{
        Client,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface,
            with_states,
        },
        shm::{ShmHandler, ShmState},
        shell::wlr_layer::LayerSurfaceData,
    },
};

use super::xdg_shell;

impl CompositorHandler for Lucompositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == &root)
            {
                window.on_commit();
            }
        };

        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        self.sync_toplevel_metadata(surface);
        resize_grab::handle_commit(&mut self.space, surface);

        // Handle layer surface commits and send the initial configure after the first commit.
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            if map
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
            {
                map.arrange();
                let initial_configure_sent = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<LayerSurfaceData>()
                        .unwrap()
                        .lock()
                        .unwrap()
                        .initial_configure_sent
                });
                if !initial_configure_sent {
                    if let Some(layer) =
                        map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    {
                        layer.layer_surface().send_configure();
                    }
                }
                break;
            }
        }
    }
}

impl BufferHandler for Lucompositor {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Lucompositor {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}
