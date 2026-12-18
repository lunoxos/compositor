use std::collections::VecDeque;

use smithay::{
    backend::input::InputTime,
    desktop::Window,
    input::pointer::MotionEvent,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::compositor::Lucompositor;

use super::{
    decoration::{window_content_size, window_inset},
    geometry::{maximized_drag_restore_location, tile_geometry},
    kind::{WindowStateUpdate, apply_window_state, managed_surface},
    types::{MinimizedWindow, TileSide, TiledWindow},
};

mod fullscreen;

impl Lucompositor {
    pub(crate) fn maximize_window(&mut self, wl_surface: &WlSurface) {
        self.maximize_window_on_output(wl_surface, None);
    }

    pub(crate) fn maximize_window_on_output(
        &mut self,
        wl_surface: &WlSurface,
        target_output: Option<Output>,
    ) {
        if self.fullscreen_windows.contains_key(wl_surface) {
            self.leave_fullscreen(wl_surface);
        }
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(output_geometry) = target_output
            .or_else(|| self.output_for_window(&window))
            .and_then(|output| self.usable_geometry_for_output(&output))
        else {
            return;
        };

        self.begin_resize_animation(&window, false);
        let tile_restore = self
            .tiled_windows
            .remove(wl_surface)
            .map(|tiled| tiled.restore_geometry);
        self.maximized_windows
            .entry(wl_surface.clone())
            .or_insert_with(|| {
                tile_restore.unwrap_or_else(|| Rectangle::new(location, window.geometry().size))
            });
        self.foreign_toplevel_state.set_maximized(wl_surface, true);

        let content_size = window_content_size(&window, output_geometry.size);
        let inset = window_inset(&window);
        apply_window_state(
            &window,
            WindowStateUpdate {
                maximized: Some(true),
                tiled: Some(None),
                size: Some(Some(content_size)),
                ..Default::default()
            },
        );
        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space
            .map_element(window.clone(), output_geometry.loc + inset, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
    }

    pub(crate) fn restore_maximized_window(
        &mut self,
        wl_surface: &WlSurface,
        pointer_location: Option<Point<f64, Logical>>,
    ) -> Option<Point<i32, Logical>> {
        let restore_geometry = self.maximized_windows.remove(wl_surface);
        self.foreign_toplevel_state.set_maximized(wl_surface, false);
        let window = self.window_for_surface(wl_surface)?;
        self.begin_resize_animation(&window, pointer_location.is_some());
        apply_window_state(
            &window,
            WindowStateUpdate {
                maximized: Some(false),
                tiled: Some(None),
                size: Some(restore_geometry.map(|geometry| geometry.size)),
                ..Default::default()
            },
        );

        let geometry = restore_geometry?;
        let location = if let Some(pointer) = pointer_location {
            let maximized_location = self.space.element_location(&window)?;
            let maximized_width = window.geometry().size.w;
            maximized_drag_restore_location(
                pointer,
                maximized_location,
                maximized_width,
                geometry,
            )
        } else {
            geometry.loc
        };

        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space.map_element(window.clone(), location, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
        Some(location)
    }

    pub(crate) fn toggle_maximized(&mut self, wl_surface: &WlSurface) {
        if self.maximized_windows.contains_key(wl_surface) {
            self.restore_maximized_window(wl_surface, None);
        } else {
            self.maximize_window(wl_surface);
        }
    }

    pub(crate) fn tile_window(&mut self, wl_surface: &WlSurface, side: TileSide) {
        self.tile_window_on_output(wl_surface, side, None);
    }

    pub(crate) fn tile_window_on_output(
        &mut self,
        wl_surface: &WlSurface,
        side: TileSide,
        target_output: Option<Output>,
    ) {
        if self.fullscreen_windows.contains_key(wl_surface) {
            self.leave_fullscreen(wl_surface);
        }
        if self
            .tiled_windows
            .get(wl_surface)
            .is_some_and(|tiled| tiled.side == side)
        {
            self.restore_tiled_window(wl_surface, None);
            return;
        }
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        self.begin_resize_animation(&window, false);
        let Some(usable_geometry) = target_output
            .or_else(|| self.output_for_window(&window))
            .and_then(|output| self.usable_geometry_for_output(&output))
        else {
            return;
        };

        let restore_geometry = self
            .tiled_windows
            .remove(wl_surface)
            .map(|tiled| tiled.restore_geometry)
            .or_else(|| self.maximized_windows.remove(wl_surface))
            .unwrap_or_else(|| Rectangle::new(location, window.geometry().size));
        self.foreign_toplevel_state.set_maximized(wl_surface, false);

        let tile_rect = tile_geometry(usable_geometry, side);
        self.tiled_windows.insert(
            wl_surface.clone(),
            TiledWindow {
                side,
                restore_geometry,
            },
        );

        let content_size = window_content_size(&window, tile_rect.size);
        let inset = window_inset(&window);
        apply_window_state(
            &window,
            WindowStateUpdate {
                maximized: Some(false),
                tiled: Some(Some(side)),
                size: Some(Some(content_size)),
                ..Default::default()
            },
        );
        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space
            .map_element(window.clone(), tile_rect.loc + inset, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
    }

    pub(crate) fn restore_tiled_window(
        &mut self,
        wl_surface: &WlSurface,
        pointer_location: Option<Point<f64, Logical>>,
    ) -> Option<Point<i32, Logical>> {
        let restore_geometry = self
            .tiled_windows
            .remove(wl_surface)
            .map(|tiled| tiled.restore_geometry);
        let window = self.window_for_surface(wl_surface)?;
        self.begin_resize_animation(&window, pointer_location.is_some());
        apply_window_state(
            &window,
            WindowStateUpdate {
                tiled: Some(None),
                size: Some(restore_geometry.map(|geometry| geometry.size)),
                ..Default::default()
            },
        );

        let geometry = restore_geometry?;
        let location = if let Some(pointer) = pointer_location {
            let tiled_location = self.space.element_location(&window)?;
            let tiled_width = window.geometry().size.w;
            maximized_drag_restore_location(pointer, tiled_location, tiled_width, geometry)
        } else {
            geometry.loc
        };

        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space.map_element(window.clone(), location, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
        Some(location)
    }

    fn minimize_single_window(&mut self, wl_surface: &WlSurface) {
        if self.fullscreen_windows.contains_key(wl_surface) {
            self.leave_fullscreen(wl_surface);
        }
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };

        self.animate_minimize(&window);
        window.set_activated(false);
        apply_window_state(
            &window,
            WindowStateUpdate {
                suspended: Some(true),
                ..Default::default()
            },
        );

        self.space.unmap_elem(&window);
        self.minimized_windows.insert(
            wl_surface.clone(),
            MinimizedWindow { window, location },
        );
        self.foreign_toplevel_state
            .set_minimized(wl_surface, true);
        self.foreign_toplevel_state
            .set_activated(wl_surface, false);
        self.demote_window_mru(wl_surface);
    }

    pub(crate) fn minimize_window(&mut self, wl_surface: &WlSurface) {
        let surfaces = if self.settings.attach_modal_dialogs()
            && let Some(window) = self.window_for_surface(wl_surface)
        {
            let root = self.root_parent_window(&window);
            let mut list = self.attached_descendants(&root);
            list.reverse();
            list.push(root);
            list.iter().filter_map(managed_surface).collect::<Vec<_>>()
        } else {
            vec![wl_surface.clone()]
        };

        for surface in surfaces {
            self.minimize_single_window(&surface);
        }

        self.refresh_pointer_location();

        self.focus_topmost_window();
    }

    pub(crate) fn refresh_pointer_location(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let location = pointer.current_location();
        let focus = self.surface_under(location);
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(self);
    }

    fn parent_of_any_surface(&self, wl_surface: &WlSurface) -> Option<WlSurface> {
        let window = self.window_for_any_surface(wl_surface)?;
        self.window_parent_surface(&window)
    }

    fn minimized_or_mapped_root(&self, wl_surface: &WlSurface) -> WlSurface {
        let mut current = wl_surface.clone();
        let mut visited = vec![current.clone()];
        while let Some(parent) = self.parent_of_any_surface(&current) {
            if visited.contains(&parent)
                || (!self.minimized_windows.contains_key(&parent)
                    && self.window_for_surface(&parent).is_none())
            {
                break;
            }
            visited.push(parent.clone());
            current = parent;
        }
        current
    }

    fn minimized_descendants(&self, root: &WlSurface) -> Vec<WlSurface> {
        let mut result = Vec::new();
        let mut queue = VecDeque::new();
        let mut visited = vec![root.clone()];
        queue.push_back(root.clone());

        while let Some(parent) = queue.pop_front() {
            for candidate in self.minimized_windows.keys() {
                if visited.contains(candidate) {
                    continue;
                }
                if self.parent_of_any_surface(candidate).as_ref() == Some(&parent) {
                    visited.push(candidate.clone());
                    result.push(candidate.clone());
                    queue.push_back(candidate.clone());
                }
            }
        }
        result
    }

    fn restore_single_window(&mut self, wl_surface: &WlSurface) -> bool {
        let Some(minimized) = self.minimized_windows.remove(wl_surface) else {
            return false;
        };
        apply_window_state(
            &minimized.window,
            WindowStateUpdate {
                suspended: Some(false),
                ..Default::default()
            },
        );
        tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
        self.space
            .map_element(minimized.window, minimized.location, true);
        self.animate_unminimize(wl_surface);
        self.foreign_toplevel_state
            .set_minimized(wl_surface, false);
        true
    }

    pub(crate) fn restore_window(&mut self, wl_surface: &WlSurface) {
        if !self.settings.attach_modal_dialogs() {
            if self.restore_single_window(wl_surface) {
                self.activate_window(wl_surface);
            }
            return;
        }

        let root = self.minimized_or_mapped_root(wl_surface);
        let descendants = self.minimized_descendants(&root);
        let mut restored_any = self.restore_single_window(&root);
        for child in descendants {
            restored_any |= self.restore_single_window(&child);
        }
        if let Some(root_window) = self.window_for_surface(&root) {
            self.sync_attached_children_positions(&root_window);
        }
        if restored_any || self.window_for_surface(&root).is_some() {
            self.activate_window(&root);
        }
    }

    pub(crate) fn reapply_snap_geometry_for_window(&mut self, window: &Window) {
        let Some(output) = self.output_for_window(window) else {
            return;
        };
        let Some(area) = self.usable_geometry_for_output(&output) else {
            return;
        };
        self.apply_snap_geometry(window, area, false);
    }

    pub(crate) fn apply_snap_geometry(
        &mut self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        raise: bool,
    ) {
        let Some(surface) = managed_surface(window) else {
            return;
        };
        let inset = window_inset(window);
        let content_rect = if self.maximized_windows.contains_key(&surface) {
            Some(area)
        } else {
            self.tiled_windows
                .get(&surface)
                .map(|tiled| tile_geometry(area, tiled.side))
        };
        let Some(content_rect) = content_rect else {
            return;
        };
        let content_size = window_content_size(window, content_rect.size);
        apply_window_state(
            window,
            WindowStateUpdate {
                size: Some(Some(content_size)),
                ..Default::default()
            },
        );
        if raise {
            tracing::debug!(at = concat!(file!(), ":", line!()), "raising window by mapping it");
            self.space.map_element(window.clone(), content_rect.loc + inset, true);
        } else {
            self.relocate_window(window, content_rect.loc + inset);
        }
    }
}
