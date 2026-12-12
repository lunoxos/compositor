pub mod capture;
pub mod crash_dialog;
pub mod cursor;
pub mod gtk_frames;
pub mod gtk_shadow;
pub mod decoration;
pub mod scene;
pub mod animation;
pub mod window_animations;

use std::time::{Duration, Instant};

use smithay::{
    desktop::{PopupManager, layer_map_for_output, utils::send_frames_surface_tree},
    input::pointer::CursorImageStatus,
    output::Output,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::IsAlive,
    wayland::{
        compositor::{SurfaceAttributes, TraversalAction, with_surface_tree_downward},
        seat::WaylandFocus,
    },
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

pub fn surface_tree_wants_frame(surface: &WlSurface) -> bool {
    let wants = std::cell::Cell::new(false);
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            if !wants.get()
                && !states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .frame_callbacks
                    .is_empty()
            {
                wants.set(true);
            }
        },
        |_, _, _| !wants.get(),
    );
    wants.get()
}

fn tree_and_popups_want_frame(surface: &WlSurface) -> bool {
    surface_tree_wants_frame(surface)
        || PopupManager::popups_for_surface(surface).any(|(popup, _)| surface_tree_wants_frame(popup.wl_surface()))
}

impl Lucompositor {
    pub(crate) fn has_pending_frame_callbacks(&self, output: &Output) -> bool {
        if let Some(surface) = self.session_lock.surface_for(output)
            && surface_tree_wants_frame(surface.wl_surface())
        {
            return true;
        }
        let windows_want = self.space.elements().any(|window| {
            self.space.outputs_for_element(window).contains(output)
                && window
                    .wl_surface()
                    .is_some_and(|surface| tree_and_popups_want_frame(&surface))
        });
        if windows_want {
            return true;
        }
        let layer_map = layer_map_for_output(output);
        if layer_map
            .layers()
            .any(|layer| tree_and_popups_want_frame(layer.wl_surface()))
        {
            return true;
        }
        matches!(&self.cursor_status, CursorImageStatus::Surface(surface) if surface.alive() && surface_tree_wants_frame(surface))
    }

    pub(crate) fn wants_another_frame(&self, output: &Output, now: Instant) -> bool {
        self.animations_running(now) || self.has_pending_frame_callbacks(output)
    }

    pub(crate) fn run_redraw_hook(&mut self) {
        if let Some(mut hook) = self.redraw_hook.take() {
            hook(self);
            if self.redraw_hook.is_none() {
                self.redraw_hook = Some(hook);
            }
        }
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

pub(crate) fn release_frame_barriers(state: &mut Lucompositor, output: &Output, frame_target: Duration) {
    use smithay::{
        utils::{Monotonic, Time},
        wayland::{commit_timing::CommitTimerBarrierStateUserData, fifo::FifoBarrierCachedState},
    };
    let target: Time<Monotonic> = frame_target.into();
    let first_output = state.space.outputs().next() == Some(output);
    let mut roots: Vec<WlSurface> = Vec::new();
    for window in state.space.elements() {
        let outputs = state.space.outputs_for_element(window);
        if (outputs.contains(output) || (first_output && outputs.is_empty()))
            && let Some(surface) = window.wl_surface()
        {
            roots.push(surface.into_owned());
        }
    }
    if first_output {
        roots.extend(state.minimized_windows.values().filter_map(|minimized| minimized.window.wl_surface().map(|surface| surface.into_owned())));
        roots.extend(state.hidden_workspace_windows.values().filter_map(|hidden| hidden.window.wl_surface().map(|surface| surface.into_owned())));
    }
    roots.extend(layer_map_for_output(output).layers().map(|layer| layer.wl_surface().clone()));
    let mut popups = Vec::new();
    for root in &roots {
        popups.extend(PopupManager::popups_for_surface(root).map(|(popup, _)| popup.wl_surface().clone()));
    }
    roots.extend(popups);

    let mut clients = Vec::new();
    for root in &roots {
        let released = std::cell::Cell::new(false);
        with_surface_tree_downward(
            root,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |_, states, _| {
                if let Some(barrier) = states.cached_state.get::<FifoBarrierCachedState>().current().barrier.take() {
                    barrier.signal();
                    released.set(true);
                }
                if let Some(timers) = states.data_map.get::<CommitTimerBarrierStateUserData>()
                    && timers.lock().unwrap().signal_until(target)
                {
                    released.set(true);
                }
            },
            |_, _, _| true,
        );
        if released.get()
            && let Some(client) = root.client()
            && !clients.contains(&client)
        {
            clients.push(client);
        }
    }
    let display_handle = state.display_handle.clone();
    for client in clients {
        let compositor_state =
            <Lucompositor as smithay::wayland::compositor::CompositorHandler>::client_compositor_state(state, &client);
        compositor_state.blocker_cleared(state, &display_handle);
    }
}
