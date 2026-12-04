use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use smithay::{
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
            backend::{ClientId, GlobalId},
            protocol::wl_surface::WlSurface,
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::compositor::Lucompositor;

pub trait ForeignToplevelManagementHandler: 'static {
    fn foreign_toplevel_state(&mut self) -> &mut ForeignToplevelManagementState;
    fn activate_toplevel(&mut self, surface: &WlSurface);
    fn minimize_toplevel(&mut self, surface: &WlSurface);
    fn restore_toplevel(&mut self, surface: &WlSurface);
    fn close_toplevel(&mut self, surface: &WlSurface);
}

#[derive(Debug, Clone, Copy)]
pub struct ForeignToplevelManagerData;

#[derive(Debug)]
struct ForeignToplevelInner {
    surface: WlSurface,
    title: String,
    app_id: String,
    minimized: bool,
    activated: bool,
    closed: bool,
    instances: Vec<Weak<ZwlrForeignToplevelHandleV1>>,
}

#[derive(Debug, Clone)]
pub struct ForeignToplevelHandle {
    inner: Arc<Mutex<ForeignToplevelInner>>,
}

impl ForeignToplevelHandle {
    fn new(surface: WlSurface, title: String, app_id: String) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ForeignToplevelInner {
                surface,
                title,
                app_id,
                minimized: false,
                activated: false,
                closed: false,
                instances: Vec::new(),
            })),
        }
    }

    fn lock_inner(&self) -> Option<MutexGuard<'_, ForeignToplevelInner>> {
        match self.inner.lock() {
            Ok(guard) => Some(guard),
            Err(error) => {
                tracing::error!(?error, "foreign toplevel handle mutex poisoned");
                None
            }
        }
    }

    fn resources(&self) -> Vec<ZwlrForeignToplevelHandleV1> {
        let Some(mut inner) = self.lock_inner() else {
            return Vec::new();
        };
        inner.instances.retain(|handle| handle.upgrade().is_ok());
        inner
            .instances
            .iter()
            .filter_map(|handle| handle.upgrade().ok())
            .collect()
    }

    fn init_instance(&self, resource: ZwlrForeignToplevelHandleV1) {
        let Some(mut inner) = self.lock_inner() else {
            return;
        };
        resource.title(inner.title.clone());
        resource.app_id(inner.app_id.clone());
        resource.state(encode_states(inner.minimized, inner.activated));
        if resource.version() >= 3 {
            resource.parent(None);
        }
        resource.done();
        inner.instances.push(resource.downgrade());
    }

    fn remove_instance(&self, resource: &ZwlrForeignToplevelHandleV1) {
        if let Some(mut inner) = self.lock_inner() {
            inner.instances.retain(|instance| instance != resource);
        }
    }

    fn surface(&self) -> Option<WlSurface> {
        self.lock_inner().map(|inner| inner.surface.clone())
    }

    fn send_metadata(&self, title: String, app_id: String) {
        let Some(mut inner) = self.lock_inner() else {
            return;
        };
        if inner.closed || (inner.title == title && inner.app_id == app_id) {
            return;
        }

        let title_changed = inner.title != title;
        let app_id_changed = inner.app_id != app_id;
        inner.title = title.clone();
        inner.app_id = app_id.clone();
        drop(inner);

        for resource in self.resources() {
            if title_changed {
                resource.title(title.clone());
            }
            if app_id_changed {
                resource.app_id(app_id.clone());
            }
            resource.done();
        }
    }

    fn set_minimized(&self, minimized: bool) {
        let Some(mut inner) = self.lock_inner() else {
            return;
        };
        if inner.closed || inner.minimized == minimized {
            return;
        }
        inner.minimized = minimized;
        let activated = inner.activated;
        drop(inner);
        self.send_state(minimized, activated);
    }

    fn set_activated(&self, activated: bool) {
        let Some(mut inner) = self.lock_inner() else {
            return;
        };
        if inner.closed || inner.activated == activated {
            return;
        }
        inner.activated = activated;
        let minimized = inner.minimized;
        drop(inner);
        self.send_state(minimized, activated);
    }

    fn send_state(&self, minimized: bool, activated: bool) {
        for resource in self.resources() {
            resource.state(encode_states(minimized, activated));
            resource.done();
        }
    }

    fn send_closed(&self) {
        let Some(mut inner) = self.lock_inner() else {
            return;
        };
        if inner.closed {
            return;
        }
        inner.closed = true;
        drop(inner);
        for resource in self.resources() {
            resource.closed();
        }
    }
}

