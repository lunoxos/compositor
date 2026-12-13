use std::collections::HashMap;

use smithay::{
    reexports::wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
    wayland::foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
};

use crate::compositor::Lucompositor;

pub(crate) struct ToplevelList {
    state: ForeignToplevelListState,
    handles: HashMap<WlSurface, ForeignToplevelHandle>,
}

impl ToplevelList {
    pub(crate) fn new(display_handle: &DisplayHandle) -> Self {
        Self {
            state: ForeignToplevelListState::new_with_filter::<Lucompositor>(
                display_handle,
                crate::compositor::state::client_is_unsandboxed,
            ),
            handles: HashMap::new(),
        }
    }

    pub(crate) fn add(&mut self, surface: &WlSurface, title: &str, app_id: &str) {
        if self.handles.contains_key(surface) {
            return;
        }
        let handle = self.state.new_toplevel::<Lucompositor>(title, app_id);
        self.handles.insert(surface.clone(), handle);
    }

    pub(crate) fn update(&mut self, surface: &WlSurface, title: &str, app_id: &str) {
        let Some(handle) = self.handles.get(surface) else {
            return;
        };
        if handle.title() == title && handle.app_id() == app_id {
            return;
        }
        handle.send_title(title);
        handle.send_app_id(app_id);
        handle.send_done();
    }

    pub(crate) fn remove(&mut self, surface: &WlSurface) {
        if let Some(handle) = self.handles.remove(surface) {
            self.state.remove_toplevel(&handle);
        }
    }

    pub(crate) fn surface_of(&self, handle: &ForeignToplevelHandle) -> Option<WlSurface> {
        self.handles
            .iter()
            .find(|(_, listed)| listed.matches(handle))
            .map(|(surface, _)| surface.clone())
    }
}

impl ForeignToplevelListHandler for Lucompositor {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevel_list.state
    }
}
