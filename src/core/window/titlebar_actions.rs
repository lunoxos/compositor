use std::time::{Duration, Instant};

use smithay::{
    desktop::Window,
    input::pointer::{Focus, GrabStartData},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{
    compositor::Lucompositor,
    core::window::{
        grabs::{MoveSurfaceGrab, ResizeSurfaceGrab, resize_grab::ResizeEdge},
        managed_surface,
    },
};

pub const DOUBLE_CLICK_DISTANCE: f64 = 5.0;
const BTN_LEFT: u32 = 0x110;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlebarAction {
    ToggleMaximize,
    Minimize,
    Menu,
    Nothing,
}

pub fn titlebar_action(name: &str) -> TitlebarAction {
    match name {
        "toggle-maximize" | "toggle-maximize-horizontally" | "toggle-maximize-vertically" => {
            TitlebarAction::ToggleMaximize
        }
        "minimize" => TitlebarAction::Minimize,
        "menu" => TitlebarAction::Menu,
        _ => TitlebarAction::Nothing,
    }
}

pub fn is_double_click(
    previous: (Instant, Point<f64, Logical>),
    now: Instant,
    location: Point<f64, Logical>,
    interval: Duration,
) -> bool {
    let (time, point) = previous;
    let distance = ((location.x - point.x).powi(2) + (location.y - point.y).powi(2)).sqrt();
    now.saturating_duration_since(time) <= interval && distance <= DOUBLE_CLICK_DISTANCE
}

impl Lucompositor {
    pub(crate) fn run_titlebar_action(&mut self, window: &Window, key: &str, location: Point<f64, Logical>) {
        let Some(surface) = managed_surface(window) else {
            return;
        };
        match titlebar_action(&self.settings.titlebar_click_action(key)) {
            TitlebarAction::ToggleMaximize => self.toggle_maximized(&surface),
            TitlebarAction::Minimize => self.minimize_window(&surface),
            TitlebarAction::Menu => self.show_window_menu(window, location),
            TitlebarAction::Nothing => {}
        }
    }

    pub(crate) fn window_menu_action(&mut self, window: &Window, action: &str) {
        let Some(surface) = managed_surface(window) else {
            return;
        };
        match action {
            "minimize" => self.minimize_window(&surface),
            "toggle-maximize" => self.toggle_maximized(&surface),
            "close" => self.close_window(&surface),
            "toggle-above" => self.toggle_always_on_top(window),
            "move" | "resize" => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let Some(initial_location) = self.space.element_location(window) else {
                    return;
                };
                let location = pointer.current_location();
                let start_data = GrabStartData {
                    focus: None,
                    button: BTN_LEFT,
                    location,
                };
                let serial = SERIAL_COUNTER.next_serial();
                if action == "move" {
                    let grab = MoveSurfaceGrab::new(start_data, window.clone(), initial_location);
                    pointer.set_grab(self, grab, serial, Focus::Clear);
                    self.show_grab_cursor(smithay::input::pointer::CursorIcon::Grabbing);
                } else {
                    let grab = ResizeSurfaceGrab::start(
                        start_data,
                        window.clone(),
                        ResizeEdge::BOTTOM_RIGHT,
                        Rectangle::new(initial_location, window.geometry().size),
                    );
                    pointer.set_grab(self, grab, serial, Focus::Clear);
                    self.show_grab_cursor(crate::core::pointer::resize_cursor_icon(ResizeEdge::BOTTOM_RIGHT));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/titlebar_actions.rs"]
mod tests;
