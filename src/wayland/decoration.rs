use smithay::{
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::shell::xdg::{ToplevelSurface, decoration::XdgDecorationHandler},
};

use crate::compositor::Lucompositor;

/// Decorations are negotiated, not imposed.
///
/// We support both modes: server-side windows get a compositor-drawn frame, while
/// client-side windows (GTK and every other CSD toolkit) keep drawing their own
/// chrome and are left completely alone. A window without a decoration object never
/// gets a frame either, since by then the client is responsible for its decorations.
impl XdgDecorationHandler for Lucompositor {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        // Default to client-side until the client says otherwise; the answer rides on
        // the next configure instead of sending an extra one here.
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(Mode::ClientSide);
        });
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        // "No preference" means the compositor decides: we draw nothing, the client keeps CSD.
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(Mode::ClientSide);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn decoration_destroyed(&mut self, _toplevel: ToplevelSurface) {}
}
