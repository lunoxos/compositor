use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    time::Duration,
};

use smithay::{
    reexports::{
        calloop::{
            EventLoop, Interest, Mode, PostAction,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::{compositor::Lucompositor, core::keybindings::Shortcut};

const POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Clone)]
pub struct SwitcherEntry {
    pub surface: WlSurface,
    pub title: String,
    pub app_id: String,
    pub minimized: bool,
}

pub struct SwitcherSession {
    pub entries: Vec<SwitcherEntry>,
    pub selected: usize,
    pub hold_logo: bool,
    pub hold_ctrl: bool,
    pub hold_alt: bool,
}

#[derive(Default)]
pub struct SwitcherState {
    pub session: Option<SwitcherSession>,
    client: Option<UnixStream>,
    read_buffer: Vec<u8>,
    socket_path: Option<PathBuf>,
}

impl Drop for SwitcherState {
    fn drop(&mut self) {
        if let Some(path) = self.socket_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn install(
    event_loop: &mut EventLoop<Lucompositor>,
    state: &mut Lucompositor,
) -> Result<(), Box<dyn std::error::Error>> {
    let socket_path = switcher_socket_path(&state.socket_name.to_string_lossy());
    if let Some(parent) = socket_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::remove_file(&socket_path);

    let listener = UnixListener::bind(&socket_path)?;
    listener.set_nonblocking(true)?;
    state.switcher.socket_path = Some(socket_path);

    event_loop.handle().insert_source(
        Generic::new(listener, Interest::READ, Mode::Level),
        |_, listener, state| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(error) = stream.set_nonblocking(true) {
                            tracing::warn!(?error, "failed to configure switcher socket");
                            continue;
                        }
                        state.switcher.client = Some(stream);
                        state.switcher.read_buffer.clear();
                        if state.switcher.session.is_some() {
                            state.send_switcher_show();
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => {
                        tracing::warn!(?error, "failed to accept switcher client");
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        },
    )?;

    event_loop.handle().insert_source(
        Timer::from_duration(POLL_INTERVAL),
        |_, _, state| {
            state.poll_switcher_client();
            TimeoutAction::ToDuration(POLL_INTERVAL)
        },
    )?;

    Ok(())
}

fn switcher_socket_path(wayland_display: &str) -> PathBuf {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    dir.join(format!("{wayland_display}.switcher.sock"))
}

fn sanitize_field(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

impl Lucompositor {
    pub(crate) fn is_window_switcher_open(&self) -> bool {
        self.switcher.session.is_some()
    }

    pub(crate) fn switcher_should_commit(
        &self,
        modifiers: &smithay::input::keyboard::ModifiersState,
    ) -> bool {
        let Some(session) = self.switcher.session.as_ref() else {
            return false;
        };
        (session.hold_logo && !modifiers.logo)
            || (session.hold_ctrl && !modifiers.ctrl)
            || (session.hold_alt && !modifiers.alt)
    }

    pub(crate) fn trigger_window_switcher(&mut self, step: isize, shortcut: Option<Shortcut>) {
        if self.switcher.session.is_some() {
            if let Some(shortcut) = shortcut
                && (shortcut.logo() || shortcut.ctrl() || shortcut.alt())
                && let Some(session) = self.switcher.session.as_mut()
            {
                session.hold_logo = shortcut.logo();
                session.hold_ctrl = shortcut.ctrl();
                session.hold_alt = shortcut.alt();
            }
            self.step_window_switcher(step);
            return;
        }

        let entries = self.switcher_entries();
        if entries.is_empty() {
            return;
        }

        let len = entries.len() as isize;
        let selected = if entries.len() == 1 {
            0
        } else {
            step.rem_euclid(len) as usize
        };

        let (hold_logo, hold_ctrl, hold_alt) = shortcut
            .map(|s| (s.logo(), s.ctrl(), s.alt()))
            .unwrap_or((false, false, false));

        if !hold_logo && !hold_ctrl && !hold_alt {
            let target = entries[selected].surface.clone();
            self.activate_window(&target);
            return;
        }

        self.switcher.session = Some(SwitcherSession {
            entries,
            selected,
            hold_logo,
            hold_ctrl,
            hold_alt,
        });
        self.send_switcher_show();
    }

    pub(crate) fn step_window_switcher(&mut self, step: isize) {
        let Some(session) = self.switcher.session.as_mut() else {
            return;
        };
        if session.entries.is_empty() {
            self.cancel_window_switcher();
            return;
        }
        let len = session.entries.len() as isize;
        session.selected = (session.selected as isize + step).rem_euclid(len) as usize;
        self.send_switcher_show();
    }

    pub(crate) fn commit_window_switcher(&mut self) {
        let Some(session) = self.switcher.session.take() else {
            return;
        };
        self.send_switcher_message("HIDE\n");
        if let Some(entry) = session.entries.get(session.selected) {
            self.activate_window(&entry.surface);
        }
    }

    pub(crate) fn cancel_window_switcher(&mut self) {
        if self.switcher.session.take().is_some() {
            self.send_switcher_message("HIDE\n");
        }
    }

    pub(crate) fn switcher_remove_surface(&mut self, wl_surface: &WlSurface) {
        let Some(session) = self.switcher.session.as_mut() else {
            return;
        };
        let Some(removed_index) = session
            .entries
            .iter()
            .position(|entry| &entry.surface == wl_surface)
        else {
            return;
        };
        session.entries.remove(removed_index);
        if session.entries.is_empty() {
            self.cancel_window_switcher();
            return;
        }
        if session.selected >= session.entries.len() {
            session.selected = session.entries.len() - 1;
        } else if removed_index < session.selected {
            session.selected -= 1;
        }
        self.send_switcher_show();
    }

    fn switcher_entries(&self) -> Vec<SwitcherEntry> {
        let mut surfaces = Vec::new();
        for surface in &self.window_mru {
            let on_active = self.window_for_surface(surface).is_some()
                || (self.minimized_windows.contains_key(surface)
                    && self.window_workspace(surface) == self.active_workspace);
            if on_active && !surfaces.contains(surface) {
                surfaces.push(surface.clone());
            }
        }
        for window in self.space.elements().rev() {
            if let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone())
                && !surfaces.contains(&surface)
            {
                surfaces.push(surface);
            }
        }
        for surface in self.minimized_windows.keys() {
            if self.window_workspace(surface) == self.active_workspace && !surfaces.contains(surface)
            {
                surfaces.push(surface.clone());
            }
        }

        surfaces
            .into_iter()
            .map(|surface| {
                let (title, app_id) = with_states(&surface, |states| {
                    states
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        .and_then(|data| data.lock().ok())
                        .map(|attributes| {
                            (
                                attributes.title.clone().unwrap_or_default(),
                                attributes.app_id.clone().unwrap_or_default(),
                            )
                        })
                        .unwrap_or_default()
                });
                let minimized = self.minimized_windows.contains_key(&surface);
                SwitcherEntry {
                    surface,
                    title,
                    app_id,
                    minimized,
                }
            })
            .collect()
    }

    fn send_switcher_show(&mut self) {
        let Some(session) = self.switcher.session.as_ref() else {
            return;
        };
        let mut payload = format!("SHOW {}\n", session.selected);
        for entry in &session.entries {
            let minimized = usize::from(entry.minimized);
            let app_id = sanitize_field(&entry.app_id);
            let title = sanitize_field(&entry.title);
            payload.push_str(&format!("ITEM {minimized}\t{app_id}\t{title}\n"));
        }
        payload.push_str("END\n");
        self.send_switcher_message(&payload);
    }

    fn send_switcher_message(&mut self, message: &str) {
        let Some(stream) = self.switcher.client.as_mut() else {
            return;
        };
        if let Err(error) = stream.write_all(message.as_bytes())
            && error.kind() != io::ErrorKind::WouldBlock
        {
            tracing::debug!(?error, "switcher client disconnected");
            self.switcher.client = None;
            self.switcher.read_buffer.clear();
        }
    }

    fn poll_switcher_client(&mut self) {
        let mut disconnected = false;
        let mut buffer = [0_u8; 1024];
        if let Some(stream) = self.switcher.client.as_mut() {
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => {
                        disconnected = true;
                        break;
                    }
                    Ok(bytes_read) => {
                        self.switcher
                            .read_buffer
                            .extend_from_slice(&buffer[..bytes_read]);
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => {
                        tracing::debug!(?error, "failed reading from switcher client");
                        disconnected = true;
                        break;
                    }
                }
            }
        }

        if disconnected {
            self.switcher.client = None;
            self.switcher.read_buffer.clear();
            return;
        }

        while let Some(newline) = self
            .switcher
            .read_buffer
            .iter()
            .position(|byte| *byte == b'\n')
        {
            let line_bytes: Vec<u8> = self.switcher.read_buffer.drain(..=newline).collect();
            let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1]);
            let trimmed = line.trim();
            if let Some(index_text) = trimmed.strip_prefix("SELECT ") {
                if let Ok(index) = index_text.trim().parse::<usize>() {
                    if let Some(session) = self.switcher.session.as_mut()
                        && index < session.entries.len()
                    {
                        session.selected = index;
                    }
                    self.commit_window_switcher();
                }
            } else if trimmed == "CANCEL" {
                self.cancel_window_switcher();
            }
        }
    }
}
