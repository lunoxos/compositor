use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use smithay::reexports::calloop::{
    EventLoop,
    timer::{TimeoutAction, Timer},
};

use crate::compositor::Lucompositor;

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CLIPBOARD_SIZE: usize = 16 * 1024 * 1024;

/// A clipboard payload cached by the compositor. The bytes are served verbatim
/// for the MIME type they were captured as.
#[derive(Clone, Debug)]
pub struct ClipboardData {
    pub(crate) mime_type: String,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) struct ClipboardCapture {
    pub(crate) mime_type: String,
    reader: UnixStream,
    data: Vec<u8>,
    started_at: Instant,
}

pub(crate) fn install(
    event_loop: &mut EventLoop<Lucompositor>,
) -> Result<(), Box<dyn std::error::Error>> {
    event_loop.handle().insert_source(
        Timer::from_duration(POLL_INTERVAL),
        |_, _, state| {
            capture_selection(state);
            TimeoutAction::ToDuration(POLL_INTERVAL)
        },
    )?;
    Ok(())
}

/// Pick the richest type we can serve verbatim, preferring plain text so that
/// existing text-only consumers keep working.
pub(crate) fn preferred_clipboard_mime(mime_types: &[String]) -> Option<String> {
    const PREFERRED: &[&str] = &[
        "text/plain;charset=utf-8",
        "text/plain;charset=UTF-8",
        "UTF8_STRING",
        "text/plain",
        "text/uri-list",
        "text/html",
        "image/png",
        "image/jpeg",
    ];

    for preferred in PREFERRED {
        if let Some(found) = mime_types
            .iter()
            .find(|mime_type| mime_type.eq_ignore_ascii_case(preferred))
        {
            return Some(found.clone());
        }
    }
    mime_types.first().cloned()
}

fn capture_selection(state: &mut Lucompositor) {
    if state.clipboard_capture.is_none() {
        let Some(mime_type) = state.pending_clipboard_mime.take() else {
            return;
        };
        let (reader, writer) = match UnixStream::pair() {
            Ok(streams) => streams,
            Err(error) => {
                tracing::error!(?error, "failed to create clipboard transfer stream");
                return;
            }
        };
        if let Err(error) = reader.set_nonblocking(true) {
            tracing::error!(?error, "failed to configure clipboard transfer stream");
            return;
        }

        match smithay::wayland::selection::data_device::request_data_device_client_selection(
            &state.seat,
            mime_type.clone(),
            writer.into(),
        ) {
            Ok(()) => {
                state.clipboard_capture = Some(ClipboardCapture {
                    mime_type,
                    reader,
                    data: Vec::new(),
                    started_at: Instant::now(),
                });
            }
            Err(error) => {
                tracing::error!(?error, "failed to request copied clipboard data");
                return;
            }
        }
    }

    let Some(capture) = state.clipboard_capture.as_mut() else {
        return;
    };

    let mut buffer = [0; 8192];
    let mut complete = false;
    let mut failure = None;
    loop {
        match capture.reader.read(&mut buffer) {
            Ok(0) => {
                complete = true;
                break;
            }
            Ok(bytes_read) => {
                if capture.data.len().saturating_add(bytes_read) > MAX_CLIPBOARD_SIZE {
                    failure = Some("clipboard data exceeds the 16 MiB limit".to_owned());
                    break;
                }
                capture.data.extend_from_slice(&buffer[..bytes_read]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => {
                failure = Some(format!("failed to read clipboard data: {error}"));
                break;
            }
        }
    }

    if !complete && failure.is_none() && capture.started_at.elapsed() > CAPTURE_TIMEOUT {
        failure = Some("clipboard data transfer timed out".to_owned());
    }

    if let Some(error) = failure {
        state.clipboard_capture = None;
        tracing::error!(%error, "clipboard data capture failed");
        return;
    }
    if !complete {
        return;
    }

    let Some(capture) = state.clipboard_capture.take() else {
        return;
    };
    let data = ClipboardData {
        mime_type: capture.mime_type,
        bytes: capture.data,
    };
    let byte_count = data.bytes.len();
    let mime_type = data.mime_type.clone();
    smithay::wayland::selection::data_device::set_data_device_selection::<Lucompositor>(
        &state.display_handle,
        &state.seat,
        vec![mime_type.clone()],
        data,
    );
    tracing::info!(byte_count, %mime_type, "cached copied clipboard data");
}

#[cfg(test)]
mod tests {
    use super::preferred_clipboard_mime;

    #[test]
    fn prefers_utf8_text_then_falls_back_to_any_type() {
        let mime_types = vec![
            "image/png".to_owned(),
            "text/plain;charset=utf-8".to_owned(),
        ];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("text/plain;charset=utf-8")
        );

        let mime_types = vec!["application/x-custom".to_owned()];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("application/x-custom")
        );
        assert_eq!(preferred_clipboard_mime(&[]), None);
    }

    #[test]
    fn matches_mime_types_case_insensitively() {
        let mime_types = vec!["TEXT/PLAIN".to_owned()];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("TEXT/PLAIN")
        );
    }
}

/// Serve a cached clipboard payload to a client that requested it.
pub(crate) fn serve_selection(mime_type: String, fd: std::os::fd::OwnedFd, data: &ClipboardData) {
    let bytes = data.bytes.clone();
    let byte_count = bytes.len();
    tracing::info!(%mime_type, byte_count, "serving cached clipboard data");
    std::thread::spawn(move || {
        let mut file = File::from(fd);
        if let Err(error) = file.write_all(&bytes) {
            tracing::error!(?error, %mime_type, "failed to serve cached clipboard data");
        }
    });
}
