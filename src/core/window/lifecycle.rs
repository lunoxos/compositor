use std::collections::VecDeque;

use smithay::{
    desktop::{Window, layer_map_for_output},
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    compositor::Lucompositor,
    core::{
        placement::{self, PlacementPolicy},
        settings::TitlebarButton,
        window::{
            decoration::{
                decoration_titlebar, resize_edge_at, uses_server_side_decorations,
                window_frame_size, window_inset,
            },
            geometry::window_center,
            grabs::resize_grab::ResizeEdge,
        },
    },
    frames::decoration::titlebar_layout,
};

impl Lucompositor {
    pub(crate) fn record_window_mru(&mut self, wl_surface: &WlSurface) {
        self.window_mru.retain(|surface| surface != wl_surface);
        self.window_mru.insert(0, wl_surface.clone());
    }

    pub(crate) fn demote_window_mru(&mut self, wl_surface: &WlSurface) {
        self.window_mru.retain(|surface| surface != wl_surface);
        self.window_mru.push(wl_surface.clone());
    }

    pub(crate) fn has_window(&self, wl_surface: &WlSurface) -> bool {
        self.window_for_surface(wl_surface).is_some()
            || self.minimized_windows.contains_key(wl_surface)
            || self.hidden_workspace_windows.contains_key(wl_surface)
    }

    pub(crate) fn window_workspace(&self, wl_surface: &WlSurface) -> usize {
        *self
            .window_workspaces
            .get(wl_surface)
            .unwrap_or(&self.active_workspace)
    }

