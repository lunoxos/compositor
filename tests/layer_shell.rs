use super::exclusive_keyboard_layer;
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer};

#[test]
fn an_overlay_that_asks_for_the_keyboard_gets_it_before_anything_else() {
    let layers = [
        (Layer::Top, KeyboardInteractivity::None),
        (Layer::Top, KeyboardInteractivity::Exclusive),
        (Layer::Overlay, KeyboardInteractivity::Exclusive),
    ];
    assert_eq!(exclusive_keyboard_layer(&layers), Some(2));
    assert_eq!(exclusive_keyboard_layer(&layers[..2]), Some(1));
}

#[test]
fn panels_wallpapers_and_on_demand_surfaces_never_take_the_keyboard_by_themselves() {
    let layers = [
        (Layer::Background, KeyboardInteractivity::Exclusive),
        (Layer::Bottom, KeyboardInteractivity::Exclusive),
        (Layer::Top, KeyboardInteractivity::OnDemand),
        (Layer::Overlay, KeyboardInteractivity::None),
    ];
    assert_eq!(exclusive_keyboard_layer(&layers), None);
}
