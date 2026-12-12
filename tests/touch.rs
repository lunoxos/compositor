use super::touchscreen_output_name;

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn a_laptop_touchscreen_maps_to_the_built_in_panel_even_with_a_monitor_plugged_in() {
    assert_eq!(touchscreen_output_name(&names(&["HDMI-A-1", "eDP-1"])), Some("eDP-1"));
    assert_eq!(touchscreen_output_name(&names(&["DP-2", "DSI-1"])), Some("DSI-1"));
}

#[test]
fn a_touch_monitor_without_a_built_in_panel_maps_to_the_first_screen() {
    assert_eq!(touchscreen_output_name(&names(&["DP-1", "HDMI-A-1"])), Some("DP-1"));
    assert_eq!(touchscreen_output_name(&[]), None);
}
