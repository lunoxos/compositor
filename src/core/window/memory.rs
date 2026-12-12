use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use smithay::utils::{Logical, Point, Rectangle, Size};

pub const SAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
pub const RESTORE_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RememberedState {
    Normal,
    Maximized,
    TiledLeft,
    TiledRight,
}

impl RememberedState {
    fn name(self) -> &'static str {
        match self {
            RememberedState::Normal => "normal",
            RememberedState::Maximized => "maximized",
            RememberedState::TiledLeft => "tiled-left",
            RememberedState::TiledRight => "tiled-right",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "normal" => RememberedState::Normal,
            "maximized" => RememberedState::Maximized,
            "tiled-left" => RememberedState::TiledLeft,
            "tiled-right" => RememberedState::TiledRight,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberedWindow {
    pub geometry: Rectangle<i32, Logical>,
    pub state: RememberedState,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowMemory {
    pub windows: BTreeMap<String, RememberedWindow>,
    pub open_apps: Vec<String>,
}

fn sanitize(text: &str) -> String {
    text.chars().filter(|character| !character.is_control()).collect()
}

impl WindowMemory {
    pub fn parse(text: &str) -> Self {
        let mut memory = WindowMemory::default();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                ["window", app_id, x, y, w, h, state, output] => {
                    let numbers = (x.parse(), y.parse(), w.parse(), h.parse());
                    let (Ok(x), Ok(y), Ok(w), Ok(h)) = numbers else {
                        continue;
                    };
                    let Some(state) = RememberedState::from_name(state) else {
                        continue;
                    };
                    if w <= 0 || h <= 0 || app_id.is_empty() {
                        continue;
                    }
                    memory.windows.insert(
                        app_id.to_string(),
                        RememberedWindow {
                            geometry: Rectangle::new(Point::from((x, y)), Size::from((w, h))),
                            state,
                            output: output.to_string(),
                        },
                    );
                }
                ["open", app_id] if !app_id.is_empty() => {
                    if !memory.open_apps.iter().any(|open| open == app_id) {
                        memory.open_apps.push(app_id.to_string());
                    }
                }
                _ => {}
            }
        }
        memory
    }

    pub fn serialize(&self) -> String {
        let mut text = String::new();
        for (app_id, window) in &self.windows {
            let geometry = window.geometry;
            text.push_str(&format!(
                "window\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                sanitize(app_id),
                geometry.loc.x,
                geometry.loc.y,
                geometry.size.w,
                geometry.size.h,
                window.state.name(),
                sanitize(&window.output)
            ));
        }
        for app_id in &self.open_apps {
            text.push_str(&format!("open\t{}\n", sanitize(app_id)));
        }
        text
    }

    pub fn remember(&mut self, app_id: &str, window: RememberedWindow) {
        if app_id.is_empty() || window.geometry.size.w <= 0 || window.geometry.size.h <= 0 {
            return;
        }
        self.windows.insert(app_id.to_string(), window);
    }
}

pub fn memory_path() -> Option<PathBuf> {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|home| !home.is_empty()).map(|home| Path::new(&home).join(".local/state")))?;
    Some(state_home.join("lunox").join("windows"))
}

pub fn load(path: &Path) -> WindowMemory {
    std::fs::read_to_string(path).map(|text| WindowMemory::parse(&text)).unwrap_or_default()
}

pub fn save(path: &Path, memory: &WindowMemory) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, memory.serialize())?;
    std::fs::rename(&temporary, path)
}

pub fn restored_location(
    remembered: &RememberedWindow,
    visible: &[Rectangle<i32, Logical>],
) -> Option<Point<i32, Logical>> {
    let geometry = remembered.geometry;
    let title_bar = Rectangle::new(geometry.loc, Size::from((geometry.size.w, 32.min(geometry.size.h))));
    visible
        .iter()
        .any(|area| area.overlaps(title_bar))
        .then_some(geometry.loc)
}

#[cfg(test)]
#[path = "../../../tests/window_memory.rs"]
mod tests;

pub fn desktop_file_for(app_id: &str, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    let lowercase = app_id.to_lowercase();
    data_dirs.iter().find_map(|dir| {
        let applications = dir.join("applications");
        [format!("{app_id}.desktop"), format!("{lowercase}.desktop")]
            .into_iter()
            .map(|name| applications.join(name))
            .find(|path| path.is_file())
    })
}

pub fn application_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| Path::new(&home).join(".local/share"))
    }) {
        dirs.push(home);
    }
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from));
    dirs
}

pub fn should_restore_apps(policy: &str, after_crash: bool) -> bool {
    match policy {
        "never" => false,
        "after-crash" => after_crash,
        _ => true,
    }
}

impl crate::compositor::Lucompositor {
    pub(crate) fn window_app_id(window: &smithay::desktop::Window) -> Option<String> {
        let surface = window.toplevel()?.wl_surface().clone();
        let (_, app_id) = crate::wayland::xdg_shell::toplevel_metadata(&surface)?;
        (!app_id.is_empty()).then_some(app_id)
    }

    fn remembered_window(&self, window: &smithay::desktop::Window) -> Option<(String, RememberedWindow)> {
        let surface = super::managed_surface(window)?;
        if self.window_parent_surface(window).is_some() || self.fullscreen_windows.contains_key(&surface) {
            return None;
        }
        let app_id = Self::window_app_id(window)?;
        let output = self.output_for_window(window).map(|output| output.name()).unwrap_or_default();
        let (geometry, state) = if let Some(restore) = self.maximized_windows.get(&surface) {
            (*restore, RememberedState::Maximized)
        } else if let Some(tiled) = self.tiled_windows.get(&surface) {
            let state = match tiled.side {
                super::TileSide::Left => RememberedState::TiledLeft,
                super::TileSide::Right => RememberedState::TiledRight,
            };
            (tiled.restore_geometry, state)
        } else {
            (self.space.element_geometry(window)?, RememberedState::Normal)
        };
        Some((app_id, RememberedWindow { geometry, state, output }))
    }

