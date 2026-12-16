use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use std::{
    cell::RefCell,
    error::Error,
    io,
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::gles::GlesRenderer,
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, primary_gpu},
    },
    output::{Mode as WlMode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        drm::{
            ClientCapability, Device as _,
            control::{Device as ControlDevice, ModeTypeFlags, connector, crtc},
        },
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::DeviceFd,
};

use crate::{
    compositor::Lucompositor,
    frames::{RepaintOutcome, post_repaint, send_frame_callbacks},
};

type TtyAllocator = GbmAllocator<DrmDeviceFd>;
type TtyExporter = GbmFramebufferExporter<DrmDeviceFd>;
type TtyOutputManager =
    DrmOutputManager<TtyAllocator, TtyExporter, Option<smithay::desktop::utils::OutputPresentationFeedback>, DrmDeviceFd>;
type TtyDrmOutput =
    DrmOutput<TtyAllocator, TtyExporter, Option<smithay::desktop::utils::OutputPresentationFeedback>, DrmDeviceFd>;

struct TtyOutput {
    connector: connector::Handle,
    crtc: crtc::Handle,
    output: Output,
    output_global: Option<GlobalId>,
    drm_output: TtyDrmOutput,
    frame_in_flight: bool,
    repaint_generation: u64,
    powered_off: bool,
    disabled: bool,
    dmabuf_feedback: Option<OutputDmabufFeedback>,
    failing_since: Option<Instant>,
    content_type: Option<content_type::ContentTypeProperty>,
    content_type_sent: Option<u64>,
    drawn_fallback_color: Option<[f32; 4]>,
    render_times: std::collections::VecDeque<Duration>,
    deferred: bool,
    deferred_target: Option<Duration>,
    expected_vblank: Option<Duration>,
}

impl TtyOutput {
    fn note_failure(&mut self) -> bool {
        let now = Instant::now();
        let since = *self.failing_since.get_or_insert(now);
        crate::compositor::safe_mode::gpu_stuck(Some(since), now)
    }
}

pub(super) struct OutputDmabufFeedback {
    pub render: smithay::wayland::dmabuf::DmabufFeedback,
    pub scanout: smithay::wayland::dmabuf::DmabufFeedback,
}

fn output_dmabuf_feedback(
    drm_node: DrmNode,
    renderer: &GlesRenderer,
    drm_output: &mut TtyDrmOutput,
) -> Option<OutputDmabufFeedback> {
    use smithay::{
        backend::renderer::ImportDma,
        reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags,
        wayland::dmabuf::DmabufFeedbackBuilder,
    };
    let render_node = drm_node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(drm_node);
    let render_formats = renderer.dmabuf_formats();
    let planes = drm_output.with_compositor(|compositor| compositor.surface().planes().clone());
    let scanout_formats: Vec<_> = planes
        .primary
        .iter()
        .chain(planes.overlay.iter())
        .flat_map(|plane| plane.formats.iter().copied())
        .filter(|format| render_formats.contains(format))
        .collect();
    let builder = DmabufFeedbackBuilder::new(render_node.dev_id(), render_formats.iter().copied());
    let render = builder.clone().build().ok()?;
    let scanout = builder
        .add_preference_tranche(drm_node.dev_id(), TrancheFlags::Scanout, scanout_formats, 3..=6)
        .build()
        .ok()?;
    Some(OutputDmabufFeedback { render, scanout })
}

const OUTPUT_GLOBAL_GRACE: Duration = Duration::from_secs(5);
const VBLANK_WATCHDOG: Duration = Duration::from_secs(1);

struct TtyRuntime {
    _session: LibSeatSession,
    drm_node: DrmNode,
    scanner: DrmScanner,
    output_manager: TtyOutputManager,
    outputs: Vec<TtyOutput>,
    renderer: GlesRenderer,
    session_active: bool,
    gpu_marker: Option<std::path::PathBuf>,
    last_rebuild: Option<Instant>,
}

