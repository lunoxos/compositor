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
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction,
            generic::Generic,
            ping::{Ping, make_ping},
        },
        input::Device as LibinputDevice,
        wayland_server::{
            Client, Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        fractional_scale::FractionalScaleManagerState,
        output::OutputManagerState,
        security_context::{SecurityContext, SecurityContextState},
        selection::data_device::DataDeviceState,
        selection::primary_selection::PrimarySelectionState,
        shell::{
            wlr_layer::WlrLayerShellState,
            xdg::{XdgShellState, decoration::XdgDecorationState},
        },
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        cursor_shape::CursorShapeManagerState,
        pointer_constraints::PointerConstraintsState,
        relative_pointer::RelativePointerManagerState,
        text_input::TextInputManagerState,
        input_method::InputMethodManagerState,
        virtual_keyboard::VirtualKeyboardManagerState,
        idle_notify::IdleNotifierState,
        idle_inhibit::IdleInhibitManagerState,
        session_lock::SessionLockManagerState,
        image_capture_source::{ImageCaptureSourceState, OutputCaptureSourceState, ToplevelCaptureSourceState},
        image_copy_capture::ImageCopyCaptureState,
        xdg_activation::XdgActivationState,
        xwayland_shell::XWaylandShellState,
    },
    xwayland::X11Wm,
};

use crate::{
    frames::capture::CaptureState,
    wayland::session::{IdleInhibitors, SessionLock},
};
use crate::{
    core::{
        settings::{
            AppearanceSettings, CompositorSettings, KeyboardSettings, OutputScaleSettings,
            PointerSettings,
        },
        window::{FullscreenWindow, MinimizedWindow, TiledWindow},
    },
    compositor::{spawn::ChildEnvironment, switcher::SwitcherState},
    frames::cursor::CursorManager,
    wayland::{
        clipboard::ClipboardState,
        foreign_toplevel::ForeignToplevelManagementState,
        workspace::WorkspaceState,
    },
};

