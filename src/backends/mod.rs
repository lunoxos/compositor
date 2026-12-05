pub mod tty;
pub mod winit;

use std::{env, io};

#[derive(Debug, PartialEq, Eq)]
pub enum Backend {
    Nested,
    Tty,
}

/// Choose the compositor backend from the environment.
///
/// `LUNOX_BACKEND=tty|nested` wins: a display manager starts the session with
/// `XDG_SESSION_TYPE=wayland` but no `WAYLAND_DISPLAY`, which is otherwise
/// indistinguishable from a foreign Wayland session we must not take over.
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
mod tests {
    use super::{Backend, choose_backend};

    #[test]
    fn display_manager_session_needs_the_tty_override() {
        assert!(choose_backend(None, Some("wayland"), false).is_err());
        assert_eq!(
            choose_backend(Some("tty"), Some("wayland"), false).unwrap(),
            Backend::Tty
        );
    }

    #[test]
    fn detects_backend_from_the_environment_when_not_forced() {
        assert_eq!(choose_backend(None, Some("wayland"), true).unwrap(), Backend::Nested);
        assert_eq!(choose_backend(None, Some("tty"), false).unwrap(), Backend::Tty);
        assert!(choose_backend(None, Some("x11"), true).is_err());
        assert!(choose_backend(Some("bogus"), None, false).is_err());
    }
}
