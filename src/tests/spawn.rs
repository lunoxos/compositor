use super::{TERMINALS, run_first_available};
use std::{io, os::unix::process::ExitStatusExt, process::ExitStatus};

#[test]
fn skips_missing_terminals_and_stops_at_the_first_that_runs() {
    let mut tried = Vec::new();
    run_first_available(&[("a", &[]), ("b", &[]), ("c", &[]), ("d", &[])], |program, _| {
        tried.push(program.to_string());
        if program == "c" {
            Ok(ExitStatus::from_raw(0))
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    });
    assert_eq!(tried, ["a", "b", "c"]);
}

#[test]
fn a_terminal_that_fails_to_launch_is_not_replaced_by_the_next_one() {
    let mut tried = 0;
    run_first_available(&[("a", &[]), ("b", &[])], |_, _| {
        tried += 1;
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert_eq!(tried, 1);
}

#[test]
fn passes_each_terminals_arguments_to_the_launcher() {
    let mut launched = None;
    run_first_available(&[("term", &["--new-window"])], |program, args| {
        launched = Some((
            program.to_string(),
            args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
        ));
        Ok(ExitStatus::from_raw(0))
    });
    assert_eq!(
        launched,
        Some(("term".to_string(), vec!["--new-window".to_string()]))
    );
}

#[test]
fn ptyxis_is_always_asked_for_a_new_window() {
    let (_, args) = TERMINALS.iter().find(|(program, _)| *program == "ptyxis").unwrap();
    assert_eq!(*args, ["--new-window"]);
}
