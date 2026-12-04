// src/main.rs
#![allow(irrefutable_let_patterns)]

mod handlers;

mod clipboard;
mod cursor;
mod foreign_toplevel;
mod grabs;
mod input;
mod rebuild;
mod settings;
mod spawn;
mod state;
mod tty;
mod winit;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
use std::{env, io};
pub use state::Lucompositor;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    let backend = select_backend()?;

    let mut event_loop: EventLoop<Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;
    clipboard::install(&mut event_loop)?;

    match backend {
        Backend::Nested => {
            tracing::info!("Starting nested compositor inside the current Wayland session");
            crate::winit::init_winit(&mut event_loop, &mut state)?;
        }
        Backend::Tty => {
            tracing::info!("Starting compositor directly on the active TTY");
            crate::tty::init_tty(&mut event_loop, &mut state)?;
        }
    }

    // Set WAYLAND_DISPLAY to our socket name, so child processes connect to Lucompositor rather
    // than the host compositor
    unsafe { std::env::set_var("WAYLAND_DISPLAY", &state.socket_name) };

    // Spawn a test client, that will run under Lucompositor
    spawn_client();

    event_loop.run(None, &mut state, move |_| {
        // Lucompositor is running
    })?;

    let rebuild_requested = state.rebuild_requested;
    drop(state);
    drop(event_loop);

    if rebuild_requested {
        std::process::exit(rebuild::REBUILD_REQUEST_EXIT_CODE);
    }

    Ok(())
}

enum Backend {
    Nested,
    Tty,
}

fn select_backend() -> Result<Backend, io::Error> {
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

fn init_logging() {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}

fn spawn_client() {
    let mut args = std::env::args().skip(1);
    let flag = args.next();
    let arg = args.next();

    match (flag.as_deref(), arg) {
        (Some("-c") | Some("--command"), Some(command)) => {
            spawn::spawn_command(&command);
        }
        _ => {
            spawn::spawn_terminal();
        }
    }
}
