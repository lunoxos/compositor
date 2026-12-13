use std::{
    env, fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
};

use smithay::reexports::{
    calloop::{Interest, Mode, PostAction, generic::Generic},
    rustix::{net::sockopt::socket_peercred, process::getuid},
    wayland_server::protocol::wl_surface::WlSurface,
};

use crate::{
    compositor::Lucompositor,
    core::{keybindings::Shortcut, window::window_metadata},
};

pub const MAX_SWITCHER_LINE: usize = 4096;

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

struct SwitcherClient {
    writer: UnixStream,
    id: u64,
}

#[derive(Default)]
pub struct SwitcherState {
    pub session: Option<SwitcherSession>,
    client: Option<SwitcherClient>,
    next_client_id: u64,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherCommand {
    Select(usize),
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineTooLong;

pub fn drain_switcher_commands(
    buffer: &mut Vec<u8>,
) -> Result<Vec<SwitcherCommand>, LineTooLong> {
    let mut commands = Vec::new();
    while let Some(newline) = buffer.iter().position(|byte| *byte == b'\n') {
        let line_bytes: Vec<u8> = buffer.drain(..=newline).collect();
        let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1]);
        let trimmed = line.trim();
        if let Some(index_text) = trimmed.strip_prefix("SELECT ") {
            if let Ok(index) = index_text.trim().parse::<usize>() {
                commands.push(SwitcherCommand::Select(index));
            }
        } else if trimmed == "CANCEL" {
            commands.push(SwitcherCommand::Cancel);
        }
    }
    if buffer.len() > MAX_SWITCHER_LINE {
        buffer.clear();
        return Err(LineTooLong);
    }
    Ok(commands)
}

pub fn encode_switcher_show(selected: usize, entries: &[SwitcherEntry]) -> String {
    let mut payload = format!("SHOW {selected}\n");
    for entry in entries {
        let minimized = usize::from(entry.minimized);
        let app_id = sanitize_field(&entry.app_id);
        let title = sanitize_field(&entry.title);
        payload.push_str(&format!("ITEM {minimized}\t{app_id}\t{title}\n"));
    }
    payload.push_str("END\n");
    payload
}

pub(crate) fn install(state: &mut Lucompositor) -> Result<(), Box<dyn std::error::Error>> {
    let socket_path = switcher_socket_path(&state.socket_name.to_string_lossy())?;
    let _ = fs::remove_file(&socket_path);

    let listener = UnixListener::bind(&socket_path)?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    state.switcher.socket_path = Some(socket_path);

    state.handle.insert_source(
        Generic::new(listener, Interest::READ, Mode::Level),
        |_, listener, state| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => state.accept_switcher_client(stream),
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

    Ok(())
}

fn switcher_socket_path(wayland_display: &str) -> io::Result<PathBuf> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "XDG_RUNTIME_DIR is not set; refusing to create the switcher socket elsewhere",
            )
        })?;
    Ok(dir.join(format!("{wayland_display}.switcher.sock")))
}

