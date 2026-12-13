use std::{collections::HashMap, fmt, time::Instant};

use smithay::{
    backend::renderer::{
        element::{
            AsRenderElements, Kind,
            memory::MemoryRenderBufferRenderElement,
            solid::SolidColorRenderElement,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            texture::TextureRenderElement,
            utils::{CropRenderElement, RelocateRenderElement, RescaleRenderElement, Relocate},
            Id,
        },
        gles::{GlesRenderer, GlesTexture},
        utils::CommitCounter,
    },
    desktop::{PopupManager, Space, Window, layer_map_for_output},
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    compositor::Lucompositor,
    core::window::managed_surface,
    frames::{
        animation::{DIM_BRIGHTNESS, Look, SESSION_STARTUP, SHOW_MENU, fade_in},
        cursor::CursorRenderElement,
        decoration::{DecorationPiece, decoration_pieces, physical_rect},
        window_animations::{DepartingParts, Snapshot},
    },
};

smithay::backend::renderer::element::render_elements! {
    pub WindowPart<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Cropped=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Decoration=MemoryRenderBufferRenderElement<GlesRenderer>,
    Snapshot=TextureRenderElement<GlesTexture>,
    Solid=SolidColorRenderElement,
}

impl fmt::Debug for WindowPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(element) => f.debug_tuple("Surface").field(element).finish(),
            Self::Cropped(element) => f.debug_tuple("Cropped").field(element).finish(),
            Self::Decoration(element) => f.debug_tuple("Decoration").field(element).finish(),
            Self::Snapshot(element) => f.debug_tuple("Snapshot").field(element).finish(),
            Self::Solid(element) => f.debug_tuple("Solid").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

smithay::backend::renderer::element::render_elements! {
    pub SceneElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Cursor=CursorRenderElement<GlesRenderer>,
    Window=WindowPart,
    Animated=RelocateRenderElement<RescaleRenderElement<WindowPart>>,
    Solid=SolidColorRenderElement,
}

impl fmt::Debug for SceneElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(element) => f.debug_tuple("Surface").field(element).finish(),
            Self::Cursor(element) => f.debug_tuple("Cursor").field(element).finish(),
            Self::Window(element) => f.debug_tuple("Window").field(element).finish(),
            Self::Animated(element) => f.debug_tuple("Animated").field(element).finish(),
            Self::Solid(element) => f.debug_tuple("Solid").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

struct Placement {
    output_origin: Point<i32, Logical>,
    scale: f64,
}

impl Placement {
    fn physical(&self, point: Point<f64, Logical>) -> Point<f64, Physical> {
        (point - self.output_origin.to_f64()).to_physical(self.scale)
    }
}

fn animated(parts: Vec<WindowPart>, look: &Look, placement: &Placement) -> Vec<SceneElement> {
    if look.is_identity() {
        return parts.into_iter().map(SceneElement::Window).collect();
    }
    let origin = placement.physical(look.pivot).to_i32_round();
    let offset = look.offset.to_physical(placement.scale).to_i32_round();
    let scale = Scale::from((look.scale.0, look.scale.1));
    parts
        .into_iter()
        .map(|part| {
            SceneElement::Animated(RelocateRenderElement::from_element(
                RescaleRenderElement::from_element(part, origin, scale),
                offset,
                Relocate::Relative,
            ))
        })
        .collect()
}

fn wayland_parts(
    window: &Window,
    surface: &WlSurface,
    renderer: &mut GlesRenderer,
    location: Point<i32, Physical>,
    scale: Scale<f64>,
    alpha: f32,
    crop: bool,
    popup_alpha: &dyn Fn(&WlSurface) -> f32,
) -> Vec<WindowPart> {
    let geometry = window.geometry();
    let mut parts = Vec::new();
    for (popup, popup_offset) in PopupManager::popups_for_surface(surface) {
        let offset = (geometry.loc + popup_offset - popup.geometry().loc).to_physical_precise_round(scale);
        parts.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                popup.wl_surface(),
                location + offset,
                scale,
                alpha * popup_alpha(popup.wl_surface()),
                Kind::ScanoutCandidate,
            )
            .into_iter()
            .map(WindowPart::Surface),
        );
    }
    let tree = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        surface,
        location,
        scale,
        alpha,
        Kind::ScanoutCandidate,
    );
    if crop {
        let content = Rectangle::new(
            location + geometry.loc.to_physical_precise_round(scale),
            geometry.size.to_physical_precise_round(scale),
        );
        parts.extend(
            tree.into_iter()
                .filter_map(|element| CropRenderElement::from_element(element, scale, content))
                .map(WindowPart::Cropped),
        );
    } else {
        parts.extend(tree.into_iter().map(WindowPart::Surface));
    }
    parts
}

