pub mod grabs;

use std::collections::VecDeque;

use smithay::{
    backend::input::InputTime,
    desktop::{Space, Window, layer_map_for_output},
    input::pointer::MotionEvent,
    output::Output,
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel,
        },
        wayland_server::{
            Resource,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    compositor::Lucompositor,
    core::{
        input::{clamp_pointer_to_outputs, output_geometries},
        placement::{self, PlacementPolicy},
    },
};

pub struct MinimizedWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
}

/// Upper bound of the `workspace-count` setting, matching the
/// `switch-workspace-1..9` and `move-to-workspace-1..9` shortcuts.
pub const MAX_WORKSPACE_COUNT: usize = 9;

/// Height of the server-side titlebar, in logical pixels.
pub const DECORATION_TITLEBAR_HEIGHT: i32 = 30;
/// Width of the server-side window border, in logical pixels.
pub const DECORATION_BORDER_WIDTH: i32 = 2;

/// Offset from the frame's top-left corner to the window content.
pub fn decoration_inset() -> Point<i32, Logical> {
    Point::from((
        DECORATION_BORDER_WIDTH,
        DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH,
    ))
}

/// The decoration frame drawn around a window's content.
pub fn decoration_frame(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        content.loc - decoration_inset(),
        Size::from((
            content.size.w + DECORATION_BORDER_WIDTH * 2,
            content.size.h + DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH * 2,
        )),
    )
}

/// The titlebar strip of a window's decoration frame.
pub fn decoration_titlebar(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let frame = decoration_frame(content);
    Rectangle::new(
        frame.loc,
        Size::from((
            frame.size.w,
            DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH,
        )),
    )
}

/// Content size for a window that fills a decorated frame of `frame_size`.
pub fn decorated_content_size(frame_size: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((
        (frame_size.w - DECORATION_BORDER_WIDTH * 2).max(1),
        (frame_size.h - DECORATION_TITLEBAR_HEIGHT - DECORATION_BORDER_WIDTH * 2).max(1),
    ))
}

/// Frame size needed to give a window `content_size` of content.
pub fn decorated_frame_size(content_size: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((
        content_size.w + DECORATION_BORDER_WIDTH * 2,
        content_size.h + DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH * 2,
    ))
}

/// Whether the compositor draws a frame around `window`.
///
/// Decorations are opt-in: only a toplevel that negotiated `Mode::ServerSide`
/// through xdg-decoration gets compositor chrome. Clients drawing their own
/// decorations (GTK and other CSD toolkits) are left untouched.
pub(crate) fn uses_server_side_decorations(window: &Window) -> bool {
    window
        .toplevel()
        .and_then(|toplevel| toplevel.with_pending_state(|state| state.decoration_mode))
        .is_some_and(|mode| mode == Mode::ServerSide)
}

/// Offset from the frame's top-left corner to `window`'s content.
pub(crate) fn window_inset(window: &Window) -> Point<i32, Logical> {
    if uses_server_side_decorations(window) {
        decoration_inset()
    } else {
        Point::from((0, 0))
    }
}

/// Content size `window` gets when it may occupy a frame of `frame_size`.
pub(crate) fn window_content_size(
    window: &Window,
    frame_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    if uses_server_side_decorations(window) {
        decorated_content_size(frame_size)
    } else {
        frame_size
    }
}

