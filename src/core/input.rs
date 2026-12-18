use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, Keysym, keysyms},
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, Focus, GrabStartData, MotionEvent,
        },
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Size},
};

use crate::{
    compositor::Lucompositor,
    core::{
        keybindings::{Action, Binding, Shortcut},
        pointer::resize_cursor_icon,
        window::{
            TileSide,
            grabs::{MoveSurfaceGrab, ResizeSurfaceGrab, TitlebarButtonGrab},
            managed_surface,
        },
    },
};

impl Lucompositor {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        if self.safe_mode.is_on()
            && !matches!(
                event,
                InputEvent::Keyboard { .. } | InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
            )
        {
            return;
        }
        self.idle_notifier_state.notify_activity(&self.seat);
        self.note_user_activity();
        match event {
            InputEvent::Keyboard { event, .. } => {
                self.restore_configured_keymap();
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
                                state.stop_media_key_repeat(Some(keycode));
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

                        if state.crash_dialog.is_some() {
                            if key_state == KeyState::Pressed {
                                match sym_raw {
                                    keysyms::KEY_Return | keysyms::KEY_KP_Enter => state.restart_desktop(),
                                    keysyms::KEY_s | keysyms::KEY_S => state.save_crash_report(),
                                    keysyms::KEY_l | keysyms::KEY_L => state.log_out_from_crash_screen(),
                                    _ => {}
                                }
                            }
                            return FilterResult::Intercept(());
                        }

                        let inhibited = state.shortcuts_inhibited();
                        if key_state == KeyState::Pressed
                            && modifiers.logo
                            && key.modified_sym() == Keysym::Escape
                            && state.toggle_shortcuts_inhibitor()
                        {
                            state.shortcut_keys.insert(keycode);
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
                            if state.is_locked() && !binding.allowed_while_locked() {
                                return FilterResult::Forward;
                            }
                            if crate::wayland::shortcuts_inhibit::shortcut_goes_to_app(
                                inhibited,
                                binding.allowed_while_locked(),
                            ) {
                                return FilterResult::Forward;
                            }
                            state.shortcut_keys.insert(keycode);
                            state.run_binding(binding, Some(shortcut));
                            if let Binding::Action(action) = binding
                                && action.repeats_while_held()
                            {
                                state.start_media_key_repeat(keycode, *action);
                            }
                            return FilterResult::Intercept(());
                        }

                        if state.is_locked() {
                            return FilterResult::Forward;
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
                self.sync_active_layout();
            }
            InputEvent::PointerMotion { event, .. } => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let target = pointer.current_location() + event.delta();
                self.pointer_moved(event.delta(), event.delta_unaccel(), target, event.time());
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let outputs = output_geometries(&self.space);
                let Some(bounds) = outputs_bounding_box(&outputs) else {
                    return;
                };
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let target = event.position_transformed(bounds.size) + bounds.loc.to_f64();
                let delta = target - pointer.current_location();
                self.pointer_moved(delta, delta, target, event.time());
            }
            InputEvent::PointerButton { event, .. } => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                self.buttons_held = match event.state() {
                    ButtonState::Pressed => self.buttons_held.saturating_add(1),
                    ButtonState::Released => self.buttons_held.saturating_sub(1),
                };
                if self.is_locked() {
                    pointer.button(
                        self,
                        &ButtonEvent {
                            button: event.button_code(),
                            state: event.state(),
                            serial: SERIAL_COUNTER.next_serial(),
                            time: event.time(),
                        },
                    );
                    pointer.frame(self);
                    return;
                }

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

                let over_panel = self.layer_surface_under(pointer.current_location()).is_some();
                let press_on_decoration = (ButtonState::Pressed == button_state
                    && !pointer.is_grabbed()
                    && !over_panel)
                    .then(|| pointer.current_location())
                    .filter(|location| self.surface_under(*location).is_none());
                const BTN_LEFT: u32 = 0x110;
                if let Some((window, edges)) = press_on_decoration
                    .filter(|_| button == BTN_LEFT)
                    .and_then(|location| self.resize_edge_window_at(location))
                {
                    let Some(surface) = managed_surface(&window) else {
                        return;
                    };
                    let Some(initial_location) = self.space.element_location(&window) else {
                        return;
                    };
                    let initial_size = window.geometry().size;
                    let location = pointer.current_location();
                    self.focus_window_from_pointer(window.clone(), serial);
                    let start_data = GrabStartData {
                        focus: Some((surface, location)),
                        button,
                        location,
                    };
                    let grab = ResizeSurfaceGrab::start(
                        start_data,
                        window,
                        edges,
                        Rectangle::new(initial_location, initial_size),
                    );
                    pointer.set_grab(self, grab, serial, Focus::Clear);
                    self.show_grab_cursor(resize_cursor_icon(edges));
                } else if let Some((window, titlebar_button)) = press_on_decoration
                    .filter(|_| button == BTN_LEFT)
                    .and_then(|location| self.titlebar_button_at(location))
                {
                    self.focus_window_from_pointer(window.clone(), serial);
                    let location = pointer.current_location();
                    let start_data = GrabStartData {
                        focus: None,
                        button,
                        location,
                    };
                    let grab = TitlebarButtonGrab::start(self, start_data, window, titlebar_button);
                    pointer.set_grab(self, grab, serial, Focus::Clear);
                } else if let Some((window, location)) = press_on_decoration
                    .and_then(|location| {
                        self.titlebar_window_at(location)
                            .map(|window| (window, location))
                    })
                {
                    let Some(surface) = managed_surface(&window) else {
                        return;
                    };
                    self.focus_window_from_pointer(window.clone(), serial);
                    const BTN_RIGHT: u32 = 0x111;
                    const BTN_MIDDLE: u32 = 0x112;
                    match button {
                        BTN_LEFT => {
                            let now = std::time::Instant::now();
                            let double = self.last_titlebar_click.as_ref().is_some_and(|(time, point, clicked)| {
                                *clicked == surface
                                    && crate::core::window::titlebar_actions::is_double_click(
                                        (*time, *point),
                                        now,
                                        location,
                                        self.settings.double_click_time(),
                                    )
                            });
                            if double {
                                self.last_titlebar_click = None;
                                self.run_titlebar_action(&window, "action-double-click-titlebar", location);
                            } else {
                                self.last_titlebar_click = Some((now, location, surface.clone()));
                                let initial_location =
                                    self.space.element_location(&window).unwrap_or_default();
                                let start_data = GrabStartData {
                                    focus: Some((surface, location)),
                                    button,
                                    location,
                                };
                                let grab = MoveSurfaceGrab::new(start_data, window, initial_location);
                                pointer.set_grab(self, grab, serial, Focus::Clear);
                                self.show_grab_cursor(CursorIcon::Grabbing);
                            }
                        }
                        BTN_MIDDLE => self.run_titlebar_action(&window, "action-middle-click-titlebar", location),
                        BTN_RIGHT => self.run_titlebar_action(&window, "action-right-click-titlebar", location),
                        _ => {}
                    }
                } else if ButtonState::Pressed == button_state
                    && !pointer.is_grabbed()
                    && !over_panel
                {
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

                let had_popup_grab = self.popup_grab.as_ref().is_some_and(|grab| !grab.has_ended());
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
                const BTN_RIGHT: u32 = 0x111;
                if button == BTN_RIGHT
                    && button_state == ButtonState::Pressed
                    && had_popup_grab
                    && self.popup_grab.as_ref().is_none_or(|grab| grab.has_ended())
                {
                    let location = pointer.current_location();
                    if let Some(window) = self.titlebar_window_at(location) {
                        self.run_titlebar_action(&window, "action-right-click-titlebar", location);
                    }
                }
                if tracing::enabled!(tracing::Level::DEBUG) {
                    let stack: Vec<_> = self.space.elements().rev().map(Self::window_app_id).collect();
                    let focus = self.seat.get_keyboard().and_then(|keyboard| keyboard.current_focus());
                    tracing::debug!(button, state = ?button_state, top_to_bottom = ?stack, focus = ?focus.map(|surface| surface.id()), "windows after a click");
                }
                if self.buttons_held == 0
                    && let Some((window, at)) = self.pending_window_menu.take()
                {
                    self.show_window_menu(&window, at);
                }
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
            InputEvent::TouchDown { event, .. } => self.on_touch_down::<I>(event),
            InputEvent::TouchMotion { event, .. } => self.on_touch_motion::<I>(event),
            InputEvent::TouchUp { event, .. } => self.on_touch_up::<I>(event),
            InputEvent::TouchFrame { .. } => self.on_touch_frame(),
            InputEvent::TouchCancel { .. } => self.on_touch_cancel(),
            InputEvent::GestureSwipeBegin { event, .. } => self.on_gesture_swipe_begin::<I>(event),
            InputEvent::GestureSwipeUpdate { event, .. } => self.on_gesture_swipe_update::<I>(event),
            InputEvent::GestureSwipeEnd { event, .. } => self.on_gesture_swipe_end::<I>(event),
            InputEvent::GesturePinchBegin { event, .. } => self.on_gesture_pinch_begin::<I>(event),
            InputEvent::GesturePinchUpdate { event, .. } => self.on_gesture_pinch_update::<I>(event),
            InputEvent::GesturePinchEnd { event, .. } => self.on_gesture_pinch_end::<I>(event),
            InputEvent::GestureHoldBegin { event, .. } => self.on_gesture_hold_begin::<I>(event),
            InputEvent::GestureHoldEnd { event, .. } => self.on_gesture_hold_end::<I>(event),
            _ => {}
        }
    }

