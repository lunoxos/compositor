use smithay::reexports::wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type;

use super::hdmi_content_type;

#[test]
fn fullscreen_content_types_map_to_the_hdmi_modes_tvs_know() {
    assert_eq!(hdmi_content_type(Type::Game), "Game");
    assert_eq!(hdmi_content_type(Type::Video), "Cinema");
    assert_eq!(hdmi_content_type(Type::Photo), "Photo");
    assert_eq!(hdmi_content_type(Type::None), "No Data");
}
