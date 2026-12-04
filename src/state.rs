// src/state.rs
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    sync::Arc,
};

use smithay::wayland::shell::wlr_layer::WlrLayerShellState;

use crate::foreign_toplevel::ForeignToplevelManagementState;
use crate::settings::CompositorSettings;

use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer,
    desktop::{PopupGrab, PopupManager, Space, Window, WindowSurfaceType},
    input::{Seat, SeatState, pointer::CursorImageStatus},
    input::keyboard::Keycode,
    output::Output,
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        selection::primary_selection::PrimarySelectionState,
        shell::xdg::XdgShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};

pub struct Lucompositor {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Lucompositor>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrab<Lucompositor>>,

    pub seat: Seat<Self>,
    pub shortcut_keys: HashSet<Keycode>,
    pub maximized_windows: HashMap<WlSurface, Rectangle<i32, Logical>>,
    pub minimized_windows: HashMap<WlSurface, MinimizedWindow>,
    pub fullscreen_windows: HashMap<WlSurface, FullscreenWindow>,
    pub foreign_toplevel_state: ForeignToplevelManagementState,
    pub settings: CompositorSettings,
    pub cursor_status: CursorImageStatus,
    pub cursor_buffer: MemoryRenderBuffer,
    pub rebuild_requested: bool,
    pub(crate) pending_clipboard_mime: Option<String>,
    pub(crate) clipboard_capture: Option<crate::clipboard::ClipboardCapture>,
}

impl Lucompositor {
    pub fn new(
        event_loop: &mut EventLoop<Self>,
        display: Display<Self>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start_time = std::time::Instant::now();
        let settings = CompositorSettings::new()?;

        let dh = display.handle();

        // Here we initialize implementations of some wayland protocols
        // Some of them require us to implement traits on the Lucompositor state,
        // you can find those implementations in the `crate::handlers` module

        // Initialize protocols needed for displaying windows
        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let foreign_toplevel_state = ForeignToplevelManagementState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let popups = PopupManager::default();
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);

        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        // Data device is responsible for clipboard and drag-and-drop
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "winit");

        // Notify clients that we have a keyboard, for the sake of the example we assume that keyboard is always present.
        // You may want to track keyboard hot-plug in real compositor.
        seat.add_keyboard(Default::default(), 200, 25).unwrap();

        // Notify clients that we have a pointer (mouse)
        // Here we assume that there is always pointer plugged in
        seat.add_pointer();

        // A space represents a two-dimensional plane. Windows and Outputs can be mapped onto it.
        //
        // Windows get a position and stacking order through mapping.
        // Outputs become views of a part of the Space and can be rendered via Space::render_output.
        let space = Space::default();

        // Setup a wayland socket that will be used to accept clients
        let socket_name = Self::init_wayland_listener(display, event_loop);

        // Get the loop signal, used to stop the event loop
        let loop_signal = event_loop.get_signal();

        Ok(Self {
            start_time,
            display_handle: dh,

            space,
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            popups,
            popup_grab: None,
            layer_shell_state,
            seat,
            shortcut_keys: HashSet::new(),
            maximized_windows: HashMap::new(),
            minimized_windows: HashMap::new(),
            fullscreen_windows: HashMap::new(),
            foreign_toplevel_state,
            settings,
            cursor_status: CursorImageStatus::default_named(),
            cursor_buffer: crate::cursor::default_pointer_buffer(),
            rebuild_requested: false,
            pending_clipboard_mime: None,
            clipboard_capture: None,
        })
    }

    fn init_wayland_listener(display: Display<Lucompositor>, event_loop: &mut EventLoop<Self>) -> OsString {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
        let listening_socket = ListeningSocketSource::new_auto().unwrap();

        // Get the name of the listening socket.
        // Clients will connect to this socket.
        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                // Inside the callback, you should insert the client into the display.
                //
                // You may also associate some data with the client when inserting the client.
                state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                    .unwrap();
            })
            .expect("Failed to init the wayland event source.");

        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    unsafe {
                        display.get_mut().dispatch_clients(state).unwrap();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }

    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        // Check layer surfaces first (Top and Overlay layers take priority)
        for output in self.space.outputs() {
            let Some(output_geometry) = self.space.output_geometry(output) else {
                continue;
            };
            let output_origin = output_geometry.loc.to_f64();
            let output_position = pos - output_origin;
            let map = smithay::desktop::layer_map_for_output(output);
            for layer in [
                smithay::wayland::shell::wlr_layer::Layer::Overlay,
                smithay::wayland::shell::wlr_layer::Layer::Top,
            ] {
                if let Some(layer_surface) = map.layer_under(layer, output_position) {
                    let Some(geo) = map.layer_geometry(layer_surface) else {
                        continue;
                    };
                    let local = output_position - geo.loc.to_f64();
                    if let Some((surface, sub_loc)) =
                        layer_surface.surface_under(local, WindowSurfaceType::ALL)
                    {
                        return Some((
                            surface,
                            sub_loc.to_f64() + geo.loc.to_f64() + output_origin,
                        ));
                    }
                }
            }
        }

        // Fall back to normal windows in Space
        self.space.element_under(pos).and_then(|(window, location)| {
            window
                .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + location).to_f64()))
        })
    }

    pub fn fullscreen_window_for_output(&self, output: &Output) -> Option<&FullscreenWindow> {
        self.fullscreen_windows
            .values()
            .find(|fullscreen| fullscreen.output == *output)
    }

    pub fn fullscreen_space_for_output(&self, output: &Output) -> Option<Space<Window>> {
        let fullscreen = self.fullscreen_window_for_output(output)?;
        let output_geometry = self.space.output_geometry(output)?;
        let mut space = Space::default();
        space.map_output(output, output_geometry.loc);
        space.map_element(fullscreen.window.clone(), output_geometry.loc, false);
        Some(space)
    }
}

pub struct MinimizedWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
}

pub struct FullscreenWindow {
    pub window: Window,
    pub output: Output,
    pub restore_geometry: Rectangle<i32, Logical>,
    pub was_maximized: bool,
}

/// Data associated with a wayland client that connects to Lucompositor.
/// One instance of this type per client.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
