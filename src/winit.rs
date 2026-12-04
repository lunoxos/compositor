// src/winit.rs
use std::time::Duration;

use smithay::{
    backend::{
        renderer::{
            damage::OutputDamageTracker,
            gles::GlesRenderer,
        },
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::calloop::EventLoop,
    utils::Transform,
    desktop::layer_map_for_output,
};

use crate::Lucompositor;

pub fn init_winit(
    event_loop: &mut EventLoop<Lucompositor>,
    state: &mut Lucompositor,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, winit) = winit::init()?;

    let mode = Mode {
        size: backend.window_size(),
        refresh: 60_000,
    };

    let output = Output::new(
        "lucompositor-winit".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Smithay".into(),
            model: "Winit".into(),
            serial_number: "Unknown".into(),
        },
    );
    let _global = output.create_global::<Lucompositor>(&state.display_handle);
    let output_scale = state.settings.output_scale();
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(Scale::Fractional(output_scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));
    let fallback_color = state.settings.fallback_color()?;

    let mut damage_tracker = OutputDamageTracker::from_output(&output);

    event_loop.handle().insert_source(winit, move |event, _, state| {
        match event {
            WinitEvent::Resized { size, .. } => {
                if size.w <= 0 || size.h <= 0 {
                    return;
                }

                let mode = Mode {
                    size,
                    refresh: 60_000,
                };
                state.space.map_output(&output, (0, 0));
                output.change_current_state(Some(mode), None, None, None);
                output.set_preferred(mode);
                let mut layer_map = layer_map_for_output(&output);
                layer_map.arrange();
                for layer in layer_map.layers() {
                    layer.layer_surface().send_configure();
                }

                if let Some(output_geometry) = state.space.output_geometry(&output) {
                    let windows: Vec<_> = state.space.elements().cloned().collect();
                    for window in windows {
                        let Some(toplevel) = window.toplevel() else {
                            continue;
                        };
                        let surface = toplevel.wl_surface().clone();
                        if !state.maximized_windows.contains_key(&surface) {
                            continue;
                        }

                        toplevel.with_pending_state(|pending| {
                            pending.size = Some(output_geometry.size);
                        });
                        toplevel.send_pending_configure();
                        state.space.map_element(window, output_geometry.loc, true);
                    }
                }
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                let pointer_location = state.seat.get_pointer().unwrap().current_location();
                let Some(output_geometry) = state.space.output_geometry(&output) else {
                    tracing::warn!("Winit output is not mapped in the compositor space");
                    return;
                };
                let fullscreen_space = state.fullscreen_space_for_output(&output);
                let render_spaces = fullscreen_space
                    .as_ref()
                    .map_or_else(|| vec![&state.space], |space| vec![space]);
                let clear_color = if fullscreen_space.is_some() {
                    [0.0, 0.0, 0.0, 1.0]
                } else {
                    fallback_color
                };
                let damage = {
                    let (renderer, mut framebuffer) = backend.bind().unwrap();
                    let cursor_elements = match crate::cursor::render_cursor_elements(
                        renderer,
                        &state.cursor_status,
                        pointer_location - output_geometry.loc.to_f64(),
                        output_scale,
                        &state.cursor_buffer,
                    ) {
                        Ok(elements) => elements,
                        Err(error) => {
                            tracing::warn!(?error, "failed to render cursor");
                            Vec::new()
                        }
                    };
                    let result = smithay::desktop::space::render_output::<
                        _,
                        crate::cursor::CursorRenderElement<GlesRenderer>,
                        _,
                        _,
                    >(
                        &output,
                        renderer,
                        &mut framebuffer,
                        1.0,
                        0,
                        render_spaces,
                        &cursor_elements,
                        &mut damage_tracker,
                        clear_color,
                    )
                    .unwrap();
                    result.damage.cloned()
                };
                if let Some(damage) = damage.as_deref() {
                    backend.submit(Some(damage)).unwrap();
                }

                let frame_time = state.start_time.elapsed();
                if let Some(fullscreen) = state.fullscreen_window_for_output(&output) {
                    fullscreen.window.send_frame(
                        &output,
                        frame_time,
                        Some(Duration::ZERO),
                        |_, _| Some(output.clone()),
                    );
                } else {
                    state.space.elements().for_each(|window| {
                        window.send_frame(
                            &output,
                            frame_time,
                            Some(Duration::ZERO),
                            |_, _| Some(output.clone()),
                        )
                    });
                }
                let layer_map = layer_map_for_output(&output);
                for layer in layer_map.layers() {
                    layer.send_frame(
                        &output,
                        frame_time,
                        Some(Duration::ZERO),
                        |_, _| Some(output.clone()),
                    );
                }

                state.space.refresh();
                state.popups.cleanup();
                let _ = state.display_handle.flush_clients();

                // Ask for redraw to schedule new frame.
                backend.window().request_redraw();
            }
            WinitEvent::CloseRequested => {
                state.loop_signal.stop();
            }
            _ => (),
        };
    })?;

    Ok(())
}
