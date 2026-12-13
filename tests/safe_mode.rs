use super::{SafeMode, crash_report_name, describe_exit, gpu_marker_path, panic_report_path, parse_launch_options};
use std::{ffi::OsString, path::Path};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn the_session_can_start_lunox_normally_in_safe_mode_or_in_minimal_mode() {
    let normal = parse_launch_options(args(&["--command", "lushell"]));
    assert_eq!(normal.safe_mode, SafeMode::Off);
    assert_eq!(normal.rest, args(&["--command", "lushell"]));

    assert_eq!(parse_launch_options(args(&["--safe-mode"])).safe_mode, SafeMode::Safe);
    assert_eq!(parse_launch_options(args(&["--safe-mode=minimal"])).safe_mode, SafeMode::Minimal);
    assert!(parse_launch_options(args(&["--version"])).show_version);
}

#[test]
fn an_app_argument_that_looks_like_a_flag_is_left_for_the_app() {
    let options = parse_launch_options(args(&["--command", "foot", "--safe-mode"]));
    assert_eq!(options.safe_mode, SafeMode::Off);
    assert_eq!(options.rest, args(&["--command", "foot", "--safe-mode"]));
}

#[test]
fn the_crash_dialog_explains_how_lunox_stopped_in_plain_words() {
    assert!(describe_exit(Some(134)).contains("stopped responding"));
    assert!(describe_exit(Some(139)).contains("crashed"));
    assert!(describe_exit(Some(101)).contains("internal error"));
    assert!(describe_exit(Some(3)).contains("exit status 3"));
    assert!(describe_exit(None).contains("unexpectedly"));
}

#[test]
fn crash_reports_get_a_dated_name_and_panics_are_kept_in_the_runtime_folder() {
    assert_eq!(crash_report_name("20261212-194200"), "lunox-crash-20261212-194200.txt");
    assert_eq!(
        panic_report_path(Path::new("/run/user/1000")),
        Path::new("/run/user/1000/lunox/panic.txt")
    );
}

#[test]
fn the_gpu_set_up_marker_is_where_the_session_script_looks_for_it() {
    assert_eq!(
        gpu_marker_path(Path::new("/run/user/1000")),
        Path::new("/run/user/1000/lunox/gpu-starting")
    );
}