fn encode_states(minimized: bool, activated: bool) -> Vec<u8> {
    let mut states = Vec::with_capacity(8);
    for state in [minimized.then_some(1_u32), activated.then_some(2_u32)]
        .into_iter()
        .flatten()
    {
        states.extend_from_slice(&state.to_ne_bytes());
    }
    states
}

#[derive(Debug)]
pub struct ForeignToplevelManagementState {
    global: GlobalId,
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    toplevels: HashMap<WlSurface, ForeignToplevelHandle>,
    display_handle: DisplayHandle,
}

impl ForeignToplevelManagementState {
    pub fn new<D>(display_handle: &DisplayHandle) -> Self
    where
        D: ForeignToplevelManagementHandler
            + GlobalDispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelManagerData>,
    {
        let global = display_handle.create_global::<D, ZwlrForeignToplevelManagerV1, _>(
            3,
            ForeignToplevelManagerData,
        );
        Self {
            global,
            managers: Vec::new(),
            toplevels: HashMap::new(),
            display_handle: display_handle.clone(),
        }
    }

    pub fn global(&self) -> GlobalId {
        self.global.clone()
    }

    pub fn new_toplevel<D>(&mut self, surface: WlSurface, title: String, app_id: String)
    where
        D: ForeignToplevelManagementHandler
            + Dispatch<ZwlrForeignToplevelHandleV1, ForeignToplevelHandle>,
    {
        let handle = ForeignToplevelHandle::new(surface.clone(), title, app_id);
        self.broadcast_new_toplevel::<D>(&handle);
        self.toplevels.insert(surface, handle);
    }

    fn broadcast_new_toplevel<D>(&mut self, handle: &ForeignToplevelHandle)
    where
        D: ForeignToplevelManagementHandler
            + Dispatch<ZwlrForeignToplevelHandleV1, ForeignToplevelHandle>,
    {
        self.managers.retain(|manager| manager.is_alive());
        for manager in &self.managers {
            let Ok(client) = self.display_handle.get_client(manager.id()) else {
                continue;
            };
            if let Ok(resource) = client.create_resource::<ZwlrForeignToplevelHandleV1, _, D>(
                &self.display_handle,
                manager.version(),
                handle.clone(),
            ) {
                manager.toplevel(&resource);
                handle.init_instance(resource);
            }
        }
    }

    fn bind_manager<D>(&mut self, client: &Client, manager: ZwlrForeignToplevelManagerV1)
    where
        D: ForeignToplevelManagementHandler
            + Dispatch<ZwlrForeignToplevelHandleV1, ForeignToplevelHandle>,
    {
        for handle in self.toplevels.values() {
            if let Ok(resource) = client.create_resource::<ZwlrForeignToplevelHandleV1, _, D>(
                &self.display_handle,
                manager.version(),
                handle.clone(),
            ) {
                manager.toplevel(&resource);
                handle.init_instance(resource);
            }
        }
        self.managers.push(manager);
    }

    pub fn remove_toplevel(&mut self, surface: &WlSurface) {
        if let Some(handle) = self.toplevels.remove(surface) {
            handle.send_closed();
        }
    }

    pub fn update_metadata(&mut self, surface: &WlSurface, title: String, app_id: String) {
        if let Some(handle) = self.toplevels.get(surface) {
            handle.send_metadata(title, app_id);
        }
    }

    pub fn set_minimized(&mut self, surface: &WlSurface, minimized: bool) {
        if let Some(handle) = self.toplevels.get(surface) {
            handle.set_minimized(minimized);
        }
    }

