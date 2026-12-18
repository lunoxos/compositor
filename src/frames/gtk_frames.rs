use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    reexports::{
        calloop::{
            Interest, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Buffer, Logical, Point, Rectangle, Size, Transform},
};

use crate::{
    compositor::{Lucompositor, spawn::watch_child, switcher::peer_is_same_user},
    core::{
        settings::TitlebarButton,
        window::set_titlebar_height,
    },
    frames::gtk_shadow::{ShadowRequest, ShadowShape, cut_pieces, encode_shadow_request},
};

pub const MAX_HEADER_BYTES: usize = 512;
pub const MENU_POINTER_GAP: i32 = 2;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
pub const CRASH_WINDOW: Duration = Duration::from_secs(60);
pub const MAX_CRASHES: usize = 3;
pub const RESTART_DELAY: Duration = Duration::from_secs(1);
const FLAG_ACTIVE: u32 = 1;
const PAINT_WAIT: Duration = Duration::from_millis(500);
const FLAG_MAXIMIZED: u32 = 2;
const FLAG_TILED: u32 = 4;
const FLAG_ABOVE: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRequest {
    pub width: i32,
    pub scale: i32,
    pub active: bool,
    pub maximized: bool,
    pub tiled: bool,
    pub hovered: Option<TitlebarButton>,
    pub pressed: Option<TitlebarButton>,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HelperMessage {
    Frame {
        id: u32,
        width_px: i32,
        height_px: i32,
        logical_height: i32,
        buttons: Vec<(TitlebarButton, Rectangle<i32, Logical>)>,
        pixels: Vec<u8>,
    },
    Shadow {
        id: u32,
        width_px: i32,
        height_px: i32,
        shape: ShadowShape,
        pixels: Vec<u8>,
    },
    Action {
        id: u32,
        action: String,
    },
    ThemeChanged,
}

struct ShadowImage {
    shape: ShadowShape,
    pieces: Vec<(Vec<u8>, Size<i32, Buffer>)>,
    generation: u64,
}

struct WindowShadow {
    request: ShadowRequest,
    generation: u64,
    buffers: Vec<(MemoryRenderBuffer, Size<i32, Buffer>)>,
}

pub(crate) struct FrameImage {
    request: FrameRequest,
    pub pixels: Size<i32, Buffer>,
    pub buffer: MemoryRenderBuffer,
    pub buttons: Vec<(TitlebarButton, Rectangle<i32, Logical>)>,
}

#[derive(Default)]
pub(crate) struct GtkFrames {
    writer: Option<UnixStream>,
    reader_token: Option<RegistrationToken>,
    read_buffer: Vec<u8>,
    ids: HashMap<WlSurface, u32>,
    next_id: u32,
    next_serial: u32,
    images: HashMap<u32, FrameImage>,
    requested: HashMap<u32, (u32, FrameRequest, Instant)>,
    shadows: HashMap<ShadowRequest, ShadowImage>,
    shadow_requested: HashMap<u32, ShadowRequest>,
    window_shadows: HashMap<u32, WindowShadow>,
    shadow_generation: u64,
    menus: HashMap<u32, WlSurface>,
    painter_pid: Option<u32>,
    socket_path: Option<PathBuf>,
    crashes: VecDeque<Instant>,
    gave_up: bool,
}

fn button_name(button: TitlebarButton) -> &'static str {
    match button {
        TitlebarButton::Close => "close",
        TitlebarButton::Maximize => "maximize",
        TitlebarButton::Minimize => "minimize",
    }
}

pub fn encode_render(id: u32, request: &FrameRequest) -> Vec<u8> {
    let mut flags = 0;
    if request.active {
        flags |= FLAG_ACTIVE;
    }
    if request.maximized {
        flags |= FLAG_MAXIMIZED;
    }
    if request.tiled {
        flags |= FLAG_TILED;
    }
    let hovered = request.hovered.map_or("none", button_name);
    let pressed = request.pressed.map_or("none", button_name);
    let title: String = request.title.chars().filter(|character| *character != '\n').collect();
    let title = if title.len() > 4096 {
        let mut end = 4096;
        while !title.is_char_boundary(end) {
            end -= 1;
        }
        title[..end].to_string()
    } else {
        title
    };
    let mut message = format!(
        "RENDER {id} {} {} {flags} {hovered} {pressed} {}\n",
        request.width.clamp(1, 16384),
        request.scale.clamp(1, 4),
        title.len()
    )
    .into_bytes();
    message.extend_from_slice(title.as_bytes());
    message
}

