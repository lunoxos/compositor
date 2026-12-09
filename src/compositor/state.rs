use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    sync::Arc,
};

use smithay::{
    backend::{
        renderer::element::memory::MemoryRenderBuffer,
        session::{Session, libseat::LibSeatSession},
    },
    desktop::{PopupGrab, PopupManager, Space, Window, WindowSurfaceType, layer_map_for_output},
    input::{
        Seat, SeatState,
        keyboard::{Keycode, XkbConfig},
        pointer::CursorImageStatus,
    },
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        input::{AccelProfile, Device as LibinputDevice},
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
    },
};

use crate::{
    core::{
        settings::{
            CompositorSettings, FractionalScalingMode, KeyboardSettings, OutputScaleSettings,
            PointerAccelProfile, PointerSettings,
        },
        window::{FullscreenWindow, MinimizedWindow, TiledWindow},
    },
    compositor::switcher::SwitcherState,
    frames::cursor::default_pointer_buffer,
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

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub decoration_state: XdgDecorationState,
    pub activation_state: XdgActivationState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_manager_state: FractionalScaleManagerState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Lucompositor>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrab<Lucompositor>>,
    /// The window to give keyboard focus back to when a panel popup (the app menu) closes.
    pub popup_return_focus: Option<WlSurface>,

    pub seat: Seat<Self>,
    pub shortcut_keys: HashSet<Keycode>,
    /// New windows still waiting for their first buffer, so their size is unknown.
    pub pending_placement: HashSet<WlSurface>,
    /// Windows cascaded so far; picks the next cascade position.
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
    pub cursor_buffer: MemoryRenderBuffer,
    pub rebuild_requested: bool,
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
}

