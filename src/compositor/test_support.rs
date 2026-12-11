use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Client},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    protocol::{
        wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::wp::{
    pointer_constraints::zv1::client::{zwp_locked_pointer_v1, zwp_pointer_constraints_v1},
    relative_pointer::zv1::client::{zwp_relative_pointer_manager_v1, zwp_relative_pointer_v1},
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1, ext_session_lock_surface_v1, ext_session_lock_v1,
};
use wayland_protocols::xdg::{
    decoration::zv1::client::{
        zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
    },
    shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};

use crate::compositor::{ClientState, Lucompositor};

pub(crate) use zxdg_toplevel_decoration_v1::Mode as ClientDecorationMode;

pub(crate) fn virtual_output(name: &str, width: i32, height: i32) -> Output {
    let output = Output::new(
        name.to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Test".into(),
            model: "Virtual".into(),
            serial_number: "1".into(),
        },
    );
    let mode = Mode {
        size: (width, height).into(),
        refresh: 60_000,
    };
    output.change_current_state(Some(mode), None, Some(Scale::Integer(1)), None);
    output.set_preferred(mode);
    output
}

pub(crate) fn plug_monitor(state: &mut Lucompositor, name: &str, width: i32, height: i32) -> Output {
    let output = virtual_output(name, width, height);
    output.create_global::<Lucompositor>(&state.display_handle);
    state.attach_output(&output);
    output
}

#[derive(Default)]
pub(crate) struct ClientRecorder {
    pub globals: Vec<(u32, String, u32)>,
    pub decoration_modes: Vec<ClientDecorationMode>,
    pub toplevel_configures: Vec<(i32, i32, Vec<xdg_toplevel::State>)>,
    pub relative_motions: Vec<(f64, f64)>,
    pub pointer_locked: bool,
    pub keyboard_enter_serial: Option<u32>,
    pub session_locked: bool,
    pub session_lock_finished: bool,
    pub lock_surface_size: Option<(u32, u32)>,
    pub selection_offer: Option<wl_data_offer::WlDataOffer>,
    pub offered_mime_types: Vec<String>,
    pub copy_payload: Vec<u8>,
    data_device: Option<wl_data_device::WlDataDevice>,
    data_device_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
}

pub(crate) struct TestClient {
    pub connection: Connection,
    pub queue: EventQueue<ClientRecorder>,
    pub recorder: ClientRecorder,
    pub registry: wl_registry::WlRegistry,
    pub server_client: Client,
}

pub(crate) struct TestToplevel {
    pub surface: wl_surface::WlSurface,
    pub _xdg_surface: Option<xdg_surface::XdgSurface>,
    pub _toplevel: Option<xdg_toplevel::XdgToplevel>,
    pub _decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
}

impl TestClient {
    pub fn connect(
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        mut client_state: ClientState,
    ) -> Self {
        if client_state.disconnect_ping.is_none() {
            client_state.disconnect_ping = Some(state.client_disconnect_ping.clone());
        }
        let (server_end, client_end) = UnixStream::pair().expect("socket pair");
        let server_client = state
            .display_handle
            .insert_client(server_end, Arc::new(client_state))
            .expect("insert test client");
        let connection = Connection::from_socket(client_end).expect("connect test client");
        let queue = connection.new_event_queue::<ClientRecorder>();
        let registry = connection.display().get_registry(&queue.handle(), ());
        let mut client = Self {
            connection,
            queue,
            recorder: ClientRecorder::default(),
            registry,
            server_client,
        };
        client.pump(event_loop, state);
        client
    }

    pub fn pump(&mut self, event_loop: &mut EventLoop<'static, Lucompositor>, state: &mut Lucompositor) {
        for _ in 0..8 {
            let _ = self.connection.flush();
            event_loop
                .dispatch(Some(Duration::ZERO), state)
                .expect("dispatch compositor");
            let _ = state.display_handle.flush_clients();
            if let Some(guard) = self.connection.prepare_read() {
                let _ = guard.read();
            }
            self.queue
                .dispatch_pending(&mut self.recorder)
                .expect("dispatch test client");
        }
    }

    pub fn has_global(&self, interface: &str) -> bool {
        self.recorder
            .globals
            .iter()
            .any(|(_, name, _)| name == interface)
    }

    fn bind<I>(&self, interface: &str, max_version: u32) -> I
    where
        I: Proxy + 'static,
        ClientRecorder: Dispatch<I, ()>,
    {
        let (name, _, version) = self
            .recorder
            .globals
            .iter()
            .find(|(_, candidate, _)| candidate == interface)
            .unwrap_or_else(|| panic!("compositor does not advertise {interface}"));
        self.registry
            .bind::<I, (), ClientRecorder>(*name, (*version).min(max_version), &self.queue.handle(), ())
    }

