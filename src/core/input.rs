use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, Keysym, keysyms},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    utils::SERIAL_COUNTER,
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    compositor::{Lucompositor, spawn},
    core::{
        keybindings::{Action, Binding, Shortcut},
        window::TileSide,
    },
};

impl Lucompositor {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time(&event);
                let keycode = event.key_code();
                let key_state = event.state();
                let bindings = self.settings.keybindings();

                let Some(keyboard) = self.seat.get_keyboard() else {
                    return;
                };
                keyboard.input::<(), _>(
                    self,
                    keycode,
                    key_state,
                    serial,
                    time,
                    |state, modifiers, key| {
                        if state.shortcut_keys.contains(&keycode) {
                            if key_state == KeyState::Released {
                                state.shortcut_keys.remove(&keycode);
                                if state.switcher_should_commit(modifiers) {
                                    state.commit_window_switcher();
                                }
                            }
                            return FilterResult::Intercept(());
                        }

                        if key_state == KeyState::Released && state.switcher_should_commit(modifiers) {
                            state.commit_window_switcher();
                            return FilterResult::Forward;
                        }

                        let sym_raw = key.modified_sym().raw();
                        if key_state == KeyState::Pressed
                            && (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12)
                                .contains(&sym_raw)
                        {
                            state.shortcut_keys.insert(keycode);
                            let vt = (sym_raw - keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
                            state.switch_vt(vt);
                            return FilterResult::Intercept(());
                        }

                        if key_state == KeyState::Pressed
                            && let Some((shortcut, binding)) = bindings
                                .find_entry(
                                    key.modified_sym(),
                                    modifiers.logo,
                                    modifiers.ctrl,
                                    modifiers.alt,
                                    modifiers.shift,
                                )
                                .or_else(|| {
                                    key.raw_latin_sym_or_raw_current_sym().and_then(|latin_sym| {
                                        bindings.find_entry(
                                            latin_sym,
                                            modifiers.logo,
                                            modifiers.ctrl,
                                            modifiers.alt,
                                            modifiers.shift,
                                        )
                                    })
                                })
                        {
                            state.shortcut_keys.insert(keycode);
                            state.run_binding(binding, Some(shortcut));
                            return FilterResult::Intercept(());
                        }

                        if state.is_window_switcher_open() && key_state == KeyState::Pressed {
                            match key.modified_sym() {
                                Keysym::Escape => {
                                    state.shortcut_keys.insert(keycode);
                                    state.cancel_window_switcher();
                                    return FilterResult::Intercept(());
                                }
                                Keysym::Return | Keysym::KP_Enter => {
                                    state.shortcut_keys.insert(keycode);
                                    state.commit_window_switcher();
                                    return FilterResult::Intercept(());
                                }
                                Keysym::Left | Keysym::Up => {
                                    state.shortcut_keys.insert(keycode);
                                    state.step_window_switcher(-1);
                                    return FilterResult::Intercept(());
                                }
                                Keysym::Right | Keysym::Down => {
                                    state.shortcut_keys.insert(keycode);
                                    state.step_window_switcher(1);
                                    return FilterResult::Intercept(());
                                }
                                _ => {}
                            }
                        }

                        FilterResult::Forward
                    },
                );
            }
            InputEvent::PointerMotion { event, .. } => {
                let Some(output) = self.space.outputs().next() else {
                    return;
                };
                let Some(output_geo) = self.space.output_geometry(output) else {
                    return;
                };
                if output_geo.size.w <= 0 || output_geo.size.h <= 0 {
                    return;
                }

                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let mut location = pointer.current_location() + event.delta();
                location.x = location.x.clamp(
                    output_geo.loc.x as f64,
                    (output_geo.loc.x + output_geo.size.w) as f64 - 0.01,
                );
                location.y = location.y.clamp(
                    output_geo.loc.y as f64,
                    (output_geo.loc.y + output_geo.size.h) as f64 - 0.01,
                );

                let serial = SERIAL_COUNTER.next_serial();
                let under = self.surface_under(location);
                pointer.relative_motion(
                    self,
                    under.clone(),
                    &RelativeMotionEvent {
                        delta: event.delta(),
                        delta_unaccel: event.delta_unaccel(),
                        time: event.time(),
                    },
                );
                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location,
                        serial,
                        time: event.time(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let Some(output) = self.space.outputs().next() else {
                    return;
                };
                let Some(output_geo) = self.space.output_geometry(output) else {
                    return;
                };

                let pos = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();

                let serial = SERIAL_COUNTER.next_serial();

                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };

                let under = self.surface_under(pos);

                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location: pos,
                        serial,
                        time: event.time(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerButton { event, .. } => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };

                let serial = SERIAL_COUNTER.next_serial();
                let pointer_was_grabbed = pointer.is_grabbed();
                let location = pointer.current_location();
                let focus = self.surface_under(location);
                if ButtonState::Pressed == event.state()
                    && pointer_was_grabbed
                    && self.popup_grab_targets_other_client(
                        focus.as_ref().map(|(surface, _)| surface),
                    )
                {
                    self.dismiss_popup_grab(serial);
                }

                if pointer_was_grabbed {
                    pointer.motion(
                        self,
                        focus,
                        &MotionEvent {
                            location,
                            serial: SERIAL_COUNTER.next_serial(),
                            time: event.time(),
                        },
                    );
                    pointer.frame(self);
                }

                let button = event.button_code();
                let button_state = event.state();

                // Clicking a panel (taskbar) must not change which window is active,
                // or "click the active window's button to minimize it" could never work.
                let over_panel = self.layer_surface_under(pointer.current_location()).is_some();
                if ButtonState::Pressed == button_state && !pointer.is_grabbed() && !over_panel {
                    if let Some((window, _loc)) = self
                        .space
                        .element_under(pointer.current_location())
                        .map(|(w, l)| (w.clone(), l))
                    {
                        self.focus_window_from_pointer(window, serial);
                    } else {
                        self.clear_window_focus(serial);
                    }
                };

                pointer.button(
                    self,
                    &ButtonEvent {
                        button,
                        state: button_state,
                        serial,
                        time: event.time(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();

                let horizontal_amount = event
                    .amount(Axis::Horizontal)
                    .unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.);
                let vertical_amount = event
                    .amount(Axis::Vertical)
                    .unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.);
                let horizontal_amount_discrete = event.amount_v120(Axis::Horizontal);
                let vertical_amount_discrete = event.amount_v120(Axis::Vertical);

                let mut frame = AxisFrame::new(event.time()).source(source);
                if horizontal_amount != 0.0 {
                    frame = frame.value(Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_amount_discrete {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_amount_discrete {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }

                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }

                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}

impl Lucompositor {
    fn run_binding(&mut self, binding: &Binding, shortcut: Option<Shortcut>) {
        let action = match binding {
            Binding::Command(command) => return spawn::spawn_shell_command(command),
            Binding::Action(action) => action,
        };
        match action {
            Action::Terminal => spawn::spawn_terminal(),
            Action::Rebuild => self.rebuild_compositor(),
            Action::Quit => self.quit_session(),
            Action::CloseWindow => {
                if let Some(toplevel) = focused_toplevel(self) {
                    toplevel.send_close();
                }
            }
            Action::MinimizeWindow => {
                if let Some(toplevel) = focused_toplevel(self) {
                    self.minimize_window(toplevel.wl_surface());
                }
            }
            Action::MaximizeWindow => {
                if let Some(toplevel) = focused_toplevel(self) {
                    if self.maximized_windows.contains_key(toplevel.wl_surface()) {
                        self.restore_maximized_window(&toplevel, None);
                    } else {
                        self.maximize_window(&toplevel);
                    }
                }
            }
            Action::FullscreenWindow => {
                if let Some(toplevel) = focused_toplevel(self) {
                    if self.fullscreen_windows.contains_key(toplevel.wl_surface()) {
                        self.leave_fullscreen(&toplevel);
                    } else {
                        self.fullscreen_window(&toplevel, None);
                    }
                }
            }
            Action::TileLeft => {
                if let Some(toplevel) = focused_toplevel(self) {
                    self.tile_window(&toplevel, TileSide::Left);
                }
            }
            Action::TileRight => {
                if let Some(toplevel) = focused_toplevel(self) {
                    self.tile_window(&toplevel, TileSide::Right);
                }
            }
            Action::SwitchWindows => self.trigger_window_switcher(1, shortcut),
            Action::SwitchWindowsBackward => self.trigger_window_switcher(-1, shortcut),
            Action::SwitchKeyboardLayout => self.cycle_keyboard_layout(),
            Action::SwitchWorkspacePrev => self.step_workspace(-1),
            Action::SwitchWorkspaceNext => self.step_workspace(1),
            Action::SwitchWorkspace(index) => self.switch_workspace(*index as usize),
            Action::MoveToWorkspace(index) => {
                if let Some(toplevel) = focused_toplevel(self) {
                    self.move_window_to_workspace(toplevel.wl_surface(), *index as usize);
                }
            }
        }
    }
}

fn focused_toplevel(state: &Lucompositor) -> Option<ToplevelSurface> {
    let surface = state.seat.get_keyboard()?.current_focus()?;
    state.toplevel_for_surface(&surface)
}
