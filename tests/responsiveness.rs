use super::{HangChoice, PING_TIMEOUT, WAIT_SNOOZE, hang_choice, should_ask_again, stopped_answering};
use std::time::{Duration, Instant};

#[test]
fn an_app_counts_as_not_responding_after_five_seconds_without_an_answer() {
    let sent = Instant::now();
    assert!(!stopped_answering(sent, sent + Duration::from_secs(4)));
    assert!(stopped_answering(sent, sent + PING_TIMEOUT));
}

#[test]
fn choosing_wait_keeps_the_dialog_away_for_a_while_before_asking_again() {
    let now = Instant::now();
    assert!(should_ask_again(None, now));
    let snoozed = Some(now + WAIT_SNOOZE);
    assert!(!should_ask_again(snoozed, now + Duration::from_secs(3)));
    assert!(should_ask_again(snoozed, now + WAIT_SNOOZE));
}

#[test]
fn the_painter_answers_wait_or_force_quit_and_nothing_else_kills_an_app() {
    assert_eq!(hang_choice("wait"), Some(HangChoice::Wait));
    assert_eq!(hang_choice("force-quit"), Some(HangChoice::ForceQuit));
    assert_eq!(hang_choice("toggle-maximize"), None);
    assert_eq!(hang_choice("none"), None);
}
