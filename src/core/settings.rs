use gio::{Settings, SettingsSchema, SettingsSchemaSource, prelude::SettingsExt};
use smithay::input::keyboard::{Keysym, xkb};
use std::{cell::Cell, error::Error, io, rc::Rc};

const SCHEMA_ID: &str = "org.lunox.compositor";

pub struct CompositorSettings {
    settings: Settings,
    shortcuts: ShortcutBindings,
    changed: Rc<Cell<bool>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Shortcut {
    key: Keysym,
    logo: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl Shortcut {
    pub(crate) fn matches(
        self,
        key: Keysym,
        logo: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> bool {
        same_keysym(self.key, key)
            && self.logo == logo
            && self.ctrl == ctrl
            && self.alt == alt
            && self.shift == shift
    }

    fn conflicts_with(self, other: Self) -> bool {
        same_keysym(self.key, other.key)
            && self.logo == other.logo
            && self.ctrl == other.ctrl
            && self.alt == other.alt
            && self.shift == other.shift
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ShortcutBindings {
    pub terminal: Option<Shortcut>,
    pub rebuild: Option<Shortcut>,
    pub quit: Option<Shortcut>,
    pub close_window: Option<Shortcut>,
    pub minimize_window: Option<Shortcut>,
    pub maximize_window: Option<Shortcut>,
    pub fullscreen_window: Option<Shortcut>,
}

impl ShortcutBindings {
    /// `get` returns the raw string stored under a shortcut key.
    fn from_values(get: impl Fn(&str) -> String) -> Result<Self, io::Error> {
        let parse = |name: &str| parse_shortcut(name, &get(name));
        let shortcuts = Self {
            terminal: parse("terminal-shortcut")?,
            rebuild: parse("rebuild-shortcut")?,
            quit: parse("quit-shortcut")?,
            close_window: parse("close-window-shortcut")?,
            minimize_window: parse("minimize-window-shortcut")?,
            maximize_window: parse("maximize-window-shortcut")?,
            fullscreen_window: parse("fullscreen-window-shortcut")?,
        };
        validate_shortcuts(&[
            ("terminal-shortcut", shortcuts.terminal),
            ("rebuild-shortcut", shortcuts.rebuild),
            ("close-window-shortcut", shortcuts.close_window),
            ("minimize-window-shortcut", shortcuts.minimize_window),
            ("maximize-window-shortcut", shortcuts.maximize_window),
            ("fullscreen-window-shortcut", shortcuts.fullscreen_window),
        ])?;
        Ok(shortcuts)
    }

    /// Bad user values must never stop a session from starting: use the schema defaults.
    fn load(settings: &Settings) -> Self {
        Self::from_values(|key| settings.string(key).to_string()).unwrap_or_else(|error| {
            tracing::warn!(%error, "invalid shortcut settings; using the defaults");
            let default = |key: &str| {
                settings
                    .default_value(key)
                    .and_then(|value| value.get::<String>())
                    .unwrap_or_default()
            };
            Self::from_values(default).unwrap_or_default()
        })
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
        let schema = find_schema()?;
        Ok(Self::from_settings(Settings::new_full(
            &schema,
            None::<&gio::SettingsBackend>,
            None,
        )))
    }

    fn from_settings(settings: Settings) -> Self {
        let changed = Rc::new(Cell::new(false));
        let flag = changed.clone();
        settings.connect_changed(None, move |_, _| flag.set(true));
        Self {
            shortcuts: ShortcutBindings::load(&settings),
            settings,
            changed,
        }
    }

    /// Re-read cached values if GSettings reported a change since the last call.
    fn reload_if_changed(&mut self) {
        if self.changed.replace(false) {
            self.shortcuts = ShortcutBindings::load(&self.settings);
        }
    }

    /// Deliver pending GSettings notifications and apply them. GSettings signals
    /// run on the GLib main context, which the calloop event loop never iterates.
    pub fn poll(&mut self) {
        let context = gio::glib::MainContext::default();
        while context.iteration(false) {}
        self.reload_if_changed();
    }

    pub(crate) fn shortcuts(&self) -> ShortcutBindings {
        self.shortcuts
    }

    pub fn drag_threshold(&self) -> u32 {
        self.settings.uint("drag-threshold")
    }

    pub fn unmaximize_on_drag(&self) -> bool {
        self.settings.boolean("unmaximize-on-drag")
    }

    pub fn output_mode(&self) -> OutputModeSettings {
        OutputModeSettings {
            width: self.settings.uint("output-width"),
            height: self.settings.uint("output-height"),
            refresh_rate: self.settings.uint("output-refresh-rate"),
        }
    }

    pub fn output_scale(&self) -> f64 {
        let scale = self.settings.double("output-scale");
        validate_output_scale(scale).unwrap_or(1.0)
    }

    pub fn fallback_color(&self) -> [f32; 4] {
        parse_hex_color(&self.settings.string("fallback-color")).unwrap_or_else(|error| {
            tracing::warn!(%error, "invalid fallback-color; using black");
            [0.0, 0.0, 0.0, 1.0]
        })
    }
}

/// Prefer the installed schema (the one luconf edits); fall back to the schema
/// compiled into the build directory so `cargo run` works before installing.
fn find_schema() -> Result<SettingsSchema, Box<dyn Error>> {
    let default_source = SettingsSchemaSource::default();
    if let Some(schema) = default_source
        .as_ref()
        .and_then(|source| source.lookup(SCHEMA_ID, true))
    {
        return Ok(schema);
    }
    let source = SettingsSchemaSource::from_directory(
        env!("LUCOMPOSITOR_SCHEMA_DIR"),
        default_source.as_ref(),
        false,
    )?;
    Ok(source.lookup(SCHEMA_ID, true).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("GSettings schema {SCHEMA_ID} was not compiled"),
        )
    })?)
}

fn parse_shortcut(name: &str, value: &str) -> Result<Option<Shortcut>, io::Error> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }

