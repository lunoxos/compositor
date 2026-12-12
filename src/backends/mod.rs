pub mod edid;
pub mod tty;
pub mod winit;

use std::{env, io};

#[derive(Debug, PartialEq, Eq)]
pub enum Backend {
    Nested,
    Tty,
}

pub fn select_backend() -> Result<Backend, io::Error> {
    choose_backend(
        env::var("LUNOX_BACKEND").ok().as_deref(),
        env::var("XDG_SESSION_TYPE").ok().as_deref(),
        env::var_os("WAYLAND_DISPLAY").is_some(),
    )
}

fn choose_backend(
    forced: Option<&str>,
    session_type: Option<&str>,
    has_wayland_display: bool,
) -> Result<Backend, io::Error> {
    match (forced, session_type) {
        (Some("tty"), _) => Ok(Backend::Tty),
        (Some("nested"), _) => Ok(Backend::Nested),
        (Some(other), _) => Err(io::Error::other(format!(
            "unknown LUNOX_BACKEND {other:?}; expected \"tty\" or \"nested\""
        ))),
        (None, Some("x11")) => Err(io::Error::other(
            "X11 sessions are not supported; run Lunox from a Wayland session or TTY",
        )),
        (None, Some("wayland")) if has_wayland_display => Ok(Backend::Nested),
        (None, Some("wayland")) => Err(io::Error::other(
            "Wayland session is missing WAYLAND_DISPLAY; refusing to take over its display",
        )),
        (None, _) if has_wayland_display => Ok(Backend::Nested),
        (None, _) => Ok(Backend::Tty),
    }
}

#[cfg(test)]
#[path = "../../tests/backends.rs"]
mod tests;
