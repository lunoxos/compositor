    use super::{
        TileSide, decoration_frame, decoration_titlebar, decorated_content_size,
        decorated_frame_size, maximized_drag_restore_location, next_horizontal_output_origin,
        point_in_any_output, relocate_rect_to_area, tile_geometry, window_center,
    };
    use crate::core::window::decoration::resize_edge_at;
    use crate::core::window::grabs::resize_grab::ResizeEdge;
    use crate::compositor::Lucompositor;
    use smithay::{
        backend::input::InputTime,
        input::pointer::MotionEvent,
        output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
        utils::{Point, Rectangle, SERIAL_COUNTER},
    };

    fn virtual_output(name: &str, width: i32, height: i32) -> Output {
        let output = Output::new(
            name.to_string(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Test".into(),
                model: "Virtual".into(),
                serial_number: "1".into(),
            },
        );
        let mode = Mode {
            size: (width, height).into(),
            refresh: 60_000,
        };
        output.change_current_state(Some(mode), None, Some(Scale::Integer(1)), None);
        output.set_preferred(mode);
        output
    }

    #[test]
    fn decoration_frame_surrounds_content_and_reserves_the_titlebar() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let frame = decoration_frame(content);
        assert_eq!(frame, Rectangle::new((98, 172).into(), (804, 630).into()));

        let titlebar = decoration_titlebar(content);
        assert_eq!(titlebar, Rectangle::new((98, 172).into(), (804, 28).into()));

        assert_eq!(
            decorated_content_size(frame.size),
            content.size
        );
        assert_eq!(decorated_frame_size(content.size), frame.size);
    }

    #[test]
    fn computes_window_center() {
        let center = window_center(Rectangle::new((100, 200).into(), (800, 600).into()));
        assert_eq!(center, Point::from((500.0, 500.0)));
    }

    #[test]
    fn restores_maximized_window_proportionally_under_pointer() {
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
    fn falls_back_to_saved_x_when_maximized_width_is_non_positive() {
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
    fn splits_odd_width_area_cleanly_for_left_and_right_tiling() {
        let area = Rectangle::new((0, 48).into(), (1365, 720).into());
        let left = tile_geometry(area, TileSide::Left);
        let right = tile_geometry(area, TileSide::Right);

        assert_eq!(left, Rectangle::new((0, 48).into(), (682, 720).into()));
        assert_eq!(right, Rectangle::new((682, 48).into(), (683, 720).into()));
        assert_eq!(left.size.w + right.size.w, area.size.w);
    }

    #[test]
    fn tiles_secondary_monitor_respecting_origin_and_panel_zone() {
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
    fn computes_horizontal_output_origins_and_relocation_clamping() {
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
    fn attaches_multiple_virtual_monitors_side_by_side_and_tracks_pointer_target() {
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
    fn hotplug_unplugging_repacks_outputs_and_rescues_pointer() {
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
    fn sync_output_scale_updates_every_connected_output() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let edp = virtual_output("eDP-1", 1920, 1080);
        let dp = virtual_output("DP-1", 2560, 1440);
        state.attach_output(&edp);
        state.attach_output(&dp);

        state.settings.set_output_scale_for_test(1.25);
        state.settings.poll();
        state.sync_output_scale();

        assert!((edp.current_scale().fractional_scale() - 1.25).abs() < 1e-6);
        assert!((dp.current_scale().fractional_scale() - 1.25).abs() < 1e-6);
    }

    #[test]
    fn resize_edges_are_found_around_the_decoration_frame() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let at = |x: f64, y: f64| resize_edge_at(content, Point::from((x, y)));

        assert_eq!(at(98.5, 500.0), Some(ResizeEdge::LEFT));
        assert_eq!(at(95.0, 500.0), Some(ResizeEdge::LEFT));
        assert_eq!(at(901.0, 500.0), Some(ResizeEdge::RIGHT));
        assert_eq!(at(500.0, 801.0), Some(ResizeEdge::BOTTOM));
        assert_eq!(at(500.0, 173.0), Some(ResizeEdge::TOP));
        assert_eq!(at(500.0, 169.0), Some(ResizeEdge::TOP));

        assert_eq!(at(99.0, 173.0), Some(ResizeEdge::TOP_LEFT));
        assert_eq!(at(900.0, 173.0), Some(ResizeEdge::TOP_RIGHT));
        assert_eq!(at(99.0, 800.0), Some(ResizeEdge::BOTTOM_LEFT));
        assert_eq!(at(900.0, 800.0), Some(ResizeEdge::BOTTOM_RIGHT));
        assert_eq!(at(99.0, 180.0), Some(ResizeEdge::TOP_LEFT));
    }

    #[test]
    fn the_middle_of_the_titlebar_and_content_do_not_resize() {
        let content = Rectangle::new((100, 200).into(), (800, 600).into());
        let at = |x: f64, y: f64| resize_edge_at(content, Point::from((x, y)));

        assert_eq!(at(500.0, 185.0), None);
        assert_eq!(at(500.0, 500.0), None);
        assert_eq!(at(50.0, 500.0), None);
        assert_eq!(at(500.0, 900.0), None);
    }
