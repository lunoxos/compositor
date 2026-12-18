use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use smithay::reexports::{
    calloop::{
        LoopHandle, PostAction,
        generic::Generic,
        timer::{TimeoutAction, Timer},
        Interest, Mode,
    },
    rustix::process::{Pid, PidfdFlags, pidfd_open},
};

use crate::compositor::Lucompositor;

const TERMINALS: &[(&str, &[&str])] = &[
    ("ptyxis", &["--new-window"]),
    ("kgx", &[]),
    ("gnome-terminal", &[]),
    ("konsole", &[]),
    ("xfce4-terminal", &[]),
    ("foot", &[]),
    ("alacritty", &[]),
    ("kitty", &[]),
    ("weston-terminal", &[]),
];

pub(crate) const SESSION_TARGET: &str = "lunox-session.target";
const APP_NAME_LIMIT: usize = 200;

pub(crate) fn find_program(program: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return program.is_file().then(|| program.to_path_buf());
    }
    std::env::split_paths(path?)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn app_scope_name(program: &Path, unique: u128) -> String {
    let name = program.file_name().map(OsStr::to_string_lossy).unwrap_or_default();
    let mut escaped = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':') {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("\\x{byte:02x}"));
        }
    }
    escaped.truncate(APP_NAME_LIMIT);
    format!("app-lunox-{escaped}-{unique:x}.scope")
}

pub(crate) const MAX_RESTART_DELAY: Duration = Duration::from_secs(30);
pub(crate) const HEALTHY_UPTIME: Duration = Duration::from_secs(60);

pub(crate) fn restart_delay(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(5)).min(MAX_RESTART_DELAY)
}

pub(crate) const BELL_SOUNDS: &[(&str, &[&str])] = &[
    ("canberra-gtk-play", &["--id", "bell"]),
    ("pw-play", &["/usr/share/sounds/freedesktop/stereo/bell.oga"]),
    ("paplay", &["/usr/share/sounds/freedesktop/stereo/bell.oga"]),
];
pub(crate) const BELL_GAP: Duration = Duration::from_millis(150);

pub(crate) fn bell_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= BELL_GAP)
}

pub(crate) const LOCK_SCREENS: &[(&str, &[&str])] = &[("swaylock", &["-f"]), ("gtklock", &["-d"]), ("waylock", &[])];

const EXPORT_ENVIRONMENT_SCRIPT: &str = "if command -v dbus-update-activation-environment >/dev/null 2>&1; then dbus-update-activation-environment --systemd \"$@\"; else systemctl --user import-environment \"$@\"; fi";

pub(crate) const SERVICE_SESSION_TARGET: &str = "lunox-compositor-session.target";

pub(crate) fn session_start_script(as_service: bool) -> String {
    let target = if as_service { SERVICE_SESSION_TARGET } else { SESSION_TARGET };
    format!("{EXPORT_ENVIRONMENT_SCRIPT}; systemctl --user start {target}")
}

pub(crate) const ACTIVATION_ENVIRONMENT: &[&str] = &[
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_DESKTOP",
    "XDG_MENU_PREFIX",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildEnvironment {
    vars: BTreeMap<String, String>,
}

impl ChildEnvironment {
    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.vars.insert(key.to_string(), value.into());
    }

    pub fn remove(&mut self, key: &str) {
        self.vars.remove(key);
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars.iter().map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn apply(&self, command: &mut Command) {
        command.envs(self.iter());
    }
}

pub fn parse_initial_command(args: impl IntoIterator<Item = OsString>) -> Option<Vec<OsString>> {
    let mut args = args.into_iter();
    match args.next()?.to_str()? {
        "-c" | "--command" => {
            let argv: Vec<OsString> = args.collect();
            (!argv.is_empty()).then_some(argv)
        }
        _ => None,
    }
}

fn run_first_available(
    purpose: &str,
    programs: &[(&str, &[&str])],
    mut launch: impl FnMut(&str, &[&str]) -> io::Result<()>,
) -> bool {
    for (program, args) in programs {
        match launch(program, args) {
            Ok(()) => return true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::error!(%error, program, purpose, "failed to launch program");
                return false;
            }
        }
    }
    let names: Vec<_> = programs.iter().map(|(program, _)| *program).collect();
    tracing::warn!(purpose, "no program installed for this (tried {})", names.join(", "));
    false
}

