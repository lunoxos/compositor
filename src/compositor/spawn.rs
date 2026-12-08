use std::{
    io,
    process::{Command, ExitStatus},
};

/// Terminal emulators to try, in order, with the arguments that make each open a new window.
/// The first one installed is used.
const TERMINALS: &[(&str, &[&str])] = &[
    // Ptyxis is single-instance: without this a second launch opens nothing.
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

/// Spawn a terminal client under the compositor.
/// Runs the child in a background thread so the compositor never blocks
/// and the child is reaped when it exits (avoids zombie processes).
pub fn spawn_terminal() {
    std::thread::spawn(|| {
        run_first_available(TERMINALS, |program, args| {
            Command::new(program).args(args).status()
        })
    });
}

/// Run the first program that exists. One that exists but fails is not retried.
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

/// Spawn an arbitrary command under the compositor.
/// Same background-thread pattern as `spawn_terminal`.
pub fn spawn_command(command: &str) {
    let command = command.to_string();
    std::thread::spawn(move || {
        let _ = Command::new(&command).status();
    });
}

/// Run a user-configured command line through the shell, so it can have arguments,
/// quotes and pipes. Same background-thread pattern as `spawn_terminal`.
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

/// Publish the compositor's socket to D-Bus-activated and systemd user services
/// (portals, notification daemons, ...). Failure is logged, never fatal.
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
mod tests {
    use super::{TERMINALS, run_first_available};
    use std::{io, os::unix::process::ExitStatusExt, process::ExitStatus};

    #[test]
    fn skips_missing_terminals_and_stops_at_the_first_that_runs() {
        let mut tried = Vec::new();
        run_first_available(&[("a", &[]), ("b", &[]), ("c", &[]), ("d", &[])], |program, _| {
            tried.push(program.to_string());
            if program == "c" {
                Ok(ExitStatus::from_raw(0))
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        });
        assert_eq!(tried, ["a", "b", "c"]);
    }

    #[test]
    fn a_terminal_that_fails_to_launch_is_not_replaced_by_the_next_one() {
        let mut tried = 0;
        run_first_available(&[("a", &[]), ("b", &[])], |_, _| {
            tried += 1;
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(tried, 1);
    }

    #[test]
    fn passes_each_terminals_arguments_to_the_launcher() {
        let mut launched = None;
        run_first_available(&[("term", &["--new-window"])], |program, args| {
            launched = Some((
                program.to_string(),
                args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
            ));
            Ok(ExitStatus::from_raw(0))
        });
        assert_eq!(
            launched,
            Some(("term".to_string(), vec!["--new-window".to_string()]))
        );
    }

    #[test]
    fn ptyxis_is_always_asked_for_a_new_window() {
        let (_, args) = TERMINALS.iter().find(|(program, _)| *program == "ptyxis").unwrap();
        assert_eq!(*args, ["--new-window"]);
    }
}