/// Space `window` needs for `content_size`, including decorations only when drawn.
pub(crate) fn window_frame_size(
    window: &Window,
    content_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    if uses_server_side_decorations(window) {
        decorated_frame_size(content_size)
    } else {
        content_size
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSide {
    Left,
    Right,
}

pub struct TiledWindow {
    pub side: TileSide,
    pub restore_geometry: Rectangle<i32, Logical>,
}

pub struct FullscreenWindow {
    pub window: Window,
    pub output: Output,
    pub restore_geometry: Rectangle<i32, Logical>,
    pub was_maximized: bool,
}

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
            .find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
            })
            .cloned()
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

    /// The topmost window whose titlebar is under `pos`.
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

    /// Output area left after layer-shell exclusive zones (panels), in space coordinates.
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
        // The window's size is unknown until its first buffer: it is placed then.
        self.pending_placement.insert(wl_surface);
        self.focus_window_from_pointer(window, SERIAL_COUNTER.next_serial());
    }

    /// The output under the pointer, else the first one.
    fn output_for_new_window(&self) -> Option<Output> {
        self.seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .and_then(|location| self.space.output_under(location).next())
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    /// Place a new window once it has a size, on its first buffer commit.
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
        // Maximized, tiled, and fullscreen windows already have their position.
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

    fn new_window_location(
        &mut self,
        window: &Window,
        size: Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        // A dialog opens centered on its parent, whatever the placement setting.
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
            // Start over once the screen is empty again.
            if self.space.elements().count() <= 1 {
                self.cascade_index = 0;
            }
            cascade_index = self.cascade_index;
            self.cascade_index += 1;
        }
        Some(placement::place(policy, frame_size, area, pointer, cascade_index) + window_inset(window))
    }

    pub(crate) fn maximize_window(&mut self, surface: &ToplevelSurface) {
        self.maximize_window_on_output(surface, None);
    }

    pub(crate) fn maximize_window_on_output(
        &mut self,
        surface: &ToplevelSurface,
        target_output: Option<Output>,
    ) {
        let wl_surface = surface.wl_surface().clone();
        if self.fullscreen_windows.contains_key(&wl_surface) {
            self.leave_fullscreen(surface);
        }
        let Some(window) = self.window_for_surface(&wl_surface) else {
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

        let tile_restore = self
            .tiled_windows
            .remove(&wl_surface)
            .map(|tiled| tiled.restore_geometry);
        self.maximized_windows
            .entry(wl_surface)
            .or_insert_with(|| {
                tile_restore.unwrap_or_else(|| Rectangle::new(location, window.geometry().size))
            });

        let content_size = window_content_size(&window, output_geometry.size);
        let inset = window_inset(&window);
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
            state.size = Some(content_size);
        });
        set_tiled_states(surface, None);
        surface.send_pending_configure();
        self.space
            .map_element(window.clone(), output_geometry.loc + inset, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
    }

    pub(crate) fn restore_maximized_window(
        &mut self,
        surface: &ToplevelSurface,
        pointer_location: Option<Point<f64, Logical>>,
    ) -> Option<Point<i32, Logical>> {
        let wl_surface = surface.wl_surface();
        let restore_geometry = self.maximized_windows.remove(wl_surface);
        let restore_size = restore_geometry.as_ref().map(|geometry| geometry.size);

        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = restore_size;
        });
        set_tiled_states(surface, None);
        surface.send_pending_configure();

        let window = self.window_for_surface(wl_surface)?;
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

        self.space.map_element(window.clone(), location, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
        Some(location)
    }

    pub(crate) fn tile_window(&mut self, surface: &ToplevelSurface, side: TileSide) {
        self.tile_window_on_output(surface, side, None);
    }

    pub(crate) fn tile_window_on_output(
        &mut self,
        surface: &ToplevelSurface,
        side: TileSide,
        target_output: Option<Output>,
    ) {
        let wl_surface = surface.wl_surface().clone();
        if self.fullscreen_windows.contains_key(&wl_surface) {
            self.leave_fullscreen(surface);
        }
        if self
            .tiled_windows
            .get(&wl_surface)
            .is_some_and(|tiled| tiled.side == side)
        {
            self.restore_tiled_window(surface, None);
            return;
        }
        let Some(window) = self.window_for_surface(&wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(usable_geometry) = target_output
            .or_else(|| self.output_for_window(&window))
            .and_then(|output| self.usable_geometry_for_output(&output))
        else {
            return;
        };

        let restore_geometry = self
            .tiled_windows
            .remove(&wl_surface)
            .map(|tiled| tiled.restore_geometry)
            .or_else(|| self.maximized_windows.remove(&wl_surface))
            .unwrap_or_else(|| Rectangle::new(location, window.geometry().size));

        let tile_rect = tile_geometry(usable_geometry, side);
        self.tiled_windows.insert(
            wl_surface,
            TiledWindow {
                side,
                restore_geometry,
            },
        );

        let content_size = window_content_size(&window, tile_rect.size);
        let inset = window_inset(&window);
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = Some(content_size);
        });
        set_tiled_states(surface, Some(side));
        surface.send_pending_configure();
        self.space
            .map_element(window.clone(), tile_rect.loc + inset, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
    }

    pub(crate) fn restore_tiled_window(
        &mut self,
        surface: &ToplevelSurface,
        pointer_location: Option<Point<f64, Logical>>,
    ) -> Option<Point<i32, Logical>> {
        let wl_surface = surface.wl_surface();
        let tiled = self.tiled_windows.remove(wl_surface);
        let restore_geometry = tiled.map(|t| t.restore_geometry);
        let restore_size = restore_geometry.as_ref().map(|geometry| geometry.size);

        surface.with_pending_state(|state| {
            state.size = restore_size;
        });
        set_tiled_states(surface, None);
        surface.send_pending_configure();

        let window = self.window_for_surface(wl_surface)?;
        let geometry = restore_geometry?;
        let location = if let Some(pointer) = pointer_location {
            let tiled_location = self.space.element_location(&window)?;
            let tiled_width = window.geometry().size.w;
            maximized_drag_restore_location(pointer, tiled_location, tiled_width, geometry)
        } else {
            geometry.loc
        };

        self.space.map_element(window.clone(), location, true);
        self.sync_attached_children_positions(&window);
        self.raise_with_attached(&window);
        Some(location)
    }

    pub(crate) fn fullscreen_window(
        &mut self,
        surface: &ToplevelSurface,
        requested_output: Option<WlOutput>,
    ) {
        let wl_surface = surface.wl_surface().clone();
        let Some(window) = self.window_for_surface(&wl_surface) else {
            surface.send_configure();
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            surface.send_configure();
            return;
        };
        let output = requested_output
            .as_ref()
            .and_then(|requested| {
                self.space
                    .outputs()
                    .find(|output| output.owns(requested))
                    .cloned()
            })
            .or_else(|| self.output_for_window(&window));
        let Some(output) = output else {
            surface.send_configure();
            return;
        };
        let Some(output_geometry) = self.space.output_geometry(&output) else {
            surface.send_configure();
            return;
        };

        let replaced_surface = self
            .fullscreen_window_for_output(&output)
            .and_then(|fullscreen| fullscreen.window.toplevel())
            .map(|toplevel| toplevel.wl_surface().clone())
            .filter(|fullscreen_surface| fullscreen_surface != &wl_surface);
        if let Some(replaced_surface) = replaced_surface {
            if let Some(previous) = self.toplevel_for_surface(&replaced_surface) {
                self.leave_fullscreen(&previous);
            } else {
                self.fullscreen_windows.remove(&replaced_surface);
            }
        }

        let tile_restore = self
            .tiled_windows
            .remove(&wl_surface)
            .map(|tiled| tiled.restore_geometry);
        let existing = self.fullscreen_windows.remove(&wl_surface);
        let was_maximized = existing
            .as_ref()
            .map(|fullscreen| fullscreen.was_maximized)
            .unwrap_or_else(|| self.maximized_windows.contains_key(&wl_surface));
        let restore_geometry = existing
            .map(|fullscreen| fullscreen.restore_geometry)
            .or(tile_restore)
            .unwrap_or_else(|| Rectangle::new(location, window.geometry().size));
        let client_output = self
            .display_handle
            .get_client(wl_surface.id())
            .ok()
            .and_then(|client| output.client_outputs(&client).next());

        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.states.set(xdg_toplevel::State::Fullscreen);
            state.size = Some(output_geometry.size);
            state.fullscreen_output = client_output;
        });
        set_tiled_states(surface, None);
        surface.send_pending_configure();
        self.space.map_element(window.clone(), output_geometry.loc, true);
        self.fullscreen_windows.insert(
            wl_surface,
            FullscreenWindow {
                window,
                output,
                restore_geometry,
                was_maximized,
            },
        );
    }

    pub(crate) fn leave_fullscreen(&mut self, surface: &ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        let fullscreen = self.fullscreen_windows.remove(wl_surface);
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Fullscreen);
            state.fullscreen_output = None;
            if let Some(fullscreen) = fullscreen.as_ref() {
                state.size = Some(fullscreen.restore_geometry.size);
                if fullscreen.was_maximized {
                    state.states.set(xdg_toplevel::State::Maximized);
                } else {
                    state.states.unset(xdg_toplevel::State::Maximized);
                }
            } else {
                state.size = None;
            }
        });
        if let Some(fullscreen) = fullscreen {
            let window = fullscreen.window;
            self.space
                .map_element(window.clone(), fullscreen.restore_geometry.loc, true);
            self.sync_attached_children_positions(&window);
            self.raise_with_attached(&window);
        }
        surface.send_pending_configure();
    }

    fn minimize_single_window(&mut self, wl_surface: &WlSurface) {
        if self.fullscreen_windows.contains_key(wl_surface) {
            if let Some(toplevel) = self.toplevel_for_surface(wl_surface) {
                self.leave_fullscreen(&toplevel);
            }
        }
        let Some(window) = self.window_for_surface(wl_surface) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(toplevel) = window.toplevel() else {
            return;
        };

        window.set_activated(false);
        toplevel.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Suspended);
        });
        toplevel.send_pending_configure();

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
            list.into_iter()
                .filter_map(|w| w.toplevel().map(|t| t.wl_surface().clone()))
                .collect::<Vec<_>>()
        } else {
            vec![wl_surface.clone()]
        };

        for surface in surfaces {
            self.minimize_single_window(&surface);
        }

        if let Some(pointer) = self.seat.get_pointer() {
            let location = pointer.current_location();
            let focus = self.surface_under(location);
            let serial = SERIAL_COUNTER.next_serial();
            let time = InputTime::now();
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }

        self.focus_topmost_window();
    }

    fn minimized_or_mapped_root(&self, wl_surface: &WlSurface) -> WlSurface {
        let mut current = wl_surface.clone();
        let mut visited = vec![current.clone()];
        while let Some(parent) = self
            .toplevel_for_surface(&current)
            .and_then(|toplevel| toplevel.parent())
        {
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
                let is_child = self
                    .toplevel_for_surface(candidate)
                    .and_then(|toplevel| toplevel.parent())
                    .is_some_and(|p| p == parent);
                if is_child {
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
        let Some(toplevel) = minimized.window.toplevel() else {
            return false;
        };
        toplevel.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Suspended);
        });
        toplevel.send_pending_configure();
        self.space
            .map_element(minimized.window, minimized.location, true);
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
            .and_then(|window| window.toplevel())
            .map(|toplevel| toplevel.wl_surface().clone());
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

    pub(crate) fn workspace_count(&self) -> usize {
        self.settings.workspace_count()
    }

    /// Keep the active workspace inside `workspace-count` after it shrinks,
    /// and bring every window back to the single desktop when workspaces are disabled.
    pub(crate) fn reconcile_workspace_count(&mut self) {
        if !self.settings.workspaces_enabled() {
            for workspace in self.window_workspaces.values_mut() {
                *workspace = 0;
            }
            if self.active_workspace != 0 || !self.hidden_workspace_windows.is_empty() {
                self.switch_workspace_inner(0, true);
            }
            return;
        }
        let count = self.workspace_count();
        if self.active_workspace >= count {
            self.switch_workspace(count - 1);
        }
    }

    pub(crate) fn step_workspace(&mut self, delta: isize) {
        let target = (self.active_workspace as isize + delta)
            .rem_euclid(self.workspace_count() as isize) as usize;
        self.switch_workspace(target);
    }

    pub(crate) fn switch_workspace(&mut self, target: usize) {
        self.switch_workspace_inner(target, false);
    }

    /// `force` re-runs the switch even when `target` is already active, which
    /// `reconcile_workspace_count` needs to un-hide stranded windows.
    fn switch_workspace_inner(&mut self, target: usize, force: bool) {
        if target >= self.workspace_count() || (target == self.active_workspace && !force) {
            return;
        }
        self.cancel_window_switcher();

        let active_windows: Vec<_> = self.space.elements().cloned().collect();
        for window in active_windows {
            let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
                continue;
            };
            let location = self.space.element_location(&window).unwrap_or_default();
            if let Some(fullscreen) = self.fullscreen_windows.remove(&surface) {
                self.hidden_workspace_fullscreen
                    .insert(surface.clone(), fullscreen);
            }
            self.space.unmap_elem(&window);
            self.window_workspaces
                .entry(surface.clone())
                .or_insert(self.active_workspace);
            self.hidden_workspace_windows
                .insert(surface, MinimizedWindow { window, location });
        }

        self.active_workspace = target;

        let mut to_restore: Vec<WlSurface> = self
            .hidden_workspace_windows
            .keys()
            .filter(|surface| self.window_workspace(surface) == target)
            .cloned()
            .collect();
        // Restore oldest first so the most-recently-used window lands on top.
        to_restore.sort_by_key(|surface| {
            std::cmp::Reverse(
                self.window_mru
                    .iter()
                    .position(|mru| mru == surface)
                    .unwrap_or(usize::MAX),
            )
        });

        for surface in to_restore {
            let Some(hidden) = self.hidden_workspace_windows.remove(&surface) else {
                continue;
            };
            self.space
                .map_element(hidden.window.clone(), hidden.location, false);
            if let Some(fullscreen) = self.hidden_workspace_fullscreen.remove(&surface) {
                self.fullscreen_windows.insert(surface, fullscreen);
            } else {
                self.reapply_snap_geometry_for_window(&hidden.window);
            }
        }

        if let Some(pointer) = self.seat.get_pointer() {
            let location = pointer.current_location();
            let focus = self.surface_under(location);
            let serial = SERIAL_COUNTER.next_serial();
            let time = InputTime::now();
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }

        self.focus_topmost_window();
        self.workspace_state.notify_active(self.active_workspace);
    }

    pub(crate) fn move_window_to_workspace(&mut self, wl_surface: &WlSurface, target: usize) {
        if target >= self.workspace_count() {
            return;
        }
        let surfaces = if self.settings.attach_modal_dialogs()
            && let Some(window) = self.window_for_surface(wl_surface)
        {
            let root = self.root_parent_window(&window);
            let mut list = vec![root.clone()];
            list.extend(self.attached_descendants(&root));
            list.into_iter()
                .filter_map(|w| w.toplevel().map(|t| t.wl_surface().clone()))
                .collect::<Vec<_>>()
        } else {
            vec![wl_surface.clone()]
        };

        for surface in &surfaces {
            self.window_workspaces.insert(surface.clone(), target);
        }

        if target == self.active_workspace {
            return;
        }

        for surface in surfaces {
            if let Some(fullscreen) = self.fullscreen_windows.remove(&surface) {
                self.hidden_workspace_fullscreen
                    .insert(surface.clone(), fullscreen);
            }
            if let Some(window) = self.window_for_surface(&surface) {
                let location = self.space.element_location(&window).unwrap_or_default();
                self.space.unmap_elem(&window);
                self.hidden_workspace_windows
                    .insert(surface, MinimizedWindow { window, location });
            }
        }

        if let Some(pointer) = self.seat.get_pointer() {
            let location = pointer.current_location();
            let focus = self.surface_under(location);
            let serial = SERIAL_COUNTER.next_serial();
            let time = InputTime::now();
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }

        self.focus_topmost_window();
    }

    fn reapply_snap_geometry_for_window(&mut self, window: &Window) {
        let Some(toplevel) = window.toplevel().cloned() else {
            return;
        };
        let surface = toplevel.wl_surface().clone();
        let Some(output) = self.output_for_window(window) else {
            return;
        };
        let Some(output_geometry) = self.usable_geometry_for_output(&output) else {
            return;
        };
        let content_size = window_content_size(window, output_geometry.size);
        let inset = window_inset(window);
        if self.maximized_windows.contains_key(&surface) {
            toplevel.with_pending_state(|pending| {
                pending.size = Some(content_size);
            });
            toplevel.send_pending_configure();
            self.space
                .map_element(window.clone(), output_geometry.loc + inset, false);
        } else if let Some(side) = self.tiled_windows.get(&surface).map(|tiled| tiled.side) {
            let tile_rect = tile_geometry(output_geometry, side);
            toplevel.with_pending_state(|pending| {
                pending.size = Some(window_content_size(window, tile_rect.size));
            });
            toplevel.send_pending_configure();
            self.space
                .map_element(window.clone(), tile_rect.loc + inset, false);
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
            let Some(toplevel) = window.toplevel() else {
                continue;
            };
            let activated = toplevel.wl_surface() == &target_surface;
            window.set_activated(activated);
            toplevel.send_pending_configure();
            self.foreign_toplevel_state
                .set_activated(toplevel.wl_surface(), activated);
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
        let Some(toplevel) = target.toplevel() else {
            return;
        };
        self.record_window_mru(toplevel.wl_surface());
        keyboard.set_focus(self, Some(toplevel.wl_surface().clone()), serial);
        self.space.elements().for_each(|window| {
            // The initial configure of a new window is sent from its first commit.
            if let Some(toplevel) = window.toplevel().filter(|t| t.is_initial_configure_sent()) {
                toplevel.send_pending_configure();
            }
        });
        self.sync_foreign_activated(Some(toplevel.wl_surface()));
    }

    /// Tell foreign-toplevel clients (the taskbar) which window is active.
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

    pub(crate) fn attach_output(&mut self, output: &Output) {
        if self.space.output_geometry(output).is_none() {
            let existing = output_geometries(&self.space);
            let origin = next_horizontal_output_origin(&existing);
            self.space.map_output(output, origin);
        }
        self.update_fractional_scales_for_all_surfaces(
            self.applied_output_scale.preferred_client_scale(),
        );
    }

    pub(crate) fn detach_output(&mut self, output: &Output) {
        let fullscreen_surfaces: Vec<WlSurface> = self
            .fullscreen_windows
            .iter()
            .filter_map(|(surface, fullscreen)| {
                (fullscreen.output == *output).then_some(surface.clone())
            })
            .collect();
        for surface in fullscreen_surfaces {
            if let Some(toplevel) = self.toplevel_for_surface(&surface) {
                self.leave_fullscreen(&toplevel);
            } else {
                self.fullscreen_windows.remove(&surface);
            }
        }

        let hidden_fs_surfaces: Vec<WlSurface> = self
            .hidden_workspace_fullscreen
            .iter()
            .filter_map(|(surface, fullscreen)| {
                (fullscreen.output == *output).then_some(surface.clone())
            })
            .collect();
        for surface in hidden_fs_surfaces {
            if let Some(fullscreen) = self.hidden_workspace_fullscreen.remove(&surface) {
                if let Some(toplevel) = self.toplevel_for_surface(&surface) {
                    toplevel.with_pending_state(|state| {
                        state.states.unset(xdg_toplevel::State::Fullscreen);
                        state.fullscreen_output = None;
                        state.size = Some(fullscreen.restore_geometry.size);
                        if fullscreen.was_maximized {
                            state.states.set(xdg_toplevel::State::Maximized);
                        }
                    });
                    toplevel.send_pending_configure();
                }
                if let Some(hidden) = self.hidden_workspace_windows.get_mut(&surface) {
                    hidden.location = fullscreen.restore_geometry.loc;
                }
            }
        }

        self.space.unmap_output(output);
        self.relayout_outputs_horizontally();
        self.evacuate_windows_outside_outputs();
        self.clamp_pointer_into_outputs();
        self.update_fractional_scales_for_all_surfaces(
            self.applied_output_scale.preferred_client_scale(),
        );
    }

    fn relayout_outputs_horizontally(&mut self) {
        let mut outputs: Vec<(Output, Rectangle<i32, Logical>)> = self
            .space
            .outputs()
            .filter_map(|output| {
                self.space
                    .output_geometry(output)
                    .map(|geo| (output.clone(), geo))
            })
            .collect();
        outputs.sort_by_key(|(_, geo)| (geo.loc.x, geo.loc.y));

        let mut next_x = 0;
        let mut shifts: Vec<(Rectangle<i32, Logical>, Point<i32, Logical>)> = Vec::new();
        for (output, old_geo) in outputs {
            let target = Point::from((next_x, 0));
            if old_geo.loc != target {
                shifts.push((old_geo, target - old_geo.loc));
                self.space.map_output(&output, target);
            }
            next_x += old_geo.size.w;
        }

        if shifts.is_empty() {
            return;
        }

        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for window in mapped {
            let Some(geo) = self.space.element_geometry(&window) else {
                continue;
            };
            let center = window_center(geo).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                self.space.map_element(window, geo.loc + *delta, false);
            }
        }

        for minimized in self.minimized_windows.values_mut() {
            let size = minimized.window.geometry().size;
            let center = window_center(Rectangle::new(minimized.location, size)).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                minimized.location += *delta;
            }
        }
        for hidden in self.hidden_workspace_windows.values_mut() {
            let size = hidden.window.geometry().size;
            let center = window_center(Rectangle::new(hidden.location, size)).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                hidden.location += *delta;
            }
        }
        for restore in self.maximized_windows.values_mut() {
            let center = window_center(*restore).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                restore.loc += *delta;
            }
        }
        for tiled in self.tiled_windows.values_mut() {
            let center = window_center(tiled.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                tiled.restore_geometry.loc += *delta;
            }
        }
        for fullscreen in self.fullscreen_windows.values_mut() {
            let center = window_center(fullscreen.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                fullscreen.restore_geometry.loc += *delta;
            }
        }
        for fullscreen in self.hidden_workspace_fullscreen.values_mut() {
            let center = window_center(fullscreen.restore_geometry).to_i32_round();
            if let Some((_, delta)) = shifts
                .iter()
                .find(|(old_geo, _)| rect_contains_point(*old_geo, center))
            {
                fullscreen.restore_geometry.loc += *delta;
            }
        }
    }

    fn evacuate_windows_outside_outputs(&mut self) {
        let Some(fallback) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(fallback_area) = self.usable_geometry_for_output(&fallback) else {
            return;
        };
        let surviving = output_geometries(&self.space);

        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for window in mapped {
            let Some(geo) = self.space.element_geometry(&window) else {
                continue;
            };
            let center = window_center(geo).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                let target = relocate_rect_to_area(geo, fallback_area);
                self.space.map_element(window.clone(), target, false);
                self.reapply_snap_geometry_for_window(&window);
            }
        }

        for minimized in self.minimized_windows.values_mut() {
            let rect = Rectangle::new(minimized.location, minimized.window.geometry().size);
            let center = window_center(rect).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                minimized.location = relocate_rect_to_area(rect, fallback_area);
            }
        }
        for hidden in self.hidden_workspace_windows.values_mut() {
            let rect = Rectangle::new(hidden.location, hidden.window.geometry().size);
            let center = window_center(rect).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                hidden.location = relocate_rect_to_area(rect, fallback_area);
            }
        }
        for restore in self.maximized_windows.values_mut() {
            let center = window_center(*restore).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                restore.loc = relocate_rect_to_area(*restore, fallback_area);
            }
        }
        for tiled in self.tiled_windows.values_mut() {
            let center = window_center(tiled.restore_geometry).to_i32_round();
            if !point_in_any_output(center, &surviving) {
                tiled.restore_geometry.loc =
                    relocate_rect_to_area(tiled.restore_geometry, fallback_area);
            }
        }
    }

    fn clamp_pointer_into_outputs(&mut self) {
        let outputs = output_geometries(&self.space);
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let current = pointer.current_location();
        let Some(clamped) = clamp_pointer_to_outputs(current, &outputs) else {
            return;
        };
        if clamped != current {
            let focus = self.surface_under(clamped);
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location: clamped,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: InputTime::now(),
                },
            );
            pointer.frame(self);
        }
    }

    pub(crate) fn resize_maximized_windows_for_output(&mut self, output: &Output) {
        let Some(output_geometry) = self.usable_geometry_for_output(output) else {
            return;
        };
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            if self.output_for_window(&window).as_ref() != Some(output) {
                continue;
            }
            let Some(toplevel) = window.toplevel().cloned() else {
                continue;
            };
            let surface = toplevel.wl_surface().clone();
            let content_size = window_content_size(&window, output_geometry.size);
            let inset = window_inset(&window);
            if self.maximized_windows.contains_key(&surface) {
                toplevel.with_pending_state(|pending| {
                    pending.size = Some(content_size);
                });
                toplevel.send_pending_configure();
                self.space
                    .map_element(window, output_geometry.loc + inset, true);
            } else if let Some(side) = self.tiled_windows.get(&surface).map(|tiled| tiled.side) {
                let tile_rect = tile_geometry(output_geometry, side);
                toplevel.with_pending_state(|pending| {
                    pending.size = Some(window_content_size(&window, tile_rect.size));
                });
                toplevel.send_pending_configure();
                self.space.map_element(window, tile_rect.loc + inset, true);
            }
        }
    }

    pub fn fullscreen_window_for_output(&self, output: &Output) -> Option<&FullscreenWindow> {
        self.fullscreen_windows
            .values()
            .find(|fullscreen| fullscreen.output == *output)
    }

    pub fn fullscreen_space_for_output(&self, output: &Output) -> Option<Space<Window>> {
        let fullscreen = self.fullscreen_window_for_output(output)?;
        let output_geometry = self.space.output_geometry(output)?;
        let mut space = Space::default();
        space.map_output(output, output_geometry.loc);
        space.map_element(fullscreen.window.clone(), output_geometry.loc, false);
        Some(space)
    }
}

