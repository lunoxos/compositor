// src/handlers/layer_shell.rs
use smithay::{
    reexports::wayland_server::{protocol::wl_output::WlOutput, Resource},
    wayland::shell::wlr_layer::{
        Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState,
    },
};

use crate::Lucompositor;

impl WlrLayerShellHandler for Lucompositor {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        output: Option<WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        // Log the incoming surface so we can verify it during testing
        tracing::info!(
            "new layer surface: namespace={:?}, layer={:?}, output={:?}",
            namespace,
            layer,
            output.as_ref().map(|o| o.id())
        );

        // Send the initial configure so the client can map the surface.
        // For now, we let Smithay compute the default size based on anchors.
        surface.send_configure();
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        tracing::info!("layer surface destroyed: {:?}", surface.wl_surface().id());
        // Layer surfaces are not yet mapped into Space, so there is nothing to unmap.
        // When we add rendering support later, this is where cleanup will go.
    }
}
