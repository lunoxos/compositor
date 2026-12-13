use std::{
    ffi::OsStr,
    io::{self, IoSlice},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd, RawFd},
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStrExt,
            net::{SocketAddr, UnixDatagram, UnixListener},
        },
    },
    sync::{Mutex, OnceLock},
};

use smithay::reexports::rustix::{
    io::{FdFlags, fcntl_setfd},
    net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg},
};

pub const SERVICE_ENVIRONMENT: &[&str] = &[
    "NOTIFY_SOCKET",
    "WATCHDOG_USEC",
    "WATCHDOG_PID",
    "LISTEN_PID",
    "LISTEN_FDS",
    "LISTEN_FDNAMES",
];

const FIRST_PASSED_FD: RawFd = 3;
const LOCK_SUFFIX: &str = ".lock";

static NOTIFY: OnceLock<UnixDatagram> = OnceLock::new();
static STORED: Mutex<Vec<(String, OwnedFd)>> = Mutex::new(Vec::new());

pub fn passed_fd_names(listen_pid: Option<&str>, listen_fds: Option<&str>, names: Option<&str>, own_pid: u32) -> Vec<String> {
    if listen_pid.and_then(|pid| pid.parse::<u32>().ok()) != Some(own_pid) {
        return Vec::new();
    }
    let count = listen_fds.and_then(|count| count.parse::<usize>().ok()).unwrap_or(0);
    let mut names = names.unwrap_or("").split(':');
    (0..count)
        .map(|_| names.next().filter(|name| !name.is_empty()).unwrap_or("unknown").to_string())
        .collect()
}

pub fn adopt_service_environment() {
    let variable = |name: &str| std::env::var(name).ok();
    let names = passed_fd_names(
        variable("LISTEN_PID").as_deref(),
        variable("LISTEN_FDS").as_deref(),
        variable("LISTEN_FDNAMES").as_deref(),
        std::process::id(),
    );
    let mut stored = STORED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for (fd, name) in (FIRST_PASSED_FD..).zip(names) {
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let _ = fcntl_setfd(&fd, FdFlags::CLOEXEC);
        stored.push((name, fd));
    }
    if let Some(path) = std::env::var_os("NOTIFY_SOCKET") {
        match connect(&path) {
            Ok(socket) => {
                let _ = NOTIFY.set(socket);
                tracing::info!(passed_fds = stored.len(), "running as a systemd service");
            }
            Err(error) => tracing::warn!(%error, "cannot reach systemd's notify socket"),
        }
    }
}

fn connect(path: &OsStr) -> io::Result<UnixDatagram> {
    let socket = UnixDatagram::unbound()?;
    match path.as_bytes().split_first() {
        Some((b'@', name)) => socket.connect_addr(&SocketAddr::from_abstract_name(name)?)?,
        _ => socket.connect(path)?,
    }
    Ok(socket)
}

pub fn is_service() -> bool {
    NOTIFY.get().is_some()
}

pub fn notify(message: &str) {
    if let Some(socket) = NOTIFY.get()
        && let Err(error) = socket.send(message.as_bytes())
    {
        tracing::debug!(%error, message, "could not notify systemd");
    }
}

fn store_fd(name: &str, fd: BorrowedFd<'_>) -> bool {
    let Some(socket) = NOTIFY.get() else {
        return false;
    };
    let message = format!("FDSTORE=1\nFDNAME={name}");
    let fds = [fd];
    let mut space = [MaybeUninit::<u8>::uninit(); 64];
    let mut control = SendAncillaryBuffer::new(&mut space);
    control.push(SendAncillaryMessage::ScmRights(&fds));
    match sendmsg(socket, &[IoSlice::new(message.as_bytes())], &mut control, SendFlags::empty()) {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(%error, name, "systemd did not take a file descriptor");
            false
        }
    }
}

pub fn take_stored_socket() -> Option<(String, UnixListener)> {
    let mut stored = STORED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let index = stored.iter().position(|(name, _)| !name.ends_with(LOCK_SUFFIX))?;
    let (name, fd) = stored.remove(index);
    let listener = UnixListener::from(fd);
    if let Err(error) = listener.set_nonblocking(true) {
        tracing::warn!(%error, "cannot use the Wayland socket kept by systemd");
        return None;
    }
    Some((name, listener))
}

pub fn store_socket(name: &str, listener: &UnixListener, lock: &std::fs::File) -> bool {
    store_fd(name, listener.as_fd()) && store_fd(&format!("{name}{LOCK_SUFFIX}"), lock.as_fd())
}

#[cfg(test)]
#[path = "../../tests/systemd.rs"]
mod tests;
