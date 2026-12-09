use std::{cell::RefCell, error::Error, io, rc::Rc, time::Duration};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode,
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{element::surface::WaylandSurfaceRenderElement, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, primary_gpu},
    },
    desktop::{
        Window,
        space::{SpaceRenderElements, space_render_elements},
    },
    output::{Mode as WlMode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            EventLoop,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Mode as DrmMode, ModeTypeFlags},
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::DeviceFd,
};

use crate::{
    compositor::Lucompositor,
    core::settings::OutputModeSettings,
    frames::{
        RepaintOutcome,
        cursor::{CursorRenderElement, render_cursor_elements},
        frame_clear_color, post_repaint, send_frame_callbacks,
    },
};

smithay::backend::renderer::element::render_elements! {
    TtyRenderElement<=GlesRenderer>;
    Space=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Cursor=CursorRenderElement<GlesRenderer>,
}

impl std::fmt::Debug for TtyRenderElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Space(element) => f.debug_tuple("Space").field(element).finish(),
            Self::Cursor(element) => f.debug_tuple("Cursor").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

type TtyAllocator = GbmAllocator<DrmDeviceFd>;
type TtyExporter = GbmFramebufferExporter<DrmDeviceFd>;
type TtyOutputManager = DrmOutputManager<TtyAllocator, TtyExporter, (), DrmDeviceFd>;
type TtyDrmOutput = DrmOutput<TtyAllocator, TtyExporter, (), DrmDeviceFd>;

struct TtyRuntime {
    _session: LibSeatSession,
    _output_global: GlobalId,
    output_manager: TtyOutputManager,
    output: Output,
    drm_output: TtyDrmOutput,
    renderer: GlesRenderer,
    fallback_color: [f32; 4],
    frame_in_flight: bool,
    session_active: bool,
}