fn set_tiled_states(surface: &ToplevelSurface, side: Option<TileSide>) {
    surface.with_pending_state(|state| match side {
        Some(TileSide::Left) => {
            state.states.set(xdg_toplevel::State::TiledLeft);
            state.states.unset(xdg_toplevel::State::TiledRight);
            state.states.set(xdg_toplevel::State::TiledTop);
            state.states.set(xdg_toplevel::State::TiledBottom);
        }
        Some(TileSide::Right) => {
            state.states.unset(xdg_toplevel::State::TiledLeft);
            state.states.set(xdg_toplevel::State::TiledRight);
            state.states.set(xdg_toplevel::State::TiledTop);
            state.states.set(xdg_toplevel::State::TiledBottom);
        }
        None => {
            state.states.unset(xdg_toplevel::State::TiledLeft);
            state.states.unset(xdg_toplevel::State::TiledRight);
            state.states.unset(xdg_toplevel::State::TiledTop);
            state.states.unset(xdg_toplevel::State::TiledBottom);
        }
    });
}

pub fn tile_geometry(area: Rectangle<i32, Logical>, side: TileSide) -> Rectangle<i32, Logical> {
    let left_width = area.size.w / 2;
    match side {
        TileSide::Left => Rectangle::new(area.loc, Size::from((left_width, area.size.h))),
        TileSide::Right => Rectangle::new(
            Point::from((area.loc.x + left_width, area.loc.y)),
            Size::from((area.size.w - left_width, area.size.h)),
        ),
    }
}

