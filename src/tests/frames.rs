use super::{RepaintOutcome, frame_clear_color, post_repaint};

#[test]
fn successful_repaint_sends_frame_callbacks_even_without_damage() {
    for outcome in [RepaintOutcome::Submitted, RepaintOutcome::NoDamage] {
        let mut callbacks_sent = false;
        post_repaint(outcome, || callbacks_sent = true);
        assert!(callbacks_sent, "callbacks not sent for {outcome:?}");
    }
}

#[test]
fn failed_repaint_does_not_send_frame_callbacks() {
    let mut callbacks_sent = false;
    post_repaint(RepaintOutcome::Failed, || callbacks_sent = true);
    assert!(!callbacks_sent);
}

#[test]
fn fullscreen_frames_clear_to_black() {
    let fallback = [0.1, 0.2, 0.3, 1.0];
    assert_eq!(frame_clear_color(true, fallback), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(frame_clear_color(false, fallback), fallback);
}
