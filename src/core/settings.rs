use crate::core::{
    keybindings::{Action, CustomKeybinding, Keybindings},
    placement::PlacementPolicy,
    window::MAX_WORKSPACE_COUNT,
};
use gio::{
    Settings, SettingsSchema, SettingsSchemaSource,
    prelude::{SettingsExt, SettingsExtManual},
};
use smithay::output::Scale;
use std::{cell::Cell, error::Error, io, rc::Rc};

const SCHEMA_ID: &str = "org.lunox.compositor";
const KEYBINDINGS_SCHEMA_ID: &str = "org.lunox.compositor.keybindings";
const CUSTOM_KEYBINDING_SCHEMA_ID: &str = "org.lunox.compositor.keybindings.custom-keybinding";
const CUSTOM_KEYBINDING_PATH: &str = "/org/lunox/compositor/keybindings/custom-keybindings/";

pub struct CompositorSettings {
    settings: Settings,
    keybinding_settings: Settings,
    custom_schema: SettingsSchema,
    /// Only set in tests, so every settings object shares one in-memory store.
    backend: Option<gio::SettingsBackend>,
    /// One per custom keybinding; kept alive so changes to them are noticed.
    custom_settings: Vec<Settings>,
    keybindings: Rc<Keybindings>,
    changed: Rc<Cell<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardSettings {
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: Option<String>,
    pub repeat_delay: i32,
    pub repeat_rate: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAccelProfile {
    Adaptive,
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSettings {
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub speed: f64,
    pub accel_profile: PointerAccelProfile,
    pub left_handed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FractionalScalingMode {
    ScaleDown,
    ScaleUp,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputScaleSettings {
    pub enable_fractional_scaling: bool,
    pub mode: FractionalScalingMode,
    pub requested_scale: f64,
    pub effective_scale: f64,
}

impl OutputScaleSettings {
    pub fn smithay_scale(self) -> Scale {
        if self.enable_fractional_scaling {
            Scale::Fractional(self.effective_scale)
        } else {
            Scale::Integer((self.effective_scale.round() as i32).max(1))
        }
    }

    /// Integer scale target for legacy non-fractional clients (`ceil` for scale-down, `floor` for scale-up).
    pub fn non_fractional_scale(self) -> i32 {
        let rounded = match self.mode {
            FractionalScalingMode::ScaleDown => self.effective_scale.ceil(),
            FractionalScalingMode::ScaleUp => self.effective_scale.floor(),
        };
        (rounded as i32).max(1)
    }

    pub fn preferred_client_scale(self) -> f64 {
        self.effective_scale
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputModeSettings {
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
}

impl OutputModeSettings {
    pub fn uses_preferred_mode(self) -> bool {
        self.width == 0 && self.height == 0 && self.refresh_rate == 0
    }

    pub fn matches_mode(self, width: u32, height: u32, refresh_rate: u32) -> bool {
        (self.width == 0 || self.width == width)
            && (self.height == 0 || self.height == height)
            && (self.refresh_rate == 0 || self.refresh_rate == refresh_rate)
    }
}

impl CompositorSettings {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        let backend = None::<&gio::SettingsBackend>;
        Ok(Self::from_settings(
            Settings::new_full(&find_schema(SCHEMA_ID)?, backend, None),
            Settings::new_full(&find_schema(KEYBINDINGS_SCHEMA_ID)?, backend, None),
            find_schema(CUSTOM_KEYBINDING_SCHEMA_ID)?,
            None,
        ))
    }

    fn from_settings(
        settings: Settings,
        keybinding_settings: Settings,
        custom_schema: SettingsSchema,
        backend: Option<gio::SettingsBackend>,
    ) -> Self {
        let changed = Rc::new(Cell::new(false));
        for watched in [&settings, &keybinding_settings] {
            let flag = changed.clone();
            watched.connect_changed(None, move |_, _| flag.set(true));
        }
        let mut loaded = Self {
            settings,
            keybinding_settings,
            custom_schema,
            backend,
            custom_settings: Vec::new(),
            keybindings: Rc::default(),
            changed,
        };
        loaded.reload_keybindings();
        loaded
    }

    /// Read every shortcut again, including the custom keybindings.
    fn reload_keybindings(&mut self) {
        let actions: Vec<_> = Action::ALL
            .iter()
            .map(|&action| (action, strings(&self.keybinding_settings, action.key())))
            .collect();

        self.custom_settings.clear();
        let mut customs = Vec::new();
        for id in strings(&self.keybinding_settings, "custom-list") {
            // The id becomes part of a settings path, which rejects most punctuation.
            if !is_valid_custom_id(&id) {
                tracing::warn!(%id, "ignoring custom keybinding with an invalid id");
                continue;
            }
            let path = format!("{CUSTOM_KEYBINDING_PATH}{id}/");
            let custom = Settings::new_full(&self.custom_schema, self.backend.as_ref(), Some(&path));
            let flag = self.changed.clone();
            custom.connect_changed(None, move |_, _| flag.set(true));
            customs.push(CustomKeybinding {
                id,
                command: custom.string("command").to_string(),
                shortcuts: strings(&custom, "binding"),
            });
            self.custom_settings.push(custom);
        }

        self.keybindings = Rc::new(Keybindings::build(&actions, &customs));
    }

    /// Re-read cached values if GSettings reported a change since the last call.
    fn reload_if_changed(&mut self) {
        if self.changed.replace(false) {
            self.reload_keybindings();
        }
    }

    /// Deliver pending GSettings notifications and apply them. GSettings signals
    /// run on the GLib main context, which the calloop event loop never iterates.
    pub fn poll(&mut self) {
        let context = gio::glib::MainContext::default();
        while context.iteration(false) {}
        self.reload_if_changed();
    }

    pub(crate) fn keybindings(&self) -> Rc<Keybindings> {
        self.keybindings.clone()
    }

    pub fn window_placement(&self) -> PlacementPolicy {
        let name = self.settings.string("window-placement");
        PlacementPolicy::from_name(&name).unwrap_or_else(|| {
            tracing::warn!(%name, "unknown window-placement; using center");
            PlacementPolicy::default()
        })
    }

    pub fn drag_threshold(&self) -> u32 {
        self.settings.uint("drag-threshold")
    }

    pub fn unmaximize_on_drag(&self) -> bool {
        self.settings.boolean("unmaximize-on-drag")
    }

    pub fn attach_modal_dialogs(&self) -> bool {
        self.settings.boolean("attach-modal-dialogs")
    }

    pub fn edge_snapping(&self) -> bool {
        self.settings.boolean("edge-snapping")
    }

    pub fn allow_vt_switching(&self) -> bool {
        self.settings.boolean("allow-vt-switching")
    }

    pub fn workspaces_enabled(&self) -> bool {
        self.settings.boolean("workspaces-enabled")
    }

    /// How many workspaces to create, clamped to the shortcuts the compositor binds.
    /// A single workspace when workspaces are disabled.
    pub fn workspace_count(&self) -> usize {
        if !self.workspaces_enabled() {
            return 1;
        }
        self.settings
            .uint("workspace-count")
            .clamp(1, MAX_WORKSPACE_COUNT as u32) as usize
    }

    pub fn keyboard(&self) -> KeyboardSettings {
        let options = self.settings.string("xkb-options");
        let options = options.trim();
        KeyboardSettings {
            model: self.settings.string("xkb-model").trim().to_string(),
            layout: self.settings.string("xkb-layout").trim().to_string(),
            variant: self.settings.string("xkb-variant").trim().to_string(),
            options: (!options.is_empty()).then(|| options.to_string()),
            repeat_delay: self.settings.uint("keyboard-repeat-delay").clamp(100, 2000) as i32,
            repeat_rate: self.settings.uint("keyboard-repeat-rate").clamp(1, 100) as i32,
        }
    }

    pub fn pointer(&self) -> PointerSettings {
        let raw_speed = self.settings.double("pointer-speed");
        let speed = if raw_speed.is_finite() {
            raw_speed.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let accel_profile = match self.settings.string("pointer-accel-profile").as_str() {
            "flat" => PointerAccelProfile::Flat,
            _ => PointerAccelProfile::Adaptive,
        };
        PointerSettings {
            tap_to_click: self.settings.boolean("tap-to-click"),
            natural_scroll: self.settings.boolean("natural-scroll"),
            speed,
            accel_profile,
            left_handed: self.settings.boolean("left-handed-pointer"),
        }
    }

    pub fn output_mode(&self) -> OutputModeSettings {
        OutputModeSettings {
            width: self.settings.uint("output-width"),
            height: self.settings.uint("output-height"),
            refresh_rate: self.settings.uint("output-refresh-rate"),
        }
    }

    pub fn output_scale_settings(&self) -> OutputScaleSettings {
        let enable_fractional_scaling = self.settings.boolean("enable-fractional-scaling");
        let mode = match self.settings.string("fractional-scaling-mode").as_str() {
            "scale-up" => FractionalScalingMode::ScaleUp,
            _ => FractionalScalingMode::ScaleDown,
        };
        let raw_scale = self.settings.double("output-scale");
        let requested_scale = validate_output_scale(raw_scale).unwrap_or(1.0);
        let effective_scale = resolve_effective_scale(enable_fractional_scaling, requested_scale);
        OutputScaleSettings {
            enable_fractional_scaling,
            mode,
            requested_scale,
            effective_scale,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn output_scale(&self) -> f64 {
        self.output_scale_settings().effective_scale
    }

    pub fn fallback_color(&self) -> [f32; 4] {
        parse_hex_color(&self.settings.string("fallback-color")).unwrap_or_else(|error| {
            tracing::warn!(%error, "invalid fallback-color; using black");
            [0.0, 0.0, 0.0, 1.0]
        })
    }
}

fn find_compiled_schema(
    id: &str,
    parent: Option<&SettingsSchemaSource>,
) -> Result<SettingsSchema, Box<dyn Error>> {
    let source = SettingsSchemaSource::from_directory(
        env!("LUCOMPOSITOR_SCHEMA_DIR"),
        parent,
        false,
    )?;
    Ok(source.lookup(id, true).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("GSettings schema {id} was not compiled"),
        )
    })?)
}

/// Prefer the installed schema (the one luconf edits); fall back to the schemas
/// compiled into the build directory so `cargo run` works before installing.
fn find_schema(id: &str) -> Result<SettingsSchema, Box<dyn Error>> {
    let default_source = SettingsSchemaSource::default();
    if let Some(schema) = default_source
        .as_ref()
        .and_then(|source| source.lookup(id, true))
    {
        return Ok(schema);
    }
    find_compiled_schema(id, default_source.as_ref())
}

fn strings(settings: &Settings, key: &str) -> Vec<String> {
    settings.strv(key).iter().map(|value| value.to_string()).collect()
}

fn is_valid_custom_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn resolve_effective_scale(enable_fractional_scaling: bool, requested_scale: f64) -> f64 {
    if enable_fractional_scaling {
        requested_scale
    } else if requested_scale >= 1.0 && (requested_scale - requested_scale.round()).abs() < 1e-6 {
        requested_scale.round()
    } else {
        // Fall back safely to 100% if fractional scaling is disabled on a fractional/<1.0 scale (e.g. 75%).
        1.0
    }
}

fn validate_output_scale(scale: f64) -> Result<f64, io::Error> {
    if !scale.is_finite() || !(0.5..=4.0).contains(&scale) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("output-scale must be between 0.5 and 4.0, got {scale}"),
        ));
    }
    Ok(scale)
}

fn parse_hex_color(value: &str) -> Result<[f32; 4], io::Error> {
    let bytes = value.as_bytes();
    if bytes.len() != 7
        || bytes[0] != b'#'
        || !bytes[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("fallback-color must be a #RRGGBB color, got {value:?}"),
        ));
    }

    let channel = |start| {
        u8::from_str_radix(&value[start..start + 2], 16)
            .map(|component| component as f32 / 255.0)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("fallback-color must be a #RRGGBB color, got {value:?}"),
                )
            })
    };

    Ok([channel(1)?, channel(3)?, channel(5)?, 1.0])
}

#[cfg(test)]
static GLIB_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
impl CompositorSettings {
    pub(crate) fn new_memory_for_test() -> (Self, std::sync::MutexGuard<'static, ()>) {
        let guard = GLIB_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let backend = gio::functions::memory_settings_backend_new();
        let schema = |id: &str| find_compiled_schema(id, None).unwrap();
        let loaded = Self::from_settings(
            Settings::new_full(&schema(SCHEMA_ID), Some(&backend), None),
            Settings::new_full(&schema(KEYBINDINGS_SCHEMA_ID), Some(&backend), None),
            schema(CUSTOM_KEYBINDING_SCHEMA_ID),
            Some(backend),
        );
        (loaded, guard)
    }

    pub(crate) fn set_output_scale_for_test(&self, scale: f64) {
        self.settings.set_double("output-scale", scale).unwrap();
    }
}

#[cfg(test)]
mod tests {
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

    /// Settings backed by memory, serialized across tests so GLib's global MainContext doesn't race.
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
            // Every default shortcut of the action is found in the table.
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

        // Editing the custom keybinding itself, not the list, also takes effect.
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
}
