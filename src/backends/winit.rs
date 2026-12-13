use std::{cell::RefCell, rc::Rc, time::Duration};

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    desktop::layer_map_for_output,
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::{
        EventLoop, LoopHandle,
        timer::{TimeoutAction, Timer},
    },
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

const DEFAULT_REFRESH_MHZ: i32 = 60_000;

struct WinitRuntime {
    backend: WinitGraphicsBackend<GlesRenderer>,
    output: Output,
    damage_tracker: OutputDamageTracker,
    ticking: bool,
}

fn start_winit_ticks(handle: &LoopHandle<'static, Lucompositor>, runtime: &Rc<RefCell<WinitRuntime>>) {
    let interval = {
        let mut runtime = runtime.borrow_mut();
        if runtime.ticking {
            return;
        }
        runtime.ticking = true;
        frame_interval(runtime.output.current_mode().map_or(0, |mode| mode.refresh))
    };
    let tick_runtime = runtime.clone();
    let inserted = handle.insert_source(Timer::from_duration(interval), move |_, _, state| {
        let mut runtime = tick_runtime.borrow_mut();
        render_winit_frame(&mut runtime, state, true);
        let output = runtime.output.clone();
        if state.wants_another_frame(&output, std::time::Instant::now()) {
            TimeoutAction::ToDuration(frame_interval(output.current_mode().map_or(0, |mode| mode.refresh)))
        } else {
            runtime.ticking = false;
            TimeoutAction::Drop
        }
    });
    if let Err(error) = inserted {
        tracing::warn!(error = %error.error, "failed to schedule nested repaints");
        runtime.borrow_mut().ticking = false;
    }
}

pub fn frame_interval(refresh_mhz: i32) -> Duration {
    let refresh = if refresh_mhz > 0 { refresh_mhz } else { DEFAULT_REFRESH_MHZ };
    Duration::from_secs_f64(1_000.0 / refresh as f64)
}

fn host_refresh_mhz(backend: &WinitGraphicsBackend<GlesRenderer>) -> i32 {
    backend
        .window()
        .current_monitor()
        .and_then(|monitor| monitor.current_video_mode())
        .and_then(|mode| mode.refresh_rate_millihertz())
        .and_then(|refresh| i32::try_from(refresh.get()).ok())
        .filter(|refresh| *refresh > 0)
        .unwrap_or(DEFAULT_REFRESH_MHZ)
}

