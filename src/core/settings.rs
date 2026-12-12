use crate::core::{
    gtk_theme::{ThemeColors, load_theme_colors},
    keybindings::{Action, CustomKeybinding, Keybindings},
    placement::PlacementPolicy,
    window::MAX_WORKSPACE_COUNT,
};
use gio::{
    Settings, SettingsSchema, SettingsSchemaSource,
    prelude::{SettingsExt, SettingsExtManual},
};
use smithay::output::Scale;
use std::{cell::Cell, cell::RefCell, error::Error, io, rc::Rc};

const SCHEMA_ID: &str = "org.lunox.compositor";
const KEYBINDINGS_SCHEMA_ID: &str = "org.lunox.compositor.keybindings";
const GNOME_WM_SCHEMA_ID: &str = "org.gnome.desktop.wm.preferences";
const GNOME_POWER_SCHEMA_ID: &str = "org.gnome.settings-daemon.plugins.power";
const GNOME_INTERFACE_SCHEMA_ID: &str = "org.gnome.desktop.interface";
const CUSTOM_KEYBINDING_SCHEMA_ID: &str = "org.lunox.compositor.keybindings.custom-keybinding";
const CUSTOM_KEYBINDING_PATH: &str = "/org/lunox/compositor/keybindings/custom-keybindings/";

pub struct CompositorSettings {
    settings: Settings,
    keybinding_settings: Settings,
    custom_schema: SettingsSchema,
    backend: Option<gio::SettingsBackend>,
    custom_settings: Vec<Settings>,
    keybindings: Rc<Keybindings>,
    changed: Rc<Cell<bool>>,
    wm_settings: Option<Settings>,
    interface_settings: Option<Settings>,
    titlebar: Rc<TitlebarSettings>,
    drag: DragSettings,
    disable_server_side_decorations: bool,
    disable_window_shadows: bool,
    animation: AnimationSettings,
    fallback_color: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationSettings {
    pub enabled: bool,
    pub dialogs: bool,
    pub menus: bool,
    pub startup: bool,
    pub windows: bool,
    pub open: bool,
    pub close: bool,
    pub minimize: bool,
    pub resize: bool,
    pub speed: f64,
}

impl AnimationSettings {
    pub const OFF: Self = Self {
        enabled: false,
        dialogs: false,
        menus: false,
        startup: false,
        windows: false,
        open: false,
        close: false,
        minimize: false,
        resize: false,
        speed: 1.0,
    };

    pub fn window_open(&self) -> bool {
        self.enabled && self.windows && self.open
    }

    pub fn window_close(&self) -> bool {
        self.enabled && self.windows && self.close
    }

    pub fn window_minimize(&self) -> bool {
        self.enabled && self.windows && self.minimize
    }

    pub fn window_resize(&self) -> bool {
        self.enabled && self.windows && self.resize
    }

    pub fn dialog_effects(&self) -> bool {
        self.enabled && self.dialogs
    }

    pub fn menu_effects(&self) -> bool {
        self.enabled && self.menus
    }

    pub fn startup_effect(&self) -> bool {
        self.enabled && self.startup
    }

