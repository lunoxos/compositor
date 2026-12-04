pub mod tty;
pub mod winit;

use std::{env, io};

pub enum Backend {
    Nested,
    Tty,
}

/// Choose the compositor backend from the active session environment.
pub fn select_backend() -> Result<Backend, io::Error> {
    match env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("x11") => Err(io::Error::other(
            "X11 sessions are not supported; run Lunox from a Wayland session or TTY",
        )),
        Ok("wayland") if env::var_os("WAYLAND_DISPLAY").is_some() => Ok(Backend::Nested),
        Ok("wayland") => Err(io::Error::other(
            "Wayland session is missing WAYLAND_DISPLAY; refusing to take over its display",
        )),
        _ if env::var_os("WAYLAND_DISPLAY").is_some() => Ok(Backend::Nested),
        _ => Ok(Backend::Tty),
    }
}
