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
    wayland::selection::data_device::{
        SelectionRequestError, request_data_device_client_selection, set_data_device_selection,
    },
};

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

#[derive(Default)]
pub(crate) struct ClipboardState {
    generation: u64,
    captured: Vec<(String, Vec<u8>)>,
    pending: usize,
    total_bytes: usize,
    served_by_compositor: bool,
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

impl Lucompositor {
    pub(crate) fn clipboard_selection_changed(&mut self, mime_types: Option<Vec<String>>) {
        self.clipboard.generation += 1;
        self.clipboard.captured.clear();
        self.clipboard.pending = 0;
        self.clipboard.total_bytes = 0;
        self.clipboard.served_by_compositor = false;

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
        self.handle
            .insert_idle(move |state| state.start_clipboard_capture(generation, wanted));
    }

    fn start_clipboard_capture(&mut self, generation: u64, mime_types: Vec<String>) {
        if self.clipboard.generation != generation {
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
            if let Err(error) =
                request_data_device_client_selection(&self.seat, mime_type.clone(), writer.into())
            {
                tracing::debug!(?error, %mime_type, "clipboard source refused a type");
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
        if self.clipboard.served_by_compositor
            || self.clipboard.pending > 0
            || self.clipboard.captured.is_empty()
        {
            return;
        }
        let Ok((_probe_reader, probe_writer)) = UnixStream::pair() else {
            return;
        };
        let orphaned = matches!(
            request_data_device_client_selection(&self.seat, PROBE_MIME.to_string(), probe_writer.into()),
            Err(SelectionRequestError::NoSelection)
        );
        if !orphaned {
            return;
        }
        let data = ClipboardData::new(self.clipboard.captured.clone());
        let mime_types = data.mime_types();
        set_data_device_selection::<Lucompositor>(
            &self.display_handle,
            &self.seat,
            mime_types.clone(),
            data,
        );
        self.clipboard.served_by_compositor = true;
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
