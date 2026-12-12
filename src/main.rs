mod backends;
mod compositor;
mod core;
mod frames;
mod wayland;

use smithay::reexports::{
    calloop::{EventLoop, ping::make_ping},
    wayland_server::Display,
};
use std::env;

pub use compositor::Lucompositor;

use backends::{Backend, select_backend};
use compositor::{spawn, switcher};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    let backend = select_backend()?;

    let mut event_loop: EventLoop<'static, Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = Lucompositor::new(&mut event_loop, display)?;
    switcher::install(&mut state)?;

    let (settings_ping, settings_changed) = make_ping()?;
    event_loop
        .handle()
        .insert_source(settings_changed, |_, _, state| {
            state.settings.mark_changed();
            if state.settings.poll() {
                state.apply_settings_changes();
            }
        })?;
    core::settings::watch_for_changes(move || settings_ping.ping())?;
    event_loop.handle().insert_source(
        smithay::reexports::calloop::timer::Timer::from_duration(wayland::session::IDLE_CHECK_INTERVAL),
        |_, _, state| {
            state.check_idle_blank();
            smithay::reexports::calloop::timer::TimeoutAction::ToDuration(wayland::session::IDLE_CHECK_INTERVAL)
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
    state.start_gtk_frames();

    if owns_session {
        state.start_logind();
        state.start_systemd_session();
        state.run_autostart();
    }

    match spawn::parse_initial_command(env::args_os().skip(1)) {
        Some(argv) => state.spawn_argv(&argv),
        None => state.spawn_terminal(),
    }

    compositor::watchdog::start(&event_loop.handle())?;
    event_loop.run(None, &mut state, |state| {
        state.sync_x11_window_positions();
        state.restore_clipboard_if_orphaned();
        state.run_redraw_hook();
    })?;

    if owns_session {
        state.stop_systemd_session();
    }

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
