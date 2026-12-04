// src/handlers/mod.rs
mod compositor;
mod layer_shell;
mod xdg_shell;

use crate::Lucompositor;

//
// Wl Seat
//

use smithay::input::dnd::{DnDGrab, DndGrabHandler, GrabType, Source};
use smithay::input::pointer::Focus;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Serial;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::pointer_constraints::PointerConstraintsHandler;
use smithay::wayland::selection::primary_selection::{
    PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
};
use smithay::wayland::selection::{SelectionHandler, SelectionSource, SelectionTarget};
use smithay::wayland::selection::data_device::{
    DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus,
};
use std::{fs::File, io::Write, os::fd::OwnedFd};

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

//
// Wl Data Device
//

impl SelectionHandler for Lucompositor {
    type SelectionUserData = String;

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
        self.pending_clipboard_mime = source
            .as_ref()
            .and_then(|source| {
                source
                    .mime_types()
                    .into_iter()
                    .find(|mime_type| mime_type.starts_with("text/plain"))
            });

        if self.pending_clipboard_mime.is_none() && source.is_some() {
            tracing::warn!("clipboard source has no supported text/plain MIME type");
        }
        tracing::info!(
            selection = ?ty,
            mime_types = ?source.as_ref().map(|source| source.mime_types()),
            "Wayland client changed selection"
        );
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        text: &Self::SelectionUserData,
    ) {
        if ty != SelectionTarget::Clipboard {
            tracing::warn!(selection = ?ty, "unsupported compositor selection requested");
            return;
        }

        let text = text.clone();
        let byte_count = text.len();
        tracing::info!(%mime_type, byte_count, "serving cached clipboard text");
        std::thread::spawn(move || {
            let mut file = File::from(fd);
            if let Err(error) = file.write_all(text.as_bytes()) {
                tracing::error!(?error, %mime_type, "failed to serve cached clipboard text");
            }
        });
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
                let ptr = seat.get_pointer().unwrap();
                let start_data = ptr.grab_start_data().unwrap();

                // create a dnd grab to start the operation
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

//
// Wl Output & Xdg Output
//

impl OutputHandler for Lucompositor {}

smithay::delegate_dispatch2!(Lucompositor);