fn sanitize_field(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

pub(crate) fn peer_is_same_user(stream: &UnixStream) -> bool {
    match socket_peercred(stream) {
        Ok(credentials) => credentials.uid.as_raw() == getuid().as_raw(),
        Err(error) => {
            tracing::warn!(%error, "could not read switcher client credentials");
            false
        }
    }
}

impl Lucompositor {
    fn accept_switcher_client(&mut self, stream: UnixStream) {
        if !peer_is_same_user(&stream) {
            tracing::warn!("rejecting switcher client owned by another user");
            return;
        }
        if self.switcher.client.is_some() {
            tracing::warn!("rejecting second switcher client while one is connected");
            return;
        }
        if let Err(error) = stream.set_nonblocking(true) {
            tracing::warn!(?error, "failed to configure switcher socket");
            return;
        }
        let writer = match stream.try_clone() {
            Ok(writer) => writer,
            Err(error) => {
                tracing::warn!(?error, "failed to clone switcher socket");
                return;
            }
        };
        let id = self.switcher.next_client_id;
        self.switcher.next_client_id += 1;
        let source = Generic::new(stream, Interest::READ, Mode::Level);
        if let Err(error) = self.handle.insert_source(source, move |_, stream, state| {
            let reader: &UnixStream = stream;
            Ok(state.read_switcher_client(reader, id))
        }) {
            tracing::warn!(error = %error.error, "failed to watch switcher client");
            return;
        }
        self.switcher.read_buffer.clear();
        self.switcher.client = Some(SwitcherClient { writer, id });
        self.replay_toplevel_icons();
        if self.switcher.session.is_some() {
            self.send_switcher_show();
        }
    }

    fn disconnect_switcher_client(&mut self) {
        if let Some(client) = self.switcher.client.take() {
            let _ = client.writer.shutdown(Shutdown::Both);
        }
        self.switcher.read_buffer.clear();
    }

    fn forget_switcher_client(&mut self, id: u64) -> PostAction {
        if self.switcher.client.as_ref().is_some_and(|client| client.id == id) {
            self.switcher.client = None;
            self.switcher.read_buffer.clear();
        }
        PostAction::Remove
    }

    fn read_switcher_client(&mut self, mut reader: &UnixStream, id: u64) -> PostAction {
        if self.switcher.client.as_ref().is_none_or(|client| client.id != id) {
            return PostAction::Remove;
        }
        let mut chunk = [0_u8; 1024];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => return self.forget_switcher_client(id),
                Ok(read) => {
                    self.switcher.read_buffer.extend_from_slice(&chunk[..read]);
                    if self.switcher.read_buffer.len() > MAX_SWITCHER_LINE * 4 {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    tracing::debug!(?error, "failed reading from switcher client");
                    return self.forget_switcher_client(id);
                }
            }
        }

        let commands = match drain_switcher_commands(&mut self.switcher.read_buffer) {
            Ok(commands) => commands,
            Err(LineTooLong) => {
                tracing::warn!("switcher client sent an oversized line; disconnecting it");
                return self.forget_switcher_client(id);
            }
        };
        for command in commands {
            match command {
                SwitcherCommand::Select(index) => {
                    if let Some(session) = self.switcher.session.as_mut()
                        && index < session.entries.len()
                    {
                        session.selected = index;
                    }
                    self.commit_window_switcher();
                }
                SwitcherCommand::Cancel => self.cancel_window_switcher(),
            }
        }
        PostAction::Continue
    }

    pub(crate) fn switcher_refresh_titles(&mut self) {
        let Some(session) = self.switcher.session.as_ref() else {
            return;
        };
        let updated: Vec<(String, String)> = session
            .entries
            .iter()
            .map(|entry| {
                self.window_for_any_surface(&entry.surface)
                    .map(|window| window_metadata(&window))
                    .unwrap_or_else(|| (entry.title.clone(), entry.app_id.clone()))
            })
            .collect();
        if let Some(session) = self.switcher.session.as_mut() {
            for (entry, (title, app_id)) in session.entries.iter_mut().zip(updated) {
                entry.title = title;
                entry.app_id = app_id;
            }
        }
        self.send_switcher_show();
    }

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
            if let Some(surface) = crate::core::window::managed_surface(window)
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
                let (title, app_id) = self
                    .window_for_any_surface(&surface)
                    .map(|window| window_metadata(&window))
                    .unwrap_or_default();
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
        let payload = encode_switcher_show(session.selected, &session.entries);
        self.send_switcher_message(&payload);
    }

    pub(crate) fn send_switcher_message(&mut self, message: &str) {
        let Some(client) = self.switcher.client.as_mut() else {
            return;
        };
        if let Err(error) = client.writer.write_all(message.as_bytes()) {
            tracing::warn!(?error, "switcher client is not keeping up; disconnecting it");
            self.disconnect_switcher_client();
        }
    }
}

#[cfg(test)]
#[path = "../../tests/switcher.rs"]
mod tests;
