use super::{Backend, choose_backend};

#[test]
fn login_screen_session_refuses_to_start_nested_without_an_explicit_backend() {
    assert!(choose_backend(None, Some("wayland"), false).is_err());
    assert_eq!(
        choose_backend(Some("tty"), Some("wayland"), false).unwrap(),
        Backend::Tty
    );
}

#[test]
fn starts_nested_inside_another_desktop_and_on_the_gpu_from_a_text_console() {
    assert_eq!(choose_backend(None, Some("wayland"), true).unwrap(), Backend::Nested);
    assert_eq!(choose_backend(None, Some("tty"), false).unwrap(), Backend::Tty);
    assert!(choose_backend(None, Some("x11"), true).is_err());
    assert!(choose_backend(Some("bogus"), None, false).is_err());
}
