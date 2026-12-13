    use super::{
        TileSide, decoration_frame, decoration_titlebar, decorated_content_size,
        decorated_frame_size, maximized_drag_restore_location, next_horizontal_output_origin,
        point_in_any_output, relocate_rect_to_area, tile_geometry, window_center,
    };
    use crate::core::window::decoration::resize_edge_at;
    use crate::core::window::grabs::resize_grab::ResizeEdge;
    use crate::compositor::{Lucompositor, test_support::virtual_output};
    use smithay::{
        backend::input::InputTime,
        input::pointer::MotionEvent,
        utils::{Point, Rectangle, SERIAL_COUNTER},
    };

    #[test]
    fn compositor_titlebar_sits_above_the_app_with_no_border_around_it() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let frame = decoration_frame(content);
        assert_eq!(frame, Rectangle::new((100, 174).into(), (800, 626).into()));

        let titlebar = decoration_titlebar(content);
        assert_eq!(titlebar, Rectangle::new((100, 174).into(), (800, 26).into()));

        assert_eq!(
            decorated_content_size(frame.size),
            content.size
        );
        assert_eq!(decorated_frame_size(content.size), frame.size);
    }

    #[test]
    fn the_titlebar_is_exactly_as_wide_as_the_window_and_touches_it() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let titlebar = decoration_titlebar(content);
        assert_eq!(titlebar.loc.x, content.loc.x);
        assert_eq!(titlebar.size.w, content.size.w);
        assert_eq!(titlebar.loc.y + titlebar.size.h, content.loc.y);
    }

    #[test]
    fn window_center_is_the_middle_of_its_rectangle() {
        let center = window_center(Rectangle::new((100, 200).into(), (800, 600).into()));
        assert_eq!(center, Point::from((500.0, 500.0)));
    }

    #[test]
    fn dragging_a_maximized_window_down_keeps_the_grabbed_spot_under_the_pointer() {
        let restore_geometry = Rectangle::new((50, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((640.0, 20.0)),
            Point::from((0, 0)),
            1280,
            restore_geometry,
        );
        assert_eq!(location, Point::from((340, 0)));
    }

    #[test]
    fn dragging_a_maximized_window_on_a_zero_width_output_falls_back_to_its_old_position() {
        let restore_geometry = Rectangle::new((120, 80).into(), (600, 400).into());
        let location = maximized_drag_restore_location(
            Point::from((500.0, 40.0)),
            Point::from((10, 30)),
            0,
            restore_geometry,
        );
        assert_eq!(location, Point::from((120, 30)));
    }

    #[test]
    fn side_by_side_tiling_leaves_no_gap_on_odd_width_screens() {
        let area = Rectangle::new((0, 48).into(), (1365, 720).into());
        let left = tile_geometry(area, TileSide::Left);
        let right = tile_geometry(area, TileSide::Right);

        assert_eq!(left, Rectangle::new((0, 48).into(), (682, 720).into()));
        assert_eq!(right, Rectangle::new((682, 48).into(), (683, 720).into()));
        assert_eq!(left.size.w + right.size.w, area.size.w);
    }

    #[test]
    fn tiling_on_the_second_monitor_stays_on_that_monitor() {
        let area = Rectangle::new((1920, 0).into(), (2560, 1392).into());
        let left = tile_geometry(area, TileSide::Left);
        let right = tile_geometry(area, TileSide::Right);
        assert_eq!(left, Rectangle::new((1920, 0).into(), (1280, 1392).into()));
        assert_eq!(
            right,
            Rectangle::new((3200, 0).into(), (1280, 1392).into())
        );
    }

    #[test]
    fn windows_on_an_unplugged_monitor_are_moved_fully_onto_a_remaining_one() {
        assert_eq!(next_horizontal_output_origin(&[]), Point::from((0, 0)));
        let one = [Rectangle::new((0, 0).into(), (1920, 1080).into())];
        assert_eq!(next_horizontal_output_origin(&one), Point::from((1920, 0)));
        let two = [
            Rectangle::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((1920, 0).into(), (2560, 1440).into()),
        ];
        assert_eq!(next_horizontal_output_origin(&two), Point::from((4480, 0)));

        assert!(point_in_any_output(Point::from((1920, 1200)), &two));
        assert!(!point_in_any_output(Point::from((500, 1200)), &two));

        let target_area = Rectangle::new((0, 48).into(), (1920, 1032).into());
        assert_eq!(
            relocate_rect_to_area(
                Rectangle::new((2400, 1300).into(), (800, 600).into()),
                target_area,
            ),
            Point::from((1120, 480))
        );
        assert_eq!(
            relocate_rect_to_area(
                Rectangle::new((-200, -50).into(), (2200, 1200).into()),
                target_area,
            ),
            Point::from((0, 48))
        );
    }

    #[test]
    fn new_windows_open_on_the_monitor_under_the_pointer() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        let hdmi = virtual_output("HDMI-A-1", 1280, 1024);

        state.attach_output(&edp);
        state.attach_output(&dp);
        state.attach_output(&hdmi);
        state.attach_output(&dp);

        assert_eq!(
            state.space.output_geometry(&edp),
            Some(Rectangle::new((0, 0).into(), (1920, 1080).into()))
        );
        assert_eq!(
            state.space.output_geometry(&dp),
            Some(Rectangle::new((1920, 0).into(), (2560, 1440).into()))
        );
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((4480, 0).into(), (1280, 1024).into()))
        );

        let pointer = state.seat.get_pointer().unwrap();
        for (pos, expected_name) in [
            ((500.0, 500.0), "eDP-1"),
            ((2400.0, 900.0), "DP-1"),
            ((4800.0, 300.0), "HDMI-A-1"),
        ] {
            pointer.motion(
                &mut state,
                None,
                &MotionEvent {
                    location: Point::from(pos),
                    serial: SERIAL_COUNTER.next_serial(),
                    time: InputTime::now(),
                },
            );
            pointer.frame(&mut state);
            assert_eq!(
                state.output_for_new_window().map(|o| o.name()),
                Some(expected_name.to_string())
            );
        }
    }

    #[test]
    fn unplugging_monitors_repacks_the_rest_and_never_loses_the_pointer() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        let hdmi = virtual_output("HDMI-A-1", 1280, 1024);

        state.attach_output(&edp);
        state.attach_output(&dp);
        state.attach_output(&hdmi);

        let pointer = state.seat.get_pointer().unwrap();
        pointer.motion(
            &mut state,
            None,
            &MotionEvent {
                location: Point::from((5000.0, 500.0)),
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(&mut state);

        state.detach_output(&dp);
        assert!(state.space.output_geometry(&dp).is_none());
        assert_eq!(
            state.space.output_geometry(&edp),
            Some(Rectangle::new((0, 0).into(), (1920, 1080).into()))
        );
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((1920, 0).into(), (1280, 1024).into()))
        );
        let ptr_after_mid = pointer.current_location();
        assert!(ptr_after_mid.x <= 3199.99);

        pointer.motion(
            &mut state,
            None,
            &MotionEvent {
                location: Point::from((200.0, 1050.0)),
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(&mut state);
        state.detach_output(&edp);
        assert_eq!(
            state.space.output_geometry(&hdmi),
            Some(Rectangle::new((0, 0).into(), (1280, 1024).into()))
        );
        let ptr_after_primary = pointer.current_location();
        assert!(ptr_after_primary.x >= 0.0 && ptr_after_primary.x < 1280.0);
        assert!(ptr_after_primary.y >= 0.0 && ptr_after_primary.y < 1024.0);

        state.detach_output(&hdmi);
        assert_eq!(state.space.outputs().count(), 0);
        let replugged = virtual_output("DP-2", 3840, 2160);
        state.attach_output(&replugged);
        assert_eq!(
            state.space.output_geometry(&replugged),
            Some(Rectangle::new((0, 0).into(), (3840, 2160).into()))
        );
    }

    #[test]
    fn a_monitors_own_scale_survives_a_change_of_the_fractional_scaling_setting() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        state.attach_output(&edp);
        state.attach_output(&dp);
        state.output_scale_overrides.insert("eDP-1".to_string(), 2.0);

        state.settings.set_boolean_for_test("enable-fractional-scaling", false);
        state.settings.poll();
        state.sync_output_scale();

        assert!((edp.current_scale().fractional_scale() - 2.0).abs() < 1e-6);
        assert!((dp.current_scale().fractional_scale() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn grabbing_any_border_or_corner_starts_the_matching_resize() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let at = |x: f64, y: f64| resize_edge_at(content, Point::from((x, y)));

        assert_eq!(at(98.5, 500.0), Some(ResizeEdge::LEFT));
        assert_eq!(at(96.5, 500.0), Some(ResizeEdge::LEFT));
        assert_eq!(at(901.0, 500.0), Some(ResizeEdge::RIGHT));
        assert_eq!(at(500.0, 801.0), Some(ResizeEdge::BOTTOM));
        assert_eq!(at(500.0, 173.0), Some(ResizeEdge::TOP));
        assert_eq!(at(500.0, 171.0), Some(ResizeEdge::TOP));

        assert_eq!(at(99.0, 173.0), Some(ResizeEdge::TOP_LEFT));
        assert_eq!(at(900.0, 173.0), Some(ResizeEdge::TOP_RIGHT));
        assert_eq!(at(99.0, 800.0), Some(ResizeEdge::BOTTOM_LEFT));
        assert_eq!(at(900.0, 800.0), Some(ResizeEdge::BOTTOM_RIGHT));
        assert_eq!(at(99.0, 180.0), Some(ResizeEdge::TOP_LEFT));
    }

    #[test]
    fn clicking_inside_the_titlebar_or_app_never_starts_a_resize() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let at = |x: f64, y: f64| resize_edge_at(content, Point::from((x, y)));

        assert_eq!(at(500.0, 185.0), None);
        assert_eq!(at(500.0, 500.0), None);
        assert_eq!(at(50.0, 500.0), None);
        assert_eq!(at(500.0, 900.0), None);
    }

    #[test]
    fn lowering_the_workspace_count_moves_the_user_off_a_workspace_that_no_longer_exists() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        state.settings.set_uint_for_test("workspace-count", 4);
        state.settings.poll();
        state.switch_workspace(3);
        assert_eq!(state.active_workspace, 3);

        state.settings.set_uint_for_test("workspace-count", 2);
        state.settings.poll();
        state.reconcile_workspace_count();
        assert_eq!(state.active_workspace, 1);
    }

    #[test]
    fn turning_workspaces_off_returns_the_user_to_the_first_workspace() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        state.settings.set_uint_for_test("workspace-count", 3);
        state.settings.poll();
        state.switch_workspace(2);

        state.settings.set_boolean_for_test("workspaces-enabled", false);
        state.settings.poll();
        state.reconcile_workspace_count();
        assert_eq!(state.active_workspace, 0);
    }

    #[test]
    fn moving_a_window_for_housekeeping_does_not_pull_it_in_front_of_others() {
        use crate::compositor::{ClientState, test_support::{TestClient, server_surface}};
        let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
        let mut windows = Vec::new();
        for _ in 0..3 {
            let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
            client.attach_buffer(&mut event_loop, &mut state, &toplevel, 320, 240);
            windows.push(state.window_for_surface(&server_surface(&state, &toplevel)).unwrap());
        }
        let order_before: Vec<_> = state.space.elements().cloned().collect();
        let bottom = order_before[0].clone();
        state.relocate_window(&bottom, Point::from((500, 400)));
        let order_after: Vec<_> = state.space.elements().cloned().collect();
        assert_eq!(order_after, order_before);
        assert_eq!(state.space.element_location(&bottom), Some(Point::from((500, 400))));
    }

    #[test]
    fn changing_display_scale_with_windows_open_does_not_freeze_the_compositor() {
        use crate::compositor::{ClientState, test_support::TestClient};
        let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
        let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
        client.attach_buffer(&mut event_loop, &mut state, &toplevel, 320, 240);

        state.settings.set_boolean_for_test("enable-fractional-scaling", false);
        state.settings.poll();
        state.sync_output_scale();
        state.update_fractional_scales_for_all_surfaces();
        client.pump(&mut event_loop, &mut state);
        assert!(state.window_for_surface(&crate::compositor::test_support::server_surface(&state, &toplevel)).is_some());
    }

    #[test]
    fn always_on_top_windows_are_raised_back_only_when_a_normal_window_is_above_one() {
        use super::needs_restack;
        assert!(!needs_restack(&[]));
        assert!(!needs_restack(&[false, false]));
        assert!(!needs_restack(&[false, true, true]));
        assert!(needs_restack(&[true, false]));
        assert!(needs_restack(&[false, true, false, true]));
    }
