use smithay::{
    desktop::{LayerSurface as DesktopLayerSurface, PopupKind, layer_map_for_output},
    reexports::wayland_server::protocol::wl_output::WlOutput,
    wayland::shell::{
        wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        xdg::PopupSurface,
    },
};

use crate::compositor::Lucompositor;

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
        let output = match output {
            Some(requested_output) => self
                .space
                .outputs()
                .find(|candidate| candidate.owns(&requested_output))
                .cloned(),
            None => self
                .seat
                .get_pointer()
                .map(|pointer| pointer.current_location())
                .and_then(|location| self.space.output_under(location).next().cloned())
                .or_else(|| self.space.outputs().next().cloned()),
        };

        let Some(output) = output else {
            tracing::warn!("layer surface created but no output available, closing");
            surface.send_close();
            return;
        };

        let desktop_surface = DesktopLayerSurface::new(surface.clone(), namespace.clone());

        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&desktop_surface) {
            tracing::warn!("failed to map layer surface: {:?}", e);
            surface.send_close();
            return;
        }

        tracing::info!(
            "layer surface mapped: namespace={:?}, layer={:?}, output={:?}",
            namespace,
            layer,
            output.name()
        );
    }

    fn new_popup(&mut self, _parent: LayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
        if let Err(error) = self.popups.track_popup(PopupKind::Xdg(popup)) {
            tracing::warn!(?error, "failed to track layer popup");
        }
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let mut unmapped_from = None;
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            let layer = map
                .layers()
                .find(|l| l.layer_surface() == &surface)
                .cloned();

            if let Some(layer) = layer {
                map.unmap_layer(&layer);
                tracing::info!("layer surface unmapped from output {:?}", output.name());
                unmapped_from = Some(output.clone());
                break;
            }
        }
        if let Some(output) = unmapped_from {
            self.resize_maximized_windows_for_output(&output);
        }
    }
}
