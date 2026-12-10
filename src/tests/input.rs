use super::{clamp_pointer_to_outputs, output_geometries, outputs_bounding_box};
use crate::compositor::Lucompositor;
use smithay::{
    backend::input::InputTime,
    input::pointer::MotionEvent,
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::{Point, Rectangle, SERIAL_COUNTER},
};

fn test_output(name: &str, width: i32, height: i32) -> Output {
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
fn pointer_clamping_handles_empty_outputs() {
    assert_eq!(clamp_pointer_to_outputs(Point::from((10.0, 20.0)), &[]), None);
    assert_eq!(outputs_bounding_box(&[]), None);
}

#[test]
fn pointer_crosses_between_side_by_side_and_stacked_monitors() {
    let side_by_side = [
        Rectangle::new((0, 0).into(), (1920, 1080).into()),
        Rectangle::new((1920, 0).into(), (2560, 1440).into()),
    ];
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((2500.0, 700.0)), &side_by_side),
        Some(Point::from((2500.0, 700.0)))
    );
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((5000.0, -50.0)), &side_by_side),
        Some(Point::from((4479.99, 0.0)))
    );
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((500.0, 1200.0)), &side_by_side),
        Some(Point::from((500.0, 1079.99)))
    );
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((1880.0, 1200.0)), &side_by_side),
        Some(Point::from((1920.0, 1200.0)))
    );

    let stacked = [
        Rectangle::new((0, 0).into(), (1920, 1080).into()),
        Rectangle::new((0, 1080).into(), (1920, 1080).into()),
    ];
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((960.0, 1500.0)), &stacked),
        Some(Point::from((960.0, 1500.0)))
    );
}

#[test]
fn outputs_bounding_box_spans_multi_monitor_layouts() {
    let outputs = [
        Rectangle::new((0, 0).into(), (1920, 1080).into()),
        Rectangle::new((1920, 0).into(), (2560, 1440).into()),
        Rectangle::new((4480, 200).into(), (1280, 1024).into()),
    ];
    assert_eq!(
        outputs_bounding_box(&outputs),
        Some(Rectangle::new((0, 0).into(), (5760, 1440).into()))
    );
}

#[test]
fn seat_pointer_moves_and_clamps_across_virtual_monitors() {
    let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let left = test_output("eDP-1", 1920, 1080);
    let right = test_output("DP-1", 2560, 1440);
    state.attach_output(&left);
    state.attach_output(&right);

    let geos = output_geometries(&state.space);
    assert_eq!(geos.len(), 2);

    let pointer = state.seat.get_pointer().unwrap();
    let target = clamp_pointer_to_outputs(Point::from((2600.0, 900.0)), &geos).unwrap();
    pointer.motion(
        &mut state,
        None,
        &MotionEvent {
            location: target,
            serial: SERIAL_COUNTER.next_serial(),
            time: InputTime::now(),
        },
    );
    pointer.frame(&mut state);

    assert_eq!(pointer.current_location(), Point::from((2600.0, 900.0)));
    assert_eq!(
        state
            .space
            .output_under(pointer.current_location())
            .next()
            .map(|o| o.name()),
        Some("DP-1".to_string())
    );
}
