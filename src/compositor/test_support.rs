use std::{os::unix::net::UnixStream, sync::Arc, time::Duration};

use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{calloop::EventLoop, wayland_server::Client},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    protocol::{wl_compositor, wl_registry, wl_surface},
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

#[derive(Default)]
pub(crate) struct ClientRecorder {
    pub globals: Vec<(u32, String, u32)>,
    pub decoration_modes: Vec<ClientDecorationMode>,
    pub toplevel_configures: Vec<(i32, i32, Vec<xdg_toplevel::State>)>,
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
    pub _xdg_surface: xdg_surface::XdgSurface,
    pub _toplevel: xdg_toplevel::XdgToplevel,
    pub _decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
}

impl TestClient {
    pub fn connect(
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        client_state: ClientState,
    ) -> Self {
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
            _xdg_surface: xdg_surface,
            _toplevel: toplevel,
            _decoration: decoration,
        }
    }

    pub fn last_decoration_mode(&self) -> Option<ClientDecorationMode> {
        self.recorder.decoration_modes.last().copied()
    }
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