fn rect_contains_point(rect: Rectangle<i32, Logical>, point: Point<i32, Logical>) -> bool {
    point.x >= rect.loc.x
        && point.x < rect.loc.x + rect.size.w
        && point.y >= rect.loc.y
        && point.y < rect.loc.y + rect.size.h
}

pub(crate) fn point_in_any_output(
    point: Point<i32, Logical>,
    outputs: &[Rectangle<i32, Logical>],
) -> bool {
    outputs.iter().any(|geo| rect_contains_point(*geo, point))
}

pub(crate) fn next_horizontal_output_origin(
    existing: &[Rectangle<i32, Logical>],
) -> Point<i32, Logical> {
    let next_x = existing
        .iter()
        .map(|geo| geo.loc.x + geo.size.w)
        .max()
        .unwrap_or(0);
    Point::from((next_x, 0))
}

pub(crate) fn relocate_rect_to_area(
    rect: Rectangle<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let max_x = area.loc.x + (area.size.w - rect.size.w).max(0);
    let max_y = area.loc.y + (area.size.h - rect.size.h).max(0);
    Point::from((
        rect.loc.x.clamp(area.loc.x, max_x),
        rect.loc.y.clamp(area.loc.y, max_y),
    ))
}

fn window_center(geometry: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        geometry.loc.x + geometry.size.w / 2,
        geometry.loc.y + geometry.size.h / 2,
    ))
    .to_f64()
}

