use super::{
    find_theme_css, load_css_with_imports, parse_color, parse_define_colors, resolve_color,
    theme_colors,
};
use std::{collections::HashMap, fs, path::PathBuf};

fn close(left: [f32; 4], right: [f32; 4]) -> bool {
    left.iter().zip(right).all(|(a, b)| (a - b).abs() < 0.002)
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lunox-theme-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const MINT_STYLE: &str = r#"
/* Mint-Y style theme */
@define-color theme_fg_color rgba(255, 255, 255, 0.87);
@define-color theme_bg_color #2e2e33;
@define-color borders #202023;
@define-color wm_title @theme_fg_color;
@define-color wm_title_unfocused #A7A7AB;
@define-color wm_bg #222226;
@define-color wm_bg_unfocused #26262a;
@define-color wm_border #18181b;
@define-color wm_button_close_bg #0c75de;
@define-color wm_icon_close_bg #F8F8F8;
@define-color insensitive_fg_color alpha(white, 0.5);
window { background: @theme_bg_color; }
"#;

#[test]
fn titlebars_use_the_same_window_manager_colors_cinnamon_reads_from_the_theme() {
    let colors = theme_colors(&parse_define_colors(MINT_STYLE)).unwrap();
    assert!(close(colors.active_bg, [0x22 as f32 / 255.0, 0x22 as f32 / 255.0, 0x26 as f32 / 255.0, 1.0]));
    assert!(close(colors.inactive_bg, [0x26 as f32 / 255.0, 0x26 as f32 / 255.0, 0x2a as f32 / 255.0, 1.0]));
    assert!(close(colors.title, [1.0, 1.0, 1.0, 0.87]));
    assert!(close(colors.border, [0x18 as f32 / 255.0, 0x18 as f32 / 255.0, 0x1b as f32 / 255.0, 1.0]));
    let (close_bg, close_icon) = colors.close_button.unwrap();
    assert!(close(close_bg, [0x0c as f32 / 255.0, 0x75 as f32 / 255.0, 0xde as f32 / 255.0, 1.0]));
    assert!(close(close_icon, [0xf8 as f32 / 255.0, 0xf8 as f32 / 255.0, 0xf8 as f32 / 255.0, 1.0]));
}

#[test]
fn themes_without_window_manager_colors_fall_back_to_the_header_bar_and_window_colors() {
    let css = "@define-color theme_bg_color #ffffff; @define-color theme_fg_color #000; @define-color headerbar_bg_color #ebebeb;";
    let colors = theme_colors(&parse_define_colors(css)).unwrap();
    let grey = 0xeb as f32 / 255.0;
    assert!(close(colors.active_bg, [grey, grey, grey, 1.0]));
    assert!(close(colors.title, [0.0, 0.0, 0.0, 1.0]));
    assert!(close(colors.inactive_title, [0.0, 0.0, 0.0, 0.6]));
    assert_eq!(colors.close_button, None);
}

#[test]
fn a_theme_without_any_known_colors_is_ignored_instead_of_drawing_garbage() {
    assert_eq!(theme_colors(&parse_define_colors("button { color: red; }")), None);
    assert_eq!(theme_colors(&parse_define_colors("@define-color theme_bg_color frobnicate(#fff);")), None);
}

#[test]
fn every_css_color_notation_used_by_common_themes_is_understood() {
    let none = HashMap::new();
    assert_eq!(parse_color("#fff", &none, 0), Some([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(parse_color("#00000080", &none, 0).map(|c| (c[3] * 255.0).round()), Some(128.0));
    assert_eq!(parse_color("rgb(255, 0, 0)", &none, 0), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(parse_color("rgba(0, 0, 255, 0.5)", &none, 0), Some([0.0, 0.0, 1.0, 0.5]));
    assert_eq!(parse_color("rgb(100%, 50%, 0%)", &none, 0), Some([1.0, 0.5, 0.0, 1.0]));
    assert_eq!(parse_color("alpha(black, 0.35)", &none, 0), Some([0.0, 0.0, 0.0, 0.35]));
    assert_eq!(parse_color("mix(#ffffff, #000000, 0.5)", &none, 0), Some([0.5, 0.5, 0.5, 1.0]));
    assert_eq!(parse_color("frobnicate(#fff)", &none, 0), None);
    assert_eq!(parse_color("#12345", &none, 0), None);
}

#[test]
fn a_theme_that_references_itself_in_a_loop_does_not_hang_the_compositor() {
    let defines = parse_define_colors("@define-color a @b; @define-color b @a;");
    assert_eq!(resolve_color("a", &defines), None);
}

#[test]
fn colors_defined_in_imported_files_are_found() {
    let dir = temp_dir("imports");
    fs::write(dir.join("colors.css"), "@define-color wm_bg #123456;").unwrap();
    fs::write(
        dir.join("gtk.css"),
        "@import url(\"colors.css\");\n@import url(\"resource:///org/gtk/libgtk/theme/Adwaita/gtk.css\");\n@define-color wm_title #ffffff;",
    )
    .unwrap();
    let colors = theme_colors(&parse_define_colors(&load_css_with_imports(&dir.join("gtk.css")))).unwrap();
    assert!(close(colors.active_bg, [0x12 as f32 / 255.0, 0x34 as f32 / 255.0, 0x56 as f32 / 255.0, 1.0]));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_theme_in_the_home_folder_wins_and_the_dark_variant_is_used_when_dark_is_preferred() {
    let home_themes = temp_dir("home");
    let system_themes = temp_dir("system");
    for dir in [&home_themes, &system_themes] {
        fs::create_dir_all(dir.join("Custom/gtk-3.0")).unwrap();
        fs::write(dir.join("Custom/gtk-3.0/gtk.css"), "").unwrap();
    }
    fs::write(home_themes.join("Custom/gtk-3.0/gtk-dark.css"), "").unwrap();
    let dirs = [home_themes.clone(), system_themes.clone()];

    assert_eq!(find_theme_css("Custom", false, &dirs), Some(home_themes.join("Custom/gtk-3.0/gtk.css")));
    assert_eq!(find_theme_css("Custom", true, &dirs), Some(home_themes.join("Custom/gtk-3.0/gtk-dark.css")));
    assert_eq!(find_theme_css("Missing", false, &dirs), None);
    assert_eq!(find_theme_css("../Custom", false, &dirs), None);
    let _ = fs::remove_dir_all(home_themes);
    let _ = fs::remove_dir_all(system_themes);
}

#[test]
fn the_installed_mint_y_dark_blue_theme_gives_dark_titlebars_with_a_blue_close_button() {
    let dirs = [PathBuf::from("/usr/share/themes")];
    let Some(path) = find_theme_css("Mint-Y-Dark-Blue", false, &dirs) else {
        return;
    };
    let colors = theme_colors(&parse_define_colors(&load_css_with_imports(&path))).unwrap();
    assert!(colors.active_bg[..3].iter().all(|channel| *channel < 0.3));
    let (close_bg, _) = colors.close_button.unwrap();
    assert!(close_bg[2] > close_bg[0]);
}

#[test]
fn themes_that_derive_titlebar_colors_with_shade_lighter_darker_or_mix_are_understood() {
    let none = HashMap::new();
    let grey = parse_color("shade(#808080, 0.5)", &none, 0).unwrap();
    assert!(close(grey, [0x80 as f32 / 255.0 * 0.5, 0x80 as f32 / 255.0 * 0.5, 0x80 as f32 / 255.0 * 0.5, 1.0]));
    let red = parse_color("shade(#ff0000, 1.0)", &none, 0).unwrap();
    assert!(close(red, [1.0, 0.0, 0.0, 1.0]));
    let darker = parse_color("darker(#ff0000)", &none, 0).unwrap();
    assert!(close(darker, [0.595, 0.105, 0.105, 1.0]), "{darker:?}");
    let lighter = parse_color("lighter(#404040)", &none, 0).unwrap();
    assert!(lighter[0] > 0x40 as f32 / 255.0);
    let defines = parse_define_colors("@define-color base #2e2e33; @define-color wm_bg shade(@base, 0.8); @define-color wm_title mix(@base, white, 0.9);");
    let colors = theme_colors(&defines).unwrap();
    assert!(colors.active_bg[0] < 0x2e as f32 / 255.0);
    assert!(colors.title[0] > 0.8);
}
