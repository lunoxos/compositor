use std::collections::HashSet;

use smithay::{
    output::Output,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    },
    utils::SERIAL_COUNTER,
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        session_lock::{
            LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
        },
    },
};

use crate::compositor::Lucompositor;

#[derive(Default)]
pub(crate) struct SessionLock {
    pub locked: bool,
    pub surfaces: Vec<(Output, LockSurface)>,
}

impl SessionLock {
    pub(crate) fn surface_for(&self, output: &Output) -> Option<&LockSurface> {
        self.surfaces
            .iter()
            .find(|(candidate, surface)| candidate == output && surface.alive())
            .map(|(_, surface)| surface)
    }
}

#[derive(Default)]
pub(crate) struct IdleInhibitors {
    surfaces: HashSet<WlSurface>,
}

impl IdleInhibitors {
    pub(crate) fn add(&mut self, surface: WlSurface) -> bool {
        self.surfaces.insert(surface);
        self.active()
    }

    pub(crate) fn remove(&mut self, surface: &WlSurface) -> bool {
        self.surfaces.remove(surface);
        self.active()
    }

    pub(crate) fn active(&mut self) -> bool {
        self.surfaces.retain(|surface| surface.is_alive());
        !self.surfaces.is_empty()
    }
}

impl IdleNotifierHandler for Lucompositor {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

impl IdleInhibitHandler for Lucompositor {
    fn inhibit(&mut self, surface: WlSurface) {
        let inhibited = self.idle_inhibitors.add(surface);
        self.idle_notifier_state.set_is_inhibited(inhibited);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        let inhibited = self.idle_inhibitors.remove(&surface);
        self.idle_notifier_state.set_is_inhibited(inhibited);
    }
}

impl SessionLockHandler for Lucompositor {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("session locked");
        self.cancel_window_switcher();
        let serial = SERIAL_COUNTER.next_serial();
        self.dismiss_popup_grab(serial);
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.is_grabbed()
        {
            pointer.unset_grab(self, serial, smithay::backend::input::InputTime::from_millis(0));
        }
        self.session_lock.locked = true;
        self.session_lock.surfaces.clear();
        self.layer_keyboard = None;
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Option::<WlSurface>::None, serial);
        }
        confirmation.lock();
    }

    fn unlock(&mut self) {
        tracing::info!("session unlocked");
        self.session_lock.locked = false;
        self.session_lock.surfaces.clear();
        self.focus_topmost_window();
        self.update_layer_keyboard_focus();
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        let Some(output) = Output::from_resource(&wl_output) else {
            return;
        };
        if let Some(mode) = output.current_mode() {
            let size = mode
                .size
                .to_f64()
                .to_logical(output.current_scale().fractional_scale())
                .to_i32_round::<i32>();
            surface.with_pending_state(|state| {
                state.size = Some((size.w.max(1) as u32, size.h.max(1) as u32).into());
            });
        }
        surface.send_configure();
        let focus_here = self.output_for_new_window().as_ref() == Some(&output)
            || self.session_lock.surfaces.is_empty();
        let wl_surface = surface.wl_surface().clone();
        self.session_lock.surfaces.retain(|(candidate, _)| candidate != &output);
        self.session_lock.surfaces.push((output, surface));
        if focus_here && let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Some(wl_surface), SERIAL_COUNTER.next_serial());
        }
    }
}

pub(crate) const IDLE_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) fn should_blank(
    idle_for: std::time::Duration,
    timeout: Option<std::time::Duration>,
    inhibited: bool,
    already_blanked: bool,
) -> bool {
    !already_blanked && !inhibited && timeout.is_some_and(|timeout| idle_for >= timeout)
}

impl Lucompositor {
    pub(crate) fn note_user_activity(&mut self) {
        self.last_activity = std::time::Instant::now();
        self.set_idle_hint(false);
        if self.screen_blanked {
            self.screen_blanked = false;
            tracing::info!("screens woken by input");
            if let Some(ping) = self.redraw_ping.as_ref() {
                ping.ping();
            }
        }
    }

    pub(crate) fn check_idle_blank(&mut self) {
        let inhibited = self.idle_inhibitors.active();
        if should_blank(
            self.last_activity.elapsed(),
            self.settings.screen_blank_timeout(),
            inhibited,
            self.screen_blanked,
        ) {
            tracing::info!("screens blanked after inactivity");
            self.screen_blanked = true;
            self.set_idle_hint(true);
        }
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.session_lock.locked
    }

    pub(crate) fn lock_surface_under(
        &self,
        position: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) -> Option<(WlSurface, smithay::utils::Point<f64, smithay::utils::Logical>)> {
        let output = self.space.output_under(position).next()?;
        let origin = self.space.output_geometry(output)?.loc.to_f64();
        let surface = self.session_lock.surface_for(output)?;
        Some((surface.wl_surface().clone(), origin))
    }
}

#[cfg(test)]
#[path = "../../tests/session.rs"]
mod tests;
