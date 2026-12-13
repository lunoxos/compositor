use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    desktop::{WindowSurfaceType, layer_map_for_output},
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::{
        Client, Resource,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    reexports::calloop::Interest,
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            add_blocker, add_pre_commit_hook, get_parent, is_sync_subsurface, with_states,
        },
        dmabuf::get_dmabuf,
        drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState},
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

impl DrmSyncobjHandler for Lucompositor {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj_state.as_mut()
    }
}

fn wait_for_buffer_before_commit(state: &mut Lucompositor, surface: &WlSurface) {
    let (acquire_point, dmabuf) = with_states(surface, |states| {
        let acquire_point = states
            .cached_state
            .get::<DrmSyncobjCachedState>()
            .pending()
            .acquire_point
            .clone();
        let dmabuf = states
            .cached_state
            .get::<SurfaceAttributes>()
            .pending()
            .buffer
            .as_ref()
            .and_then(|assignment| match assignment {
                BufferAssignment::NewBuffer(buffer) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            });
        (acquire_point, dmabuf)
    });
    let Some(dmabuf) = dmabuf else {
        return;
    };
    let Some(client) = surface.client() else {
        return;
    };
    if let Some(acquire_point) = acquire_point {
        match acquire_point.generate_blocker() {
            Ok((blocker, source)) => {
                let waiting = client.clone();
                let inserted = state.handle.insert_source(source, move |_, _, state| {
                    let display_handle = state.display_handle.clone();
                    state.client_compositor_state(&waiting).blocker_cleared(state, &display_handle);
                    Ok(())
                });
                if inserted.is_ok() {
                    add_blocker(surface, blocker);
                    return;
                }
            }
            Err(error) => tracing::debug!(%error, "cannot wait for the app's acquire point"),
        }
    }
    wait_for_implicit_fence(state, surface, &dmabuf, client);
}

fn wait_for_implicit_fence(
    state: &mut Lucompositor,
    surface: &WlSurface,
    dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
    client: Client,
) {
    let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) else {
        return;
    };
    let inserted = state.handle.insert_source(source, move |_, _, state| {
        let display_handle = state.display_handle.clone();
        state.client_compositor_state(&client).blocker_cleared(state, &display_handle);
        Ok(())
    });
    if inserted.is_ok() {
        add_blocker(surface, blocker);
    }
}

impl CompositorHandler for Lucompositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _, surface| wait_for_buffer_before_commit(state, surface));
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
            self.note_window_content(&root);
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
        self.apply_toplevel_icon(surface);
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