    pub(crate) fn window_for_surface(&self, wl_surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|window| Self::surface_for_window(window).as_ref() == Some(wl_surface))
            .cloned()
    }

    pub(crate) fn surface_for_window(window: &Window) -> Option<WlSurface> {
        if let Some(toplevel) = window.toplevel() {
            Some(toplevel.wl_surface().clone())
        } else {
            window.x11_surface()?.wl_surface()
        }
    }

    pub(crate) fn parent_window(&self, window: &Window) -> Option<Window> {
        let parent = window.toplevel()?.parent()?;
        let parent_window = self.window_for_surface(&parent)?;
        if parent_window == *window {
            return None;
        }
        Some(parent_window)
    }

    pub(crate) fn root_parent_window(&self, window: &Window) -> Window {
        let mut current = window.clone();
        let mut visited = vec![current.clone()];
        while let Some(parent) = self.parent_window(&current) {
            if visited.contains(&parent) {
                break;
            }
            visited.push(parent.clone());
            current = parent;
        }
        current
    }

    pub(crate) fn attached_descendants(&self, root: &Window) -> Vec<Window> {
        let mut result = Vec::new();
        let mut queue = VecDeque::new();
        let mut visited = vec![root.clone()];
        queue.push_back(root.clone());

        while let Some(parent) = queue.pop_front() {
            let Some(parent_surface) = parent.toplevel().map(|t| t.wl_surface().clone()) else {
                continue;
            };
            for candidate in self.space.elements() {
                if visited.contains(candidate) {
                    continue;
                }
                let is_child = candidate
                    .toplevel()
                    .and_then(|toplevel| toplevel.parent())
                    .is_some_and(|surface| surface == parent_surface);
                if is_child {
                    visited.push(candidate.clone());
                    result.push(candidate.clone());
                    queue.push_back(candidate.clone());
                }
            }
        }

        result
    }

    pub(crate) fn raise_with_attached(&mut self, window: &Window) {
        if !self.settings.attach_modal_dialogs() {
            self.space.raise_element(window, true);
            return;
        }
        let root = self.root_parent_window(window);
        let descendants = self.attached_descendants(&root);
        self.space.raise_element(&root, true);
        for child in descendants {
            self.space.raise_element(&child, true);
        }
    }

    pub(crate) fn move_attached_descendants(
        &mut self,
        parent: &Window,
        delta: Point<i32, Logical>,
    ) {
        if !self.settings.attach_modal_dialogs() || delta == Point::from((0, 0)) {
            return;
        }
        for child in self.attached_descendants(parent) {
            if let Some(loc) = self.space.element_location(&child) {
                self.space.map_element(child, loc + delta, false);
            }
        }
    }

    pub(crate) fn sync_attached_position(&mut self, window: &Window) {
        if !self.settings.attach_modal_dialogs() {
            return;
        }
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        let Some(parent) = self.parent_window(window) else {
            return;
        };
        let Some(parent_geometry) = self.space.element_geometry(&parent) else {
            return;
        };
        let Some(area) = self
            .output_for_window(&parent)
            .and_then(|output| self.usable_geometry_for_output(&output))
        else {
            return;
        };
        let target = placement::center_on(parent_geometry, window_frame_size(window, size), area)
            + window_inset(window);
        if self.space.element_location(window) != Some(target) {
            self.space.map_element(window.clone(), target, false);
        }
    }

    pub(crate) fn sync_attached_children_positions(&mut self, parent: &Window) {
        if !self.settings.attach_modal_dialogs() {
            return;
        }
        for child in self.attached_descendants(parent) {
            self.sync_attached_position(&child);
        }
    }

    pub(crate) fn toplevel_for_surface(&self, wl_surface: &WlSurface) -> Option<ToplevelSurface> {
        self.xdg_shell_state
            .toplevel_surfaces()
            .iter()
            .find(|toplevel| toplevel.wl_surface() == wl_surface)
            .cloned()
    }

    pub(crate) fn titlebar_window_at(&self, pos: Point<f64, Logical>) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|window| {
                let Some(toplevel) = window.toplevel() else {
                    return false;
                };
                if self.fullscreen_windows.contains_key(toplevel.wl_surface())
                    || !uses_server_side_decorations(window)
                {
                    return false;
                }
                let Some(content) = self.space.element_geometry(window) else {
                    return false;
                };
                decoration_titlebar(content)
                    .to_f64()
                    .contains(pos)
            })
            .cloned()
    }

    pub(crate) fn resize_edge_window_at(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(Window, ResizeEdge)> {
        self.space.elements().rev().find_map(|window| {
            let toplevel = window.toplevel()?;
            let surface = toplevel.wl_surface();
            if self.fullscreen_windows.contains_key(surface)
                || self.maximized_windows.contains_key(surface)
                || self.tiled_windows.contains_key(surface)
                || !uses_server_side_decorations(window)
            {
                return None;
            }
            let content = self.space.element_geometry(window)?;
            resize_edge_at(content, pos).map(|edges| (window.clone(), edges))
        })
    }

    pub(crate) fn titlebar_button_at(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(Window, TitlebarButton)> {
        let settings = self.settings.titlebar();
        self.space.elements().rev().find_map(|window| {
            let toplevel = window.toplevel()?;
            if self.fullscreen_windows.contains_key(toplevel.wl_surface())
                || !uses_server_side_decorations(window)
            {
                return None;
            }
            let content = self.space.element_geometry(window)?;
            let layout = titlebar_layout(decoration_titlebar(content), &settings);
            layout
                .buttons
                .iter()
                .find(|(_, rect)| rect.to_f64().contains(pos))
                .map(|(button, _)| (window.clone(), *button))
        })
    }

    pub(crate) fn activate_titlebar_button(&mut self, window: &Window, button: TitlebarButton) {
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        let surface = toplevel.wl_surface().clone();
        match button {
            TitlebarButton::Close => self.close_window(&surface),
            TitlebarButton::Minimize => self.minimize_window(&surface),
            TitlebarButton::Maximize => {
                if self.maximized_windows.contains_key(&surface) {
                    self.restore_maximized_window(&toplevel, None);
                } else {
                    self.maximize_window(&toplevel);
                }
            }
        }
    }

    pub(crate) fn output_for_window(&self, window: &Window) -> Option<Output> {
        let window_geometry = self.space.element_geometry(window)?;
        let window_center = window_center(window_geometry);
        self.space
            .output_under(window_center)
            .next()
            .cloned()
            .or_else(|| self.space.outputs().next().cloned())
    }

    pub(crate) fn output_geometry_for_window(
        &self,
        window: &Window,
    ) -> Option<Rectangle<i32, Logical>> {
        self.output_for_window(window)
            .and_then(|output| self.space.output_geometry(&output))
    }

    pub(crate) fn usable_geometry_for_output(
        &self,
        output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.space.output_geometry(output)?;
        let zone = layer_map_for_output(output).non_exclusive_zone();
        Some(Rectangle::new(geometry.loc + zone.loc, zone.size))
    }

    pub(crate) fn map_new_window(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let window = Window::new_wayland_window(surface);
        let location = match self
            .output_for_new_window()
            .and_then(|output| self.space.output_geometry(&output))
        {
            Some(geometry) => geometry.loc,
            None => {
                tracing::warn!("new toplevel created without an available output");
                (0, 0).into()
            }
        };
        self.space.map_element(window.clone(), location, false);
        self.window_workspaces
            .insert(wl_surface.clone(), self.active_workspace);
        self.record_window_mru(&wl_surface);
        self.pending_placement.insert(wl_surface);
        self.focus_window_from_pointer(window, SERIAL_COUNTER.next_serial());
    }

    pub(crate) fn output_for_new_window(&self) -> Option<Output> {
        self.seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .and_then(|location| self.space.output_under(location).next())
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    pub(crate) fn place_new_window_if_ready(&mut self, surface: &WlSurface) {
        if !self.pending_placement.contains(surface) {
            return;
        }
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        self.pending_placement.remove(surface);
        if self.maximized_windows.contains_key(surface)
            || self.tiled_windows.contains_key(surface)
            || self.fullscreen_windows.contains_key(surface)
        {
            return;
        }
        if let Some(location) = self.new_window_location(&window, size) {
            self.space.map_element(window, location, false);
        }
    }

    pub(crate) fn new_window_location(
        &mut self,
        window: &Window,
        size: Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        let parent = window
            .toplevel()
            .and_then(|toplevel| toplevel.parent())
            .and_then(|parent| self.window_for_surface(&parent));
        let frame_size = window_frame_size(window, size);
        if let Some(parent) = parent {
            let parent_geometry = self.space.element_geometry(&parent);
            let area = self
                .output_for_window(&parent)
                .and_then(|output| self.usable_geometry_for_output(&output));
            if let (Some(parent_geometry), Some(area)) = (parent_geometry, area) {
                return Some(placement::center_on(parent_geometry, frame_size, area) + window_inset(window));
            }
        }

        let area = self
            .output_for_new_window()
            .and_then(|output| self.usable_geometry_for_output(&output))?;
        let pointer = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location().to_i32_round())
            .unwrap_or_default();
        let policy = self.settings.window_placement();
        let mut cascade_index = 0;
        if policy == PlacementPolicy::Cascade {
            if self.space.elements().count() <= 1 {
                self.cascade_index = 0;
            }
            cascade_index = self.cascade_index;
            self.cascade_index += 1;
        }
        Some(placement::place(policy, frame_size, area, pointer, cascade_index) + window_inset(window))
    }

    pub(crate) fn activate_window(&mut self, wl_surface: &WlSurface) {
        let target_workspace = self.window_workspace(wl_surface);
        if target_workspace != self.active_workspace {
            self.switch_workspace(target_workspace);
        }

        if self.minimized_windows.contains_key(wl_surface) {
            self.restore_window(wl_surface);
            return;
        }

        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        self.space.map_element(window.clone(), location, true);
        self.raise_with_attached(&window);
        self.focus_window(wl_surface);
    }

    pub(crate) fn close_window(&self, wl_surface: &WlSurface) {
        if let Some(toplevel) = self.toplevel_for_surface(wl_surface) {
            toplevel.send_close();
            return;
        }
        if let Some(window) = self.window_for_surface(wl_surface)
            && let Some(surface) = window.x11_surface()
        {
            let _ = surface.close();
        }
    }

    pub(crate) fn destroy_window(&mut self, wl_surface: &WlSurface) {
        let was_active_window = self.window_for_surface(wl_surface).is_some();
        let parent_surface = if was_active_window && self.settings.attach_modal_dialogs() {
            self.window_for_surface(wl_surface)
                .and_then(|window| self.parent_window(&window))
                .and_then(|parent| parent.toplevel().map(|t| t.wl_surface().clone()))
        } else {
            None
        };
        if let Some(window) = self.window_for_surface(wl_surface) {
            self.space.unmap_elem(&window);
        }
        self.pending_placement.remove(wl_surface);
        self.maximized_windows.remove(wl_surface);
        self.tiled_windows.remove(wl_surface);
        self.minimized_windows.remove(wl_surface);
        self.fullscreen_windows.remove(wl_surface);
        self.hidden_workspace_windows.remove(wl_surface);
        self.hidden_workspace_fullscreen.remove(wl_surface);
        self.window_workspaces.remove(wl_surface);
        self.window_parents.remove(wl_surface);
        self.window_mru.retain(|surface| surface != wl_surface);
        self.switcher_remove_surface(wl_surface);
        self.foreign_toplevel_state.remove_toplevel(wl_surface);

        if was_active_window {
            if let Some(parent_surface) = parent_surface
                && self.window_for_surface(&parent_surface).is_some()
            {
                self.activate_window(&parent_surface);
            } else {
                self.focus_topmost_window();
            }
        }
    }

    pub(crate) fn focus_topmost_window(&mut self) {
        let focused = self
            .space
            .elements()
            .last()
            .and_then(Self::surface_for_window);
        if let Some(surface) = focused.as_ref() {
            self.focus_window(surface);
        } else {
            let serial = SERIAL_COUNTER.next_serial();
            self.dismiss_popup_grab(serial);
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(self, Option::<WlSurface>::None, serial);
            }
            self.sync_foreign_activated(None);
        }
    }

    pub(crate) fn focus_window(&mut self, wl_surface: &WlSurface) {
        let serial = SERIAL_COUNTER.next_serial();
        self.dismiss_popup_grab(serial);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };

        let target_surface = if self.settings.attach_modal_dialogs() {
            self.window_for_surface(wl_surface)
                .and_then(|window| self.attached_descendants(&window).pop())
                .and_then(|child| child.toplevel().map(|t| t.wl_surface().clone()))
                .unwrap_or_else(|| wl_surface.clone())
        } else {
            wl_surface.clone()
        };

        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(surface) = Self::surface_for_window(&window) else {
                continue;
            };
            let activated = surface == target_surface;
            window.set_activated(activated);
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
            self.foreign_toplevel_state
                .set_activated(&surface, activated);
        }
        self.record_window_mru(&target_surface);
        keyboard.set_focus(self, Some(target_surface), serial);
    }

    pub(crate) fn focus_window_from_pointer(&mut self, window: Window, serial: Serial) {
        self.raise_with_attached(&window);
        self.dismiss_popup_grab(serial);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let target = if self.settings.attach_modal_dialogs() {
            self.attached_descendants(&window).pop().unwrap_or(window)
        } else {
            window
        };
        let Some(target_surface) = Self::surface_for_window(&target) else {
            return;
        };
        self.record_window_mru(&target_surface);
        keyboard.set_focus(self, Some(target_surface.clone()), serial);
        self.space.elements().for_each(|window| {
            if let Some(toplevel) = window.toplevel().filter(|t| t.is_initial_configure_sent()) {
                toplevel.send_pending_configure();
            }
        });
        self.sync_foreign_activated(Some(&target_surface));
    }

    fn sync_foreign_activated(&mut self, active: Option<&WlSurface>) {
        let surfaces: Vec<_> = self
            .space
            .elements()
            .filter_map(|window| window.toplevel().map(|toplevel| toplevel.wl_surface().clone()))
            .collect();
        for surface in surfaces {
            let activated = Some(&surface) == active;
            self.foreign_toplevel_state.set_activated(&surface, activated);
        }
    }

    pub(crate) fn clear_window_focus(&mut self, serial: Serial) {
        self.space.elements().for_each(|window| {
            window.set_activated(false);
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
        });
        self.dismiss_popup_grab(serial);
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Option::<WlSurface>::None, serial);
        }
        self.sync_foreign_activated(None);
    }
}
