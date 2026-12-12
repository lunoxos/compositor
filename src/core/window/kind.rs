use smithay::{
    desktop::Window,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{compositor::Lucompositor, wayland::xdg_shell::toplevel_metadata};

use super::types::TileSide;

pub(crate) fn managed_surface(window: &Window) -> Option<WlSurface> {
    if let Some(toplevel) = window.toplevel() {
        return Some(toplevel.wl_surface().clone());
    }
    let x11 = window.x11_surface()?;
    if x11.is_override_redirect() {
        return None;
    }
    x11.wl_surface()
}

pub(crate) fn window_metadata(window: &Window) -> (String, String) {
    if let Some(x11) = window.x11_surface() {
        return (x11.title(), x11.class());
    }
    window
        .toplevel()
        .and_then(|toplevel| toplevel_metadata(toplevel.wl_surface()))
        .unwrap_or_default()
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct WindowStateUpdate {
    pub maximized: Option<bool>,
    pub fullscreen: Option<bool>,
    pub suspended: Option<bool>,
    pub tiled: Option<Option<TileSide>>,
    pub size: Option<Option<Size<i32, Logical>>>,
}

pub(crate) fn apply_window_state(window: &Window, update: WindowStateUpdate) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.with_pending_state(|state| {
            let mut toggle = |flag: Option<bool>, value: xdg_toplevel::State| match flag {
                Some(true) => {
                    state.states.set(value);
                }
                Some(false) => {
                    state.states.unset(value);
                }
                None => {}
            };
            toggle(update.maximized, xdg_toplevel::State::Maximized);
            toggle(update.fullscreen, xdg_toplevel::State::Fullscreen);
            toggle(update.suspended, xdg_toplevel::State::Suspended);
            if update.fullscreen == Some(false) {
                state.fullscreen_output = None;
            }
            if let Some(size) = update.size {
                state.size = size;
            }
        });
        if let Some(side) = update.tiled {
            set_tiled_states(toplevel, side);
        }
        toplevel.send_pending_configure();
    } else if let Some(x11) = window.x11_surface() {
        if let Some(maximized) = update.maximized {
            let _ = x11.set_maximized(maximized);
        }
        if let Some(fullscreen) = update.fullscreen {
            let _ = x11.set_fullscreen(fullscreen);
        }
        if let Some(suspended) = update.suspended {
            let _ = x11.set_hidden(suspended);
        }
        if let Some(Some(size)) = update.size {
            let mut rect = x11.last_configure();
            rect.size = size;
            let _ = x11.configure(rect);
        }
    }
}

pub(crate) fn set_tiled_states(surface: &ToplevelSurface, side: Option<TileSide>) {
    surface.with_pending_state(|state| {
        let (left, right, vertical) = match side {
            Some(TileSide::Left) => (true, false, true),
            Some(TileSide::Right) => (false, true, true),
            None => (false, false, false),
        };
        for (value, on) in [
            (xdg_toplevel::State::TiledLeft, left),
            (xdg_toplevel::State::TiledRight, right),
            (xdg_toplevel::State::TiledTop, vertical),
            (xdg_toplevel::State::TiledBottom, vertical),
        ] {
            if on {
                state.states.set(value);
            } else {
                state.states.unset(value);
            }
        }
    });
}

pub(crate) fn x11_configure_target(
    space_location: smithay::utils::Point<i32, Logical>,
    last_configure: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    (last_configure.loc != space_location)
        .then(|| Rectangle::new(space_location, last_configure.size))
}

impl Lucompositor {
    pub(crate) fn window_parent_surface(&self, window: &Window) -> Option<WlSurface> {
        if let Some(toplevel) = window.toplevel() {
            if let Some(hung) = self.hangs.parent_of_dialog(toplevel.wl_surface()) {
                return Some(hung);
            }
            return toplevel.parent();
        }
        let parent_id = window.x11_surface()?.is_transient_for()?;
        self.all_windows()
            .find(|candidate| {
                candidate
                    .x11_surface()
                    .is_some_and(|x11| x11.window_id() == parent_id)
            })
            .and_then(|parent| managed_surface(&parent))
    }

    pub(crate) fn all_windows(&self) -> impl Iterator<Item = Window> + '_ {
        self.space
            .elements()
            .cloned()
            .chain(self.minimized_windows.values().map(|m| m.window.clone()))
            .chain(self.hidden_workspace_windows.values().map(|m| m.window.clone()))
    }

    pub(crate) fn window_for_any_surface(&self, wl_surface: &WlSurface) -> Option<Window> {
        self.window_for_surface(wl_surface)
            .or_else(|| self.minimized_windows.get(wl_surface).map(|m| m.window.clone()))
            .or_else(|| {
                self.hidden_workspace_windows
                    .get(wl_surface)
                    .map(|m| m.window.clone())
            })
    }

    pub(crate) fn sync_x11_window_positions(&self) {
        for window in self.space.elements() {
            let Some(x11) = window.x11_surface() else {
                continue;
            };
            if x11.is_override_redirect() {
                continue;
            }
            let Some(location) = self.space.element_location(window) else {
                continue;
            };
            if let Some(target) = x11_configure_target(location, x11.last_configure()) {
                let _ = x11.configure(target);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogKind {
    Window,
    Dialog,
    Modal,
}

pub(crate) fn classify_dialog(
    hint: smithay::wayland::shell::xdg::dialog::ToplevelDialogHint,
    has_parent: bool,
) -> (DialogKind, bool) {
    use smithay::wayland::shell::xdg::dialog::ToplevelDialogHint;
    match hint {
        ToplevelDialogHint::Modal => (DialogKind::Modal, has_parent),
        ToplevelDialogHint::Dialog => (DialogKind::Dialog, false),
        _ if has_parent => (DialogKind::Dialog, true),
        _ => (DialogKind::Window, false),
    }
}

fn dialog_hint(window: &Window) -> smithay::wayland::shell::xdg::dialog::ToplevelDialogHint {
    let Some(toplevel) = window.toplevel() else {
        return Default::default();
    };
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .and_then(|data| data.lock().ok().map(|data| data.dialog_hint))
            .unwrap_or_default()
    })
}

impl Lucompositor {
    pub(crate) fn dialog_kind(&self, window: &Window) -> DialogKind {
        classify_dialog(dialog_hint(window), self.window_parent_surface(window).is_some()).0
    }

    pub(crate) fn is_attached_dialog(&self, window: &Window) -> bool {
        classify_dialog(dialog_hint(window), self.window_parent_surface(window).is_some()).1
    }
}

#[cfg(test)]
#[path = "../../../tests/dialog_kind.rs"]
mod dialog_tests;
