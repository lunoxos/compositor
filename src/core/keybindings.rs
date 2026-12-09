//! Keyboard shortcuts: parsing, and the table that maps a pressed key to what it does.

use smithay::input::keyboard::{Keysym, xkb};
use std::io;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Shortcut {
    key: Keysym,
    logo: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl Shortcut {
    pub(crate) fn matches(
        self,
        key: Keysym,
        logo: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> bool {
        same_keysym(self.key, key)
            && self.logo == logo
            && self.ctrl == ctrl
            && self.alt == alt
            && self.shift == shift
    }

    pub(crate) fn logo(self) -> bool {
        self.logo
    }

    pub(crate) fn ctrl(self) -> bool {
        self.ctrl
    }

    pub(crate) fn alt(self) -> bool {
        self.alt
    }

    fn conflicts_with(self, other: Self) -> bool {
        self.matches(other.key, other.logo, other.ctrl, other.alt, other.shift)
    }
}

/// Things the compositor can do on a key press. Each has a key in the
/// `org.lunox.compositor.keybindings` schema, holding a list of shortcuts.
const SWITCH_WORKSPACE_KEYS: [&str; 9] = [
    "switch-workspace-1",
    "switch-workspace-2",
    "switch-workspace-3",
    "switch-workspace-4",
    "switch-workspace-5",
    "switch-workspace-6",
    "switch-workspace-7",
    "switch-workspace-8",
    "switch-workspace-9",
];

const MOVE_TO_WORKSPACE_KEYS: [&str; 9] = [
    "move-to-workspace-1",
    "move-to-workspace-2",
    "move-to-workspace-3",
    "move-to-workspace-4",
    "move-to-workspace-5",
    "move-to-workspace-6",
    "move-to-workspace-7",
    "move-to-workspace-8",
    "move-to-workspace-9",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Terminal,
    Rebuild,
    Quit,
    CloseWindow,
    MinimizeWindow,
    MaximizeWindow,
    FullscreenWindow,
    TileLeft,
    TileRight,
    SwitchWindows,
    SwitchWindowsBackward,
    SwitchKeyboardLayout,
    SwitchWorkspacePrev,
    SwitchWorkspaceNext,
    SwitchWorkspace(u8),
    MoveToWorkspace(u8),
}

impl Action {
    pub(crate) const ALL: [Action; 32] = [
        Action::Terminal,
        Action::Rebuild,
        Action::Quit,
        Action::CloseWindow,
        Action::MinimizeWindow,
        Action::MaximizeWindow,
        Action::FullscreenWindow,
        Action::TileLeft,
        Action::TileRight,
        Action::SwitchWindows,
        Action::SwitchWindowsBackward,
        Action::SwitchKeyboardLayout,
        Action::SwitchWorkspacePrev,
        Action::SwitchWorkspaceNext,
        Action::SwitchWorkspace(0),
        Action::SwitchWorkspace(1),
        Action::SwitchWorkspace(2),
        Action::SwitchWorkspace(3),
        Action::SwitchWorkspace(4),
        Action::SwitchWorkspace(5),
        Action::SwitchWorkspace(6),
        Action::SwitchWorkspace(7),
        Action::SwitchWorkspace(8),
        Action::MoveToWorkspace(0),
        Action::MoveToWorkspace(1),
        Action::MoveToWorkspace(2),
        Action::MoveToWorkspace(3),
        Action::MoveToWorkspace(4),
        Action::MoveToWorkspace(5),
        Action::MoveToWorkspace(6),
        Action::MoveToWorkspace(7),
        Action::MoveToWorkspace(8),
    ];

    /// The schema key holding this action's shortcuts.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Action::Terminal => "terminal",
            Action::Rebuild => "rebuild",
            Action::Quit => "quit",
            Action::CloseWindow => "close-window",
            Action::MinimizeWindow => "minimize-window",
            Action::MaximizeWindow => "maximize-window",
            Action::FullscreenWindow => "fullscreen-window",
            Action::TileLeft => "tile-left",
            Action::TileRight => "tile-right",
            Action::SwitchWindows => "switch-windows",
            Action::SwitchWindowsBackward => "switch-windows-backward",
            Action::SwitchKeyboardLayout => "switch-keyboard-layout",
            Action::SwitchWorkspacePrev => "switch-workspace-prev",
            Action::SwitchWorkspaceNext => "switch-workspace-next",
            Action::SwitchWorkspace(index) => SWITCH_WORKSPACE_KEYS[index as usize],
            Action::MoveToWorkspace(index) => MOVE_TO_WORKSPACE_KEYS[index as usize],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Binding {
    Action(Action),
    /// A command line the user bound to a key; run through the shell.
    Command(String),
}

/// A user-defined shortcut that runs a command.
pub(crate) struct CustomKeybinding {
    pub id: String,
    pub command: String,
    pub shortcuts: Vec<String>,
}

#[derive(Default, Debug)]
pub(crate) struct Keybindings {
    entries: Vec<(Shortcut, Binding)>,
}

impl Keybindings {
    /// Build the table from the shortcut strings of each action and custom keybinding.
    ///
    /// A problem with one shortcut (unparsable, or already taken by an earlier one) is
    /// logged and only that shortcut is skipped. Actions come first, in `Action::ALL`
    /// order, then custom keybindings in list order.
    pub(crate) fn build(
        actions: &[(Action, Vec<String>)],
        customs: &[CustomKeybinding],
    ) -> Self {
        let mut table = Self::default();
        for (action, shortcuts) in actions {
            for text in shortcuts {
                table.add(action.key(), text, Binding::Action(*action));
            }
        }
        for custom in customs {
            if custom.command.trim().is_empty() {
                tracing::warn!(id = %custom.id, "custom keybinding has no command; ignoring it");
                continue;
            }
            for text in &custom.shortcuts {
                table.add(&custom.id, text, Binding::Command(custom.command.clone()));
            }
        }
        table
    }

    fn add(&mut self, owner: &str, text: &str, binding: Binding) {
        match parse_shortcut(owner, text) {
            Ok(None) => {}
            Ok(Some(shortcut)) => {
                if let Some((_, taken_by)) = self
                    .entries
                    .iter()
                    .find(|(existing, _)| existing.conflicts_with(shortcut))
                {
                    tracing::warn!(owner, shortcut = text, ?taken_by, "shortcut already in use; ignoring");
                } else {
                    self.entries.push((shortcut, binding));
                }
            }
            Err(error) => tracing::warn!(%error, "ignoring invalid shortcut"),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn find(
        &self,
        key: Keysym,
        logo: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> Option<&Binding> {
        self.find_entry(key, logo, ctrl, alt, shift)
            .map(|(_, binding)| binding)
    }

    pub(crate) fn find_entry(
        &self,
        key: Keysym,
        logo: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> Option<(Shortcut, &Binding)> {
        self.entries
            .iter()
            .find(|(shortcut, _)| shortcut.matches(key, logo, ctrl, alt, shift))
            .map(|(shortcut, binding)| (*shortcut, binding))
    }
}

/// Parse `<Super><Shift>q` style text. An empty string means "no shortcut".
pub(crate) fn parse_shortcut(name: &str, value: &str) -> Result<Option<Shortcut>, io::Error> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }

    let mut remaining = value;
    let (mut logo, mut ctrl, mut alt, mut shift) = (false, false, false, false);
    while remaining.starts_with('<') {
        let Some(end) = remaining.find('>') else {
            return Err(invalid_shortcut(name, value, "unterminated modifier"));
        };
        let (modifier, enabled) = match &remaining[1..end] {
            "Super" => ("Super", &mut logo),
            "Ctrl" => ("Ctrl", &mut ctrl),
            "Alt" => ("Alt", &mut alt),
            "Shift" => ("Shift", &mut shift),
            _ => return Err(invalid_shortcut(name, value, "unknown modifier")),
        };
        if *enabled {
            return Err(invalid_shortcut(
                name,
                value,
                &format!("duplicate {modifier} modifier"),
            ));
        }
        *enabled = true;
        remaining = &remaining[end + 1..];
    }

    if remaining.is_empty() || remaining.contains('<') || remaining.contains('>') {
        return Err(invalid_shortcut(name, value, "missing or malformed key name"));
    }
    let key = xkb::keysym_from_name(remaining, 0);
    if key == Keysym::NoSymbol {
        return Err(invalid_shortcut(name, value, "unknown key name"));
    }

    Ok(Some(Shortcut {
        key,
        logo,
        ctrl,
        alt,
        shift,
    }))
}

const KEYSYM_TAB: u32 = 0xff09;
const KEYSYM_ISO_LEFT_TAB: u32 = 0xfe20;

fn same_keysym(left: Keysym, right: Keysym) -> bool {
    normalize_keysym(left.raw()) == normalize_keysym(right.raw())
}

fn normalize_keysym(keysym: u32) -> u32 {
    if keysym == KEYSYM_ISO_LEFT_TAB {
        KEYSYM_TAB
    } else {
        ascii_uppercase(keysym)
    }
}

fn ascii_uppercase(keysym: u32) -> u32 {
    if (0x61..=0x7a).contains(&keysym) {
        keysym - 0x20
    } else {
        keysym
    }
}

fn invalid_shortcut(name: &str, value: &str, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("invalid {name} value {value:?}: {reason}"),
    )
}

#[cfg(test)]
mod tests {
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
                (Action::Rebuild, strings(&["<Super>R"])),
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
}