fn window_parts(
    window: &Window,
    renderer: &mut GlesRenderer,
    location: Point<i32, Physical>,
    scale: Scale<f64>,
    alpha: f32,
    crop: bool,
    popup_alpha: &dyn Fn(&WlSurface) -> f32,
) -> Vec<WindowPart> {
    match window.toplevel() {
        Some(toplevel) => {
            let surface = toplevel.wl_surface().clone();
            wayland_parts(window, &surface, renderer, location, scale, alpha, crop, popup_alpha)
        }
        None => AsRenderElements::<GlesRenderer>::render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
            window, renderer, location, scale, alpha,
        )
        .into_iter()
        .map(WindowPart::Surface)
        .collect(),
    }
}

pub(crate) fn window_capture_parts(window: &Window, renderer: &mut GlesRenderer, scale: f64) -> Vec<WindowPart> {
    let scale = Scale::from(scale);
    let location = (Point::<i32, Logical>::from((0, 0)) - window.geometry().loc).to_physical_precise_round(scale);
    window_parts(window, renderer, location, scale, 1.0, true, &|_: &WlSurface| 1.0f32)
}

fn decoration_parts(
    renderer: &mut GlesRenderer,
    pieces: &[DecorationPiece],
    alpha: f32,
    placement: &Placement,
) -> Vec<WindowPart> {
    pieces
        .iter()
        .filter_map(|piece| {
            let source = Rectangle::from_size(Size::<f64, Logical>::from((
                piece.pixels.w as f64,
                piece.pixels.h as f64,
            )));
            let location = physical_rect(piece.rect, placement.output_origin, placement.scale).loc;
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location.to_f64(),
                &piece.buffer,
                Some(piece.alpha * alpha),
                Some(source),
                Some(piece.rect.size),
                Kind::Unspecified,
            )
            .map_err(|error| tracing::warn!(?error, "failed to upload a window decoration"))
            .ok()
            .map(WindowPart::Decoration)
        })
        .collect()
}

fn snapshot_parts(
    renderer: &mut GlesRenderer,
    snapshot: &Snapshot,
    alpha: f32,
    placement: &Placement,
) -> Vec<WindowPart> {
    let mut parts: Vec<WindowPart> = snapshot
        .pieces
        .iter()
        .map(|piece| {
            WindowPart::Snapshot(TextureRenderElement::from_static_texture(
                piece.id.clone(),
                snapshot.context.clone(),
                placement.physical(piece.rect.loc),
                piece.texture.clone(),
                piece.scale,
                piece.transform,
                Some(alpha),
                Some(piece.src),
                Some(piece.rect.size.to_i32_round()),
                None,
                Kind::Unspecified,
            ))
        })
        .collect();
    parts.extend(decoration_parts(renderer, &snapshot.decorations, alpha, placement));
    parts
}

