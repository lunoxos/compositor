use super::{is_internal_panel, transform_for};
use smithay::utils::Transform;

#[test]
fn accelerometer_orientations_turn_into_output_transforms() {
    assert_eq!(transform_for("normal"), Some(Transform::Normal));
    assert_eq!(transform_for("bottom-up"), Some(Transform::_180));
    assert_eq!(transform_for("left-up"), Some(Transform::_90));
    assert_eq!(transform_for("right-up"), Some(Transform::_270));
    assert_eq!(transform_for("undefined"), None);
}

#[test]
fn only_built_in_screens_rotate() {
    assert!(is_internal_panel("eDP-1"));
    assert!(is_internal_panel("LVDS-1"));
    assert!(is_internal_panel("DSI-1"));
    assert!(!is_internal_panel("HDMI-A-1"));
    assert!(!is_internal_panel("DP-2"));
}
