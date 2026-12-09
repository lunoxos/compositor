#![allow(irrefutable_let_patterns)]

mod backends;
mod compositor;
mod core;
mod frames;
mod wayland;

use smithay::reexports::{
    calloop::{
        EventLoop,
        timer::{TimeoutAction, Timer},
    },
    wayland_server::Display,
};
use std::{env, time::Duration};

pub use compositor::Lucompositor;

use backends::{Backend, select_backend};
use compositor::{rebuild, spawn, switcher};
use wayland::clipboard;

const SETTINGS_POLL_INTERVAL: Duration = Duration::from_millis(250);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    let backend = select_backend()?;

    let mut event_loop: EventLoop<Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;
    clipboard::install(&mut event_loop)?;
    switcher::install(&mut event_loop, &mut state)?;

    // shortcut: polls every 250 ms; watch the GLib context fd instead to avoid the wakeups.
    event_loop.handle().insert_source(
        Timer::from_duration(SETTINGS_POLL_INTERVAL),
        |_, _, state| {
            state.settings.poll();
            state.reconcile_workspace_count();
            state.sync_keyboard_settings();
            state.sync_pointer_settings();
            state.sync_output_scale();
            TimeoutAction::ToDuration(SETTINGS_POLL_INTERVAL)
        },
    )?;

    let owns_session = backend == Backend::Tty;
    match backend {
        Backend::Nested => {
            tracing::info!("Starting nested compositor inside the current Wayland session");
            backends::winit::init_winit(&mut event_loop, &mut state)?;
        }
        Backend::Tty => {
            tracing::info!("Starting compositor directly on the active TTY");
            backends::tty::init_tty(&mut event_loop, &mut state)?;
        }
    }

    // Set WAYLAND_DISPLAY to our socket name, so child processes connect to Lucompositor rather
    // than the host compositor.
    unsafe { std::env::set_var("WAYLAND_DISPLAY", &state.socket_name) };
    // Only when we own the session: a nested run must not redirect the host session's apps here.
    if owns_session {
        spawn::import_session_environment();
    }

    // Spawn a test client that will run under Lucompositor.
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

fn init_logging() {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}

fn spawn_client() {
    let mut args = env::args().skip(1);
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
