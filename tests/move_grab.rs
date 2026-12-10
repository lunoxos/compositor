use super::{EdgeResistance, EdgeSnap, clamp_window_drag};
use smithay::utils::{Point, Rectangle, Size};

#[test]
fn stops_at_edge_until_drag_threshold_is_met_then_breaks_free() {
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
fn stops_at_top_and_right_edges_and_resists_bottom_edge() {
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
fn unmaximizing_horizontally_at_top_edge_does_not_prime_top_snap() {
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