fn solid(id: &Id, rect: Rectangle<i32, Logical>, color: [f32; 4], placement: &Placement) -> SolidColorRenderElement {
    SolidColorRenderElement::new(
        id.clone(),
        physical_rect(rect, placement.output_origin, placement.scale),
        CommitCounter::default(),
        color,
        Kind::Unspecified,
    )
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

fn crash_dialog_elements(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Option<Vec<SceneElement>> {
    let output_geometry = state.space.output_geometry(output)?;
    let fractional = output.current_scale().fractional_scale();
    let placement = Placement {
        output_origin: output_geometry.loc,
        scale: fractional,
    };
    let dialog = state.crash_dialog.as_mut()?;
    let backdrop = solid(
        &dialog.backdrop_id,
        output_geometry,
        crate::frames::crash_dialog::BACKDROP_COLOR,
        &placement,
    );
    let mut elements = Vec::new();
    let rect = crate::frames::crash_dialog::text_rect(output_geometry);
    if let Some((buffer, pixels)) = dialog.picture(fractional.ceil() as i32, rect.size) {
        let piece = DecorationPiece {
            buffer,
            pixels,
            rect,
            alpha: 1.0,
        };
        elements.extend(
            decoration_parts(renderer, std::slice::from_ref(&piece), 1.0, &placement)
                .into_iter()
                .map(SceneElement::Window),
        );
    }
    elements.push(SceneElement::Solid(backdrop));
    Some(elements)
}

pub fn scene_elements(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
    fullscreen_space: Option<&Space<Window>>,
) -> Option<Vec<SceneElement>> {
    if state.screen_blanked {
        return Some(Vec::new());
    }
    if state.is_locked() {
        return Some(lock_elements(state, renderer, output));
    }
    if state.crash_dialog.is_some() {
        return crash_dialog_elements(state, renderer, output);
    }
    let now = Instant::now();
    state.update_window_animations(now);
    let mut decorations: HashMap<WlSurface, Vec<DecorationPiece>> = if fullscreen_space.is_none() {
        decoration_pieces(state, output, now).into_iter().collect()
    } else {
        HashMap::new()
    };

    let state = &*state;
    let space = fullscreen_space.unwrap_or(&state.space);
    let output_geometry = space.output_geometry(output)?;
    let scale = Scale::from(output.current_scale().fractional_scale());
    let placement = Placement {
        output_origin: output_geometry.loc,
        scale: scale.x,
    };
    let animation = state.settings.animation();
    let crop = state.settings.disable_window_shadows();
    let popups = &state.animations.popups;
    let popup_alpha = |popup: &WlSurface| match popups.get(popup) {
        Some(start) if animation.menu_effects() => fade_in(*start, SHOW_MENU, now),
        _ => 1.0,
    };

    let fullscreen = fullscreen_space.is_some();
    let mut elements = Vec::new();
    if let Some(start) = state.animations.startup
        && let Some(curtain) = state.animations.startup_curtain.as_ref()
        && animation.startup_effect()
    {
        let alpha = 1.0 - fade_in(start, SESSION_STARTUP, now);
        if alpha > 0.0 {
            elements.push(SceneElement::Solid(solid(
                curtain,
                output_geometry,
                [0.0, 0.0, 0.0, alpha],
                &placement,
            )));
        }
    }
    elements.extend(layer_elements(renderer, output, visible_layers(fullscreen, true)));

    if !fullscreen {
        for departing in &state.animations.departing {
            let look = departing.running.look(departing.frame, now);
            let parts = match &departing.parts {
                DepartingParts::Snapshot(snapshot) => snapshot_parts(renderer, snapshot, look.alpha, &placement),
                DepartingParts::Live {
                    window,
                    render_location,
                    decorations,
                } => {
                    let location = (*render_location - output_geometry.loc).to_physical_precise_round(scale);
                    let mut parts = window_parts(window, renderer, location, scale, look.alpha, crop, &|_: &WlSurface| 1.0f32);
                    parts.extend(decoration_parts(renderer, decorations, look.alpha, &placement));
                    parts
                }
            };
            elements.extend(animated(parts, &look, &placement));
        }
    }

    for window in space.elements().rev() {
        let Some(location) = space.element_location(window) else {
            continue;
        };
        let Some(bbox) = space.element_bbox(window) else {
            continue;
        };
        let surface = managed_surface(window);
        let decoration = surface.as_ref().and_then(|surface| decorations.remove(surface));
        let look = state.window_look(window, now);
        if decoration.is_none() && look.is_identity() && !output_geometry.overlaps(bbox) {
            continue;
        }

        if let Some(ghost) = surface.as_ref().and_then(|surface| state.animations.ghosts.get(surface)) {
            let ghost_look = ghost.running.look(ghost.frame, now);
            let parts = snapshot_parts(renderer, &ghost.snapshot, ghost_look.alpha, &placement);
            elements.extend(animated(parts, &ghost_look, &placement));
        }

        let mut parts = Vec::new();
        if let Some(surface) = surface.as_ref() {
            let level = state.animations.dim_level(surface, now);
            if level > 0.0
                && let Some(frame) = state.visual_frame(window)
            {
                let id = Id::from_wayland_resource(surface).namespaced(7);
                parts.push(WindowPart::Solid(solid(
                    &id,
                    frame,
                    [0.0, 0.0, 0.0, DIM_BRIGHTNESS * level],
                    &placement,
                )));
            }
        }
        let render_location = location - window.geometry().loc - output_geometry.loc;
        let physical_location = render_location.to_physical_precise_round(scale);
        parts.extend(window_parts(
            window,
            renderer,
            physical_location,
            scale,
            look.alpha,
            crop,
            &popup_alpha,
        ));
        if let Some(decoration) = decoration {
            parts.extend(decoration_parts(renderer, &decoration, look.alpha, &placement));
        }
        elements.extend(animated(parts, &look, &placement));
    }

    elements.extend(layer_elements(renderer, output, visible_layers(fullscreen, false)));
    Some(elements)
}
