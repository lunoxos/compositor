use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::Arc,
    time::Duration,
};

use smithay::{
    reexports::{
        calloop::{Interest, Mode, PostAction, generic::Generic, timer::{TimeoutAction, Timer}},
        rustix::io::ioctl_fionbio,
    },
    wayland::selection::{
        SelectionTarget,
        data_device::{
            SelectionRequestError, clear_data_device_selection,
            request_data_device_client_selection, set_data_device_selection,
        },
        primary_selection::{
            clear_primary_selection, request_primary_client_selection, set_primary_selection,
        },
    },
};

use smithay::xwayland::{X11Surface, X11Wm};

use crate::compositor::Lucompositor;

pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CLIPBOARD_TYPES: usize = 32;
pub const PASSWORD_HINT_MIME: &str = "x-kde-passwordManagerHint";
const PROBE_MIME: &str = "application/x-lunox-selection-probe";
const PSEUDO_TARGETS: &[&str] = &["TARGETS", "MULTIPLE", "TIMESTAMP", "SAVE_TARGETS", "DELETE"];

#[derive(Clone, Debug, Default)]
pub struct ClipboardData {
    entries: Arc<Vec<(String, Arc<[u8]>)>>,
}

impl ClipboardData {
    pub fn new(entries: Vec<(String, Vec<u8>)>) -> Self {
        Self {
            entries: Arc::new(
                entries
                    .into_iter()
                    .map(|(mime, bytes)| (mime, Arc::from(bytes)))
                    .collect(),
            ),
        }
    }

    pub fn mime_types(&self) -> Vec<String> {
        self.entries.iter().map(|(mime, _)| mime.clone()).collect()
    }

    pub fn bytes_for(&self, mime_type: &str) -> Option<Arc<[u8]>> {
        self.entries
            .iter()
            .find(|(mime, _)| mime == mime_type)
            .map(|(_, bytes)| bytes.clone())
    }
}

#[derive(Clone, Debug)]
pub enum CompositorSelection {
    Kept(ClipboardData),
    Xwayland,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipboardOwner {
    #[default]
    Nobody,
    Wayland,
    Xwayland,
    Compositor,
}

#[derive(Default)]
pub(crate) struct ClipboardState {
    generation: u64,
    pub(crate) captured: Vec<(String, Vec<u8>)>,
    pending: usize,
    total_bytes: usize,
    pub(crate) owner: ClipboardOwner,
    primary_owner: ClipboardOwner,
    probe_sink: Option<File>,
}

impl ClipboardState {
    fn kept(&self) -> ClipboardData {
        ClipboardData::new(self.captured.clone())
    }
}

pub fn should_persist(mime_types: &[String]) -> bool {
    !mime_types.iter().any(|mime| mime == PASSWORD_HINT_MIME)
}

pub fn capturable_mime_types(mime_types: &[String]) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for mime in mime_types {
        if mime.is_empty() || PSEUDO_TARGETS.contains(&mime.as_str()) || result.contains(mime) {
            continue;
        }
        result.push(mime.clone());
        if result.len() == MAX_CLIPBOARD_TYPES {
            break;
        }
    }
    result
}

fn offer_selection_to_x11(xwm: &mut X11Wm, target: SelectionTarget, mime_types: Option<Vec<String>>) {
    if let Err(error) = xwm.new_selection(target, mime_types) {
        tracing::debug!(?error, ?target, "failed to offer a selection to X11 apps");
    }
    if let Err(error) = xwm.update_stacking_order_upwards(std::iter::empty::<&X11Surface>()) {
        tracing::debug!(?error, "failed to send the selection change to Xwayland");
    }
}

impl Lucompositor {
    pub(crate) fn wayland_selection_changed(
        &mut self,
        target: SelectionTarget,
        mime_types: Option<Vec<String>>,
    ) {
        if let Some(xwm) = self.xwm.as_mut() {
            offer_selection_to_x11(xwm, target, mime_types.clone());
        }
        let owner = if mime_types.is_some() {
            ClipboardOwner::Wayland
        } else {
            ClipboardOwner::Nobody
        };
        match target {
            SelectionTarget::Clipboard => {
                self.clipboard.owner = owner;
                self.clipboard_selection_changed(mime_types);
            }
            SelectionTarget::Primary => self.clipboard.primary_owner = owner,
        }
    }

    pub(crate) fn x11_selection_changed(&mut self, target: SelectionTarget, mime_types: Vec<String>) {
        match target {
            SelectionTarget::Clipboard => {
                set_data_device_selection::<Lucompositor>(
                    &self.display_handle,
                    &self.seat,
                    mime_types.clone(),
                    CompositorSelection::Xwayland,
                );
                self.clipboard.owner = ClipboardOwner::Xwayland;
                self.clipboard_selection_changed(Some(mime_types));
            }
            SelectionTarget::Primary => {
                set_primary_selection::<Lucompositor>(
                    &self.display_handle,
                    &self.seat,
                    mime_types,
                    CompositorSelection::Xwayland,
                );
                self.clipboard.primary_owner = ClipboardOwner::Xwayland;
            }
        }
    }