pub fn init_winit(
    event_loop: &mut EventLoop<Lucompositor>,
    state: &mut Lucompositor,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, winit) = winit::init()?;
    state.renderer_context = Some(smithay::backend::renderer::Renderer::context_id(backend.renderer()));

    let mode = Mode {
        size: backend.window_size(),
        refresh: host_refresh_mhz(&backend),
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

    let render_node = smithay::backend::egl::EGLDevice::device_for_display(backend.renderer().egl_context().display())
        .ok()
        .and_then(|device| device.try_get_render_node().ok().flatten())
        .map(|node| node.dev_id());
    let client_formats: Vec<_> = smithay::backend::renderer::ImportDma::dmabuf_formats(backend.renderer())
        .into_iter()
        .collect();

    let damage_tracker = OutputDamageTracker::from_output(&output);
    let runtime = Rc::new(RefCell::new(WinitRuntime {
        backend,
        output,
        damage_tracker,
        ticking: false,
    }));
    let import_runtime = Rc::downgrade(&runtime);
    state.share_gpu_buffers(
        render_node,
        client_formats,
        Some(Box::new(move |dmabuf| {
            let Some(runtime) = import_runtime.upgrade() else {
                return false;
            };
            let Ok(mut runtime) = runtime.try_borrow_mut() else {
                return true;
            };
            smithay::backend::renderer::ImportDma::import_dmabuf(runtime.backend.renderer(), dmabuf, None).is_ok()
        })),
    );

    let event_runtime = runtime.clone();
    event_loop.handle().insert_source(winit, move |event, _, state| {
        match event {
            WinitEvent::Resized { size, .. } => {
                if size.w <= 0 || size.h <= 0 {
                    return;
                }
                let runtime = event_runtime.borrow();
                let output = runtime.output.clone();
                let mode = Mode {
                    size,
                    refresh: host_refresh_mhz(&runtime.backend),
                };
                drop(runtime);
                state.attach_output(&output);
                output.change_current_state(Some(mode), None, None, None);
                output.set_preferred(mode);
                state.resize_capture_sessions(&output);
                let mut layer_map = layer_map_for_output(&output);
                layer_map.arrange();
                for layer in layer_map.layers() {
                    layer.layer_surface().send_configure();
                }
                drop(layer_map);

                state.resize_maximized_windows_for_output(&output);
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => render_winit_frame(&mut event_runtime.borrow_mut(), state, true),
            WinitEvent::CloseRequested => {
                state.loop_signal_stopping = true;
                state.loop_signal.stop();
            }
            _ => (),
        };
    })?;

    let hook_runtime = runtime.clone();
    let hook_handle = state.handle.clone();
    state.redraw_hook = Some(Box::new(move |state| {
        let Ok(mut runtime) = hook_runtime.try_borrow_mut() else {
            return;
        };
        render_winit_frame(&mut runtime, state, false);
        let output = runtime.output.clone();
        drop(runtime);
        if state.wants_another_frame(&output, std::time::Instant::now()) {
            start_winit_ticks(&hook_handle, &hook_runtime);
        }
    }));
    start_winit_ticks(&state.handle.clone(), &runtime);

    Ok(())
}

fn render_winit_frame(runtime: &mut WinitRuntime, state: &mut Lucompositor, paced: bool) {
    state.keep_always_on_top_windows_above();
    let WinitRuntime {
        backend,
        output,
        damage_tracker,
        ..
    } = runtime;
    let Some(output_geometry) = state.space.output_geometry(output) else {
        tracing::warn!("Winit output is not mapped in the compositor space");
        return;
    };
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let clear_color = frame_clear_color(
        fullscreen_space.is_some() || state.screen_blanked,
        state.settings.fallback_color(),
    );
    let (damage, states) = {
        let (renderer, mut framebuffer) = match backend.bind() {
            Ok(bound) => bound,
            Err(error) => {
                tracing::warn!(?error, "failed to bind winit backend");
                return;
            }
        };
        let cursor_elements = if let Some(pointer) = state
            .seat
            .get_pointer()
            .filter(|_| !state.screen_blanked && !state.safe_mode.is_on())
        {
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
        match scene_elements(state, renderer, output, fullscreen_space.as_ref()) {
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
            Ok(result) => (result.damage.cloned(), result.states),
            Err(error) => {
                tracing::warn!(?error, "failed to render winit frame");
                return;
            }
        }
    };
    if let Some(damage) = damage.as_deref()
        && let Err(error) = backend.submit(Some(damage))
    {
        tracing::warn!(?error, "failed to submit winit frame");
    }

    crate::frames::capture::capture_pending_frames(state, backend.renderer(), output);
    let interval = frame_interval(output.current_mode().map_or(0, |mode| mode.refresh));
    let now = Duration::from(state.monotonic_clock.now());
    if damage.is_some() {
        let shown_on: Output = output.clone();
        let shown_on = &shown_on;
        let mut presentation = smithay::desktop::utils::OutputPresentationFeedback::new(shown_on);
        for window in state.space.elements() {
            window.take_presentation_feedback(
                &mut presentation,
                |_, _| Some(shown_on.clone()),
                |surface, _| smithay::desktop::utils::surface_presentation_feedback_flags_from_states(surface, None, &states),
            );
        }
        presentation.presented(
            smithay::utils::Time::<smithay::utils::Monotonic>::from(now),
            smithay::wayland::presentation::Refresh::Fixed(interval),
            0,
            smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::empty(),
        );
    }
    if damage.is_some() || paced {
        send_frame_callbacks(state, output, Some(Duration::ZERO));
        crate::frames::release_frame_barriers(state, output, now + interval);
    }
    if let Err(error) = state.display_handle.flush_clients() {
        tracing::warn!(?error, "failed to flush Wayland clients");
    }
}
