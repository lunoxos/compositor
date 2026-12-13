use crate::compositor::{
    ClientState, Lucompositor,
    test_support::{ClientDecorationMode, TestClient, server_toplevel},
};
use crate::core::window::uses_server_side_decorations;
use crate::wayland::decoration::negotiated_decoration_mode;
use smithay::{
    desktop::Window,
    reexports::{
        calloop::EventLoop,
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    },
    wayland::security_context::SecurityContext,
};

const PRIVILEGED_GLOBALS: &[&str] = &[
    "zwlr_layer_shell_v1",
    "zwlr_foreign_toplevel_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "zwlr_output_manager_v1",
    "ext_workspace_manager_v1",
    "wp_security_context_manager_v1",
    "ext_session_lock_manager_v1",
    "zwp_input_method_manager_v2",
    "zwp_virtual_keyboard_manager_v1",
    "ext_data_control_manager_v1",
    "zwlr_data_control_manager_v1",
];

fn disable_server_side_decorations(state: &mut Lucompositor, disable: bool) {
    state
        .settings
        .set_boolean_for_test("disable-server-side-decorations", disable);
    state.settings.poll();
    state.sync_decoration_mode();
}

fn connect(event_loop: &mut EventLoop<'static, Lucompositor>, state: &mut Lucompositor) -> TestClient {
    TestClient::connect(event_loop, state, ClientState::default())
}

#[test]
fn decoration_negotiation_follows_the_app_unless_the_setting_forbids_server_side() {
    assert_eq!(negotiated_decoration_mode(None, false), Mode::ServerSide);
    assert_eq!(negotiated_decoration_mode(Some(Mode::ServerSide), false), Mode::ServerSide);
    assert_eq!(negotiated_decoration_mode(Some(Mode::ClientSide), false), Mode::ClientSide);
    assert_eq!(negotiated_decoration_mode(None, true), Mode::ClientSide);
    assert_eq!(negotiated_decoration_mode(Some(Mode::ServerSide), true), Mode::ClientSide);
}

#[test]
fn wayland_app_that_asks_for_a_titlebar_gets_the_compositor_titlebar() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ServerSide));
}

#[test]
fn wayland_app_with_no_preference_gets_the_compositor_titlebar() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, Some(None));
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ServerSide));
}

#[test]
fn wayland_app_that_draws_its_own_titlebar_does_not_get_a_second_one() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ClientSide)));
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));
}

#[test]
fn disable_server_side_decorations_refuses_an_app_that_insists_on_a_compositor_titlebar() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    disable_server_side_decorations(&mut state, true);
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));
}

#[test]
fn turning_on_disable_server_side_decorations_switches_open_windows_without_restarting_them() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ServerSide));

    disable_server_side_decorations(&mut state, true);
    client.pump(&mut event_loop, &mut state);
    assert_eq!(client.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));
}

#[test]
fn turning_the_setting_back_off_restores_compositor_titlebars_only_where_apps_wanted_them() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    disable_server_side_decorations(&mut state, true);

    let mut wants_server = connect(&mut event_loop, &mut state);
    wants_server.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    let mut wants_client = connect(&mut event_loop, &mut state);
    wants_client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ClientSide)));
    assert_eq!(wants_server.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));
    assert_eq!(wants_client.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));

    disable_server_side_decorations(&mut state, false);
    wants_server.pump(&mut event_loop, &mut state);
    wants_client.pump(&mut event_loop, &mut state);
    assert_eq!(wants_server.last_decoration_mode(), Some(ClientDecorationMode::ServerSide));
    assert_eq!(wants_client.last_decoration_mode(), Some(ClientDecorationMode::ClientSide));
}

#[test]
fn app_without_decoration_support_never_receives_a_decoration_event() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, None);
    disable_server_side_decorations(&mut state, true);
    client.pump(&mut event_loop, &mut state);
    assert_eq!(client.last_decoration_mode(), None);
}

#[test]
fn new_window_receives_its_first_configure_so_the_app_can_draw() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    client.create_toplevel(&mut event_loop, &mut state, None);
    assert!(!client.recorder.toplevel_configures.is_empty());
}

#[test]
fn normal_apps_can_see_panel_taskbar_and_workspace_protocols() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let client = connect(&mut event_loop, &mut state);
    for global in PRIVILEGED_GLOBALS {
        assert!(client.has_global(global), "{global} hidden from a normal app");
    }
}

#[test]
fn flatpak_apps_cannot_draw_over_the_desktop_or_spy_on_other_windows() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let creator = connect(&mut event_loop, &mut state);
    let sandboxed_state = ClientState {
        security_context: Some(SecurityContext {
            sandbox_engine: Some("org.flatpak".into()),
            app_id: Some("org.example.Sandboxed".into()),
            instance_id: Some("1".into()),
            creator_client_id: creator.server_client.id(),
        }),
        ..ClientState::default()
    };
    let sandboxed = TestClient::connect(&mut event_loop, &mut state, sandboxed_state);
    for global in PRIVILEGED_GLOBALS {
        assert!(!sandboxed.has_global(global), "{global} visible to a sandboxed app");
    }
    assert!(sandboxed.has_global("xdg_wm_base"));
    assert!(sandboxed.has_global("wl_compositor"));
    assert!(sandboxed.has_global("zwp_text_input_manager_v3"));
    assert!(sandboxed.has_global("zwp_idle_inhibit_manager_v1"));
}

