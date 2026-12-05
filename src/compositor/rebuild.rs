use crate::compositor::Lucompositor;

pub const REBUILD_REQUEST_EXIT_CODE: i32 = 75;

impl Lucompositor {
    pub fn rebuild_compositor(&mut self) {
        tracing::info!("Super+R pressed; asking launcher to rebuild");
        self.rebuild_requested = true;
        self.loop_signal.stop();
    }
}

impl Lucompositor {
    /// Stop the event loop and exit with status 0, which ends the display-manager session.
    pub fn quit_session(&mut self) {
        tracing::info!("quit shortcut pressed; ending the session");
        self.loop_signal.stop();
    }
}