pub fn init_tty(
    event_loop: &mut EventLoop<Lucompositor>,
    state: &mut Lucompositor,
) -> Result<(), Box<dyn Error>> {
    let (mut session, notifier) = LibSeatSession::new()?;
    let seat = session.seat();
    let udev = UdevBackend::new(&seat)?;
    let devices: Vec<_> = udev
        .device_list()
        .map(|(device_id, path)| (device_id, path.to_path_buf()))
        .collect();
    let preferred_gpu = primary_gpu(&seat)?;
    let (device_id, device_path) = preferred_gpu
        .as_ref()
        .and_then(|path| devices.iter().find(|(_, candidate)| candidate == path))
        .or_else(|| devices.first())
        .ok_or("no DRM device is available on this seat")?;

    let drm_node = DrmNode::from_dev_id(*device_id)?;
    let device_fd = session.open(
        device_path,
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
    )?;
    let drm_fd = DrmDeviceFd::new(DeviceFd::from(device_fd));
    let (drm_device, drm_notifier) = DrmDevice::new(drm_fd.clone(), true)?;
    let gbm = GbmDevice::new(drm_fd.clone())?;
    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let egl_context = EGLContext::new_with_priority(&egl_display, ContextPriority::RealTime)?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context)? };
    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(drm_node).into());
    let render_formats: FormatSet = renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .copied()
        .collect();
    let color_formats = [
        Fourcc::Abgr2101010,
        Fourcc::Argb2101010,
        Fourcc::Abgr8888,
        Fourcc::Argb8888,
    ];
    let mut output_manager = DrmOutputManager::new(
        drm_device,
        allocator,
        exporter,
        Some(gbm),
        color_formats,
        render_formats,
    );
    let mut scanner: smithay_drm_extras::drm_scanner::DrmScanner =
        smithay_drm_extras::drm_scanner::DrmScanner::new();
    let connector = scanner
        .scan_connectors(output_manager.lock().device())?
        .into_iter()
        .find_map(|event| match event {
            smithay_drm_extras::drm_scanner::DrmScanEvent::Connected {
                connector,
                crtc: Some(crtc),
            } => Some((connector, crtc)),
            _ => None,
        })
        .ok_or("no connected desktop display was found")?;
    let (connector, crtc) = connector;
    let modes = connector.modes();
    let preferred_mode = modes
        .iter()
        .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| modes.first())
        .copied()
        .ok_or("connected display has no usable modes")?;
    let mode_settings = state.settings.output_mode();
    let drm_mode = select_drm_mode(modes, preferred_mode, mode_settings);
    let wl_mode = WlMode::from(drm_mode);
    let preferred_wl_mode = WlMode::from(preferred_mode);
    let output_name = format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    );
    let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
    let output = Output::new(
        output_name,
        PhysicalProperties {
            size: (physical_width as i32, physical_height as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "Unknown".into(),
            model: "Unknown".into(),
            serial_number: "Unknown".into(),
        },
    );
    for mode in modes {
        output.add_mode(WlMode::from(*mode));
    }
    output.set_preferred(preferred_wl_mode);
    output.change_current_state(
        Some(wl_mode),
        None,
        Some(state.settings.output_scale_settings().smithay_scale()),
        Some((0, 0).into()),
    );

    let planes = output_manager.lock().device().planes(&crtc)?;
    let drm_output = output_manager
        .lock()
        .initialize_output::<_, TtyRenderElement>(
            crtc,
            drm_mode,
            &[connector.handle()],
            &output,
            Some(planes),
            &mut renderer,
            &DrmOutputRenderElements::default(),
        )?;

    let output_global = output.create_global::<Lucompositor>(&state.display_handle);
    state.space.map_output(&output, (0, 0));
    state.session = Some(session.clone());
    let runtime = Rc::new(RefCell::new(TtyRuntime {
        _session: session.clone(),
        _output_global: output_global,
        output_manager,
        output,
        drm_output,
        renderer,
        fallback_color: state.settings.fallback_color(),
        frame_in_flight: false,
        session_active: true,
    }));

    let drm_runtime = runtime.clone();
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, _state| {
            match event {
                DrmEvent::VBlank(crtc) => {
                    let mut runtime = drm_runtime.borrow_mut();
                    if crtc == runtime.drm_output.crtc() {
                        match runtime.drm_output.frame_submitted() {
                            Ok(_) => {
                                runtime.frame_in_flight = false;
                            }
                            Err(error) => {
                                runtime.frame_in_flight = false;
                                tracing::warn!(?error, "failed to complete DRM frame");
                            }
                        }
                    }
                }
                DrmEvent::Error(error) => {
                    tracing::error!(?error, "DRM device reported an error");
                }
            }
        })?;

    let mut libinput =
        smithay::reexports::input::Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(
            session.clone().into(),
        );
    libinput
        .udev_assign_seat(&seat)
        .map_err(|_| io::Error::other(format!("libinput failed to assign seat {seat}")))?;
    let input_backend = LibinputInputBackend::new(libinput.clone());
    event_loop.handle().insert_source(input_backend, |event, _, state| {
        match &event {
            InputEvent::DeviceAdded { device } => state.register_libinput_device(device.clone()),
            InputEvent::DeviceRemoved { device } => state.unregister_libinput_device(device),
            _ => {}
        }
        state.process_input_event(event);
    })?;

    let session_runtime = runtime.clone();
    event_loop.handle().insert_source(
        notifier,
        move |event, _, state| match event {
            SessionEvent::PauseSession => {
                state.shortcut_keys.clear();
                libinput.suspend();
                let mut runtime = session_runtime.borrow_mut();
                runtime.output_manager.pause();
                runtime.session_active = false;
                tracing::info!("TTY session paused");
            }
            SessionEvent::ActivateSession => {
                if let Err(error) = libinput.resume() {
                    tracing::error!(?error, "failed to resume libinput");
                    return;
                }
                let activation = {
                    session_runtime
                        .borrow_mut()
                        .output_manager
                        .lock()
                        .activate(false)
                };
                match activation {
                    Ok(()) => {
                        let mut runtime = session_runtime.borrow_mut();
                        runtime.frame_in_flight = false;
                        runtime.session_active = true;
                        tracing::info!("TTY session activated");
                    }
                    Err(error) => tracing::error!(?error, "failed to reactivate DRM output"),
                }
            }
        },
    )?;

    let initial_refresh = output_frame_interval(&runtime.borrow().output);
    event_loop.handle().insert_source(
        Timer::from_duration(initial_refresh),
        move |_, _, state| {
            let next_refresh = {
                let mut runtime = runtime.borrow_mut();
                if runtime.session_active && !runtime.frame_in_flight {
                    let outcome = render_frame(state, &mut runtime);
                    post_repaint(outcome, || {
                        send_frame_callbacks(state, &runtime.output, Some(Duration::from_secs(1)));
                    });
                }
                output_frame_interval(&runtime.output)
            };
            if let Err(error) = state.display_handle.flush_clients() {
                tracing::warn!(?error, "failed to flush Wayland clients");
            }
            TimeoutAction::ToDuration(next_refresh)
        },
    )?;

    tracing::info!("DRM output initialized; compositor owns the active TTY");
    Ok(())
}

