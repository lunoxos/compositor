use smithay::{
    backend::{
        drm::compositor::FrameFlags,
        renderer::{
            element::{
                memory::MemoryRenderBufferRenderElement, solid::SolidColorRenderElement,
                surface::WaylandSurfaceRenderElement,
            },
            gles::GlesRenderer,
        },
    },
    desktop::{
        Window,
        space::{SpaceRenderElements, space_render_elements},
    },
    output::Output,
};

use crate::{
    compositor::Lucompositor,
    frames::{
        RepaintOutcome,
        cursor::{CursorRenderElement, render_cursor_elements},
        decoration::{DecorationElement, decoration_elements},
        frame_clear_color,
    },
};

use super::TtyDrmOutput;

smithay::backend::renderer::element::render_elements! {
    pub(super) TtyRenderElement<=GlesRenderer>;
    Space=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Cursor=CursorRenderElement<GlesRenderer>,
    Border=SolidColorRenderElement,
    Titlebar=MemoryRenderBufferRenderElement<GlesRenderer>,
}

impl std::fmt::Debug for TtyRenderElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Space(element) => f.debug_tuple("Space").field(element).finish(),
            Self::Cursor(element) => f.debug_tuple("Cursor").field(element).finish(),
            Self::Border(element) => f.debug_tuple("Border").field(element).finish(),
            Self::Titlebar(element) => f.debug_tuple("Titlebar").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

pub(super) fn render_output_frame(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    drm_output: &mut TtyDrmOutput,
    output: &Output,
    fallback_color: [f32; 4],
) -> (RepaintOutcome, bool) {
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let render_spaces = fullscreen_space
        .as_ref()
        .map_or_else(|| vec![&state.space], |space| vec![space]);
    let clear_color = frame_clear_color(fullscreen_space.is_some(), fallback_color);
    let Some(output_geometry) = state.space.output_geometry(output) else {
        tracing::warn!(output = %output.name(), "DRM output is not mapped in the compositor space");
        return (RepaintOutcome::Failed, false);
    };
    let mut elements = Vec::new();
    if let Some(pointer) = state.seat.get_pointer() {
        let pointer_loc = pointer.current_location();
        let margin = 128.0;
        let near_output = pointer_loc.x >= output_geometry.loc.x as f64 - margin
            && pointer_loc.x <= (output_geometry.loc.x + output_geometry.size.w) as f64 + margin
            && pointer_loc.y >= output_geometry.loc.y as f64 - margin
            && pointer_loc.y <= (output_geometry.loc.y + output_geometry.size.h) as f64 + margin;
        if near_output {
            match render_cursor_elements(
                renderer,
                &state.cursor_status,
                pointer_loc - output_geometry.loc.to_f64(),
                output.current_scale().fractional_scale(),
                &state.cursor_buffer,
            ) {
                Ok(cursor_elements) => {
                    elements.extend(cursor_elements.into_iter().map(TtyRenderElement::from))
                }
                Err(error) => tracing::warn!(?error, "failed to render cursor"),
            }
        }
    }

    match space_render_elements::<_, Window, _>(renderer, render_spaces, output, 1.0) {
        Ok(space_elements) => elements.extend(space_elements.into_iter().map(TtyRenderElement::from)),
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to collect output render elements");
            return (RepaintOutcome::Failed, false);
        }
    };

    if fullscreen_space.is_none() {
        elements.extend(decoration_elements(state, renderer, output).into_iter().map(
            |element| match element {
                DecorationElement::Border(element) => TtyRenderElement::Border(element),
                DecorationElement::Titlebar(element) => TtyRenderElement::Titlebar(element),
            },
        ));
    }

    match drm_output.render_frame(renderer, &elements, clear_color, FrameFlags::DEFAULT) {
        Ok(result) if !result.is_empty => match drm_output.queue_frame(()) {
            Ok(()) => (RepaintOutcome::Submitted, true),
            Err(error) => {
                tracing::warn!(?error, output = %output.name(), "failed to queue DRM frame");
                (RepaintOutcome::Failed, false)
            }
        },
        Ok(_) => (RepaintOutcome::NoDamage, false),
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to render DRM frame");
            (RepaintOutcome::Failed, false)
        }
    }
}