fn parse_number<T: std::str::FromStr>(token: Option<&str>, what: &str) -> Result<T, String> {
    token
        .and_then(|token| token.parse().ok())
        .ok_or_else(|| format!("bad or missing {what}"))
}

pub fn take_message(buffer: &mut Vec<u8>) -> Result<Option<HelperMessage>, String> {
    let Some(newline) = buffer.iter().position(|byte| *byte == b'\n') else {
        if buffer.len() > MAX_HEADER_BYTES {
            return Err("message header is too long".into());
        }
        return Ok(None);
    };
    let header = std::str::from_utf8(&buffer[..newline])
        .map_err(|_| "message header is not UTF-8".to_string())?
        .to_string();
    let mut tokens = header.split(' ');
    match tokens.next() {
        Some("ACTION") => {
            let id = parse_number(tokens.next(), "menu id")?;
            let action = tokens.next().unwrap_or("none").to_string();
            if !action.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') {
                return Err(format!("bad menu action: {header}"));
            }
            buffer.drain(..=newline);
            Ok(Some(HelperMessage::Action { id, action }))
        }
        Some("THEME") => {
            buffer.drain(..=newline);
            Ok(Some(HelperMessage::ThemeChanged))
        }
        Some("FRAME") => {
            let id = parse_number(tokens.next(), "frame id")?;
            let width_px: i32 = parse_number(tokens.next(), "width")?;
            let height_px: i32 = parse_number(tokens.next(), "height")?;
            let logical_height: i32 = parse_number(tokens.next(), "logical height")?;
            let length: usize = parse_number(tokens.next(), "pixel length")?;
            let expected = usize::try_from(width_px)
                .ok()
                .zip(usize::try_from(height_px).ok())
                .map(|(width, height)| width * height * 4);
            if width_px <= 0 || height_px <= 0 || logical_height <= 0 || expected != Some(length) || length > MAX_FRAME_BYTES {
                return Err(format!("frame does not add up: {header}"));
            }
            let mut buttons = Vec::new();
            while let Some(name) = tokens.next() {
                let button = TitlebarButton::from_name(name).ok_or_else(|| format!("unknown button {name}"))?;
                let x = parse_number(tokens.next(), "button x")?;
                let y = parse_number(tokens.next(), "button y")?;
                let w = parse_number(tokens.next(), "button width")?;
                let h = parse_number(tokens.next(), "button height")?;
                buttons.push((button, Rectangle::new(Point::from((x, y)), Size::from((w, h)))));
            }
            let end = newline + 1 + length;
            if buffer.len() < end {
                return Ok(None);
            }
            let pixels = buffer[newline + 1..end].to_vec();
            buffer.drain(..end);
            Ok(Some(HelperMessage::Frame {
                id,
                width_px,
                height_px,
                logical_height,
                buttons,
                pixels,
            }))
        }
        Some("SHADOW") => {
            let id = parse_number(tokens.next(), "shadow id")?;
            let width_px: i32 = parse_number(tokens.next(), "width")?;
            let height_px: i32 = parse_number(tokens.next(), "height")?;
            let mut insets = [0; 4];
            for (inset, what) in insets.iter_mut().zip(["left", "top", "right", "bottom"]) {
                *inset = parse_number(tokens.next(), what)?;
            }
            let corner = parse_number(tokens.next(), "corner")?;
            let length: usize = parse_number(tokens.next(), "pixel length")?;
            let shape = ShadowShape { insets, corner };
            let expected = usize::try_from(width_px)
                .ok()
                .zip(usize::try_from(height_px).ok())
                .map(|(width, height)| width * height * 4);
            if !shape.is_valid() || width_px <= 0 || height_px <= 0 || expected != Some(length) || length > MAX_FRAME_BYTES {
                return Err(format!("shadow does not add up: {header}"));
            }
            let end = newline + 1 + length;
            if buffer.len() < end {
                return Ok(None);
            }
            let pixels = buffer[newline + 1..end].to_vec();
            buffer.drain(..end);
            Ok(Some(HelperMessage::Shadow {
                id,
                width_px,
                height_px,
                shape,
                pixels,
            }))
        }
        _ => Err(format!("unknown message {header}")),
    }
}

