use super::serial_follows_any;
use smithay::utils::Serial;

#[test]
fn an_app_clicked_by_the_user_may_hand_focus_to_the_window_it_opens() {
    let click = Serial::from(100);
    assert!(serial_follows_any(Serial::from(100), &[None, Some(click), None]));
    assert!(serial_follows_any(Serial::from(105), &[Some(click)]));
}

#[test]
fn a_background_app_cannot_steal_focus_with_a_stale_input_serial() {
    let latest_keyboard_focus = Serial::from(200);
    assert!(!serial_follows_any(Serial::from(150), &[Some(latest_keyboard_focus)]));
}

#[test]
fn focus_stealing_is_refused_when_the_user_has_not_interacted_yet() {
    assert!(!serial_follows_any(Serial::from(1), &[None, None, None]));
}

#[test]
fn any_recent_keyboard_pointer_or_touch_input_counts_as_user_intent() {
    let keyboard = Some(Serial::from(500));
    let pointer = Some(Serial::from(10));
    let touch = Some(Serial::from(900));
    assert!(serial_follows_any(Serial::from(20), &[keyboard, pointer, touch]));
}

#[test]
fn serials_keep_working_after_the_counter_wraps_around() {
    let before_wrap = Serial::from(u32::MAX - 5);
    assert!(serial_follows_any(Serial::from(3), &[Some(before_wrap)]));
}
