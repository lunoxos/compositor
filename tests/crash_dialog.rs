use super::{COUNTDOWN_SECONDS, CrashDialog, LOG_OUT_AFTER_CRASHES, TEXT_HEIGHT, TEXT_WIDTH, screen_text, text_rect};
use smithay::utils::{Logical, Point, Rectangle, Size};
use std::path::PathBuf;

fn screen() -> Rectangle<i32, Logical> {
    Rectangle::new(Point::from((1280, 0)), Size::from((1920, 1080)))
}

#[test]
fn the_crash_text_sits_in_the_middle_of_each_screen() {
    let rect = text_rect(screen());
    assert_eq!(rect.size, Size::from((TEXT_WIDTH, TEXT_HEIGHT)));
    assert_eq!(rect.loc.x + rect.size.w / 2, 1280 + 960);
    assert_eq!(rect.loc.y + rect.size.h / 2, 540);
}

#[test]
fn on_a_tiny_screen_the_crash_text_never_spills_off_the_edges() {
    let small = Rectangle::new(Point::from((0, 0)), Size::from((640, 200)));
    let rect = text_rect(small);
    assert_eq!(rect, small);
}

#[test]
fn the_crash_screen_says_how_many_restarts_failed_and_counts_down_to_a_restart() {
    let text = screen_text(3, 10, false, None);
    assert!(text.starts_with("Lunox experienced a critical error, and cannot recover."));
    assert!(text.contains("Desktop tried to restart 3 times unsuccessfully."));
    assert!(text.contains("[ S ] Save crash logs to your home folder"));
    assert!(text.contains("[ Enter ] Restart the desktop one more time. (10s)"));
    assert!(text.contains("[ L ] Log out.\n"));
    assert!(!text.contains("Saved to"));
}

#[test]
fn after_five_crashes_the_countdown_leads_to_logging_out_instead() {
    let text = screen_text(5, 4, true, None);
    assert!(text.contains("[ Enter ] Restart the desktop one more time.\n"));
    assert!(text.contains("[ L ] Log out. (4s)"));
}

#[test]
fn the_countdown_runs_out_after_ten_seconds_and_five_crashes_mean_log_out() {
    let mut dialog = CrashDialog::new(3, None);
    assert!(!dialog.log_out);
    for _ in 0..COUNTDOWN_SECONDS - 1 {
        assert!(!dialog.tick());
    }
    assert!(dialog.tick());
    assert!(CrashDialog::new(LOG_OUT_AFTER_CRASHES, None).log_out);
}

#[test]
fn after_saving_the_crash_screen_shows_where_the_report_went() {
    let saved = Ok(PathBuf::from("/home/test/lunox-crash-20261212-194200.txt"));
    let text = screen_text(3, 7, false, Some(&saved));
    assert!(text.contains("Saved to /home/test/lunox-crash-20261212-194200.txt"));
    let failed = Err("Permission denied".to_string());
    assert!(screen_text(3, 7, false, Some(&failed)).contains("Could not save: Permission denied"));
}
