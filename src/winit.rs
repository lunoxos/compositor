// src/winit.rs
use std::time::Duration;

use smithay::{
    backend::{
        renderer::{
            damage::OutputDamageTracker, element::surface::WaylandSurfaceRenderElement, gles::GlesRenderer,
        },
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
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
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));
    let fallback_color = state.settings.fallback_color()?;

    let mut damage_tracker = OutputDamageTracker::from_output(&output);

    event_loop.handle().insert_source(winit, move |event, _, state| {
        match event {
            WinitEvent::Resized { size, .. } => {
                let mode = Mode {
                    size,
                    refresh: 60_000,
                };
                state.space.map_output(&output, (0, 0));
                output.change_current_state(Some(mode), None, None, None);
                output.set_preferred(mode);
                let mut layer_map = layer_map_for_output(&output);
                layer_map.arrange();
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                let damage = {
                    let (renderer, mut framebuffer) = backend.bind().unwrap();
                    let result = smithay::desktop::space::render_output::<
                        _,
                        WaylandSurfaceRenderElement<GlesRenderer>,
                        _,
                        _,
                    >(
                        &output,
                        renderer,
                        &mut framebuffer,
                        1.0,
                        0,
                        [&state.space],
                        &[],
                        &mut damage_tracker,
                        fallback_color,
                    )
                    .unwrap();
                    result.damage.cloned()
                };
                if let Some(damage) = damage.as_deref() {
                    backend.submit(Some(damage)).unwrap();
                }

                let frame_time = state.start_time.elapsed();
                state.space.elements().for_each(|window| {
                    window.send_frame(
                        &output,
                        frame_time,
                        Some(Duration::ZERO),
                        |_, _| Some(output.clone()),
                    )
                });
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