fn maximized_drag_restore_location(
    pointer: Point<f64, Logical>,
    maximized_location: Point<i32, Logical>,
    maximized_width: i32,
    restore_geometry: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let x = if maximized_width > 0 {
        let relative_x =
            (pointer.x - maximized_location.x as f64).clamp(0.0, maximized_width as f64);
        pointer.x - relative_x / maximized_width as f64 * restore_geometry.size.w as f64
    } else {
        restore_geometry.loc.x as f64
    };
    Point::from((x.round() as i32, maximized_location.y))
}

#[cfg(test)]
mod tests {
    use super::{
        TileSide, decoration_frame, decoration_titlebar, decorated_content_size,
        decorated_frame_size, maximized_drag_restore_location, next_horizontal_output_origin,
        point_in_any_output, relocate_rect_to_area, tile_geometry, window_center,
    };
    use crate::compositor::Lucompositor;
    use smithay::{
        backend::input::InputTime,
        input::pointer::MotionEvent,
        output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
        utils::{Point, Rectangle, SERIAL_COUNTER},
    };

    fn virtual_output(name: &str, width: i32, height: i32) -> Output {
        let output = Output::new(
            name.to_string(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Test".into(),
                model: "Virtual".into(),
                serial_number: "1".into(),
            },
        );
        let mode = Mode {
            size: (width, height).into(),
            refresh: 60_000,
        };
        output.change_current_state(Some(mode), None, Some(Scale::Integer(1)), None);
        output.set_preferred(mode);
        output
    }

