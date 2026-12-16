use std::sync::{Arc, Mutex, MutexGuard};

use smithay::{
    desktop::layer_map_for_output,
    output::{Mode, Output},
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource,
            backend::{ClientId, GlobalId},
            protocol::wl_output::Transform as WlTransform,
        },
    },
    utils::{Logical, Point, Transform},
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::compositor::Lucompositor;

const VERSION: u32 = 3;

pub type ModeSetter = Box<dyn FnMut(&mut Lucompositor, &Output, Mode) -> bool>;
pub type PowerSetter = Box<dyn FnMut(&mut Lucompositor, &Output, bool) -> bool>;

pub struct OutputManagementState {
    serial: u32,
    managers: Vec<ManagerInstance>,
    _global: GlobalId,
}

struct ManagerInstance {
    manager: ZwlrOutputManagerV1,
    heads: Vec<HeadInstance>,
}

struct HeadInstance {
    output: Output,
    head: ZwlrOutputHeadV1,
    modes: Vec<(Mode, ZwlrOutputModeV1)>,
}

#[derive(Debug, Clone, Copy)]
pub struct OutputManagerData;

pub struct HeadData;

pub struct ModeData {
    mode: Mode,
}

pub struct ConfigurationData {
    serial: u32,
    inner: Mutex<Configuration>,
}

#[derive(Default)]
struct Configuration {
    used: bool,
    heads: Vec<ConfiguredHead>,
}

struct ConfiguredHead {
    output: Output,
    enabled: bool,
    changes: Arc<Mutex<HeadChanges>>,
}

