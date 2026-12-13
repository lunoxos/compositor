use super::{
    CLOSE_WINDOW, Dim, Effect, Look, MINIMIZE_WINDOW, Running, SHOW_WINDOW, ease_out_expo, ease_out_quad, progress,
    resize_animation_ready,
};
use smithay::utils::{Logical, Point, Rectangle, Size};
use std::time::{Duration, Instant};

fn window() -> Rectangle<i32, Logical> {
    Rectangle::new(Point::from((100, 100)), Size::from((800, 600)))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn corners(look: &Look, rect: Rectangle<i32, Logical>) -> (Point<f64, Logical>, Point<f64, Logical>) {
    let rect = rect.to_f64();
    (
        look.apply(rect.loc),
        look.apply(Point::from((rect.loc.x + rect.size.w, rect.loc.y + rect.size.h))),
    )
}

#[test]
fn gnome_easing_curves_start_at_zero_and_land_exactly_on_one() {
    assert!(close(ease_out_quad(0.0), 0.0));
    assert!(close(ease_out_quad(1.0), 1.0));
    assert!(close(ease_out_quad(0.5), 0.75));
    assert!(close(ease_out_expo(0.0), 0.0));
    assert!(close(ease_out_expo(1.0), 1.0));
    assert!(ease_out_expo(0.3) > ease_out_quad(0.3));
}

#[test]
fn window_animations_use_gnome_shell_timings() {
    assert_eq!(Effect::Open.duration(1.0), Duration::from_millis(150));
    assert_eq!(Effect::OpenDialog.duration(1.0), Duration::from_millis(100));
    assert_eq!(Effect::Close.duration(1.0), Duration::from_millis(150));
    assert_eq!(Effect::CloseDialog.duration(1.0), Duration::from_millis(100));
    let target = Point::from((0.0, 0.0));
    assert_eq!(Effect::Minimize { target }.duration(1.0), Duration::from_millis(400));
    assert_eq!(Effect::Resize { from: window() }.duration(1.0), Duration::from_millis(250));
    assert_eq!(Effect::Open.duration(1.5), Duration::from_millis(225));
}

#[test]
fn a_new_window_grows_from_its_bottom_edge_and_fades_in() {
    let start = Effect::Open.look(window(), 0.0);
    assert_eq!(start.alpha, 0.0);
    let (top_left, bottom_right) = corners(&start, window());
    assert!(close(bottom_right.y, 700.0));
    assert!(close(top_left.y, 700.0 - 600.0 * 0.05));
    assert!(close(bottom_right.x - top_left.x, 800.0 * 0.01));
    assert!(Effect::Open.look(window(), 1.0).is_identity());
}

#[test]
fn a_closing_window_shrinks_to_eighty_percent_around_its_centre_and_vanishes() {
    let end = Effect::Close.look(window(), 1.0);
    assert_eq!(end.alpha, 0.0);
    let (top_left, bottom_right) = corners(&end, window());
    assert!(close(bottom_right.x - top_left.x, 640.0));
    assert!(close((top_left.x + bottom_right.x) / 2.0, 500.0));
    assert!(close((top_left.y + bottom_right.y) / 2.0, 400.0));
}

#[test]
fn a_closing_dialog_folds_up_without_fading() {
    let middle = Effect::CloseDialog.look(window(), 0.5);
    assert_eq!(middle.alpha, 1.0);
    assert_eq!(middle.scale.0, 1.0);
    assert!(middle.scale.1 < 1.0);
}

#[test]
fn a_minimized_window_flies_into_the_taskbar_and_comes_back_from_it() {
    let target = Point::from((640.0, 800.0));
    let end = Effect::Minimize { target }.look(window(), 1.0);
    let (top_left, bottom_right) = corners(&end, window());
    assert!(close(top_left.x, 640.0) && close(top_left.y, 800.0));
    assert!(close(bottom_right.x, 640.0) && close(bottom_right.y, 800.0));
    let start = Effect::Unminimize { source: target }.look(window(), 0.0);
    assert_eq!(corners(&start, window()), corners(&end, window()));
    assert!(Effect::Unminimize { source: target }.look(window(), 1.0).is_identity());
}

#[test]
fn a_maximizing_window_starts_at_its_old_size_and_glides_to_the_new_one() {
    let old = window();
    let new = Rectangle::new(Point::from((0, 0)), Size::from((1920, 1040)));
    let start = Effect::Resize { from: old }.look(new, 0.0);
    let (top_left, bottom_right) = corners(&start, new);
    assert!(close(top_left.x, 100.0) && close(top_left.y, 100.0));
    assert!(close(bottom_right.x, 900.0) && close(bottom_right.y, 700.0));
    assert!(Effect::Resize { from: old }.look(new, 1.0).is_identity());

    let ghost_end = Effect::ResizeGhost { to: new }.look(old, 1.0);
    let (top_left, bottom_right) = corners(&ghost_end, old);
    assert!(close(top_left.x, 0.0) && close(bottom_right.x, 1920.0) && close(bottom_right.y, 1040.0));
    assert_eq!(ghost_end.alpha, 0.0);
}

#[test]
fn an_animation_is_finished_once_its_time_is_up() {
    let start = Instant::now();
    let running = Running::new(Effect::Close, start, 1.0);
    assert!(!running.finished(start + CLOSE_WINDOW / 2));
    assert!(running.finished(start + CLOSE_WINDOW));
    assert!(close(progress(start, SHOW_WINDOW, start + SHOW_WINDOW * 2), 1.0));
    assert!(close(progress(start, Duration::ZERO, start), 1.0));
    assert!(MINIMIZE_WINDOW > SHOW_WINDOW);
}

#[test]
fn a_parent_window_dims_slowly_behind_a_dialog_and_brightens_faster_when_it_closes() {
    let start = Instant::now();
    let dim = Dim { dimmed: false, start, from: 0.0 }.toward(true, start, true);
    assert_eq!(dim.level(start), 0.0);
    assert!(close(dim.level(start + Duration::from_millis(500)) as f64, 1.0));
    let undim = dim.toward(false, start + Duration::from_millis(500), true);
    assert!(close(undim.level(start + Duration::from_millis(750)) as f64, 0.0));
    let instant = Dim { dimmed: false, start, from: 0.0 }.toward(true, start, false);
    assert_eq!(instant.from, 1.0);
}

#[test]
fn a_window_dragged_out_of_maximized_shrinks_toward_the_pointer_and_follows_it() {
    let restored = Rectangle::new(Point::from((300, 50)), Size::from((800, 600)));
    let shrink = Effect::Shrink {
        start_scale: (2.4, 1.7),
        anchor: (0.5, 0.05),
    };
    let start = shrink.look(restored, 0.0);
    let grab = Point::from((300.0 + 400.0, 50.0 + 30.0));
    assert_eq!(start.apply(grab), grab);
    let (top_left, bottom_right) = corners(&start, restored);
    assert!(close(bottom_right.x - top_left.x, 800.0 * 2.4));
    assert!(shrink.look(restored, 1.0).is_identity());

    let moved = Rectangle::new(Point::from((500, 200)), Size::from((800, 600)));
    let later = shrink.look(moved, 0.5);
    let grab_moved = Point::from((500.0 + 400.0, 200.0 + 30.0));
    assert_eq!(later.apply(grab_moved), grab_moved);
}

#[test]
fn a_tiled_window_sent_to_the_other_half_glides_at_once_instead_of_waiting_for_a_resize() {
    let left = Rectangle::new((0, 0).into(), (960, 1080).into());
    let right = Rectangle::new((960, 0).into(), (960, 1080).into());
    assert!(resize_animation_ready(left, right, false));
    assert!(!resize_animation_ready(left, right, true));
    assert!(!resize_animation_ready(left, left, false));
    let maximized = Rectangle::new((0, 0).into(), (1920, 1080).into());
    assert!(resize_animation_ready(left, maximized, true));
}
