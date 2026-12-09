use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, Keysym, keysyms},
        pointer::{
            AxisFrame, ButtonEvent, Focus, GrabStartData, MotionEvent, RelativeMotionEvent,
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Size},
    wayland::shell::xdg::ToplevelSurface,
};

use crate::{
    compositor::{Lucompositor, spawn},
    core::{
        keybindings::{Action, Binding, Shortcut},
        window::{TileSide, grabs::MoveSurfaceGrab},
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
                let outputs = output_geometries(&self.space);
                if outputs.is_empty() {
                    return;
                }

                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                let raw_location = pointer.current_location() + event.delta();
                let Some(location) = clamp_pointer_to_outputs(raw_location, &outputs) else {
                    return;
                };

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
                let outputs = output_geometries(&self.space);
                let Some(bounds) = outputs_bounding_box(&outputs) else {
                    return;
                };

                let raw_pos = event.position_transformed(bounds.size) + bounds.loc.to_f64();
                let Some(pos) = clamp_pointer_to_outputs(raw_pos, &outputs) else {
                    return;
                };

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
                let pressed_window = (ButtonState::Pressed == button_state
                    && !pointer.is_grabbed()
                    && !over_panel)
                    .then(|| pointer.current_location())
                    .and_then(|location| {
                        // Only grab a titlebar that is not covered by window content or a panel.
                        if self.surface_under(location).is_some() {
                            return None;
                        }
                        self.titlebar_window_at(location)
                            .map(|window| (window, location))
                    });
                if let Some((window, location)) = pressed_window {
                    let Some(toplevel) = window.toplevel() else {
                        return;
                    };
                    let surface = toplevel.wl_surface().clone();
                    let initial_location =
                        self.space.element_location(&window).unwrap_or_default();
                    self.focus_window_from_pointer(window.clone(), serial);
                    let start_data = GrabStartData {
                        focus: Some((surface, location)),
                        button,
                        location,
                    };
                    let grab = MoveSurfaceGrab::new(start_data, window, initial_location);
                    pointer.set_grab(self, grab, serial, Focus::Clear);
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

pub(crate) fn output_geometries(
    space: &smithay::desktop::Space<smithay::desktop::Window>,
) -> Vec<Rectangle<i32, Logical>> {
    space
        .outputs()
        .filter_map(|output| space.output_geometry(output))
        .filter(|geo| geo.size.w > 0 && geo.size.h > 0)
        .collect()
}

/// Clamp `point` to the union of mapped outputs, picking the closest output edge if outside.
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
mod tests {
    use super::{clamp_pointer_to_outputs, output_geometries, outputs_bounding_box};
    use crate::compositor::Lucompositor;
    use smithay::{
        backend::input::InputTime,
        input::pointer::MotionEvent,
        output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
        utils::{Point, Rectangle, SERIAL_COUNTER},
    };

    fn test_output(name: &str, width: i32, height: i32) -> Output {
        let output = Output::new(
            name.to_string(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Test".into(),
                model: "Virtual".into(),
                serial_number: "1".into(),
            },
        );
        let mode = Mode {
            size: (width, height).into(),
            refresh: 60_000,
        };
        output.change_current_state(Some(mode), None, Some(Scale::Integer(1)), None);
        output.set_preferred(mode);
        output
    }

    #[test]
    fn pointer_clamping_handles_empty_outputs() {
        assert_eq!(clamp_pointer_to_outputs(Point::from((10.0, 20.0)), &[]), None);
        assert_eq!(outputs_bounding_box(&[]), None);
    }

    #[test]
    fn pointer_crosses_between_side_by_side_and_stacked_monitors() {
        let side_by_side = [
            Rectangle::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((1920, 0).into(), (2560, 1440).into()),
        ];
        // Crosses seamlessly onto monitor 2.
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((2500.0, 700.0)), &side_by_side),
            Some(Point::from((2500.0, 700.0)))
        );
        // Clamps past outer right/top bounds.
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((5000.0, -50.0)), &side_by_side),
            Some(Point::from((4479.99, 0.0)))
        );
        // Dead space below monitor 1 snaps to the nearest valid monitor edge.
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((500.0, 1200.0)), &side_by_side),
            Some(Point::from((500.0, 1079.99)))
        );
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((1880.0, 1200.0)), &side_by_side),
            Some(Point::from((1920.0, 1200.0)))
        );

        let stacked = [
            Rectangle::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((0, 1080).into(), (1920, 1080).into()),
        ];
        assert_eq!(
            clamp_pointer_to_outputs(Point::from((960.0, 1500.0)), &stacked),
            Some(Point::from((960.0, 1500.0)))
        );
    }

    #[test]
    fn outputs_bounding_box_spans_multi_monitor_layouts() {
        let outputs = [
            Rectangle::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((1920, 0).into(), (2560, 1440).into()),
            Rectangle::new((4480, 200).into(), (1280, 1024).into()),
        ];
        assert_eq!(
            outputs_bounding_box(&outputs),
            Some(Rectangle::new((0, 0).into(), (5760, 1440).into()))
        );
    }

    #[test]
    fn seat_pointer_moves_and_clamps_across_virtual_monitors() {
        let (_event_loop, mut state, _guard) = Lucompositor::new_for_test();
        let left = test_output("eDP-1", 1920, 1080);
        let right = test_output("DP-1", 2560, 1440);
        state.attach_output(&left);
        state.attach_output(&right);

        let geos = output_geometries(&state.space);
        assert_eq!(geos.len(), 2);

        let pointer = state.seat.get_pointer().unwrap();
        let target = clamp_pointer_to_outputs(Point::from((2600.0, 900.0)), &geos).unwrap();
        pointer.motion(
            &mut state,
            None,
            &MotionEvent {
                location: target,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(&mut state);

        assert_eq!(pointer.current_location(), Point::from((2600.0, 900.0)));
        assert_eq!(
            state
                .space
                .output_under(pointer.current_location())
                .next()
                .map(|o| o.name()),
            Some("DP-1".to_string())
        );
    }
}
