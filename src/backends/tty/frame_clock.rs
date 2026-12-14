use std::{collections::VecDeque, time::Duration};

pub const RENDER_SAMPLES: usize = 16;
pub const RENDER_MARGIN: Duration = Duration::from_millis(2);
pub const MIN_RENDER_BUDGET: Duration = Duration::from_millis(4);
pub const MIN_DEFERRAL: Duration = Duration::from_millis(1);

pub fn record_render_time(samples: &mut VecDeque<Duration>, took: Duration) {
    if samples.len() == RENDER_SAMPLES {
        samples.pop_front();
    }
    samples.push_back(took);
}

pub fn render_budget(samples: &VecDeque<Duration>, refresh: Duration) -> Duration {
    let Some(slowest) = samples.iter().max().copied() else {
        return refresh;
    };
    (slowest * 2 + RENDER_MARGIN).max(MIN_RENDER_BUDGET).min(refresh)
}

pub fn missed_vblank(expected: Duration, presented_at: Duration, refresh: Duration) -> bool {
    presented_at > expected + refresh / 2
}

pub fn frame_timing_enabled(value: Option<&str>) -> bool {
    value != Some("0")
}

pub fn render_delay(now: Duration, presented_at: Duration, refresh: Duration, budget: Duration) -> Duration {
    (presented_at + refresh).saturating_sub(budget).saturating_sub(now)
}

#[cfg(test)]
#[path = "../../../tests/frame_clock.rs"]
mod tests;
