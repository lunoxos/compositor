use std::{
    os::fd::{FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    time::Duration,
};

use gio::{glib, prelude::*};
use smithay::reexports::calloop::{
    channel::{self, Event},
    timer::{TimeoutAction, Timer},
};

use crate::compositor::Lucompositor;

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const CALL_TIMEOUT_MS: i32 = 5000;
pub const LOCK_BEFORE_SLEEP_TIMEOUT: Duration = Duration::from_secs(2);
const BACKLIGHT_DIR: &str = "/sys/class/backlight";
pub const BRIGHTNESS_STEP_PERCENT: i64 = 5;
const HANDLED_KEYS: &str = "handle-power-key:handle-suspend-key:handle-hibernate-key";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogindEvent {
    PrepareForSleep(bool),
    Lock,
    Unlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Nothing,
    Suspend,
    Hibernate,
    PowerOff,
}

pub fn power_button_action(gnome_setting: Option<&str>) -> PowerAction {
    match gnome_setting {
        Some("nothing") => PowerAction::Nothing,
        Some("hibernate") => PowerAction::Hibernate,
        Some("poweroff") => PowerAction::PowerOff,
        _ => PowerAction::Suspend,
    }
}

pub fn next_brightness(current: u32, max: u32, delta_percent: i64) -> u32 {
    if max == 0 {
        return 0;
    }
    let step = (i64::from(max) * delta_percent.abs() / 100).max(1);
    let next = if delta_percent >= 0 {
        i64::from(current) + step
    } else {
        i64::from(current) - step
    };
    next.clamp(1, i64::from(max)) as u32
}

pub fn choose_backlight(devices: &[(String, String)]) -> Option<String> {
    ["firmware", "platform", "raw"]
        .iter()
        .find_map(|preferred| {
            devices
                .iter()
                .find(|(_, kind)| kind == preferred)
                .map(|(name, _)| name.clone())
        })
        .or_else(|| devices.first().map(|(name, _)| name.clone()))
}

fn read_number(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn backlight_device() -> Option<(String, u32, u32)> {
    let devices: Vec<(String, String)> = std::fs::read_dir(BACKLIGHT_DIR)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = std::fs::read_to_string(entry.path().join("type"))
                .map(|kind| kind.trim().to_string())
                .unwrap_or_default();
            (name, kind)
        })
        .collect();
    let name = choose_backlight(&devices)?;
    let dir = PathBuf::from(BACKLIGHT_DIR).join(&name);
    let current = read_number(&dir.join("brightness"))?;
    let max = read_number(&dir.join("max_brightness"))?;
    Some((name, current, max))
}

pub(crate) struct Logind {
    connection: gio::DBusConnection,
    session_path: String,
    sleep_lock: Option<OwnedFd>,
    _key_lock: Option<OwnedFd>,
    idle_hint: Option<bool>,
}

impl Logind {
    fn call(&self, path: &str, interface: &str, method: &str, parameters: glib::Variant) -> Result<glib::Variant, glib::Error> {
        self.connection.call_sync(
            Some(LOGIND),
            path,
            interface,
            method,
            Some(&parameters),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            None::<&gio::Cancellable>,
        )
    }

    fn inhibit(&self, what: &str, why: &str, mode: &str) -> Option<OwnedFd> {
        let parameters = (what, "Lunox", why, mode).to_variant();
        let reply = self.connection.call_with_unix_fd_list_sync(
            Some(LOGIND),
            MANAGER_PATH,
            MANAGER,
            "Inhibit",
            Some(&parameters),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            None::<&gio::UnixFDList>,
            None::<&gio::Cancellable>,
        );
        match reply {
            Ok((_, Some(fds))) => fds
                .steal_fds()
                .into_iter()
                .next()
                .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) }),
            Ok((_, None)) => None,
            Err(error) => {
                tracing::warn!(%error, what, "logind refused an inhibitor lock");
                None
            }
        }
    }
}

fn subscribe(connection: gio::DBusConnection, session_path: String, sender: channel::Sender<LogindEvent>) {
    let spawned = std::thread::Builder::new().name("lunox-logind".into()).spawn(move || {
        let context = glib::MainContext::new();
        let Ok(_guard) = context.acquire() else {
            return;
        };
        context.with_thread_default(|| {
            let sleep_sender = sender.clone();
            let _sleep = connection.subscribe_to_signal(
                Some(LOGIND),
                Some(MANAGER),
                Some("PrepareForSleep"),
                Some(MANAGER_PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if let Some((going,)) = signal.parameters.get::<(bool,)>() {
                        let _ = sleep_sender.send(LogindEvent::PrepareForSleep(going));
                    }
                },
            );
            let lock_sender = sender.clone();
            let _lock = connection.subscribe_to_signal(
                Some(LOGIND),
                Some(SESSION),
                Some("Lock"),
                Some(&session_path),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    let _ = lock_sender.send(LogindEvent::Lock);
                },
            );
            let unlock_sender = sender.clone();
            let _unlock = connection.subscribe_to_signal(
                Some(LOGIND),
                Some(SESSION),
                Some("Unlock"),
                Some(&session_path),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    let _ = unlock_sender.send(LogindEvent::Unlock);
                },
            );
            glib::MainLoop::new(Some(&context), false).run();
        })
        .ok();
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not listen to logind");
    }
}

