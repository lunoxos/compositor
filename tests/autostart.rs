use super::{autostart_files, exec_argv, parse_desktop_entry, should_autostart};
use std::fs;

const SPICE_AGENT: &str = "[Desktop Entry]\nName=Spice vdagent\nComment=Agent for Spice guests\nExec=/usr/bin/spice-vdagent\nTerminal=false\nType=Application\nCategories=\nX-GNOME-Autostart-Phase=WindowManager\nNoDisplay=true\n";

#[test]
fn the_vm_clipboard_agent_starts_in_a_lunox_session() {
    let entry = parse_desktop_entry(SPICE_AGENT);
    assert!(should_autostart(&entry, &["Lunox"]));
    assert_eq!(exec_argv(entry.exec.as_deref().unwrap()), Some(vec!["/usr/bin/spice-vdagent".to_string()]));
}

#[test]
fn gnome_only_services_are_not_started_in_lunox() {
    let entry = parse_desktop_entry("[Desktop Entry]\nType=Application\nExec=gsd-power\nOnlyShowIn=GNOME;\n");
    assert!(!should_autostart(&entry, &["Lunox"]));
    assert!(should_autostart(&entry, &["GNOME"]));
}

#[test]
fn entries_that_exclude_lunox_or_are_switched_off_are_skipped() {
    let excluded = parse_desktop_entry("[Desktop Entry]\nType=Application\nExec=tool\nNotShowIn=KDE;Lunox;\n");
    let hidden = parse_desktop_entry("[Desktop Entry]\nType=Application\nExec=tool\nHidden=true\n");
    let disabled = parse_desktop_entry("[Desktop Entry]\nType=Application\nExec=tool\nX-GNOME-Autostart-enabled=false\n");
    let link = parse_desktop_entry("[Desktop Entry]\nType=Link\nURL=https://example.org\n");
    for entry in [excluded, hidden, disabled, link] {
        assert!(!should_autostart(&entry, &["Lunox"]), "{entry:?}");
    }
}

#[test]
fn keys_in_desktop_actions_do_not_override_the_main_entry() {
    let entry = parse_desktop_entry("[Desktop Entry]\nType=Application\nExec=real\n[Desktop Action other]\nExec=fake\nHidden=true\n");
    assert_eq!(entry.exec.as_deref(), Some("real"));
    assert!(!entry.hidden);
}

#[test]
fn exec_lines_keep_quoted_arguments_and_drop_file_placeholders() {
    assert_eq!(
        exec_argv(r#"/usr/bin/app --title "My App" %U"#),
        Some(vec!["/usr/bin/app".into(), "--title".into(), "My App".into()])
    );
    assert_eq!(exec_argv(r#"sh -c "echo \"hi\" 100%%""#), Some(vec!["sh".into(), "-c".into(), r#"echo "hi" 100%"#.into()]));
    assert_eq!(exec_argv(r#"broken "quote"#), None);
    assert_eq!(exec_argv("%U"), None);
}

#[test]
fn a_users_own_autostart_entry_replaces_the_system_one_with_the_same_name() {
    let base = std::env::temp_dir().join(format!("lunox-autostart-{}", std::process::id()));
    let user = base.join("user");
    let system = base.join("system");
    fs::create_dir_all(&user).unwrap();
    fs::create_dir_all(&system).unwrap();
    fs::write(user.join("agent.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
    fs::write(system.join("agent.desktop"), SPICE_AGENT).unwrap();
    fs::write(system.join("other.desktop"), SPICE_AGENT).unwrap();
    fs::write(system.join("notes.txt"), "").unwrap();

    let files = autostart_files(&[user.clone(), system.clone()]);
    let names: Vec<_> = files.iter().map(|(name, path)| (name.as_str(), path.clone())).collect();
    assert_eq!(names, [("agent.desktop", user.join("agent.desktop")), ("other.desktop", system.join("other.desktop"))]);
    let _ = fs::remove_dir_all(base);
}
