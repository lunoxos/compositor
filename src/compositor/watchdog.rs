use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use smithay::reexports::calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};

use crate::compositor::Lucompositor;

const HEARTBEAT: Duration = Duration::from_secs(1);
const DEFAULT_STALL_LIMIT: Duration = Duration::from_secs(10);

pub fn stalled(now: Duration, last_heartbeat: Duration, limit: Duration) -> bool {
    now.saturating_sub(last_heartbeat) > limit
}

pub fn stall_limit(setting: Option<&str>) -> Option<Duration> {
    match setting.map(str::trim) {
        None | Some("") => Some(DEFAULT_STALL_LIMIT),
        Some(value) => match value.parse::<u64>() {
            Ok(0) => None,
            Ok(seconds) => Some(Duration::from_secs(seconds)),
            Err(_) => Some(DEFAULT_STALL_LIMIT),
        },
    }
}

pub fn start(handle: &LoopHandle<'static, Lucompositor>) -> io::Result<()> {
    let Some(limit) = stall_limit(std::env::var("LUNOX_STALL_SECONDS").ok().as_deref()) else {
        return Ok(());
    };
    let started = Instant::now();
    let heartbeat = Arc::new(AtomicU64::new(0));
    let beat = heartbeat.clone();
    handle
        .insert_source(Timer::from_duration(HEARTBEAT), move |_, _, _| {
            beat.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
            TimeoutAction::ToDuration(HEARTBEAT)
        })
        .map_err(|error| io::Error::other(error.error.to_string()))?;
    std::thread::Builder::new()
        .name("lunox-watchdog".into())
        .spawn(move || {
            loop {
                std::thread::sleep(HEARTBEAT);
                let last = Duration::from_millis(heartbeat.load(Ordering::Relaxed));
                if stalled(started.elapsed(), last, limit) {
                    tracing::error!(
                        seconds = limit.as_secs(),
                        "the event loop has been stuck; aborting so the core dump shows where"
                    );
                    std::process::abort();
                }
            }
        })
        .map(|_| ())
}

#[cfg(test)]
#[path = "../../tests/watchdog.rs"]
mod tests;
