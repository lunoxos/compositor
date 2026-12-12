use super::{TitlebarAction, is_double_click, titlebar_action};
use smithay::utils::Point;
use std::time::{Duration, Instant};

#[test]
fn gnome_titlebar_actions_map_to_what_lunox_can_do() {
    assert_eq!(titlebar_action("toggle-maximize"), TitlebarAction::ToggleMaximize);
    assert_eq!(titlebar_action("toggle-maximize-vertically"), TitlebarAction::ToggleMaximize);
    assert_eq!(titlebar_action("minimize"), TitlebarAction::Minimize);
    assert_eq!(titlebar_action("menu"), TitlebarAction::Menu);
    assert_eq!(titlebar_action("none"), TitlebarAction::Nothing);
    assert_eq!(titlebar_action("toggle-shade"), TitlebarAction::Nothing);
}

#[test]
fn two_quick_clicks_in_the_same_spot_are_a_double_click() {
    let start = Instant::now();
    let spot = Point::from((100.0, 20.0));
    let interval = Duration::from_millis(400);
    assert!(is_double_click((start, spot), start + Duration::from_millis(250), Point::from((103.0, 22.0)), interval));
    assert!(!is_double_click((start, spot), start + Duration::from_millis(450), spot, interval));
    assert!(!is_double_click((start, spot), start + Duration::from_millis(100), Point::from((120.0, 20.0)), interval));
}