impl TtyRuntime {
    fn set_output_power(&mut self, state: &mut Lucompositor, output: &Output, on: bool) -> bool {
        let Some(entry) = self.outputs.iter_mut().find(|entry| entry.output == *output) else {
            return false;
        };
        if on {
            entry.disabled = false;
            entry.powered_off = false;
            entry.output_global = Some(entry.output.create_global::<Lucompositor>(&state.display_handle));
        } else {
            if let Err(error) = entry.drm_output.with_compositor(|compositor| compositor.clear()) {
                tracing::warn!(?error, output = %output.name(), "failed to turn the monitor off");
                return false;
            }
            entry.disabled = true;
            entry.frame_in_flight = false;
            entry.repaint_generation += 1;
            if let Some(global) = entry.output_global.take() {
                retire_global(state, global);
            }
        }
        true
    }

    fn set_output_gamma(
        &mut self,
        output: &Output,
        request: &crate::core::color::GammaRequest,
    ) -> crate::compositor::color::GammaOutcome {
        use crate::compositor::color::GammaOutcome;
        let Some(entry) = self.outputs.iter().find(|entry| entry.output == *output) else {
            return GammaOutcome::Failed;
        };
        if !self.session_active {
            return GammaOutcome::Failed;
        }
        let manager = self.output_manager.lock();
        let device = manager.device();
        let size = match device.get_crtc(entry.crtc) {
            Ok(info) => info.gamma_length() as usize,
            Err(error) => {
                tracing::debug!(?error, output = %output.name(), "cannot read the monitor's gamma table size");
                return GammaOutcome::Failed;
            }
        };
        if size < 2 {
            return GammaOutcome::Unsupported;
        }
        let [red, green, blue] = request.ramp(size);
        match device.set_gamma(entry.crtc, &red, &green, &blue) {
            Ok(()) => GammaOutcome::Applied,
            Err(error) => {
                tracing::debug!(?error, output = %output.name(), "the GPU refused the gamma table");
                GammaOutcome::Failed
            }
        }
    }

    fn set_output_mode(&mut self, output: &Output, mode: WlMode) -> bool {
        let TtyRuntime {
            outputs,
            renderer,
            output_manager,
            ..
        } = self;
        let Some(entry) = outputs.iter_mut().find(|entry| entry.output == *output) else {
            return false;
        };
        let drm_mode = match output_manager.lock().device().get_connector(entry.connector, false) {
            Ok(info) => info.modes().iter().copied().find(|candidate| WlMode::from(*candidate) == mode),
            Err(error) => {
                tracing::warn!(?error, output = %output.name(), "cannot read the monitor's modes");
                None
            }
        };
        let Some(drm_mode) = drm_mode else {
            return false;
        };
        match entry
            .drm_output
            .use_mode::<_, TtyRenderElement>(drm_mode, renderer, &DrmOutputRenderElements::default())
        {
            Ok(()) => {
                entry.output.change_current_state(Some(mode), None, None, None);
                entry.dmabuf_feedback = None;
                tracing::info!(output = %output.name(), width = mode.size.w, height = mode.size.h, refresh_mhz = mode.refresh, "switched the monitor's mode");
                true
            }
            Err(error) => {
                tracing::warn!(?error, output = %output.name(), "the monitor refused the new mode");
                false
            }
        }
    }