impl Lucompositor {
    pub(crate) fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        self.child_environment.apply(&mut command);
        for variable in [
            crate::compositor::socket_handoff::SOCKET_FD_ENV,
            crate::compositor::socket_handoff::LOCK_FD_ENV,
            crate::compositor::socket_handoff::DISPLAY_ENV,
        ]
        .into_iter()
        .chain(crate::compositor::systemd::SERVICE_ENVIRONMENT.iter().copied())
        {
            command.env_remove(variable);
        }
        command.stdin(Stdio::null());
        command
    }

    fn app_command(&self, program: impl AsRef<OsStr>) -> io::Result<Command> {
        if !crate::compositor::systemd::is_service() {
            return Ok(self.command(program));
        }
        let path = self
            .child_environment
            .get("PATH")
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATH"));
        let program = find_program(Path::new(program.as_ref()), path.as_deref())
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut command = self.command("systemd-run");
        command
            .args(["--user", "--scope", "--quiet", "--collect", "--slice=app.slice"])
            .arg(format!("--unit={}", app_scope_name(&program, unique)))
            .arg("--")
            .arg(program);
        Ok(command)
    }

    fn launch(&self, mut command: Command, label: String) -> io::Result<()> {
        let child = command.spawn()?;
        reap_when_exited(&self.handle, child, label);
        Ok(())
    }

    pub fn spawn_terminal(&mut self) {
        run_first_available("terminal", TERMINALS, |program, args| {
            let mut command = self.app_command(program)?;
            command.args(args);
            self.launch(command, program.to_string())
        });
    }

    pub(crate) fn run_hardware_command(&mut self, purpose: &str, programs: &[(&str, &[&str])]) {
        run_first_available(purpose, programs, |program, args| {
            let mut command = self.command(program);
            command.args(args).stdout(Stdio::null()).stderr(Stdio::null());
            self.launch(command, program.to_string())
        });
    }

    pub fn spawn_supervised(&mut self, argv: Vec<OsString>) {
        self.shell_failures = 0;
        self.start_supervised(argv);
    }

    fn start_supervised(&mut self, argv: Vec<OsString>) {
        let Some((program, args)) = argv.split_first() else {
            return;
        };
        let label = program.to_string_lossy().into_owned();
        let spawned = self.app_command(program).and_then(|mut command| command.args(args).spawn());
        match spawned {
            Ok(child) => {
                let started = std::time::Instant::now();
                watch_child(&self.handle, child, move |state, status| {
                    state.supervised_exited(argv, label, started, status)
                });
            }
            Err(error) => tracing::error!(%error, program = %label, "could not start the desktop shell"),
        }
    }

    fn supervised_exited(
        &mut self,
        argv: Vec<OsString>,
        label: String,
        started: std::time::Instant,
        status: io::Result<std::process::ExitStatus>,
    ) {
        if self.loop_signal_stopping {
            return;
        }
        match &status {
            Ok(status) if status.success() => {
                tracing::info!(program = %label, "the desktop shell quit normally; not restarting it");
                return;
            }
            Ok(status) => tracing::warn!(program = %label, %status, "the desktop shell crashed"),
            Err(error) => tracing::warn!(program = %label, %error, "lost track of the desktop shell"),
        }
        if started.elapsed() >= HEALTHY_UPTIME {
            self.shell_failures = 0;
        }
        let delay = restart_delay(self.shell_failures);
        self.shell_failures += 1;
        tracing::info!(program = %label, ?delay, "restarting the desktop shell");
        let restart = self.handle.insert_source(Timer::from_duration(delay), move |_, _, state| {
            state.start_supervised(argv.clone());
            TimeoutAction::Drop
        });
        if let Err(error) = restart {
            tracing::error!(error = %error.error, "could not schedule a shell restart");
        }
    }

    pub(crate) fn ring_bell(&mut self) {
        let now = std::time::Instant::now();
        if !self.settings.audible_bell() || !bell_due(self.last_bell, now) {
            return;
        }
        self.last_bell = Some(now);
        self.run_hardware_command("bell", BELL_SOUNDS);
    }

    pub(crate) fn lock_session(&mut self) {
        if self.is_locked() {
            return;
        }
        let custom = self.settings.lock_command();
        if let Some((program, args)) = custom.split_first() {
            let mut command = self.command(program);
            command.args(args);
            if let Err(error) = self.launch(command, program.clone()) {
                tracing::error!(%error, %program, "could not start the lock screen");
            }
            return;
        }
        let started = run_first_available("lock screen", LOCK_SCREENS, |program, args| {
            let mut command = self.command(program);
            command.args(args);
            self.launch(command, program.to_string())
        });
        if !started {
            tracing::warn!("no lock screen program is installed; set org.lunox.compositor lock-command");
        }
    }

    pub(crate) fn run_hardware_action(&mut self, action: crate::core::keybindings::Action) {
        use crate::{compositor::logind::BRIGHTNESS_STEP_PERCENT, core::keybindings::Action};
        let delta = match action {
            Action::BrightnessUp => Some(BRIGHTNESS_STEP_PERCENT),
            Action::BrightnessDown => Some(-BRIGHTNESS_STEP_PERCENT),
            _ => None,
        };
        if let Some(delta) = delta {
            match self.adjust_brightness(delta) {
                Some(percent) => self.show_osd(crate::compositor::osd::OsdLevel {
                    kind: crate::compositor::osd::OsdKind::Brightness,
                    percent,
                    muted: false,
                }),
                None => self.change_brightness_with_command(action),
            }
            return;
        }
        if self.change_volume_with_osd(action) {
            return;
        }
        if let Some(programs) = action.hardware_commands() {
            self.run_hardware_command(action.key(), programs);
        }
    }

    pub fn spawn_argv(&mut self, argv: &[OsString]) {
        let Some((program, args)) = argv.split_first() else {
            return;
        };
        let label = program.to_string_lossy().into_owned();
        let launched = self.app_command(program).and_then(|mut command| {
            command.args(args);
            self.launch(command, label.clone())
        });
        if let Err(error) = launched {
            tracing::error!(%error, program = %label, "could not start command");
        }
    }

    pub fn spawn_shell_command(&mut self, shell_command: &str) {
        let launched = self.app_command("sh").and_then(|mut command| {
            command.arg("-c").arg(shell_command);
            self.launch(command, shell_command.to_string())
        });
        if let Err(error) = launched {
            tracing::error!(command = %shell_command, %error, "could not run custom keybinding command");
        }
    }

    pub fn start_systemd_session(&mut self) {
        let as_service = crate::compositor::systemd::is_service();
        let mut command = self.command("sh");
        command
            .arg("-c")
            .arg(session_start_script(as_service))
            .arg("lunox-session")
            .args(ACTIVATION_ENVIRONMENT);
        match command.spawn() {
            Ok(child) => watch_child(&self.handle, child, move |state, status| {
                let started = status.as_ref().is_ok_and(|status| status.success());
                if as_service && !started {
                    tracing::warn!(?status, "systemd did not start the session; starting the autostart entries here");
                    state.run_autostart();
                } else {
                    report_exit(SESSION_TARGET, status);
                }
            }),
            Err(error) => {
                tracing::warn!(%error, "could not start the systemd user session");
                if as_service {
                    self.run_autostart();
                }
            }
        }
    }

    pub fn stop_systemd_session(&self) {
        let steps: [&[&str]; 2] = [
            &["--user", "--no-block", "stop", SESSION_TARGET],
            &["--user", "unset-environment"],
        ];
        for (index, step) in steps.iter().enumerate() {
            let mut command = std::process::Command::new("systemctl");
            command.args(*step);
            if index == 1 {
                command.args(ACTIVATION_ENVIRONMENT);
            }
            match command.status() {
                Ok(status) if status.success() => {}
                Ok(status) => tracing::warn!(%status, ?step, "systemctl could not end the session cleanly"),
                Err(error) => tracing::warn!(%error, "could not run systemctl"),
            }
        }
    }
}

