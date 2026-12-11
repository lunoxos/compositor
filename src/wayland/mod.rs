pub mod clipboard;
pub mod compositor;
pub mod decoration;
pub mod foreign_toplevel;
pub mod fractional_scale;
pub mod layer_shell;
pub mod workspace;
pub mod xdg_activation;
pub mod xwayland;
pub mod xdg_shell;

use std::{os::fd::OwnedFd, sync::Arc};

use smithay::{
    input::{
        Seat, SeatHandler, SeatState,
        dnd::{DnDGrab, DndGrabHandler, GrabType, Source},
        pointer::Focus,
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::{
        output::OutputHandler,
        pointer_constraints::PointerConstraintsHandler,
        security_context::{
            SecurityContext, SecurityContextHandler, SecurityContextListenerSource,
        },
        selection::{
            SelectionHandler, SelectionSource, SelectionTarget,
            data_device::{
                DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus,
            },
            primary_selection::{
                PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
            },
        },
    },
};

use crate::{
    compositor::{ClientState, Lucompositor},
    wayland::clipboard::ClipboardData,
};

impl SeatHandler for Lucompositor {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Lucompositor> {
        &mut self.seat_state
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        if self.cursor_status != image {
            tracing::debug!(?image, "cursor image updated");
        }
        self.cursor_status = image;
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        self.restore_clipboard_if_orphaned();
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
    }
}

impl PointerConstraintsHandler for Lucompositor {}

impl SelectionHandler for Lucompositor {
    type SelectionUserData = ClipboardData;

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }
        let mime_types = source.as_ref().map(|source| source.mime_types());
        tracing::debug!(?mime_types, "Wayland client changed the clipboard");
        self.clipboard_selection_changed(mime_types);
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        data: &Self::SelectionUserData,
    ) {
        if ty != SelectionTarget::Clipboard {
            tracing::warn!(selection = ?ty, "unsupported compositor selection requested");
            return;
        }

        self.serve_clipboard(mime_type, fd, data);
    }
}

impl DataDeviceHandler for Lucompositor {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}

impl PrimarySelectionHandler for Lucompositor {
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.primary_selection_state
    }
}

impl DndGrabHandler for Lucompositor {}
impl WaylandDndGrabHandler for Lucompositor {
    fn dnd_requested<S: Source>(
        &mut self,
        source: S,
        _icon: Option<WlSurface>,
        seat: Seat<Self>,
        serial: Serial,
        type_: GrabType,
    ) {
        match type_ {
            GrabType::Pointer => {
                let Some(ptr) = seat.get_pointer() else {
                    source.cancel();
                    return;
                };
                let Some(start_data) = ptr.grab_start_data() else {
                    source.cancel();
                    return;
                };

                let grab = DnDGrab::new_pointer(&self.display_handle, start_data, source, seat);
                ptr.set_grab(self, grab, serial, Focus::Keep);
            }
            GrabType::Touch => {
                source.cancel();
            }
        }
    }
}

impl OutputHandler for Lucompositor {}

impl SecurityContextHandler for Lucompositor {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        tracing::info!(
            sandbox = ?context.sandbox_engine,
            app_id = ?context.app_id,
            "sandboxed client socket created"
        );
        let result = self.handle.insert_source(source, move |stream, _, state| {
            let client_state = ClientState {
                security_context: Some(context.clone()),
                disconnect_ping: Some(state.client_disconnect_ping.clone()),
                ..ClientState::default()
            };
            if let Err(error) = state
                .display_handle
                .insert_client(stream, Arc::new(client_state))
            {
                tracing::warn!(?error, "failed to accept sandboxed Wayland client");
            }
        });
        if let Err(error) = result {
            tracing::warn!(error = %error.error, "failed to listen on sandboxed client socket");
        }
    }
}

smithay::delegate_dispatch2!(Lucompositor);

#[cfg(test)]
#[path = "../../tests/protocols.rs"]
mod tests;
