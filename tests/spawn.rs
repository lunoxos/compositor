use super::{
    ACTIVATION_ENVIRONMENT, ChildEnvironment, SESSION_START_SCRIPT, TERMINALS, parse_initial_command,
    restart_delay, run_first_available,
};
use std::{ffi::OsString, io, process::Command};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn terminal_shortcut_skips_terminals_that_are_not_installed() {
    let mut tried = Vec::new();
    let launched = run_first_available("test", &[("a", &[]), ("b", &[]), ("c", &[]), ("d", &[])], |program, _| {
        tried.push(program.to_string());
        if program == "c" {
            Ok(())
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    });
    assert!(launched);
    assert_eq!(tried, ["a", "b", "c"]);
}

#[test]
fn terminal_shortcut_does_not_open_a_second_terminal_when_the_first_one_is_broken() {
    let mut tried = 0;
    let launched = run_first_available("test", &[("a", &[]), ("b", &[])], |_, _| {
        tried += 1;
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert!(!launched);
    assert_eq!(tried, 1);
}

#[test]
fn terminal_shortcut_reports_failure_when_no_terminal_is_installed() {
    let launched = run_first_available("test", &[("a", &[]), ("b", &[])], |_, _| {
        Err(io::ErrorKind::NotFound.into())
    });
    assert!(!launched);
}

#[test]
fn terminal_shortcut_passes_each_terminals_own_arguments() {
    let mut launched = None;
    run_first_available("test", &[("term", &["--new-window"])], |program, args| {
        launched = Some((
            program.to_string(),
            args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
        ));
        Ok(())
    });
    assert_eq!(
        launched,
        Some(("term".to_string(), vec!["--new-window".to_string()]))
    );
}

#[test]
fn ptyxis_opens_a_new_window_instead_of_a_tab_in_a_hidden_one() {
    let (_, args) = TERMINALS.iter().find(|(program, _)| *program == "ptyxis").unwrap();
    assert_eq!(*args, ["--new-window"]);
}

#[test]
fn startup_command_after_dash_c_keeps_every_argument_including_spaces() {
    assert_eq!(
        parse_initial_command(args(&["-c", "gnome-text-editor", "my notes.txt"])),
        Some(args(&["gnome-text-editor", "my notes.txt"]))
    );
    assert_eq!(
        parse_initial_command(args(&["--command", "foot", "-e", "htop"])),
        Some(args(&["foot", "-e", "htop"]))
    );
}

#[test]
fn startup_command_is_ignored_when_missing_or_unknown() {
    assert_eq!(parse_initial_command(args(&[])), None);
    assert_eq!(parse_initial_command(args(&["-c"])), None);
    assert_eq!(parse_initial_command(args(&["--verbose", "foot"])), None);
}

#[test]
fn launched_apps_see_the_compositor_display_without_touching_the_compositor_process() {
    let before = std::env::var_os("LUNOX_TEST_CHILD_ONLY");
    let mut environment = ChildEnvironment::default();
    environment.set("LUNOX_TEST_CHILD_ONLY", "wayland-9");
    let mut command = Command::new("sh");
    command.arg("-c").arg("printf %s \"$LUNOX_TEST_CHILD_ONLY\"");
    environment.apply(&mut command);
    let output = command.output().expect("run sh");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "wayland-9");
    assert_eq!(std::env::var_os("LUNOX_TEST_CHILD_ONLY"), before);
}

#[test]
fn xwayland_shutdown_removes_display_from_apps_launched_afterwards() {
    let mut environment = ChildEnvironment::default();
    environment.set("DISPLAY", ":1");
    environment.set("WAYLAND_DISPLAY", "wayland-1");
    environment.remove("DISPLAY");
    assert_eq!(environment.get("DISPLAY"), None);
    assert_eq!(environment.get("WAYLAND_DISPLAY"), Some("wayland-1"));
    assert_eq!(environment.iter().count(), 1);
}

#[test]
fn changing_the_cursor_theme_overwrites_the_old_value_for_new_apps() {
    let mut environment = ChildEnvironment::default();
    environment.set("XCURSOR_THEME", "Adwaita");
    environment.set("XCURSOR_THEME", "Bibata");
    assert_eq!(environment.get("XCURSOR_THEME"), Some("Bibata"));
}

fn fake_tools(names: &[&str]) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("lunox-session-test-{}-{}", std::process::id(), names.join("-")));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("calls.log");
    for name in names {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> '{}'\n", log.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (dir, log)
}

fn run_session_start(dir: &std::path::Path) {
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(SESSION_START_SCRIPT)
        .arg("lunox-session")
        .args(ACTIVATION_ENVIRONMENT)
        .env("PATH", dir)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn login_hands_the_display_to_systemd_and_dbus_then_starts_the_graphical_session() {
    let (dir, log) = fake_tools(&["dbus-update-activation-environment", "systemctl"]);
    run_session_start(&dir);
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY"));
    assert_eq!(lines[1], "systemctl --user start lunox-session.target");
}

#[test]
fn without_the_dbus_tool_the_display_still_reaches_systemd() {
    let (dir, log) = fake_tools(&["systemctl"]);
    run_session_start(&dir);
    let calls = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert!(lines[0].starts_with("systemctl --user import-environment WAYLAND_DISPLAY DISPLAY"));
    assert_eq!(lines[1], "systemctl --user start lunox-session.target");
}

#[test]
fn a_crashing_shell_is_restarted_quickly_at_first_then_at_most_every_thirty_seconds() {
    use std::time::Duration;
    assert_eq!(restart_delay(0), Duration::from_secs(1));
    assert_eq!(restart_delay(1), Duration::from_secs(2));
    assert_eq!(restart_delay(4), Duration::from_secs(16));
    assert_eq!(restart_delay(5), Duration::from_secs(30));
    assert_eq!(restart_delay(50), Duration::from_secs(30));
}

#[test]
fn a_flood_of_bells_plays_at_most_one_sound_per_moment() {
    use super::{BELL_GAP, BELL_SOUNDS, bell_due};
    let now = std::time::Instant::now();
    assert!(bell_due(None, now));
    assert!(!bell_due(Some(now), now + BELL_GAP / 2));
    assert!(bell_due(Some(now), now + BELL_GAP));
    assert_eq!(BELL_SOUNDS[0].0, "canberra-gtk-play");
}