    fn run_binding(&mut self, binding: &Binding, shortcut: Option<Shortcut>) {
        let action = match binding {
            Binding::Command(command) => return self.spawn_shell_command(command),
            Binding::Action(action) => action,
        };
        if action.hardware_commands().is_some() {
            return self.run_hardware_action(*action);
        }
        let focused = focused_window_surface(self);
        match action {
            Action::Terminal => self.spawn_terminal(),
            Action::Quit => self.quit_session(),
            Action::CloseWindow => {
                if let Some(surface) = focused {
                    self.close_window(&surface);
                }
            }
            Action::MinimizeWindow => {
                if let Some(surface) = focused {
                    self.minimize_window(&surface);
                }
            }
            Action::MaximizeWindow => {
                if let Some(surface) = focused {
                    self.toggle_maximized(&surface);
                }
            }
            Action::FullscreenWindow => {
                if let Some(surface) = focused {
                    if self.fullscreen_windows.contains_key(&surface) {
                        self.leave_fullscreen(&surface);
                    } else {
                        self.fullscreen_window(&surface, None);
                    }
                }
            }
            Action::TileLeft => {
                if let Some(surface) = focused {
                    self.tile_window(&surface, TileSide::Left);
                }
            }
            Action::TileRight => {
                if let Some(surface) = focused {
                    self.tile_window(&surface, TileSide::Right);
                }
            }
            Action::SwitchWindows => self.trigger_window_switcher(1, shortcut),
            Action::SwitchWindowsBackward => self.trigger_window_switcher(-1, shortcut),
            Action::SwitchKeyboardLayout => self.cycle_keyboard_layout(),
            Action::SwitchWorkspacePrev => self.step_workspace(-1),
            Action::SwitchWorkspaceNext => self.step_workspace(1),
            Action::SwitchWorkspace(index) => self.switch_workspace(*index as usize),
            Action::MoveToWorkspace(index) => {
                if let Some(surface) = focused {
                    self.move_window_to_workspace(&surface, *index as usize);
                }
            }
            Action::LockScreen => self.lock_session(),
            Action::WindowMenu => {
                if let Some(surface) = focused
                    && let Some(window) = self.window_for_surface(&surface)
                    && let Some(frame) = self.visual_frame(&window)
                {
                    let at = smithay::utils::Point::from((
                        f64::from(frame.loc.x),
                        f64::from(frame.loc.y + crate::core::window::titlebar_height()),
                    ));
                    self.show_window_menu(&window, at);
                }
            }
            Action::PowerButton => {
                let action = crate::compositor::logind::power_button_action(self.settings.power_button_action().as_deref());
                self.power_action(action);
            }
            Action::Suspend => self.power_action(crate::compositor::logind::PowerAction::Suspend),
            Action::Hibernate => self.power_action(crate::compositor::logind::PowerAction::Hibernate),
            _ => {}
        }
    }
}

