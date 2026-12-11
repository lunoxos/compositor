use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::compositor::Lucompositor;

use super::{kind::managed_surface, types::MinimizedWindow};

impl Lucompositor {
    pub(crate) fn workspace_count(&self) -> usize {
        self.settings.workspace_count()
    }

    pub(crate) fn reconcile_workspace_count(&mut self) {
        if !self.settings.workspaces_enabled() {
            for workspace in self.window_workspaces.values_mut() {
                *workspace = 0;
            }
            if self.active_workspace != 0 || !self.hidden_workspace_windows.is_empty() {
                self.switch_workspace_inner(0, true);
            }
        } else {
            let count = self.workspace_count();
            for workspace in self.window_workspaces.values_mut() {
                if *workspace >= count {
                    *workspace = count - 1;
                }
            }
            if self.active_workspace >= count {
                self.switch_workspace(count - 1);
            } else if self
                .hidden_workspace_windows
                .keys()
                .any(|surface| self.window_workspace(surface) == self.active_workspace)
            {
                self.switch_workspace_inner(self.active_workspace, true);
            }
        }
        let total = crate::wayland::workspace::WorkspaceHandler::workspace_total(self);
        self.workspace_state
            .notify_count::<Self>(total, self.active_workspace);
    }

    pub(crate) fn step_workspace(&mut self, delta: isize) {
        let target = (self.active_workspace as isize + delta)
            .rem_euclid(self.workspace_count() as isize) as usize;
        self.switch_workspace(target);
    }

    pub(crate) fn switch_workspace(&mut self, target: usize) {
        self.switch_workspace_inner(target, false);
    }

    fn switch_workspace_inner(&mut self, target: usize, force: bool) {
        if target >= self.workspace_count() || (target == self.active_workspace && !force) {
            return;
        }
        self.cancel_window_switcher();

        let active_windows: Vec<_> = self.space.elements().cloned().collect();
        for window in active_windows {
            let Some(surface) = managed_surface(&window) else {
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

        self.refresh_pointer_location();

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
            list.iter().filter_map(managed_surface).collect::<Vec<_>>()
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

        self.refresh_pointer_location();

        self.focus_topmost_window();
    }
}
