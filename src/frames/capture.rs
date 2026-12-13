use smithay::{
    backend::{
        allocator::{Format, Fourcc, Modifier},
        drm::DrmNode,
        renderer::{
            Bind, ExportMem, Frame as _, Offscreen, Renderer,
            gles::{GlesRenderer, GlesTexture},
            utils::draw_render_elements,
        },
    },
    desktop::Window,
    output::{Output, WeakOutput},
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm, wl_surface::WlSurface},
    utils::{Buffer as BufferCoords, IsAlive, Physical, Rectangle, Size, Transform},
    wayland::{
        compositor::with_states,
        foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelWeakHandle},
        image_capture_source::{
            ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler,
            OutputCaptureSourceState, ToplevelCaptureSourceHandler, ToplevelCaptureSourceState,
        },
        dmabuf::get_dmabuf,
        image_copy_capture::{
            BufferConstraints, CaptureFailureReason, DmabufConstraints, Frame, ImageCopyCaptureHandler,
            ImageCopyCaptureState, Session, SessionRef,
        },
        shm::with_buffer_contents_mut,
    },
};

use crate::{
    compositor::Lucompositor,
    frames::{
        cursor::render_cursor_elements,
        frame_clear_color,
        scene::{SceneElement, scene_elements, window_capture_parts},
    },
};

enum CaptureTarget {
    Output(Output),
    Window(WlSurface, SessionRef),
}

pub(crate) struct PendingCapture {
    target: CaptureTarget,
    draw_cursor: bool,
    frame: Frame,
}

#[derive(Default)]
struct ContentGeneration(std::cell::Cell<u64>);

#[derive(Default)]
struct ServedGeneration(std::cell::Cell<Option<u64>>);

fn content_generation(surface: &WlSurface) -> u64 {
    with_states(surface, |states| {
        states
            .data_map
            .get::<ContentGeneration>()
            .map_or(0, |generation| generation.0.get())
    })
}

pub fn has_new_content(served: Option<u64>, current: u64) -> bool {
    served != Some(current)
}

#[derive(Default)]
pub(crate) struct CaptureState {
    sessions: Vec<Session>,
    pending: Vec<PendingCapture>,
    gpu_buffers: Option<DmabufConstraints>,
}

const GPU_CAPTURE_FORMATS: [Fourcc; 4] = [Fourcc::Xrgb8888, Fourcc::Argb8888, Fourcc::Xbgr8888, Fourcc::Abgr8888];

pub fn gpu_capture_formats(render_formats: impl IntoIterator<Item = Format>) -> Vec<(Fourcc, Vec<Modifier>)> {
    let render_formats: Vec<Format> = render_formats.into_iter().collect();
    GPU_CAPTURE_FORMATS
        .iter()
        .filter_map(|code| {
            let modifiers: Vec<Modifier> = render_formats
                .iter()
                .filter(|format| format.code == *code)
                .map(|format| format.modifier)
                .collect();
            (!modifiers.is_empty()).then(|| (*code, modifiers))
        })
        .collect()
}

pub fn copy_rgba_into_shm(
    rgba: &[u8],
    width: usize,
    height: usize,
    destination: &mut [u8],
    stride: usize,
) -> bool {
    let row_bytes = width * 4;
    if rgba.len() < row_bytes * height || stride < row_bytes || destination.len() < stride * height {
        return false;
    }
    for row in 0..height {
        let source = &rgba[row * row_bytes..(row + 1) * row_bytes];
        let target = &mut destination[row * stride..row * stride + row_bytes];
        for (from, to) in source.chunks_exact(4).zip(target.chunks_exact_mut(4)) {
            to.copy_from_slice(&[from[2], from[1], from[0], from[3]]);
        }
    }
    true
}

fn output_constraints(output: &Output, dma: Option<DmabufConstraints>) -> Option<BufferConstraints> {
    let mode = output.current_mode()?;
    Some(BufferConstraints {
        size: Size::<i32, BufferCoords>::from((mode.size.w, mode.size.h)),
        shm: vec![wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888],
        dma,
    })
}