pub(crate) const MAX_MEDIA_KEY_REPEATS: u32 = 40;

pub(crate) fn media_key_repeat_timing(delay_ms: i32, rate_per_second: i32) -> Option<(std::time::Duration, std::time::Duration)> {
    if delay_ms <= 0 || rate_per_second <= 0 {
        return None;
    }
    Some((
        std::time::Duration::from_millis(delay_ms as u64),
        std::time::Duration::from_micros(1_000_000 / rate_per_second as u64),
    ))
}

impl Lucompositor {
    pub(crate) fn start_media_key_repeat(&mut self, keycode: smithay::input::keyboard::Keycode, action: Action) {
        self.stop_media_key_repeat(None);
        if action.hardware_commands().is_none() {
            return;
        }
        let Some((delay, interval)) =
            media_key_repeat_timing(self.applied_keyboard.repeat_delay, self.applied_keyboard.repeat_rate)
        else {
            return;
        };
        let mut repeats = 0;
        let timer = smithay::reexports::calloop::timer::Timer::from_duration(delay);
        let inserted = self.handle.insert_source(timer, move |_, _, state| {
            repeats += 1;
            state.run_hardware_action(action);
            if repeats >= MAX_MEDIA_KEY_REPEATS {
                state.media_key_repeat = None;
                return smithay::reexports::calloop::timer::TimeoutAction::Drop;
            }
            smithay::reexports::calloop::timer::TimeoutAction::ToDuration(interval)
        });
        match inserted {
            Ok(token) => self.media_key_repeat = Some((keycode, token)),
            Err(error) => tracing::warn!(error = %error.error, "failed to repeat a held media key"),
        }
    }