fn select_drm_mode(
    modes: &[DrmMode],
    preferred_mode: DrmMode,
    mode_settings: OutputModeSettings,
) -> DrmMode {
    if mode_settings.uses_preferred_mode() {
        return preferred_mode;
    }

    modes
        .iter()
        .filter(|mode| {
            let (width, height) = mode.size();
            mode_settings.matches_mode(width as u32, height as u32, mode.vrefresh())
        })
        .max_by_key(|mode| {
            (
                mode.mode_type().contains(ModeTypeFlags::PREFERRED),
                mode.vrefresh(),
            )
        })
        .copied()
        .unwrap_or_else(|| {
            tracing::warn!(
                width = mode_settings.width,
                height = mode_settings.height,
                refresh_rate = mode_settings.refresh_rate,
                "no supported output mode matches settings; falling back to preferred mode"
            );
            preferred_mode
        })
}

fn output_frame_interval(output: &Output) -> Duration {
    output
        .current_mode()
        .filter(|mode| mode.refresh > 0)
        .map(|mode| Duration::from_secs_f64(1_000.0 / mode.refresh as f64))
        .unwrap_or(Duration::from_millis(16))
}

fn render_frame(state: &mut Lucompositor, runtime: &mut TtyRuntime) -> RepaintOutcome {
    let fullscreen_space = state.fullscreen_space_for_output(&runtime.output);
    let render_spaces = fullscreen_space
        .as_ref()
        .map_or_else(|| vec![&state.space], |space| vec![space]);
    let clear_color = frame_clear_color(fullscreen_space.is_some(), runtime.fallback_color);
    let Some(output_geometry) = state.space.output_geometry(&runtime.output) else {
        tracing::warn!("DRM output is not mapped in the compositor space");
        return RepaintOutcome::Failed;
    };
    let mut elements = Vec::new();
    if let Some(pointer) = state.seat.get_pointer() {
        match render_cursor_elements(
            &mut runtime.renderer,
            &state.cursor_status,
            pointer.current_location() - output_geometry.loc.to_f64(),
            runtime.output.current_scale().fractional_scale(),
            &state.cursor_buffer,
        ) {
            Ok(cursor_elements) => elements.extend(cursor_elements.into_iter().map(TtyRenderElement::from)),
            Err(error) => tracing::warn!(?error, "failed to render cursor"),
        }
    }

    match space_render_elements::<_, Window, _>(
        &mut runtime.renderer,
        render_spaces,
        &runtime.output,
        1.0,
    ) {
        Ok(space_elements) => elements.extend(space_elements.into_iter().map(TtyRenderElement::from)),
        Err(error) => {
            tracing::warn!(?error, "failed to collect output render elements");
            return RepaintOutcome::Failed;
        }
    };

    match runtime.drm_output.render_frame(
        &mut runtime.renderer,
        &elements,
        clear_color,
        FrameFlags::DEFAULT,
    ) {
        Ok(result) if !result.is_empty => match runtime.drm_output.queue_frame(()) {
            Ok(()) => runtime.frame_in_flight = true,
            Err(error) => {
                tracing::warn!(?error, "failed to queue DRM frame");
                return RepaintOutcome::Failed;
            }
        },
        Ok(_) => return RepaintOutcome::NoDamage,
        Err(error) => {
            tracing::warn!(?error, "failed to render DRM frame");
            return RepaintOutcome::Failed;
        }
    }
    RepaintOutcome::Submitted
}