pub struct Lucompositor {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub handle: LoopHandle<'static, Lucompositor>,
    pub child_environment: ChildEnvironment,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub decoration_state: XdgDecorationState,
    pub activation_state: XdgActivationState,
    pub security_context_state: SecurityContextState,
    pub viewporter_state: ViewporterState,
    pub cursor_shape_state: CursorShapeManagerState,
    pub pointer_constraints_state: PointerConstraintsState,
    pub(crate) keyboard_shortcuts_inhibit_state: smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
    pub(crate) pointer_gestures_state: smithay::wayland::pointer_gestures::PointerGesturesState,
    pub relative_pointer_state: RelativePointerManagerState,
    pub text_input_state: TextInputManagerState,
    pub input_method_state: InputMethodManagerState,
    pub virtual_keyboard_state: VirtualKeyboardManagerState,
    pub virtual_keymap_active: bool,
    pub idle_notifier_state: IdleNotifierState<Lucompositor>,
    pub idle_inhibit_state: IdleInhibitManagerState,
    pub(crate) idle_inhibitors: IdleInhibitors,
    pub session_lock_state: SessionLockManagerState,
    pub(crate) session_lock: SessionLock,
    pub(crate) last_activity: std::time::Instant,
    pub(crate) screen_blanked: bool,
    pub(crate) redraw_ping: Option<Ping>,
    pub(crate) redraw_hook: Option<Box<dyn FnMut(&mut Lucompositor)>>,
    pub(crate) logind: Option<crate::compositor::logind::Logind>,
    pub(crate) xdg_dialog_state: smithay::wayland::shell::xdg::dialog::XdgDialogState,
    pub(crate) presentation_state: smithay::wayland::presentation::PresentationState,
    pub(crate) single_pixel_buffer_state: smithay::wayland::single_pixel_buffer::SinglePixelBufferState,
    pub(crate) alpha_modifier_state: smithay::wayland::alpha_modifier::AlphaModifierState,
    pub(crate) content_type_state: smithay::wayland::content_type::ContentTypeState,
    pub(crate) xdg_foreign_state: smithay::wayland::xdg_foreign::XdgForeignState,
    pub(crate) toplevel_icon_manager: smithay::wayland::xdg_toplevel_icon::XdgToplevelIconManager,
    pub(crate) system_bell_state: smithay::wayland::xdg_system_bell::XdgSystemBellState,
    pub(crate) fifo_manager_state: smithay::wayland::fifo::FifoManagerState,
    pub(crate) commit_timing_manager_state: smithay::wayland::commit_timing::CommitTimingManagerState,
    pub(crate) monotonic_clock: smithay::utils::Clock<smithay::utils::Monotonic>,
    pub(crate) safe_mode: crate::compositor::safe_mode::SafeMode,
    pub(crate) crash_dialog: Option<crate::frames::crash_dialog::CrashDialog>,
    pub(crate) restart_requested: bool,
    pub(crate) shell_failures: u32,
    pub(crate) buttons_held: u32,
    pub(crate) last_bell: Option<std::time::Instant>,
    pub(crate) hangs: crate::core::window::responsiveness::HangTracker,
    pub(crate) logged_stack: Vec<Option<String>>,
    pub(crate) pending_window_menu: Option<(smithay::desktop::Window, smithay::utils::Point<f64, smithay::utils::Logical>)>,
    pub(crate) last_titlebar_click: Option<(std::time::Instant, smithay::utils::Point<f64, smithay::utils::Logical>, WlSurface)>,
    pub(crate) window_memory: crate::core::window::memory::WindowMemory,
    pub(crate) window_memory_path: Option<std::path::PathBuf>,
    pub(crate) window_memory_saved: Option<String>,
    pub(crate) xwayland_failures: u32,
    pub(crate) xwayland_restart_pending: bool,
    pub(crate) loop_signal_stopping: bool,
    pub image_capture_source_state: ImageCaptureSourceState,
    pub output_capture_source_state: OutputCaptureSourceState,
    pub(crate) toplevel_capture_source_state: ToplevelCaptureSourceState,
    pub(crate) toplevel_list: crate::wayland::toplevel_list::ToplevelList,
    pub(crate) toplevel_icons: crate::wayland::toplevel_icon::ToplevelIcons,
    pub image_copy_capture_state: ImageCopyCaptureState,
    pub(crate) capture: CaptureState,
    pub(crate) gtk_frames: crate::frames::gtk_frames::GtkFrames,
    pub(crate) decoration_hover: Option<(WlSurface, crate::core::settings::TitlebarButton)>,
    pub(crate) decoration_pressed: Option<(WlSurface, crate::core::settings::TitlebarButton)>,
    pub(crate) renderer_context:
        Option<smithay::backend::renderer::ContextId<smithay::backend::renderer::gles::GlesTexture>>,
    pub(crate) animations: crate::frames::window_animations::WindowAnimations,
    pub(crate) dmabuf_state: smithay::wayland::dmabuf::DmabufState,
    pub(crate) dmabuf_global: Option<smithay::wayland::dmabuf::DmabufGlobal>,
    pub(crate) dmabuf_importer: Option<crate::wayland::dmabuf::DmabufImporter>,
    pub(crate) decoration_fades: crate::frames::decoration::DecorationFades,
    pub(crate) decoration_recipes:
        std::collections::HashMap<WlSurface, Vec<crate::frames::window_animations::DecorationPiece>>,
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
    pub ext_data_control_state: smithay::wayland::selection::ext_data_control::DataControlState,
    pub wlr_data_control_state: smithay::wayland::selection::wlr_data_control::DataControlState,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrab<Lucompositor>>,
    pub popup_return_focus: Option<WlSurface>,

