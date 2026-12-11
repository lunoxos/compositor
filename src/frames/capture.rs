use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Frame as _, Offscreen, Renderer,
            gles::{GlesRenderer, GlesTexture},
            utils::draw_render_elements,
        },
    },
    output::{Output, WeakOutput},
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm},
    utils::{Buffer as BufferCoords, IsAlive, Physical, Rectangle, Size, Transform},
    wayland::{
        image_capture_source::{
            ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler,
            OutputCaptureSourceState,
        },
        image_copy_capture::{
            BufferConstraints, CaptureFailureReason, Frame, ImageCopyCaptureHandler,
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
        scene::{SceneElement, scene_elements},
    },
};

pub(crate) struct PendingCapture {
    output: Output,
    draw_cursor: bool,
    frame: Frame,
}

#[derive(Default)]
pub(crate) struct CaptureState {
    sessions: Vec<Session>,
    pending: Vec<PendingCapture>,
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

fn output_constraints(output: &Output) -> Option<BufferConstraints> {
    let mode = output.current_mode()?;
    Some(BufferConstraints {
        size: Size::<i32, BufferCoords>::from((mode.size.w, mode.size.h)),
        shm: vec![wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888],
        dma: None,
    })
}

fn source_output(source: &ImageCaptureSource) -> Option<Output> {
    source.user_data().get::<WeakOutput>()?.upgrade()
}

impl ImageCaptureSourceHandler for Lucompositor {}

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
        output_constraints(&source_output(source)?)
    }

    fn new_session(&mut self, session: Session) {
        self.capture.sessions.retain(|existing| existing.alive());
        self.capture.sessions.push(session);
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let Some(output) = source_output(&session.source()) else {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        };
        self.capture.pending.push(PendingCapture {
            output,
            draw_cursor: session.draw_cursor(),
            frame,
        });
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        self.capture.sessions.retain(|existing| existing.as_ref() != session);
    }
}

impl Lucompositor {
    pub(crate) fn resize_capture_sessions(&mut self, output: &Output) {
        let Some(constraints) = output_constraints(output) else {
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
    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut state.capture.pending)
        .into_iter()
        .partition(|capture| &capture.output == output);
    state.capture.pending = waiting;
    for capture in ready {
        match render_capture(state, renderer, output, capture.draw_cursor, &capture.frame.buffer()) {
            Ok(()) => capture
                .frame
                .success(Transform::Normal, None, state.start_time.elapsed()),
            Err(reason) => {
                tracing::debug!(%reason, output = %output.name(), "screen capture failed");
                capture.frame.fail(CaptureFailureReason::Unknown);
            }
        }
    }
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
            draw_render_elements::<GlesRenderer, _, _>(&mut frame, scale, &elements, &full)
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
