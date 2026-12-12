use super::{
    RememberedState, RememberedWindow, WindowMemory, desktop_file_for, restored_location, should_restore_apps,
};
use smithay::utils::{Point, Rectangle, Size};

fn files() -> RememberedWindow {
    RememberedWindow {
        geometry: Rectangle::new(Point::from((120, 80)), Size::from((900, 600))),
        state: RememberedState::Maximized,
        output: "DP-1".into(),
    }
}

#[test]
fn remembered_windows_and_open_apps_survive_a_save_and_load() {
    let mut memory = WindowMemory::default();
    memory.remember("org.gnome.Nautilus", files());
    memory.open_apps = vec!["org.gnome.Nautilus".into(), "firefox".into()];
    let loaded = WindowMemory::parse(&memory.serialize());
    assert_eq!(loaded, memory);
}

#[test]
fn damaged_or_hostile_lines_in_the_memory_file_are_skipped() {
    let text = "window\tfoot\t1\t2\t-5\t10\tnormal\tDP-1\nwindow\tfoot\tx\t2\t3\t4\tnormal\tDP-1\nwindow\tfoot\t1\t2\t3\t4\tsideways\tDP-1\ngarbage\nopen\t\nopen\tfoot\nopen\tfoot\n";
    let memory = WindowMemory::parse(text);
    assert!(memory.windows.is_empty());
    assert_eq!(memory.open_apps, vec!["foot".to_string()]);
}

#[test]
fn an_app_id_with_tabs_or_newlines_cannot_corrupt_the_memory_file() {
    let mut memory = WindowMemory::default();
    memory.remember("evil\tapp\nopen\tx", files());
    let text = memory.serialize();
    assert_eq!(text.lines().count(), 1);
}

#[test]
fn a_window_returns_to_its_place_only_if_that_place_is_still_on_a_screen() {
    let screens = [Rectangle::new(Point::from((0, 0)), Size::from((1920, 1080)))];
    assert_eq!(restored_location(&files(), &screens), Some(Point::from((120, 80))));
    let unplugged = RememberedWindow {
        geometry: Rectangle::new(Point::from((2500, 100)), Size::from((800, 600))),
        ..files()
    };
    assert_eq!(restored_location(&unplugged, &screens), None);
}

#[test]
fn apps_are_reopened_at_login_like_kde_unless_the_user_chose_otherwise() {
    assert!(should_restore_apps("always", false));
    assert!(should_restore_apps("always", true));
    assert!(!should_restore_apps("after-crash", false));
    assert!(should_restore_apps("after-crash", true));
    assert!(!should_restore_apps("never", true));
}

#[test]
fn an_app_is_found_by_its_app_id_in_the_application_folders() {
    let root = std::env::temp_dir().join(format!("lunox-apps-{}", std::process::id()));
    let applications = root.join("applications");
    std::fs::create_dir_all(&applications).unwrap();
    std::fs::write(applications.join("org.gnome.Nautilus.desktop"), "[Desktop Entry]\n").unwrap();
    std::fs::write(applications.join("foot.desktop"), "[Desktop Entry]\n").unwrap();
    let dirs = vec![root.clone()];
    assert_eq!(
        desktop_file_for("org.gnome.Nautilus", &dirs),
        Some(applications.join("org.gnome.Nautilus.desktop"))
    );
    assert_eq!(desktop_file_for("Foot", &dirs), Some(applications.join("foot.desktop")));
    assert_eq!(desktop_file_for("missing", &dirs), None);
    std::fs::remove_dir_all(root).unwrap();
}
