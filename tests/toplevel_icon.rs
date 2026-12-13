use super::{encode_icon, icon_file_name};

#[test]
fn icon_messages_name_the_app_and_the_icon_on_one_line() {
    assert_eq!(encode_icon("org.gnome.Nautilus", "folder").as_deref(), Some("ICON org.gnome.Nautilus\tfolder\n"));
    assert_eq!(encode_icon("bad\tid", "x\ny").as_deref(), Some("ICON bad id\tx y\n"));
    assert_eq!(encode_icon("", "folder"), None);
    assert_eq!(encode_icon("app", ""), None);
}

#[test]
fn icon_files_are_named_safely_after_the_app() {
    assert_eq!(icon_file_name("org.gnome.Nautilus"), "org.gnome.Nautilus.png");
    assert_eq!(icon_file_name("../etc/passwd"), ".._etc_passwd.png");
}
