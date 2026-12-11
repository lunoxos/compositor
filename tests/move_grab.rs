use super::{EdgeResistance, EdgeSnap, clamp_window_drag};
use smithay::utils::{Point, Rectangle, Size};

#[test]
fn dragged_window_sticks_to_the_screen_edge_until_pushed_past_the_threshold() {
    let area = Rectangle::new((0, 48).into(), (1280, 672).into());
    let win_size = Size::from((500, 400));
    let mut resistance = EdgeResistance::default();

    let (loc, snap) = clamp_window_drag(
        Point::from((-20.0, 100.0)),
        Point::from((-120.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((0, 100)));
    assert_eq!(snap, Some(EdgeSnap::Left));

    let (loc, snap) = clamp_window_drag(
        Point::from((-38.0, 100.0)),
        Point::from((-138.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((-38, 100)));
    assert_eq!(snap, None);

    let (loc, snap) = clamp_window_drag(
        Point::from((-10.0, 100.0)),
        Point::from((-110.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((-10, 100)));
    assert_eq!(snap, None);

    let (loc, _) = clamp_window_drag(
        Point::from((10.0, 100.0)),
        Point::from((-90.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((10, 100)));

    let (loc, snap) = clamp_window_drag(
        Point::from((-10.0, 100.0)),
        Point::from((-110.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((0, 100)));
    assert_eq!(snap, Some(EdgeSnap::Left));
}

#[test]
fn dragged_window_stops_at_the_top_and_right_edges_but_can_hang_off_the_bottom() {
    let area = Rectangle::new((0, 48).into(), (1280, 672).into());
    let win_size = Size::from((500, 400));
    let mut resistance = EdgeResistance::default();

    let (loc, snap) = clamp_window_drag(
        Point::from((200.0, 30.0)),
        Point::from((0.0, -50.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((200, 48)));
    assert_eq!(snap, Some(EdgeSnap::Top));

    let (loc, snap) = clamp_window_drag(
        Point::from((795.0, 120.0)),
        Point::from((50.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((780, 120)));
    assert_eq!(snap, Some(EdgeSnap::Right));

    let (loc, snap) = clamp_window_drag(
        Point::from((200.0, 340.0)),
        Point::from((0.0, 50.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((200, 320)));
    assert_eq!(snap, None);
}

#[test]
fn dragging_a_maximized_window_sideways_does_not_immediately_remaximize_it() {
    let area = Rectangle::new((0, 48).into(), (1280, 672).into());
    let win_size = Size::from((500, 400));
    let mut resistance = EdgeResistance::default();

    let (loc, snap) = clamp_window_drag(
        Point::from((340.0, 48.0)),
        Point::from((40.0, 0.0)),
        win_size,
        area,
        38.0,
        &mut resistance,
    );
    assert_eq!(loc, Point::from((340, 48)));
    assert_eq!(snap, None);
}
