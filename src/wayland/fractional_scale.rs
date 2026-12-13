use smithay::{
    desktop::layer_map_for_output,
    wayland::seat::WaylandFocus,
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
        if let Some(window) = self.space.elements().find(|window| {
            window.wl_surface().is_some_and(|candidate| candidate.as_ref() == surface)
        }) && let Some(output) = self.output_for_window(window)
        {
            return output.current_scale().fractional_scale();
        }
        self.space
            .outputs()
            .next()
            .map(|output| output.current_scale().fractional_scale())
            .unwrap_or_else(|| self.applied_output_scale.preferred_client_scale())
    }

    pub(crate) fn update_fractional_scales_for_all_surfaces(&self) {
        for window in self.all_windows() {
            if let Some(surface) = window.wl_surface() {
                set_surface_tree_preferred_scale(&surface, self.preferred_scale_for_surface(&surface));
            }
        }
        for output in self.space.outputs() {
            let scale = output.current_scale().fractional_scale();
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
        |_, states, _| {
            fractional_scale::with_fractional_scale(states, |fractional_scale| {
                fractional_scale.set_preferred_scale(scale);
            });
        },
        |_, _, _| true,
    );
}