    pub seat: Seat<Self>,
    pub shortcut_keys: HashSet<Keycode>,
    pub(crate) media_key_repeat: Option<(Keycode, smithay::reexports::calloop::RegistrationToken)>,
    pub pending_placement: HashSet<WlSurface>,
    pub cascade_index: usize,
    pub(crate) layer_keyboard: Option<WlSurface>,
    pub(crate) debug_gpu_hang: bool,
    pub maximized_windows: HashMap<WlSurface, Rectangle<i32, Logical>>,
    pub tiled_windows: HashMap<WlSurface, TiledWindow>,
    pub minimized_windows: HashMap<WlSurface, MinimizedWindow>,
    pub fullscreen_windows: HashMap<WlSurface, FullscreenWindow>,
    pub window_parents: HashMap<WlSurface, Option<WlSurface>>,
    pub foreign_toplevel_state: ForeignToplevelManagementState,
    pub workspace_state: WorkspaceState,
    pub(crate) output_management_state: crate::wayland::output_management::OutputManagementState,
    pub(crate) output_mode_setter: Option<crate::wayland::output_management::ModeSetter>,
    pub(crate) output_power_setter: Option<crate::wayland::output_management::PowerSetter>,
    pub(crate) output_gamma_setter: Option<crate::compositor::color::GammaSetter>,
    pub(crate) osd_sender: Option<smithay::reexports::calloop::channel::Sender<crate::compositor::osd::OsdLevel>>,
    pub(crate) color: crate::compositor::color::ColorState,
    pub(crate) disabled_outputs: Vec<smithay::output::Output>,
    pub(crate) output_scale_overrides: HashMap<String, f64>,
    pub(crate) monitor_setups: HashMap<String, crate::core::monitors::MonitorSetup>,
    pub(crate) syncobj_state: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    pub settings: CompositorSettings,
    pub cursor_status: CursorImageStatus,
    pub cursor_manager: CursorManager,
    pub(crate) clipboard: ClipboardState,
    pub(crate) client_disconnect_ping: Ping,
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
    pub applied_disable_server_side_decorations: bool,
    pub(crate) applied_primary_monitor: String,
    pub(crate) device_orientation: Option<smithay::utils::Transform>,
}

