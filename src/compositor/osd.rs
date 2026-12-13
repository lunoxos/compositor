use std::{
    path::Path,
    process::{Command, Stdio},
};

use smithay::reexports::calloop::channel;

use crate::{compositor::Lucompositor, core::keybindings::Action};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Microphone,
    Brightness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsdLevel {
    pub kind: OsdKind,
    pub percent: u32,
    pub muted: bool,
}

pub fn encode_osd(level: OsdLevel) -> String {
    let kind = match level.kind {
        OsdKind::Volume => "volume",
        OsdKind::Microphone => "microphone",
        OsdKind::Brightness => "brightness",
    };
    format!("OSD {kind} {} {}\n", level.percent.min(150), u8::from(level.muted))
}

pub fn parse_wpctl_volume(output: &str) -> Option<(u32, bool)> {
    let rest = output.trim().strip_prefix("Volume:")?.trim();
    let number = rest.split_whitespace().next()?;
    let volume: f64 = number.parse().ok()?;
    Some(((volume * 100.0).round().max(0.0) as u32, rest.contains("[MUTED]")))
}

pub fn brightness_percent(current: u32, max: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    ((u64::from(current) * 100 + u64::from(max) / 2) / u64::from(max)) as u32
}

fn volume_target(action: Action) -> Option<(&'static [&'static str], &'static str, OsdKind)> {
    Some(match action {
        Action::VolumeUp => (
            &["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"],
            "@DEFAULT_AUDIO_SINK@",
            OsdKind::Volume,
        ),
        Action::VolumeDown => (&["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"], "@DEFAULT_AUDIO_SINK@", OsdKind::Volume),
        Action::VolumeMute => (&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"], "@DEFAULT_AUDIO_SINK@", OsdKind::Volume),
        Action::MicMute => (
            &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"],
            "@DEFAULT_AUDIO_SOURCE@",
            OsdKind::Microphone,
        ),
        _ => return None,
    })
}

fn run_quietly(mut command: Command) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

impl Lucompositor {
    pub(crate) fn install_osd(&mut self) {
        let (sender, receiver) = channel::channel();
        let inserted = self.handle.insert_source(receiver, |event, _, state| {
            if let channel::Event::Msg(level) = event {
                state.show_osd(level);
            }
        });
        match inserted {
            Ok(_) => self.osd_sender = Some(sender),
            Err(error) => tracing::warn!(error = %error.error, "the volume and brightness indicator is off"),
        }
    }

    pub(crate) fn show_osd(&mut self, level: OsdLevel) {
        self.send_switcher_message(&encode_osd(level));
    }

    pub(crate) fn change_volume_with_osd(&mut self, action: Action) -> bool {
        let Some((set_args, target, kind)) = volume_target(action) else {
            return false;
        };
        let Some(sender) = self.osd_sender.clone() else {
            return false;
        };
        let path = std::env::var_os("PATH");
        let Some(wpctl) = crate::compositor::spawn::find_program(Path::new("wpctl"), path.as_deref()) else {
            return false;
        };
        let mut set = self.command(&wpctl);
        set.args(set_args);
        let mut get = self.command(&wpctl);
        get.args(["get-volume", target]).stdin(Stdio::null()).stderr(Stdio::null());
        let spawned = std::thread::Builder::new().name("lunox-volume".into()).spawn(move || {
            if !run_quietly(set) {
                return;
            }
            let Ok(output) = get.output() else {
                return;
            };
            if let Some((percent, muted)) = parse_wpctl_volume(&String::from_utf8_lossy(&output.stdout)) {
                let _ = sender.send(OsdLevel { kind, percent, muted });
            }
        });
        spawned.is_ok()
    }

    pub(crate) fn change_brightness_with_command(&mut self, action: Action) {
        let Some(programs) = action.hardware_commands() else {
            return;
        };
        let path = std::env::var_os("PATH");
        let found = programs.iter().find_map(|(program, args)| {
            crate::compositor::spawn::find_program(Path::new(program), path.as_deref()).map(|found| (found, *args))
        });
        let Some((program, args)) = found else {
            tracing::warn!(purpose = action.key(), "none of the programs for this key is installed");
            return;
        };
        let mut command = self.command(&program);
        command.args(args);
        let sender = self.osd_sender.clone();
        let spawned = std::thread::Builder::new().name("lunox-brightness".into()).spawn(move || {
            if !run_quietly(command) {
                return;
            }
            if let (Some(sender), Some((_, current, max))) = (sender, crate::compositor::logind::backlight_device()) {
                let _ = sender.send(OsdLevel {
                    kind: OsdKind::Brightness,
                    percent: brightness_percent(current, max),
                    muted: false,
                });
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not change the brightness");
        }
    }
}

#[cfg(test)]
#[path = "../../tests/osd.rs"]
mod tests;
