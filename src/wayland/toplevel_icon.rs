use std::{cell::Cell, collections::HashMap, path::PathBuf};

use smithay::{
    reexports::wayland_server::{
        Resource,
        protocol::{wl_shm, wl_surface::WlSurface},
    },
    wayland::{
        compositor::with_states,
        shell::xdg::XdgToplevelSurfaceData,
        shm::with_buffer_contents,
        xdg_toplevel_icon::{ToplevelIconCachedState, XdgToplevelIconHandler},
    },
};

use crate::compositor::Lucompositor;

#[derive(Default)]
struct IconChanged(Cell<bool>);

#[derive(Default)]
pub(crate) struct ToplevelIcons {
    by_app: HashMap<String, String>,
}

pub fn encode_icon(app_id: &str, icon: &str) -> Option<String> {
    let clean = |value: &str| value.replace(['\t', '\n', '\r'], " ");
    (!app_id.is_empty() && !icon.is_empty()).then(|| format!("ICON {}\t{}\n", clean(app_id), clean(icon)))
}

pub fn icon_file_name(app_id: &str) -> String {
    let safe: String = app_id
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || "-._".contains(character) { character } else { '_' })
        .collect();
    format!("{safe}.png")
}

fn icon_dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty())?;
    Some(PathBuf::from(runtime).join("lunox").join("icons"))
}

fn write_png(buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer, path: &std::path::Path) -> Option<()> {
    let surface = with_buffer_contents(buffer, |pointer, length, data| {
        if !matches!(data.format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888) || data.width <= 0 || data.height <= 0 {
            return None;
        }
        let format = if data.format == wl_shm::Format::Argb8888 {
            cairo::Format::ARgb32
        } else {
            cairo::Format::Rgb24
        };
        let mut image = cairo::ImageSurface::create(format, data.width, data.height).ok()?;
        let target_stride = image.stride() as usize;
        let source_stride = data.stride as usize;
        let row_bytes = data.width as usize * 4;
        let offset = data.offset as usize;
        if source_stride < row_bytes || offset + source_stride * (data.height as usize - 1) + row_bytes > length {
            return None;
        }
        {
            let mut pixels = image.data().ok()?;
            for row in 0..data.height as usize {
                let source = unsafe { std::slice::from_raw_parts(pointer.add(offset + row * source_stride), row_bytes) };
                pixels[row * target_stride..row * target_stride + row_bytes].copy_from_slice(source);
            }
        }
        Some(image)
    })
    .ok()??;
    let mut file = std::fs::File::create(path).ok()?;
    surface.write_to_png(&mut file).ok()
}

impl XdgToplevelIconHandler for Lucompositor {
    fn set_icon(&mut self, _toplevel: smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel, wl_surface: WlSurface) {
        with_states(&wl_surface, |states| {
            states.data_map.get_or_insert(IconChanged::default).0.set(true);
        });
    }
}

impl Lucompositor {
    pub(crate) fn apply_toplevel_icon(&mut self, surface: &WlSurface) {
        let changed = with_states(surface, |states| {
            states
                .data_map
                .get::<IconChanged>()
                .is_some_and(|changed| changed.0.replace(false))
        });
        if !changed {
            return;
        }
        let (app_id, name, buffer) = with_states(surface, |states| {
            let app_id = states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok().and_then(|attributes| attributes.app_id.clone()))
                .unwrap_or_default();
            let mut icon = states.cached_state.get::<ToplevelIconCachedState>();
            let current = icon.current();
            let name = current.icon_name().map(str::to_string);
            let buffer = current
                .buffers()
                .iter()
                .filter(|(buffer, _)| buffer.is_alive())
                .max_by_key(|(_, scale)| *scale)
                .map(|(buffer, _)| buffer.clone());
            (app_id, name, buffer)
        });
        if app_id.is_empty() {
            return;
        }
        let icon = match (name, buffer) {
            (Some(name), _) => name,
            (None, Some(buffer)) => {
                let Some(path) = icon_dir().map(|dir| dir.join(icon_file_name(&app_id))) else {
                    return;
                };
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if write_png(&buffer, &path).is_none() {
                    tracing::debug!(app = %app_id, "could not save the window's icon");
                    return;
                }
                path.to_string_lossy().into_owned()
            }
            (None, None) => return,
        };
        if self.toplevel_icons.by_app.get(&app_id) == Some(&icon) {
            return;
        }
        if let Some(message) = encode_icon(&app_id, &icon) {
            self.send_switcher_message(&message);
        }
        self.toplevel_icons.by_app.insert(app_id, icon);
    }

    pub(crate) fn replay_toplevel_icons(&mut self) {
        let messages: Vec<String> = self
            .toplevel_icons
            .by_app
            .iter()
            .filter_map(|(app_id, icon)| encode_icon(app_id, icon))
            .collect();
        for message in messages {
            self.send_switcher_message(&message);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/toplevel_icon.rs"]
mod tests;
