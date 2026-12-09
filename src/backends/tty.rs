use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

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
        renderer::{
            element::{solid::SolidColorRenderElement, surface::WaylandSurfaceRenderElement},
            gles::GlesRenderer,
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, primary_gpu},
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
        drm::control::{Mode as DrmMode, ModeTypeFlags, connector, crtc},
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
        decoration::decoration_elements,
        frame_clear_color, post_repaint, send_frame_callbacks,
    },
};

smithay::backend::renderer::element::render_elements! {
    TtyRenderElement<=GlesRenderer>;
    Space=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Cursor=CursorRenderElement<GlesRenderer>,
    Decoration=SolidColorRenderElement,
}

impl std::fmt::Debug for TtyRenderElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Space(element) => f.debug_tuple("Space").field(element).finish(),
            Self::Cursor(element) => f.debug_tuple("Cursor").field(element).finish(),
            Self::Decoration(element) => f.debug_tuple("Decoration").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

type TtyAllocator = GbmAllocator<DrmDeviceFd>;
type TtyExporter = GbmFramebufferExporter<DrmDeviceFd>;
type TtyOutputManager = DrmOutputManager<TtyAllocator, TtyExporter, (), DrmDeviceFd>;
type TtyDrmOutput = DrmOutput<TtyAllocator, TtyExporter, (), DrmDeviceFd>;

struct TtyOutput {
    connector: connector::Handle,
    crtc: crtc::Handle,
    output: Output,
    output_global: Option<GlobalId>,
    drm_output: TtyDrmOutput,
    frame_in_flight: bool,
}

struct TtyRuntime {
    _session: LibSeatSession,
    drm_node: DrmNode,
    scanner: DrmScanner,
    output_manager: TtyOutputManager,
    outputs: Vec<TtyOutput>,
    renderer: GlesRenderer,
    fallback_color: [f32; 4],
    session_active: bool,
}

impl TtyRuntime {
    fn rescan_connectors(&mut self, state: &mut Lucompositor) {
        let events: Vec<DrmScanEvent> = match self
            .scanner
            .scan_connectors(self.output_manager.lock().device())
        {
            Ok(events) => events.into_iter().collect(),
            Err(error) => {
                tracing::warn!(?error, "failed to scan DRM connectors");
                return;
            }
        };

        for event in events {
            match event {
                DrmScanEvent::Connected {
                    connector,
                    crtc: Some(crtc),
                } => {
                    self.disconnect_connector(state, connector.handle());
                    if let Err(error) = self.connect_connector(state, &connector, crtc) {
                        tracing::warn!(
                            ?error,
                            connector = ?connector.interface(),
                            id = connector.interface_id(),
                            "failed to initialize hotplugged DRM output"
                        );
                    }
                }
                DrmScanEvent::Connected {
                    connector,
                    crtc: None,
                } => {
                    tracing::warn!(
                        connector = ?connector.interface(),
                        id = connector.interface_id(),
                        "connected DRM display has no available CRTC"
                    );
                }
                DrmScanEvent::Disconnected { connector, .. } => {
                    self.disconnect_connector(state, connector.handle());
                }
                _ => {}
            }
        }
    }

    fn connect_connector(
        &mut self,
        state: &mut Lucompositor,
        connector: &connector::Info,
        crtc: crtc::Handle,
    ) -> Result<(), Box<dyn Error>> {
        let modes = connector.modes();
        let preferred_mode = modes
            .iter()
            .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| modes.first())
            .copied()
            .ok_or("connected display has no usable modes")?;
        let drm_mode = select_drm_mode(modes, preferred_mode, state.settings.output_mode());
        let wl_mode = WlMode::from(drm_mode);
        let preferred_wl_mode = WlMode::from(preferred_mode);
        let output_name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
        let output = Output::new(
            output_name.clone(),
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
            None,
        );

        let planes = self.output_manager.lock().device().planes(&crtc)?;
        let drm_output = self.output_manager.lock().initialize_output::<_, TtyRenderElement>(
            crtc,
            drm_mode,
            &[connector.handle()],
            &output,
            Some(planes),
            &mut self.renderer,
            &DrmOutputRenderElements::default(),
        )?;