pub struct ConfigurationHeadData {
    changes: Arc<Mutex<HeadChanges>>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct HeadChanges {
    pub mode: Option<ModeChoice>,
    pub position: Option<Point<i32, Logical>>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModeChoice {
    Listed(Mode),
    Custom { width: i32, height: i32, refresh: i32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedOutput {
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub position: Option<Point<i32, Logical>>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

pub fn transform_from_wayland(transform: WlTransform) -> Option<Transform> {
    Some(match transform {
        WlTransform::Normal => Transform::Normal,
        WlTransform::_90 => Transform::_90,
        WlTransform::_180 => Transform::_180,
        WlTransform::_270 => Transform::_270,
        WlTransform::Flipped => Transform::Flipped,
        WlTransform::Flipped90 => Transform::Flipped90,
        WlTransform::Flipped180 => Transform::Flipped180,
        WlTransform::Flipped270 => Transform::Flipped270,
        _ => return None,
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn match_custom_mode(modes: &[Mode], width: i32, height: i32, refresh: i32) -> Option<Mode> {
    let same_size = modes.iter().filter(|mode| mode.size.w == width && mode.size.h == height);
    if refresh <= 0 {
        return same_size.max_by_key(|mode| mode.refresh).copied();
    }
    same_size
        .filter(|mode| (mode.refresh - refresh).abs() <= 1_000)
        .min_by_key(|mode| (mode.refresh - refresh).abs())
        .copied()
}

pub fn plan_output(modes: &[Mode], enabled: bool, changes: HeadChanges) -> Result<PlannedOutput, &'static str> {
    if !enabled {
        return Ok(PlannedOutput {
            enabled,
            mode: None,
            position: None,
            transform: None,
            scale: None,
        });
    }
    let mode = match changes.mode {
        None => None,
        Some(ModeChoice::Listed(mode)) if modes.contains(&mode) => Some(mode),
        Some(ModeChoice::Listed(_)) => return Err("the monitor does not offer that mode"),
        Some(ModeChoice::Custom { width, height, refresh }) => {
            Some(match_custom_mode(modes, width, height, refresh).ok_or("custom modes are not supported")?)
        }
    };
    if changes.scale.is_some_and(|scale| !scale.is_finite() || !(0.5..=4.0).contains(&scale)) {
        return Err("the scale must be between 0.5 and 4");
    }
    Ok(PlannedOutput {
        enabled,
        mode,
        position: changes.position,
        transform: changes.transform,
        scale: changes.scale,
    })
}

impl OutputManagementState {
    pub fn new(display_handle: &DisplayHandle) -> Self {
        let global = display_handle.create_global::<Lucompositor, ZwlrOutputManagerV1, _>(VERSION, OutputManagerData);
        Self {
            serial: 0,
            managers: Vec::new(),
            _global: global,
        }
    }
}

impl HeadInstance {
    fn announce(display_handle: &DisplayHandle, manager: &ZwlrOutputManagerV1, output: &Output) -> Option<Self> {
        let client = manager.client()?;
        let head = client
            .create_resource::<ZwlrOutputHeadV1, HeadData, Lucompositor>(display_handle, manager.version(), HeadData)
            .ok()?;
        manager.head(&head);
        head.name(output.name());
        head.description(output.description());
        let physical = output.physical_properties();
        head.physical_size(physical.size.w, physical.size.h);
        let preferred = output.preferred_mode();
        let mut modes = Vec::new();
        for mode in output.modes() {
            let Ok(resource) = client.create_resource::<ZwlrOutputModeV1, ModeData, Lucompositor>(
                display_handle,
                head.version(),
                ModeData { mode },
            ) else {
                continue;
            };
            head.mode(&resource);
            resource.size(mode.size.w, mode.size.h);
            resource.refresh(mode.refresh);
            if preferred == Some(mode) {
                resource.preferred();
            }
            modes.push((mode, resource));
        }
        if head.version() >= 2 {
            head.make(physical.make);
            head.model(physical.model);
            head.serial_number(physical.serial_number);
        }
        Some(Self {
            output: output.clone(),
            head,
            modes,
        })
    }

    fn send_state(&self, position: Option<Point<i32, Logical>>) {
        let Some(position) = position else {
            self.head.enabled(0);
            return;
        };
        self.head.enabled(1);
        if let Some(current) = self.output.current_mode()
            && let Some((_, mode)) = self.modes.iter().find(|(mode, _)| *mode == current)
        {
            self.head.current_mode(mode);
        }
        self.head.position(position.x, position.y);
        self.head.transform(self.output.current_transform().into());
        self.head.scale(self.output.current_scale().fractional_scale());
    }

    fn finish(&self) {
        for (_, mode) in &self.modes {
            mode.finished();
        }
        self.head.finished();
    }
}

impl Lucompositor {
    fn current_outputs(&self) -> Vec<(Output, Option<Point<i32, Logical>>)> {
        self.space
            .outputs()
            .filter_map(|output| Some((output.clone(), Some(self.space.output_geometry(output)?.loc))))
            .chain(self.disabled_outputs.iter().map(|output| (output.clone(), None)))
            .collect()
    }

    pub(crate) fn output_configuration_changed(&mut self) {
        let outputs = self.current_outputs();
        let display_handle = self.display_handle.clone();
        let state = &mut self.output_management_state;
        state.serial = state.serial.wrapping_add(1);
        for instance in &mut state.managers {
            instance.heads.retain(|head| {
                let keep = outputs.iter().any(|(output, _)| *output == head.output);
                if !keep {
                    head.finish();
                }
                keep
            });
            for (output, position) in &outputs {
                if let Some(head) = instance.heads.iter().find(|head| head.output == *output) {
                    head.send_state(*position);
                } else if let Some(head) = HeadInstance::announce(&display_handle, &instance.manager, output) {
                    head.send_state(*position);
                    instance.heads.push(head);
                }
            }
            instance.manager.done(state.serial);
        }
        self.outputs_changed_for_color();
    }

    fn set_output_power(&mut self, output: &Output, on: bool) -> bool {
        let Some(mut setter) = self.output_power_setter.take() else {
            return false;
        };
        let changed = setter(self, output, on);
        if self.output_power_setter.is_none() {
            self.output_power_setter = Some(setter);
        }
        if !changed {
            return false;
        }
        if on {
            self.disabled_outputs.retain(|disabled| disabled != output);
            self.attach_output(output);
        } else {
            self.detach_output(output);
            self.disabled_outputs.push(output.clone());
        }
        tracing::info!(output = %output.name(), on, "turned a monitor on or off");
        true
    }

    fn set_output_mode(&mut self, output: &Output, mode: Mode) -> bool {
        let Some(mut setter) = self.output_mode_setter.take() else {
            return false;
        };
        let changed = setter(self, output, mode);
        if self.output_mode_setter.is_none() {
            self.output_mode_setter = Some(setter);
        }
        changed
    }

    pub(crate) fn apply_output_plan(&mut self, plan: Vec<(Output, PlannedOutput)>) -> bool {
        let mut applied = true;
        let mut positions = Vec::new();
        for (output, planned) in &plan {
            let is_on = !self.disabled_outputs.contains(output);
            if is_on != planned.enabled && !self.set_output_power(output, planned.enabled) {
                tracing::warn!(output = %output.name(), on = planned.enabled, "could not turn the monitor on or off");
                applied = false;
                continue;
            }
            if !planned.enabled {
                continue;
            }
            if let Some(mode) = planned.mode
                && output.current_mode() != Some(mode)
                && !self.set_output_mode(output, mode)
            {
                tracing::warn!(output = %output.name(), ?mode, "could not switch the monitor to the requested mode");
                applied = false;
                continue;
            }
            if let Some(transform) = planned.transform {
                output.change_current_state(None, Some(transform), None, None);
            }
            if let Some(scale) = planned.scale {
                self.output_scale_overrides.insert(output.name(), scale);
                let settings = self.settings.output_scale_settings().with_requested_scale(scale);
                output.change_current_state(None, None, Some(settings.smithay_scale()), None);
            }
            if let Some(position) = planned.position {
                positions.push((output.clone(), position));
            }
        }
        if positions.is_empty() {
            self.relayout_outputs_horizontally();
        } else {
            self.place_outputs(positions);
        }
        for (output, _) in plan.iter().filter(|(_, planned)| planned.enabled) {
            let mut layer_map = layer_map_for_output(output);
            layer_map.arrange();
            for layer in layer_map.layers() {
                layer.layer_surface().send_configure();
            }
            drop(layer_map);
            self.resize_maximized_windows_for_output(output);
        }
        self.evacuate_windows_outside_outputs();
        self.clamp_pointer_into_outputs();
        self.update_fractional_scales_for_all_surfaces();
        applied
    }

    fn apply_output_configuration(
        &mut self,
        configuration: &ZwlrOutputConfigurationV1,
        data: &ConfigurationData,
        test_only: bool,
    ) {
        let heads: Vec<(Output, bool, HeadChanges)> = {
            let mut inner = lock(&data.inner);
            if inner.used {
                configuration.post_error(
                    zwlr_output_configuration_v1::Error::AlreadyUsed,
                    "this configuration was already applied or tested",
                );
                return;
            }
            inner.used = true;
            inner
                .heads
                .iter()
                .map(|head| (head.output.clone(), head.enabled, *lock(&head.changes)))
                .collect()
        };
        if data.serial != self.output_management_state.serial {
            configuration.cancelled();
            return;
        }
        let outputs = self.current_outputs();
        if outputs
            .iter()
            .any(|(output, _)| !heads.iter().any(|(configured, _, _)| configured == output))
        {
            configuration.post_error(
                zwlr_output_configuration_v1::Error::UnconfiguredHead,
                "every monitor must be enabled or disabled in a configuration",
            );
            return;
        }
        if !heads.iter().any(|(_, enabled, _)| *enabled) {
            tracing::info!("refused a monitor configuration that turns every monitor off");
            configuration.failed();
            return;
        }
        let mut plan = Vec::new();
        for (output, enabled, changes) in heads {
            match plan_output(&output.modes(), enabled, changes) {
                Ok(planned) => plan.push((output, planned)),
                Err(reason) => {
                    tracing::info!(output = %output.name(), reason, "refused a monitor configuration");
                    configuration.failed();
                    return;
                }
            }
        }
        if test_only {
            configuration.succeeded();
            return;
        }
        let outputs: Vec<Output> = plan.iter().map(|(output, _)| output.clone()).collect();
        if self.apply_output_plan(plan) {
            configuration.succeeded();
        } else {
            configuration.failed();
        }
        self.remember_monitor_setups(&outputs);
        self.output_configuration_changed();
    }

    fn remember_monitor_setups(&mut self, outputs: &[Output]) {
        for output in outputs {
            let key = crate::core::monitors::output_key(output);
            let setup = if self.disabled_outputs.contains(output) {
                crate::core::monitors::MonitorSetup {
                    enabled: Some(false),
                    ..self.monitor_setups.get(&key).copied().unwrap_or_default()
                }
            } else {
                crate::core::monitors::MonitorSetup {
                    enabled: None,
                    mode: output.current_mode(),
                    position: self.space.output_geometry(output).map(|geometry| geometry.loc),
                    transform: Some(output.current_transform()),
                    scale: self.output_scale_overrides.get(&output.name()).copied(),
                }
            };
            self.monitor_setups.insert(key, setup);
        }
        crate::core::monitors::save(&self.monitor_setups);
    }
}

impl GlobalDispatch2<ZwlrOutputManagerV1, Lucompositor> for OutputManagerData {
    fn bind(
        &self,
        state: &mut Lucompositor,
        display_handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        data_init: &mut DataInit<'_, Lucompositor>,
    ) {
        let manager = data_init.init(resource, OutputManagerData);
        let mut heads = Vec::new();
        for (output, position) in state.current_outputs() {
            if let Some(head) = HeadInstance::announce(display_handle, &manager, &output) {
                head.send_state(position);
                heads.push(head);
            }
        }
        manager.done(state.output_management_state.serial);
        state
            .output_management_state
            .managers
            .push(ManagerInstance { manager, heads });
    }

    fn can_view(&self, client: &Client) -> bool {
        crate::compositor::state::client_is_unsandboxed(client)
    }
}

impl Dispatch2<ZwlrOutputManagerV1, Lucompositor> for OutputManagerData {
    fn request(
        &self,
        state: &mut Lucompositor,
        _client: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Lucompositor>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data_init.init(
                    id,
                    ConfigurationData {
                        serial,
                        inner: Mutex::new(Configuration::default()),
                    },
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                state
                    .output_management_state
                    .managers
                    .retain(|instance| instance.manager != *manager);
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut Lucompositor, _client: ClientId, manager: &ZwlrOutputManagerV1) {
        state
            .output_management_state
            .managers
            .retain(|instance| instance.manager != *manager);
    }
}

impl Dispatch2<ZwlrOutputHeadV1, Lucompositor> for HeadData {
    fn request(
        &self,
        _state: &mut Lucompositor,
        _client: &Client,
        _head: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Lucompositor>,
    ) {
    }
}

impl Dispatch2<ZwlrOutputModeV1, Lucompositor> for ModeData {
    fn request(
        &self,
        _state: &mut Lucompositor,
        _client: &Client,
        _mode: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Lucompositor>,
    ) {
    }
}

fn head_output(state: &Lucompositor, head: &ZwlrOutputHeadV1) -> Option<Output> {
    state
        .output_management_state
        .managers
        .iter()
        .flat_map(|instance| &instance.heads)
        .find(|instance| instance.head == *head)
        .map(|instance| instance.output.clone())
}

impl Dispatch2<ZwlrOutputConfigurationV1, Lucompositor> for ConfigurationData {
    fn request(
        &self,
        state: &mut Lucompositor,
        _client: &Client,
        configuration: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Lucompositor>,
    ) {
        let configure = |head: &ZwlrOutputHeadV1, enabled: bool| -> Option<Arc<Mutex<HeadChanges>>> {
            let output = head_output(state, head)?;
            let mut inner = lock(&self.inner);
            if inner.heads.iter().any(|configured| configured.output == output) {
                configuration.post_error(
                    zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                    "this monitor is already part of the configuration",
                );
                return None;
            }
            let changes = Arc::new(Mutex::new(HeadChanges::default()));
            inner.heads.push(ConfiguredHead {
                output,
                enabled,
                changes: changes.clone(),
            });
            Some(changes)
        };
        match request {
            zwlr_output_configuration_v1::Request::EnableHead { id, head } => {
                let changes = configure(&head, true).unwrap_or_default();
                data_init.init(id, ConfigurationHeadData { changes });
            }
            zwlr_output_configuration_v1::Request::DisableHead { head } => {
                configure(&head, false);
            }
            zwlr_output_configuration_v1::Request::Apply => {
                state.apply_output_configuration(configuration, self, false);
            }
            zwlr_output_configuration_v1::Request::Test => {
                state.apply_output_configuration(configuration, self, true);
            }
            _ => {}
        }
    }
}

impl Dispatch2<ZwlrOutputConfigurationHeadV1, Lucompositor> for ConfigurationHeadData {
    fn request(
        &self,
        _state: &mut Lucompositor,
        _client: &Client,
        head: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Lucompositor>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let mut changes = lock(&self.changes);
        let already_set = |head: &ZwlrOutputConfigurationHeadV1| {
            head.post_error(Error::AlreadySet, "this property was already set");
        };
        match request {
            Request::SetMode { mode } => {
                let Some(data) = mode.data::<ModeData>() else {
                    head.post_error(Error::InvalidMode, "unknown mode");
                    return;
                };
                if changes.mode.is_some() {
                    return already_set(head);
                }
                changes.mode = Some(ModeChoice::Listed(data.mode));
            }
            Request::SetCustomMode { width, height, refresh } => {
                if width <= 0 || height <= 0 || refresh < 0 {
                    head.post_error(Error::InvalidCustomMode, "invalid custom mode");
                    return;
                }
                if changes.mode.is_some() {
                    return already_set(head);
                }
                changes.mode = Some(ModeChoice::Custom { width, height, refresh });
            }
            Request::SetPosition { x, y } => {
                if changes.position.is_some() {
                    return already_set(head);
                }
                changes.position = Some(Point::from((x, y)));
            }
            Request::SetTransform { transform } => {
                let Some(transform) = transform.into_result().ok().and_then(transform_from_wayland) else {
                    head.post_error(Error::InvalidTransform, "invalid transform");
                    return;
                };
                if changes.transform.is_some() {
                    return already_set(head);
                }
                changes.transform = Some(transform);
            }
            Request::SetScale { scale } => {
                if !scale.is_finite() || scale <= 0.0 {
                    head.post_error(Error::InvalidScale, "invalid scale");
                    return;
                }
                if changes.scale.is_some() {
                    return already_set(head);
                }
                changes.scale = Some(scale);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "../../tests/output_management.rs"]
mod tests;