    pub fn set_activated(&mut self, surface: &WlSurface, activated: bool) {
        if let Some(handle) = self.toplevels.get(surface) {
            handle.set_activated(activated);
        }
    }
}

impl ForeignToplevelManagementHandler for Lucompositor {
    fn foreign_toplevel_state(&mut self) -> &mut ForeignToplevelManagementState {
        &mut self.foreign_toplevel_state
    }

    fn activate_toplevel(&mut self, surface: &WlSurface) {
        self.activate_window(surface);
    }

    fn minimize_toplevel(&mut self, surface: &WlSurface) {
        self.minimize_window(surface);
    }

    fn restore_toplevel(&mut self, surface: &WlSurface) {
        self.restore_window(surface);
    }

    fn close_toplevel(&mut self, surface: &WlSurface) {
        self.close_window(surface);
    }
}

impl Lucompositor {
    pub(crate) fn sync_toplevel_metadata(&mut self, surface: &WlSurface) {
        if !self
            .xdg_shell_state
            .toplevel_surfaces()
            .iter()
            .any(|toplevel| toplevel.wl_surface() == surface)
        {
            return;
        }
        let Some((title, app_id)) = smithay::wayland::compositor::with_states(surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .map(|attributes| {
                    (
                        attributes.title.clone().unwrap_or_default(),
                        attributes.app_id.clone().unwrap_or_default(),
                    )
                })
        }) else {
            return;
        };
        self.foreign_toplevel_state
            .update_metadata(surface, title, app_id);
    }
}

impl<D: ForeignToplevelManagementHandler> GlobalDispatch2<ZwlrForeignToplevelManagerV1, D>
    for ForeignToplevelManagerData
where
    D: Dispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelManagerData>
        + Dispatch<ZwlrForeignToplevelHandleV1, ForeignToplevelHandle>,
{
    fn bind(
        &self,
        state: &mut D,
        _display_handle: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        data_init: &mut DataInit<'_, D>,
    ) {
        let manager = data_init.init(resource, ForeignToplevelManagerData);
        state
            .foreign_toplevel_state()
            .bind_manager::<D>(client, manager);
    }
}

impl<D: ForeignToplevelManagementHandler> Dispatch2<ZwlrForeignToplevelManagerV1, D>
    for ForeignToplevelManagerData
where
    D: Dispatch<ZwlrForeignToplevelHandleV1, ForeignToplevelHandle>,
{
    fn request(
        &self,
        state: &mut D,
        _client: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            zwlr_foreign_toplevel_manager_v1::Request::Stop => {
                manager.finished();
                state
                    .foreign_toplevel_state()
                    .managers
                    .retain(|instance| instance != manager);
            }
            _ => {}
        }
    }

    fn destroyed(
        &self,
        state: &mut D,
        _client: ClientId,
        manager: &ZwlrForeignToplevelManagerV1,
    ) {
        state
            .foreign_toplevel_state()
            .managers
            .retain(|instance| instance != manager);
    }
}

impl<D: ForeignToplevelManagementHandler> Dispatch2<ZwlrForeignToplevelHandleV1, D>
    for ForeignToplevelHandle
{
    fn request(
        &self,
        state: &mut D,
        _client: &Client,
        _resource: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        let Some(surface) = self.surface() else {
            return;
        };
        match request {
            zwlr_foreign_toplevel_handle_v1::Request::SetMinimized => {
                state.minimize_toplevel(&surface);
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMinimized => {
                state.restore_toplevel(&surface);
            }
            zwlr_foreign_toplevel_handle_v1::Request::Activate { .. } => {
                state.activate_toplevel(&surface);
            }
            zwlr_foreign_toplevel_handle_v1::Request::Close => {
                state.close_toplevel(&surface);
            }
            _ => {}
        }
    }

    fn destroyed(
        &self,
        _state: &mut D,
        _client: ClientId,
        resource: &ZwlrForeignToplevelHandleV1,
    ) {
        self.remove_instance(resource);
    }
}
