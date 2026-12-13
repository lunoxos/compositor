pub mod clipboard;
pub mod compositor;
pub mod decoration;
pub mod dmabuf;
pub mod foreign_toplevel;
pub mod fractional_scale;
pub mod layer_shell;
pub mod output_management;
pub mod session;
pub mod shortcuts_inhibit;
pub mod text_input;
pub mod toplevel_list;
pub mod workspace;
pub mod xdg_activation;
pub mod xwayland;
pub mod xdg_shell;

use std::{os::fd::OwnedFd, sync::Arc};

use smithay::{
    input::{
        Seat, SeatHandler, SeatState,
        dnd::{DnDGrab, DndGrabHandler, GrabType, Source},
        pointer::{Focus, PointerHandle},
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Serial},
    wayland::{
        output::OutputHandler,
        pointer_constraints::{PointerConstraint, PointerConstraintsHandler, with_pointer_constraint},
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
    wayland::clipboard::CompositorSelection,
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

impl smithay::input::tablet::TabletSeatHandler for Lucompositor {
    type ToolFocus = WlSurface;
}

impl PointerConstraintsHandler for Lucompositor {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if let Some(origin) = self.surface_origin_under_pointer(surface, pointer) {
            self.activate_pointer_constraint(surface, pointer, pointer.current_location() - origin);
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let locked = with_pointer_constraint(surface, pointer, |constraint| {
            constraint.is_some_and(|constraint| {
                constraint.is_active() && matches!(&*constraint, PointerConstraint::Locked(_))
            })
        });
        if locked && let Some(origin) = self.surface_origin_under_pointer(surface, pointer) {
            pointer.set_location(origin + location);
        }
    }
}

impl SelectionHandler for Lucompositor {
    type SelectionUserData = CompositorSelection;

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        let mime_types = source.as_ref().map(|source| source.mime_types());
        tracing::debug!(selection = ?ty, ?mime_types, "Wayland client changed a selection");
        self.wayland_selection_changed(ty, mime_types);
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        data: &Self::SelectionUserData,
    ) {
        self.serve_compositor_selection(ty, mime_type, fd, data);
    }
}

impl DataDeviceHandler for Lucompositor {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}

impl smithay::wayland::selection::ext_data_control::DataControlHandler for Lucompositor {
    fn data_control_state(
        &mut self,
    ) -> &mut smithay::wayland::selection::ext_data_control::DataControlState {
        &mut self.ext_data_control_state
    }
}

impl smithay::wayland::selection::wlr_data_control::DataControlHandler for Lucompositor {
    fn data_control_state(
        &mut self,
    ) -> &mut smithay::wayland::selection::wlr_data_control::DataControlState {
        &mut self.wlr_data_control_state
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

impl smithay::wayland::xdg_foreign::XdgForeignHandler for Lucompositor {
    fn xdg_foreign_state(&mut self) -> &mut smithay::wayland::xdg_foreign::XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

impl smithay::wayland::xdg_toplevel_icon::XdgToplevelIconHandler for Lucompositor {}

impl smithay::wayland::xdg_system_bell::XdgSystemBellHandler for Lucompositor {
    fn ring(&mut self, _surface: Option<WlSurface>) {
        self.ring_bell();
    }
}

smithay::delegate_dispatch2!(Lucompositor);

#[cfg(test)]
#[path = "../../tests/protocols.rs"]
mod tests;