    pub(crate) fn stop_media_key_repeat(&mut self, released: Option<smithay::input::keyboard::Keycode>) {
        let Some((keycode, token)) = self.media_key_repeat else {
            return;
        };
        if released.is_some_and(|released| released != keycode) {
            return;
        }
        self.handle.remove(token);
        self.media_key_repeat = None;
    }
}

fn focused_window_surface(state: &Lucompositor) -> Option<WlSurface> {
    let surface = state.seat.get_keyboard()?.current_focus()?;
    state.has_window(&surface).then_some(surface)
}

pub(crate) fn output_geometries(
    space: &smithay::desktop::Space<smithay::desktop::Window>,
) -> Vec<Rectangle<i32, Logical>> {
    space
        .outputs()
        .filter_map(|output| space.output_geometry(output))
        .filter(|geo| geo.size.w > 0 && geo.size.h > 0)
        .collect()
}

pub(crate) fn clamp_pointer_to_outputs(
    point: Point<f64, Logical>,
    outputs: &[Rectangle<i32, Logical>],
) -> Option<Point<f64, Logical>> {
    if outputs.is_empty() {
        return None;
    }

    for geo in outputs {
        let min_x = geo.loc.x as f64;
        let max_x = (geo.loc.x + geo.size.w) as f64;
        let min_y = geo.loc.y as f64;
        let max_y = (geo.loc.y + geo.size.h) as f64;
        if point.x >= min_x && point.x < max_x && point.y >= min_y && point.y < max_y {
            return Some(point);
        }
    }

    let mut best: Option<(f64, Point<f64, Logical>)> = None;
    for geo in outputs {
        let min_x = geo.loc.x as f64;
        let max_x = ((geo.loc.x + geo.size.w) as f64 - 0.01).max(min_x);
        let min_y = geo.loc.y as f64;
        let max_y = ((geo.loc.y + geo.size.h) as f64 - 0.01).max(min_y);
        let clamped = Point::from((point.x.clamp(min_x, max_x), point.y.clamp(min_y, max_y)));
        let dx = clamped.x - point.x;
        let dy = clamped.y - point.y;
        let dist_sq = dx * dx + dy * dy;
        if best.is_none_or(|(best_dist, _)| dist_sq < best_dist) {
            best = Some((dist_sq, clamped));
        }
    }
    best.map(|(_, clamped)| clamped)
}

pub(crate) fn outputs_bounding_box(
    outputs: &[Rectangle<i32, Logical>],
) -> Option<Rectangle<i32, Logical>> {
    let first = outputs.first()?;
    let mut min_x = first.loc.x;
    let mut min_y = first.loc.y;
    let mut max_x = first.loc.x + first.size.w;
    let mut max_y = first.loc.y + first.size.h;
    for geo in &outputs[1..] {
        min_x = min_x.min(geo.loc.x);
        min_y = min_y.min(geo.loc.y);
        max_x = max_x.max(geo.loc.x + geo.size.w);
        max_y = max_y.max(geo.loc.y + geo.size.h);
    }
    Some(Rectangle::new(
        Point::from((min_x, min_y)),
        Size::from((max_x - min_x, max_y - min_y)),
    ))
}

#[cfg(test)]
#[path = "../../tests/input.rs"]
mod tests;
