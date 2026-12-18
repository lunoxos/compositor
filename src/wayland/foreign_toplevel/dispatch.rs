use smithay::{
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, New, backend::ClientId,
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::{
    ForeignToplevelHandle, ForeignToplevelManagementHandler, ForeignToplevelManagerData,
};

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

    fn can_view(&self, client: &Client) -> bool {
        crate::compositor::state::client_is_unsandboxed(client)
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
            zwlr_foreign_toplevel_handle_v1::Request::SetMaximized => {
                state.maximize_toplevel(&surface);
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMaximized => {
                state.unmaximize_toplevel(&surface);
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetRectangle {
                surface: panel,
                x,
                y,
                width,
                height,
            } => {
                let rectangle = (width > 0 && height > 0)
                    .then(|| smithay::utils::Rectangle::new((x, y).into(), (width, height).into()));
                super::set_minimize_rectangle(&surface, rectangle.map(|rectangle| (panel, rectangle)));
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
