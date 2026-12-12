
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
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    LockScreen,
    PowerButton,
    Suspend,
    Hibernate,
    WindowMenu,
}

impl Action {
    pub(crate) const ALL: [Action; 45] = [
        Action::Terminal,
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
        Action::VolumeUp,
        Action::VolumeDown,
        Action::VolumeMute,
        Action::MicMute,
        Action::BrightnessUp,
        Action::BrightnessDown,
        Action::MediaPlayPause,
        Action::MediaNext,
        Action::MediaPrevious,
        Action::LockScreen,
        Action::PowerButton,
        Action::Suspend,
        Action::Hibernate,
        Action::WindowMenu,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Action::Terminal => "terminal",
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
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::VolumeMute => "volume-mute",
            Action::MicMute => "mic-mute",
            Action::BrightnessUp => "brightness-up",
            Action::BrightnessDown => "brightness-down",
            Action::MediaPlayPause => "media-play-pause",
            Action::MediaNext => "media-next",
            Action::MediaPrevious => "media-previous",
            Action::LockScreen => "lock-screen",
            Action::PowerButton => "power-button",
            Action::Suspend => "suspend",
            Action::Hibernate => "hibernate",
            Action::WindowMenu => "window-menu",
        }
    }

    pub(crate) fn repeats_while_held(self) -> bool {
        matches!(
            self,
            Action::VolumeUp | Action::VolumeDown | Action::BrightnessUp | Action::BrightnessDown
        )
    }

    pub(crate) fn hardware_commands(self) -> Option<&'static [(&'static str, &'static [&'static str])]> {
        Some(match self {
            Action::VolumeUp => &[
                ("wpctl", &["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"]),
                ("pactl", &["set-sink-volume", "@DEFAULT_SINK@", "+5%"]),
            ],
            Action::VolumeDown => &[
                ("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]),
                ("pactl", &["set-sink-volume", "@DEFAULT_SINK@", "-5%"]),
            ],
            Action::VolumeMute => &[
                ("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]),
                ("pactl", &["set-sink-mute", "@DEFAULT_SINK@", "toggle"]),
            ],
            Action::MicMute => &[
                ("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]),
                ("pactl", &["set-source-mute", "@DEFAULT_SOURCE@", "toggle"]),
            ],
            Action::BrightnessUp => &[
                ("brightnessctl", &["set", "5%+"]),
                ("light", &["-A", "5"]),
            ],
            Action::BrightnessDown => &[
                ("brightnessctl", &["--min-value=1", "set", "5%-"]),
                ("light", &["-U", "5"]),
            ],
            Action::MediaPlayPause => &[("playerctl", &["play-pause"])],
            Action::MediaNext => &[("playerctl", &["next"])],
            Action::MediaPrevious => &[("playerctl", &["previous"])],
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Binding {
    Action(Action),
    Command(String),
}

impl Binding {
    pub(crate) fn allowed_while_locked(&self) -> bool {
        matches!(
            self,
            Binding::Action(action)
                if action.hardware_commands().is_some()
                    || matches!(action, Action::PowerButton | Action::Suspend | Action::Hibernate)
        )
    }
}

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
#[path = "../../tests/keybindings.rs"]
mod tests;
