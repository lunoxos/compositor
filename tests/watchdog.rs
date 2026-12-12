use super::{stall_limit, stalled};
use std::time::Duration;

#[test]
fn a_busy_but_healthy_compositor_is_not_mistaken_for_a_frozen_one() {
    let limit = Duration::from_secs(10);
    assert!(!stalled(Duration::from_secs(30), Duration::from_secs(29), limit));
    assert!(!stalled(Duration::from_secs(30), Duration::from_secs(20), limit));
}

#[test]
fn a_compositor_stuck_longer_than_the_limit_is_detected() {
    let limit = Duration::from_secs(10);
    assert!(stalled(Duration::from_millis(30_001), Duration::from_secs(20), limit));
}

#[test]
fn the_stall_limit_can_be_tuned_or_switched_off() {
    assert_eq!(stall_limit(None), Some(Duration::from_secs(10)));
    assert_eq!(stall_limit(Some("30")), Some(Duration::from_secs(30)));
    assert_eq!(stall_limit(Some("0")), None);
    assert_eq!(stall_limit(Some("soon")), Some(Duration::from_secs(10)));
}
