use std::time::Duration;

use smithay::{
    input::Seat,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Serial,
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};

use crate::compositor::Lucompositor;

pub const ACTIVATION_TOKEN_LIFETIME: Duration = Duration::from_secs(10);

pub fn serial_follows_any(serial: Serial, input_events: &[Option<Serial>]) -> bool {
    input_events
        .iter()
        .flatten()
        .any(|last| serial.is_no_older_than(last))
}

impl XdgActivationHandler for Lucompositor {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let Some((serial, wl_seat)) = data.serial else {
            tracing::debug!("refusing activation token without an input serial");
            return false;
        };
        if Seat::<Self>::from_resource(&wl_seat).as_ref() != Some(&self.seat) {
            return false;
        }
        let keyboard_enter = self.seat.get_keyboard().and_then(|keyboard| keyboard.last_enter());
        let pointer_enter = self.seat.get_pointer().and_then(|pointer| pointer.last_enter());
        let touch_down = self.seat.get_touch().and_then(|touch| touch.last_down());
        serial_follows_any(serial, &[keyboard_enter, pointer_enter, touch_down])
    }

    fn request_activation(
        &mut self,
        _token: XdgActivationToken,
        token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        tracing::debug!("app asked: activation");
        if token_data.timestamp.elapsed() >= ACTIVATION_TOKEN_LIFETIME {
            return;
        }
        if self.has_window(&surface) {
            self.activate_window(&surface);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/activation.rs"]
mod tests;
