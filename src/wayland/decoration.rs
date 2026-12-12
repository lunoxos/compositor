use std::cell::Cell;

use smithay::{
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::{
        compositor::with_states,
        shell::xdg::{ToplevelSurface, decoration::XdgDecorationHandler},
    },
};

use crate::compositor::Lucompositor;

pub fn negotiated_decoration_mode(requested: Option<Mode>, disable_server_side: bool) -> Mode {
    if disable_server_side {
        return Mode::ClientSide;
    }
    requested.unwrap_or(Mode::ServerSide)
}

struct RequestedDecoration(Cell<Option<Mode>>);

fn remember_request(toplevel: &ToplevelSurface, requested: Option<Mode>) {
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .insert_if_missing(|| RequestedDecoration(Cell::new(None)));
        if let Some(stored) = states.data_map.get::<RequestedDecoration>() {
            stored.0.set(requested);
        }
    });
}

fn remembered_request(toplevel: &ToplevelSurface) -> Option<Mode> {
    with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<RequestedDecoration>()
            .and_then(|stored| stored.0.get())
    })
}

impl Lucompositor {
    fn configure_decoration(&self, toplevel: &ToplevelSurface, requested: Option<Mode>) {
        let mode = negotiated_decoration_mode(requested, self.server_side_decorations_disabled());
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    pub(crate) fn server_side_decorations_disabled(&self) -> bool {
        self.settings.disable_server_side_decorations() || self.gtk_frames.gave_up()
    }

    pub(crate) fn sync_decoration_mode(&mut self) {
        let disable = self.server_side_decorations_disabled();
        if disable == self.applied_disable_server_side_decorations {
            return;
        }
        self.applied_disable_server_side_decorations = disable;
        tracing::info!(disable, "server-side decoration setting changed");
        let toplevels: Vec<ToplevelSurface> = self.xdg_shell_state.toplevel_surfaces().to_vec();
        for toplevel in toplevels {
            let mut current = None;
            toplevel.with_pending_state(|state| current = state.decoration_mode);
            if current.is_none() {
                continue;
            }
            self.configure_decoration(&toplevel, remembered_request(&toplevel));
        }
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            self.reapply_snap_geometry_for_window(&window);
        }
    }
}

impl XdgDecorationHandler for Lucompositor {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        remember_request(&toplevel, None);
        self.configure_decoration(&toplevel, None);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        remember_request(&toplevel, Some(mode));
        self.configure_decoration(&toplevel, Some(mode));
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        remember_request(&toplevel, None);
        self.configure_decoration(&toplevel, None);
    }

    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = None;
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}