    pub fn create_toplevel(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        decoration: Option<Option<ClientDecorationMode>>,
    ) -> TestToplevel {
        let qh = self.queue.handle();
        let compositor: wl_compositor::WlCompositor = self.bind("wl_compositor", 6);
        let wm_base: xdg_wm_base::XdgWmBase = self.bind("xdg_wm_base", 6);
        let surface = compositor.create_surface(&qh, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg_surface.get_toplevel(&qh, ());
        let decoration = decoration.map(|requested| {
            let manager: zxdg_decoration_manager_v1::ZxdgDecorationManagerV1 =
                self.bind("zxdg_decoration_manager_v1", 1);
            let decoration = manager.get_toplevel_decoration(&toplevel, &qh, ());
            if let Some(mode) = requested {
                decoration.set_mode(mode);
            }
            decoration
        });
        surface.commit();
        self.pump(event_loop, state);
        TestToplevel {
            surface,
            _xdg_surface: Some(xdg_surface),
            _toplevel: Some(toplevel),
            _decoration: decoration,
        }
    }

    pub fn attach_buffer(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        toplevel: &TestToplevel,
        width: i32,
        height: i32,
    ) {
        let qh = self.queue.handle();
        let shm: wl_shm::WlShm = self.bind("wl_shm", 1);
        let stride = width * 4;
        let size = stride * height;
        let file = shared_memory_file(size as u64);
        let pool = shm.create_pool(file.as_fd(), size, &qh, ());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, &qh, ());
        toplevel.surface.attach(Some(&buffer), 0, 0);
        toplevel.surface.damage_buffer(0, 0, width, height);
        toplevel.surface.commit();
        self.pump(event_loop, state);
    }

    pub fn lock_pointer(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        toplevel: &TestToplevel,
    ) {
        let qh = self.queue.handle();
        let seat: wl_seat::WlSeat = self.bind("wl_seat", 7);
        let pointer = seat.get_pointer(&qh, ());
        let relative: zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 =
            self.bind("zwp_relative_pointer_manager_v1", 1);
        relative.get_relative_pointer(&pointer, &qh, ());
        let constraints: zwp_pointer_constraints_v1::ZwpPointerConstraintsV1 =
            self.bind("zwp_pointer_constraints_v1", 1);
        constraints.lock_pointer(
            &toplevel.surface,
            &pointer,
            None,
            zwp_pointer_constraints_v1::Lifetime::Persistent,
            &qh,
            (),
        );
        toplevel.surface.commit();
        self.pump(event_loop, state);
    }

    pub fn enable_clipboard(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
    ) {
        let qh = self.queue.handle();
        let seat: wl_seat::WlSeat = self.bind("wl_seat", 7);
        seat.get_keyboard(&qh, ());
        let manager: wl_data_device_manager::WlDataDeviceManager =
            self.bind("wl_data_device_manager", 3);
        self.recorder.data_device = Some(manager.get_data_device(&seat, &qh, ()));
        self.recorder.data_device_manager = Some(manager);
        self.pump(event_loop, state);
    }

    pub fn copy(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        mime_types: &[&str],
        payload: &[u8],
    ) {
        let qh = self.queue.handle();
        let serial = self.recorder.keyboard_enter_serial.expect("copying app has keyboard focus");
        let manager = self.recorder.data_device_manager.clone().expect("clipboard enabled");
        let source = manager.create_data_source(&qh, ());
        for mime_type in mime_types {
            source.offer(mime_type.to_string());
        }
        self.recorder.copy_payload = payload.to_vec();
        self.recorder
            .data_device
            .as_ref()
            .expect("clipboard enabled")
            .set_selection(Some(&source), serial);
        for _ in 0..4 {
            self.pump(event_loop, state);
        }
    }

    pub fn lock_session(
        &mut self,
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
    ) -> (ext_session_lock_v1::ExtSessionLockV1, wl_surface::WlSurface) {
        let qh = self.queue.handle();
        let output: wl_output::WlOutput = self.bind("wl_output", 4);
        let compositor: wl_compositor::WlCompositor = self.bind("wl_compositor", 6);
        let manager: ext_session_lock_manager_v1::ExtSessionLockManagerV1 =
            self.bind("ext_session_lock_manager_v1", 1);
        let lock = manager.lock(&qh, ());
        let surface = compositor.create_surface(&qh, ());
        lock.get_lock_surface(&surface, &output, &qh, ());
        self.pump(event_loop, state);
        let (width, height) = self.recorder.lock_surface_size.expect("lock surface configured");
        let toplevel = TestToplevel {
            surface: surface.clone(),
            _xdg_surface: None,
            _toplevel: None,
            _decoration: None,
        };
        self.attach_buffer(event_loop, state, &toplevel, width as i32, height as i32);
        (lock, surface)
    }

