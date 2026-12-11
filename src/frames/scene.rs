use std::{collections::HashMap, fmt};

use smithay::{
    backend::renderer::{
        element::{
            AsRenderElements, Kind,
            memory::MemoryRenderBufferRenderElement,
            solid::SolidColorRenderElement,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        },
        gles::GlesRenderer,
    },
    desktop::{Space, Window, layer_map_for_output},
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Scale,
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    compositor::Lucompositor,
    frames::{
        cursor::CursorRenderElement,
        decoration::{DecorationElement, decoration_elements},
    },
};

smithay::backend::renderer::element::render_elements! {
    pub SceneElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Cursor=CursorRenderElement<GlesRenderer>,
    Border=SolidColorRenderElement,
    Titlebar=MemoryRenderBufferRenderElement<GlesRenderer>,
}

impl fmt::Debug for SceneElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(element) => f.debug_tuple("Surface").field(element).finish(),
            Self::Cursor(element) => f.debug_tuple("Cursor").field(element).finish(),
            Self::Border(element) => f.debug_tuple("Border").field(element).finish(),
            Self::Titlebar(element) => f.debug_tuple("Titlebar").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

impl From<DecorationElement> for SceneElement {
    fn from(element: DecorationElement) -> Self {
        match element {
            DecorationElement::Border(element) => SceneElement::Border(element),
            DecorationElement::Titlebar(element) => SceneElement::Titlebar(element),
        }
    }
}

pub fn visible_layers(fullscreen: bool, foreground: bool) -> &'static [Layer] {
    match (fullscreen, foreground) {
        (false, true) => &[Layer::Overlay, Layer::Top],
        (false, false) => &[Layer::Bottom, Layer::Background],
        (true, true) => &[Layer::Overlay],
        (true, false) => &[],
    }
}

fn layer_elements(
    renderer: &mut GlesRenderer,
    output: &Output,
    layers: &[Layer],
) -> Vec<SceneElement> {
    if layers.is_empty() {
        return Vec::new();
    }
    let scale = output.current_scale().fractional_scale();
    let layer_map = layer_map_for_output(output);
    layer_map
        .layers()
        .rev()
        .filter(|surface| layers.contains(&surface.layer()))
        .filter_map(|surface| {
            layer_map
                .layer_geometry(surface)
                .map(|geometry| (geometry.loc, surface))
        })
        .flat_map(|(location, surface)| {
            AsRenderElements::<GlesRenderer>::render_elements::<
                WaylandSurfaceRenderElement<GlesRenderer>,
            >(
                surface,
                renderer,
                location.to_physical_precise_round(scale),
                Scale::from(scale),
                1.0,
            )
        })
        .map(SceneElement::from)
        .collect()
}

fn lock_elements(
    state: &Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Vec<SceneElement> {
    let Some(surface) = state.session_lock.surface_for(output) else {
        return Vec::new();
    };
    let scale = Scale::from(output.current_scale().fractional_scale());
    render_elements_from_surface_tree::<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        surface.wl_surface(),
        (0, 0),
        scale,
        1.0,
        Kind::Unspecified,
    )
    .into_iter()
    .map(SceneElement::from)
    .collect()
}

pub fn scene_elements(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
    fullscreen_space: Option<&Space<Window>>,
) -> Option<Vec<SceneElement>> {
    if state.is_locked() {
        return Some(lock_elements(state, renderer, output));
    }
    let mut decorations: HashMap<WlSurface, Vec<DecorationElement>> = if fullscreen_space.is_none()
    {
        decoration_elements(state, renderer, output)
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };

    let space = fullscreen_space.unwrap_or(&state.space);
    let output_geometry = space.output_geometry(output)?;
    let scale = Scale::from(output.current_scale().fractional_scale());

    let fullscreen = fullscreen_space.is_some();
    let mut elements = layer_elements(renderer, output, visible_layers(fullscreen, true));

    for window in space.elements().rev() {
        let Some(location) = space.element_location(window) else {
            continue;
        };
        let Some(bbox) = space.element_bbox(window) else {
            continue;
        };
        let decoration = window
            .toplevel()
            .and_then(|toplevel| decorations.remove(toplevel.wl_surface()));
        if decoration.is_none() && !output_geometry.overlaps(bbox) {
            continue;
        }

        let render_location = location - window.geometry().loc - output_geometry.loc;
        elements.extend(
            AsRenderElements::<GlesRenderer>::render_elements::<
                WaylandSurfaceRenderElement<GlesRenderer>,
            >(
                window,
                renderer,
                render_location.to_physical_precise_round(scale),
                scale,
                1.0,
            )
            .into_iter()
            .map(SceneElement::from),
        );
        if let Some(decoration) = decoration {
            elements.extend(decoration.into_iter().map(SceneElement::from));
        }
    }

    elements.extend(layer_elements(renderer, output, visible_layers(fullscreen, false)));
    Some(elements)
}
