use super::{Backend, choose_backend};

#[test]
fn display_manager_session_needs_the_tty_override() {
    assert!(choose_backend(None, Some("wayland"), false).is_err());
    assert_eq!(
        choose_backend(Some("tty"), Some("wayland"), false).unwrap(),
        Backend::Tty
    );
}

#[test]
fn detects_backend_from_the_environment_when_not_forced() {
    assert_eq!(choose_backend(None, Some("wayland"), true).unwrap(), Backend::Nested);
    assert_eq!(choose_backend(None, Some("tty"), false).unwrap(), Backend::Tty);
    assert!(choose_backend(None, Some("x11"), true).is_err());
    assert!(choose_backend(Some("bogus"), None, false).is_err());
}