    pub fn widget_transitions(&self) -> bool {
        self.enabled
    }
}

pub fn animation_speed_factor(name: &str) -> f64 {
    match name {
        "slower" => 1.5,
        "faster" => 2.0 / 3.0,
        _ => 1.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragSettings {
    pub threshold: f64,
    pub unmaximize_on_drag: bool,
    pub edge_snapping: bool,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceSettings {
    pub gtk_theme: String,
    pub icon_theme: String,
    pub cursor_theme: String,
    pub cursor_size: u32,
}

const DEFAULT_GTK_THEME: &str = "Adwaita";
const DEFAULT_ICON_THEME: &str = "Adwaita";
const DEFAULT_CURSOR_THEME: &str = "Adwaita";
const DEFAULT_CURSOR_SIZE: u32 = 24;
const MIN_CURSOR_SIZE: u32 = 16;
const MAX_CURSOR_SIZE: u32 = 128;

pub fn normalize_cursor_size(size: u32) -> u32 {
    if size == 0 {
        DEFAULT_CURSOR_SIZE
    } else {
        size.clamp(MIN_CURSOR_SIZE, MAX_CURSOR_SIZE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSettings {
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub speed: f64,
    pub accel_profile: PointerAccelProfile,
    pub left_handed: bool,
    pub middle_click_emulation: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlebarButton {
    Minimize,
    Maximize,
    Close,
}

impl TitlebarButton {
    #[cfg(test)]
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Close => "close",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "minimize" | "min" => Some(Self::Minimize),
            "maximize" | "max" => Some(Self::Maximize),
            "close" => Some(Self::Close),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlePosition {
    Left,
    Center,
    Right,
    Hidden,
}

impl TitlePosition {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" => Some(Self::Right),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleSource {
    Title,
    AppName,
    Both,
}

impl TitleSource {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "title" => Some(Self::Title),
            "app-name" | "app" => Some(Self::AppName),
            "both" => Some(Self::Both),
            _ => None,
        }
    }

    pub fn text(self, title: &str, app_id: &str) -> String {
        match self {
            Self::Title => title.to_string(),
            Self::AppName => app_id.to_string(),
            Self::Both if title.is_empty() => app_id.to_string(),
            Self::Both if app_id.is_empty() => title.to_string(),
            Self::Both => format!("{title} — {app_id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TitlebarSettings {
    pub left_buttons: Vec<TitlebarButton>,
    pub right_buttons: Vec<TitlebarButton>,
    pub title_position: TitlePosition,
    pub title_source: TitleSource,
    pub font: String,
    pub active_color: [f32; 4],
    pub inactive_color: [f32; 4],
    pub title_color: [f32; 4],
    pub inactive_title_color: [f32; 4],
    pub border_color: [f32; 4],
    pub close_button: Option<([f32; 4], [f32; 4])>,
}

const DEFAULT_TITLE_FONT: &str = "Sans 10";
const LIGHT_ACTIVE_COLOR: [f32; 4] = [0.92, 0.92, 0.92, 1.0];
const LIGHT_INACTIVE_COLOR: [f32; 4] = [0.95, 0.95, 0.95, 1.0];
const LIGHT_TITLE_COLOR: [f32; 4] = [0.12, 0.12, 0.12, 1.0];
const LIGHT_BORDER_COLOR: [f32; 4] = [0.78, 0.78, 0.78, 1.0];
const LIGHT_INACTIVE_TITLE_COLOR: [f32; 4] = [0.45, 0.45, 0.45, 1.0];
const DARK_INACTIVE_TITLE_COLOR: [f32; 4] = [0.65, 0.67, 0.72, 1.0];
const DARK_ACTIVE_COLOR: [f32; 4] = [0.22, 0.23, 0.27, 1.0];
const DARK_INACTIVE_COLOR: [f32; 4] = [0.16, 0.16, 0.19, 1.0];
const DARK_TITLE_COLOR: [f32; 4] = [0.88, 0.90, 0.94, 1.0];
const DARK_BORDER_COLOR: [f32; 4] = [0.12, 0.12, 0.14, 1.0];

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

    pub fn new_defaults() -> Result<Self, Box<dyn Error>> {
        let backend = gio::functions::memory_settings_backend_new();
        let loaded = Self::from_settings(
            Settings::new_full(&find_schema(SCHEMA_ID)?, Some(&backend), None),
            Settings::new_full(&find_schema(KEYBINDINGS_SCHEMA_ID)?, Some(&backend), None),
            find_schema(CUSTOM_KEYBINDING_SCHEMA_ID)?,
            Some(backend),
        );
        let _ = loaded.settings.set_boolean("animations", false);
        let mut loaded = loaded;
        loaded.refresh_cache();
        Ok(loaded)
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

        let wm_settings = find_schema(GNOME_WM_SCHEMA_ID).ok().map(|schema| {
            let s = Settings::new_full(&schema, backend.as_ref(), None);
            let flag = changed.clone();
            s.connect_changed(None, move |_, _| flag.set(true));
            s
        });
        let interface_settings = find_schema(GNOME_INTERFACE_SCHEMA_ID).ok().map(|schema| {
            let s = Settings::new_full(&schema, backend.as_ref(), None);
            let flag = changed.clone();
            s.connect_changed(None, move |_, _| flag.set(true));
            s
        });

        let mut loaded = Self {
            settings,
            keybinding_settings,
            custom_schema,
            backend,
            custom_settings: Vec::new(),
            keybindings: Rc::default(),
            changed,
            wm_settings,
            interface_settings,
            titlebar: Rc::new(TitlebarSettings::fallback()),
            drag: DragSettings {
                threshold: 0.0,
                unmaximize_on_drag: true,
                edge_snapping: true,
            },
            disable_server_side_decorations: false,
            disable_window_shadows: false,
            animation: AnimationSettings::OFF,
            fallback_color: [0.0, 0.0, 0.0, 1.0],
        };
        loaded.reload_keybindings();
        loaded.refresh_cache();
        loaded
    }

    fn refresh_cache(&mut self) {
        let titlebar = self.read_titlebar();
        if *self.titlebar != titlebar {
            self.titlebar = Rc::new(titlebar);
        }
        self.drag = DragSettings {
            threshold: self.settings.uint("drag-threshold") as f64,
            unmaximize_on_drag: self.settings.boolean("unmaximize-on-drag"),
            edge_snapping: self.settings.boolean("edge-snapping"),
        };
        self.disable_server_side_decorations =
            self.settings.boolean("disable-server-side-decorations");
        self.disable_window_shadows = self.settings.boolean("disable-window-shadows");
        let gnome_animations = self
            .interface_settings
            .as_ref()
            .is_none_or(|interface| interface.boolean("enable-animations"));
        self.animation = AnimationSettings {
            enabled: gnome_animations && self.settings.boolean("animations"),
            dialogs: self.settings.boolean("dialog-animations"),
            menus: self.settings.boolean("menu-animations"),
            startup: self.settings.boolean("startup-animation"),
            windows: self.settings.boolean("window-animations"),
            open: self.settings.boolean("open-animation"),
            close: self.settings.boolean("close-animation"),
            minimize: self.settings.boolean("minimize-animation"),
            resize: self.settings.boolean("resize-animation"),
            speed: animation_speed_factor(&self.settings.string("window-animation-speed")),
        };
        self.fallback_color = parse_hex_color(&self.settings.string("fallback-color"))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "invalid fallback-color; using black");
                [0.0, 0.0, 0.0, 1.0]
            });
    }

    fn reload_keybindings(&mut self) {
        let actions: Vec<_> = Action::ALL
            .iter()
            .map(|&action| (action, strings(&self.keybinding_settings, action.key())))
            .collect();

        self.custom_settings.clear();
        let mut customs = Vec::new();
        for id in strings(&self.keybinding_settings, "custom-list") {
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

    pub fn mark_changed(&self) {
        self.changed.set(true);
    }

    pub fn poll(&mut self) -> bool {
        let context = gio::glib::MainContext::default();
        while context.iteration(false) {}
        if !self.changed.replace(false) {
            return false;
        }
        self.reload_keybindings();
        self.refresh_cache();
        true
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

    pub fn appearance(&self) -> AppearanceSettings {
        let gnome = self.interface_settings.as_ref();
        let resolve_string = |key: &str, default: &str| {
            gnome
                .map(|settings| settings.string(key).trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let cursor_size = gnome
            .and_then(|settings| u32::try_from(settings.int("cursor-size")).ok())
            .unwrap_or(0);

        AppearanceSettings {
            gtk_theme: resolve_string("gtk-theme", DEFAULT_GTK_THEME),
            icon_theme: resolve_string("icon-theme", DEFAULT_ICON_THEME),
            cursor_theme: resolve_string("cursor-theme", DEFAULT_CURSOR_THEME),
            cursor_size: normalize_cursor_size(cursor_size),
        }
    }

    pub fn titlebar(&self) -> Rc<TitlebarSettings> {
        self.titlebar.clone()
    }

    pub fn drag(&self) -> DragSettings {
        self.drag
    }

    pub fn disable_server_side_decorations(&self) -> bool {
        self.disable_server_side_decorations
    }

    pub fn disable_window_shadows(&self) -> bool {
        self.disable_window_shadows
    }

    pub fn animation(&self) -> AnimationSettings {
        self.animation
    }

    pub fn take_debug_crash(&self) -> Option<String> {
        let request = self.settings.string("debug-crash").to_string();
        if request == "none" {
            return None;
        }
        let _ = self.settings.set_string("debug-crash", "none");
        gio::Settings::sync();
        Some(request)
    }

    pub fn remember_window_positions(&self) -> bool {
        self.settings.boolean("remember-window-positions")
    }

    pub fn restore_apps(&self) -> String {
        self.settings.string("restore-apps").to_string()
    }

    pub fn lock_command(&self) -> Vec<String> {
        self.settings.strv("lock-command").iter().map(|part| part.to_string()).collect()
    }

    pub fn power_button_action(&self) -> Option<String> {
        let schema = find_schema(GNOME_POWER_SCHEMA_ID).ok()?;
        if !schema.has_key("power-button-action") {
            return None;
        }
        let power = Settings::new_full(&schema, self.backend.as_ref(), None);
        Some(power.string("power-button-action").to_string())
    }

    fn read_titlebar(&self) -> TitlebarSettings {
        let button_layout = self
            .wm_settings
            .as_ref()
            .map(|s| s.string("button-layout").to_string())
            .unwrap_or_else(|| ":minimize,maximize,close".to_string());
        let (left_buttons, right_buttons) = parse_button_layout(&button_layout);

        let appearance = self.appearance();
        let is_dark = self
            .interface_settings
            .as_ref()
            .map(|s| s.string("color-scheme").to_string())
            .unwrap_or_default()
            == "prefer-dark"
            || appearance
                .gtk_theme
                .to_ascii_lowercase()
                .contains("dark");

        let prefers_dark = self
            .interface_settings
            .as_ref()
            .is_some_and(|s| s.string("color-scheme") == "prefer-dark");
        let colors = load_theme_colors(&appearance.gtk_theme, prefers_dark)
            .unwrap_or_else(|| builtin_theme_colors(is_dark));

        let position_name = self.settings.string("titlebar-title-position");
        let title_position = TitlePosition::from_name(&position_name).unwrap_or_else(|| {
            tracing::warn!(name = %position_name, "unknown titlebar-title-position; using center");
            TitlePosition::Center
        });
        let source_name = self.settings.string("titlebar-title-source");
        let title_source = TitleSource::from_name(&source_name).unwrap_or_else(|| {
            tracing::warn!(name = %source_name, "unknown titlebar-title-source; using title");
            TitleSource::Title
        });
        let font = resolve_titlebar_font(
            &self.settings.string("titlebar-font"),
            self.wm_settings
                .as_ref()
                .map(|s| s.string("titlebar-font").to_string())
                .as_deref(),
        );

        TitlebarSettings {
            left_buttons,
            right_buttons,
            title_position,
            title_source,
            font,
            active_color: colors.active_bg,
            inactive_color: colors.inactive_bg,
            title_color: colors.title,
            inactive_title_color: colors.inactive_title,
            border_color: colors.border,
            close_button: colors.close_button,
        }
    }

    pub fn screen_blank_timeout(&self) -> Option<std::time::Duration> {
        let seconds = self.settings.uint("screen-blank-timeout");
        (seconds > 0).then(|| std::time::Duration::from_secs(u64::from(seconds)))
    }

    pub fn attach_modal_dialogs(&self) -> bool {
        self.settings.boolean("attach-modal-dialogs")
    }

    pub fn allow_vt_switching(&self) -> bool {
        self.settings.boolean("allow-vt-switching")
    }

    pub fn workspaces_enabled(&self) -> bool {
        self.settings.boolean("workspaces-enabled")
    }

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
            middle_click_emulation: self.settings.boolean("middle-click-emulation"),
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
        self.fallback_color
    }
}

impl TitlebarSettings {
    fn fallback() -> Self {
        Self {
            left_buttons: Vec::new(),
            right_buttons: vec![
                TitlebarButton::Minimize,
                TitlebarButton::Maximize,
                TitlebarButton::Close,
            ],
            title_position: TitlePosition::Center,
            title_source: TitleSource::Title,
            font: DEFAULT_TITLE_FONT.to_string(),
            active_color: LIGHT_ACTIVE_COLOR,
            inactive_color: LIGHT_INACTIVE_COLOR,
            title_color: LIGHT_TITLE_COLOR,
            inactive_title_color: LIGHT_INACTIVE_TITLE_COLOR,
            border_color: LIGHT_BORDER_COLOR,
            close_button: None,
        }
    }
}

fn builtin_theme_colors(dark: bool) -> ThemeColors {
    if dark {
        ThemeColors {
            active_bg: DARK_ACTIVE_COLOR,
            inactive_bg: DARK_INACTIVE_COLOR,
            title: DARK_TITLE_COLOR,
            inactive_title: DARK_INACTIVE_TITLE_COLOR,
            border: DARK_BORDER_COLOR,
            close_button: None,
        }
    } else {
        ThemeColors {
            active_bg: LIGHT_ACTIVE_COLOR,
            inactive_bg: LIGHT_INACTIVE_COLOR,
            title: LIGHT_TITLE_COLOR,
            inactive_title: LIGHT_INACTIVE_TITLE_COLOR,
            border: LIGHT_BORDER_COLOR,
            close_button: None,
        }
    }
}

fn resolve_titlebar_font(own: &str, gnome: Option<&str>) -> String {
    [Some(own), gnome]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|font| !font.is_empty())
        .unwrap_or(DEFAULT_TITLE_FONT)
        .to_string()
}

pub fn watch_for_changes(notify: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name("lunox-settings".into())
        .spawn(move || {
            let context = gio::glib::MainContext::new();
            let result = context.with_thread_default(|| {
                let notify: Rc<dyn Fn()> = Rc::new(notify);
                let watched = match watched_settings(&notify) {
                    Ok(watched) => watched,
                    Err(error) => {
                        tracing::error!(%error, "cannot watch settings; changes need a restart");
                        return;
                    }
                };
                let main_loop = gio::glib::MainLoop::new(Some(&context), false);
                main_loop.run();
                drop(watched);
            });
            if let Err(error) = result {
                tracing::error!(%error, "cannot run the settings watcher");
            }
        })
        .map(|_| ())
}

struct WatchedSettings {
    _fixed: Vec<Settings>,
    _custom: Rc<RefCell<Vec<Settings>>>,
}

fn watch(settings: &Settings, schema: &SettingsSchema, notify: &Rc<dyn Fn()>) {
    let notify = notify.clone();
    settings.connect_changed(None, move |_, _| notify());
    for key in schema.list_keys() {
        let _ = settings.value(&key);
    }
}

fn watched_settings(notify: &Rc<dyn Fn()>) -> Result<WatchedSettings, Box<dyn Error>> {
    let mut fixed = Vec::new();
    for id in [SCHEMA_ID, KEYBINDINGS_SCHEMA_ID] {
        let schema = find_schema(id)?;
        let settings = Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
        watch(&settings, &schema, notify);
        fixed.push(settings);
    }
    for id in [GNOME_WM_SCHEMA_ID, GNOME_INTERFACE_SCHEMA_ID] {
        if let Ok(schema) = find_schema(id) {
            let settings = Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
            watch(&settings, &schema, notify);
            fixed.push(settings);
        }
    }

    let custom_schema = find_schema(CUSTOM_KEYBINDING_SCHEMA_ID)?;
    let custom = Rc::new(RefCell::new(Vec::new()));
    let keybindings = fixed[1].clone();
    let rebuild = {
        let custom = custom.clone();
        let notify = notify.clone();
        move |keybindings: &Settings| {
            let mut watched = custom.borrow_mut();
            watched.clear();
            for id in strings(keybindings, "custom-list") {
                if !is_valid_custom_id(&id) {
                    continue;
                }
                let path = format!("{CUSTOM_KEYBINDING_PATH}{id}/");
                let settings = Settings::new_full(
                    &custom_schema,
                    None::<&gio::SettingsBackend>,
                    Some(&path),
                );
                watch(&settings, &custom_schema, &notify);
                watched.push(settings);
            }
        }
    };
    rebuild(&keybindings);
    keybindings.connect_changed(Some("custom-list"), move |settings, _| rebuild(settings));

    Ok(WatchedSettings {
        _fixed: fixed,
        _custom: custom,
    })
}

const COMPILED_SCHEMAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gschemas.compiled"));

fn embedded_schema_dir() -> Result<&'static std::path::Path, String> {
    static DIR: std::sync::OnceLock<Result<std::path::PathBuf, String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| schema_dir_from(COMPILED_SCHEMAS, "lucompositor"))
        .as_deref()
        .map_err(Clone::clone)
}

fn schema_dir_from(compiled: &'static [u8], name: &str) -> Result<std::path::PathBuf, String> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or("XDG_RUNTIME_DIR is not set")?;
    let hash = compiled
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let dir = std::path::Path::new(&runtime_dir).join(format!("{name}-schemas-{hash:016x}"));
    let file = dir.join("gschemas.compiled");
    if std::fs::read(&file).ok().as_deref() == Some(compiled) {
        return Ok(dir);
    }
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let partial = dir.join(format!("gschemas.compiled.{}", std::process::id()));
    std::fs::write(&partial, compiled).map_err(|error| error.to_string())?;
    std::fs::rename(&partial, &file).map_err(|error| error.to_string())?;
    Ok(dir)
}

fn find_compiled_schema(
    id: &str,
    parent: Option<&SettingsSchemaSource>,
) -> Result<SettingsSchema, Box<dyn Error>> {
    let source = SettingsSchemaSource::from_directory(embedded_schema_dir()?, parent, false)?;
    Ok(source.lookup(id, true).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("GSettings schema {id} was not compiled"),
        )
    })?)
}

fn find_schema(id: &str) -> Result<SettingsSchema, Box<dyn Error>> {
    let default_source = SettingsSchemaSource::default();
    match find_compiled_schema(id, default_source.as_ref()) {
        Ok(schema) => Ok(schema),
        Err(compiled_error) => default_source
            .as_ref()
            .and_then(|source| source.lookup(id, true))
            .ok_or(compiled_error),
    }
}

fn strings(settings: &Settings, key: &str) -> Vec<String> {
    settings.strv(key).iter().map(|value| value.to_string()).collect()
}

fn parse_button_layout(layout: &str) -> (Vec<TitlebarButton>, Vec<TitlebarButton>) {
    let mut parts = layout.splitn(2, ':');
    let left_str = parts.next().unwrap_or("");
    let right_str = parts.next().unwrap_or("");

    let parse_side = |s: &str| -> Vec<TitlebarButton> {
        let mut buttons = Vec::new();
        for name in s.split(',') {
            let name = name.trim();
            if name.is_empty() || name == "appmenu" {
                continue;
            }
            match TitlebarButton::from_name(name) {
                Some(button) if !buttons.contains(&button) => buttons.push(button),
                Some(_) => {}
                None => tracing::warn!(%name, "unknown decoration button; ignoring"),
            }
        }
        buttons
    };

    (parse_side(left_str), parse_side(right_str))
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

    pub(crate) fn set_boolean_for_test(&self, key: &str, value: bool) {
        self.settings.set_boolean(key, value).unwrap();
    }

    pub(crate) fn set_uint_for_test(&self, key: &str, value: u32) {
        self.settings.set_uint(key, value).unwrap();
    }
}

#[cfg(test)]
#[path = "../../tests/settings.rs"]
mod tests;
