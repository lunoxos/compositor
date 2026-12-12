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
fn super_return_only_fires_when_exactly_super_is_held() {
    let shortcut = parse_shortcut("test-shortcut", "<Super>r").unwrap().unwrap();

    assert!(shortcut.matches(Keysym::R, true, false, false, false));
    assert!(!shortcut.matches(Keysym::r, true, false, false, true));
    assert!(!shortcut.matches(Keysym::r, false, false, false, false));
}

#[test]
fn disabled_shortcuts_are_unbound_and_typos_are_rejected() {
    assert!(parse_shortcut("test-shortcut", "").unwrap().is_none());
    assert!(parse_shortcut("test-shortcut", "<Meta>r").is_err());
    assert!(parse_shortcut("test-shortcut", "<Super>").is_err());
    assert!(parse_shortcut("test-shortcut", "<Super>not-a-keysym").is_err());
}

#[test]
fn ctrl_alt_shift_combinations_parse_and_repeated_modifiers_are_rejected() {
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
fn when_two_actions_claim_one_shortcut_the_first_keeps_it() {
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
fn shift_tab_works_even_though_the_keyboard_reports_iso_left_tab() {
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
fn default_tiling_and_workspace_shortcuts_are_all_valid() {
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

#[test]
fn only_volume_brightness_playback_and_power_keys_work_on_the_lock_screen() {
    use super::Binding;
    assert!(Binding::Action(Action::VolumeUp).allowed_while_locked());
    assert!(Binding::Action(Action::MediaPlayPause).allowed_while_locked());
    assert!(Binding::Action(Action::BrightnessDown).allowed_while_locked());
    assert!(Binding::Action(Action::PowerButton).allowed_while_locked());
    assert!(Binding::Action(Action::Suspend).allowed_while_locked());
    assert!(!Binding::Action(Action::LockScreen).allowed_while_locked());
    assert!(!Binding::Action(Action::CloseWindow).allowed_while_locked());
    assert!(!Binding::Action(Action::Terminal).allowed_while_locked());
    assert!(!Binding::Action(Action::Quit).allowed_while_locked());
    assert!(!Binding::Command("rm -rf ~".into()).allowed_while_locked());
}

#[test]
fn volume_keys_prefer_pipewire_and_fall_back_to_pulseaudio_tools() {
    for action in [Action::VolumeUp, Action::VolumeDown, Action::VolumeMute, Action::MicMute] {
        let programs: Vec<&str> = action
            .hardware_commands()
            .unwrap()
            .iter()
            .map(|(program, _)| *program)
            .collect();
        assert_eq!(programs, ["wpctl", "pactl"], "{action:?}");
    }
    let (_, raise) = Action::VolumeUp.hardware_commands().unwrap()[0];
    assert!(raise.contains(&"-l"), "volume can be pushed past 100%");
}

#[test]
fn lowering_brightness_never_turns_the_screen_fully_black() {
    let (program, args) = Action::BrightnessDown.hardware_commands().unwrap()[0];
    assert_eq!(program, "brightnessctl");
    assert!(args.contains(&"--min-value=1"));
}

#[test]
fn window_actions_are_not_mistaken_for_hardware_keys() {
    for action in Action::ALL {
        let hardware = action.hardware_commands().is_some();
        let media_key = action.key().starts_with("volume")
            || action.key().starts_with("mic")
            || action.key().starts_with("brightness")
            || action.key().starts_with("media");
        assert_eq!(hardware, media_key, "{action:?}");
    }
}

#[test]
fn holding_volume_or_brightness_repeats_but_toggles_do_not() {
    assert!(Action::VolumeUp.repeats_while_held());
    assert!(Action::BrightnessDown.repeats_while_held());
    assert!(!Action::VolumeMute.repeats_while_held());
    assert!(!Action::MicMute.repeats_while_held());
    assert!(!Action::MediaPlayPause.repeats_while_held());
    assert!(!Action::CloseWindow.repeats_while_held());
}
