use super::{confined_motion_allowed, resize_cursor_icon};
use crate::compositor::{
    ClientState, Lucompositor,
    test_support::{ClientDecorationMode, TestClient, server_toplevel, virtual_output},
};
use crate::core::window::grabs::resize_grab::ResizeEdge;
use smithay::{
    backend::input::InputTime,
    input::pointer::{CursorIcon, CursorImageStatus},
    utils::{Logical, Point},
    wayland::compositor::{RectangleKind, RegionAttributes},
};

fn move_pointer_to(state: &mut Lucompositor, target: Point<f64, Logical>) {
    let current = state.seat.get_pointer().unwrap().current_location();
    let delta = target - current;
    state.pointer_moved(delta, delta, target, InputTime::now());
}

#[test]
fn every_border_and_corner_shows_the_matching_resize_arrow() {
    let cases = [
        (ResizeEdge::TOP, CursorIcon::NResize),
        (ResizeEdge::BOTTOM, CursorIcon::SResize),
        (ResizeEdge::LEFT, CursorIcon::WResize),
        (ResizeEdge::RIGHT, CursorIcon::EResize),
        (ResizeEdge::TOP_LEFT, CursorIcon::NwResize),
        (ResizeEdge::TOP_RIGHT, CursorIcon::NeResize),
        (ResizeEdge::BOTTOM_LEFT, CursorIcon::SwResize),
        (ResizeEdge::BOTTOM_RIGHT, CursorIcon::SeResize),
    ];
    for (edges, icon) in cases {
        assert_eq!(resize_cursor_icon(edges), icon, "{edges:?}");
    }
    assert_eq!(resize_cursor_icon(ResizeEdge::empty()), CursorIcon::Default);
}

#[test]
fn a_confined_pointer_cannot_leave_the_app_or_its_confine_region() {
    let mut region = RegionAttributes::default();
    region
        .rects
        .push((RectangleKind::Add, smithay::utils::Rectangle::new((10, 10).into(), (100, 100).into())));
    assert!(confined_motion_allowed(Some(&region), true, (50.0, 50.0).into()));
    assert!(!confined_motion_allowed(Some(&region), true, (5.0, 50.0).into()));
    assert!(!confined_motion_allowed(None, false, (50.0, 50.0).into()));
    assert!(confined_motion_allowed(None, true, (5000.0, 5000.0).into()));
}

#[test]
fn hovering_a_compositor_drawn_border_shows_a_resize_arrow_and_the_app_restores_its_own() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.attach_output(&virtual_output("eDP-1", 1920, 1080));
    let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let toplevel = client.create_toplevel(
        &mut event_loop,
        &mut state,
        Some(Some(ClientDecorationMode::ServerSide)),
    );
    client.attach_buffer(&mut event_loop, &mut state, &toplevel, 400, 300);

    let surface = server_toplevel(&state, &toplevel).wl_surface().clone();
    let window = state.window_for_surface(&surface).unwrap();
    let location = state.space.element_location(&window).unwrap().to_f64();
    let middle_y = location.y + 150.0;
    let border = (0..24)
        .map(|step| location.x - 12.0 + step as f64 * 0.5)
        .find(|x| state.resize_edge_window_at((*x, middle_y).into()).is_some())
        .expect("a resize border left of the window");

    move_pointer_to(&mut state, (border, middle_y).into());
    assert_eq!(state.cursor_status, CursorImageStatus::Named(CursorIcon::WResize));

    move_pointer_to(&mut state, (location.x + 200.0, middle_y).into());
    assert_eq!(state.cursor_status, CursorImageStatus::default_named());
}

#[test]
fn a_game_that_locks_the_pointer_keeps_the_cursor_still_but_still_gets_raw_motion() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.attach_output(&virtual_output("eDP-1", 1920, 1080));
    let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
    client.attach_buffer(&mut event_loop, &mut state, &toplevel, 400, 300);

    let surface = server_toplevel(&state, &toplevel).wl_surface().clone();
    let window = state.window_for_surface(&surface).unwrap();
    let inside = state.space.element_location(&window).unwrap().to_f64() + Point::from((100.0, 100.0));
    move_pointer_to(&mut state, inside);
    client.lock_pointer(&mut event_loop, &mut state, &toplevel);
    assert!(client.recorder.pointer_locked);

    let before = state.seat.get_pointer().unwrap().current_location();
    move_pointer_to(&mut state, before + Point::from((40.0, -25.0)));
    client.pump(&mut event_loop, &mut state);

    assert_eq!(state.seat.get_pointer().unwrap().current_location(), before);
    assert_eq!(client.recorder.relative_motions.last(), Some(&(40.0, -25.0)));
}

#[test]
fn games_vms_and_apps_can_find_the_pointer_and_cursor_protocols() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    for global in [
        "wp_cursor_shape_manager_v1",
        "zwp_pointer_constraints_v1",
        "zwp_relative_pointer_manager_v1",
    ] {
        assert!(client.has_global(global), "{global} missing");
    }
}

#[test]
fn a_titlebar_lying_over_another_window_is_grabbed_instead_of_the_window_below() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.attach_output(&virtual_output("eDP-1", 1920, 1080));
    let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let below = client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    client.attach_buffer(&mut event_loop, &mut state, &below, 600, 400);
    let above = client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    client.attach_buffer(&mut event_loop, &mut state, &above, 600, 400);

    let below_window = state
        .window_for_surface(server_toplevel(&state, &below).wl_surface())
        .unwrap();
    let above_window = state
        .window_for_surface(server_toplevel(&state, &above).wl_surface())
        .unwrap();
    state.space.map_element(below_window.clone(), (200, 300), false);
    state.space.map_element(above_window.clone(), (300, 500), true);

    let on_upper_titlebar = Point::from((400.0, 490.0));
    assert!(state.surface_under(on_upper_titlebar).is_none());
    assert_eq!(state.titlebar_window_at(on_upper_titlebar), Some(above_window));
}