impl Lucompositor {
    pub fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let settings = CompositorSettings::new()?;
        let mut state = Self::new_with_settings(event_loop, display, settings, true)?;
        state.monitor_setups = crate::core::monitors::load();
        Ok(state)
    }

    pub fn new_safe(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let settings = CompositorSettings::new_defaults()?;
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
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
        settings: CompositorSettings,
        listen_socket: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start_time = std::time::Instant::now();

        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let presentation_state = smithay::wayland::presentation::PresentationState::new::<Self>(&dh, 1);
        let fifo_manager_state = smithay::wayland::fifo::FifoManagerState::new::<Self>(&dh);
        let commit_timing_manager_state = smithay::wayland::commit_timing::CommitTimingManagerState::new::<Self>(&dh);
        let single_pixel_buffer_state =
            smithay::wayland::single_pixel_buffer::SinglePixelBufferState::new::<Self>(&dh);
        let alpha_modifier_state = smithay::wayland::alpha_modifier::AlphaModifierState::new::<Self>(&dh);
        let content_type_state = smithay::wayland::content_type::ContentTypeState::new::<Self>(&dh);
        let xdg_foreign_state = smithay::wayland::xdg_foreign::XdgForeignState::new::<Self>(&dh);
        let toplevel_icon_manager = smithay::wayland::xdg_toplevel_icon::XdgToplevelIconManager::new::<Self>(&dh);
        let system_bell_state = smithay::wayland::xdg_system_bell::XdgSystemBellState::new::<Self>(&dh);
        let xdg_dialog_state = smithay::wayland::shell::xdg::dialog::XdgDialogState::new::<Self>(&dh);
        let decoration_state = XdgDecorationState::new::<Self>(&dh);
        let activation_state = XdgActivationState::new::<Self>(&dh);
        let security_context_state =
            SecurityContextState::new::<Self, _>(&dh, client_is_unsandboxed);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(&dh);
        let keyboard_shortcuts_inhibit_state =
            smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState::new::<Self>(&dh);
        let pointer_gestures_state = smithay::wayland::pointer_gestures::PointerGesturesState::new::<Self>(&dh);
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(&dh);
        let text_input_state = TextInputManagerState::new::<Self>(&dh);
        let input_method_state =
            InputMethodManagerState::new::<Self, _>(&dh, client_is_unsandboxed);
        let virtual_keyboard_state =
            VirtualKeyboardManagerState::new::<Self, _>(&dh, client_is_unsandboxed);
        let idle_notifier_state = IdleNotifierState::new(&dh, event_loop.handle());
        let idle_inhibit_state = IdleInhibitManagerState::new::<Self>(&dh);
        let session_lock_state =
            SessionLockManagerState::new::<Self, _>(&dh, client_is_unsandboxed);
        let image_capture_source_state = ImageCaptureSourceState::new();
        let output_capture_source_state =
            OutputCaptureSourceState::new_with_filter::<Self, _>(&dh, client_is_unsandboxed);
        let toplevel_capture_source_state =
            ToplevelCaptureSourceState::new_with_filter::<Self, _>(&dh, client_is_unsandboxed);
        let toplevel_list = crate::wayland::toplevel_list::ToplevelList::new(&dh);
        let image_copy_capture_state =
            ImageCopyCaptureState::new_with_filter::<Self, _>(&dh, client_is_unsandboxed);
        let fractional_scale_manager_state = FractionalScaleManagerState::new::<Self>(&dh);
        let foreign_toplevel_state = ForeignToplevelManagementState::new::<Self>(&dh);
        let workspace_state = WorkspaceState::new::<Self>(&dh);
        let output_management_state = crate::wayland::output_management::OutputManagementState::new(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let popups = PopupManager::default();
        let layer_shell_state =
            WlrLayerShellState::new_with_filter::<Self, _>(&dh, client_is_unsandboxed);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&dh);

        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);

        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let ext_data_control_state =
            smithay::wayland::selection::ext_data_control::DataControlState::new::<Self, _>(
                &dh,
                Some(&primary_selection_state),
                client_is_unsandboxed,
            );
        let wlr_data_control_state =
            smithay::wayland::selection::wlr_data_control::DataControlState::new::<Self, _>(
                &dh,
                Some(&primary_selection_state),
                client_is_unsandboxed,
            );

        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");

        let pointer_settings = settings.pointer();
        let output_scale_settings = settings.output_scale_settings();
        let keyboard_settings = settings.keyboard();
        if keyboard_settings.current != 0 {
            settings.remember_layout(0);
        }
        let appearance_settings = settings.appearance();
        let disable_server_side_decorations = settings.disable_server_side_decorations();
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
        seat.add_touch();

        let space = Space::default();

        let socket_name = if listen_socket {
            Self::init_wayland_listener(display, event_loop)?
        } else {
            Self::attach_display(display, event_loop)?;
            OsString::from("wayland-test")
        };

        let loop_signal = event_loop.get_signal();
        let (client_disconnect_ping, disconnect_source) = make_ping()?;
        event_loop
            .handle()
            .insert_source(disconnect_source, |_, _, state| {
                state.restore_clipboard_if_orphaned();
            })?;
        let mut child_environment = ChildEnvironment::default();
        child_environment.set("WAYLAND_DISPLAY", socket_name.to_string_lossy());
        child_environment.set("XCURSOR_THEME", appearance_settings.cursor_theme.clone());
        child_environment.set("XCURSOR_SIZE", appearance_settings.cursor_size.to_string());

        Ok(Self {
            start_time,
            display_handle: dh,
            handle: event_loop.handle(),
            child_environment,

            space,
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            decoration_state,
            activation_state,
            security_context_state,
            viewporter_state,
            cursor_shape_state,
            pointer_constraints_state,
            keyboard_shortcuts_inhibit_state,
            pointer_gestures_state,
            relative_pointer_state,
            text_input_state,
            input_method_state,
            virtual_keyboard_state,
            virtual_keymap_active: false,
            idle_notifier_state,
            idle_inhibit_state,
            idle_inhibitors: IdleInhibitors::default(),
            session_lock_state,
            session_lock: SessionLock::default(),
            last_activity: std::time::Instant::now(),
            screen_blanked: false,
            redraw_ping: None,
            redraw_hook: None,
            logind: None,
            xdg_dialog_state,
            presentation_state,
            single_pixel_buffer_state,
            alpha_modifier_state,
            content_type_state,
            xdg_foreign_state,
            toplevel_icon_manager,
            system_bell_state,
            fifo_manager_state,
            commit_timing_manager_state,
            monotonic_clock: smithay::utils::Clock::new(),
            safe_mode: Default::default(),
            crash_dialog: None,
            restart_requested: false,
            shell_failures: 0,
            last_titlebar_click: None,
            buttons_held: 0,
            last_bell: None,
            hangs: Default::default(),
            logged_stack: Vec::new(),
            pending_window_menu: None,
            window_memory: Default::default(),
            window_memory_path: None,
            window_memory_saved: None,
            xwayland_failures: 0,
            xwayland_restart_pending: false,
            loop_signal_stopping: false,
            image_capture_source_state,
            output_capture_source_state,
            toplevel_capture_source_state,
            toplevel_list,
            toplevel_icons: Default::default(),
            image_copy_capture_state,
            capture: CaptureState::default(),
            gtk_frames: Default::default(),
            decoration_hover: None,
            decoration_pressed: None,
            renderer_context: None,
            animations: Default::default(),
            dmabuf_state: smithay::wayland::dmabuf::DmabufState::new(),
            dmabuf_global: None,
            dmabuf_importer: None,
            decoration_recipes: Default::default(),
            decoration_fades: Default::default(),
            fractional_scale_manager_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            ext_data_control_state,
            wlr_data_control_state,
            popups,
            popup_grab: None,
            popup_return_focus: None,
            layer_shell_state,
            xwayland_shell_state,
            xwm: None,
            xdisplay: None,
            seat,
            shortcut_keys: HashSet::new(),
            media_key_repeat: None,
            pending_placement: HashSet::new(),
            cascade_index: 0,
            layer_keyboard: None,
            debug_gpu_hang: false,
            maximized_windows: HashMap::new(),
            tiled_windows: HashMap::new(),
            minimized_windows: HashMap::new(),
            fullscreen_windows: HashMap::new(),
            window_parents: HashMap::new(),
            foreign_toplevel_state,
            workspace_state,
            output_management_state,
            output_mode_setter: None,
            output_power_setter: None,
            output_gamma_setter: None,
            osd_sender: None,
            color: Default::default(),
            disabled_outputs: Vec::new(),
            output_scale_overrides: HashMap::new(),
            monitor_setups: HashMap::new(),
            syncobj_state: None,
            settings,
            cursor_status: CursorImageStatus::default_named(),
            cursor_manager,
            clipboard: ClipboardState::default(),
            client_disconnect_ping,
            window_mru: Vec::new(),
            switcher: SwitcherState::default(),
            session: None,
            applied_keyboard: KeyboardSettings { current: 0, ..keyboard_settings },
            active_workspace: 0,
            window_workspaces: HashMap::new(),
            hidden_workspace_windows: HashMap::new(),
            hidden_workspace_fullscreen: HashMap::new(),
            libinput_devices: Vec::new(),
            applied_pointer: pointer_settings,
            applied_output_scale: output_scale_settings,
            applied_disable_server_side_decorations: disable_server_side_decorations,
            applied_appearance: appearance_settings,
            applied_primary_monitor: String::new(),
            device_orientation: None,
        })
    }

    fn init_wayland_listener(
        display: Display<Lucompositor>,
        event_loop: &mut EventLoop<'static, Self>,
    ) -> Result<OsString, Box<dyn std::error::Error>> {
        let loop_handle = event_loop.handle();
        if let Some((name, listener)) = crate::compositor::socket_handoff::session_socket() {
            tracing::info!(socket = %name, "using the Wayland socket held by the session; apps that reconnect survive restarts");
            loop_handle.insert_source(
                smithay::reexports::calloop::generic::Generic::new(
                    listener,
                    smithay::reexports::calloop::Interest::READ,
                    smithay::reexports::calloop::Mode::Level,
                ),
                |_, listener, state| {
                    loop {
                        match listener.accept() {
                            Ok((client_stream, _)) => {
                                let client_state = ClientState {
                                    disconnect_ping: Some(state.client_disconnect_ping.clone()),
                                    ..ClientState::default()
                                };
                                if let Err(error) = state
                                    .display_handle
                                    .insert_client(client_stream, Arc::new(client_state))
                                {
                                    tracing::warn!(?error, "failed to accept Wayland client");
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(error) => {
                                tracing::warn!(%error, "failed to accept a Wayland connection");
                                break;
                            }
                        }
                    }
                    Ok(smithay::reexports::calloop::PostAction::Continue)
                },
            )?;
            Self::attach_display(display, event_loop)?;
            return Ok(OsString::from(name));
        }

        let listening_socket = ListeningSocketSource::new_auto()?;

        let socket_name = listening_socket.socket_name().to_os_string();

        loop_handle.insert_source(listening_socket, move |client_stream, _, state| {
            let client_state = ClientState {
                disconnect_ping: Some(state.client_disconnect_ping.clone()),
                ..ClientState::default()
            };
            if let Err(error) = state
                .display_handle
                .insert_client(client_stream, Arc::new(client_state))
            {
                tracing::warn!(?error, "failed to accept Wayland client");
            }
        })?;

        Self::attach_display(display, event_loop)?;

        Ok(socket_name)
    }

    fn attach_display(
        display: Display<Lucompositor>,
        event_loop: &mut EventLoop<'static, Self>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        event_loop.handle().insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, state| {
                if let Err(error) = unsafe { display.get_mut().dispatch_clients(state) } {
                    tracing::error!(?error, "failed to dispatch Wayland clients");
                    state.loop_signal_stopping = true;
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
            let fullscreen = self.covering_fullscreen_window(output).is_some();
            for &layer in crate::frames::scene::visible_layers(fullscreen, true) {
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
        if self.is_locked() {
            return self.lock_surface_under(pos);
        }
        if let Some(hit) = self.layer_surface_under(pos) {
            return Some(hit);
        }

        for window in self.space.elements().rev() {
            if let Some(location) = self.space.element_location(window) {
                let render_location = location - window.geometry().loc;
                if let Some((surface, point)) =
                    window.surface_under(pos - render_location.to_f64(), WindowSurfaceType::ALL)
                {
                    return Some((surface, (point + render_location).to_f64()));
                }
            }
            if self.decoration_contains(window, pos) {
                return None;
            }
        }
        None
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    pub security_context: Option<SecurityContext>,
    pub disconnect_ping: Option<Ping>,
}

pub fn client_is_unsandboxed(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|state| state.security_context.is_none())
}

pub const SHELL_SANDBOX_ENGINE: &str = "org.lunox.shell";

pub fn shell_grants(sandbox_engine: Option<&str>, instance_id: Option<&str>, grant: &str) -> bool {
    sandbox_engine == Some(SHELL_SANDBOX_ENGINE)
        && instance_id.is_some_and(|grants| grants.split(',').any(|given| given == grant))
}

pub fn client_may(client: &Client, grant: &str) -> bool {
    client.get_data::<ClientState>().is_none_or(|state| {
        state.security_context.as_ref().is_none_or(|context| {
            shell_grants(context.sandbox_engine.as_deref(), context.instance_id.as_deref(), grant)
        })
    })
}

#[cfg(test)]
#[path = "../../tests/sandbox_grants.rs"]
mod sandbox_grant_tests;

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {
        if let Some(ping) = self.disconnect_ping.as_ref() {
            ping.ping();
        }
    }
}
