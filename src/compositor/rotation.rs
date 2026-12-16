use gio::{glib, prelude::*};
use smithay::{
    desktop::layer_map_for_output,
    output::Output,
    reexports::calloop::channel::{self, Event},
    utils::Transform,
    wayland::compositor::with_states,
};

use crate::{
    compositor::Lucompositor,
    core::monitors::output_key,
    wayland::output_management::PlannedOutput,
};

const SENSOR_PROXY: &str = "net.hadess.SensorProxy";
const SENSOR_PATH: &str = "/net/hadess/SensorProxy";

pub struct AutoPlaced;

pub fn transform_for(orientation: &str) -> Option<Transform> {
    match orientation {
        "normal" => Some(Transform::Normal),
        "bottom-up" => Some(Transform::_180),
        "left-up" => Some(Transform::_90),
        "right-up" => Some(Transform::_270),
        _ => None,
    }
}

pub fn is_internal_panel(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|prefix| connector.starts_with(prefix))
}

pub fn mark_auto_placed(surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) {
    with_states(surface, |states| {
        states.data_map.insert_if_missing(|| AutoPlaced);
    });
}

fn is_auto_placed(surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) -> bool {
    with_states(surface, |states| states.data_map.get::<AutoPlaced>().is_some())
}

fn watch_accelerometer(sender: channel::Sender<Transform>) {
    let spawned = std::thread::Builder::new().name("lunox-rotation".into()).spawn(move || {
        let context = glib::MainContext::new();
        let Ok(_guard) = context.acquire() else {
            return;
        };
        context
            .with_thread_default(|| {
                let proxy = match gio::DBusProxy::for_bus_sync(
                    gio::BusType::System,
                    gio::DBusProxyFlags::NONE,
                    None,
                    SENSOR_PROXY,
                    SENSOR_PATH,
                    SENSOR_PROXY,
                    None::<&gio::Cancellable>,
                ) {
                    Ok(proxy) => proxy,
                    Err(error) => {
                        tracing::info!(%error, "no iio-sensor-proxy; automatic screen rotation is off");
                        return;
                    }
                };
                let has_accelerometer = proxy
                    .cached_property("HasAccelerometer")
                    .and_then(|value| value.get::<bool>())
                    .unwrap_or(false);
                if !has_accelerometer {
                    tracing::info!("no accelerometer; automatic screen rotation is off");
                    return;
                }
                if let Err(error) = proxy.call_sync("ClaimAccelerometer", None, gio::DBusCallFlags::NONE, -1, None::<&gio::Cancellable>) {
                    tracing::warn!(%error, "iio-sensor-proxy refused the accelerometer");
                    return;
                }
                let send = move |proxy: &gio::DBusProxy| {
                    if let Some(transform) = proxy
                        .cached_property("AccelerometerOrientation")
                        .and_then(|value| value.str().and_then(transform_for))
                    {
                        let _ = sender.send(transform);
                    }
                };
                send(&proxy);
                proxy.connect_local("g-properties-changed", false, move |values| {
                    if let Some(proxy) = values.first().and_then(|value| value.get::<gio::DBusProxy>().ok()) {
                        send(&proxy);
                    }
                    None
                });
                glib::MainLoop::new(Some(&context), false).run();
            })
            .ok();
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not watch the accelerometer");
    }
}

impl Lucompositor {
    pub(crate) fn start_auto_rotation(&mut self) {
        let (sender, receiver) = channel::channel();
        let inserted = self.handle.insert_source(receiver, |event, _, state| {
            if let Event::Msg(transform) = event {
                state.device_orientation = Some(transform);
                state.sync_auto_rotation();
            }
        });
        match inserted {
            Ok(_) => watch_accelerometer(sender),
            Err(error) => tracing::warn!(error = %error.error, "automatic screen rotation is off"),
        }
    }

    pub(crate) fn sync_auto_rotation(&mut self) {
        let Some(transform) = self.device_orientation else {
            return;
        };
        if self.settings.orientation_lock() {
            return;
        }
        let Some(panel) = self.space.outputs().find(|output| is_internal_panel(&output.name())).cloned() else {
            return;
        };
        if panel.current_transform() == transform {
            return;
        }
        let planned = PlannedOutput {
            enabled: true,
            mode: None,
            position: None,
            transform: Some(transform),
            scale: None,
        };
        self.apply_output_plan(vec![(panel, planned)]);
        self.output_configuration_changed();
    }

    pub(crate) fn primary_output(&self) -> Option<Output> {
        let key = self.settings.primary_monitor();
        if key.is_empty() {
            return None;
        }
        self.space.outputs().find(|output| output_key(output) == key).cloned()
    }

    pub(crate) fn sync_primary_monitor(&mut self) {
        let wanted = self.settings.primary_monitor();
        if wanted == self.applied_primary_monitor {
            return;
        }
        self.applied_primary_monitor = wanted;
        let Some(primary) = self.primary_output() else {
            return;
        };
        let others: Vec<Output> = self.space.outputs().filter(|output| **output != primary).cloned().collect();
        let mut moved = Vec::new();
        let mut touched = Vec::new();
        for output in others {
            let mut map = layer_map_for_output(&output);
            let layers: Vec<_> = map.layers().filter(|layer| is_auto_placed(layer.wl_surface())).cloned().collect();
            for layer in &layers {
                map.unmap_layer(layer);
            }
            map.arrange();
            for layer in map.layers() {
                layer.layer_surface().send_configure();
            }
            drop(map);
            if !layers.is_empty() {
                touched.push(output);
                moved.extend(layers);
            }
        }
        if moved.is_empty() {
            return;
        }
        let mut map = layer_map_for_output(&primary);
        for layer in &moved {
            if let Err(error) = map.map_layer(layer) {
                tracing::warn!(?error, "could not move a layer surface to the primary monitor");
            }
        }
        map.arrange();
        for layer in map.layers() {
            layer.layer_surface().send_configure();
        }
        drop(map);
        touched.push(primary);
        for output in &touched {
            self.resize_maximized_windows_for_output(output);
        }
        self.update_layer_keyboard_focus();
        tracing::info!(count = moved.len(), "moved layer surfaces to the primary monitor");
    }
}

#[cfg(test)]
#[path = "../../tests/rotation.rs"]
mod tests;