    let mut remaining = value;
    let (mut logo, mut ctrl, mut alt, mut shift) = (false, false, false, false);
    while remaining.starts_with('<') {
        let Some(end) = remaining.find('>') else {
            return Err(invalid_shortcut(name, value, "unterminated modifier"));
        };
        let (modifier, enabled) = match &remaining[1..end] {
            "Super" => ("Super", &mut logo),
            "Ctrl" => ("Ctrl", &mut ctrl),
            "Alt" => ("Alt", &mut alt),
            "Shift" => ("Shift", &mut shift),
            _ => return Err(invalid_shortcut(name, value, "unknown modifier")),
        };
        if *enabled {
            return Err(invalid_shortcut(
                name,
                value,
                &format!("duplicate {modifier} modifier"),
            ));
        }
        *enabled = true;
        remaining = &remaining[end + 1..];
    }

    if remaining.is_empty() || remaining.contains('<') || remaining.contains('>') {
        return Err(invalid_shortcut(name, value, "missing or malformed key name"));
    }
    let key = xkb::keysym_from_name(remaining, 0);
    if key == Keysym::NoSymbol {
        return Err(invalid_shortcut(name, value, "unknown key name"));
    }

    Ok(Some(Shortcut {
        key,
        logo,
        ctrl,
        alt,
        shift,
    }))
}

fn same_keysym(left: Keysym, right: Keysym) -> bool {
    ascii_uppercase(left.raw()) == ascii_uppercase(right.raw())
}

fn ascii_uppercase(keysym: u32) -> u32 {
    if (0x61..=0x7a).contains(&keysym) {
        keysym - 0x20
    } else {
        keysym
    }
}

