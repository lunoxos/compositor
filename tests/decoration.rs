use super::layout::{
    BUTTON_GAP, BUTTON_SIZE, TITLEBAR_PADDING, titlebar_layout, titlebar_text,
};
use crate::core::settings::{
    TitlePosition, TitleSource, TitlebarButton, TitlebarSettings,
};
use smithay::utils::{Point, Rectangle};

fn settings() -> TitlebarSettings {
    TitlebarSettings {
        left_buttons: vec![],
        right_buttons: vec![
            TitlebarButton::Minimize,
            TitlebarButton::Maximize,
            TitlebarButton::Close,
        ],
        title_position: TitlePosition::Center,
        title_source: TitleSource::Title,
        font: "Sans 10".to_string(),
        active_color: [0.2, 0.2, 0.2, 1.0],
        inactive_color: [0.1, 0.1, 0.1, 1.0],
        title_color: [1.0, 1.0, 1.0, 1.0],
        inactive_title_color: [0.6, 0.6, 0.6, 1.0],
        border_color: [0.0, 0.0, 0.0, 1.0],
        close_button: None,
    }
}

fn bar() -> Rectangle<i32, smithay::utils::Logical> {
    Rectangle::new(Point::from((100, 200)), (800, 32).into())
}

fn button_x(layout: &super::layout::TitlebarLayout) -> Vec<i32> {
    layout.buttons.iter().map(|(_, rect)| rect.loc.x).collect()
}

#[test]
fn default_layout_puts_the_buttons_on_the_right_and_centers_the_title() {
    let layout = titlebar_layout(bar(), &settings());

    assert_eq!(
        button_x(&layout),
        vec![826, 826 + BUTTON_SIZE + BUTTON_GAP, 826 + 2 * (BUTTON_SIZE + BUTTON_GAP)]
    );
    assert_eq!(
        layout.buttons[0].1,
        Rectangle::new(Point::from((826, 207)), (18, 18).into())
    );
    assert_eq!(
        layout.title_slot,
        Rectangle::new(
            Point::from((108, 200)),
            (818 - 108, 32).into()
        )
    );
    for (_, rect) in &layout.buttons {
        assert!(layout.title_slot.size.w > 0);
        assert!(rect.loc.x >= layout.title_slot.loc.x + layout.title_slot.size.w);
    }
}

#[test]
fn placing_buttons_on_the_left_moves_the_title_to_the_right_of_them() {
    let mut settings = settings();
    settings.right_buttons.clear();
    settings.left_buttons = vec![
        TitlebarButton::Minimize,
        TitlebarButton::Maximize,
        TitlebarButton::Close,
    ];
    let layout = titlebar_layout(bar(), &settings);

    assert_eq!(button_x(&layout)[0], 100 + TITLEBAR_PADDING);
    let last = &layout.buttons[2].1;
    assert_eq!(last.loc.x + last.size.w, 100 + TITLEBAR_PADDING + 66);
    assert_eq!(
        layout.title_slot,
        Rectangle::new(
            Point::from((108 + 66 + TITLEBAR_PADDING, 200)),
            (710, 32).into()
        )
    );
}

#[test]
fn hiding_the_title_leaves_the_buttons_where_they_are() {
    let mut settings = settings();
    settings.title_position = TitlePosition::Hidden;
    let layout = titlebar_layout(bar(), &settings);

    assert_eq!(layout.title_slot.size.w, 0);
    assert_eq!(button_x(&layout), vec![826, 850, 874]);
}

#[test]
fn hiding_buttons_gives_the_title_the_whole_bar() {
    let mut settings = settings();
    settings.right_buttons.clear();
    let layout = titlebar_layout(bar(), &settings);

    assert!(layout.buttons.is_empty());
    assert_eq!(
        layout.title_slot,
        Rectangle::new(Point::from((108, 200)), (784, 32).into())
    );
}

#[test]
fn button_order_and_visibility_follow_the_setting() {
    let mut settings = settings();
    settings.right_buttons = vec![TitlebarButton::Close];
    let layout = titlebar_layout(bar(), &settings);

    assert_eq!(layout.buttons.len(), 1);
    assert_eq!(layout.buttons[0].0, TitlebarButton::Close);
    assert_eq!(layout.buttons[0].1.loc.x, 874);

    settings.right_buttons = vec![TitlebarButton::Close, TitlebarButton::Minimize];
    let reordered = titlebar_layout(bar(), &settings);
    assert_eq!(
        reordered.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(),
        vec![TitlebarButton::Close, TitlebarButton::Minimize]
    );
}

#[test]
fn title_text_follows_the_configured_source() {
    let mut settings = settings();
    assert_eq!(titlebar_text(&settings, Some("Terminal"), Some("foot")), "Terminal");

    settings.title_source = TitleSource::AppName;
    assert_eq!(titlebar_text(&settings, Some("Terminal"), Some("foot")), "foot");

    settings.title_source = TitleSource::Both;
    assert_eq!(
        titlebar_text(&settings, Some("Terminal"), Some("foot")),
        "Terminal — foot"
    );
    assert_eq!(titlebar_text(&settings, Some(""), Some("foot")), "foot");
    assert_eq!(titlebar_text(&settings, Some("  "), Some("foot")), "foot");
}

#[test]
fn title_source_names_round_trip() {
    for source in [TitleSource::Title, TitleSource::AppName, TitleSource::Both] {
        let name = match source {
            TitleSource::Title => "title",
            TitleSource::AppName => "app-name",
            TitleSource::Both => "both",
        };
        assert_eq!(TitleSource::from_name(name), Some(source));
    }
    for button in [
        TitlebarButton::Minimize,
        TitlebarButton::Maximize,
        TitlebarButton::Close,
    ] {
        assert_eq!(TitlebarButton::from_name(button.name()), Some(button));
    }
    assert_eq!(TitlebarButton::from_name("nonsense"), None);
}

mod titlebar_transitions {
    use super::super::titlebar_fade;
    use crate::{core::settings::TitlebarButton, frames::gtk_frames::FrameRequest};
    use std::time::Duration;

    fn titlebar() -> FrameRequest {
        FrameRequest {
            width: 800,
            scale: 1,
            active: true,
            maximized: false,
            tiled: false,
            hovered: None,
            pressed: None,
            title: "Files".into(),
        }
    }

    #[test]
    fn hovering_a_button_fades_its_highlight_in_like_adwaita_but_leaving_drops_it_at_once() {
        let hovered = FrameRequest {
            hovered: Some(TitlebarButton::Close),
            ..titlebar()
        };
        assert_eq!(titlebar_fade(&titlebar(), &hovered), Duration::from_millis(500));
        assert_eq!(titlebar_fade(&hovered, &titlebar()), Duration::ZERO);
    }

    #[test]
    fn pressing_and_focus_changes_fade_over_two_hundred_milliseconds() {
        let pressed = FrameRequest {
            pressed: Some(TitlebarButton::Maximize),
            ..titlebar()
        };
        let backdrop = FrameRequest {
            active: false,
            ..titlebar()
        };
        assert_eq!(titlebar_fade(&titlebar(), &pressed), Duration::from_millis(200));
        assert_eq!(titlebar_fade(&pressed, &titlebar()), Duration::from_millis(200));
        assert_eq!(titlebar_fade(&titlebar(), &backdrop), Duration::from_millis(200));
    }

    #[test]
    fn a_new_title_or_width_appears_at_once() {
        let renamed = FrameRequest {
            title: "Downloads".into(),
            width: 900,
            ..titlebar()
        };
        assert_eq!(titlebar_fade(&titlebar(), &renamed), Duration::ZERO);
    }
}
