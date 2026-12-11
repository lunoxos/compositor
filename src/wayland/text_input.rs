use smithay::{
    backend::input::{Event, InputEvent, KeyboardKeyEvent},
    desktop::{PopupKind, PopupManager},
    input::keyboard::{FilterResult, XkbConfig},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::{
        input_method::{InputMethodHandler, PopupSurface},
        text_input::TextInputActivation,
        seat::WaylandFocus,
        virtual_keyboard::{VirtualKeyboardBackend, VirtualKeyboardHandler, VirtualKeyboardSpecialEvent},
    },
};

use crate::compositor::Lucompositor;

impl InputMethodHandler for Lucompositor {
    fn new_popup(&mut self, surface: PopupSurface) {
        if let Err(error) = self.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!(?error, "failed to track input method popup");
        }
    }

    fn dismiss_popup(&mut self, surface: PopupSurface) {
        if let Some(parent) = surface.get_parent().map(|parent| parent.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn popup_repositioned(&mut self, _surface: PopupSurface) {}

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.space
            .elements()
            .find_map(|window| {
                (window.wl_surface().as_deref() == Some(parent)).then(|| {
                    let mut geometry = window.geometry();
                    if let Some(location) = self.space.element_location(window) {
                        geometry.loc = location;
                    }
                    geometry
                })
            })
            .unwrap_or_default()
    }
}

impl TextInputActivation for Lucompositor {}

impl VirtualKeyboardHandler for Lucompositor {
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        match event {
            InputEvent::DeviceAdded { device }
            | InputEvent::Special(VirtualKeyboardSpecialEvent::KeymapChanged { device }) => {
                let Some(keymap) = device.keymap() else {
                    return;
                };
                match keyboard.set_keymap_from_keymap_file(self, keymap) {
                    Ok(()) => self.virtual_keymap_active = true,
                    Err(error) => tracing::warn!(?error, "failed to apply a virtual keyboard keymap"),
                }
            }
            InputEvent::Keyboard { event } => {
                keyboard.input::<(), _>(
                    self,
                    event.key_code(),
                    event.state(),
                    SERIAL_COUNTER.next_serial(),
                    Event::time(&event),
                    |_, _, _| FilterResult::Forward,
                );
            }
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            }) => {
                keyboard.with_xkb_state(self, |mut context| {
                    context.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group)
                });
            }
            _ => {}
        }
    }
}

impl Lucompositor {
    pub(crate) fn restore_configured_keymap(&mut self) {
        if !self.virtual_keymap_active {
            return;
        }
        self.virtual_keymap_active = false;
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let configured = self.applied_keyboard.clone();
        let xkb = XkbConfig {
            model: &configured.model,
            layout: &configured.layout,
            variant: &configured.variant,
            options: configured.options.clone(),
            ..Default::default()
        };
        if let Err(error) = keyboard.set_xkb_config(self, xkb) {
            tracing::warn!(?error, "failed to restore the configured keymap");
        }
    }
}
