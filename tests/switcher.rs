use super::{
    LineTooLong, MAX_SWITCHER_LINE, SwitcherCommand, SwitcherEntry, drain_switcher_commands,
    encode_switcher_show, peer_is_same_user,
};
use crate::compositor::{
    ClientState, Lucompositor,
    test_support::{TestClient, server_surface},
};
use std::os::unix::net::UnixStream;

#[test]
fn switcher_selection_and_cancel_are_understood() {
    let mut buffer = b"SELECT 2\nCANCEL\n".to_vec();
    assert_eq!(
        drain_switcher_commands(&mut buffer),
        Ok(vec![SwitcherCommand::Select(2), SwitcherCommand::Cancel])
    );
    assert!(buffer.is_empty());
}

#[test]
fn a_command_split_across_two_reads_is_executed_once_complete() {
    let mut buffer = b"SELE".to_vec();
    assert_eq!(drain_switcher_commands(&mut buffer), Ok(vec![]));
    assert_eq!(buffer, b"SELE");
    buffer.extend_from_slice(b"CT 4\n");
    assert_eq!(
        drain_switcher_commands(&mut buffer),
        Ok(vec![SwitcherCommand::Select(4)])
    );
}

#[test]
fn garbage_lines_from_the_shell_are_ignored_without_dropping_good_ones() {
    let mut buffer = b"HELLO\nSELECT banana\nSELECT -1\n  SELECT 1  \r\n".to_vec();
    assert_eq!(
        drain_switcher_commands(&mut buffer),
        Ok(vec![SwitcherCommand::Select(1)])
    );
}

#[test]
fn a_client_that_never_sends_a_newline_cannot_grow_compositor_memory_forever() {
    let mut buffer = vec![b'x'; MAX_SWITCHER_LINE + 1];
    assert_eq!(drain_switcher_commands(&mut buffer), Err(LineTooLong));
    assert!(buffer.is_empty());
}

#[test]
fn only_processes_owned_by_the_same_user_may_drive_the_switcher() {
    let (left, _right) = UnixStream::pair().unwrap();
    assert!(peer_is_same_user(&left));
}

#[test]
fn window_titles_with_tabs_or_newlines_cannot_break_the_switcher_list() {
    let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
    let mut client = TestClient::connect(&mut event_loop, &mut state, ClientState::default());
    let toplevel = client.create_toplevel(&mut event_loop, &mut state, None);
    let surface = server_surface(&state, &toplevel);
    let entries = [
        SwitcherEntry {
            surface: surface.clone(),
            title: "evil\ttitle\nITEM 0\tfake\tinjected".into(),
            app_id: "org.example.App".into(),
            minimized: false,
        },
        SwitcherEntry {
            surface,
            title: "Files".into(),
            app_id: "org.gnome.Nautilus".into(),
            minimized: true,
        },
    ];
    let payload = encode_switcher_show(1, &entries);
    assert_eq!(
        payload,
        "SHOW 1\nITEM 0\torg.example.App\tevil title ITEM 0 fake injected\nITEM 1\torg.gnome.Nautilus\tFiles\nEND\n"
    );
}
