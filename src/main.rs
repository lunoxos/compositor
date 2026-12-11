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
use compositor::{spawn, switcher};
use wayland::clipboard;

const SETTINGS_POLL_INTERVAL: Duration = Duration::from_millis(250);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    let backend = select_backend()?;

    let mut event_loop: EventLoop<Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;
    Lucompositor::apply_appearance_environment(&state.applied_appearance);
    clipboard::install(&mut event_loop)?;
    switcher::install(&mut event_loop, &mut state)?;

    event_loop.handle().insert_source(
        Timer::from_duration(SETTINGS_POLL_INTERVAL),
        |_, _, state| {
            state.settings.poll();
            state.reconcile_workspace_count();
            state.sync_keyboard_settings();
            state.sync_pointer_settings();
            state.sync_appearance();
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

    unsafe { std::env::set_var("WAYLAND_DISPLAY", &state.socket_name) };

    let loop_handle = event_loop.handle();
    if let Err(error) = state.start_xwayland(&loop_handle) {
        tracing::warn!(?error, "failed to start Xwayland");
    }

    if owns_session {
        spawn::import_session_environment();
    }

    spawn_initial_client();

    event_loop.run(None, &mut state, move |_| {
    })?;

    drop(state);
    drop(event_loop);

    Ok(())
}

fn init_logging() {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}

fn spawn_initial_client() {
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
