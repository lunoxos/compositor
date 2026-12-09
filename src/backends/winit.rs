use std::time::Duration;

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent},
    },
    desktop::layer_map_for_output,
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::Transform,
};

use crate::{
    compositor::Lucompositor,
    frames::{
        cursor::{CursorRenderElement, render_cursor_elements},
        frame_clear_color, send_frame_callbacks,
    },
};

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
    let output_scale = state.settings.output_scale_settings().smithay_scale();
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(output_scale),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));
    let fallback_color = state.settings.fallback_color();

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
                // The resize below locks the layer map again.
                drop(layer_map);

                state.resize_maximized_windows_for_output(&output);
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                let Some(output_geometry) = state.space.output_geometry(&output) else {
                    tracing::warn!("Winit output is not mapped in the compositor space");
                    return;
                };
                let fullscreen_space = state.fullscreen_space_for_output(&output);
                let render_spaces = fullscreen_space
                    .as_ref()
                    .map_or_else(|| vec![&state.space], |space| vec![space]);
                let clear_color = frame_clear_color(fullscreen_space.is_some(), fallback_color);
                let damage = {
                    let (renderer, mut framebuffer) = match backend.bind() {
                        Ok(bound) => bound,
                        Err(error) => {
                            tracing::warn!(?error, "failed to bind winit backend");
                            return;
                        }
                    };
                    let cursor_elements = if let Some(pointer) = state.seat.get_pointer() {
                        match render_cursor_elements(
                            renderer,
                            &state.cursor_status,
                            pointer.current_location() - output_geometry.loc.to_f64(),
                            output.current_scale().fractional_scale(),
                            &state.cursor_buffer,
                        ) {
                            Ok(elements) => elements,
                            Err(error) => {
                                tracing::warn!(?error, "failed to render cursor");
                                Vec::new()
                            }
                        }
                    } else {
                        Vec::new()
                    };
                    let result = match smithay::desktop::space::render_output::<
                        _,
                        CursorRenderElement<GlesRenderer>,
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
                    ) {
                        Ok(result) => result,
                        Err(error) => {
                            tracing::warn!(?error, "failed to render winit frame");
                            return;
                        }
                    };
                    result.damage.cloned()
                };
                if let Some(damage) = damage.as_deref() {
                    if let Err(error) = backend.submit(Some(damage)) {
                        tracing::warn!(?error, "failed to submit winit frame");
                    }
                }

                send_frame_callbacks(state, &output, Some(Duration::ZERO));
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
