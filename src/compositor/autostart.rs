use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use crate::compositor::Lucompositor;

#[derive(Debug, Default, PartialEq)]
pub struct DesktopEntry {
    pub exec: Option<String>,
    pub try_exec: Option<String>,
    pub hidden: bool,
    pub enabled: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub application: bool,
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn parse_desktop_entry(text: &str) -> DesktopEntry {
    let mut entry = DesktopEntry {
        enabled: true,
        ..DesktopEntry::default()
    };
    let mut in_main_group = false;
    let mut kind = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_group || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Exec" => entry.exec = Some(value.to_string()),
            "TryExec" => entry.try_exec = Some(value.to_string()),
            "Hidden" => entry.hidden = value == "true",
            "X-GNOME-Autostart-enabled" => entry.enabled = value != "false",
            "OnlyShowIn" => entry.only_show_in = split_list(value),
            "NotShowIn" => entry.not_show_in = split_list(value),
            "Type" => kind = Some(value.to_string()),
            _ => {}
        }
    }
    entry.application = kind.as_deref() == Some("Application");
    entry
}

pub fn should_autostart(entry: &DesktopEntry, desktops: &[&str]) -> bool {
    let listed = |names: &[String]| names.iter().any(|name| desktops.contains(&name.as_str()));
    entry.application
        && entry.enabled
        && !entry.hidden
        && entry.exec.is_some()
        && (entry.only_show_in.is_empty() || listed(entry.only_show_in.as_slice()))
        && !listed(entry.not_show_in.as_slice())
}

fn expand_field_codes(argument: &str) -> Option<String> {
    let mut expanded = String::new();
    let mut removed_code = false;
    let mut characters = argument.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            expanded.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => expanded.push('%'),
            _ => removed_code = true,
        }
    }
    (!(removed_code && expanded.is_empty())).then_some(expanded)
}

pub fn exec_argv(exec: &str) -> Option<Vec<String>> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut in_argument = false;
    let mut quoted = false;
    let mut characters = exec.chars();
    while let Some(character) = characters.next() {
        match character {
            '"' => {
                quoted = !quoted;
                in_argument = true;
            }
            '\\' if quoted => current.push(characters.next()?),
            character if character.is_whitespace() && !quoted => {
                if in_argument {
                    arguments.push(std::mem::take(&mut current));
                    in_argument = false;
                }
            }
            character => {
                current.push(character);
                in_argument = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if in_argument {
        arguments.push(current);
    }
    let arguments: Vec<String> = arguments
        .iter()
        .filter_map(|argument| expand_field_codes(argument))
        .collect();
    (!arguments.is_empty()).then_some(arguments)
}

pub fn autostart_dirs() -> Vec<PathBuf> {
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    let config_dirs = env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/etc/xdg".to_string());
    config_home
        .into_iter()
        .chain(config_dirs.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .map(|dir| dir.join("autostart"))
        .collect()
}

pub fn autostart_files(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.ends_with(".desktop").then(|| (name, entry.path()))
            })
            .collect();
        names.sort();
        for (name, path) in names {
            if seen.insert(name.clone()) {
                files.push((name, path));
            }
        }
    }
    files
}

fn program_exists(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    env::var_os("PATH").is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

impl Lucompositor {
    pub fn run_autostart(&mut self) {
        let current_desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let desktops: Vec<&str> = current_desktop.split(':').filter(|name| !name.is_empty()).collect();
        for (name, path) in autostart_files(&autostart_dirs()) {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let entry = parse_desktop_entry(&text);
            if !should_autostart(&entry, &desktops) {
                continue;
            }
            if entry.try_exec.as_deref().is_some_and(|program| !program_exists(program)) {
                continue;
            }
            let Some(argv) = entry.exec.as_deref().and_then(exec_argv) else {
                tracing::warn!(entry = %name, "autostart entry has an unreadable Exec line");
                continue;
            };
            tracing::info!(entry = %name, "starting autostart entry");
            let argv: Vec<OsString> = argv.into_iter().map(OsString::from).collect();
            self.spawn_argv(&argv);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/autostart.rs"]
mod tests;