impl Lucompositor {
    pub(crate) fn start_logind(&mut self) {
        let connection = match gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) {
            Ok(connection) => connection,
            Err(error) => {
                tracing::warn!(%error, "no system bus; logind features are off");
                return;
            }
        };
        let lookup = |method: &str, parameters: glib::Variant| {
            connection
                .call_sync(
                    Some(LOGIND),
                    MANAGER_PATH,
                    MANAGER,
                    method,
                    Some(&parameters),
                    None,
                    gio::DBusCallFlags::NONE,
                    CALL_TIMEOUT_MS,
                    None::<&gio::Cancellable>,
                )
                .ok()
                .and_then(|reply| reply.child_value(0).str().map(str::to_string))
        };
        let session_path = std::env::var("XDG_SESSION_ID")
            .ok()
            .filter(|id| !id.is_empty())
            .and_then(|id| lookup("GetSession", (id,).to_variant()))
            .or_else(|| lookup("GetSessionByPID", (std::process::id(),).to_variant()));
        let Some(session_path) = session_path else {
            tracing::warn!("Lunox is not inside a logind session; logind features are off");
            return;
        };
        let mut logind = Logind {
            connection: connection.clone(),
            session_path: session_path.clone(),
            sleep_lock: None,
            _key_lock: None,
            idle_hint: None,
        };
        logind.sleep_lock = logind.inhibit("sleep", "Lock the screen before suspending", "delay");
        logind._key_lock = logind.inhibit(HANDLED_KEYS, "Lunox handles the power and sleep keys", "block");

        let (sender, receiver) = channel::channel();
        let inserted = self.handle.insert_source(receiver, |event, _, state| {
            if let Event::Msg(event) = event {
                state.on_logind_event(event);
            }
        });
        if let Err(error) = inserted {
            tracing::warn!(error = %error.error, "could not watch logind signals");
            return;
        }
        subscribe(connection, session_path, sender);
        tracing::info!("connected to logind");
        self.logind = Some(logind);
    }

    fn on_logind_event(&mut self, event: LogindEvent) {
        match event {
            LogindEvent::PrepareForSleep(true) => {
                tracing::info!("system is going to sleep; locking the screen first");
                self.lock_session();
                self.release_sleep_lock_once_locked();
            }
            LogindEvent::PrepareForSleep(false) => {
                tracing::info!("system woke up");
                if let Some(logind) = self.logind.as_mut()
                    && logind.sleep_lock.is_none()
                {
                    logind.sleep_lock = logind.inhibit("sleep", "Lock the screen before suspending", "delay");
                }
                self.note_user_activity();
            }
            LogindEvent::Lock => self.lock_session(),
            LogindEvent::Unlock => tracing::info!("logind asked to unlock; the lock screen decides"),
        }
    }

    fn release_sleep_lock_once_locked(&mut self) {
        let started = std::time::Instant::now();
        let inserted = self.handle.insert_source(Timer::immediate(), move |_, _, state| {
            if state.is_locked() || started.elapsed() >= LOCK_BEFORE_SLEEP_TIMEOUT {
                if let Some(logind) = state.logind.as_mut() {
                    logind.sleep_lock = None;
                }
                TimeoutAction::Drop
            } else {
                TimeoutAction::ToDuration(Duration::from_millis(50))
            }
        });
        if let Err(error) = inserted {
            tracing::warn!(error = %error.error, "could not wait for the lock screen; suspending now");
            if let Some(logind) = self.logind.as_mut() {
                logind.sleep_lock = None;
            }
        }
    }

    pub(crate) fn set_idle_hint(&mut self, idle: bool) {
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        if logind.idle_hint == Some(idle) {
            return;
        }
        logind.idle_hint = Some(idle);
        let path = logind.session_path.clone();
        if let Err(error) = logind.call(&path, SESSION, "SetIdleHint", (idle,).to_variant()) {
            tracing::debug!(%error, "logind did not take the idle hint");
        }
    }

    pub(crate) fn power_action(&mut self, action: PowerAction) {
        let method = match action {
            PowerAction::Nothing => return,
            PowerAction::Suspend => "Suspend",
            PowerAction::Hibernate => "Hibernate",
            PowerAction::PowerOff => "PowerOff",
        };
        let Some(logind) = self.logind.as_ref() else {
            tracing::warn!(method, "logind is not available");
            return;
        };
        if let Err(error) = logind.call(MANAGER_PATH, MANAGER, method, (true,).to_variant()) {
            tracing::warn!(%error, method, "logind refused the power action");
        }
    }

    pub(crate) fn adjust_brightness(&mut self, delta_percent: i64) -> bool {
        let Some(logind) = self.logind.as_ref() else {
            return false;
        };
        let Some((name, current, max)) = backlight_device() else {
            return false;
        };
        let value = next_brightness(current, max, delta_percent);
        let path = logind.session_path.clone();
        match logind.call(&path, SESSION, "SetBrightness", ("backlight", name.as_str(), value).to_variant()) {
            Ok(_) => true,
            Err(error) => {
                tracing::debug!(%error, "logind could not set the brightness");
                false
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/logind.rs"]
mod tests;