    pub(crate) fn x11_selection_cleared(&mut self, target: SelectionTarget) {
        match target {
            SelectionTarget::Clipboard if self.clipboard.owner == ClipboardOwner::Xwayland => {
                if self.clipboard.pending == 0 && !self.clipboard.captured.is_empty() {
                    self.keep_clipboard();
                } else {
                    clear_data_device_selection(&self.display_handle, &self.seat);
                    self.clipboard.owner = ClipboardOwner::Nobody;
                }
            }
            SelectionTarget::Primary if self.clipboard.primary_owner == ClipboardOwner::Xwayland => {
                clear_primary_selection(&self.display_handle, &self.seat);
                self.clipboard.primary_owner = ClipboardOwner::Nobody;
            }
            _ => {}
        }
    }

    pub(crate) fn x11_wants_selection(&mut self, target: SelectionTarget, mime_type: String, fd: OwnedFd) {
        match target {
            SelectionTarget::Clipboard if self.clipboard.owner == ClipboardOwner::Compositor => {
                let data = self.clipboard.kept();
                self.serve_clipboard(mime_type, fd, &data);
            }
            SelectionTarget::Clipboard => {
                if let Err(error) = request_data_device_client_selection(&self.seat, mime_type, fd) {
                    tracing::debug!(?error, "X11 app asked for a clipboard nobody can provide");
                }
            }
            SelectionTarget::Primary => {
                if let Err(error) = request_primary_client_selection(&self.seat, mime_type, fd) {
                    tracing::debug!(?error, "X11 app asked for a primary selection nobody can provide");
                }
            }
        }
    }

    pub(crate) fn serve_compositor_selection(
        &mut self,
        target: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        selection: &CompositorSelection,
    ) {
        match selection {
            CompositorSelection::Kept(data) => self.serve_clipboard(mime_type, fd, data),
            CompositorSelection::Xwayland => {
                let Some(xwm) = self.xwm.as_mut() else {
                    return;
                };
                if let Err(error) = xwm.send_selection(target, mime_type, fd) {
                    tracing::debug!(?error, "failed to read an X11 selection for a Wayland app");
                }
            }
        }
    }

    fn clipboard_selection_changed(&mut self, mime_types: Option<Vec<String>>) {
        self.clipboard.generation += 1;
        self.clipboard.captured.clear();
        self.clipboard.pending = 0;
        self.clipboard.total_bytes = 0;

        let Some(mime_types) = mime_types else {
            return;
        };
        if !should_persist(&mime_types) {
            tracing::debug!("not keeping clipboard data marked as a password");
            return;
        }
        let wanted = capturable_mime_types(&mime_types);
        if wanted.is_empty() {
            return;
        }
        let generation = self.clipboard.generation;
        let owner = self.clipboard.owner;
        self.handle
            .insert_idle(move |state| state.start_clipboard_capture(generation, owner, wanted));
    }

    fn request_capture(&mut self, owner: ClipboardOwner, mime_type: &str, writer: OwnedFd) -> bool {
        match owner {
            ClipboardOwner::Wayland => {
                request_data_device_client_selection(&self.seat, mime_type.to_string(), writer)
                    .map_err(|error| tracing::debug!(?error, %mime_type, "clipboard source refused a type"))
                    .is_ok()
            }
            ClipboardOwner::Xwayland => match self.xwm.as_mut() {
                Some(xwm) => xwm
                    .send_selection(SelectionTarget::Clipboard, mime_type.to_string(), writer)
                    .map_err(|error| tracing::debug!(?error, %mime_type, "X11 clipboard refused a type"))
                    .is_ok(),
                None => false,
            },
            ClipboardOwner::Nobody | ClipboardOwner::Compositor => false,
        }
    }

    fn start_clipboard_capture(&mut self, generation: u64, owner: ClipboardOwner, mime_types: Vec<String>) {
        if self.clipboard.generation != generation || self.clipboard.owner != owner {
            return;
        }
        for mime_type in mime_types {
            let (reader, writer) = match UnixStream::pair() {
                Ok(pair) => pair,
                Err(error) => {
                    tracing::warn!(?error, "failed to create clipboard transfer stream");
                    return;
                }
            };
            if let Err(error) = reader.set_nonblocking(true) {
                tracing::warn!(?error, "failed to configure clipboard transfer stream");
                return;
            }
            if !self.request_capture(owner, &mime_type, writer.into()) {
                continue;
            }
            let mut bytes = Vec::new();
            let source = Generic::new(reader, Interest::READ, Mode::Level);
            let inserted = self.handle.insert_source(source, move |_, reader, state| {
                let mut reader: &UnixStream = reader;
                Ok(state.read_clipboard_chunk(generation, &mime_type, &mut reader, &mut bytes))
            });
            match inserted {
                Ok(_) => self.clipboard.pending += 1,
                Err(error) => tracing::warn!(error = %error.error, "failed to watch clipboard transfer"),
            }
        }
        if self.clipboard.pending == 0 {
            return;
        }
        let timeout = self.handle.insert_source(Timer::from_duration(CAPTURE_TIMEOUT), move |_, _, state| {
            if state.clipboard.generation == generation && state.clipboard.pending > 0 {
                tracing::warn!("clipboard source did not finish sending data in time");
                state.clipboard.generation += 1;
                state.clipboard.captured.clear();
                state.clipboard.pending = 0;
            }
            TimeoutAction::Drop
        });
        if let Err(error) = timeout {
            tracing::warn!(error = %error.error, "failed to arm clipboard capture timeout");
        }
    }

