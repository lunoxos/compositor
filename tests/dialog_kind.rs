use super::{DialogKind, classify_dialog};
use smithay::wayland::shell::xdg::dialog::ToplevelDialogHint;

#[test]
fn a_modal_dialog_with_a_parent_is_attached_to_it() {
    assert_eq!(classify_dialog(ToplevelDialogHint::Modal, true), (DialogKind::Modal, true));
}

#[test]
fn a_dialog_the_app_marks_as_not_modal_stays_free_to_move() {
    assert_eq!(classify_dialog(ToplevelDialogHint::Dialog, true), (DialogKind::Dialog, false));
}

#[test]
fn older_apps_that_only_set_a_parent_keep_the_previous_attached_behaviour() {
    assert_eq!(classify_dialog(ToplevelDialogHint::Unknown, true), (DialogKind::Dialog, true));
    assert_eq!(classify_dialog(ToplevelDialogHint::Unknown, false), (DialogKind::Window, false));
}

#[test]
fn a_modal_window_without_a_parent_has_nothing_to_attach_to() {
    assert_eq!(classify_dialog(ToplevelDialogHint::Modal, false), (DialogKind::Modal, false));
}
