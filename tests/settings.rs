use super::{
    CUSTOM_KEYBINDING_PATH, CUSTOM_KEYBINDING_SCHEMA_ID, CompositorSettings,
    FractionalScalingMode, GLIB_TEST_LOCK, KEYBINDINGS_SCHEMA_ID, OutputModeSettings,
    PointerAccelProfile, SCHEMA_ID, find_compiled_schema, is_valid_custom_id, parse_hex_color,
    resolve_effective_scale, validate_output_scale,
};
use crate::core::keybindings::{Action, Binding};
use gio::{
    Settings,
    prelude::{SettingsExt, SettingsExtManual},
};
use smithay::input::keyboard::Keysym;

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
fn default_keybindings_cover_every_action_but_fullscreen() {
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
fn close_window_has_two_default_shortcuts() {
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
fn custom_keybindings_are_read_from_their_own_settings_path() {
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
fn window_placement_defaults_to_center_and_follows_the_setting() {
    use crate::core::placement::PlacementPolicy;
    let (settings, _) = memory_settings();
    assert_eq!(settings.window_placement(), PlacementPolicy::Center);

    settings.settings.set_string("window-placement", "cascade").unwrap();
    assert_eq!(settings.window_placement(), PlacementPolicy::Cascade);
}

#[test]
fn attach_modal_dialogs_defaults_to_true_and_follows_the_setting() {
    let (settings, _) = memory_settings();
    assert!(settings.attach_modal_dialogs());

    settings
        .settings
        .set_boolean("attach-modal-dialogs", false)
        .unwrap();
    assert!(!settings.attach_modal_dialogs());
}

#[test]
fn vt_switching_and_keyboard_settings_follow_schema_values() {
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
fn workspace_count_defaults_to_one_and_follows_the_setting() {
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
fn edge_snapping_and_pointer_settings_follow_schema_values() {
    let (settings, _) = memory_settings();
    assert!(settings.edge_snapping());
    let defaults = settings.pointer();
    assert!(defaults.tap_to_click);
    assert!(!defaults.natural_scroll);
    assert_eq!(defaults.speed, 0.0);
    assert_eq!(defaults.accel_profile, PointerAccelProfile::Adaptive);
    assert!(!defaults.left_handed);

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

    assert!(!settings.edge_snapping());
    let updated = settings.pointer();
    assert!(!updated.tap_to_click);
    assert!(updated.natural_scroll);
    assert_eq!(updated.speed, 0.5);
    assert_eq!(updated.accel_profile, PointerAccelProfile::Flat);
    assert!(updated.left_handed);
}


#[test]
fn parses_fallback_color_as_normalized_rgb() {
    assert_eq!(
        parse_hex_color("#102AFF").unwrap(),
        [16.0 / 255.0, 42.0 / 255.0, 1.0, 1.0]
    );
}

#[test]
fn rejects_invalid_fallback_colors() {
    assert!(parse_hex_color("102AFF").is_err());
    assert!(parse_hex_color("#12GGFF").is_err());
    assert!(parse_hex_color("#11223344").is_err());
}

#[test]
fn output_mode_settings_match_only_configured_fields() {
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
fn validates_output_scale_range() {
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
fn disabling_fractional_scaling_on_fractional_or_75_percent_falls_back_safely_to_default() {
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
