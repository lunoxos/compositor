use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    sync::Arc,
};

use smithay::{
    backend::{
        session::libseat::LibSeatSession,
    },
    desktop::{PopupGrab, PopupManager, Space, Window, WindowSurfaceType},
    input::{
        Seat, SeatState,
        keyboard::{Keycode, XkbConfig},
        pointer::CursorImageStatus,
    },
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        input::Device as LibinputDevice,
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        fractional_scale::FractionalScaleManagerState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        selection::primary_selection::PrimarySelectionState,
        shell::{
            wlr_layer::WlrLayerShellState,
            xdg::{XdgShellState, decoration::XdgDecorationState},
        },
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        xdg_activation::XdgActivationState,
        xwayland_shell::XWaylandShellState,
    },
    xwayland::X11Wm,
};

use crate::{
    core::{
        settings::{
            AppearanceSettings, CompositorSettings, KeyboardSettings, OutputScaleSettings,
            PointerSettings,
        },
        window::{FullscreenWindow, MinimizedWindow, TiledWindow},
    },
    compositor::switcher::SwitcherState,
    frames::{
        cursor::CursorManager,
        decoration::CachedTitlebar,
    },
    wayland::{
        clipboard::ClipboardCapture,
        foreign_toplevel::ForeignToplevelManagementState,
        workspace::WorkspaceState,
    },
};

pub struct Lucompositor {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub decoration_state: XdgDecorationState,
    pub activation_state: XdgActivationState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_manager_state: FractionalScaleManagerState,
    pub layer_shell_state: WlrLayerShellState,
    pub xwayland_shell_state: XWaylandShellState,
    pub xwm: Option<X11Wm>,
    pub xdisplay: Option<u32>,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Lucompositor>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrab<Lucompositor>>,
    pub popup_return_focus: Option<WlSurface>,

    pub seat: Seat<Self>,
    pub shortcut_keys: HashSet<Keycode>,
    pub pending_placement: HashSet<WlSurface>,
    pub cascade_index: usize,
    pub maximized_windows: HashMap<WlSurface, Rectangle<i32, Logical>>,
    pub tiled_windows: HashMap<WlSurface, TiledWindow>,
    pub minimized_windows: HashMap<WlSurface, MinimizedWindow>,
    pub fullscreen_windows: HashMap<WlSurface, FullscreenWindow>,
    pub window_parents: HashMap<WlSurface, Option<WlSurface>>,
    pub foreign_toplevel_state: ForeignToplevelManagementState,
    pub workspace_state: WorkspaceState,
    pub settings: CompositorSettings,
    pub cursor_status: CursorImageStatus,
    pub cursor_manager: CursorManager,
    pub(crate) decorations: HashMap<WlSurface, CachedTitlebar>,
    pub(crate) pending_clipboard_mime: Option<String>,
    pub(crate) clipboard_capture: Option<ClipboardCapture>,
    pub window_mru: Vec<WlSurface>,
    pub(crate) switcher: SwitcherState,
    pub session: Option<LibSeatSession>,
    pub applied_keyboard: KeyboardSettings,
    pub active_workspace: usize,
    pub window_workspaces: HashMap<WlSurface, usize>,
    pub hidden_workspace_windows: HashMap<WlSurface, MinimizedWindow>,
    pub hidden_workspace_fullscreen: HashMap<WlSurface, FullscreenWindow>,
    pub libinput_devices: Vec<LibinputDevice>,
    pub applied_pointer: PointerSettings,
    pub applied_output_scale: OutputScaleSettings,
    pub applied_appearance: AppearanceSettings,
}

impl Lucompositor {
    pub fn new(
        event_loop: &mut EventLoop<Self>,
        display: Display<Self>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let settings = CompositorSettings::new()?;
        Self::new_with_settings(event_loop, display, settings, true)
    }

    #[cfg(test)]
    pub(crate) fn new_for_test() -> (
        EventLoop<'static, Self>,
        Self,
        std::sync::MutexGuard<'static, ()>,
    ) {
        let mut event_loop: EventLoop<'static, Self> = EventLoop::try_new().unwrap();
        let display: Display<Self> = Display::new().unwrap();
        let (settings, guard) = CompositorSettings::new_memory_for_test();
        let state = Self::new_with_settings(&mut event_loop, display, settings, false).unwrap();
        (event_loop, state, guard)
    }

