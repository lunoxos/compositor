use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
};

const MAX_REFERENCE_DEPTH: usize = 16;
const MAX_IMPORT_DEPTH: usize = 4;

pub type Rgba = [f32; 4];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeColors {
    pub active_bg: Rgba,
    pub inactive_bg: Rgba,
    pub title: Rgba,
    pub inactive_title: Rgba,
    pub border: Rgba,
    pub close_button: Option<(Rgba, Rgba)>,
}

pub fn parse_define_colors(css: &str) -> HashMap<String, String> {
    let mut colors = HashMap::new();
    for statement in strip_comments(css).split(';') {
        let Some(rest) = statement.trim().strip_prefix("@define-color") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        colors.insert(name.to_string(), value.trim().to_string());
    }
    colors
}

fn strip_comments(css: &str) -> String {
    let mut result = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        result.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return result,
        }
    }
    result.push_str(rest);
    result
}

pub fn resolve_color(name: &str, defines: &HashMap<String, String>) -> Option<Rgba> {
    parse_color(&format!("@{name}"), defines, 0)
}

pub fn parse_color(expression: &str, defines: &HashMap<String, String>, depth: usize) -> Option<Rgba> {
    if depth > MAX_REFERENCE_DEPTH {
        return None;
    }
    let expression = expression.trim();
    if let Some(name) = expression.strip_prefix('@') {
        return parse_color(defines.get(name)?, defines, depth + 1);
    }
    if let Some(hex) = expression.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(arguments) = function_arguments(expression, "rgba").or_else(|| function_arguments(expression, "rgb")) {
        return parse_rgb_arguments(&arguments);
    }
    if let Some(arguments) = function_arguments(expression, "shade") {
        let [color, factor] = arguments.as_slice() else {
            return None;
        };
        return Some(shade(parse_color(color, defines, depth + 1)?, factor.trim().parse().ok()?));
    }
    if let Some(arguments) = function_arguments(expression, "lighter") {
        let [color] = arguments.as_slice() else {
            return None;
        };
        return Some(shade(parse_color(color, defines, depth + 1)?, 1.3));
    }
    if let Some(arguments) = function_arguments(expression, "darker") {
        let [color] = arguments.as_slice() else {
            return None;
        };
        return Some(shade(parse_color(color, defines, depth + 1)?, 0.7));
    }
    if let Some(arguments) = function_arguments(expression, "mix") {
        let [first, second, factor] = arguments.as_slice() else {
            return None;
        };
        let first = parse_color(first, defines, depth + 1)?;
        let second = parse_color(second, defines, depth + 1)?;
        let factor = factor.trim().parse::<f32>().ok()?.clamp(0.0, 1.0);
        return Some(std::array::from_fn(|channel| {
            first[channel] + (second[channel] - first[channel]) * factor
        }));
    }
    if let Some(arguments) = function_arguments(expression, "alpha") {
        let [color, factor] = arguments.as_slice() else {
            return None;
        };
        let mut color = parse_color(color, defines, depth + 1)?;
        color[3] = (color[3] * factor.trim().parse::<f32>().ok()?).clamp(0.0, 1.0);
        return Some(color);
    }
    match expression.to_ascii_lowercase().as_str() {
        "white" => Some([1.0, 1.0, 1.0, 1.0]),
        "black" => Some([0.0, 0.0, 0.0, 1.0]),
        "transparent" => Some([0.0, 0.0, 0.0, 0.0]),
        _ => None,
    }
}

pub fn shade(color: Rgba, factor: f32) -> Rgba {
    let [red, green, blue, alpha] = color;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let mut lightness = (max + min) / 2.0;
    let mut saturation = if max == min {
        0.0
    } else if lightness <= 0.5 {
        (max - min) / (max + min)
    } else {
        (max - min) / (2.0 - max - min)
    };
    let hue = if max == min {
        0.0
    } else if max == red {
        (green - blue) / (max - min)
    } else if max == green {
        2.0 + (blue - red) / (max - min)
    } else {
        4.0 + (red - green) / (max - min)
    } * 60.0;
    lightness = (lightness * factor).clamp(0.0, 1.0);
    saturation = (saturation * factor).clamp(0.0, 1.0);
    if saturation == 0.0 {
        return [lightness, lightness, lightness, alpha];
    }
    let upper = if lightness <= 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let lower = 2.0 * lightness - upper;
    let channel = |offset: f32| {
        let hue = (hue + offset).rem_euclid(360.0);
        if hue < 60.0 {
            lower + (upper - lower) * hue / 60.0
        } else if hue < 180.0 {
            upper
        } else if hue < 240.0 {
            lower + (upper - lower) * (240.0 - hue) / 60.0
        } else {
            lower
        }
    };
    [channel(120.0), channel(0.0), channel(-120.0), alpha]
}

