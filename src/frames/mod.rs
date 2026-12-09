pub mod cursor;
pub mod decoration;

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

/// Invoke frame callbacks only when a repaint either submitted a frame or had no damage.
pub fn post_repaint(outcome: RepaintOutcome, send_frame_callbacks: impl FnOnce()) {
    if matches!(
        outcome,
        RepaintOutcome::Submitted | RepaintOutcome::NoDamage
    ) {
        send_frame_callbacks();
    }
}

/// Return black when a fullscreen window owns the output, or the configured fallback color.
pub fn frame_clear_color(has_fullscreen: bool, fallback_color: [f32; 4]) -> [f32; 4] {
    if has_fullscreen {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        fallback_color
    }
}

/// Send Wayland frame callbacks for visible windows and layer surfaces on `output`.
pub fn send_frame_callbacks(
    state: &mut Lucompositor,
    output: &Output,
    throttle: Option<Duration>,
) {
    let frame_time = state.start_time.elapsed();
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
mod tests {
    use super::{RepaintOutcome, frame_clear_color, post_repaint};

    #[test]
    fn successful_repaint_sends_frame_callbacks_even_without_damage() {
        for outcome in [RepaintOutcome::Submitted, RepaintOutcome::NoDamage] {
            let mut callbacks_sent = false;
            post_repaint(outcome, || callbacks_sent = true);
            assert!(callbacks_sent, "callbacks not sent for {outcome:?}");
        }
    }

    #[test]
    fn failed_repaint_does_not_send_frame_callbacks() {
        let mut callbacks_sent = false;
        post_repaint(RepaintOutcome::Failed, || callbacks_sent = true);
        assert!(!callbacks_sent);
    }

    #[test]
    fn fullscreen_frames_clear_to_black() {
        let fallback = [0.1, 0.2, 0.3, 1.0];
        assert_eq!(frame_clear_color(true, fallback), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(frame_clear_color(false, fallback), fallback);
    }
}
