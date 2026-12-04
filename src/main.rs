// src/main.rs
#![allow(irrefutable_let_patterns)]

mod handlers;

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
use std::{env, io, process::Command};
use std::os::unix::process::CommandExt;
pub use state::Lucompositor;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    // Detect an existing Wayland display before Lucompositor creates its own socket.
    let parent_wayland_display = env::var_os("WAYLAND_DISPLAY");
    let backend = select_backend()?;

    let mut event_loop: EventLoop<Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;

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

    let restart_requested = state.restart_requested;
    let fatal_error = state.fatal_error.take();
    drop(state);
    drop(event_loop);

    if let Some(error) = fatal_error {
        return Err(io::Error::other(error).into());
    }
    if restart_requested {
        restart_compositor(backend, parent_wayland_display)?;
    }

    Ok(())
}

enum Backend {
    Nested,
    Tty,
}

fn restart_compositor(
    backend: Backend,
    parent_wayland_display: Option<std::ffi::OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    let executable = env::current_exe()?;
    let mut command = Command::new(executable);
    command.args(env::args_os().skip(1));

    match backend {
        Backend::Nested => {
            let display = parent_wayland_display
                .ok_or_else(|| io::Error::other("parent Wayland display was not preserved"))?;
            command.env("WAYLAND_DISPLAY", display);
            command.env_remove("WAYLAND_SOCKET");
        }
        Backend::Tty => {
            command
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env_remove("DISPLAY")
                .env_remove("XDG_SESSION_TYPE");
        }
    }

    let error = command.exec();
    tracing::error!(?error, "failed to restart Lucompositor after rebuild");
    Err(error.into())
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
