use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub const RESTART_EXIT_CODE: i32 = 75;
pub const GPU_STUCK_EXIT_CODE: i32 = 76;
pub const GPU_STUCK_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

pub const GPU_REBUILD_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);

pub fn gpu_rebuild_allowed(last_rebuild: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last_rebuild.is_none_or(|at| now.saturating_duration_since(at) >= GPU_REBUILD_WINDOW)
}

pub fn gpu_stuck(failing_since: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    failing_since.is_some_and(|since| now.saturating_duration_since(since) >= GPU_STUCK_LIMIT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SafeMode {
    #[default]
    Off,
    Safe,
}

impl SafeMode {
    pub fn is_on(self) -> bool {
        self != SafeMode::Off
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    pub safe_mode: SafeMode,
    pub show_version: bool,
    pub hold_socket: bool,
    pub rest: Vec<OsString>,
}

pub fn parse_launch_options(args: impl IntoIterator<Item = OsString>) -> LaunchOptions {
    let mut options = LaunchOptions {
        safe_mode: SafeMode::Off,
        show_version: false,
        hold_socket: false,
        rest: Vec::new(),
    };
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.peek() {
        match arg.to_str() {
            Some("--safe-mode") => options.safe_mode = SafeMode::Safe,
            Some("--version") => options.show_version = true,
            Some("--hold-socket") => {
                options.hold_socket = true;
                args.next();
                break;
            }
            _ => break,
        }
        args.next();
    }
    options.rest = args.collect();
    options
}

pub fn describe_exit(status: Option<i32>) -> String {
    match status {
        Some(101) => "Lunox hit an internal error and stopped.".into(),
        Some(GPU_STUCK_EXIT_CODE) => "The graphics card stopped drawing the screen, so Lunox restarted.".into(),
        Some(code) if code > 128 => match code - 128 {
            6 => "Lunox stopped responding or failed a safety check, and was stopped.".into(),
            11 => "Lunox crashed while accessing memory.".into(),
            9 => "Lunox was killed, possibly because the computer ran out of memory.".into(),
            signal => format!("Lunox was stopped by signal {signal}."),
        },
        Some(code) => format!("Lunox stopped unexpectedly (exit status {code})."),
        None => "Lunox stopped unexpectedly.".into(),
    }
}

pub fn crash_report_name(timestamp: &str) -> String {
    format!("lunox-crash-{timestamp}.txt")
}

pub fn panic_report_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("lunox").join("panic.txt")
}

pub fn gpu_marker_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("lunox").join("gpu-starting")
}

pub fn mark_gpu_starting() -> Option<PathBuf> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty())?;
    let path = gpu_marker_path(Path::new(&runtime_dir));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, b"") {
        Ok(()) => Some(path),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not mark the GPU set-up; a driver crash will look like a Lunox crash");
            None
        }
    }
}

pub fn install_panic_report() {
    let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) else {
        return;
    };
    let path = panic_report_path(Path::new(&runtime_dir));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current();
        let text = format!(
            "thread '{}' {info}\n\n{backtrace}\n",
            thread.name().unwrap_or("unnamed")
        );
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, text);
        previous(info);
    }));
}

#[cfg(test)]
#[path = "../../tests/safe_mode.rs"]
mod tests;

impl crate::compositor::Lucompositor {
    pub(crate) fn open_crash_dialog(&mut self) {
        let status = std::env::var("LUNOX_CRASH_STATUS").ok().and_then(|status| status.parse().ok());
        let report = std::env::var_os("LUNOX_CRASH_REPORT")
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        let crashes = std::env::var("LUNOX_CRASH_COUNT")
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(1);
        tracing::error!(crashes, reason = %describe_exit(status), "showing the crash screen");
        self.crash_dialog = Some(crate::frames::crash_dialog::CrashDialog::new(crashes, report));
        let countdown = self.handle.insert_source(
            smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(1)),
            |_, _, state| {
                let Some(dialog) = state.crash_dialog.as_mut() else {
                    return smithay::reexports::calloop::timer::TimeoutAction::Drop;
                };
                if !dialog.tick() {
                    return smithay::reexports::calloop::timer::TimeoutAction::ToDuration(std::time::Duration::from_secs(1));
                }
                if dialog.log_out {
                    state.log_out_from_crash_screen();
                } else {
                    state.restart_desktop();
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            },
        );
        if let Err(error) = countdown {
            tracing::error!(error = %error.error, "could not start the crash screen countdown");
        }
    }

    pub(crate) fn log_out_from_crash_screen(&mut self) {
        tracing::info!("logging out from the crash screen");
        self.loop_signal_stopping = true;
        self.loop_signal.stop();
    }

    pub(crate) fn save_crash_report(&mut self) {
        let Some(dialog) = self.crash_dialog.as_mut() else {
            return;
        };
        let result = (|| -> Result<PathBuf, String> {
            let home = std::env::var_os("HOME").filter(|home| !home.is_empty()).ok_or("HOME is not set")?;
            let timestamp = gio::glib::DateTime::now_local()
                .and_then(|now| now.format("%Y%m%d-%H%M%S"))
                .map(|text| text.to_string())
                .unwrap_or_else(|_| "unknown-time".into());
            let target = Path::new(&home).join(crash_report_name(&timestamp));
            match &dialog.report {
                Some(report) => {
                    std::fs::copy(report, &target).map_err(|error| error.to_string())?;
                }
                None => {
                    let mut text = format!("Lunox crash report\nCrashes in a row: {}\n", dialog.crashes);
                    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
                        && let Ok(panic) = std::fs::read_to_string(panic_report_path(Path::new(&runtime)))
                    {
                        text.push_str("\n== Panic\n");
                        text.push_str(&panic);
                    }
                    std::fs::write(&target, text).map_err(|error| error.to_string())?;
                }
            }
            Ok(target)
        })();
        match &result {
            Ok(path) => tracing::info!(path = %path.display(), "saved the crash report"),
            Err(error) => tracing::warn!(%error, "could not save the crash report"),
        }
        dialog.set_saved(result);
    }

    pub(crate) fn restart_desktop(&mut self) {
        tracing::info!("restarting the desktop from safe mode");
        self.restart_requested = true;
        self.loop_signal_stopping = true;
        self.loop_signal.stop();
    }
}