fn apply_pointer_settings(device: &mut LibinputDevice, settings: PointerSettings) {
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(settings.tap_to_click);
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(settings.natural_scroll);
    }
    if device.config_accel_is_available() {
        let profile = match settings.accel_profile {
            PointerAccelProfile::Adaptive => AccelProfile::Adaptive,
            PointerAccelProfile::Flat => AccelProfile::Flat,
        };
        let _ = device.config_accel_set_profile(profile);
        let _ = device.config_accel_set_speed(settings.speed);
    }
    let _ = device.config_left_handed_set(settings.left_handed);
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

        // Initialize protocols needed for displaying windows.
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

        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        // Data device is responsible for clipboard and drag-and-drop.
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "winit");

        // Notify clients that we have a keyboard; hotplug tracking is future work.
        let pointer_settings = settings.pointer();
        let output_scale_settings = settings.output_scale_settings();
        let keyboard_settings = settings.keyboard();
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

        // Notify clients that we have a pointer (mouse).
        seat.add_pointer();

        // A space represents a two-dimensional plane where Windows and Outputs are mapped.
        let space = Space::default();

        // Setup a Wayland socket (skipped in headless tests) and attach the display to the loop.
        let socket_name = if listen_socket {
            Self::init_wayland_listener(display, event_loop)?
        } else {
            Self::attach_display(display, event_loop)?;
            OsString::from("wayland-test")
        };

        // Get the loop signal, used to stop the event loop.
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
            cursor_buffer: default_pointer_buffer(),
            rebuild_requested: false,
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
        })
    }

    pub(crate) fn sync_keyboard_settings(&mut self) {
        let desired = self.settings.keyboard();
        if desired == self.applied_keyboard {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };

        let xkb_changed = desired.model != self.applied_keyboard.model
            || desired.layout != self.applied_keyboard.layout
            || desired.variant != self.applied_keyboard.variant
            || desired.options != self.applied_keyboard.options;
        let repeat_changed = desired.repeat_delay != self.applied_keyboard.repeat_delay
            || desired.repeat_rate != self.applied_keyboard.repeat_rate;

        if xkb_changed {
            let xkb = XkbConfig {
                model: &desired.model,
                layout: &desired.layout,
                variant: &desired.variant,
                options: desired.options.clone(),
                ..Default::default()
            };
            if let Err(error) = keyboard.set_xkb_config(self, xkb) {
                tracing::warn!(?error, "failed to update XKB keyboard settings");
            }
        }
        if repeat_changed {
            keyboard.change_repeat_info(desired.repeat_rate, desired.repeat_delay);
        }
        self.applied_keyboard = desired;
    }

    pub(crate) fn cycle_keyboard_layout(&mut self) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.with_xkb_state(self, |mut context| {
                context.cycle_next_layout();
            });
        }
    }

    pub(crate) fn switch_vt(&mut self, vt: i32) {
        if !self.settings.allow_vt_switching() {
            tracing::debug!(vt, "VT switching is disabled by settings");
            return;
        }
        if self.session.is_none() {
            return;
        }
        self.cancel_window_switcher();
        if let Some(session) = self.session.as_mut()
            && let Err(error) = session.change_vt(vt)
        {
            tracing::warn!(vt, ?error, "failed to switch VT");
        }
    }

    pub(crate) fn register_libinput_device(&mut self, mut device: LibinputDevice) {
        apply_pointer_settings(&mut device, self.applied_pointer);
        if !self.libinput_devices.contains(&device) {
            self.libinput_devices.push(device);
        }
    }

    pub(crate) fn unregister_libinput_device(&mut self, device: &LibinputDevice) {
        self.libinput_devices.retain(|candidate| candidate != device);
    }

    pub(crate) fn sync_pointer_settings(&mut self) {
        let desired = self.settings.pointer();
        if desired == self.applied_pointer {
            return;
        }
        for device in &mut self.libinput_devices {
            apply_pointer_settings(device, desired);
        }
        self.applied_pointer = desired;
    }

    pub(crate) fn sync_output_scale(&mut self) {
        let desired = self.settings.output_scale_settings();
        if desired == self.applied_output_scale {
            return;
        }
        if !desired.enable_fractional_scaling
            && (desired.requested_scale - desired.effective_scale).abs() > 1e-6
        {
            tracing::warn!(
                requested = desired.requested_scale,
                fallback = desired.effective_scale,
                "fractional scaling disabled with non-integer output-scale; falling back to default scale"
            );
        }
        if desired.enable_fractional_scaling
            && desired.mode == FractionalScalingMode::ScaleUp
            && (desired.effective_scale - desired.effective_scale.round()).abs() > 1e-6
        {
            tracing::debug!(
                scale = desired.effective_scale,
                non_fractional_scale = desired.non_fractional_scale(),
                "fractional-scaling-mode=scale-up configured; native Wayland clients use wp_fractional_scale_v1 while Smithay wl_output integer scale remains scale-down"
            );
        }

        let scale = desired.smithay_scale();
        let preferred = desired.preferred_client_scale();
        let outputs: Vec<_> = self.space.outputs().cloned().collect();
        for output in &outputs {
            output.change_current_state(None, None, Some(scale), None);
            let mut layer_map = layer_map_for_output(output);
            layer_map.arrange();
            for layer in layer_map.layers() {
                layer.layer_surface().send_configure();
            }
            drop(layer_map);
            self.resize_maximized_windows_for_output(output);
        }

        self.applied_output_scale = desired;
        self.update_fractional_scales_for_all_surfaces(preferred);
    }

    fn init_wayland_listener(
        display: Display<Lucompositor>,
        event_loop: &mut EventLoop<Self>,
    ) -> Result<OsString, Box<dyn std::error::Error>> {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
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
        // Add the display itself to the event loop so client events are dispatched.
        event_loop.handle().insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, state| {
                // Safety: we don't drop the display
                if let Err(error) = unsafe { display.get_mut().dispatch_clients(state) } {
                    tracing::error!(?error, "failed to dispatch Wayland clients");
                    state.loop_signal.stop();
                }
                Ok(PostAction::Continue)
            },
        )?;
        Ok(())
    }

    /// The surface of a Top or Overlay layer surface (a panel) under `pos`, if any.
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
        // Panels (Top and Overlay layers) take priority over windows.
        if let Some(hit) = self.layer_surface_under(pos) {
            return Some(hit);
        }

        // Fall back to normal windows in Space.
        self.space.element_under(pos).and_then(|(window, location)| {
            window
                .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + location).to_f64()))
        })
    }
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
