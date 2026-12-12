use super::{EdgeResistance, EdgeSnap, clamp_window_drag};
use smithay::utils::{Logical, Point, Rectangle, Size};

fn area() -> Rectangle<i32, Logical> {
    Rectangle::new((0, 48).into(), (1280, 672).into())
}

fn window() -> Size<i32, Logical> {
    Size::from((500, 400))
}

fn far_from_edges() -> Point<f64, Logical> {
    Point::from((640.0, 400.0))
}

#[test]
fn dragged_window_sticks_to_the_screen_edge_until_pushed_past_the_threshold() {
    let mut resistance = EdgeResistance::default();
    let (loc, _) = clamp_window_drag(Point::from((-20.0, 100.0)), far_from_edges(), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((0, 100)));

    let (loc, _) = clamp_window_drag(Point::from((-38.0, 100.0)), far_from_edges(), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((-38, 100)));

    let (loc, _) = clamp_window_drag(Point::from((-10.0, 100.0)), far_from_edges(), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((-10, 100)));

    let (loc, _) = clamp_window_drag(Point::from((10.0, 100.0)), far_from_edges(), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((10, 100)));

    let (loc, _) = clamp_window_drag(Point::from((-10.0, 100.0)), far_from_edges(), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((0, 100)));
}

#[test]
fn a_window_side_touching_the_edge_does_not_snap_while_the_cursor_is_still_inside() {
    let mut resistance = EdgeResistance::default();
    let (loc, snap) = clamp_window_drag(
        Point::from((-20.0, 100.0)),
        Point::from((300.0, 120.0)),
        window(),
        area(),
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((0, 100)));
    assert_eq!(snap, None);
}

#[test]
fn the_cursor_reaching_the_left_or_right_edge_snaps_the_window_to_that_half() {
    let mut resistance = EdgeResistance::default();
    let (_, left) = clamp_window_drag(Point::from((-200.0, 100.0)), Point::from((0.0, 300.0)), window(), area(), 38.0, &mut resistance);
    assert_eq!(left, Some(EdgeSnap::Left));
    let (_, right) = clamp_window_drag(Point::from((900.0, 100.0)), Point::from((1279.0, 300.0)), window(), area(), 38.0, &mut resistance);
    assert_eq!(right, Some(EdgeSnap::Right));
}

#[test]
fn the_cursor_reaching_the_top_edge_maximizes_even_from_a_corner() {
    let mut resistance = EdgeResistance::default();
    let (_, snap) = clamp_window_drag(Point::from((-200.0, 30.0)), Point::from((0.0, 48.0)), window(), area(), 38.0, &mut resistance);
    assert_eq!(snap, Some(EdgeSnap::Top));
}

#[test]
fn a_cursor_a_few_pixels_from_the_edge_does_not_snap_yet() {
    let mut resistance = EdgeResistance::default();
    let (_, snap) = clamp_window_drag(Point::from((-200.0, 100.0)), Point::from((5.0, 300.0)), window(), area(), 38.0, &mut resistance);
    assert_eq!(snap, None);
}

#[test]
fn the_bottom_edge_never_snaps_and_the_window_can_hang_off_it() {
    let mut resistance = EdgeResistance::default();
    let (loc, snap) = clamp_window_drag(Point::from((200.0, 340.0)), Point::from((450.0, 719.0)), window(), area(), 38.0, &mut resistance);
    assert_eq!(loc, Point::from((200, 320)));
    assert_eq!(snap, None);
}
