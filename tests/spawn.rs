use super::{ChildEnvironment, TERMINALS, parse_initial_command, run_first_available};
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
