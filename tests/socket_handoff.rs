use super::{hold_free_socket, socket_paths};

#[test]
fn wayland_sockets_and_their_lock_files_follow_the_usual_names() {
    let (name, socket, lock) = socket_paths(std::path::Path::new("/run/user/1000"), 3);
    assert_eq!(name, "wayland-3");
    assert_eq!(socket, std::path::Path::new("/run/user/1000/wayland-3"));
    assert_eq!(lock, std::path::Path::new("/run/user/1000/wayland-3.lock"));
}

#[test]
fn a_second_session_never_takes_a_socket_that_is_already_held() {
    let dir = std::env::temp_dir().join(format!("lunox-sockets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = hold_free_socket(&dir).unwrap();
    let second = hold_free_socket(&dir).unwrap();
    assert_eq!(first.name, "wayland-1");
    assert_eq!(second.name, "wayland-2");
    drop(first);
    let third = hold_free_socket(&dir).unwrap();
    assert_eq!(third.name, "wayland-1");
    drop((second, third));
    std::fs::remove_dir_all(dir).unwrap();
}
