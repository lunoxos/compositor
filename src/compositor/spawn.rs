use std::{
    io,
    process::{Command, ExitStatus},
};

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

pub fn spawn_terminal() {
    std::thread::spawn(|| {
        run_first_available(TERMINALS, |program, args| {
            Command::new(program).args(args).status()
        })
    });
}

fn run_first_available(
    programs: &[(&str, &[&str])],
    mut run: impl FnMut(&str, &[&str]) -> io::Result<ExitStatus>,
) {
    for (program, args) in programs {
        match run(program, args) {
            Ok(status) => return report_terminal_status(program, status),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return tracing::error!(%error, program, "failed to launch terminal"),
        }
    }
    let names: Vec<_> = programs.iter().map(|(program, _)| *program).collect();
    tracing::error!("no terminal emulator found (tried {})", names.join(", "));
}

fn report_terminal_status(terminal: &str, status: ExitStatus) {
    if !status.success() {
        tracing::error!(terminal, %status, "terminal exited unsuccessfully");
    }
}

pub fn spawn_command(command: &str) {
    let command = command.to_string();
    std::thread::spawn(move || {
        let _ = Command::new(&command).status();
    });
}

pub fn spawn_shell_command(command: &str) {
    let command = command.to_string();
    std::thread::spawn(move || match Command::new("sh").arg("-c").arg(&command).status() {
        Ok(status) if !status.success() => {
            tracing::warn!(%command, %status, "custom keybinding command failed");
        }
        Ok(_) => {}
        Err(error) => tracing::error!(%command, %error, "could not run custom keybinding command"),
    });
}

pub fn import_session_environment() {
    std::thread::spawn(|| {
        let result = Command::new("dbus-update-activation-environment")
            .args([
                "--systemd",
                "WAYLAND_DISPLAY",
                "XDG_CURRENT_DESKTOP",
                "XDG_SESSION_TYPE",
                "XDG_SESSION_DESKTOP",
            ])
            .status();
        match result {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!(%status, "dbus-update-activation-environment failed"),
            Err(error) => tracing::warn!(%error, "could not run dbus-update-activation-environment"),
        }
    });
}

#[cfg(test)]
#[path = "../../tests/spawn.rs"]
mod tests;