    fn new_with_settings(
        event_loop: &mut EventLoop<Self>,
        display: Display<Self>,
        settings: CompositorSettings,
        listen_socket: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start_time = std::time::Instant::now();

        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let decoration_state = XdgDecorationState::new::<Self>(&dh);
        let activation_state = XdgActivationState::new::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let fractional_scale_manager_state = FractionalScaleManagerState::new::<Self>(&dh);
        let foreign_toplevel_state = ForeignToplevelManagementState::new::<Self>(&dh);
        let workspace_state = WorkspaceState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let popups = PopupManager::default();
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&dh);

        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);

        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "winit");

        let pointer_settings = settings.pointer();
        let output_scale_settings = settings.output_scale_settings();
        let keyboard_settings = settings.keyboard();
        let appearance_settings = settings.appearance();
        let cursor_manager =
            CursorManager::new(&appearance_settings.cursor_theme, appearance_settings.cursor_size);
        let xkb_config = XkbConfig {
            model: &keyboard_settings.model,
            layout: &keyboard_settings.layout,
            variant: &keyboard_settings.variant,
            options: keyboard_settings.options.clone(),
            ..Default::default()
        };
        if let Err(error) = seat.add_keyboard(
            xkb_config,
            keyboard_settings.repeat_delay,
            keyboard_settings.repeat_rate,
        ) {
            tracing::warn!(?error, "failed to apply configured XKB keymap; falling back to default");
            seat.add_keyboard(
                XkbConfig::default(),
                keyboard_settings.repeat_delay,
                keyboard_settings.repeat_rate,
            )?;
        }

        seat.add_pointer();

        let space = Space::default();

        let socket_name = if listen_socket {
            Self::init_wayland_listener(display, event_loop)?
        } else {
            Self::attach_display(display, event_loop)?;
            OsString::from("wayland-test")
        };

        let loop_signal = event_loop.get_signal();

        Ok(Self {
            start_time,
            display_handle: dh,

            space,
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            decoration_state,
            activation_state,
            viewporter_state,
            fractional_scale_manager_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            popups,
            popup_grab: None,
            popup_return_focus: None,
            layer_shell_state,
            xwayland_shell_state,
            xwm: None,
            xdisplay: None,
            seat,
            shortcut_keys: HashSet::new(),
            pending_placement: HashSet::new(),
            cascade_index: 0,
            maximized_windows: HashMap::new(),
            tiled_windows: HashMap::new(),
            minimized_windows: HashMap::new(),
            fullscreen_windows: HashMap::new(),
            window_parents: HashMap::new(),
            foreign_toplevel_state,
            workspace_state,
            settings,
            cursor_status: CursorImageStatus::default_named(),
            cursor_manager,
            decorations: HashMap::new(),
            pending_clipboard_mime: None,
            clipboard_capture: None,
            window_mru: Vec::new(),
            switcher: SwitcherState::default(),
            session: None,
            applied_keyboard: keyboard_settings,
            active_workspace: 0,
            window_workspaces: HashMap::new(),
            hidden_workspace_windows: HashMap::new(),
            hidden_workspace_fullscreen: HashMap::new(),
            libinput_devices: Vec::new(),
            applied_pointer: pointer_settings,
            applied_output_scale: output_scale_settings,
            applied_appearance: appearance_settings,
        })
    }

    fn init_wayland_listener(
        display: Display<Lucompositor>,
        event_loop: &mut EventLoop<Self>,
    ) -> Result<OsString, Box<dyn std::error::Error>> {
        let listening_socket = ListeningSocketSource::new_auto()?;

        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle.insert_source(listening_socket, move |client_stream, _, state| {
            if let Err(error) = state
                .display_handle
                .insert_client(client_stream, Arc::new(ClientState::default()))
            {
                tracing::warn!(?error, "failed to accept Wayland client");
            }
        })?;

        Self::attach_display(display, event_loop)?;

        Ok(socket_name)
    }

    fn attach_display(
        display: Display<Lucompositor>,
        event_loop: &mut EventLoop<Self>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        event_loop.handle().insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, state| {
                if let Err(error) = unsafe { display.get_mut().dispatch_clients(state) } {
                    tracing::error!(?error, "failed to dispatch Wayland clients");
                    state.loop_signal.stop();
                }
                Ok(PostAction::Continue)
            },
        )?;
        Ok(())
    }

    pub fn layer_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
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
        None
    }

    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if let Some(hit) = self.layer_surface_under(pos) {
            return Some(hit);
        }

        self.space.element_under(pos).and_then(|(window, location)| {
            window
                .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + location).to_f64()))
        })
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
