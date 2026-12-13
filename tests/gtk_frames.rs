use super::{
    FrameRequest, GtkFrames, HelperMessage, encode_close, encode_hang, encode_menu, encode_render, should_give_up,
    take_message,
};
use crate::core::settings::TitlebarButton;
use smithay::utils::{Point, Rectangle, Size};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

fn request() -> FrameRequest {
    FrameRequest {
        width: 804,
        scale: 2,
        active: true,
        maximized: false,
        tiled: false,
        hovered: Some(TitlebarButton::Close),
        pressed: None,
        title: "Files — Home".into(),
    }
}

#[test]
fn a_titlebar_request_tells_the_painter_size_scale_state_hover_and_title() {
    let message = encode_render(7, &request());
    let title = "Files — Home";
    let expected = format!("RENDER 7 804 2 1 close none {}\n{title}", title.len());
    assert_eq!(message, expected.into_bytes());
}

#[test]
fn a_title_with_a_newline_cannot_break_the_request_framing() {
    let mut sneaky = request();
    sneaky.title = "line one\nRENDER 1 1 1 0 none none 0".into();
    sneaky.hovered = None;
    sneaky.maximized = true;
    sneaky.tiled = true;
    let message = encode_render(3, &sneaky);
    assert_eq!(message.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert!(message.starts_with(b"RENDER 3 804 2 7 none none "));
}

#[test]
fn a_painted_titlebar_comes_back_with_its_pixels_and_gtk_button_positions() {
    let mut buffer = b"FRAME 7 2 1 47 8 close 760 8 30 30 minimize 690 8 30 30\n".to_vec();
    buffer.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(
        take_message(&mut buffer),
        Ok(Some(HelperMessage::Frame {
            id: 7,
            width_px: 2,
            height_px: 1,
            logical_height: 47,
            buttons: vec![
                (TitlebarButton::Close, Rectangle::new(Point::from((760, 8)), Size::from((30, 30)))),
                (TitlebarButton::Minimize, Rectangle::new(Point::from((690, 8)), Size::from((30, 30)))),
            ],
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
        }))
    );
    assert!(buffer.is_empty());
}

#[test]
fn a_titlebar_picture_split_across_reads_waits_for_all_its_pixels() {
    let mut buffer = b"FRAME 1 1 1 47 4\n\x01\x02".to_vec();
    assert_eq!(take_message(&mut buffer), Ok(None));
    buffer.extend_from_slice(&[3, 4]);
    assert!(matches!(take_message(&mut buffer), Ok(Some(HelperMessage::Frame { id: 1, .. }))));
}

#[test]
fn a_theme_change_notice_is_understood() {
    let mut buffer = b"THEME\nTHEME\n".to_vec();
    assert_eq!(take_message(&mut buffer), Ok(Some(HelperMessage::ThemeChanged)));
    assert_eq!(take_message(&mut buffer), Ok(Some(HelperMessage::ThemeChanged)));
    assert_eq!(take_message(&mut buffer), Ok(None));
}

#[test]
fn a_misbehaving_painter_is_cut_off_instead_of_corrupting_titlebars() {
    assert!(take_message(&mut b"HELLO\n".to_vec()).is_err());
    assert!(take_message(&mut b"FRAME 1 2 2 47 5\n".to_vec()).is_err());
    assert!(take_message(&mut b"FRAME 1 0 2 47 0\n".to_vec()).is_err());
    assert!(take_message(&mut b"FRAME 1 1 1 47 4 help 0 0 1 1\n".to_vec()).is_err());
    assert!(take_message(&mut b"FRAME 1 1 1 47 4 close 0 0\n".to_vec()).is_err());
    assert!(take_message(&mut b"FRAME 1 100000 100000 47 40000000000\n".to_vec()).is_err());
    assert!(take_message(&mut vec![b'x'; 600]).is_err());
}

#[test]
fn the_painter_is_restarted_after_a_crash_but_not_when_it_keeps_crashing() {
    let start = Instant::now();
    let mut crashes = VecDeque::new();
    assert!(!should_give_up(&mut crashes, start));
    assert!(!should_give_up(&mut crashes, start + Duration::from_secs(10)));
    assert!(should_give_up(&mut crashes, start + Duration::from_secs(20)));
}

#[test]
fn occasional_crashes_far_apart_never_add_up_to_giving_up() {
    let start = Instant::now();
    let mut crashes = VecDeque::new();
    for minute in 0..10 {
        assert!(!should_give_up(&mut crashes, start + Duration::from_secs(minute * 61)));
    }
}

#[test]
fn a_late_titlebar_picture_is_kept_for_the_focus_state_it_was_painted_for() {
    let mut frames = GtkFrames::default();
    let focused = request();
    let unfocused = FrameRequest {
        active: false,
        ..request()
    };

    let now = Instant::now();
    assert!(frames.needs_render(1, &unfocused, now));
    let first = frames.sent(1, unfocused.clone(), now);
    assert!(!frames.needs_render(1, &unfocused, now));
    let second = frames.sent(1, focused.clone(), now);

    assert_eq!(frames.answered(first), Some((1, unfocused)));
    assert_eq!(frames.answered(second), Some((1, focused)));
    assert_eq!(frames.answered(second), None);
}

#[test]
fn while_a_titlebar_is_being_painted_newer_states_wait_and_only_the_latest_is_painted_next() {
    let mut frames = GtkFrames::default();
    let hovered_nothing = FrameRequest {
        hovered: None,
        ..request()
    };
    let hovered_maximize = FrameRequest {
        hovered: Some(TitlebarButton::Maximize),
        ..request()
    };
    let now = Instant::now();

    let first = frames.sent(1, request(), now);
    assert!(!frames.needs_render(1, &hovered_nothing, now));
    assert!(!frames.needs_render(1, &hovered_maximize, now));
    assert!(frames.needs_render(2, &hovered_nothing, now));

    frames.answered(first);
    assert!(frames.needs_render(1, &hovered_maximize, now));
}

#[test]
fn a_titlebar_the_painter_never_answers_does_not_block_the_window_for_good() {
    let mut frames = GtkFrames::default();
    let hovered = FrameRequest {
        hovered: Some(TitlebarButton::Minimize),
        ..request()
    };
    let now = Instant::now();
    frames.sent(1, request(), now);
    assert!(!frames.needs_render(1, &hovered, now));
    assert!(frames.needs_render(1, &hovered, now + Duration::from_secs(1)));
    assert!(!frames.needs_render(1, &request(), now + Duration::from_secs(1)));
}

#[test]
fn a_painted_window_shadow_comes_back_with_how_far_it_reaches() {
    let mut buffer = b"SHADOW 4 1 1 10 6 10 14 48 4\n".to_vec();
    buffer.extend_from_slice(&[9, 9, 9, 9]);
    assert_eq!(
        take_message(&mut buffer),
        Ok(Some(HelperMessage::Shadow {
            id: 4,
            width_px: 1,
            height_px: 1,
            shape: crate::frames::gtk_shadow::ShadowShape {
                insets: [10, 6, 10, 14],
                corner: 48,
            },
            pixels: vec![9, 9, 9, 9],
        }))
    );
    assert!(take_message(&mut b"SHADOW 4 1 1 10 6 10 14 0 4\n".to_vec()).is_err());
    assert!(take_message(&mut b"SHADOW 4 1 1 -3 6 10 14 48 4\n".to_vec()).is_err());
}

#[test]
fn a_held_down_titlebar_button_is_painted_pressed() {
    let held = FrameRequest {
        hovered: None,
        pressed: Some(TitlebarButton::Maximize),
        ..request()
    };
    assert!(encode_render(2, &held).starts_with(b"RENDER 2 804 2 1 none maximize "));
}

#[test]
fn a_window_menu_request_says_where_to_open_on_which_screen_and_whether_maximized() {
    assert_eq!(encode_menu(9, 640, 47, true, false, "QEMU Monitor"), b"MENU 9 640 47 2 12\nQEMU Monitor".to_vec());
    assert_eq!(encode_menu(1, -20, 70000, false, false, "a\nb"), b"MENU 1 0 65535 0 2\nab".to_vec());
    assert_eq!(encode_menu(3, 10, 10, false, true, "M"), b"MENU 3 10 10 8 1\nM".to_vec());
}

#[test]
fn the_painter_answers_with_the_chosen_menu_entry() {
    let mut buffer = b"ACTION 9 toggle-maximize\nACTION 10 none\n".to_vec();
    assert_eq!(
        take_message(&mut buffer),
        Ok(Some(HelperMessage::Action { id: 9, action: "toggle-maximize".into() }))
    );
    assert_eq!(
        take_message(&mut buffer),
        Ok(Some(HelperMessage::Action { id: 10, action: "none".into() }))
    );
    assert!(take_message(&mut b"ACTION 1 rm;-rf\n".to_vec()).is_err());
}

#[test]
fn the_not_responding_dialog_is_opened_with_the_app_name_and_closed_by_id() {
    assert_eq!(encode_hang(7, "Files"), b"HANG 7 5\nFiles".to_vec());
    assert_eq!(encode_hang(8, "a\nb"), b"HANG 8 2\nab".to_vec());
    assert_eq!(encode_close(7), b"CLOSE 7\n".to_vec());
}
