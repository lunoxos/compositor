use smithay::{
    backend::{
        drm::compositor::FrameFlags,
        renderer::gles::GlesRenderer,
    },
    output::Output,
};

use crate::{
    compositor::Lucompositor,
    frames::{
        RepaintOutcome,
        cursor::render_cursor_elements,
        frame_clear_color,
        scene::{SceneElement, scene_elements},
    },
};

use super::TtyDrmOutput;

pub(super) type TtyRenderElement = SceneElement;

pub(super) fn render_output_frame(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    drm_output: &mut TtyDrmOutput,
    output: &Output,
    fallback_color: [f32; 4],
) -> (RepaintOutcome, bool) {
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let clear_color = frame_clear_color(fullscreen_space.is_some() || state.screen_blanked, fallback_color);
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
                &mut state.cursor_manager,
                &state.cursor_status,
                pointer_loc - output_geometry.loc.to_f64(),
                output.current_scale().fractional_scale(),
            ) {
                Ok(cursor_elements) => {
                    elements.extend(cursor_elements.into_iter().map(TtyRenderElement::from))
                }
                Err(error) => tracing::warn!(?error, "failed to render cursor"),
            }
        }
    }

    match scene_elements(state, renderer, output, fullscreen_space.as_ref()) {
        Some(scene) => elements.extend(scene),
        None => {
            tracing::warn!(output = %output.name(), "failed to collect output render elements");
            return (RepaintOutcome::Failed, false);
        }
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
