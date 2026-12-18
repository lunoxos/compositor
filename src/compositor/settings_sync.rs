use smithay::{
    backend::session::Session,
    desktop::layer_map_for_output,
    input::keyboard::{Layout, XkbConfig},
    reexports::input::{AccelProfile, Device as LibinputDevice},
};

use crate::{
    compositor::Lucompositor,
    core::settings::{
        AppearanceSettings, FractionalScalingMode, PointerAccelProfile, PointerSettings,
    },
    wayland::xwayland::{apply_root_cursor, apply_xsettings},
};

fn apply_pointer_settings(device: &mut LibinputDevice, settings: PointerSettings) {
    let name = device.name().to_string();
    let report = |what: &str, result: Result<(), smithay::reexports::input::DeviceConfigError>| {
        if let Err(error) = result {
            tracing::debug!(device = %name, setting = what, ?error, "input device rejected setting");
        }
    };
    if device.config_tap_finger_count() > 0 {
        report("tap-to-click", device.config_tap_set_enabled(settings.tap_to_click));
    }
    if device.config_scroll_has_natural_scroll() {
        report(
            "natural-scroll",
            device.config_scroll_set_natural_scroll_enabled(settings.natural_scroll),
        );
    }
    if device.config_accel_is_available() {
        let profile = match settings.accel_profile {
            PointerAccelProfile::Adaptive => AccelProfile::Adaptive,
            PointerAccelProfile::Flat => AccelProfile::Flat,
        };
        report("pointer-accel-profile", device.config_accel_set_profile(profile));
        report("pointer-speed", device.config_accel_set_speed(settings.speed));
    }
    if device.config_left_handed_is_available() {
        report("left-handed-pointer", device.config_left_handed_set(settings.left_handed));
    }
    if device.config_middle_emulation_is_available() {
        report(
            "middle-click-emulation",
            device.config_middle_emulation_set_enabled(settings.middle_click_emulation),
        );
    }
}

