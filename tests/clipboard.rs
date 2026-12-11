use super::{
    ClipboardData, MAX_CLIPBOARD_TYPES, PASSWORD_HINT_MIME, capturable_mime_types, should_persist,
};

fn mimes(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn copied_text_and_images_are_both_kept_so_paste_works_in_any_app() {
    let offered = mimes(&["text/plain;charset=utf-8", "text/html", "image/png"]);
    assert_eq!(capturable_mime_types(&offered), offered);
}

#[test]
fn copied_passwords_from_a_password_manager_are_never_kept() {
    assert!(!should_persist(&mimes(&["text/plain", PASSWORD_HINT_MIME])));
    assert!(should_persist(&mimes(&["text/plain", "text/html"])));
}

#[test]
fn x11_bookkeeping_targets_are_not_treated_as_clipboard_content() {
    let offered = mimes(&["TARGETS", "MULTIPLE", "TIMESTAMP", "SAVE_TARGETS", "DELETE", "UTF8_STRING"]);
    assert_eq!(capturable_mime_types(&offered), mimes(&["UTF8_STRING"]));
}

#[test]
fn duplicate_and_empty_types_from_buggy_apps_are_collapsed() {
    let offered = mimes(&["text/plain", "", "text/plain", "image/png", "image/png"]);
    assert_eq!(capturable_mime_types(&offered), mimes(&["text/plain", "image/png"]));
}

#[test]
fn an_app_offering_hundreds_of_types_cannot_make_the_compositor_open_hundreds_of_pipes() {
    let offered: Vec<String> = (0..500).map(|index| format!("application/x-type-{index}")).collect();
    let kept = capturable_mime_types(&offered);
    assert_eq!(kept.len(), MAX_CLIPBOARD_TYPES);
    assert_eq!(kept[0], "application/x-type-0");
}

#[test]
fn pasting_after_the_source_app_quit_returns_the_exact_bytes_for_each_type() {
    let data = ClipboardData::new(vec![
        ("text/plain".to_string(), b"hello".to_vec()),
        ("image/png".to_string(), vec![0x89, b'P', b'N', b'G']),
    ]);
    assert_eq!(data.mime_types(), mimes(&["text/plain", "image/png"]));
    assert_eq!(data.bytes_for("text/plain").as_deref(), Some(&b"hello"[..]));
    assert_eq!(
        data.bytes_for("image/png").as_deref(),
        Some(&[0x89, b'P', b'N', b'G'][..])
    );
}

#[test]
fn pasting_a_type_that_was_never_copied_returns_nothing() {
    let data = ClipboardData::new(vec![("text/plain".to_string(), b"hello".to_vec())]);
    assert_eq!(data.bytes_for("image/png"), None);
}

#[test]
fn an_empty_copy_is_still_a_valid_clipboard_entry() {
    let data = ClipboardData::new(vec![("text/plain".to_string(), Vec::new())]);
    assert_eq!(data.bytes_for("text/plain").as_deref(), Some(&[][..]));
}