pub fn encode_menu(id: u32, x: i32, y: i32, maximized: bool, above: bool, monitor: &str) -> Vec<u8> {
    let monitor: String = monitor.chars().filter(|character| *character != '\n').take(256).collect();
    let flags = if maximized { FLAG_MAXIMIZED } else { 0 } | if above { FLAG_ABOVE } else { 0 };
    let mut message = format!(
        "MENU {id} {} {} {flags} {}\n",
        x.clamp(0, 65535),
        y.clamp(0, 65535),
        monitor.len()
    )
    .into_bytes();
    message.extend_from_slice(monitor.as_bytes());
    message
}

pub fn encode_hang(id: u32, app_name: &str) -> Vec<u8> {
    let name: String = app_name.chars().filter(|character| *character != '\n').take(256).collect();
    let mut message = format!("HANG {id} {}\n", name.len()).into_bytes();
    message.extend_from_slice(name.as_bytes());
    message
}

pub fn encode_close(id: u32) -> Vec<u8> {
    format!("CLOSE {id}\n").into_bytes()
}

pub fn should_give_up(crashes: &mut VecDeque<Instant>, now: Instant) -> bool {
    crashes.push_back(now);
    while crashes.front().is_some_and(|first| now.duration_since(*first) > CRASH_WINDOW) {
        crashes.pop_front();
    }
    crashes.len() >= MAX_CRASHES
}

impl GtkFrames {
    pub(crate) fn connected(&self) -> bool {
        self.writer.is_some()
    }

    pub(crate) fn gave_up(&self) -> bool {
        self.gave_up
    }

    pub(crate) fn menu_window(&self) -> Option<WlSurface> {
        self.menus.values().next().cloned()
    }

    pub(crate) fn is_painter(&self, pid: i32) -> bool {
        self.painter_pid.is_some_and(|painter| i64::from(painter) == i64::from(pid))
    }

    pub(crate) fn buttons_for(&self, surface: &WlSurface) -> Option<&[(TitlebarButton, Rectangle<i32, Logical>)]> {
        let id = self.ids.get(surface)?;
        self.images.get(id).map(|image| image.buttons.as_slice())
    }

    fn needs_render(&self, id: u32, request: &FrameRequest, now: Instant) -> bool {
        let current = self.images.get(&id).is_some_and(|image| image.request == *request);
        let mut pending = self.requested.values().filter(|(surface_id, _, _)| *surface_id == id);
        let already_sent = pending.clone().any(|(_, sent, _)| sent == request);
        let painting = pending.any(|(_, _, at)| now.saturating_duration_since(*at) < PAINT_WAIT);
        !current && !already_sent && !painting
    }

    fn sent(&mut self, id: u32, request: FrameRequest, now: Instant) -> u32 {
        self.next_serial = self.next_serial.wrapping_add(1);
        self.requested.insert(self.next_serial, (id, request, now));
        self.next_serial
    }

    fn answered(&mut self, serial: u32) -> Option<(u32, FrameRequest)> {
        self.requested.remove(&serial).map(|(id, request, _)| (id, request))
    }

    fn id_for(&mut self, surface: &WlSurface) -> u32 {
        if let Some(id) = self.ids.get(surface) {
            return *id;
        }
        self.next_id = self.next_id.wrapping_add(1);
        self.ids.insert(surface.clone(), self.next_id);
        self.next_id
    }

    fn forget_painted(&mut self) {
        self.images.clear();
        self.requested.clear();
        self.shadows.clear();
        self.shadow_requested.clear();
        self.window_shadows.clear();
    }

    fn store_shadow(&mut self, serial: u32, width_px: i32, height_px: i32, shape: ShadowShape, pixels: &[u8]) {
        let Some(request) = self.shadow_requested.remove(&serial) else {
            return;
        };
        let size = shape.image_size();
        if width_px != size.w * request.scale || height_px != size.h * request.scale {
            tracing::warn!(width_px, height_px, ?shape, "the GTK window shadow has the wrong size");
            return;
        }
        self.shadow_generation += 1;
        let pieces = cut_pieces(pixels, width_px, request.scale, &shape);
        self.shadows.insert(
            request,
            ShadowImage {
                shape,
                pieces,
                generation: self.shadow_generation,
            },
        );
    }

    fn shadow_for(
        &mut self,
        id: u32,
        request: ShadowRequest,
    ) -> Option<(ShadowShape, Vec<(MemoryRenderBuffer, Size<i32, Buffer>)>)> {
        let image = self.shadows.get(&request)?;
        let fresh = self
            .window_shadows
            .get(&id)
            .is_some_and(|window| window.request == request && window.generation == image.generation);
        if !fresh {
            let buffers = image
                .pieces
                .iter()
                .map(|(pixels, size)| {
                    (
                        MemoryRenderBuffer::from_slice(pixels, Fourcc::Argb8888, *size, 1, Transform::Normal, None),
                        *size,
                    )
                })
                .collect();
            self.window_shadows.insert(
                id,
                WindowShadow {
                    request,
                    generation: image.generation,
                    buffers,
                },
            );
        }
        let buffers = self.window_shadows.get(&id)?.buffers.clone();
        Some((image.shape, buffers))
    }

