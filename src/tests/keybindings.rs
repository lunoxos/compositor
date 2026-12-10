use super::{Action, Binding, CustomKeybinding, Keybindings, parse_shortcut};
use smithay::input::keyboard::Keysym;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn custom(id: &str, command: &str, shortcuts: &[&str]) -> CustomKeybinding {
    CustomKeybinding {
        id: id.into(),
        command: command.into(),
        shortcuts: strings(shortcuts),
    }
}

#[test]
fn parses_shortcuts_and_matches_modifier_state() {
    let shortcut = parse_shortcut("test-shortcut", "<Super>r").unwrap().unwrap();

    assert!(shortcut.matches(Keysym::R, true, false, false, false));
    assert!(!shortcut.matches(Keysym::r, true, false, false, true));
    assert!(!shortcut.matches(Keysym::r, false, false, false, false));
}

#[test]
fn allows_disabling_a_shortcut_and_rejects_invalid_values() {
    assert!(parse_shortcut("test-shortcut", "").unwrap().is_none());
    assert!(parse_shortcut("test-shortcut", "<Meta>r").is_err());
    assert!(parse_shortcut("test-shortcut", "<Super>").is_err());
    assert!(parse_shortcut("test-shortcut", "<Super>not-a-keysym").is_err());
}

#[test]
fn parses_multi_modifier_shortcuts_and_rejects_duplicates() {
    let shortcut = parse_shortcut("test-shortcut", "<Super><Shift>q")
        .unwrap()
        .unwrap();

    assert!(shortcut.matches(Keysym::Q, true, false, false, true));
    assert!(!shortcut.matches(Keysym::q, true, false, false, false));
    assert!(parse_shortcut("test-shortcut", "<Super><Super>q").is_err());
    assert!(parse_shortcut("test-shortcut", "<Super>q<Shift>").is_err());
}

#[test]
fn an_action_can_have_several_shortcuts() {
    let table = Keybindings::build(
        &[(Action::CloseWindow, strings(&["<Super>q", "<Alt>F4"]))],
        &[],
    );

    let close = Some(&Binding::Action(Action::CloseWindow));
    assert_eq!(table.find(Keysym::q, true, false, false, false), close);
    assert_eq!(table.find(Keysym::F4, false, false, true, false), close);
    assert_eq!(table.find(Keysym::F4, false, false, false, false), None);
}

#[test]
fn a_bad_shortcut_is_skipped_without_affecting_the_others() {
    let table = Keybindings::build(
        &[
            (Action::CloseWindow, strings(&["<Meta>nonsense", "<Super>q"])),
            (Action::Terminal, strings(&["<Super>Return"])),
        ],
        &[],
    );

    assert!(table.find(Keysym::q, true, false, false, false).is_some());
    assert!(table.find(Keysym::Return, true, false, false, false).is_some());
}

#[test]
fn an_empty_shortcut_leaves_the_action_unbound() {
    let table = Keybindings::build(&[(Action::FullscreenWindow, strings(&[""]))], &[]);

    assert!(table.find(Keysym::F11, false, false, false, false).is_none());
}

#[test]
fn the_first_owner_of_a_shortcut_keeps_it() {
    let table = Keybindings::build(
        &[
            (Action::Terminal, strings(&["<Super>r"])),
            (Action::Quit, strings(&["<Super>R"])),
        ],
        &[custom("c1", "firefox", &["<Super>r"])],
    );

    assert_eq!(
        table.find(Keysym::r, true, false, false, false),
        Some(&Binding::Action(Action::Terminal))
    );
}

#[test]
fn custom_keybindings_run_their_command() {
    let table = Keybindings::build(&[], &[custom("c1", "firefox --private-window", &["<Super>b"])]);

    assert_eq!(
        table.find(Keysym::b, true, false, false, false),
        Some(&Binding::Command("firefox --private-window".into()))
    );
}

#[test]
fn a_custom_keybinding_without_a_command_is_ignored() {
    let table = Keybindings::build(&[], &[custom("c1", "  ", &["<Super>b"])]);

    assert!(table.find(Keysym::b, true, false, false, false).is_none());
}

#[test]
fn shift_tab_matches_iso_left_tab() {
    let table = Keybindings::build(
        &[(Action::SwitchWindowsBackward, strings(&["<Alt><Shift>Tab"]))],
        &[],
    );

    assert_eq!(
        table.find(Keysym::ISO_Left_Tab, false, false, true, true),
        Some(&Binding::Action(Action::SwitchWindowsBackward))
    );
}

#[test]
fn tiling_and_workspace_shortcuts_parse_cleanly() {
    let table = Keybindings::build(
        &[
            (Action::TileLeft, strings(&["<Super>Left"])),
            (Action::MoveToWorkspace(0), strings(&["<Super><Shift>1"])),
            (Action::SwitchWorkspaceNext, strings(&["<Super><Ctrl>Right"])),
        ],
        &[],
    );

    assert_eq!(
        table.find(Keysym::Left, true, false, false, false),
        Some(&Binding::Action(Action::TileLeft))
    );
    assert_eq!(
        table.find(Keysym::_1, true, false, false, true),
        Some(&Binding::Action(Action::MoveToWorkspace(0)))
    );
    assert_eq!(
        table.find(Keysym::Right, true, true, false, false),
        Some(&Binding::Action(Action::SwitchWorkspaceNext))
    );
}
