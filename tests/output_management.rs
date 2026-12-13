use super::{HeadChanges, ModeChoice, match_custom_mode, plan_output, transform_from_wayland};
use smithay::{
    output::Mode,
    reexports::wayland_server::protocol::wl_output::Transform as WlTransform,
    utils::{Point, Transform},
};

fn mode(width: i32, height: i32, refresh: i32) -> Mode {
    Mode {
        size: (width, height).into(),
        refresh,
    }
}

#[test]
fn a_custom_mode_picks_the_closest_refresh_rate_the_monitor_really_offers() {
    let modes = [mode(1920, 1080, 60_000), mode(1920, 1080, 59_940), mode(1280, 720, 60_000)];
    assert_eq!(match_custom_mode(&modes, 1920, 1080, 59_950), Some(mode(1920, 1080, 59_940)));
    assert_eq!(match_custom_mode(&modes, 1920, 1080, 0), Some(mode(1920, 1080, 60_000)));
    assert_eq!(match_custom_mode(&modes, 1920, 1080, 75_000), None);
    assert_eq!(match_custom_mode(&modes, 2560, 1440, 60_000), None);
}

#[test]
fn a_configuration_keeps_only_what_the_tool_asked_to_change() {
    let modes = [mode(1920, 1080, 60_000), mode(1280, 720, 60_000)];
    let changes = HeadChanges {
        mode: Some(ModeChoice::Listed(mode(1280, 720, 60_000))),
        position: Some(Point::from((1920, 0))),
        transform: Some(Transform::_90),
        scale: Some(1.5),
    };
    let planned = plan_output(&modes, true, changes).unwrap();
    assert_eq!(planned.mode, Some(mode(1280, 720, 60_000)));
    assert_eq!(planned.position, Some(Point::from((1920, 0))));
    assert_eq!(planned.transform, Some(Transform::_90));
    assert_eq!(planned.scale, Some(1.5));
    let untouched = plan_output(&modes, true, HeadChanges::default()).unwrap();
    assert_eq!((untouched.mode, untouched.position, untouched.transform, untouched.scale), (None, None, None, None));
}

#[test]
fn impossible_requests_fail_instead_of_half_applying() {
    let modes = [mode(1920, 1080, 60_000)];
    let unknown_mode = HeadChanges {
        mode: Some(ModeChoice::Listed(mode(800, 600, 60_000))),
        ..HeadChanges::default()
    };
    assert!(plan_output(&modes, true, unknown_mode).is_err());
    let huge_scale = HeadChanges {
        scale: Some(8.0),
        ..HeadChanges::default()
    };
    assert!(plan_output(&modes, true, huge_scale).is_err());
}

#[test]
fn every_wayland_rotation_maps_to_the_same_rotation() {
    assert_eq!(transform_from_wayland(WlTransform::Normal), Some(Transform::Normal));
    assert_eq!(transform_from_wayland(WlTransform::_270), Some(Transform::_270));
    assert_eq!(transform_from_wayland(WlTransform::Flipped90), Some(Transform::Flipped90));
}

#[test]
fn a_monitor_turned_off_ignores_every_other_change_asked_for_it() {
    let modes = [mode(1920, 1080, 60_000)];
    let changes = HeadChanges {
        scale: Some(2.0),
        ..HeadChanges::default()
    };
    let planned = plan_output(&modes, false, changes).unwrap();
    assert!(!planned.enabled);
    assert_eq!(planned.scale, None);
}