fn validate_shortcuts(shortcuts: &[(&str, Option<Shortcut>)]) -> Result<(), io::Error> {
    for (index, (name, shortcut)) in shortcuts.iter().enumerate() {
        for (other_name, other_shortcut) in &shortcuts[index + 1..] {
            if let (Some(shortcut), Some(other_shortcut)) = (*shortcut, *other_shortcut) {
                if shortcut.conflicts_with(other_shortcut) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("shortcuts {name} and {other_name} use the same key combination"),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn invalid_shortcut(name: &str, value: &str, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("invalid {name} value {value:?}: {reason}"),
    )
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
mod tests {
    use super::{
        CompositorSettings, OutputModeSettings, SCHEMA_ID, ShortcutBindings, find_schema,
        parse_hex_color, parse_shortcut, validate_output_scale, validate_shortcuts,
    };
    use gio::{Settings, prelude::SettingsExt};
    use smithay::input::keyboard::Keysym;

    /// Settings backed by memory, so tests never touch the user's dconf database.
    fn memory_settings() -> Settings {
        let backend = gio::functions::memory_settings_backend_new();
        Settings::new_full(&find_schema().unwrap(), Some(&backend), None)
    }

    #[test]
    fn schema_defaults_are_valid_shortcuts() {
        let settings = memory_settings();
        assert_eq!(settings.schema_id(), Some(SCHEMA_ID.into()));
        assert!(ShortcutBindings::from_values(|key| settings.string(key).to_string()).is_ok());
    }

    #[test]
    fn invalid_shortcut_falls_back_to_defaults() {
        let settings = memory_settings();
        settings.set_string("close-window-shortcut", "<Meta>nonsense").unwrap();

        let shortcuts = ShortcutBindings::load(&settings);

        let close = shortcuts.close_window.expect("default close shortcut");
        assert!(close.matches(Keysym::q, true, false, false, false));
    }

    #[test]
    fn reload_applies_changed_shortcut() {
        let mut settings = CompositorSettings::from_settings(memory_settings());
        settings.settings.set_string("close-window-shortcut", "<Super>w").unwrap();

        settings.poll();

        let close = settings.shortcuts().close_window.expect("close shortcut");
        assert!(close.matches(Keysym::w, true, false, false, false));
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
    fn parses_shortcuts_and_matches_modifier_state() {
        let shortcut = parse_shortcut("test-shortcut", "<Super>r").unwrap().unwrap();

        assert!(shortcut.matches(Keysym::R, true, false, false, false));
        assert!(!shortcut.matches(Keysym::r, true, false, false, true));
        assert!(!shortcut.matches(Keysym::r, false, false, false, false));
    }

    #[test]
    fn allows_disabling_a_shortcut_and_rejects_invalid_values() {
        assert!(parse_shortcut("test-shortcut", "").unwrap().is_none());
        assert!(parse_shortcut("test-shortcut", "<Meta>r").is_err());
        assert!(parse_shortcut("test-shortcut", "<Super>").is_err());
        assert!(parse_shortcut("test-shortcut", "<Super>not-a-keysym").is_err());
    }

    #[test]
    fn rejects_conflicting_shortcuts() {
        let terminal = parse_shortcut("terminal-shortcut", "<Super>r").unwrap();
        let rebuild = parse_shortcut("rebuild-shortcut", "<Super>R").unwrap();

        assert!(
            validate_shortcuts(&[
                ("terminal-shortcut", terminal),
                ("rebuild-shortcut", rebuild),
            ])
            .is_err()
        );
    }

    #[test]
    fn accepts_distinct_or_disabled_shortcuts() {
        let terminal = parse_shortcut("terminal-shortcut", "<Super>Return").unwrap();
        let rebuild = parse_shortcut("rebuild-shortcut", "<Super>r").unwrap();

        assert!(
            validate_shortcuts(&[
                ("terminal-shortcut", terminal),
                ("rebuild-shortcut", rebuild),
                ("close-window-shortcut", None),
            ])
            .is_ok()
        );
    }

    #[test]
    fn parses_multi_modifier_shortcuts_and_rejects_duplicates() {
        let shortcut = parse_shortcut("test-shortcut", "<Super><Shift>q")
            .unwrap()
            .unwrap();

        assert!(shortcut.matches(Keysym::Q, true, false, false, true));
        assert!(!shortcut.matches(Keysym::q, true, false, false, false));
        assert!(parse_shortcut("test-shortcut", "<Super><Super>q").is_err());
        assert!(parse_shortcut("test-shortcut", "<Super>q<Shift>").is_err());
    }

    #[test]
    fn validates_output_scale_range() {
        assert_eq!(validate_output_scale(1.0).unwrap(), 1.0);
        assert_eq!(validate_output_scale(2.5).unwrap(), 2.5);
        assert!(validate_output_scale(0.0).is_err());
        assert!(validate_output_scale(4.5).is_err());
        assert!(validate_output_scale(f64::NAN).is_err());
    }
}
