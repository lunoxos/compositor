use smithay::{
    desktop::layer_map_for_output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{
        compositor::{TraversalAction, with_states, with_surface_tree_downward},
        fractional_scale::{self, FractionalScaleHandler},
    },
};

use crate::compositor::Lucompositor;

impl FractionalScaleHandler for Lucompositor {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.preferred_scale_for_surface(&surface);
        set_surface_preferred_scale(&surface, scale);
    }
}

impl Lucompositor {
    pub(crate) fn preferred_scale_for_surface(&self, surface: &WlSurface) -> f64 {
        if let Some(window) = self.window_for_surface(surface)
            && let Some(output) = self.output_for_window(&window)
        {
            return output.current_scale().fractional_scale();
        }
        self.space
            .outputs()
            .next()
            .map(|output| output.current_scale().fractional_scale())
            .unwrap_or_else(|| self.applied_output_scale.preferred_client_scale())
    }

    pub(crate) fn update_fractional_scales_for_all_surfaces(&self, scale: f64) {
        for window in self.space.elements() {
            if let Some(toplevel) = window.toplevel() {
                set_surface_tree_preferred_scale(toplevel.wl_surface(), scale);
            }
        }
        for minimized in self.minimized_windows.values() {
            if let Some(toplevel) = minimized.window.toplevel() {
                set_surface_tree_preferred_scale(toplevel.wl_surface(), scale);
            }
        }
        for hidden in self.hidden_workspace_windows.values() {
            if let Some(toplevel) = hidden.window.toplevel() {
                set_surface_tree_preferred_scale(toplevel.wl_surface(), scale);
            }
        }
        for output in self.space.outputs() {
            let layer_map = layer_map_for_output(output);
            for layer in layer_map.layers() {
                set_surface_tree_preferred_scale(layer.layer_surface().wl_surface(), scale);
            }
        }
    }
}

pub(crate) fn set_surface_preferred_scale(surface: &WlSurface, scale: f64) {
    with_states(surface, |states| {
        fractional_scale::with_fractional_scale(states, |fractional_scale| {
            fractional_scale.set_preferred_scale(scale);
        });
    });
}

pub(crate) fn set_surface_tree_preferred_scale(root: &WlSurface, scale: f64) {
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |surface, _, _| {
            set_surface_preferred_scale(surface, scale);
        },
        |_, _, _| true,
    );
}
