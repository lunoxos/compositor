use crate::compositor::Lucompositor;

pub const REBUILD_REQUEST_EXIT_CODE: i32 = 75;

impl Lucompositor {
    pub fn rebuild_compositor(&mut self) {
        tracing::info!("Super+R pressed; asking launcher to rebuild");
        self.rebuild_requested = true;
        self.loop_signal.stop();
    }
}
