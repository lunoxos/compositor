pub mod clipboard;
pub mod compositor;
pub mod decoration;
pub mod foreign_toplevel;
pub mod fractional_scale;
pub mod layer_shell;
pub mod workspace;
pub mod xdg_activation;
pub mod xdg_shell;

use std::os::fd::OwnedFd;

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
    compositor::Lucompositor,
    wayland::clipboard::{ClipboardData, preferred_clipboard_mime, serve_selection},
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

        self.clipboard_capture = None;
        let mime_types = source
            .as_ref()
            .map(|source| source.mime_types())
            .unwrap_or_default();
        self.pending_clipboard_mime = preferred_clipboard_mime(&mime_types);

        if self.pending_clipboard_mime.is_none() && source.is_some() {
            tracing::warn!("clipboard source offers no usable MIME type");
        }
        tracing::info!(
            selection = ?ty,
            mime_types = ?mime_types,
            "Wayland client changed selection"
        );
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

        serve_selection(mime_type, fd, data);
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
                // lucompositor lacks touch handling
                source.cancel();
            }
        }
    }
}

impl OutputHandler for Lucompositor {}

smithay::delegate_dispatch2!(Lucompositor);