impl Lucompositor {
    fn crash_on_request(&mut self) {
        let request = self.settings.take_debug_crash();
        match request.as_deref() {
            Some("panic") => panic!("debug-crash: panic requested through dconf"),
            Some("abort") => {
                tracing::error!("debug-crash: aborting as requested through dconf");
                std::process::abort();
            }
            Some("gpu-hang") => {
                tracing::error!("debug-crash: pretending the GPU stopped drawing, as requested through dconf");
                self.debug_gpu_hang = true;
            }
            Some("freeze") => {
                tracing::error!("debug-crash: freezing the event loop as requested through dconf");
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn apply_settings_changes(&mut self) {
        self.crash_on_request();
        self.reconcile_workspace_count();
        self.sync_keyboard_settings();
        self.sync_pointer_settings();
        self.sync_appearance();
        self.sync_output_scale();
        self.sync_decoration_mode();
        self.update_gamma();
        self.sync_primary_monitor();
        self.sync_auto_rotation();
    }

    pub(crate) fn sync_keyboard_settings(&mut self) {
        let desired = self.settings.keyboard();
        if desired == self.applied_keyboard {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };

        let xkb_changed = desired.model != self.applied_keyboard.model
            || desired.layout != self.applied_keyboard.layout
            || desired.variant != self.applied_keyboard.variant
            || desired.options != self.applied_keyboard.options;
        let repeat_changed = desired.repeat_delay != self.applied_keyboard.repeat_delay
            || desired.repeat_rate != self.applied_keyboard.repeat_rate;

        if xkb_changed {
            let xkb = XkbConfig {
                model: &desired.model,
                layout: &desired.layout,
                variant: &desired.variant,
                options: desired.options.clone(),
                ..Default::default()
            };
            if let Err(error) = keyboard.set_xkb_config(self, xkb) {
                tracing::warn!(?error, "failed to update XKB keyboard settings");
            }
        }
        if repeat_changed {
            keyboard.change_repeat_info(desired.repeat_rate, desired.repeat_delay);
        }
        if xkb_changed || desired.current != self.applied_keyboard.current {
            let wanted = desired.current;
            keyboard.with_xkb_state(self, |mut context| {
                let layouts = context.xkb().lock().map(|xkb| xkb.layouts().count()).unwrap_or(0);
                if (wanted as usize) < layouts {
                    context.set_layout(Layout(wanted));
                }
            });
        }
        self.applied_keyboard = desired;
        self.sync_active_layout();
    }

    pub(crate) fn sync_active_layout(&mut self) {
        if self.virtual_keymap_active {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let active = keyboard.with_xkb_state(self, |context| {
            context.xkb().lock().map(|xkb| xkb.active_layout().0).unwrap_or(0)
        });
        if active != self.applied_keyboard.current {
            self.applied_keyboard.current = active;
            self.settings.remember_layout(active);
        }
    }

    pub fn quit_session(&mut self) {
        tracing::info!("quit shortcut pressed; ending the session");
        self.loop_signal_stopping = true;
        self.loop_signal.stop();
    }

    pub(crate) fn cycle_keyboard_layout(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.with_xkb_state(self, |mut context| {
                context.cycle_next_layout();
            });
        }
        self.sync_active_layout();
    }

    pub(crate) fn switch_vt(&mut self, vt: i32) {
        if !self.settings.allow_vt_switching() {
            tracing::debug!(vt, "VT switching is disabled by settings");
            return;
        }
        if self.session.is_none() {
            return;
        }
        self.cancel_window_switcher();
        if let Some(session) = self.session.as_mut()
            && let Err(error) = session.change_vt(vt)
        {
            tracing::warn!(vt, ?error, "failed to switch VT");
        }
    }

    pub(crate) fn register_libinput_device(&mut self, mut device: LibinputDevice) {
        apply_pointer_settings(&mut device, self.applied_pointer);
        if !self.libinput_devices.contains(&device) {
            self.libinput_devices.push(device);
        }
    }

    pub(crate) fn unregister_libinput_device(&mut self, device: &LibinputDevice) {
        self.libinput_devices.retain(|candidate| candidate != device);
    }

    pub(crate) fn sync_pointer_settings(&mut self) {
        let desired = self.settings.pointer();
        if desired == self.applied_pointer {
            return;
        }
        for device in &mut self.libinput_devices {
            apply_pointer_settings(device, desired);
        }
        self.applied_pointer = desired;
    }

    pub(crate) fn apply_appearance_environment(&mut self, appearance: &AppearanceSettings) {
        self.child_environment
            .set("XCURSOR_THEME", appearance.cursor_theme.clone());
        self.child_environment
            .set("XCURSOR_SIZE", appearance.cursor_size.to_string());
    }

    pub(crate) fn sync_appearance(&mut self) {
        let desired = self.settings.appearance();
        if desired == self.applied_appearance {
            return;
        }

        self.cursor_manager
            .reload(&desired.cursor_theme, desired.cursor_size);
        self.apply_appearance_environment(&desired);
        if let Some(xwm) = self.xwm.as_mut() {
            apply_xsettings(xwm, &desired);
            apply_root_cursor(xwm, &self.cursor_manager);
        }
        self.applied_appearance = desired;
    }

    pub(crate) fn sync_output_scale(&mut self) {
        let desired = self.settings.output_scale_settings();
        if desired == self.applied_output_scale {
            return;
        }
        if !desired.enable_fractional_scaling
            && (desired.requested_scale - desired.effective_scale).abs() > 1e-6
        {
            tracing::warn!(
                requested = desired.requested_scale,
                fallback = desired.effective_scale,
                "fractional scaling disabled with non-integer output-scale; using the nearest whole scale"
            );
        }
        if desired.enable_fractional_scaling
            && desired.mode == FractionalScalingMode::ScaleUp
            && (desired.effective_scale - desired.effective_scale.round()).abs() > 1e-6
        {
            tracing::debug!(
                scale = desired.effective_scale,
                non_fractional_scale = desired.non_fractional_scale(),
                "fractional-scaling-mode=scale-up configured; native Wayland clients use wp_fractional_scale_v1 while Smithay wl_output integer scale remains scale-down"
            );
        }

        let outputs: Vec<_> = self.space.outputs().cloned().collect();
        for output in &outputs {
            let scale = match self.output_scale_overrides.get(&output.name()) {
                Some(&overridden) => desired.with_requested_scale(overridden).smithay_scale(),
                None => desired.smithay_scale(),
            };
            output.change_current_state(None, None, Some(scale), None);
            let mut layer_map = layer_map_for_output(output);
            layer_map.arrange();
            for layer in layer_map.layers() {
                layer.layer_surface().send_configure();
            }
            drop(layer_map);
            self.resize_maximized_windows_for_output(output);
        }

        self.applied_output_scale = desired;
        self.update_fractional_scales_for_all_surfaces();
        self.output_configuration_changed();
    }
}
