use super::{RepaintOutcome, frame_clear_color, post_repaint, scene::visible_layers};
use smithay::wayland::shell::wlr_layer::Layer;

#[test]
fn apps_keep_animating_when_a_frame_has_nothing_new_to_draw() {
    for outcome in [RepaintOutcome::Submitted, RepaintOutcome::NoDamage] {
        let mut callbacks_sent = false;
        post_repaint(outcome, || callbacks_sent = true);
        assert!(callbacks_sent, "callbacks not sent for {outcome:?}");
    }
}

#[test]
fn a_failed_frame_does_not_tell_apps_it_was_shown() {
    let mut callbacks_sent = false;
    post_repaint(RepaintOutcome::Failed, || callbacks_sent = true);
    assert!(!callbacks_sent);
}

#[test]
fn fullscreen_video_has_black_bars_instead_of_the_wallpaper_color() {
    let fallback = [0.1, 0.2, 0.3, 1.0];
    assert_eq!(frame_clear_color(true, fallback), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(frame_clear_color(false, fallback), fallback);
}

#[test]
fn the_panel_is_hidden_and_unclickable_over_a_fullscreen_app() {
    assert_eq!(visible_layers(true, true), &[Layer::Overlay]);
    assert!(!visible_layers(true, false).contains(&Layer::Background));
}

#[test]
fn the_panel_and_wallpaper_are_shown_on_a_normal_desktop() {
    assert_eq!(visible_layers(false, true), &[Layer::Overlay, Layer::Top]);
    assert_eq!(visible_layers(false, false), &[Layer::Bottom, Layer::Background]);
}