    fn read_clipboard_chunk(
        &mut self,
        generation: u64,
        mime_type: &str,
        reader: &mut &UnixStream,
        bytes: &mut Vec<u8>,
    ) -> PostAction {
        if self.clipboard.generation != generation {
            return PostAction::Remove;
        }
        let mut chunk = [0_u8; 16 * 1024];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => {
                    self.clipboard.pending = self.clipboard.pending.saturating_sub(1);
                    self.clipboard
                        .captured
                        .push((mime_type.to_string(), std::mem::take(bytes)));
                    return PostAction::Remove;
                }
                Ok(read) => {
                    self.clipboard.total_bytes += read;
                    if self.clipboard.total_bytes > MAX_CLIPBOARD_BYTES {
                        tracing::warn!("clipboard data is larger than 16 MiB; not keeping it");
                        self.clipboard.generation += 1;
                        self.clipboard.captured.clear();
                        self.clipboard.pending = 0;
                        return PostAction::Remove;
                    }
                    bytes.extend_from_slice(&chunk[..read]);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return PostAction::Continue;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    tracing::debug!(?error, %mime_type, "clipboard transfer failed");
                    self.clipboard.pending = self.clipboard.pending.saturating_sub(1);
                    return PostAction::Remove;
                }
            }
        }
    }

    pub(crate) fn restore_clipboard_if_orphaned(&mut self) {
        if self.clipboard.owner != ClipboardOwner::Wayland
            || self.clipboard.pending > 0
            || self.clipboard.captured.is_empty()
        {
            return;
        }
        if self.clipboard.probe_sink.is_none() {
            self.clipboard.probe_sink = File::open("/dev/null").ok();
        }
        let Some(probe_fd) = self
            .clipboard
            .probe_sink
            .as_ref()
            .and_then(|sink| sink.try_clone().ok())
        else {
            return;
        };
        let orphaned = matches!(
            request_data_device_client_selection(&self.seat, PROBE_MIME.to_string(), probe_fd.into()),
            Err(SelectionRequestError::NoSelection)
        );
        if !orphaned {
            return;
        }
        self.keep_clipboard();
    }

    fn keep_clipboard(&mut self) {
        let data = self.clipboard.kept();
        let mime_types = data.mime_types();
        set_data_device_selection::<Lucompositor>(
            &self.display_handle,
            &self.seat,
            mime_types.clone(),
            CompositorSelection::Kept(data),
        );
        self.clipboard.owner = ClipboardOwner::Compositor;
        if let Some(xwm) = self.xwm.as_mut() {
            offer_selection_to_x11(xwm, SelectionTarget::Clipboard, Some(mime_types.clone()));
        }
        tracing::info!(?mime_types, "kept clipboard contents after the source app went away");
    }

    pub(crate) fn serve_clipboard(&mut self, mime_type: String, fd: OwnedFd, data: &ClipboardData) {
        let Some(bytes) = data.bytes_for(&mime_type) else {
            tracing::debug!(%mime_type, "paste requested a type the clipboard does not have");
            return;
        };
        if let Err(error) = ioctl_fionbio(&fd, true) {
            tracing::warn!(%error, "failed to make paste pipe non-blocking");
            return;
        }
        let mut offset = 0;
        let source = Generic::new(File::from(fd), Interest::WRITE, Mode::Level);
        let inserted = self.handle.insert_source(source, move |_, file, _| {
            let mut file: &File = file;
            loop {
                if offset >= bytes.len() {
                    return Ok(PostAction::Remove);
                }
                match file.write(&bytes[offset..]) {
                    Ok(0) => return Ok(PostAction::Remove),
                    Ok(written) => offset += written,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        return Ok(PostAction::Continue);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        tracing::debug!(?error, "paste target stopped reading clipboard data");
                        return Ok(PostAction::Remove);
                    }
                }
            }
        });
        if let Err(error) = inserted {
            tracing::warn!(error = %error.error, "failed to serve clipboard data");
        }
    }
}

#[cfg(test)]
#[path = "../../tests/clipboard.rs"]
mod tests;