        let output_global = output.create_global::<Lucompositor>(&state.display_handle);
        state.attach_output(&output);

        tracing::info!(
            output = %output_name,
            width = wl_mode.size.w,
            height = wl_mode.size.h,
            refresh_mhz = wl_mode.refresh,
            "DRM output connected"
        );

        self.outputs.push(TtyOutput {
            connector: connector.handle(),
            crtc,
            output,
            output_global: Some(output_global),
            drm_output,
            frame_in_flight: false,
        });
        Ok(())
    }

    fn disconnect_connector(&mut self, state: &mut Lucompositor, handle: connector::Handle) {
        let Some(pos) = self
            .outputs
            .iter()
            .position(|entry| entry.connector == handle)
        else {
            return;
        };
        let mut entry = self.outputs.remove(pos);
        tracing::info!(output = %entry.output.name(), "DRM output disconnected");
        if let Some(global) = entry.output_global.take() {
            state.display_handle.remove_global::<Lucompositor>(global);
        }
        state.detach_output(&entry.output);
    }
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
    let output_manager = DrmOutputManager::new(
        drm_device,
        allocator,
        exporter,
        Some(gbm),
        color_formats,
        render_formats,
    );
    state.session = Some(session.clone());
    let runtime = Rc::new(RefCell::new(TtyRuntime {
        _session: session.clone(),
        drm_node,
        scanner: DrmScanner::new(),
        output_manager,
        outputs: Vec::new(),
        renderer,
        fallback_color: state.settings.fallback_color(),
        session_active: true,
    }));
    runtime.borrow_mut().rescan_connectors(state);
    if runtime.borrow().outputs.is_empty() {
        return Err("no connected desktop display was found".into());
    }

    let drm_runtime = runtime.clone();
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, _state| {
            match event {
                DrmEvent::VBlank(crtc) => {
                    let mut runtime = drm_runtime.borrow_mut();
                    if let Some(entry) = runtime
                        .outputs
                        .iter_mut()
                        .find(|entry| entry.crtc == crtc || entry.drm_output.crtc() == crtc)
                    {
                        match entry.drm_output.frame_submitted() {
                            Ok(_) => {
                                entry.frame_in_flight = false;
                            }
                            Err(error) => {
                                entry.frame_in_flight = false;
                                tracing::warn!(
                                    ?error,
                                    output = %entry.output.name(),
                                    "failed to complete DRM frame"
                                );
                            }
                        }
                    }
                }
                DrmEvent::Error(error) => {
                    tracing::error!(?error, "DRM device reported an error");
                }
            }
        })?;

    let udev_runtime = runtime.clone();
    event_loop.handle().insert_source(udev, move |event, _, state| {
        match event {
            UdevEvent::Changed { device_id } => {
                let mut runtime = udev_runtime.borrow_mut();
                if DrmNode::from_dev_id(device_id).ok() == Some(runtime.drm_node) {
                    runtime.rescan_connectors(state);
                }
            }
            UdevEvent::Removed { device_id } => {
                let mut runtime = udev_runtime.borrow_mut();
                if DrmNode::from_dev_id(device_id).ok() == Some(runtime.drm_node) {
                    let handles: Vec<_> = runtime.outputs.iter().map(|entry| entry.connector).collect();
                    for handle in handles {
                        runtime.disconnect_connector(state, handle);
                    }
                }
            }
            UdevEvent::Added { .. } => {}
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
                        for entry in &mut runtime.outputs {
                            entry.frame_in_flight = false;
                        }
                        runtime.session_active = true;
                        runtime.rescan_connectors(state);
                        tracing::info!("TTY session activated");
                    }
                    Err(error) => tracing::error!(?error, "failed to reactivate DRM output"),
                }
            }
        },
    )?;

    let initial_refresh = runtime
        .borrow()
        .outputs
        .iter()
        .map(|entry| output_frame_interval(&entry.output))
        .min()
        .unwrap_or(Duration::from_millis(16));
    event_loop.handle().insert_source(
        Timer::from_duration(initial_refresh),
        move |_, _, state| {
            let next_refresh = {
                let mut runtime = runtime.borrow_mut();
                if runtime.session_active {
                    let fallback_color = runtime.fallback_color;
                    let TtyRuntime {
                        outputs, renderer, ..
                    } = &mut *runtime;
                    for entry in outputs.iter_mut() {
                        if !entry.frame_in_flight {
                            let (outcome, queued) = render_output_frame(
                                state,
                                renderer,
                                &mut entry.drm_output,
                                &entry.output,
                                fallback_color,
                            );
                            entry.frame_in_flight = queued;
                            post_repaint(outcome, || {
                                send_frame_callbacks(
                                    state,
                                    &entry.output,
                                    Some(Duration::from_secs(1)),
                                );
                            });
                        }
                    }
                }
                runtime
                    .outputs
                    .iter()
                    .map(|entry| output_frame_interval(&entry.output))
                    .min()
                    .unwrap_or(Duration::from_millis(16))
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

fn render_output_frame(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    drm_output: &mut TtyDrmOutput,
    output: &Output,
    fallback_color: [f32; 4],
) -> (RepaintOutcome, bool) {
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let render_spaces = fullscreen_space
        .as_ref()
        .map_or_else(|| vec![&state.space], |space| vec![space]);
    let clear_color = frame_clear_color(fullscreen_space.is_some(), fallback_color);
    let Some(output_geometry) = state.space.output_geometry(output) else {
        tracing::warn!(output = %output.name(), "DRM output is not mapped in the compositor space");
        return (RepaintOutcome::Failed, false);
    };
    let mut elements = Vec::new();
    if let Some(pointer) = state.seat.get_pointer() {
        let pointer_loc = pointer.current_location();
        let margin = 128.0;
        let near_output = pointer_loc.x >= output_geometry.loc.x as f64 - margin
            && pointer_loc.x <= (output_geometry.loc.x + output_geometry.size.w) as f64 + margin
            && pointer_loc.y >= output_geometry.loc.y as f64 - margin
            && pointer_loc.y <= (output_geometry.loc.y + output_geometry.size.h) as f64 + margin;
        if near_output {
            match render_cursor_elements(
                renderer,
                &state.cursor_status,
                pointer_loc - output_geometry.loc.to_f64(),
                output.current_scale().fractional_scale(),
                &state.cursor_buffer,
            ) {
                Ok(cursor_elements) => {
                    elements.extend(cursor_elements.into_iter().map(TtyRenderElement::from))
                }
                Err(error) => tracing::warn!(?error, "failed to render cursor"),
            }
        }
    }

    match space_render_elements::<_, Window, _>(renderer, render_spaces, output, 1.0) {
        Ok(space_elements) => elements.extend(space_elements.into_iter().map(TtyRenderElement::from)),
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to collect output render elements");
            return (RepaintOutcome::Failed, false);
        }
    };

    // Decorations go last, i.e. behind every window and panel: a frame belongs to its
    // own window's stacking slot and must not float above windows stacked on top of it.
    if fullscreen_space.is_none() {
        elements.extend(
            decoration_elements(state, output)
                .into_iter()
                .map(TtyRenderElement::from),
        );
    }

    match drm_output.render_frame(renderer, &elements, clear_color, FrameFlags::DEFAULT) {
        Ok(result) if !result.is_empty => match drm_output.queue_frame(()) {
            Ok(()) => (RepaintOutcome::Submitted, true),
            Err(error) => {
                tracing::warn!(?error, output = %output.name(), "failed to queue DRM frame");
                (RepaintOutcome::Failed, false)
            }
        },
        Ok(_) => (RepaintOutcome::NoDamage, false),
        Err(error) => {
            tracing::warn!(?error, output = %output.name(), "failed to render DRM frame");
            (RepaintOutcome::Failed, false)
        }
    }
}