fn reap_when_exited(handle: &LoopHandle<'static, Lucompositor>, child: Child, label: String) {
    watch_child(handle, child, move |_, status| report_exit(&label, status));
}

pub(crate) fn watch_child(
    handle: &LoopHandle<'static, Lucompositor>,
    mut child: Child,
    on_exit: impl FnOnce(&mut Lucompositor, io::Result<std::process::ExitStatus>) + 'static,
) {
    let mut on_exit = Some(on_exit);
    let pidfd = match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(error) => {
            tracing::debug!(%error, "pidfd_open failed; checking the child once a second");
            let timer = Timer::from_duration(Duration::from_secs(1));
            let result = handle.insert_source(timer, move |_, _, state| match child.try_wait() {
                Ok(None) => TimeoutAction::ToDuration(Duration::from_secs(1)),
                finished => {
                    if let Some(on_exit) = on_exit.take() {
                        on_exit(state, finished.map(|status| status.unwrap_or_default()));
                    }
                    TimeoutAction::Drop
                }
            });
            if let Err(error) = result {
                tracing::warn!(error = %error.error, "could not watch child process for exit");
            }
            return;
        }
    };
    let source = Generic::new(pidfd, Interest::READ, Mode::Level);
    let result = handle.insert_source(source, move |_, _, state| match child.try_wait() {
        Ok(None) => Ok(PostAction::Continue),
        finished => {
            if let Some(on_exit) = on_exit.take() {
                on_exit(state, finished.map(|status| status.unwrap_or_default()));
            }
            Ok(PostAction::Remove)
        }
    });
    if let Err(error) = result {
        tracing::warn!(error = %error.error, "could not watch child process for exit");
    }
}

fn report_exit(label: &str, status: io::Result<std::process::ExitStatus>) {
    match status {
        Ok(status) if status.success() => tracing::debug!(program = label, "child exited"),
        Ok(status) => tracing::warn!(program = label, %status, "child exited unsuccessfully"),
        Err(error) => tracing::warn!(program = label, %error, "could not wait for child"),
    }
}

#[cfg(test)]
#[path = "../../tests/spawn.rs"]
mod tests;
