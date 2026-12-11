use super::{
    ResizeEdge, ResizeSurfaceState, compute_resized_location, compute_resized_size,
};
use smithay::utils::{Point, Rectangle, Size};

#[test]
fn dragging_a_corner_never_shrinks_or_grows_a_window_past_its_own_limits() {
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
fn dragging_the_top_or_left_edge_moves_the_window_while_the_opposite_edge_stays_put() {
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
fn window_stops_being_anchored_after_the_app_commits_its_final_resized_frame() {
    let initial_rect = Rectangle::new((10, 20).into(), (300, 200).into());
    let mut state = ResizeSurfaceState::WaitingForLastCommit {
        edges: ResizeEdge::LEFT,
        initial_rect,
    };
    assert_eq!(state.commit(), Some((ResizeEdge::LEFT, initial_rect)));
    assert_eq!(state, ResizeSurfaceState::Idle);
    assert_eq!(state.commit(), None);
}
