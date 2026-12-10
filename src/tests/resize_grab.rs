use super::{
    ResizeEdge, ResizeSurfaceState, compute_resized_location, compute_resized_size,
};
use smithay::utils::{Point, Rectangle, Size};

#[test]
fn resizes_and_clamps_within_min_and_max_bounds() {
    let size = compute_resized_size(
        Size::from((400, 300)),
        Point::from((-350.0, 500.0)),
        ResizeEdge::BOTTOM_RIGHT,
        Size::from((200, 150)),
        Size::from((600, 500)),
    );
    assert_eq!(size, Size::from((200, 500)));
}

#[test]
fn adjusts_location_only_when_top_or_left_edges_resize() {
    let initial_rect = Rectangle::new((100, 200).into(), (400, 300).into());
    assert_eq!(
        compute_resized_location(ResizeEdge::TOP_LEFT, initial_rect, (350, 250).into()),
        Point::from((Some(150), Some(250)))
    );
    assert_eq!(
        compute_resized_location(ResizeEdge::BOTTOM_RIGHT, initial_rect, (500, 400).into()),
        Point::from((None, None))
    );
}

#[test]
fn resize_surface_state_resets_after_waiting_for_last_commit() {
    let initial_rect = Rectangle::new((10, 20).into(), (300, 200).into());
    let mut state = ResizeSurfaceState::WaitingForLastCommit {
        edges: ResizeEdge::LEFT,
        initial_rect,
    };
    assert_eq!(state.commit(), Some((ResizeEdge::LEFT, initial_rect)));
    assert_eq!(state, ResizeSurfaceState::Idle);
    assert_eq!(state.commit(), None);
}
