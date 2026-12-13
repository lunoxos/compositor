use std::{
    ffi::OsString,
    fs::OpenOptions,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd},
        unix::{fs::OpenOptionsExt, net::UnixListener, process::CommandExt},
    },
    path::{Path, PathBuf},
};

use smithay::reexports::rustix::{
    fs::{FlockOperation, flock},
    io::{FdFlags, fcntl_setfd},
};

pub const SOCKET_FD_ENV: &str = "LUNOX_WAYLAND_SOCKET_FD";
pub const LOCK_FD_ENV: &str = "LUNOX_WAYLAND_LOCK_FD";
pub const DISPLAY_ENV: &str = "LUNOX_WAYLAND_DISPLAY";
pub const NO_SOCKET: &str = "none";
const MAX_DISPLAYS: u32 = 32;

pub struct HeldSocket {
    pub name: String,
    pub listener: UnixListener,
    pub lock: std::fs::File,
}

pub fn socket_paths(runtime_dir: &Path, number: u32) -> (String, PathBuf, PathBuf) {
    let name = format!("wayland-{number}");
    let socket = runtime_dir.join(&name);
    let lock = runtime_dir.join(format!("{name}.lock"));
    (name, socket, lock)
}

pub fn hold_free_socket(runtime_dir: &Path) -> io::Result<HeldSocket> {
    for number in 1..=MAX_DISPLAYS {
        let (name, socket, lock_path) = socket_paths(runtime_dir, number);
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o660)
            .open(&lock_path)?;
        if flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
            continue;
        }
        let _ = std::fs::remove_file(&socket);
        match UnixListener::bind(&socket) {
            Ok(listener) => return Ok(HeldSocket { name, listener, lock }),
            Err(error) => {
                tracing::warn!(%error, socket = %socket.display(), "could not create a Wayland socket");
                continue;
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "no free Wayland socket name"))
}

pub fn hold_socket_and_exec(command: &[OsString]) -> io::Error {
    let Some((program, args)) = command.split_first() else {
        return io::Error::new(io::ErrorKind::InvalidInput, "--hold-socket needs a command to run");
    };
    let mut child = std::process::Command::new(program);
    child.args(args);
    let held = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))
        .and_then(|dir| hold_free_socket(Path::new(&dir)));
    match held {
        Ok(held) => {
            let socket_fd = held.listener.into_raw_fd();
            let lock_fd = held.lock.into_raw_fd();
            for fd in [socket_fd, lock_fd] {
                let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
                let _ = fcntl_setfd(borrowed, FdFlags::empty());
            }
            child
                .env(SOCKET_FD_ENV, socket_fd.to_string())
                .env(LOCK_FD_ENV, lock_fd.to_string())
                .env(DISPLAY_ENV, &held.name);
        }
        Err(error) => {
            eprintln!("lucompositor: could not hold a Wayland socket ({error}); apps will not survive restarts");
            child.env(SOCKET_FD_ENV, NO_SOCKET);
        }
    }
    child.exec()
}

fn inherited_fd(variable: &str) -> Option<RawFd> {
    let value = std::env::var(variable).ok()?;
    if value == NO_SOCKET {
        return None;
    }
    value.parse().ok().filter(|fd: &RawFd| *fd > 2)
}

pub fn adopt_held_socket() -> Option<(String, UnixListener)> {
    let socket_fd = inherited_fd(SOCKET_FD_ENV)?;
    let name = std::env::var(DISPLAY_ENV).ok().filter(|name| !name.is_empty())?;
    let listener = unsafe { UnixListener::from_raw_fd(socket_fd) };
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(listener.as_raw_fd()) };
    let _ = fcntl_setfd(borrowed, FdFlags::CLOEXEC);
    if let Some(lock_fd) = inherited_fd(LOCK_FD_ENV) {
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(lock_fd) };
        let _ = fcntl_setfd(borrowed, FdFlags::CLOEXEC);
    }
    if let Err(error) = listener.set_nonblocking(true) {
        tracing::warn!(%error, "cannot use the Wayland socket held by the session");
        return None;
    }
    Some((name, listener))
}

pub fn session_socket() -> Option<(String, UnixListener)> {
    adopt_held_socket()
        .or_else(crate::compositor::systemd::take_stored_socket)
        .or_else(hold_socket_in_systemd)
}

fn hold_socket_in_systemd() -> Option<(String, UnixListener)> {
    if !crate::compositor::systemd::is_service() {
        return None;
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty())?;
    let held = match hold_free_socket(Path::new(&runtime_dir)) {
        Ok(held) => held,
        Err(error) => {
            tracing::warn!(%error, "could not create a Wayland socket for systemd to keep");
            return None;
        }
    };
    if !crate::compositor::systemd::store_socket(&held.name, &held.listener, &held.lock) {
        tracing::warn!("systemd keeps no copy of the Wayland socket; apps will not survive restarts");
    }
    if let Err(error) = held.listener.set_nonblocking(true) {
        tracing::warn!(%error, "cannot use the new Wayland socket");
        return None;
    }
    let _ = held.lock.into_raw_fd();
    Some((held.name, held.listener))
}

#[cfg(test)]
#[path = "../../tests/socket_handoff.rs"]
mod tests;
