use super::shortcut_goes_to_app;

#[test]
fn an_inhibiting_app_gets_shortcuts_but_not_hardware_keys() {
    assert!(shortcut_goes_to_app(true, false));
    assert!(!shortcut_goes_to_app(true, true));
    assert!(!shortcut_goes_to_app(false, false));
}