    pub fn start_paste(&mut self, mime_type: &str) -> Option<UnixStream> {
        let offer = self.recorder.selection_offer.clone()?;
        let (reader, writer) = UnixStream::pair().expect("paste pipe");
        reader.set_nonblocking(true).expect("non-blocking paste pipe");
        offer.receive(mime_type.to_string(), writer.as_fd());
        let _ = self.connection.flush();
        Some(reader)
    }

    pub fn last_decoration_mode(&self) -> Option<ClientDecorationMode> {
        self.recorder.decoration_modes.last().copied()
    }
}

fn shared_memory_file(size: u64) -> File {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "lunox-test-shm-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("create shared memory file");
    let _ = std::fs::remove_file(&path);
    file.set_len(size).expect("size shared memory file");
    file
}

pub(crate) fn server_toplevel(
    state: &Lucompositor,
    toplevel: &TestToplevel,
) -> smithay::wayland::shell::xdg::ToplevelSurface {
    let id = toplevel.surface.id().protocol_id();
    state
        .xdg_shell_state
        .toplevel_surfaces()
        .iter()
        .find(|candidate| {
            smithay::reexports::wayland_server::Resource::id(candidate.wl_surface()).protocol_id() == id
        })
        .cloned()
        .expect("server side toplevel for the test toplevel")
}

pub(crate) fn server_surface(
    state: &Lucompositor,
    toplevel: &TestToplevel,
) -> smithay::reexports::wayland_server::protocol::wl_surface::WlSurface {
    server_toplevel(state, toplevel).wl_surface().clone()
}

impl Dispatch<wl_registry::WlRegistry, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => recorder.globals.push((name, interface, version)),
            wl_registry::Event::GlobalRemove { name } => {
                recorder.globals.retain(|(candidate, _, _)| *candidate != name)
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let states = states
                    .chunks_exact(4)
                    .filter_map(|chunk| {
                        let raw = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        xdg_toplevel::State::try_from(raw).ok()
                    })
                    .collect();
                recorder.toplevel_configures.push((width, height, states));
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        _: zxdg_decoration_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure {
            mode: wayland_client::WEnum::Value(mode),
        } = event
        {
            recorder.decoration_modes.push(mode);
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_pointer::WlPointer,
        _: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &zwp_pointer_constraints_v1::ZwpPointerConstraintsV1,
        _: zwp_pointer_constraints_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_locked_pointer_v1::ZwpLockedPointerV1, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &zwp_locked_pointer_v1::ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => recorder.pointer_locked = true,
            zwp_locked_pointer_v1::Event::Unlocked => recorder.pointer_locked = false,
            _ => {}
        }
    }
}

impl Dispatch<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        _: zwp_relative_pointer_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_relative_pointer_v1::ZwpRelativePointerV1, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &zwp_relative_pointer_v1::ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, .. } = event {
            recorder.relative_motions.push((dx, dy));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Enter { serial, .. } = event {
            recorder.keyboard_enter_serial = Some(serial);
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { .. } => recorder.offered_mime_types.clear(),
            wl_data_device::Event::Selection { id } => recorder.selection_offer = id,
            _ => {}
        }
    }

    wayland_client::event_created_child!(ClientRecorder, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            recorder.offered_mime_types.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                let mut file = File::from(fd);
                let _ = file.write_all(&recorder.copy_payload);
            }
            wl_data_source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

pub(crate) fn pump_all(
    event_loop: &mut EventLoop<'static, Lucompositor>,
    state: &mut Lucompositor,
    clients: &mut [&mut TestClient],
) {
    for client in clients.iter_mut() {
        client.pump(event_loop, state);
    }
}

pub(crate) fn paste(
    event_loop: &mut EventLoop<'static, Lucompositor>,
    state: &mut Lucompositor,
    clients: &mut [&mut TestClient],
    mime_type: &str,
) -> Option<Vec<u8>> {
    pump_all(event_loop, state, clients);
    let mut reader = clients.first_mut()?.start_paste(mime_type)?;
    let mut received = Vec::new();
    for _ in 0..200 {
        pump_all(event_loop, state, clients);
        let mut chunk = [0_u8; 4096];
        match reader.read(&mut chunk) {
            Ok(0) => return Some(received),
            Ok(read) => received.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => return None,
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

impl Dispatch<wl_output::WlOutput, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_session_lock_manager_v1::ExtSessionLockManagerV1, ()> for ClientRecorder {
    fn event(
        _: &mut Self,
        _: &ext_session_lock_manager_v1::ExtSessionLockManagerV1,
        _: ext_session_lock_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_session_lock_v1::ExtSessionLockV1, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        _: &ext_session_lock_v1::ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => recorder.session_locked = true,
            ext_session_lock_v1::Event::Finished => recorder.session_lock_finished = true,
            _ => {}
        }
    }
}

impl Dispatch<ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, ()> for ClientRecorder {
    fn event(
        recorder: &mut Self,
        surface: &ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = event {
            surface.ack_configure(serial);
            recorder.lock_surface_size = Some((width, height));
        }
    }
}
