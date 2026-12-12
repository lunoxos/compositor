use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use smithay::{
    desktop::Window,
    reexports::{
        rustix::process::{Pid, Signal, kill_process},
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    utils::SERIAL_COUNTER,
    wayland::shell::xdg::ShellClient,
};

use crate::compositor::Lucompositor;

use super::managed_surface;

pub const PING_TIMEOUT: Duration = Duration::from_secs(5);
pub const CHECK_INTERVAL: Duration = Duration::from_secs(1);
pub const WAIT_SNOOZE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangChoice {
    Wait,
    ForceQuit,
}

pub fn hang_choice(action: &str) -> Option<HangChoice> {
    match action {
        "wait" => Some(HangChoice::Wait),
        "force-quit" => Some(HangChoice::ForceQuit),
        _ => None,
    }
}

pub fn stopped_answering(ping_sent: Instant, now: Instant) -> bool {
    now.saturating_duration_since(ping_sent) >= PING_TIMEOUT
}

pub fn should_ask_again(snoozed_until: Option<Instant>, now: Instant) -> bool {
    snoozed_until.is_none_or(|until| now >= until)
}

#[derive(Debug, Clone)]
pub struct HungWindow {
    pub dialog: Option<u32>,
    pub snoozed_until: Option<Instant>,
}

#[derive(Default)]
pub struct HangTracker {
    pub pings: HashMap<WlSurface, Instant>,
    pub hung: HashMap<WlSurface, HungWindow>,
    pub dialog_parents: HashMap<WlSurface, WlSurface>,
    pub awaiting_dialog: VecDeque<WlSurface>,
    pub dialog_requests: HashMap<u32, WlSurface>,
    x11_timestamp: u32,
}

impl HangTracker {
    pub fn parent_of_dialog(&self, dialog: &WlSurface) -> Option<WlSurface> {
        self.dialog_parents.get(dialog).cloned()
    }

    pub fn is_hung(&self, surface: &WlSurface) -> bool {
        self.hung.contains_key(surface)
    }
}

impl Lucompositor {
    pub(crate) fn ping_window(&mut self, window: &Window) {
        let Some(surface) = managed_surface(window) else {
            return;
        };
        if self.hangs.pings.contains_key(&surface) {
            return;
        }
        let sent = if let Some(toplevel) = window.toplevel() {
            toplevel.client().send_ping(SERIAL_COUNTER.next_serial()).is_ok()
        } else if let Some(x11) = window.x11_surface() {
            self.hangs.x11_timestamp = self.hangs.x11_timestamp.wrapping_add(1).max(1);
            x11.send_ping(self.hangs.x11_timestamp).is_ok()
        } else {
            false
        };
        if sent {
            tracing::debug!("checking that a window still responds");
            self.hangs.pings.insert(surface, Instant::now());
        } else {
            tracing::debug!("could not check whether a window responds");
        }
    }

    pub(crate) fn window_answered(&mut self, surface: &WlSurface) {
        self.hangs.pings.remove(surface);
        if let Some(hung) = self.hangs.hung.remove(surface) {
            tracing::info!("a window that stopped responding is answering again");
            if let Some(dialog) = hung.dialog {
                self.close_hang_dialog(dialog);
            }
        }
    }

    pub(crate) fn shell_client_answered(&mut self, client: &ShellClient) {
        let answering: Vec<WlSurface> = self
            .hangs
            .pings
            .keys()
            .chain(self.hangs.hung.keys())
            .filter(|surface| {
                self.toplevel_for_surface(surface)
                    .is_some_and(|toplevel| toplevel.client() == *client)
            })
            .cloned()
            .collect();
        for surface in answering {
            self.window_answered(&surface);
        }
    }

    pub(crate) fn check_responsiveness(&mut self) {
        let now = Instant::now();
        self.hangs.pings.retain(|surface, _| surface.is_alive());
        self.hangs.hung.retain(|surface, _| surface.is_alive());
        self.hangs.dialog_parents.retain(|dialog, parent| dialog.is_alive() && parent.is_alive());

        let late: Vec<WlSurface> = self
            .hangs
            .pings
            .iter()
            .filter(|(_, sent)| stopped_answering(**sent, now))
            .map(|(surface, _)| surface.clone())
            .collect();
        for surface in late {
            let entry = self.hangs.hung.entry(surface.clone()).or_insert_with(|| {
                tracing::warn!("a window stopped responding");
                HungWindow {
                    dialog: None,
                    snoozed_until: None,
                }
            });
            let ask = entry.dialog.is_none() && should_ask_again(entry.snoozed_until, now);
            if ask {
                entry.snoozed_until = None;
                self.ask_about_hung_window(&surface);
            }
        }
    }

    fn ask_about_hung_window(&mut self, surface: &WlSurface) {
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        let (title, app_id) = super::window_metadata(&window);
        let name = if title.is_empty() { app_id } else { title };
        if let Some(id) = self.request_hang_dialog(&name) {
            self.hangs.awaiting_dialog.push_back(surface.clone());
            self.hangs.dialog_requests.insert(id, surface.clone());
            if let Some(hung) = self.hangs.hung.get_mut(surface) {
                hung.dialog = Some(id);
            }
        }
    }

    pub(crate) fn adopt_hang_dialog(&mut self, dialog: &WlSurface) -> bool {
        let Some(client) = dialog.client() else {
            return false;
        };
        let from_painter = client
            .get_credentials(&self.display_handle)
            .is_ok_and(|credentials| self.gtk_frames.is_painter(credentials.pid));
        if !from_painter {
            return false;
        }
        let Some(parent) = self.hangs.awaiting_dialog.pop_front() else {
            return false;
        };
        self.hangs.dialog_parents.insert(dialog.clone(), parent);
        true
    }

    pub(crate) fn hang_dialog_answered(&mut self, id: u32, action: &str) {
        let Some(surface) = self.hangs.dialog_requests.remove(&id) else {
            return;
        };
        let choice = hang_choice(action);
        if let Some(hung) = self.hangs.hung.get_mut(&surface) {
            hung.dialog = None;
            if choice == Some(HangChoice::Wait) {
                hung.snoozed_until = Some(Instant::now() + WAIT_SNOOZE);
            }
        }
        if choice == Some(HangChoice::ForceQuit) {
            self.force_quit(&surface);
        }
    }

    fn force_quit(&mut self, surface: &WlSurface) {
        let pid = self.window_for_surface(surface).and_then(|window| {
            if let Some(x11) = window.x11_surface() {
                return x11.pid().and_then(|pid| i32::try_from(pid).ok());
            }
            surface
                .client()
                .and_then(|client| client.get_credentials(&self.display_handle).ok())
                .map(|credentials| credentials.pid)
        });
        let Some(pid) = pid.filter(|pid| *pid > 1 && *pid != std::process::id() as i32) else {
            tracing::warn!("cannot tell which process to force quit");
            return;
        };
        match Pid::from_raw(pid).map(|pid| kill_process(pid, Signal::KILL)) {
            Some(Ok(())) => tracing::warn!(pid, "force quit an app that stopped responding"),
            Some(Err(error)) => tracing::warn!(pid, %error, "could not force quit the app"),
            None => {}
        }
    }

    pub(crate) fn start_responsiveness_checks(&mut self) {
        let checks = self.handle.insert_source(
            smithay::reexports::calloop::timer::Timer::from_duration(CHECK_INTERVAL),
            |_, _, state| {
                state.check_responsiveness();
                smithay::reexports::calloop::timer::TimeoutAction::ToDuration(CHECK_INTERVAL)
            },
        );
        match checks {
            Ok(_) => tracing::info!("watching for apps that stop responding"),
            Err(error) => tracing::warn!(error = %error.error, "cannot watch for apps that stop responding"),
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/responsiveness.rs"]
mod tests;
