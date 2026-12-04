// src/spawn.rs
pub fn spawn_terminal() {
    std::process::Command::new("weston-terminal").spawn().ok();
}
