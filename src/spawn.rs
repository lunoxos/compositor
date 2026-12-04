// src/spawn.rs

use std::process::{Command, ExitStatus};

/// Spawn a terminal client under the compositor.
/// Runs the child in a background thread so the compositor never blocks
/// and the child is reaped when it exits (avoids zombie processes).
pub fn spawn_terminal() {
    std::thread::spawn(|| {
        match Command::new("weston-terminal").status() {
            Ok(status) => report_terminal_status("weston-terminal", status),
            Err(error) => {
                tracing::error!(%error, "failed to launch weston-terminal");
            }
        }
    });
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
