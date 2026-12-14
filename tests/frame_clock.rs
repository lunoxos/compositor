use std::{collections::VecDeque, time::Duration};

use super::{RENDER_SAMPLES, record_render_time, render_budget, render_delay};

const FRAME: Duration = Duration::from_micros(16_667);

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn without_measurements_the_whole_frame_is_the_budget() {
    assert_eq!(render_budget(&VecDeque::new(), FRAME), FRAME);
    assert_eq!(render_delay(ms(100), ms(100), FRAME, FRAME), Duration::ZERO);
}

#[test]
fn the_budget_is_twice_the_slowest_recent_render_plus_a_margin() {
    let samples: VecDeque<Duration> = [ms(1), ms(3), ms(2)].into_iter().collect();
    assert_eq!(render_budget(&samples, FRAME), ms(8));
    let fast: VecDeque<Duration> = [Duration::from_micros(300)].into_iter().collect();
    assert_eq!(render_budget(&fast, FRAME), ms(4));
    let slow: VecDeque<Duration> = [ms(12)].into_iter().collect();
    assert_eq!(render_budget(&slow, FRAME), FRAME);
}

#[test]
fn rendering_starts_one_budget_before_the_next_vblank() {
    assert_eq!(render_delay(ms(1000), ms(1000), FRAME, ms(4)), FRAME - ms(4));
    assert_eq!(render_delay(ms(1010), ms(1000), FRAME, ms(4)), FRAME - ms(14));
    assert_eq!(render_delay(ms(1020), ms(1000), FRAME, ms(4)), Duration::ZERO);
}

#[test]
fn only_the_latest_renders_are_remembered() {
    let mut samples = VecDeque::new();
    record_render_time(&mut samples, ms(50));
    for _ in 0..RENDER_SAMPLES {
        record_render_time(&mut samples, ms(1));
    }
    assert_eq!(samples.len(), RENDER_SAMPLES);
    assert_eq!(render_budget(&samples, FRAME), ms(4));
}

#[test]
fn a_frame_shown_a_vblank_late_counts_as_missed() {
    use super::missed_vblank;
    assert!(!missed_vblank(ms(1000), ms(1000), FRAME));
    assert!(!missed_vblank(ms(1000), ms(1002), FRAME));
    assert!(missed_vblank(ms(1000), ms(1000) + FRAME, FRAME));
}

#[test]
fn frame_timing_is_on_unless_switched_off() {
    use super::frame_timing_enabled;
    assert!(frame_timing_enabled(None));
    assert!(frame_timing_enabled(Some("1")));
    assert!(!frame_timing_enabled(Some("0")));
}
