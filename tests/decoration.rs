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
