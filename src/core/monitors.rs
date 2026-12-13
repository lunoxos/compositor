use std::{collections::HashMap, path::PathBuf};

use gio::glib;
use smithay::{
    output::{Mode, Output},
    utils::{Logical, Point, Transform},
};

const TRANSFORMS: &[(Transform, &str)] = &[
    (Transform::Normal, "normal"),
    (Transform::_90, "90"),
    (Transform::_180, "180"),
    (Transform::_270, "270"),
    (Transform::Flipped, "flipped"),
    (Transform::Flipped90, "flipped-90"),
    (Transform::Flipped180, "flipped-180"),
    (Transform::Flipped270, "flipped-270"),
];

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct MonitorSetup {
    pub enabled: Option<bool>,
    pub mode: Option<Mode>,
    pub position: Option<Point<i32, Logical>>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

pub fn monitor_key(connector: &str, make: &str, model: &str, serial: &str) -> String {
    let serial = if serial.is_empty() || serial == "Unknown" {
        format!("connector {connector}")
    } else {
        serial.to_string()
    };
    [make, model, serial.as_str()]
        .map(|part| part.replace(['[', ']', '\n'], " "))
        .join(" / ")
}

pub fn output_key(output: &Output) -> String {
    let physical = output.physical_properties();
    monitor_key(&output.name(), &physical.make, &physical.model, &physical.serial_number)
}

pub fn format_mode(mode: Mode) -> String {
    format!("{}x{}@{}", mode.size.w, mode.size.h, mode.refresh)
}

pub fn parse_mode(text: &str) -> Option<Mode> {
    let (size, refresh) = text.split_once('@')?;
    let (width, height) = size.split_once('x')?;
    Some(Mode {
        size: (width.trim().parse().ok()?, height.trim().parse().ok()?).into(),
        refresh: refresh.trim().parse().ok()?,
    })
}

pub fn parse_position(text: &str) -> Option<Point<i32, Logical>> {
    let (x, y) = text.split_once(',')?;
    Some(Point::from((x.trim().parse().ok()?, y.trim().parse().ok()?)))
}

pub fn transform_name(transform: Transform) -> &'static str {
    TRANSFORMS
        .iter()
        .find(|(candidate, _)| *candidate == transform)
        .map_or("normal", |(_, name)| name)
}

pub fn parse_transform(text: &str) -> Option<Transform> {
    TRANSFORMS
        .iter()
        .find(|(_, name)| *name == text.trim())
        .map(|(transform, _)| *transform)
}

pub fn from_key_file(file: &glib::KeyFile) -> HashMap<String, MonitorSetup> {
    let mut setups = HashMap::new();
    for group in file.groups() {
        let group = group.as_str();
        let text = |key: &str| file.string(group, key).ok().map(|value| value.to_string());
        let setup = MonitorSetup {
            enabled: file.boolean(group, "enabled").ok(),
            mode: text("mode").as_deref().and_then(parse_mode),
            position: text("position").as_deref().and_then(parse_position),
            transform: text("transform").as_deref().and_then(parse_transform),
            scale: file
                .double(group, "scale")
                .ok()
                .filter(|scale| scale.is_finite() && (0.5..=4.0).contains(scale)),
        };
        setups.insert(group.to_string(), setup);
    }
    setups
}

pub fn to_key_file(setups: &HashMap<String, MonitorSetup>) -> glib::KeyFile {
    let file = glib::KeyFile::new();
    let mut keys: Vec<&String> = setups.keys().collect();
    keys.sort();
    for key in keys {
        let setup = setups[key];
        if let Some(enabled) = setup.enabled {
            file.set_boolean(key, "enabled", enabled);
        }
        if let Some(mode) = setup.mode {
            file.set_string(key, "mode", &format_mode(mode));
        }
        if let Some(position) = setup.position {
            file.set_string(key, "position", &format!("{},{}", position.x, position.y));
        }
        if let Some(transform) = setup.transform {
            file.set_string(key, "transform", transform_name(transform));
        }
        if let Some(scale) = setup.scale {
            file.set_double(key, "scale", scale);
        }
    }
    file
}

pub fn path() -> Option<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config_home.join("lunox").join("monitors"))
}

pub fn load() -> HashMap<String, MonitorSetup> {
    let Some(path) = path() else {
        return HashMap::new();
    };
    let file = glib::KeyFile::new();
    match file.load_from_file(&path, glib::KeyFileFlags::NONE) {
        Ok(()) => from_key_file(&file),
        Err(error) if error.matches(glib::FileError::Noent) => HashMap::new(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "cannot read the saved monitor setup");
            HashMap::new()
        }
    }
}

pub fn save(setups: &HashMap<String, MonitorSetup>) {
    let Some(path) = path() else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(%error, path = %parent.display(), "cannot create the config folder");
        return;
    }
    if let Err(error) = to_key_file(setups).save_to_file(&path) {
        tracing::warn!(%error, path = %path.display(), "cannot save the monitor setup");
    }
}

#[cfg(test)]
#[path = "../../tests/monitors.rs"]
mod tests;