    fn rebuild_renderer(&mut self, state: &mut Lucompositor) -> Result<(), Box<dyn Error>> {
        let display = self.renderer.egl_context().display().clone();
        let context = EGLContext::new_with_priority(&display, ContextPriority::RealTime)?;
        let renderer = unsafe { GlesRenderer::new(context)? };
        state.renderer_context = Some(smithay::backend::renderer::Renderer::context_id(&renderer));
        drop(std::mem::replace(&mut self.renderer, renderer));
        state.forget_renderer_textures();
        state.debug_gpu_hang = false;
        for entry in &mut self.outputs {
            entry.failing_since = None;
            entry.frame_in_flight = false;
            entry.dmabuf_feedback = None;
            entry.drm_output.with_compositor(|compositor| compositor.reset_buffers());
        }
        Ok(())
    }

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
        let preferred_wl_mode = WlMode::from(preferred_mode);
        let output_name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
        let monitor = monitor_info(self.output_manager.lock().device(), connector.handle());
        let output = Output::new(
            output_name.clone(),
            PhysicalProperties {
                size: (physical_width as i32, physical_height as i32).into(),
                subpixel: connector.subpixel().into(),
                make: monitor.make.unwrap_or_else(|| "Unknown".into()),
                model: monitor.model.unwrap_or_else(|| "Unknown".into()),
                serial_number: monitor.serial.unwrap_or_else(|| "Unknown".into()),
            },
        );
        for mode in modes {
            output.add_mode(WlMode::from(*mode));
        }
        output.set_preferred(preferred_wl_mode);
        let saved = state
            .monitor_setups
            .get(&crate::core::monitors::output_key(&output))
            .copied()
            .unwrap_or_default();
        let drm_mode = saved
            .mode
            .and_then(|mode| modes.iter().copied().find(|candidate| WlMode::from(*candidate) == mode))
            .unwrap_or(preferred_mode);
        let disabled = saved.enabled == Some(false) && state.space.outputs().next().is_some();
        let wl_mode = WlMode::from(drm_mode);
        let scale_settings = state.settings.output_scale_settings();
        let scale = match saved.scale {
            Some(scale) => {
                state.output_scale_overrides.insert(output.name(), scale);
                scale_settings.with_requested_scale(scale).smithay_scale()
            }
            None => scale_settings.smithay_scale(),
        };
        output.change_current_state(Some(wl_mode), saved.transform, Some(scale), None);

        let content_type = content_type::ContentTypeProperty::find(self.output_manager.lock().device(), connector.handle());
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

