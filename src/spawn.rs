// src/spawn.rs

/// Spawn a terminal client under the compositor.
/// Runs the child in a background thread so the compositor never blocks
/// and the child is reaped when it exits (avoids zombie processes).
pub fn spawn_terminal() {
    std::thread::spawn(|| {
        let _ = std::process::Command::new("weston-terminal").status();
    });
}

/// Spawn an arbitrary command under the compositor.
/// Same background-thread pattern as `spawn_terminal`.
pub fn spawn_command(command: &str) {
    let command = command.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new(&command).status();
    });
}
