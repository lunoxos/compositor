use super::{apply_configure_request, resize_edge_from_x11};
use crate::core::window::{grabs::resize_grab::ResizeEdge, kind::x11_configure_target};
use smithay::{utils::Rectangle, xwayland::xwm::ResizeEdge as X11ResizeEdge};

#[test]
fn x11_app_asking_for_a_new_size_keeps_its_position() {
    let current = Rectangle::new((100, 200).into(), (800, 600).into());
    assert_eq!(
        apply_configure_request(current, None, None, Some(1024), Some(768)),
        Rectangle::new((100, 200).into(), (1024, 768).into())
    );
}

#[test]
fn x11_app_restoring_its_saved_position_is_honoured() {
    let current = Rectangle::new((0, 0).into(), (800, 600).into());
    assert_eq!(
        apply_configure_request(current, Some(300), Some(-20), None, None),
        Rectangle::new((300, -20).into(), (800, 600).into())
    );
}

#[test]
fn x11_app_requesting_a_zero_size_window_still_gets_a_visible_pixel() {
    let current = Rectangle::new((10, 10).into(), (800, 600).into());
    assert_eq!(
        apply_configure_request(current, None, None, Some(0), Some(0)).size,
        (1, 1).into()
    );
}

#[test]
fn every_x11_resize_handle_maps_to_the_same_edge_as_wayland() {
    let cases = [
        (X11ResizeEdge::Top, ResizeEdge::TOP),
        (X11ResizeEdge::Bottom, ResizeEdge::BOTTOM),
        (X11ResizeEdge::Left, ResizeEdge::LEFT),
        (X11ResizeEdge::Right, ResizeEdge::RIGHT),
        (X11ResizeEdge::TopLeft, ResizeEdge::TOP_LEFT),
        (X11ResizeEdge::TopRight, ResizeEdge::TOP_RIGHT),
        (X11ResizeEdge::BottomLeft, ResizeEdge::BOTTOM_LEFT),
        (X11ResizeEdge::BottomRight, ResizeEdge::BOTTOM_RIGHT),
    ];
    for (x11, wayland) in cases {
        assert_eq!(resize_edge_from_x11(x11), wayland, "{x11:?}");
    }
}

#[test]
fn x11_menus_open_under_the_window_after_it_was_moved() {
    let told_app = Rectangle::new((0, 0).into(), (640, 480).into());
    assert_eq!(
        x11_configure_target((250, 120).into(), told_app),
        Some(Rectangle::new((250, 120).into(), (640, 480).into()))
    );
}

#[test]
fn x11_window_that_did_not_move_is_not_flooded_with_configure_events() {
    let told_app = Rectangle::new((250, 120).into(), (640, 480).into());
    assert_eq!(x11_configure_target((250, 120).into(), told_app), None);
}

#[test]
fn x11_windows_get_a_lunox_titlebar_unless_they_draw_their_own_or_are_not_real_windows() {
    use crate::core::window::x11_wants_server_side;
    use smithay::xwayland::xwm::WmWindowType;
    assert!(x11_wants_server_side(false, false, None));
    assert!(x11_wants_server_side(false, false, Some(WmWindowType::Normal)));
    assert!(x11_wants_server_side(false, false, Some(WmWindowType::Dialog)));
    assert!(!x11_wants_server_side(false, true, Some(WmWindowType::Normal)));
    assert!(!x11_wants_server_side(true, false, None));
    assert!(!x11_wants_server_side(false, false, Some(WmWindowType::Splash)));
    assert!(!x11_wants_server_side(false, false, Some(WmWindowType::Dock)));
}