        let output_global = if disabled {
            if let Err(error) = drm_output.with_compositor(|compositor| compositor.clear()) {
                tracing::warn!(?error, output = %output_name, "failed to keep the monitor off");
            }
            state.disabled_outputs.push(output.clone());
            state.output_configuration_changed();
            None
        } else {
            let global = output.create_global::<Lucompositor>(&state.display_handle);
            state.attach_output(&output);
            Some(global)
        };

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
            output_global,
            drm_output,
            frame_in_flight: false,
            repaint_generation: 0,
            powered_off: false,
            disabled,
            dmabuf_feedback: None,
            failing_since: None,
            content_type,
            content_type_sent: None,
            drawn_fallback_color: None,
            render_times: std::collections::VecDeque::new(),
            deferred: false,
            deferred_target: None,
            expected_vblank: None,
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
            retire_global(state, global);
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
    enable_virtual_cursor_plane(&drm_fd);
    let (drm_device, drm_notifier) = DrmDevice::new(drm_fd.clone(), true)?;
    if smithay::wayland::drm_syncobj::supports_syncobj_eventfd(&drm_fd) {
        state.syncobj_state = Some(smithay::wayland::drm_syncobj::DrmSyncobjState::new::<Lucompositor>(
            &state.display_handle,
            drm_fd.clone(),
        ));
        tracing::info!("explicit sync (linux-drm-syncobj-v1) is available");
    } else {
        tracing::info!("the GPU driver cannot do explicit sync; apps use implicit sync");
    }
    let gpu_marker = crate::compositor::safe_mode::mark_gpu_starting();
    if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some() {
        tracing::warn!("drawing without the GPU: Mesa's software renderer (llvmpipe) is in use");
    } else if std::env::var_os("LUNOX_DEBUG_GPU_CRASH").is_some() {
        tracing::error!("LUNOX_DEBUG_GPU_CRASH: aborting while the GPU is being set up");
        std::process::abort();
    }
    let gbm = GbmDevice::new(drm_fd.clone())?;
    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let egl_context = EGLContext::new_with_priority(&egl_display, ContextPriority::RealTime)?;
    let renderer = unsafe { GlesRenderer::new(egl_context)? };
    state.renderer_context = Some(smithay::backend::renderer::Renderer::context_id(&renderer));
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
        session_active: true,
        gpu_marker,
        last_rebuild: None,
    }));
    runtime.borrow_mut().rescan_connectors(state);
    if runtime.borrow().outputs.is_empty() {
        return Err("no connected desktop display was found".into());
    }

    let render_drm_node = drm_node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(drm_node);
    let render_node = render_drm_node.dev_id();
    let capture_formats: Vec<_> = runtime
        .borrow()
        .renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .copied()
        .collect();
    state.offer_gpu_capture(render_drm_node, capture_formats);
    let client_formats: Vec<_> = smithay::backend::renderer::ImportDma::dmabuf_formats(&runtime.borrow().renderer)
        .into_iter()
        .collect();
    let import_runtime = Rc::downgrade(&runtime);
    state.share_gpu_buffers(
        Some(render_node),
        client_formats,
        Some(Box::new(move |dmabuf| {
            let Some(runtime) = import_runtime.upgrade() else {
                return false;
            };
            let Ok(mut runtime) = runtime.try_borrow_mut() else {
                return true;
            };
            smithay::backend::renderer::ImportDma::import_dmabuf(&mut runtime.renderer, dmabuf, None).is_ok()
        })),
    );

    let drm_runtime = runtime.clone();
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, metadata, state| {
            match event {
                DrmEvent::VBlank(crtc) => {
                    let presented_at = match metadata.as_ref().map(|metadata| metadata.time) {
                        Some(smithay::backend::drm::DrmEventTime::Monotonic(time)) => time,
                        _ => Duration::from(state.monotonic_clock.now()),
                    };
                    let sequence = metadata.as_ref().map_or(0, |metadata| u64::from(metadata.sequence));
                    let finished = {
                        let mut runtime = drm_runtime.borrow_mut();
                        if let Some(marker) = runtime.gpu_marker.take() {
                            let _ = std::fs::remove_file(&marker);
                            tracing::info!("the first frame reached the screen; the renderer works");
                        }
                        runtime
                            .outputs
                            .iter_mut()
                            .find(|entry| entry.crtc == crtc || entry.drm_output.crtc() == crtc)
                            .map(|entry| {
                                entry.frame_in_flight = false;
                                entry.failing_since = None;
                                let refresh = output_frame_interval(&entry.output);
                                if let Some(expected) = entry.expected_vblank.take()
                                    && frame_clock::missed_vblank(expected, presented_at, refresh)
                                {
                                    tracing::debug!(output = %entry.output.name(), "a frame missed its vblank; drawing earlier for a while");
                                    frame_clock::record_render_time(&mut entry.render_times, refresh);
                                }
                                match entry.drm_output.frame_submitted() {
                                    Ok(Some(Some(mut feedback))) => feedback.presented(
                                        smithay::utils::Time::<smithay::utils::Monotonic>::from(presented_at),
                                        smithay::wayland::presentation::Refresh::Fixed(refresh),
                                        sequence,
                                        smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync
                                            | smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::HwClock
                                            | smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::HwCompletion,
                                    ),
                                    Ok(_) => {}
                                    Err(error) => tracing::warn!(
                                        ?error,
                                        output = %entry.output.name(),
                                        "failed to complete DRM frame"
                                    ),
                                }
                                (entry.crtc, entry.output.clone(), refresh)
                            })
                    };
                    if let Some((crtc, output, refresh)) = finished {
                        crate::frames::release_frame_barriers(state, &output, presented_at + refresh);
                        let now = Duration::from(state.monotonic_clock.now());
                        let frame_timing = frame_clock::frame_timing_enabled(std::env::var("LUNOX_FRAME_TIMING").ok().as_deref());
                        let deferral = drm_runtime
                            .borrow_mut()
                            .outputs
                            .iter_mut()
                            .find(|entry| entry.crtc == crtc)
                            .filter(|_| frame_timing)
                            .and_then(|entry| {
                                let budget = frame_clock::render_budget(&entry.render_times, refresh);
                                let delay = frame_clock::render_delay(now, presented_at, refresh, budget);
                                (delay >= frame_clock::MIN_DEFERRAL).then(|| {
                                    entry.deferred = true;
                                    entry.deferred_target = Some(presented_at + refresh);
                                    (delay, entry.repaint_generation)
                                })
                            });
                        let handle = state.handle.clone();
                        match deferral {
                            Some((delay, generation)) if schedule_render(&handle, &drm_runtime, crtc, delay, generation) => {}
                            _ => {
                                if let Some(entry) = drm_runtime.borrow_mut().outputs.iter_mut().find(|entry| entry.crtc == crtc) {
                                    entry.deferred = false;
                                }
                                render_crtc(&drm_runtime, state, crtc, None);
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
            UdevEvent::Changed { device_id } | UdevEvent::Added { device_id, .. } => {
                let matches = {
                    let mut runtime = udev_runtime.borrow_mut();
                    let matches = DrmNode::from_dev_id(device_id).ok() == Some(runtime.drm_node);
                    if matches {
                        runtime.rescan_connectors(state);
                    }
                    matches
                };
                if matches {
                    render_all(&udev_runtime, state);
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
                state.stop_media_key_repeat(None);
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
                        {
                            let mut runtime = session_runtime.borrow_mut();
                            for entry in &mut runtime.outputs {
                                entry.frame_in_flight = false;
                                entry.deferred = false;
                            }
                            runtime.session_active = true;
                            runtime.rescan_connectors(state);
                        }
                        render_all(&session_runtime, state);
                        state.reapply_gamma();
                        tracing::info!("TTY session activated");
                    }
                    Err(error) => tracing::error!(?error, "failed to reactivate DRM output"),
                }
            }
        },
    )?;

    let (redraw_ping, redraw_requests) = smithay::reexports::calloop::ping::make_ping()?;
    let redraw_runtime = runtime.clone();
    event_loop
        .handle()
        .insert_source(redraw_requests, move |_, _, state| render_all(&redraw_runtime, state))?;
    state.redraw_ping = Some(redraw_ping);
    let hook_runtime = runtime.clone();
    state.redraw_hook = Some(Box::new(move |state| render_all(&hook_runtime, state)));
    let power_runtime = Rc::downgrade(&runtime);
    state.output_power_setter = Some(Box::new(move |state, output, on| {
        power_runtime
            .upgrade()
            .is_some_and(|runtime| runtime.borrow_mut().set_output_power(state, output, on))
    }));
    let gamma_runtime = Rc::downgrade(&runtime);
    state.output_gamma_setter = Some(Box::new(move |output, request| {
        gamma_runtime.upgrade().map_or(crate::compositor::color::GammaOutcome::Failed, |runtime| {
            runtime.borrow_mut().set_output_gamma(output, request)
        })
    }));
    let mode_runtime = Rc::downgrade(&runtime);
    state.output_mode_setter = Some(Box::new(move |_, output, mode| {
        mode_runtime
            .upgrade()
            .is_some_and(|runtime| runtime.borrow_mut().set_output_mode(output, mode))
    }));
    render_all(&runtime, state);

    tracing::info!("DRM output initialized; compositor owns the active TTY");
    Ok(())
}

fn monitor_info(
    device: &impl ControlDevice,
    connector: connector::Handle,
) -> crate::backends::edid::MonitorInfo {
    let Ok(properties) = device.get_properties(connector) else {
        return Default::default();
    };
    let (handles, values) = properties.as_props_and_values();
    for (handle, value) in handles.iter().zip(values) {
        let Ok(property) = device.get_property(*handle) else {
            continue;
        };
        if property.name().to_bytes() != b"EDID" || *value == 0 {
            continue;
        }
        return device
            .get_property_blob(*value)
            .ok()
            .and_then(|blob| crate::backends::edid::parse_edid(&blob))
            .map(crate::backends::edid::with_vendor_name)
            .unwrap_or_default();
    }
    Default::default()
}

fn enable_virtual_cursor_plane(fd: &DrmDeviceFd) {
    if std::env::var_os("SMITHAY_USE_LEGACY").is_some()
        || std::env::var("LUNOX_CURSOR_PLANE").is_ok_and(|value| value == "0")
        || fd.set_client_capability(ClientCapability::Atomic, true).is_err()
    {
        return;
    }
    match fd.set_client_capability(ClientCapability::CursorPlaneHotspot, true) {
        Ok(()) => tracing::info!("cursor plane enabled for virtual GPUs"),
        Err(error) => tracing::debug!(%error, "GPU does not take the cursor plane hotspot capability"),
    }
}

fn retire_global(state: &Lucompositor, global: GlobalId) {
    state.display_handle.disable_global::<Lucompositor>(global.clone());
    let display_handle = state.display_handle.clone();
    let mut global = Some(global);
    let removal = state.handle.insert_source(
        Timer::from_duration(OUTPUT_GLOBAL_GRACE),
        move |_, _, _| {
            if let Some(global) = global.take() {
                display_handle.remove_global::<Lucompositor>(global);
            }
            TimeoutAction::Drop
        },
    );
    if let Err(error) = removal {
        tracing::warn!(error = %error.error, "failed to schedule output global removal");
    }
}

fn render_all(runtime: &Rc<RefCell<TtyRuntime>>, state: &mut Lucompositor) {
    let crtcs: Vec<_> = runtime.borrow().outputs.iter().map(|entry| entry.crtc).collect();
    for crtc in crtcs {
        render_crtc(runtime, state, crtc, None);
    }
}

fn schedule_render(
    handle: &LoopHandle<'static, Lucompositor>,
    runtime: &Rc<RefCell<TtyRuntime>>,
    crtc: crtc::Handle,
    delay: Duration,
    generation: u64,
) -> bool {
    let runtime = runtime.clone();
    let scheduled = handle.insert_source(Timer::from_duration(delay), move |_, _, state| {
        render_crtc(&runtime, state, crtc, Some(generation));
        TimeoutAction::Drop
    });
    if let Err(error) = &scheduled {
        tracing::warn!(error = %error.error, "failed to schedule output repaint");
    }
    scheduled.is_ok()
}

fn rebuild_renderer_or_exit(runtime_cell: &Rc<RefCell<TtyRuntime>>, state: &mut Lucompositor) {
    use crate::compositor::safe_mode::{GPU_STUCK_EXIT_CODE, gpu_rebuild_allowed};
    let now = Instant::now();
    let mut runtime = runtime_cell.borrow_mut();
    let rebuilt = if gpu_rebuild_allowed(runtime.last_rebuild, now) {
        runtime.rebuild_renderer(state)
    } else {
        Err("the GPU stopped drawing again soon after the renderer was rebuilt".into())
    };
    match rebuilt {
        Ok(()) => {
            runtime.last_rebuild = Some(now);
            tracing::warn!("the GPU stopped drawing; rebuilt the renderer in place");
        }
        Err(error) => {
            tracing::error!(%error, "the GPU has not drawn a frame; exiting so the session restarts the compositor");
            std::process::exit(GPU_STUCK_EXIT_CODE);
        }
    }
}

fn render_crtc(
    runtime_cell: &Rc<RefCell<TtyRuntime>>,
    state: &mut Lucompositor,
    crtc: crtc::Handle,
    timer_generation: Option<u64>,
) {
    let mut stuck = false;
    let retry = {
        let mut runtime = runtime_cell.borrow_mut();
        if !runtime.session_active {
            return;
        }
        let fallback_color = state.settings.fallback_color();
        let TtyRuntime {
            outputs,
            renderer,
            drm_node,
            output_manager,
            ..
        } = &mut *runtime;
        let Some(entry) = outputs.iter_mut().find(|entry| entry.crtc == crtc) else {
            return;
        };
        if let Some(property) = entry.content_type.as_ref()
            && let Some(value) = property.value(content_type::hdmi_content_type(state.output_content_type(&entry.output)))
            && entry.content_type_sent != Some(value)
        {
            match property.set(output_manager.lock().device(), entry.connector, value) {
                Ok(()) => entry.content_type_sent = Some(value),
                Err(error) => tracing::debug!(%error, output = %entry.output.name(), "the monitor did not take the content type yet"),
            }
        }
        match timer_generation {
            Some(generation) => {
                entry.deferred = false;
                if generation != entry.repaint_generation {
                    entry.deferred_target = None;
                    return;
                }
            }
            None if entry.deferred => return,
            None => {}
        }
        if entry.disabled {
            return;
        }
        if state.screen_blanked {
            if !entry.powered_off {
                if let Err(error) = entry.drm_output.with_compositor(|compositor| compositor.clear()) {
                    tracing::warn!(?error, output = %entry.output.name(), "failed to turn the output off");
                }
                entry.powered_off = true;
                entry.frame_in_flight = false;
                entry.repaint_generation += 1;
            }
            return;
        }
        entry.powered_off = false;
        if entry.frame_in_flight {
            if timer_generation.is_none() {
                return;
            }
            tracing::warn!(output = %entry.output.name(), "no vblank for a second; forcing the next frame");
            stuck |= entry.note_failure();
            if let Err(error) = entry.drm_output.frame_submitted() {
                tracing::warn!(?error, output = %entry.output.name(), "failed to recover the stalled frame");
            }
            entry.frame_in_flight = false;
        }
        if entry.dmabuf_feedback.is_none() && state.dmabuf_global.is_some() {
            entry.dmabuf_feedback = output_dmabuf_feedback(*drm_node, renderer, &mut entry.drm_output);
        }
        if entry.drawn_fallback_color != Some(fallback_color) {
            entry.drm_output.with_compositor(|compositor| compositor.reset_buffers());
            entry.drawn_fallback_color = Some(fallback_color);
        }
        let render_started = Instant::now();
        let (outcome, queued) = render_output_frame(
            state,
            renderer,
            &mut entry.drm_output,
            &entry.output,
            fallback_color,
            entry.dmabuf_feedback.as_ref(),
        );
        let deferred_target = entry.deferred_target.take();
        if matches!(outcome, RepaintOutcome::Submitted) {
            frame_clock::record_render_time(&mut entry.render_times, render_started.elapsed());
            entry.expected_vblank = deferred_target;
        }
        entry.frame_in_flight = queued;
        crate::frames::capture::capture_pending_frames(state, renderer, &entry.output);
        let paced = timer_generation.is_some();
        let delay = match outcome {
            RepaintOutcome::Submitted => {
                post_repaint(outcome, || {
                    send_frame_callbacks(state, &entry.output, Some(Duration::from_secs(1)));
                });
                Some(VBLANK_WATCHDOG)
            }
            RepaintOutcome::NoDamage => {
                entry.failing_since = None;
                if paced {
                    post_repaint(outcome, || {
                        send_frame_callbacks(state, &entry.output, Some(Duration::from_secs(1)));
                    });
                    let target = Duration::from(state.monotonic_clock.now()) + output_frame_interval(&entry.output);
                    crate::frames::release_frame_barriers(state, &entry.output, target);
                }
                state
                    .wants_another_frame(&entry.output, std::time::Instant::now())
                    .then(|| output_frame_interval(&entry.output))
            }
            RepaintOutcome::Failed => {
                if state.space.output_geometry(&entry.output).is_some() {
                    stuck |= entry.note_failure();
                }
                Some(output_frame_interval(&entry.output))
            }
        };
        entry.repaint_generation += 1;
        delay.map(|delay| (delay, entry.repaint_generation))
    };
    if stuck {
        rebuild_renderer_or_exit(runtime_cell, state);
    }
    if let Some((delay, generation)) = retry {
        let handle = state.handle.clone();
        schedule_render(&handle, runtime_cell, crtc, delay, generation);
    }
    if let Err(error) = state.display_handle.flush_clients() {
        tracing::warn!(?error, "failed to flush Wayland clients");
    }
}

fn output_frame_interval(output: &Output) -> Duration {
    output
        .current_mode()
        .filter(|mode| mode.refresh > 0)
        .map(|mode| Duration::from_secs_f64(1_000.0 / mode.refresh as f64))
        .unwrap_or(Duration::from_millis(16))
}

mod content_type;
mod frame_clock;
mod render;
use render::{TtyRenderElement, render_output_frame};
