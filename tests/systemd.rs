use super::passed_fd_names;

#[test]
fn file_descriptors_kept_by_systemd_come_back_with_their_names() {
    assert_eq!(
        passed_fd_names(Some("42"), Some("2"), Some("wayland-1:wayland-1.lock"), 42),
        ["wayland-1", "wayland-1.lock"]
    );
}

#[test]
fn file_descriptors_meant_for_another_process_are_left_alone() {
    assert!(passed_fd_names(Some("41"), Some("2"), Some("wayland-1:wayland-1.lock"), 42).is_empty());
    assert!(passed_fd_names(None, Some("2"), None, 42).is_empty());
}

#[test]
fn file_descriptors_without_a_name_are_still_counted() {
    assert_eq!(passed_fd_names(Some("42"), Some("2"), None, 42), ["unknown", "unknown"]);
    assert!(passed_fd_names(Some("42"), Some("many"), None, 42).is_empty());
}
