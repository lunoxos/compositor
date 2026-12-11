use std::time::Duration;

use smithay::{
    backend::{
        renderer::damage::OutputDamageTracker,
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
        cursor::render_cursor_elements,
        frame_clear_color,
        scene::{SceneElement, scene_elements},
        send_frame_callbacks,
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

    state.attach_output(&output);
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
                state.attach_output(&output);
                output.change_current_state(Some(mode), None, None, None);
                output.set_preferred(mode);
                let mut layer_map = layer_map_for_output(&output);
                layer_map.arrange();
                for layer in layer_map.layers() {
                    layer.layer_surface().send_configure();
                }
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
                            &mut state.cursor_manager,
                            &state.cursor_status,
                            pointer.current_location() - output_geometry.loc.to_f64(),
                            output.current_scale().fractional_scale(),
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
                    let mut render_elements: Vec<SceneElement> = cursor_elements
                        .into_iter()
                        .map(SceneElement::from)
                        .collect();
                    match scene_elements(state, renderer, &output, fullscreen_space.as_ref()) {
                        Some(scene) => render_elements.extend(scene),
                        None => {
                            tracing::warn!("failed to collect winit render elements");
                            return;
                        }
                    }
                    match damage_tracker.render_output(
                        renderer,
                        &mut framebuffer,
                        0,
                        &render_elements,
                        clear_color,
                    ) {
                        Ok(result) => result.damage.cloned(),
                        Err(error) => {
                            tracing::warn!(?error, "failed to render winit frame");
                            return;
                        }
                    }
                };
                if let Some(damage) = damage.as_deref() {
                    if let Err(error) = backend.submit(Some(damage)) {
                        tracing::warn!(?error, "failed to submit winit frame");
                    }
                }

                send_frame_callbacks(state, &output, Some(Duration::ZERO));
                let _ = state.display_handle.flush_clients();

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
