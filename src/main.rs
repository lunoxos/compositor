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

const SETTINGS_POLL_INTERVAL: Duration = Duration::from_millis(250);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    let backend = select_backend()?;

    let mut event_loop: EventLoop<'static, Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;
    switcher::install(&mut state)?;

    event_loop.handle().insert_source(
        Timer::from_duration(SETTINGS_POLL_INTERVAL),
        |_, _, state| {
            if state.settings.poll() {
                state.apply_settings_changes();
            }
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

    let loop_handle = event_loop.handle();
    if let Err(error) = state.start_xwayland(&loop_handle) {
        tracing::warn!(?error, "failed to start Xwayland");
    }

    if owns_session {
        state.import_session_environment();
    }

    match spawn::parse_initial_command(env::args_os().skip(1)) {
        Some(argv) => state.spawn_argv(&argv),
        None => state.spawn_terminal(),
    }

    event_loop.run(None, &mut state, |state| {
        state.sync_x11_window_positions();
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
