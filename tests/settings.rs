use super::{
    CUSTOM_KEYBINDING_PATH, CUSTOM_KEYBINDING_SCHEMA_ID, CompositorSettings,
    FractionalScalingMode, GLIB_TEST_LOCK, KEYBINDINGS_SCHEMA_ID, OutputModeSettings,
    PointerAccelProfile, SCHEMA_ID, TitlePosition, TitleSource, find_compiled_schema, find_schema,
    is_valid_custom_id, parse_hex_color, resolve_effective_scale, resolve_titlebar_font,
    validate_output_scale,
};
use crate::core::keybindings::{Action, Binding};
use gio::{
    Settings,
    prelude::{SettingsExt, SettingsExtManual},
};
use smithay::input::keyboard::Keysym;
use std::rc::Rc;

struct TestSettings {
    inner: CompositorSettings,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl std::ops::Deref for TestSettings {
    type Target = CompositorSettings;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for TestSettings {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

fn test_schema(id: &str) -> gio::SettingsSchema {
    find_compiled_schema(id, None).unwrap()
}

fn memory_settings() -> (TestSettings, gio::SettingsBackend) {
    let guard = GLIB_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let backend = gio::functions::memory_settings_backend_new();
    let settings = |id: &str, path: Option<&str>| {
        Settings::new_full(&test_schema(id), Some(&backend), path)
    };
    let loaded = CompositorSettings::from_settings(
        settings(SCHEMA_ID, None),
        settings(KEYBINDINGS_SCHEMA_ID, None),
        test_schema(CUSTOM_KEYBINDING_SCHEMA_ID),
        Some(backend.clone()),
    );
    (
        TestSettings {
            inner: loaded,
            _guard: guard,
        },
        backend,
    )
}

fn pressed(settings: &CompositorSettings, key: Keysym, logo: bool, alt: bool) -> Option<Binding> {
    settings
        .keybindings()
        .find(key, logo, false, alt, false)
        .cloned()
}

#[test]
fn every_shortcut_except_fullscreen_works_out_of_the_box() {
    let (settings, _) = memory_settings();

    let bound = |action| {
        let defaults = settings.keybinding_settings.default_value(action).unwrap();
        defaults.n_children() > 0
    };
    assert!(bound(Action::Terminal.key()));
    assert!(bound(Action::Quit.key()));
    assert!(!bound(Action::FullscreenWindow.key()));
    assert_eq!(
        pressed(&settings, Keysym::Return, true, false),
        Some(Binding::Action(Action::Terminal))
    );
}

#[test]
fn super_q_and_alt_f4_both_close_the_window() {
    let (settings, _) = memory_settings();

    let close = Some(Binding::Action(Action::CloseWindow));
    assert_eq!(pressed(&settings, Keysym::q, true, false), close);
    assert_eq!(pressed(&settings, Keysym::F4, false, true), close);
}

#[test]
fn a_changed_shortcut_applies_without_a_restart() {
    let (mut settings, _) = memory_settings();
    settings
        .keybinding_settings
        .set_strv("close-window", ["<Super>w"].as_slice())
        .unwrap();

    settings.poll();

    let close = Some(Binding::Action(Action::CloseWindow));
    assert_eq!(pressed(&settings, Keysym::w, true, false), close);
    assert_eq!(pressed(&settings, Keysym::q, true, false), None);
}

#[test]
fn a_bad_shortcut_does_not_break_the_others() {
    let (mut settings, _) = memory_settings();
    settings
        .keybinding_settings
        .set_strv("close-window", ["<Meta>nonsense", "<Super>w"].as_slice())
        .unwrap();

    settings.poll();

    assert!(pressed(&settings, Keysym::w, true, false).is_some());
    assert!(pressed(&settings, Keysym::Return, true, false).is_some());
}

#[test]
fn custom_shortcuts_launch_their_command_and_follow_edits_live() {
    let (mut settings, backend) = memory_settings();
    let custom = Settings::new_full(
        &test_schema(CUSTOM_KEYBINDING_SCHEMA_ID),
        Some(&backend),
        Some(&format!("{CUSTOM_KEYBINDING_PATH}browser/")),
    );
    custom.set_string("command", "firefox --private-window").unwrap();
    custom.set_strv("binding", ["<Super>b"].as_slice()).unwrap();
    settings
        .keybinding_settings
        .set_strv("custom-list", ["browser"].as_slice())
        .unwrap();

    settings.poll();

    assert_eq!(
        pressed(&settings, Keysym::b, true, false),
        Some(Binding::Command("firefox --private-window".into()))
    );

    custom.set_strv("binding", ["<Super>n"].as_slice()).unwrap();
    settings.poll();
    assert_eq!(pressed(&settings, Keysym::b, true, false), None);
    assert!(pressed(&settings, Keysym::n, true, false).is_some());
}

#[test]
fn a_custom_keybinding_with_an_unsafe_id_is_ignored_instead_of_crashing() {
    let (mut settings, _) = memory_settings();
    settings
        .keybinding_settings
        .set_strv("custom-list", ["../escape", "", "has space"].as_slice())
        .unwrap();

    settings.poll();

    assert!(!is_valid_custom_id("../escape"));
    assert!(is_valid_custom_id("custom-0_a"));
    assert!(pressed(&settings, Keysym::Return, true, false).is_some());
}

#[test]
fn new_windows_open_centered_unless_the_user_picks_another_placement() {
    use crate::core::placement::PlacementPolicy;
    let (settings, _) = memory_settings();
    assert_eq!(settings.window_placement(), PlacementPolicy::Center);

    settings.settings.set_string("window-placement", "cascade").unwrap();
    assert_eq!(settings.window_placement(), PlacementPolicy::Cascade);
}

#[test]
fn dialogs_stay_attached_to_their_parent_unless_turned_off() {
    let (settings, _) = memory_settings();
    assert!(settings.attach_modal_dialogs());

    settings
        .settings
        .set_boolean("attach-modal-dialogs", false)
        .unwrap();
    assert!(!settings.attach_modal_dialogs());
}

#[test]
fn keyboard_layout_repeat_and_ctrl_alt_f_keys_follow_the_settings() {
    let (settings, _) = memory_settings();
    assert!(settings.allow_vt_switching());
    let defaults = settings.keyboard();
    assert_eq!(defaults.layout, "");
    assert_eq!(defaults.options, None);
    assert_eq!(defaults.repeat_delay, 200);
    assert_eq!(defaults.repeat_rate, 25);

    settings
        .settings
        .set_boolean("allow-vt-switching", false)
        .unwrap();
    settings.settings.set_string("xkb-layout", "us,gr").unwrap();
    settings
        .settings
        .set_string("xkb-options", "grp:alt_shift_toggle")
        .unwrap();
    settings
        .settings
        .set_uint("keyboard-repeat-delay", 350)
        .unwrap();
    settings.settings.set_uint("keyboard-repeat-rate", 40).unwrap();

    assert!(!settings.allow_vt_switching());
    let updated = settings.keyboard();
    assert_eq!(updated.layout, "us,gr");
    assert_eq!(updated.options.as_deref(), Some("grp:alt_shift_toggle"));
    assert_eq!(updated.repeat_delay, 350);
    assert_eq!(updated.repeat_rate, 40);
}

#[test]
fn workspace_count_starts_at_one_and_collapses_to_one_when_disabled() {
    let (settings, _) = memory_settings();
    assert!(settings.workspaces_enabled());
    assert_eq!(settings.workspace_count(), 1);

    settings.settings.set_uint("workspace-count", 3).unwrap();
    assert_eq!(settings.workspace_count(), 3);

    settings
        .settings
        .set_boolean("workspaces-enabled", false)
        .unwrap();
    assert!(!settings.workspaces_enabled());
    assert_eq!(settings.workspace_count(), 1);
}

#[test]
fn touchpad_and_edge_snapping_settings_apply_after_a_change() {
    let (mut settings, _) = memory_settings();
    assert!(settings.drag().edge_snapping);
    let defaults = settings.pointer();
    assert!(defaults.tap_to_click);
    assert!(!defaults.natural_scroll);
    assert_eq!(defaults.speed, 0.0);
    assert_eq!(defaults.accel_profile, PointerAccelProfile::Adaptive);
    assert!(!defaults.left_handed);
    assert!(!defaults.middle_click_emulation);

    settings.settings.set_boolean("edge-snapping", false).unwrap();
    settings.settings.set_boolean("tap-to-click", false).unwrap();
    settings.settings.set_boolean("natural-scroll", true).unwrap();
    settings.settings.set_double("pointer-speed", 0.5).unwrap();
    settings
        .settings
        .set_string("pointer-accel-profile", "flat")
        .unwrap();
    settings
        .settings
        .set_boolean("left-handed-pointer", true)
        .unwrap();
    settings
        .settings
        .set_boolean("middle-click-emulation", true)
        .unwrap();

    settings.poll();
    assert!(!settings.drag().edge_snapping);
    let updated = settings.pointer();
    assert!(!updated.tap_to_click);
    assert!(updated.natural_scroll);
    assert_eq!(updated.speed, 0.5);
    assert_eq!(updated.accel_profile, PointerAccelProfile::Flat);
    assert!(updated.left_handed);
    assert!(updated.middle_click_emulation);
}


#[test]
fn background_color_hex_codes_become_the_exact_rgb_values() {
    assert_eq!(
        parse_hex_color("#102AFF").unwrap(),
        [16.0 / 255.0, 42.0 / 255.0, 1.0, 1.0]
    );
}

#[test]
fn background_color_typos_are_rejected_instead_of_rendering_garbage() {
    assert!(parse_hex_color("102AFF").is_err());
    assert!(parse_hex_color("#12GGFF").is_err());
    assert!(parse_hex_color("#11223344").is_err());
}

#[test]
fn a_requested_resolution_matches_any_refresh_rate_when_none_is_set() {
    let requested = OutputModeSettings {
        width: 1920,
        height: 1080,
        refresh_rate: 0,
    };

    assert!(requested.matches_mode(1920, 1080, 60));
    assert!(!requested.matches_mode(1280, 1080, 60));
    assert!(OutputModeSettings {
        width: 0,
        height: 0,
        refresh_rate: 0,
    }
    .uses_preferred_mode());
}

#[test]
fn display_scale_outside_75_to_200_percent_is_refused() {
    assert_eq!(validate_output_scale(0.75).unwrap(), 0.75);
    assert_eq!(validate_output_scale(1.0).unwrap(), 1.0);
    assert_eq!(validate_output_scale(1.25).unwrap(), 1.25);
    assert_eq!(validate_output_scale(1.5).unwrap(), 1.5);
    assert_eq!(validate_output_scale(1.75).unwrap(), 1.75);
    assert_eq!(validate_output_scale(2.0).unwrap(), 2.0);
    assert!(validate_output_scale(0.0).is_err());
    assert!(validate_output_scale(4.5).is_err());
    assert!(validate_output_scale(f64::NAN).is_err());
}

#[test]
fn turning_off_fractional_scaling_rounds_to_a_safe_whole_scale() {
    assert_eq!(resolve_effective_scale(true, 0.75), 0.75);
    assert_eq!(resolve_effective_scale(false, 0.75), 1.0);
    assert_eq!(resolve_effective_scale(false, 1.25), 1.0);
    assert_eq!(resolve_effective_scale(false, 1.5), 1.0);
    assert_eq!(resolve_effective_scale(false, 2.0), 2.0);

    let (settings, _) = memory_settings();
    settings.settings.set_double("output-scale", 0.75).unwrap();
    assert_eq!(settings.output_scale(), 0.75);

    settings
        .settings
        .set_boolean("enable-fractional-scaling", false)
        .unwrap();
    let resolved = settings.output_scale_settings();
    assert!(!resolved.enable_fractional_scaling);
    assert_eq!(resolved.effective_scale, 1.0);
    assert!(matches!(
        resolved.smithay_scale(),
        smithay::output::Scale::Integer(1)
    ));

    settings
        .settings
        .set_string("fractional-scaling-mode", "scale-up")
        .unwrap();
    settings
        .settings
        .set_boolean("enable-fractional-scaling", true)
        .unwrap();
    settings.settings.set_double("output-scale", 1.5).unwrap();
    let scale_up = settings.output_scale_settings();
    assert_eq!(scale_up.mode, FractionalScalingMode::ScaleUp);
    assert_eq!(scale_up.non_fractional_scale(), 1);

    settings
        .settings
        .set_string("fractional-scaling-mode", "scale-down")
        .unwrap();
    assert_eq!(settings.output_scale_settings().non_fractional_scale(), 2);
}

#[test]
fn disable_server_side_decorations_is_off_by_default_and_applies_after_a_change() {
    let (mut settings, _) = memory_settings();
    assert!(!settings.disable_server_side_decorations());

    settings
        .settings
        .set_boolean("disable-server-side-decorations", true)
        .unwrap();
    settings.poll();
    assert!(settings.disable_server_side_decorations());
}

#[test]
fn window_shadows_are_on_by_default_and_can_be_switched_off_live() {
    let (mut settings, _) = memory_settings();
    assert!(!settings.disable_window_shadows());

    settings.settings.set_boolean("disable-window-shadows", true).unwrap();
    settings.poll();
    assert!(settings.disable_window_shadows());
}

#[test]
fn settings_are_not_reloaded_when_nothing_changed() {
    let (mut settings, _) = memory_settings();
    settings.poll();
    assert!(!settings.poll());

    settings.settings.set_uint("drag-threshold", 10).unwrap();
    assert!(settings.poll());
    assert!(!settings.poll());
}

#[test]
fn unrelated_setting_changes_do_not_force_titlebars_to_be_redrawn() {
    let (mut settings, _) = memory_settings();
    let before = settings.titlebar();
    settings.settings.set_uint("workspace-count", 4).unwrap();
    settings.poll();
    assert!(Rc::ptr_eq(&before, &settings.titlebar()));
}

#[test]
fn titlebar_title_position_source_and_font_apply_after_a_change() {
    let (mut settings, _) = memory_settings();
    let defaults = settings.titlebar();
    assert_eq!(defaults.title_position, TitlePosition::Center);
    assert_eq!(defaults.title_source, TitleSource::Title);

    settings
        .settings
        .set_string("titlebar-title-position", "left")
        .unwrap();
    settings
        .settings
        .set_string("titlebar-title-source", "both")
        .unwrap();
    settings.settings.set_string("titlebar-font", "Cantarell Bold 11").unwrap();
    settings.poll();

    let updated = settings.titlebar();
    assert!(!Rc::ptr_eq(&defaults, &updated));
    assert_eq!(updated.title_position, TitlePosition::Left);
    assert_eq!(updated.title_source, TitleSource::Both);
    assert_eq!(updated.font, "Cantarell Bold 11");
}

#[test]
fn titlebar_font_falls_back_to_the_gnome_font_then_to_sans() {
    assert_eq!(resolve_titlebar_font("Inter 12", Some("Cantarell 11")), "Inter 12");
    assert_eq!(resolve_titlebar_font("", Some("Cantarell 11")), "Cantarell 11");
    assert_eq!(resolve_titlebar_font("   ", Some("  ")), "Sans 10");
    assert_eq!(resolve_titlebar_font("", None), "Sans 10");
}

#[test]
fn drag_threshold_and_unmaximize_on_drag_apply_after_a_change() {
    let (mut settings, _) = memory_settings();
    assert_eq!(settings.drag().threshold, 38.0);
    assert!(settings.drag().unmaximize_on_drag);

    settings.settings.set_uint("drag-threshold", 0).unwrap();
    settings
        .settings
        .set_boolean("unmaximize-on-drag", false)
        .unwrap();
    settings.poll();
    assert_eq!(settings.drag().threshold, 0.0);
    assert!(!settings.drag().unmaximize_on_drag);
}

#[test]
fn a_typo_in_the_background_color_shows_black_instead_of_crashing() {
    let (mut settings, _) = memory_settings();
    settings.settings.set_string("fallback-color", "#zzzzzz").unwrap();
    settings.poll();
    assert_eq!(settings.fallback_color(), [0.0, 0.0, 0.0, 1.0]);

    settings.settings.set_string("fallback-color", "#FF0000").unwrap();
    settings.poll();
    assert_eq!(settings.fallback_color(), [1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn a_stale_system_wide_schema_never_shadows_the_one_built_with_the_compositor() {
    let _guard = GLIB_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let built = test_schema(SCHEMA_ID);
    let loaded = find_schema(SCHEMA_ID).unwrap();
    let mut built_keys: Vec<String> = built.list_keys().iter().map(|key| key.to_string()).collect();
    let mut loaded_keys: Vec<String> = loaded.list_keys().iter().map(|key| key.to_string()).collect();
    built_keys.sort();
    loaded_keys.sort();
    assert_eq!(loaded_keys, built_keys);
    assert!(loaded.has_key("disable-server-side-decorations"));
    assert!(loaded.has_key("screen-blank-timeout"));
}

#[test]
fn the_cursor_theme_and_size_come_from_the_desktop_wide_gnome_settings() {
    let (settings, _) = memory_settings();
    let Some(gnome) = settings.interface_settings.as_ref() else {
        return;
    };
    gnome.set_int("cursor-size", 48).unwrap();
    gnome.set_string("cursor-theme", "Adwaita").unwrap();
    gnome.set_string("gtk-theme", "Adwaita-dark").unwrap();
    let appearance = settings.appearance();
    assert_eq!(appearance.cursor_size, 48);
    assert_eq!(appearance.cursor_theme, "Adwaita");
    assert_eq!(appearance.gtk_theme, "Adwaita-dark");
}

#[test]
fn lunox_has_no_theme_settings_of_its_own_that_could_disagree_with_apps() {
    let schema = test_schema(SCHEMA_ID);
    for key in ["gtk-theme", "icon-theme", "cursor-theme", "cursor-size"] {
        assert!(!schema.has_key(key), "{key} must come from org.gnome.desktop.interface");
    }
}

#[test]
fn volume_brightness_and_playback_keys_work_out_of_the_box() {
    let (settings, _) = memory_settings();
    let cases = [
        (Keysym::XF86_AudioRaiseVolume, Action::VolumeUp),
        (Keysym::XF86_AudioLowerVolume, Action::VolumeDown),
        (Keysym::XF86_AudioMute, Action::VolumeMute),
        (Keysym::XF86_AudioMicMute, Action::MicMute),
        (Keysym::XF86_MonBrightnessUp, Action::BrightnessUp),
        (Keysym::XF86_MonBrightnessDown, Action::BrightnessDown),
        (Keysym::XF86_AudioPlay, Action::MediaPlayPause),
        (Keysym::XF86_AudioPause, Action::MediaPlayPause),
        (Keysym::XF86_AudioNext, Action::MediaNext),
        (Keysym::XF86_AudioPrev, Action::MediaPrevious),
    ];
    for (key, action) in cases {
        assert_eq!(pressed(&settings, key, false, false), Some(Binding::Action(action)), "{key:?}");
    }
}

#[test]
fn every_kind_of_animation_is_on_by_default_at_gnome_speed() {
    let (settings, _) = memory_settings();
    let animation = settings.animation();
    assert!(animation.window_open() && animation.window_close());
    assert!(animation.window_minimize() && animation.window_resize());
    assert!(animation.dialog_effects() && animation.menu_effects() && animation.startup_effect());
    assert_eq!(animation.speed, 1.0);
}

#[test]
fn each_kind_of_animation_can_be_switched_off_on_its_own_or_all_at_once() {
    let (mut settings, _) = memory_settings();
    settings.settings.set_boolean("close-animation", false).unwrap();
    settings.poll();
    let animation = settings.animation();
    assert!(!animation.window_close());
    assert!(animation.window_open());

    settings.settings.set_boolean("window-animations", false).unwrap();
    settings.poll();
    assert!(!settings.animation().window_open());
    assert!(settings.animation().dialog_effects());

    settings.settings.set_boolean("animations", false).unwrap();
    settings.poll();
    assert!(!settings.animation().dialog_effects());
    assert!(!settings.animation().startup_effect());
}

#[test]
fn window_animation_speed_scales_gnome_timings() {
    let (mut settings, _) = memory_settings();
    settings.settings.set_string("window-animation-speed", "slower").unwrap();
    settings.poll();
    assert_eq!(settings.animation().speed, 1.5);
    settings.settings.set_string("window-animation-speed", "faster").unwrap();
    settings.poll();
    assert!((settings.animation().speed - 2.0 / 3.0).abs() < 1e-9);
}

#[test]
fn a_requested_debug_crash_is_cleared_before_it_happens_so_the_next_start_is_normal() {
    let (settings, _) = memory_settings();
    assert_eq!(settings.take_debug_crash(), None);
    settings.settings.set_string("debug-crash", "abort").unwrap();
    assert_eq!(settings.take_debug_crash().as_deref(), Some("abort"));
    assert_eq!(settings.settings.string("debug-crash"), "none");
    assert_eq!(settings.take_debug_crash(), None);
}