#[test]
fn compositor_draws_no_titlebar_on_a_window_once_server_side_decorations_are_disabled() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = connect(&mut event_loop, &mut state);
    let toplevel = client.create_toplevel(&mut event_loop, &mut state, Some(Some(ClientDecorationMode::ServerSide)));
    let window = Window::new_wayland_window(server_toplevel(&state, &toplevel));
    assert!(uses_server_side_decorations(&window));

    disable_server_side_decorations(&mut state, true);
    client.pump(&mut event_loop, &mut state);
    toplevel.surface.commit();
    client.pump(&mut event_loop, &mut state);
    assert!(!uses_server_side_decorations(&window));
}

#[test]
fn a_new_window_is_not_given_keyboard_focus_before_it_has_drawn_anything() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.attach_output(&crate::compositor::test_support::virtual_output("eDP-1", 1920, 1080));
    let mut client = connect(&mut event_loop, &mut state);
    let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
    let keyboard = state.seat.get_keyboard().unwrap();
    assert_eq!(keyboard.current_focus(), None);

    client.attach_buffer(&mut event_loop, &mut state, &toplevel, 320, 240);
    assert_eq!(
        keyboard.current_focus(),
        Some(server_toplevel(&state, &toplevel).wl_surface().clone())
    );
}

#[test]
fn a_closed_window_leaves_nothing_behind_in_any_window_list() {
    use crate::core::window::TileSide;
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.attach_output(&crate::compositor::test_support::virtual_output("eDP-1", 1920, 1080));
    let mut client = connect(&mut event_loop, &mut state);
    let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
    client.attach_buffer(&mut event_loop, &mut state, &toplevel, 320, 240);
    let surface = server_toplevel(&state, &toplevel).wl_surface().clone();

    state.maximize_window(&surface);
    state.tile_window(&surface, TileSide::Left);
    client.pump(&mut event_loop, &mut state);
    assert!(state.window_mru.contains(&surface));

    toplevel._toplevel.as_ref().unwrap().destroy();
    toplevel._xdg_surface.as_ref().unwrap().destroy();
    toplevel.surface.destroy();
    client.pump(&mut event_loop, &mut state);

    assert!(state.window_for_surface(&surface).is_none());
    assert!(!state.maximized_windows.contains_key(&surface));
    assert!(!state.tiled_windows.contains_key(&surface));
    assert!(!state.minimized_windows.contains_key(&surface));
    assert!(!state.fullscreen_windows.contains_key(&surface));
    assert!(!state.hidden_workspace_windows.contains_key(&surface));
    assert!(!state.hidden_workspace_fullscreen.contains_key(&surface));
    assert!(!state.window_workspaces.contains_key(&surface));
    assert!(!state.window_parents.contains_key(&surface));
    assert!(!state.pending_placement.contains(&surface));
    assert!(!state.window_mru.contains(&surface));
    assert_eq!(state.seat.get_keyboard().unwrap().current_focus(), None);
}

#[test]
fn apps_can_share_gpu_buffers_once_the_renderer_offers_formats() {
    use smithay::backend::allocator::{Format, Fourcc, Modifier};
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let before = connect(&mut event_loop, &mut state);
    assert!(!before.has_global("zwp_linux_dmabuf_v1"));

    state.share_gpu_buffers(
        None,
        vec![Format {
            code: Fourcc::Argb8888,
            modifier: Modifier::Linear,
        }],
        None,
    );
    let app = connect(&mut event_loop, &mut state);
    assert!(app.has_global("zwp_linux_dmabuf_v1"));
}

#[test]
fn a_renderer_without_gpu_formats_does_not_advertise_buffer_sharing() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    state.share_gpu_buffers(None, Vec::new(), None);
    let app = connect(&mut event_loop, &mut state);
    assert!(!app.has_global("zwp_linux_dmabuf_v1"));
}

#[test]
fn video_players_and_games_can_ask_for_precise_frame_timing() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let app = connect(&mut event_loop, &mut state);
    for global in ["wp_presentation", "wp_fifo_manager_v1", "wp_commit_timing_manager_v1"] {
        assert!(app.has_global(global), "{global} is not offered");
    }
}

#[test]
fn apps_can_mark_their_dialogs_as_modal() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let app = connect(&mut event_loop, &mut state);
    assert!(app.has_global("xdg_wm_dialog_v1"));
}

#[test]
fn small_helper_protocols_apps_look_for_are_offered() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let app = connect(&mut event_loop, &mut state);
    for global in [
        "wp_single_pixel_buffer_manager_v1",
        "wp_alpha_modifier_v1",
        "wp_content_type_manager_v1",
        "zxdg_exporter_v2",
        "zxdg_importer_v2",
        "xdg_toplevel_icon_manager_v1",
        "xdg_system_bell_v1",
    ] {
        assert!(app.has_global(global), "{global} is not offered");
    }
}