fn function_arguments(expression: &str, name: &str) -> Option<Vec<String>> {
    let inner = expression
        .strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let mut arguments = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for character in inner.chars() {
        match character {
            '(' => {
                depth += 1;
                current.push(character);
            }
            ')' => {
                depth = depth.checked_sub(1)?;
                current.push(character);
            }
            ',' if depth == 0 => arguments.push(std::mem::take(&mut current)),
            _ => current.push(character),
        }
    }
    arguments.push(current);
    Some(arguments)
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digit = |index: usize, width: usize| -> Option<f32> {
        let value = u8::from_str_radix(hex.get(index..index + width)?, 16).ok()?;
        Some(if width == 1 { (value * 17) as f32 / 255.0 } else { value as f32 / 255.0 })
    };
    match hex.len() {
        3 => Some([digit(0, 1)?, digit(1, 1)?, digit(2, 1)?, 1.0]),
        6 => Some([digit(0, 2)?, digit(2, 2)?, digit(4, 2)?, 1.0]),
        8 => Some([digit(0, 2)?, digit(2, 2)?, digit(4, 2)?, digit(6, 2)?]),
        _ => None,
    }
}

fn parse_rgb_arguments(arguments: &[String]) -> Option<Rgba> {
    let channel = |value: &str| -> Option<f32> {
        let value = value.trim();
        match value.strip_suffix('%') {
            Some(percent) => Some(percent.trim().parse::<f32>().ok()? / 100.0),
            None => Some(value.parse::<f32>().ok()? / 255.0),
        }
        .map(|channel| channel.clamp(0.0, 1.0))
    };
    match arguments {
        [r, g, b] => Some([channel(r)?, channel(g)?, channel(b)?, 1.0]),
        [r, g, b, a] => Some([
            channel(r)?,
            channel(g)?,
            channel(b)?,
            a.trim().parse::<f32>().ok()?.clamp(0.0, 1.0),
        ]),
        _ => None,
    }
}

fn first_color(names: &[&str], defines: &HashMap<String, String>) -> Option<Rgba> {
    names.iter().find_map(|name| resolve_color(name, defines))
}

pub fn theme_colors(defines: &HashMap<String, String>) -> Option<ThemeColors> {
    let active_bg = first_color(&["wm_bg", "headerbar_bg_color", "theme_bg_color", "bg_color"], defines)?;
    let title = first_color(&["wm_title", "headerbar_fg_color", "theme_fg_color", "fg_color"], defines)?;
    let inactive_bg = first_color(
        &["wm_bg_unfocused", "headerbar_backdrop_color", "theme_unfocused_bg_color"],
        defines,
    )
    .unwrap_or(active_bg);
    let inactive_title = first_color(
        &["wm_title_unfocused", "theme_unfocused_fg_color", "insensitive_fg_color"],
        defines,
    )
    .unwrap_or([title[0], title[1], title[2], title[3] * 0.6]);
    let border = first_color(&["wm_border", "borders", "unfocused_borders"], defines)
        .unwrap_or([0.0, 0.0, 0.0, 0.25]);
    let close_button = first_color(&["wm_button_close_bg"], defines)
        .map(|background| (background, first_color(&["wm_icon_close_bg"], defines).unwrap_or(title)));
    Some(ThemeColors {
        active_bg,
        inactive_bg,
        title,
        inactive_title,
        border,
        close_button,
    })
}

pub fn theme_search_dirs() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".local/share")));
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    data_home
        .map(|dir| dir.join("themes"))
        .into_iter()
        .chain(home.map(|home| home.join(".themes")))
        .chain(
            data_dirs
                .split(':')
                .filter(|dir| !dir.is_empty())
                .map(|dir| Path::new(dir).join("themes")),
        )
        .collect()
}

pub fn find_theme_css(theme: &str, prefer_dark: bool, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    if theme.is_empty() || theme.contains('/') || theme.starts_with('.') {
        return None;
    }
    let files: &[&str] = if prefer_dark {
        &["gtk-dark.css", "gtk.css"]
    } else {
        &["gtk.css"]
    };
    search_dirs.iter().find_map(|dir| {
        ["gtk-3.0", "gtk-4.0"].iter().find_map(|version| {
            files
                .iter()
                .map(|file| dir.join(theme).join(version).join(file))
                .find(|path| path.is_file())
        })
    })
}

pub fn load_css_with_imports(path: &Path) -> String {
    let mut css = String::new();
    append_css(path, 0, &mut css);
    css
}

fn append_css(path: &Path, depth: usize, css: &mut String) {
    let Ok(contents) = fs::read_to_string(path) else {
        return;
    };
    if depth < MAX_IMPORT_DEPTH {
        for import in imported_files(&contents) {
            if let Some(parent) = path.parent() {
                append_css(&parent.join(import), depth + 1, css);
            }
        }
    }
    css.push_str(&contents);
    css.push('\n');
}

fn imported_files(css: &str) -> Vec<String> {
    strip_comments(css)
        .split(';')
        .filter_map(|statement| {
            let target = statement.trim().strip_prefix("@import")?.trim();
            let target = target
                .strip_prefix("url(")
                .and_then(|inner| inner.strip_suffix(')'))
                .unwrap_or(target)
                .trim()
                .trim_matches(|character| character == '"' || character == '\'');
            (!target.contains(':') && !target.starts_with('/')).then(|| target.to_string())
        })
        .collect()
}

pub fn load_theme_colors(theme: &str, prefer_dark: bool) -> Option<ThemeColors> {
    let path = find_theme_css(theme, prefer_dark, &theme_search_dirs())?;
    let colors = theme_colors(&parse_define_colors(&load_css_with_imports(&path)));
    if colors.is_none() {
        tracing::debug!(theme, path = %path.display(), "GTK theme defines no usable titlebar colors");
    }
    colors
}

#[cfg(test)]
#[path = "../../tests/gtk_theme.rs"]
mod tests;