    #[test]
    fn decoration_frame_surrounds_content_and_reserves_the_titlebar() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let frame = decoration_frame(content);
        assert_eq!(frame, Rectangle::new((98, 168).into(), (804, 634).into()));

        let titlebar = decoration_titlebar(content);
        assert_eq!(titlebar, Rectangle::new((98, 168).into(), (804, 32).into()));

        assert_eq!(
            decorated_content_size(frame.size),
            content.size
        );
        assert_eq!(decorated_frame_size(content.size), frame.size);
    }

    #[test]
    fn computes_window_center() {
        let center = window_center(Rectangle::new((100, 200).into(), (800, 600).into()));
        assert_eq!(center, Point::from((500.0, 500.0)));
    }

    #[test]
    fn restores_maximized_window_proportionally_under_pointer() {
        let restore_geometry = Rectangle::new((50, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((640.0, 20.0)),
            Point::from((0, 0)),
            1280,
            restore_geometry,
        );
        assert_eq!(location, Point::from((340, 0)));
    }

    #[test]
    fn falls_back_to_saved_x_when_maximized_width_is_non_positive() {
        let restore_geometry = Rectangle::new((120, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((500.0, 40.0)),
            Point::from((10, 30)),
            0,
            restore_geometry,
        );
        assert_eq!(location, Point::from((120, 30)));
    }

    #[test]
    fn splits_odd_width_area_cleanly_for_left_and_right_tiling() {
        let area = Rectangle::new((0, 48).into(), (1365, 720).into());
        let left = tile_geometry(area, TileSide::Left);
        let right = tile_geometry(area, TileSide::Right);

        assert_eq!(left, Rectangle::new((0, 48).into(), (682, 720).into()));
        assert_eq!(right, Rectangle::new((682, 48).into(), (683, 720).into()));
        assert_eq!(left.size.w + right.size.w, area.size.w);
    }

    #[test]
    fn tiles_secondary_monitor_respecting_origin_and_panel_zone() {
        let area = Rectangle::new((1920, 0).into(), (2560, 1392).into());
        let left = tile_geometry(area, TileSide::Left);
        let right = tile_geometry(area, TileSide::Right);
        assert_eq!(left, Rectangle::new((1920, 0).into(), (1280, 1392).into()));
        assert_eq!(
            right,
            Rectangle::new((3200, 0).into(), (1280, 1392).into())
        );
    }

    #[test]
    fn computes_horizontal_output_origins_and_relocation_clamping() {
        assert_eq!(next_horizontal_output_origin(&[]), Point::from((0, 0)));
        let one = [Rectangle::new((0, 0).into(), (1920, 1080).into())];
        assert_eq!(next_horizontal_output_origin(&one), Point::from((1920, 0)));
        let two = [
            Rectangle::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((1920, 0).into(), (2560, 1440).into()),
        ];
        assert_eq!(next_horizontal_output_origin(&two), Point::from((4480, 0)));

        assert!(point_in_any_output(Point::from((1920, 1200)), &two));
        assert!(!point_in_any_output(Point::from((500, 1200)), &two));

        let target_area = Rectangle::new((0, 48).into(), (1920, 1032).into());
        assert_eq!(
            relocate_rect_to_area(
                Rectangle::new((2400, 1300).into(), (800, 600).into()),
                target_area,
            ),
            Point::from((1120, 480))
        );
        assert_eq!(
            relocate_rect_to_area(
                Rectangle::new((-200, -50).into(), (2200, 1200).into()),
                target_area,
            ),
            Point::from((0, 48))
        );
    }

    #[test]
    fn attaches_multiple_virtual_monitors_side_by_side_and_tracks_pointer_target() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        let hdmi = virtual_output("HDMI-A-1", 1280, 1024);

        state.attach_output(&edp);
        state.attach_output(&dp);
        state.attach_output(&hdmi);
        // Re-attaching an existing output is a no-op on its coordinates.
        state.attach_output(&dp);

        assert_eq!(
            state.space.output_geometry(&edp),
            Some(Rectangle::new((0, 0).into(), (1920, 1080).into()))
        );
        assert_eq!(
            state.space.output_geometry(&dp),
            Some(Rectangle::new((1920, 0).into(), (2560, 1440).into()))
        );
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((4480, 0).into(), (1280, 1024).into()))
        );

        let pointer = state.seat.get_pointer().unwrap();
        for (pos, expected_name) in [
            ((500.0, 500.0), "eDP-1"),
            ((2400.0, 900.0), "DP-1"),
            ((4800.0, 300.0), "HDMI-A-1"),
        ] {
            pointer.motion(
                &mut state,
                None,
                &MotionEvent {
                    location: Point::from(pos),
                    serial: SERIAL_COUNTER.next_serial(),
                    time: InputTime::now(),
                },
            );
            pointer.frame(&mut state);
            assert_eq!(
                state.output_for_new_window().map(|o| o.name()),
                Some(expected_name.to_string())
            );
        }
    }

    #[test]
    fn hotplug_unplugging_repacks_outputs_and_rescues_pointer() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        let hdmi = virtual_output("HDMI-A-1", 1280, 1024);

        state.attach_output(&edp);
        state.attach_output(&dp);
        state.attach_output(&hdmi);

        // Unplug middle monitor (DP-1): HDMI-A-1 packs cleanly next to eDP-1.
        let pointer = state.seat.get_pointer().unwrap();
        pointer.motion(
            &mut state,
            None,
            &MotionEvent {
                location: Point::from((5000.0, 500.0)),
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(&mut state);

        state.detach_output(&dp);
        assert!(state.space.output_geometry(&dp).is_none());
        assert_eq!(
            state.space.output_geometry(&edp),
            Some(Rectangle::new((0, 0).into(), (1920, 1080).into()))
        );
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((1920, 0).into(), (1280, 1024).into()))
        );
        // Pointer was clamped into the surviving outputs.
        let ptr_after_mid = pointer.current_location();
        assert!(ptr_after_mid.x <= 3199.99);

        // Unplug primary (eDP-1): HDMI-A-1 shifts to origin (0, 0).
        pointer.motion(
            &mut state,
            None,
            &MotionEvent {
                location: Point::from((200.0, 1050.0)),
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(&mut state);
        state.detach_output(&edp);
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((0, 0).into(), (1280, 1024).into()))
        );
        let ptr_after_primary = pointer.current_location();
        assert!(ptr_after_primary.x >= 0.0 && ptr_after_primary.x < 1280.0);
        assert!(ptr_after_primary.y >= 0.0 && ptr_after_primary.y < 1024.0);

        // Unplug last monitor (0 outputs) and re-plug a fresh monitor cleanly.
        state.detach_output(&hdmi);
        assert_eq!(state.space.outputs().count(), 0);
        let replugged = virtual_output("DP-2", 3840, 2160);
        state.attach_output(&replugged);
        assert_eq!(
            state.space.output_geometry(&replugged),
            Some(Rectangle::new((0, 0).into(), (3840, 2160).into()))
        );
    }

    #[test]
    fn sync_output_scale_updates_every_connected_output() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        state.attach_output(&edp);
        state.attach_output(&dp);

        state.settings.set_output_scale_for_test(1.25);
        state.settings.poll();
        state.sync_output_scale();

        assert!((edp.current_scale().fractional_scale() - 1.25).abs() < 1e-6);
        assert!((dp.current_scale().fractional_scale() - 1.25).abs() < 1e-6);
    }
}
