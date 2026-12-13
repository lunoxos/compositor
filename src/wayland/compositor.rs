use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    desktop::{WindowSurfaceType, layer_map_for_output},
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::{
        Client,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            get_parent, is_sync_subsurface, with_states,
        },
        shell::wlr_layer::LayerSurfaceData,
        shm::{ShmHandler, ShmState},
    },
    xwayland::XWaylandClientData,
};

use crate::{
    compositor::{ClientState, Lucompositor},
    core::window::grabs::resize_grab,
};

use super::xdg_shell;

impl CompositorHandler for Lucompositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(state) = client.get_data::<ClientState>() {
            &state.compositor_state
        } else if let Some(state) = client.get_data::<XWaylandClientData>() {
            &state.compositor_state
        } else {
            panic!("Wayland client missing ClientState")
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        self.note_toplevel_buffer_change(surface);
        on_commit_buffer_handler::<Self>(surface);
        let preferred_scale = self.preferred_scale_for_surface(surface);
        super::fractional_scale::set_surface_preferred_scale(surface, preferred_scale);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            let prev_size = self
                .window_for_surface(&root)
                .map(|window| window.geometry().size);
            if let Some(window) = self.window_for_surface(&root) {
                window.on_commit();
            }
            self.place_new_window_if_ready(&root);
            if let Some(window) = self.window_for_surface(&root) {
                let current_parent = self.window_parent_surface(&window);
                let parent_changed = match self.window_parents.get(&root) {
                    Some(previous) => *previous != current_parent,
                    None => current_parent.is_some(),
                };
                self.window_parents.insert(root.clone(), current_parent);
                if self.settings.attach_modal_dialogs()
                    && (prev_size != Some(window.geometry().size) || parent_changed)
                {
                    self.sync_attached_position(&window);
                    self.sync_attached_children_positions(&window);
                }
            }
        };

        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        self.sync_toplevel_metadata(surface);
        resize_grab::handle_commit(&mut self.space, surface);

        if matches!(
            &self.cursor_status,
            CursorImageStatus::Surface(cursor_surface) if cursor_surface == surface
        ) {
            with_states(surface, |states| {
                let Some(mut cursor_attrs) = states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .and_then(|attrs| attrs.lock().ok())
                else {
                    return;
                };
                let buffer_delta = states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .buffer_delta
                    .take();
                if let Some(buffer_delta) = buffer_delta {
                    cursor_attrs.hotspot -= buffer_delta;
                }
            });
        }

        let mut zone_changed_on = None;
        let mut layer_committed = false;
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            if map
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
            {
                layer_committed = true;
                let zone_before = map.non_exclusive_zone();
                map.arrange();
                if map.non_exclusive_zone() != zone_before {
                    zone_changed_on = Some(output.clone());
                }
                let initial_configure_sent = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<LayerSurfaceData>()
                        .and_then(|data| data.lock().ok())
                        .is_some_and(|data| data.initial_configure_sent)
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
        if let Some(output) = zone_changed_on {
            self.resize_maximized_windows_for_output(&output);
        }
        if layer_committed {
            self.update_layer_keyboard_focus();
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
