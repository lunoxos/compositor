use smithay::{
    backend::{
        drm::compositor::FrameFlags,
        renderer::{
            element::{RenderElementStates, default_primary_scanout_output_compare, utils::select_dmabuf_feedback},
            gles::GlesRenderer,
        },
    },
    desktop::utils::{surface_primary_scanout_output, update_surface_primary_scanout_output},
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

use super::{OutputDmabufFeedback, TtyDrmOutput};

pub(super) type TtyRenderElement = SceneElement;

pub(super) fn render_output_frame(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    drm_output: &mut TtyDrmOutput,
    output: &Output,
    fallback_color: [f32; 4],
    feedback: Option<&OutputDmabufFeedback>,
) -> (RepaintOutcome, bool) {
    if state.debug_gpu_hang {
        return (RepaintOutcome::Failed, false);
    }
    state.keep_always_on_top_windows_above();
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let clear_color = frame_clear_color(fullscreen_space.is_some() || state.screen_blanked, fallback_color);
    let Some(output_geometry) = state.space.output_geometry(output) else {
        tracing::warn!(output = %output.name(), "DRM output is not mapped in the compositor space");
        return (RepaintOutcome::Failed, false);
    };
    let mut elements = Vec::new();
    if let Some(pointer) = state.seat.get_pointer().filter(|_| !state.safe_mode.is_on()) {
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

    let result = match drm_output.render_frame(renderer, &elements, clear_color, FrameFlags::DEFAULT) {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to render DRM frame");
            return (RepaintOutcome::Failed, false);
        }
    };
    update_scanout_feedback(state, output, &result.states, feedback);
    if result.is_empty {
        return (RepaintOutcome::NoDamage, false);
    }
    let mut presentation = smithay::desktop::utils::OutputPresentationFeedback::new(output);
    for window in state.space.elements() {
        if state.space.outputs_for_element(window).contains(output) {
            window.take_presentation_feedback(&mut presentation, surface_primary_scanout_output, |surface, _| {
                smithay::desktop::utils::surface_presentation_feedback_flags_from_states(surface, None, &result.states)
            });
        }
    }
    for layer in smithay::desktop::layer_map_for_output(output).layers() {
        layer.take_presentation_feedback(&mut presentation, surface_primary_scanout_output, |surface, _| {
            smithay::desktop::utils::surface_presentation_feedback_flags_from_states(surface, None, &result.states)
        });
    }
    match drm_output.queue_frame(Some(presentation)) {
        Ok(()) => (RepaintOutcome::Submitted, true),
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to queue DRM frame");
            (RepaintOutcome::Failed, false)
        }
    }
}

fn update_scanout_feedback(
    state: &Lucompositor,
    output: &Output,
    states: &RenderElementStates,
    feedback: Option<&OutputDmabufFeedback>,
) {
    for window in state.space.elements() {
        window.with_surfaces(|surface, data| {
            update_surface_primary_scanout_output(surface, output, data, None, states, default_primary_scanout_output_compare);
        });
        if let Some(feedback) = feedback {
            window.send_dmabuf_feedback(output, surface_primary_scanout_output, |surface, _| {
                select_dmabuf_feedback(surface, states, &feedback.render, &feedback.scanout)
            });
        }
    }
    let layer_map = smithay::desktop::layer_map_for_output(output);
    for layer in layer_map.layers() {
        layer.with_surfaces(|surface, data| {
            update_surface_primary_scanout_output(surface, output, data, None, states, default_primary_scanout_output_compare);
        });
        if let Some(feedback) = feedback {
            layer.send_dmabuf_feedback(output, surface_primary_scanout_output, |surface, _| {
                select_dmabuf_feedback(surface, states, &feedback.render, &feedback.scanout)
            });
        }
    }
}
