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
    let launch = compositor::safe_mode::parse_launch_options(env::args_os().skip(1));
    if launch.show_version {
        println!("lucompositor {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if launch.hold_socket {
        return Err(Box::new(compositor::socket_handoff::hold_socket_and_exec(&launch.rest)));
    }
    init_logging();
    compositor::safe_mode::install_panic_report();
    compositor::systemd::adopt_service_environment();
    let safe_mode = launch.safe_mode;

    let backend = select_backend()?;

    let mut event_loop: EventLoop<'static, Lucompositor> = EventLoop::try_new()?;

    let display: Display<Lucompositor> = Display::new()?;

    let mut state = if safe_mode.is_on() {
        tracing::warn!(?safe_mode, "starting in safe mode after a crash");
        Lucompositor::new_safe(&mut event_loop, display)?
    } else {
        Lucompositor::new(&mut event_loop, display)?
    };
    state.safe_mode = safe_mode;
    switcher::install(&mut state)?;
    state.install_osd();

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
        smithay::reexports::calloop::timer::Timer::from_duration(compositor::color::NIGHT_LIGHT_CHECK_INTERVAL),
        |_, _, state| {
            state.update_gamma();
            smithay::reexports::calloop::timer::TimeoutAction::ToDuration(compositor::color::NIGHT_LIGHT_CHECK_INTERVAL)
        },
    )?;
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

    if safe_mode.is_on() {
        state.open_crash_dialog();
    } else {
        let loop_handle = event_loop.handle();
        if let Err(error) = state.start_xwayland(&loop_handle) {
            tracing::warn!(?error, "failed to start Xwayland");
        }
        state.start_gtk_frames();
        state.start_window_memory();
        state.start_responsiveness_checks();

        if owns_session {
            state.start_logind();
            state.start_auto_rotation();
            state.start_color_service();
            state.start_systemd_session();
            if !compositor::systemd::is_service() {
                state.run_autostart();
            }
        }

        match spawn::parse_initial_command(launch.rest) {
            Some(argv) => state.spawn_supervised(argv),
            None => state.spawn_terminal(),
        }
    }

    compositor::watchdog::start(&event_loop.handle())?;
    compositor::systemd::notify("READY=1");
    event_loop.run(None, &mut state, |state| {
        state.sync_x11_window_positions();
        state.restore_clipboard_if_orphaned();
        state.run_redraw_hook();
        state.keep_always_on_top_windows_above();
        state.log_stack_changes();
    })?;

    if !safe_mode.is_on() {
        state.save_window_memory();
    }
    if owns_session && !safe_mode.is_on() {
        state.stop_systemd_session();
    }
    if state.restart_requested {
        drop(state);
        drop(event_loop);
        std::process::exit(compositor::safe_mode::RESTART_EXIT_CODE);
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
