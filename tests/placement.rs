use super::{PlacementPolicy, center_on, place};
use smithay::utils::{Logical, Point, Rectangle, Size};

fn area() -> Rectangle<i32, Logical> {
    Rectangle::new((0, 48).into(), (1000, 552).into())
}
fn size(w: i32, h: i32) -> Size<i32, Logical> {
    (w, h).into()
}
fn at(x: i32, y: i32) -> Point<i32, Logical> {
    (x, y).into()
}
fn place_at(policy: PlacementPolicy, window: Size<i32, Logical>) -> Point<i32, Logical> {
    place(policy, window, area(), at(500, 300), 0)
}

#[test]
fn centered_windows_are_centered_in_the_space_below_the_panel() {
    assert_eq!(place_at(PlacementPolicy::Center, size(400, 300)), at(300, 174));
}

#[test]
fn corner_placement_touches_the_corner_without_covering_the_panel() {
    let window = size(400, 300);
    assert_eq!(place_at(PlacementPolicy::TopLeft, window), at(0, 48));
    assert_eq!(place_at(PlacementPolicy::TopRight, window), at(600, 48));
    assert_eq!(place_at(PlacementPolicy::BottomLeft, window), at(0, 300));
    assert_eq!(place_at(PlacementPolicy::BottomRight, window), at(600, 300));
}

#[test]
fn under_pointer_placement_never_pushes_the_window_off_screen() {
    let window = size(400, 300);
    assert_eq!(place_at(PlacementPolicy::Pointer, window), at(300, 150));
    assert_eq!(
        place(PlacementPolicy::Pointer, window, area(), at(990, 590), 0),
        at(600, 300)
    );
    assert_eq!(
        place(PlacementPolicy::Pointer, window, area(), at(0, 0), 0),
        at(0, 48)
    );
}

#[test]
fn cascaded_windows_step_down_then_start_over_before_leaving_the_screen() {
    let window = size(400, 300);
    let at_index = |index| place(PlacementPolicy::Cascade, window, area(), at(0, 0), index);
    assert_eq!(at_index(0), at(0, 48));
    assert_eq!(at_index(1), at(32, 80));
    assert_eq!(at_index(7), at(224, 272));
    assert_eq!(at_index(8), at(0, 48));
}

#[test]
fn a_window_larger_than_the_area_keeps_its_top_left_corner_visible() {
    let huge = size(1400, 900);
    for policy in [
        PlacementPolicy::Center,
        PlacementPolicy::BottomRight,
        PlacementPolicy::Cascade,
    ] {
        assert_eq!(place_at(policy, huge), at(0, 48), "{policy:?}");
    }
}

#[test]
fn a_dialog_is_centered_on_its_parent() {
    let parent = Rectangle::new(at(100, 100), size(600, 400));
    assert_eq!(center_on(parent, size(200, 100), area()), at(300, 250));
}

#[test]
fn a_dialog_is_kept_inside_the_area_when_the_parent_is_near_an_edge() {
    let parent = Rectangle::new(at(900, 500), size(100, 100));
    assert_eq!(center_on(parent, size(400, 300), area()), at(600, 300));
}

#[test]
fn every_placement_choice_in_settings_is_recognized() {
    assert_eq!(PlacementPolicy::from_name("top-left"), Some(PlacementPolicy::TopLeft));
    assert_eq!(PlacementPolicy::from_name("pointer"), Some(PlacementPolicy::Pointer));
    assert_eq!(PlacementPolicy::from_name("nonsense"), None);
}