    pub(crate) fn forget_dead_surfaces(&mut self, alive: impl Fn(&WlSurface) -> bool) {
        let images = &mut self.images;
        let requested = &mut self.requested;
        let window_shadows = &mut self.window_shadows;
        self.ids.retain(|surface, id| {
            let keep = alive(surface);
            if !keep {
                images.remove(id);
                window_shadows.remove(id);
                requested.retain(|_, (surface_id, _, _)| surface_id != id);
            }
            keep
        });
    }
}

impl Lucompositor {
    fn painter_unavailable(&mut self) {
        self.gtk_frames.gave_up = true;
        tracing::warn!("no GTK titlebar painter; apps draw their own titlebars");
        self.sync_decoration_mode();
    }

    pub(crate) fn start_gtk_frames(&mut self) {
        let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) else {
            tracing::warn!("XDG_RUNTIME_DIR is not set; GTK titlebars are unavailable");
            self.painter_unavailable();
            return;
        };
        let path = PathBuf::from(runtime_dir).join(format!("{}.frames.sock", self.socket_name.to_string_lossy()));
        let _ = fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "cannot create the GTK titlebar socket");
            self.painter_unavailable();
                return;
            }
        };
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .and_then(|()| listener.set_nonblocking(true))
        {
            tracing::warn!(%error, "cannot secure the GTK titlebar socket");
            self.painter_unavailable();
            return;
        }
        let accepted = self.handle.insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            |_, listener, state| {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => state.accept_gtk_frames(stream),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(error) => {
                            tracing::warn!(%error, "failed to accept the GTK titlebar painter");
                            break;
                        }
                    }
                }
                Ok(PostAction::Continue)
            },
        );
        if let Err(error) = accepted {
            tracing::warn!(error = %error.error, "cannot watch the GTK titlebar socket");
            self.painter_unavailable();
            return;
        }
        self.gtk_frames.socket_path = Some(path);
        self.spawn_gtk_frames();
    }

    fn spawn_gtk_frames(&mut self) {
        let Some(path) = self.gtk_frames.socket_path.clone() else {
            return;
        };
        let program = std::env::var_os("LUNOX_FRAMES_BIN").unwrap_or_else(|| "lunox-frames".into());
        let mut command = self.command(&program);
        command.arg("--serve").arg(&path);
        match command.spawn() {
            Ok(child) => {
                tracing::info!("started the GTK titlebar painter");
                self.gtk_frames.painter_pid = Some(child.id());
                watch_child(&self.handle, child, |state, status| state.gtk_frames_exited(status));
            }
            Err(error) => {
                tracing::warn!(%error, "cannot start lunox-frames; windows use their own titlebars");
                self.painter_unavailable();
            }
        }
    }

    fn gtk_frames_exited(&mut self, status: io::Result<std::process::ExitStatus>) {
        match status {
            Ok(status) => tracing::warn!(%status, "the GTK titlebar painter exited"),
            Err(error) => tracing::warn!(%error, "lost track of the GTK titlebar painter"),
        }
        self.disconnect_gtk_frames();
        if should_give_up(&mut self.gtk_frames.crashes, Instant::now()) {
            tracing::error!("the GTK titlebar painter keeps crashing; not restarting it this session");
            self.painter_unavailable();
            return;
        }
        let restart = self.handle.insert_source(Timer::from_duration(RESTART_DELAY), |_, _, state| {
            state.spawn_gtk_frames();
            TimeoutAction::Drop
        });
        if let Err(error) = restart {
            tracing::warn!(error = %error.error, "cannot schedule a restart of the GTK titlebar painter");
        }
    }

    fn accept_gtk_frames(&mut self, stream: UnixStream) {
        if self.gtk_frames.connected() || !peer_is_same_user(&stream) {
            tracing::warn!("refused a GTK titlebar painter connection");
            return;
        }
        let writer = match stream.try_clone() {
            Ok(writer) => writer,
            Err(error) => {
                tracing::warn!(%error, "cannot use the GTK titlebar painter connection");
                return;
            }
        };
        if let Err(error) = stream.set_nonblocking(true) {
            tracing::warn!(%error, "cannot use the GTK titlebar painter connection");
            return;
        }
        let reader = self.handle.insert_source(
            Generic::new(stream, Interest::READ, Mode::Level),
            |_, stream, state| {
                let mut stream: &UnixStream = stream;
                let mut chunk = [0u8; 65536];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => {
                            state.disconnect_gtk_frames();
                            return Ok(PostAction::Remove);
                        }
                        Ok(read) => state.gtk_frames.read_buffer.extend_from_slice(&chunk[..read]),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error) => {
                            tracing::warn!(%error, "the GTK titlebar painter connection broke");
                            state.disconnect_gtk_frames();
                            return Ok(PostAction::Remove);
                        }
                    }
                }
                if !state.handle_gtk_frames_messages() {
                    state.disconnect_gtk_frames();
                    return Ok(PostAction::Remove);
                }
                Ok(PostAction::Continue)
            },
        );
        match reader {
            Ok(token) => {
                tracing::info!("GTK titlebar painter connected");
                self.gtk_frames.writer = Some(writer);
                self.gtk_frames.reader_token = Some(token);
                self.gtk_frames.read_buffer.clear();
            }
            Err(error) => tracing::warn!(error = %error.error, "cannot watch the GTK titlebar painter"),
        }
    }

    fn handle_gtk_frames_messages(&mut self) -> bool {
        loop {
            match take_message(&mut self.gtk_frames.read_buffer) {
                Ok(None) => return true,
                Ok(Some(HelperMessage::ThemeChanged)) => self.gtk_frames.forget_painted(),
                Ok(Some(HelperMessage::Action { id, action })) => {
                    if let Some(surface) = self.gtk_frames.menus.remove(&id) {
                        if let Some(window) = self.window_for_surface(&surface) {
                            self.window_menu_action(&window, &action);
                        }
                    } else {
                        self.hang_dialog_answered(id, &action);
                    }
                }
                Ok(Some(HelperMessage::Shadow {
                    id,
                    width_px,
                    height_px,
                    shape,
                    pixels,
                })) => self.gtk_frames.store_shadow(id, width_px, height_px, shape, &pixels),
                Ok(Some(HelperMessage::Frame {
                    id,
                    width_px,
                    height_px,
                    logical_height,
                    buttons,
                    pixels,
                })) => {
                    let Some((id, request)) = self.gtk_frames.answered(id) else {
                        continue;
                    };
                    let size = Size::from((width_px, height_px));
                    let buffer = MemoryRenderBuffer::from_slice(&pixels, Fourcc::Argb8888, size, 1, Transform::Normal, None);
                    self.gtk_frames.images.insert(
                        id,
                        FrameImage {
                            request,
                            pixels: size,
                            buffer,
                            buttons,
                        },
                    );
                    if set_titlebar_height(logical_height) {
                        self.titlebar_height_changed();
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "the GTK titlebar painter sent garbage");
                    return false;
                }
            }
        }
    }

    pub(crate) fn disconnect_gtk_frames(&mut self) {
        if let Some(token) = self.gtk_frames.reader_token.take() {
            self.handle.remove(token);
        }
        if self.gtk_frames.writer.take().is_none() {
            return;
        }
        self.gtk_frames.forget_painted();
        self.gtk_frames.menus.clear();
        self.gtk_frames.read_buffer.clear();
        for hung in self.hangs.hung.values_mut() {
            hung.dialog = None;
        }
        self.hangs.awaiting_dialog.clear();
        self.hangs.dialog_requests.clear();
        if set_titlebar_height(crate::core::window::DECORATION_TITLEBAR_HEIGHT) {
            self.titlebar_height_changed();
        }
    }

    fn titlebar_height_changed(&mut self) {
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            self.reapply_snap_geometry_for_window(&window);
        }
    }

    pub(crate) fn gtk_frame_image(
        &mut self,
        surface: &WlSurface,
        request: FrameRequest,
    ) -> Option<(MemoryRenderBuffer, Size<i32, Buffer>, FrameRequest)> {
        if !self.gtk_frames.connected() {
            return None;
        }
        let id = self.gtk_frames.id_for(surface);
        let frames = &mut self.gtk_frames;
        let now = Instant::now();
        if frames.needs_render(id, &request, now) {
            let serial = frames.next_serial.wrapping_add(1);
            let message = encode_render(serial, &request);
            let written = frames.writer.as_mut().map(|writer| writer.write_all(&message));
            match written {
                Some(Ok(())) => {
                    frames.sent(id, request, now);
                }
                Some(Err(error)) => {
                    tracing::warn!(%error, "cannot reach the GTK titlebar painter");
                    self.disconnect_gtk_frames();
                    return None;
                }
                None => return None,
            }
        }
        self.gtk_frames
            .images
            .get(&id)
            .map(|image| (image.buffer.clone(), image.pixels, image.request.clone()))
    }

    pub(crate) fn gtk_window_shadow(
        &mut self,
        surface: &WlSurface,
        request: ShadowRequest,
    ) -> Option<(ShadowShape, Vec<(MemoryRenderBuffer, Size<i32, Buffer>)>)> {
        if !self.gtk_frames.connected() {
            return None;
        }
        let id = self.gtk_frames.id_for(surface);
        let frames = &mut self.gtk_frames;
        let painted = frames.shadows.contains_key(&request);
        let in_flight = frames.shadow_requested.values().any(|pending| *pending == request);
        if !painted && !in_flight {
            let serial = frames.next_serial.wrapping_add(1);
            let written = frames
                .writer
                .as_mut()
                .map(|writer| writer.write_all(&encode_shadow_request(serial, &request)));
            match written {
                Some(Ok(())) => {
                    frames.next_serial = serial;
                    frames.shadow_requested.insert(serial, request);
                }
                Some(Err(error)) => {
                    tracing::warn!(%error, "cannot reach the GTK titlebar painter");
                    self.disconnect_gtk_frames();
                    return None;
                }
                None => return None,
            }
        }
        self.gtk_frames.shadow_for(id, request)
    }

    pub(crate) fn show_window_menu(&mut self, window: &smithay::desktop::Window, at: Point<f64, Logical>) {
        if self.buttons_held > 0 {
            self.pending_window_menu = Some((window.clone(), at));
            return;
        }
        let Some(surface) = crate::core::window::managed_surface(window) else {
            return;
        };
        if !self.gtk_frames.connected() {
            tracing::warn!("the window menu needs the GTK titlebar painter, which is not running");
            return;
        }
        let Some(output) = self
            .space
            .output_under(at)
            .next()
            .cloned()
            .or_else(|| self.output_for_window(window))
        else {
            return;
        };
        let Some(geometry) = self.space.output_geometry(&output) else {
            return;
        };
        let local = at - geometry.loc.to_f64();
        let (menu_x, menu_y) = match self.space.element_location(window) {
            Some(location) if crate::core::window::window_inset(window).y > 0 => {
                (local.x.round() as i32, location.y - geometry.loc.y)
            }
            _ => (local.x.round() as i32 + MENU_POINTER_GAP, local.y.round() as i32 + MENU_POINTER_GAP),
        };
        let maximized = self.maximized_windows.contains_key(&surface);
        let above = crate::core::window::is_always_on_top(&surface);
        let monitor = output.physical_properties().model;
        let frames = &mut self.gtk_frames;
        let serial = frames.next_serial.wrapping_add(1);
        let message = encode_menu(
            serial,
            menu_x,
            menu_y,
            maximized,
            above,
            &monitor,
        );
        let written = frames.writer.as_mut().map(|writer| writer.write_all(&message));
        match written {
            Some(Ok(())) => {
                frames.next_serial = serial;
                frames.menus.insert(serial, surface);
            }
            Some(Err(error)) => {
                tracing::warn!(%error, "cannot reach the GTK titlebar painter");
                self.disconnect_gtk_frames();
            }
            None => {}
        }
    }

    fn send_to_painter(&mut self, message: &[u8]) -> bool {
        let written = self.gtk_frames.writer.as_mut().map(|writer| writer.write_all(message));
        match written {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                tracing::warn!(%error, "cannot reach the GTK titlebar painter");
                self.disconnect_gtk_frames();
                false
            }
            None => false,
        }
    }

    pub(crate) fn request_hang_dialog(&mut self, app_name: &str) -> Option<u32> {
        let serial = self.gtk_frames.next_serial.wrapping_add(1);
        if !self.send_to_painter(&encode_hang(serial, app_name)) {
            return None;
        }
        self.gtk_frames.next_serial = serial;
        Some(serial)
    }

    pub(crate) fn close_hang_dialog(&mut self, id: u32) {
        self.hangs.dialog_requests.remove(&id);
        self.send_to_painter(&encode_close(id));
    }
}

#[cfg(test)]
#[path = "../../tests/gtk_frames.rs"]
mod tests;