fn source_output(source: &ImageCaptureSource) -> Option<Output> {
    source.user_data().get::<WeakOutput>()?.upgrade()
}

fn source_toplevel(source: &ImageCaptureSource) -> Option<ForeignToplevelHandle> {
    source.user_data().get::<ForeignToplevelWeakHandle>()?.upgrade()
}

fn window_constraints(size: Size<i32, Physical>, dma: Option<DmabufConstraints>) -> BufferConstraints {
    BufferConstraints {
        size: Size::<i32, BufferCoords>::from((size.w.max(1), size.h.max(1))),
        shm: vec![wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888],
        dma,
    }
}

impl ImageCaptureSourceHandler for Lucompositor {}

impl ToplevelCaptureSourceHandler for Lucompositor {
    fn toplevel_capture_source_state(&mut self) -> &mut ToplevelCaptureSourceState {
        &mut self.toplevel_capture_source_state
    }

    fn toplevel_source_created(&mut self, source: ImageCaptureSource, toplevel: ForeignToplevelHandle) {
        source.user_data().insert_if_missing_threadsafe(|| toplevel.downgrade());
    }
}

impl OutputCaptureSourceHandler for Lucompositor {
    fn output_capture_source_state(&mut self) -> &mut OutputCaptureSourceState {
        &mut self.output_capture_source_state
    }

    fn output_source_created(&mut self, source: ImageCaptureSource, output: &Output) {
        source.user_data().insert_if_missing(|| output.downgrade());
    }
}

impl ImageCopyCaptureHandler for Lucompositor {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.image_copy_capture_state
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        if let Some(output) = source_output(source) {
            return output_constraints(&output, self.capture.gpu_buffers.clone());
        }
        let surface = self.toplevel_list.surface_of(&source_toplevel(source)?)?;
        let (_, scale) = self.capturable_window(&surface)?;
        Some(window_constraints(
            self.window_capture_size(&surface, scale)?,
            self.capture.gpu_buffers.clone(),
        ))
    }

    fn new_session(&mut self, session: Session) {
        self.capture.sessions.retain(|existing| existing.alive());
        self.capture.sessions.push(session);
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let source = session.source();
        let target = if let Some(output) = source_output(&source) {
            CaptureTarget::Output(output)
        } else if let Some(surface) = source_toplevel(&source).and_then(|toplevel| self.toplevel_list.surface_of(&toplevel)) {
            CaptureTarget::Window(surface, session.clone())
        } else {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        };
        let wake = matches!(target, CaptureTarget::Window(..));
        self.capture.pending.push(PendingCapture {
            target,
            draw_cursor: session.draw_cursor(),
            frame,
        });
        if wake && let Some(ping) = self.redraw_ping.as_ref() {
            ping.ping();
        }
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        self.capture.sessions.retain(|existing| existing.as_ref() != session);
    }
}

impl Lucompositor {
    fn capturable_window(&self, surface: &WlSurface) -> Option<(Window, f64)> {
        let window = self
            .window_for_any_surface(surface)
            .or_else(|| self.fullscreen_windows.get(surface).map(|fullscreen| fullscreen.window.clone()))?;
        Some((window, self.preferred_scale_for_surface(surface)))
    }

    fn window_capture_size(&self, surface: &WlSurface, scale: f64) -> Option<Size<i32, Physical>> {
        let (window, _) = self.capturable_window(surface)?;
        Some(window.geometry().size.to_physical_precise_round(scale))
    }

    pub(crate) fn note_window_content(&mut self, root: &WlSurface) {
        with_states(root, |states| {
            let generation = states.data_map.get_or_insert(ContentGeneration::default);
            generation.0.set(generation.0.get().wrapping_add(1));
        });
        let waiting = self
            .capture
            .pending
            .iter()
            .any(|capture| matches!(&capture.target, CaptureTarget::Window(surface, _) if surface == root));
        if waiting && let Some(ping) = self.redraw_ping.as_ref() {
            ping.ping();
        }
    }

