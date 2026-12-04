use std::process::Command;

use crate::state::Lucompositor;

impl Lucompositor {
    pub fn rebuild_compositor(&mut self) {
        tracing::info!("Super+R pressed; rebuilding Lucompositor");

        let build = Command::new("cargo")
            .args([
                "build",
                "--manifest-path",
                concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
            ])
            .output();

        match build {
            Ok(output) => {
                log_build_output(&output.stdout);
                log_build_output(&output.stderr);

                if output.status.success() {
                    tracing::info!("Lucompositor rebuild succeeded; restarting");
                    self.restart_requested = true;
                } else {
                    let error = format!("cargo build failed with status {}", output.status);
                    tracing::error!(%error, "Lucompositor rebuild failed; exiting");
                    self.fatal_error = Some(error);
                }
            }
            Err(error) => {
                let message = format!("failed to start cargo build: {error}");
                tracing::error!(%message, "Lucompositor rebuild failed; exiting");
                self.fatal_error = Some(message);
            }
        }

        self.loop_signal.stop();
    }
}

fn log_build_output(output: &[u8]) {
    for line in String::from_utf8_lossy(output).lines() {
        tracing::info!(target: "lucompositor::rebuild", "{line}");
    }
}
