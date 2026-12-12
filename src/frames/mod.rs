pub mod capture;
pub mod cursor;
pub mod gtk_frames;
pub mod gtk_shadow;
pub mod decoration;
pub mod scene;
pub mod animation;
pub mod window_animations;

use std::time::Duration;

use smithay::{
    desktop::{layer_map_for_output, utils::send_frames_surface_tree},
    input::pointer::CursorImageStatus,
    output::Output,
    utils::IsAlive,
};

use crate::compositor::Lucompositor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepaintOutcome {
    Submitted,
    NoDamage,
    Failed,
}

pub fn post_repaint(outcome: RepaintOutcome, send_frame_callbacks: impl FnOnce()) {
    if matches!(
        outcome,
        RepaintOutcome::Submitted | RepaintOutcome::NoDamage
    ) {
        send_frame_callbacks();
    }
}

pub fn frame_clear_color(has_fullscreen: bool, fallback_color: [f32; 4]) -> [f32; 4] {
    if has_fullscreen {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        fallback_color
    }
}

pub fn send_frame_callbacks(
    state: &mut Lucompositor,
    output: &Output,
    throttle: Option<Duration>,
) {
    let frame_time = state.start_time.elapsed();
    if let Some(surface) = state.session_lock.surface_for(output) {
        send_frames_surface_tree(
            surface.wl_surface(),
            output,
            frame_time,
            throttle,
            |_, _| Some(output.clone()),
        );
    }
    if let Some(fullscreen) = state.fullscreen_window_for_output(output) {
        fullscreen.window.send_frame(
            output,
            frame_time,
            throttle,
            |_, _| Some(output.clone()),
        );
    } else {
        state.space.elements().for_each(|window| {
            window.send_frame(output, frame_time, throttle, |_, _| Some(output.clone()));
        });
    }

    let layer_map = layer_map_for_output(output);
    for layer in layer_map.layers() {
        layer.send_frame(output, frame_time, throttle, |_, _| Some(output.clone()));
    }

    if let CursorImageStatus::Surface(ref surface) = state.cursor_status {
        if surface.alive() {
            send_frames_surface_tree(
                surface,
                output,
                frame_time,
                Some(Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        } else {
            state.cursor_status = CursorImageStatus::default_named();
        }
    }

    state.space.refresh();
    state.popups.cleanup();
}

#[cfg(test)]
#[path = "../../tests/frames.rs"]
mod tests;