    pub(crate) fn offer_gpu_capture(&mut self, node: DrmNode, render_formats: impl IntoIterator<Item = Format>) {
        let formats = gpu_capture_formats(render_formats);
        if formats.is_empty() {
            tracing::info!("the GPU cannot render into shareable buffers; screen capture copies through memory");
            self.capture.gpu_buffers = None;
            return;
        }
        tracing::info!(formats = formats.len(), "screen capture can stay on the GPU");
        self.capture.gpu_buffers = Some(DmabufConstraints { node, formats });
    }

    pub(crate) fn resize_capture_sessions(&mut self, output: &Output) {
        let Some(constraints) = output_constraints(output, self.capture.gpu_buffers.clone()) else {
            return;
        };
        for session in &self.capture.sessions {
            if source_output(&session.source()).as_ref() == Some(output) {
                session.update_constraints(constraints.clone());
            }
        }
    }
}

pub fn capture_pending_frames(state: &mut Lucompositor, renderer: &mut GlesRenderer, output: &Output) {
    if state.capture.pending.is_empty() {
        return;
    }
    let mut waiting = Vec::new();
    for capture in std::mem::take(&mut state.capture.pending) {
        let PendingCapture {
            target,
            draw_cursor,
            frame,
        } = capture;
        match target {
            CaptureTarget::Output(target) if &target == output => {
                match render_capture(state, renderer, output, draw_cursor, &frame.buffer()) {
                    Ok(()) => frame.success(Transform::Normal, None, state.start_time.elapsed()),
                    Err(reason) => {
                        tracing::debug!(%reason, output = %output.name(), "screen capture failed");
                        frame.fail(CaptureFailureReason::Unknown);
                    }
                }
            }
            CaptureTarget::Output(target) => waiting.push(PendingCapture {
                target: CaptureTarget::Output(target),
                draw_cursor,
                frame,
            }),
            CaptureTarget::Window(surface, session) => {
                if let Some(frame) = capture_window(state, renderer, &surface, &session, frame) {
                    waiting.push(PendingCapture {
                        target: CaptureTarget::Window(surface, session),
                        draw_cursor,
                        frame,
                    });
                }
            }
        }
    }
    state.capture.pending.extend(waiting);
}

fn capture_window(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    surface: &WlSurface,
    session: &SessionRef,
    frame: Frame,
) -> Option<Frame> {
    let Some((window, scale)) = state.capturable_window(surface) else {
        frame.fail(CaptureFailureReason::Stopped);
        return None;
    };
    let served = session.user_data().get_or_insert(ServedGeneration::default);
    let current = content_generation(surface);
    if !has_new_content(served.0.get(), current) {
        return Some(frame);
    }
    let size = window.geometry().size.to_physical_precise_round(scale);
    let constraints = window_constraints(size, state.capture.gpu_buffers.clone());
    if session.current_constraints().map(|current| current.size) != Some(constraints.size) {
        session.update_constraints(constraints);
        frame.fail(CaptureFailureReason::BufferConstraints);
        return None;
    }
    let elements: Vec<SceneElement> = window_capture_parts(&window, renderer, scale)
        .into_iter()
        .map(SceneElement::Window)
        .collect();
    let size = Size::<i32, Physical>::from((size.w.max(1), size.h.max(1)));
    match draw_into_buffer(renderer, size, scale, [0.0, 0.0, 0.0, 0.0], &elements, &frame.buffer()) {
        Ok(()) => {
            served.0.set(Some(current));
            frame.success(Transform::Normal, None, state.start_time.elapsed());
        }
        Err(reason) => {
            tracing::debug!(%reason, "window capture failed");
            frame.fail(CaptureFailureReason::Unknown);
        }
    }
    None
}

