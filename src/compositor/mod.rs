pub mod autostart;
pub mod color;
pub mod logind;
pub mod osd;
pub mod rotation;
pub mod safe_mode;
pub mod socket_handoff;
pub mod spawn;
mod settings_sync;
pub mod state;
pub mod switcher;
pub mod systemd;
pub mod watchdog;
#[cfg(test)]
pub(crate) mod test_support;

pub use state::{ClientState, Lucompositor};
