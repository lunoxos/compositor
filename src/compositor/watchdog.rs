use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use smithay::reexports::{
    calloop::{
        LoopHandle,
        timer::{TimeoutAction, Timer},
    },
    rustix::process::{Signal, getpid, kill_process},
};

use crate::compositor::{Lucompositor, systemd};

const HEARTBEAT: Duration = Duration::from_secs(1);
const DEFAULT_STALL_LIMIT: Duration = Duration::from_secs(10);
const REPORTED_BLOCK: Duration = Duration::from_secs(1);
const ABORT_GRACE: Duration = Duration::from_secs(2);

pub fn blocked_for(previous_heartbeat: Duration, now: Duration) -> Option<Duration> {
    let late = now.saturating_sub(previous_heartbeat).saturating_sub(HEARTBEAT);
    (late >= REPORTED_BLOCK).then_some(late)
}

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
    let limit = stall_limit(std::env::var("LUNOX_STALL_SECONDS").ok().as_deref());
    let started = Instant::now();
    let heartbeat = Arc::new(AtomicU64::new(0));
    let beat = heartbeat.clone();
    let mut previous = Duration::ZERO;
    handle
        .insert_source(Timer::from_duration(HEARTBEAT), move |_, _, _| {
            let now = started.elapsed();
            if let Some(late) = blocked_for(previous, now) {
                tracing::warn!(milliseconds = late.as_millis() as u64, "the event loop was blocked");
            }
            previous = now;
            beat.store(now.as_millis() as u64, Ordering::Relaxed);
            systemd::notify("WATCHDOG=1");
            TimeoutAction::ToDuration(HEARTBEAT)
        })
        .map_err(|error| io::Error::other(error.error.to_string()))?;
    let Some(limit) = limit else {
        return Ok(());
    };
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
                    let _ = kill_process(getpid(), Signal::ABORT);
                    std::thread::sleep(ABORT_GRACE);
                    std::process::abort();
                }
            }
        })
        .map(|_| ())
}

#[cfg(test)]
#[path = "../../tests/watchdog.rs"]
mod tests;
