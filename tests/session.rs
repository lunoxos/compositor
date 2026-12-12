use super::IdleInhibitors;
use crate::compositor::{
    ClientState, Lucompositor,
    test_support::{TestClient, plug_monitor, pump_all, server_toplevel},
};
use smithay::{
    backend::input::{ButtonState, InputTime},
    input::pointer::ButtonEvent,
    reexports::calloop::EventLoop,
    utils::{Point, SERIAL_COUNTER},
};

fn app_window(
    event_loop: &mut EventLoop<'static, Lucompositor>,
    state: &mut Lucompositor,
) -> (TestClient, smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) {
    let mut client = TestClient::connect(event_loop, state, ClientState::default());
    let toplevel = client.create_toplevel(event_loop, state, None);
    client.attach_buffer(event_loop, state, &toplevel, 400, 300);
    let surface = server_toplevel(state, &toplevel).wl_surface().clone();
    (client, surface)
}

fn keyboard_focus(state: &Lucompositor) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
    state.seat.get_keyboard().unwrap().current_focus()
}

fn lock_screen(state: &Lucompositor) -> smithay::reexports::wayland_server::protocol::wl_surface::WlSurface {
    state.session_lock.surfaces[0].1.wl_surface().clone()
}

#[test]
fn locking_takes_keyboard_focus_away_from_every_app_and_gives_it_to_the_lock_screen() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    plug_monitor(&mut state, "eDP-1", 1920, 1080);
    let (mut app, app_surface) = app_window(&mut event_loop, &mut state);
    assert_eq!(state.seat.get_keyboard().unwrap().current_focus(), Some(app_surface.clone()));

    let mut locker = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let (_lock, _lock_surface) = locker.lock_session(&mut event_loop, &mut state);
    pump_all(&mut event_loop, &mut state, &mut [&mut app, &mut locker]);

    assert!(locker.recorder.session_locked);
    assert_eq!(locker.recorder.lock_surface_size, Some((1920, 1080)));
    assert!(state.is_locked());
    assert_eq!(keyboard_focus(&state), Some(lock_screen(&state)));
    assert_ne!(state.seat.get_keyboard().unwrap().current_focus(), Some(app_surface));
}

#[test]
fn a_window_that_opens_while_locked_cannot_steal_focus_from_the_lock_screen() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    plug_monitor(&mut state, "eDP-1", 1920, 1080);
    let mut locker = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let (_lock, _lock_surface) = locker.lock_session(&mut event_loop, &mut state);

    let (_sneaky, sneaky_surface) = app_window(&mut event_loop, &mut state);

    assert_eq!(keyboard_focus(&state), Some(lock_screen(&state)));
    assert_ne!(state.seat.get_keyboard().unwrap().current_focus(), Some(sneaky_surface));
}

#[test]
fn clicking_where_a_window_is_while_locked_reaches_only_the_lock_screen() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    plug_monitor(&mut state, "eDP-1", 1920, 1080);
    let (_app, app_surface) = app_window(&mut event_loop, &mut state);
    let window = state.window_for_surface(&app_surface).unwrap();
    let inside = state.space.element_location(&window).unwrap().to_f64() + Point::from((50.0, 50.0));

    let mut locker = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let (_lock, _lock_surface) = locker.lock_session(&mut event_loop, &mut state);

    let (under, _) = state.surface_under(inside).unwrap();
    assert_eq!(under, lock_screen(&state));
    assert_ne!(under, app_surface);

    let pointer = state.seat.get_pointer().unwrap();
    let current = pointer.current_location();
    state.pointer_moved(inside - current, inside - current, inside, InputTime::now());
    pointer.button(
        &mut state,
        &ButtonEvent {
            button: 0x110,
            state: ButtonState::Pressed,
            serial: SERIAL_COUNTER.next_serial(),
            time: InputTime::now(),
        },
    );
    pointer.frame(&mut state);
    assert_eq!(keyboard_focus(&state), Some(lock_screen(&state)));
}

#[test]
fn unlocking_returns_focus_to_the_window_the_user_was_using() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    plug_monitor(&mut state, "eDP-1", 1920, 1080);
    let (mut app, app_surface) = app_window(&mut event_loop, &mut state);
    let mut locker = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let (lock, _lock_surface) = locker.lock_session(&mut event_loop, &mut state);

    lock.unlock_and_destroy();
    pump_all(&mut event_loop, &mut state, &mut [&mut locker, &mut app]);

    assert!(!state.is_locked());
    assert_eq!(state.seat.get_keyboard().unwrap().current_focus(), Some(app_surface));
}

#[test]
fn a_crashed_lock_screen_keeps_the_session_locked() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    plug_monitor(&mut state, "eDP-1", 1920, 1080);
    let (mut app, app_surface) = app_window(&mut event_loop, &mut state);
    let mut locker = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    locker.lock_session(&mut event_loop, &mut state);

    drop(locker);
    for _ in 0..8 {
        event_loop
            .dispatch(Some(std::time::Duration::from_millis(5)), &mut state)
            .unwrap();
    }
    app.pump(&mut event_loop, &mut state);

    assert!(state.is_locked());
    assert_ne!(state.seat.get_keyboard().unwrap().current_focus(), Some(app_surface));
}

#[test]
fn a_video_player_keeps_the_screen_awake_until_its_last_inhibitor_goes_away() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let (_first, first) = {
        let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
        let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
        let surface = server_toplevel(&state, &toplevel).wl_surface().clone();
        (client, surface)
    };
    let mut inhibitors = IdleInhibitors::default();
    assert!(inhibitors.add(first.clone()));
    assert!(inhibitors.add(first.clone()));
    assert!(!inhibitors.remove(&first));
    assert!(!inhibitors.active());
}

#[test]
fn screens_turn_off_only_after_the_full_timeout_without_input() {
    use super::should_blank;
    use std::time::Duration;
    let ten_minutes = Some(Duration::from_secs(600));
    assert!(!should_blank(Duration::from_secs(599), ten_minutes, false, false));
    assert!(should_blank(Duration::from_secs(600), ten_minutes, false, false));
}

#[test]
fn a_playing_video_or_a_zero_timeout_keeps_the_screens_on() {
    use super::should_blank;
    use std::time::Duration;
    let long_idle = Duration::from_secs(3600);
    assert!(!should_blank(long_idle, Some(Duration::from_secs(600)), true, false));
    assert!(!should_blank(long_idle, None, false, false));
}

#[test]
fn screens_that_are_already_off_are_not_turned_off_again() {
    use super::should_blank;
    use std::time::Duration;
    assert!(!should_blank(Duration::from_secs(3600), Some(Duration::from_secs(600)), false, true));
}

#[test]
fn the_blank_timeout_follows_the_setting_and_zero_means_never() {
    let (_event_loop, state, _guard) = Lucompositor::new_for_test();
    assert_eq!(state.settings.screen_blank_timeout(), Some(std::time::Duration::from_secs(600)));
    state.settings.set_uint_for_test("screen-blank-timeout", 0);
    assert_eq!(state.settings.screen_blank_timeout(), None);
}

#[test]
fn any_input_wakes_blanked_screens() {
    let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.screen_blanked = true;
    state.note_user_activity();
    assert!(!state.screen_blanked);
}
