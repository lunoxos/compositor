use smithay::{
    desktop::{LayerSurface as DesktopLayerSurface, PopupKind, layer_map_for_output},
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::shell::{
        wlr_layer::{KeyboardInteractivity, Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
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
            None => {
                crate::compositor::rotation::mark_auto_placed(surface.wl_surface());
                self.primary_output().or_else(|| {
                    self.seat
                        .get_pointer()
                        .map(|pointer| pointer.current_location())
                        .and_then(|location| self.space.output_under(location).next().cloned())
                        .or_else(|| self.space.outputs().next().cloned())
                })
            }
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
        self.update_layer_keyboard_focus();
    }
}

pub(crate) fn exclusive_keyboard_layer(layers: &[(Layer, KeyboardInteractivity)]) -> Option<usize> {
    let wanting = |wanted: Layer| {
        layers
            .iter()
            .position(|(layer, keyboard)| *layer == wanted && *keyboard == KeyboardInteractivity::Exclusive)
    };
    wanting(Layer::Overlay).or_else(|| wanting(Layer::Top))
}

impl Lucompositor {
    pub(crate) fn exclusive_layer_surface(&self) -> Option<WlSurface> {
        let mut surfaces = Vec::new();
        let mut kinds = Vec::new();
        for output in self.space.outputs() {
            let map = layer_map_for_output(output);
            for layer in map.layers() {
                let state = layer.cached_state();
                kinds.push((state.layer, state.keyboard_interactivity));
                surfaces.push(layer.wl_surface().clone());
            }
        }
        exclusive_keyboard_layer(&kinds).map(|index| surfaces.swap_remove(index))
    }

    pub(crate) fn update_layer_keyboard_focus(&mut self) {
        if self.is_locked() {
            return;
        }
        let exclusive = self.exclusive_layer_surface();
        if exclusive == self.layer_keyboard {
            return;
        }
        self.layer_keyboard = exclusive.clone();
        match exclusive {
            Some(surface) => {
                tracing::info!("a layer surface takes the keyboard exclusively");
                let serial = SERIAL_COUNTER.next_serial();
                self.dismiss_popup_grab(serial);
                if let Some(keyboard) = self.seat.get_keyboard() {
                    keyboard.set_focus(self, Some(surface), serial);
                }
            }
            None => self.focus_topmost_window(),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/layer_shell.rs"]
mod tests;
