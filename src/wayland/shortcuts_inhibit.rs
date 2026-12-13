use smithay::{
    reexports::wayland_server::Resource,
    wayland::keyboard_shortcuts_inhibit::{
        KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
        KeyboardShortcutsInhibitorSeat,
    },
};

use crate::compositor::{Lucompositor, state::client_is_unsandboxed};

pub fn shortcut_goes_to_app(inhibited: bool, hardware_or_power_key: bool) -> bool {
    inhibited && !hardware_or_power_key
}

fn allowed(inhibitor: &KeyboardShortcutsInhibitor) -> bool {
    inhibitor
        .wl_surface()
        .client()
        .is_some_and(|client| client_is_unsandboxed(&client))
}

impl KeyboardShortcutsInhibitHandler for Lucompositor {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.keyboard_shortcuts_inhibit_state
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        if allowed(&inhibitor) {
            inhibitor.activate();
            tracing::debug!("an app took the keyboard shortcuts; Super+Escape gives them back");
        } else {
            tracing::info!("refused a sandboxed app's request to take the keyboard shortcuts");
        }
    }
}

impl Lucompositor {
    fn focused_inhibitor(&self) -> Option<KeyboardShortcutsInhibitor> {
        let surface = self.seat.get_keyboard()?.current_focus()?;
        self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface)
    }

    pub(crate) fn shortcuts_inhibited(&self) -> bool {
        !self.is_locked() && self.focused_inhibitor().is_some_and(|inhibitor| inhibitor.is_active())
    }

    pub(crate) fn toggle_shortcuts_inhibitor(&mut self) -> bool {
        let Some(inhibitor) = self.focused_inhibitor() else {
            return false;
        };
        if inhibitor.is_active() {
            inhibitor.inactivate();
            tracing::info!("gave the keyboard shortcuts back to Lunox");
        } else if allowed(&inhibitor) {
            inhibitor.activate();
            tracing::info!("gave the keyboard shortcuts back to the app");
        }
        true
    }
}

#[cfg(test)]
#[path = "../../tests/shortcuts_inhibit.rs"]
mod tests;