fn render_capture(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
    draw_cursor: bool,
    buffer: &WlBuffer,
) -> Result<(), String> {
    let mode = output.current_mode().ok_or("output has no mode")?;
    let size: Size<i32, Physical> = mode.size;
    let output_geometry = state
        .space
        .output_geometry(output)
        .ok_or("output is not mapped")?;
    let scale = output.current_scale().fractional_scale();
    let fullscreen_space = state.fullscreen_space_for_output(output);
    let clear_color = frame_clear_color(fullscreen_space.is_some(), state.settings.fallback_color());

    let mut elements: Vec<SceneElement> = Vec::new();
    if draw_cursor && let Some(pointer) = state.seat.get_pointer() {
        let cursor = render_cursor_elements(
            renderer,
            &mut state.cursor_manager,
            &state.cursor_status,
            pointer.current_location() - output_geometry.loc.to_f64(),
            scale,
        )
        .map_err(|error| format!("{error:?}"))?;
        elements.extend(cursor.into_iter().map(SceneElement::from));
    }
    elements.extend(
        scene_elements(state, renderer, output, fullscreen_space.as_ref())
            .ok_or("could not collect the scene")?,
    );
    draw_into_buffer(renderer, size, scale, clear_color, &elements, buffer)
}

fn draw_into_buffer(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    scale: f64,
    clear_color: [f32; 4],
    elements: &[SceneElement],
    buffer: &WlBuffer,
) -> Result<(), String> {
    let Ok(dmabuf) = get_dmabuf(buffer) else {
        return draw_into_shm(renderer, size, scale, clear_color, elements, buffer);
    };
    let mut dmabuf = dmabuf.clone();
    let mut target = renderer.bind(&mut dmabuf).map_err(|error| format!("{error:?}"))?;
    let full = [Rectangle::from_size(size)];
    let mut frame = renderer
        .render(&mut target, size, Transform::Normal)
        .map_err(|error| format!("{error:?}"))?;
    frame.clear(clear_color.into(), &full).map_err(|error| format!("{error:?}"))?;
    draw_render_elements::<GlesRenderer, _, _>(&mut frame, scale, elements, &full).map_err(|error| format!("{error:?}"))?;
    let sync = frame.finish().map_err(|error| format!("{error:?}"))?;
    let _ = sync.wait();
    Ok(())
}

fn draw_into_shm(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    scale: f64,
    clear_color: [f32; 4],
    elements: &[SceneElement],
    buffer: &WlBuffer,
) -> Result<(), String> {
    let buffer_size = Size::<i32, BufferCoords>::from((size.w, size.h));
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, buffer_size)
        .map_err(|error| format!("{error:?}"))?;
    let rgba = {
        let mut target = renderer.bind(&mut texture).map_err(|error| format!("{error:?}"))?;
        {
            let full = [Rectangle::from_size(size)];
            let mut frame = renderer
                .render(&mut target, size, Transform::Normal)
                .map_err(|error| format!("{error:?}"))?;
            frame.clear(clear_color.into(), &full).map_err(|error| format!("{error:?}"))?;
            draw_render_elements::<GlesRenderer, _, _>(&mut frame, scale, elements, &full)
                .map_err(|error| format!("{error:?}"))?;
            let sync = frame.finish().map_err(|error| format!("{error:?}"))?;
            let _ = sync.wait();
        }
        let mapping = renderer
            .copy_framebuffer(&target, Rectangle::from_size(buffer_size), Fourcc::Abgr8888)
            .map_err(|error| format!("{error:?}"))?;
        renderer
            .map_texture(&mapping)
            .map_err(|error| format!("{error:?}"))?
            .to_vec()
    };

    let width = size.w as usize;
    let height = size.h as usize;
    with_buffer_contents_mut(buffer, |pool, pool_len, data| {
        if data.width != size.w
            || data.height != size.h
            || !matches!(data.format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888)
        {
            return Err("buffer does not match the capture constraints".to_string());
        }
        let offset = usize::try_from(data.offset).map_err(|_| "negative buffer offset")?;
        let stride = usize::try_from(data.stride).map_err(|_| "negative buffer stride")?;
        let end = offset
            .checked_add(stride.checked_mul(height).ok_or("buffer too large")?)
            .ok_or("buffer too large")?;
        if end > pool_len {
            return Err("buffer extends past its pool".to_string());
        }
        let destination = unsafe { std::slice::from_raw_parts_mut(pool.add(offset), end - offset) };
        copy_rgba_into_shm(&rgba, width, height, destination, stride)
            .then_some(())
            .ok_or_else(|| "buffer is too small".to_string())
    })
    .map_err(|error| format!("{error:?}"))?
}

#[cfg(test)]
#[path = "../../tests/capture.rs"]
mod tests;
