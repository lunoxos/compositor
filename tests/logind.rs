use super::{PowerAction, choose_backlight, next_brightness, power_button_action};

#[test]
fn brightness_keys_step_five_percent_and_never_turn_the_screen_fully_black() {
    assert_eq!(next_brightness(500, 1000, 5), 550);
    assert_eq!(next_brightness(500, 1000, -5), 450);
    assert_eq!(next_brightness(30, 1000, -5), 1);
    assert_eq!(next_brightness(990, 1000, 5), 1000);
    assert_eq!(next_brightness(3, 7, 5), 4);
    assert_eq!(next_brightness(0, 0, 5), 0);
}

#[test]
fn the_laptop_panel_backlight_is_preferred_over_raw_controls() {
    let devices = vec![
        ("intel_backlight".to_string(), "raw".to_string()),
        ("acpi_video0".to_string(), "firmware".to_string()),
    ];
    assert_eq!(choose_backlight(&devices).as_deref(), Some("acpi_video0"));
    let raw_only = vec![("amdgpu_bl0".to_string(), "raw".to_string())];
    assert_eq!(choose_backlight(&raw_only).as_deref(), Some("amdgpu_bl0"));
    assert_eq!(choose_backlight(&[]), None);
}

#[test]
fn the_power_button_follows_the_gnome_setting_and_suspends_by_default() {
    assert_eq!(power_button_action(None), PowerAction::Suspend);
    assert_eq!(power_button_action(Some("suspend")), PowerAction::Suspend);
    assert_eq!(power_button_action(Some("interactive")), PowerAction::Suspend);
    assert_eq!(power_button_action(Some("hibernate")), PowerAction::Hibernate);
    assert_eq!(power_button_action(Some("nothing")), PowerAction::Nothing);
}