    pub(crate) fn remember_window(&mut self, window: &smithay::desktop::Window) {
        if let Some((app_id, remembered)) = self.remembered_window(window) {
            self.window_memory.remember(&app_id, remembered);
        }
    }

    pub(crate) fn save_window_memory(&mut self) {
        if !self.settings.remember_window_positions() {
            return;
        }
        let Some(path) = self.window_memory_path.clone() else {
            return;
        };
        let windows: Vec<_> = self.space.elements().cloned().collect();
        let mut open_apps = Vec::new();
        for window in &windows {
            self.remember_window(window);
            if self.window_parent_surface(window).is_none()
                && let Some(app_id) = Self::window_app_id(window)
                && !open_apps.contains(&app_id)
            {
                open_apps.push(app_id);
            }
        }
        for minimized in self.minimized_windows.values() {
            if let Some(app_id) = Self::window_app_id(&minimized.window)
                && !open_apps.contains(&app_id)
            {
                open_apps.push(app_id);
            }
        }
        self.window_memory.open_apps = open_apps;
        let text = self.window_memory.serialize();
        if self.window_memory_saved.as_deref() == Some(text.as_str()) {
            return;
        }
        match save(&path, &self.window_memory) {
            Ok(()) => self.window_memory_saved = Some(text),
            Err(error) => tracing::warn!(%error, path = %path.display(), "could not save window positions"),
        }
    }

    pub(crate) fn start_window_memory(&mut self) {
        let Some(path) = memory_path() else {
            return;
        };
        self.window_memory = load(&path);
        self.window_memory_saved = Some(self.window_memory.serialize());
        self.window_memory_path = Some(path);
        let saving = self.handle.insert_source(
            smithay::reexports::calloop::timer::Timer::from_duration(SAVE_INTERVAL),
            |_, _, state| {
                state.save_window_memory();
                smithay::reexports::calloop::timer::TimeoutAction::ToDuration(SAVE_INTERVAL)
            },
        );
        if let Err(error) = saving {
            tracing::warn!(error = %error.error, "could not schedule saving window positions");
        }
        let after_crash = std::env::var_os("LUNOX_CRASH_COUNT").is_some();
        if should_restore_apps(&self.settings.restore_apps(), after_crash) && !self.window_memory.open_apps.is_empty() {
            let restoring = self.handle.insert_source(
                smithay::reexports::calloop::timer::Timer::from_duration(RESTORE_GRACE),
                |_, _, state| {
                    state.reopen_last_session();
                    smithay::reexports::calloop::timer::TimeoutAction::Drop
                },
            );
            if let Err(error) = restoring {
                tracing::warn!(error = %error.error, "could not schedule reopening the last session");
            }
        }
    }

    fn reopen_last_session(&mut self) {
        let open_now: Vec<String> = self
            .space
            .elements()
            .filter_map(Self::window_app_id)
            .chain(self.minimized_windows.values().filter_map(|minimized| Self::window_app_id(&minimized.window)))
            .collect();
        let data_dirs = application_data_dirs();
        for app_id in self.window_memory.open_apps.clone() {
            if open_now.contains(&app_id) {
                continue;
            }
            let Some(path) = desktop_file_for(&app_id, &data_dirs) else {
                tracing::debug!(%app_id, "no application file; not reopening it");
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let entry = crate::compositor::autostart::parse_desktop_entry(&text);
            if entry.hidden {
                continue;
            }
            let Some(argv) = entry.exec.as_deref().and_then(crate::compositor::autostart::exec_argv) else {
                continue;
            };
            tracing::info!(%app_id, "reopening an app from the last session");
            let argv: Vec<std::ffi::OsString> = argv.into_iter().map(Into::into).collect();
            self.spawn_argv(&argv);
        }
    }

    pub(crate) fn restore_remembered_window(&mut self, window: &smithay::desktop::Window) -> bool {
        if !self.settings.remember_window_positions() || self.window_parent_surface(window).is_some() {
            return false;
        }
        let Some(surface) = super::managed_surface(window) else {
            return false;
        };
        let Some(app_id) = Self::window_app_id(window) else {
            return false;
        };
        let already_open = self
            .space
            .elements()
            .any(|other| other != window && Self::window_app_id(other).as_deref() == Some(app_id.as_str()));
        if already_open {
            return false;
        }
        let Some(remembered) = self.window_memory.windows.get(&app_id).cloned() else {
            return false;
        };
        let visible: Vec<_> = self
            .space
            .outputs()
            .filter_map(|output| self.space.output_geometry(output))
            .collect();
        let Some(location) = restored_location(&remembered, &visible) else {
            return false;
        };
        self.space.map_element(window.clone(), location, false);
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| state.size = Some(remembered.geometry.size));
            toplevel.send_pending_configure();
        }
        match remembered.state {
            RememberedState::Maximized => self.maximize_window(&surface),
            RememberedState::TiledLeft => self.tile_window(&surface, super::TileSide::Left),
            RememberedState::TiledRight => self.tile_window(&surface, super::TileSide::Right),
            RememberedState::Normal => {}
        }
        true
    }
}
