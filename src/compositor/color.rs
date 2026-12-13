use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gio::{glib, prelude::*};
use smithay::{output::Output, reexports::calloop::channel};

use crate::{
    compositor::Lucompositor,
    core::color::{Calibration, GammaRequest, colord_device_id, night_factor, night_temperature, parse_vcgt, sun_times, whitepoint},
};

const COLORD: &str = "org.freedesktop.ColorManager";
const COLORD_PATH: &str = "/org/freedesktop/ColorManager";
const COLORD_DEVICE: &str = "org.freedesktop.ColorManager.Device";
const COLORD_PROFILE: &str = "org.freedesktop.ColorManager.Profile";
const GEOCLUE: &str = "org.freedesktop.GeoClue2";
const GEOCLUE_MANAGER_PATH: &str = "/org/freedesktop/GeoClue2/Manager";
const GEOCLUE_CLIENT: &str = "org.freedesktop.GeoClue2.Client";
const GEOCLUE_LOCATION: &str = "org.freedesktop.GeoClue2.Location";
const GEOCLUE_DESKTOP_ID: &str = "lunox-compositor";
const GEOCLUE_CITY_ACCURACY: u32 = 4;
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const CALL_TIMEOUT_MS: i32 = 5000;
pub const NIGHT_LIGHT_CHECK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GammaOutcome {
    Applied,
    Unsupported,
    Failed,
}

pub type GammaSetter = Box<dyn FnMut(&Output, &GammaRequest) -> GammaOutcome>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorOutput {
    pub connector: String,
    pub device_id: String,
    pub make: String,
    pub model: String,
    pub serial: String,
}

enum ColorEvent {
    Location(f64, f64),
    Calibration(String, Option<Calibration>),
}

#[derive(Default)]
pub(crate) struct ColorState {
    service: Option<glib::MainContext>,
    calibrations: HashMap<String, Arc<Calibration>>,
    applied: HashMap<String, GammaRequest>,
    unsupported: HashSet<String>,
    registered: Vec<ColorOutput>,
    wants_location: Option<bool>,
}

struct Colord {
    connection: gio::DBusConnection,
    devices: HashMap<String, (String, gio::SignalSubscription)>,
}

struct Geoclue {
    client: String,
    _updates: gio::SignalSubscription,
}

struct ServiceThread {
    sender: channel::Sender<ColorEvent>,
    colord: Option<Colord>,
    geoclue: Option<Geoclue>,
}

thread_local! {
    static SERVICE: RefCell<Option<ServiceThread>> = const { RefCell::new(None) };
}

fn call(
    connection: &gio::DBusConnection,
    service: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: glib::Variant,
) -> Result<glib::Variant, glib::Error> {
    connection.call_sync(
        Some(service),
        path,
        interface,
        method,
        Some(&parameters),
        None,
        gio::DBusCallFlags::NONE,
        CALL_TIMEOUT_MS,
        None::<&gio::Cancellable>,
    )
}

fn property(connection: &gio::DBusConnection, service: &str, path: &str, interface: &str, name: &str) -> Option<glib::Variant> {
    call(connection, service, path, PROPERTIES, "Get", (interface, name).to_variant())
        .ok()?
        .child_value(0)
        .as_variant()
}

fn set_property(connection: &gio::DBusConnection, path: &str, name: &str, value: glib::Variant) -> Result<glib::Variant, glib::Error> {
    call(connection, GEOCLUE, path, PROPERTIES, "Set", (GEOCLUE_CLIENT, name, value).to_variant())
}

fn device_calibration(connection: &gio::DBusConnection, device: &str) -> Option<Calibration> {
    let profiles = property(connection, COLORD, device, COLORD_DEVICE, "Profiles")?;
    if profiles.n_children() == 0 {
        return None;
    }
    let profile = profiles.child_value(0).str()?.to_string();
    let filename = property(connection, COLORD, &profile, COLORD_PROFILE, "Filename")?.str()?.to_string();
    let bytes = match std::fs::read(&filename) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(%error, %filename, "cannot read the monitor's colour profile");
            return None;
        }
    };
    let calibration = parse_vcgt(&bytes);
    if calibration.is_none() {
        tracing::info!(%filename, "the monitor's colour profile has no calibration curves (vcgt)");
    }
    calibration
}

fn send_calibration(connector: &str, device: &str) {
    SERVICE.with(|service| {
        let service = service.borrow();
        let Some(service) = service.as_ref() else {
            return;
        };
        let Some(colord) = service.colord.as_ref() else {
            return;
        };
        let calibration = device_calibration(&colord.connection, device);
        let _ = service.sender.send(ColorEvent::Calibration(connector.to_string(), calibration));
    });
}

fn register_device(connection: &gio::DBusConnection, output: &ColorOutput) -> Option<String> {
    let mut properties = HashMap::new();
    properties.insert("Kind".to_string(), "display".to_string());
    properties.insert("Mode".to_string(), "physical".to_string());
    properties.insert("Colorspace".to_string(), "rgb".to_string());
    for (key, value) in [("Vendor", &output.make), ("Model", &output.model), ("Serial", &output.serial)] {
        if !value.is_empty() && value != "Unknown" {
            properties.insert(key.to_string(), value.clone());
        }
    }
    properties.insert("XRANDR_name".to_string(), output.connector.clone());
    let created = call(
        connection,
        COLORD,
        COLORD_PATH,
        COLORD,
        "CreateDevice",
        (output.device_id.as_str(), "temp", properties).to_variant(),
    )
    .or_else(|_| {
        call(
            connection,
            COLORD,
            COLORD_PATH,
            COLORD,
            "FindDeviceById",
            (output.device_id.as_str(),).to_variant(),
        )
    });
    match created {
        Ok(reply) => reply.child_value(0).str().map(str::to_string),
        Err(error) => {
            tracing::debug!(%error, device = %output.device_id, "colord did not register the monitor");
            None
        }
    }
}

fn sync_colord(outputs: Vec<ColorOutput>) {
    let added: Vec<(String, String)> = SERVICE.with(|service| {
        let mut service = service.borrow_mut();
        let Some(service) = service.as_mut() else {
            return Vec::new();
        };
        let Some(colord) = service.colord.as_mut() else {
            return Vec::new();
        };
        let wanted: HashSet<&str> = outputs.iter().map(|output| output.connector.as_str()).collect();
        let gone: Vec<String> = colord
            .devices
            .keys()
            .filter(|connector| !wanted.contains(connector.as_str()))
            .cloned()
            .collect();
        for connector in gone {
            if let Some((path, _)) = colord.devices.remove(&connector)
                && let Ok(path) = glib::variant::ObjectPath::try_from(path)
            {
                let _ = call(&colord.connection, COLORD, COLORD_PATH, COLORD, "DeleteDevice", (path,).to_variant());
            }
        }
        let mut added = Vec::new();
        for output in &outputs {
            if colord.devices.contains_key(&output.connector) {
                continue;
            }
            let Some(path) = register_device(&colord.connection, output) else {
                continue;
            };
            let connector = output.connector.clone();
            let device = path.clone();
            let subscription = colord.connection.subscribe_to_signal(
                Some(COLORD),
                Some(COLORD_DEVICE),
                Some("Changed"),
                Some(&path),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| send_calibration(&connector, &device),
            );
            colord.devices.insert(output.connector.clone(), (path.clone(), subscription));
            added.push((output.connector.clone(), path));
        }
        added
    });
    for (connector, path) in added {
        send_calibration(&connector, &path);
    }
}

fn send_location(connection: &gio::DBusConnection, location: &str) {
    let latitude = property(connection, GEOCLUE, location, GEOCLUE_LOCATION, "Latitude").and_then(|value| value.get::<f64>());
    let longitude = property(connection, GEOCLUE, location, GEOCLUE_LOCATION, "Longitude").and_then(|value| value.get::<f64>());
    if let (Some(latitude), Some(longitude)) = (latitude, longitude) {
        SERVICE.with(|service| {
            if let Some(service) = service.borrow().as_ref() {
                let _ = service.sender.send(ColorEvent::Location(latitude, longitude));
            }
        });
    }
}

fn start_geoclue(connection: &gio::DBusConnection) -> Result<(Geoclue, Option<String>), glib::Error> {
    let reply = call(connection, GEOCLUE, GEOCLUE_MANAGER_PATH, "org.freedesktop.GeoClue2.Manager", "GetClient", ().to_variant())?;
    let client = reply.child_value(0).str().unwrap_or_default().to_string();
    set_property(connection, &client, "DesktopId", GEOCLUE_DESKTOP_ID.to_variant())?;
    set_property(connection, &client, "RequestedAccuracyLevel", GEOCLUE_CITY_ACCURACY.to_variant())?;
    let updates_connection = connection.clone();
    let updates = connection.subscribe_to_signal(
        Some(GEOCLUE),
        Some(GEOCLUE_CLIENT),
        Some("LocationUpdated"),
        Some(&client),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            if let Some(location) = signal.parameters.child_value(1).str() {
                send_location(&updates_connection, location);
            }
        },
    );
    call(connection, GEOCLUE, &client, GEOCLUE_CLIENT, "Start", ().to_variant())?;
    let location = property(connection, GEOCLUE, &client, GEOCLUE_CLIENT, "Location")
        .and_then(|value| value.str().map(str::to_string))
        .filter(|location| location != "/");
    Ok((
        Geoclue {
            client,
            _updates: updates,
        },
        location,
    ))
}

fn want_location(wanted: bool) {
    let current = SERVICE.with(|service| {
        let mut service = service.borrow_mut();
        let service = service.as_mut()?;
        let connection = service.colord.as_ref()?.connection.clone();
        Some((connection, service.geoclue.take()))
    });
    let Some((connection, geoclue)) = current else {
        return;
    };
    let geoclue = match (wanted, geoclue) {
        (true, Some(geoclue)) => Some(geoclue),
        (true, None) => match start_geoclue(&connection) {
            Ok((geoclue, location)) => {
                tracing::info!("asked geoclue for the location, for the night light schedule");
                if let Some(location) = location {
                    send_location(&connection, &location);
                }
                Some(geoclue)
            }
            Err(error) => {
                tracing::warn!(%error, "geoclue gave no location; night light uses its manual times");
                None
            }
        },
        (false, Some(geoclue)) => {
            let _ = call(&connection, GEOCLUE, &geoclue.client, GEOCLUE_CLIENT, "Stop", ().to_variant());
            None
        }
        (false, None) => None,
    };
    SERVICE.with(|service| {
        if let Some(service) = service.borrow_mut().as_mut() {
            service.geoclue = geoclue;
        }
    });
}

fn spawn_service(sender: channel::Sender<ColorEvent>) -> Option<glib::MainContext> {
    let connection = match gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) {
        Ok(connection) => connection,
        Err(error) => {
            tracing::warn!(%error, "no system bus; colour profiles and the automatic night light schedule are off");
            return None;
        }
    };
    let context = glib::MainContext::new();
    let thread_context = context.clone();
    let spawned = std::thread::Builder::new().name("lunox-color".into()).spawn(move || {
        let Ok(_guard) = thread_context.acquire() else {
            return;
        };
        thread_context
            .with_thread_default(|| {
                SERVICE.with(|service| {
                    *service.borrow_mut() = Some(ServiceThread {
                        sender,
                        colord: Some(Colord {
                            connection,
                            devices: HashMap::new(),
                        }),
                        geoclue: None,
                    })
                });
                glib::MainLoop::new(Some(&thread_context), false).run();
            })
            .ok();
    });
    match spawned {
        Ok(_) => Some(context),
        Err(error) => {
            tracing::warn!(%error, "could not start the colour service thread");
            None
        }
    }
}

fn local_hours() -> Option<(f64, u32, f64)> {
    let now = glib::DateTime::now_local().ok()?;
    let hours = now.hour() as f64 + now.minute() as f64 / 60.0 + now.seconds() / 3600.0;
    let offset = now.utc_offset().as_seconds() as f64 / 3600.0;
    Some((hours, now.day_of_year() as u32, offset))
}

impl Lucompositor {
    pub(crate) fn start_color_service(&mut self) {
        let (sender, receiver) = channel::channel();
        let inserted = self.handle.insert_source(receiver, |event, _, state| {
            if let channel::Event::Msg(event) = event {
                state.on_color_event(event);
            }
        });
        if let Err(error) = inserted {
            tracing::warn!(error = %error.error, "could not watch the colour service");
            return;
        }
        self.color.service = spawn_service(sender);
        self.sync_color_outputs();
        self.update_gamma();
    }

    fn on_color_event(&mut self, event: ColorEvent) {
        match event {
            ColorEvent::Location(latitude, longitude) => {
                tracing::info!("geoclue reported the location; night light follows sunset and sunrise");
                if self.settings.night_light().location != Some((latitude, longitude)) {
                    self.settings.remember_location(latitude, longitude);
                }
            }
            ColorEvent::Calibration(connector, calibration) => {
                match calibration {
                    Some(calibration) => {
                        tracing::info!(output = %connector, "applying the monitor's colour profile calibration");
                        self.color.calibrations.insert(connector, Arc::new(calibration));
                    }
                    None => {
                        self.color.calibrations.remove(&connector);
                    }
                }
            }
        }
        self.update_gamma();
    }

    pub(crate) fn sync_color_outputs(&mut self) {
        if self.color.service.is_none() {
            return;
        }
        let outputs: Vec<ColorOutput> = self
            .space
            .outputs()
            .map(|output| {
                let properties = output.physical_properties();
                ColorOutput {
                    connector: output.name(),
                    device_id: colord_device_id(&properties.make, &properties.model, &properties.serial_number, &output.name()),
                    make: properties.make,
                    model: properties.model,
                    serial: properties.serial_number,
                }
            })
            .collect();
        if outputs == self.color.registered {
            return;
        }
        self.color.registered = outputs.clone();
        let connectors: HashSet<String> = outputs.iter().map(|output| output.connector.clone()).collect();
        self.color.calibrations.retain(|connector, _| connectors.contains(connector));
        self.color.applied.retain(|connector, _| connectors.contains(connector));
        if let Some(context) = self.color.service.as_ref() {
            context.spawn(async move { sync_colord(outputs) });
        }
    }

    pub(crate) fn outputs_changed_for_color(&mut self) {
        self.sync_color_outputs();
        self.reapply_gamma();
    }

    pub(crate) fn reapply_gamma(&mut self) {
        self.color.applied.clear();
        self.update_gamma();
    }

    fn night_light_temperature(&mut self) -> u32 {
        let night_light = self.settings.night_light();
        let wants_location = night_light.enabled && night_light.automatic;
        if self.color.wants_location != Some(wants_location) {
            self.color.wants_location = Some(wants_location);
            if let Some(context) = self.color.service.as_ref() {
                context.spawn(async move { want_location(wants_location) });
            }
        }
        if !night_light.enabled {
            return crate::core::color::NEUTRAL_TEMPERATURE;
        }
        let Some((now, day, offset)) = local_hours() else {
            return crate::core::color::NEUTRAL_TEMPERATURE;
        };
        let (from, to) = night_light
            .location
            .filter(|_| night_light.automatic)
            .and_then(|(latitude, longitude)| sun_times(latitude, longitude, day, offset))
            .map(|(sunrise, sunset)| (sunset, sunrise))
            .unwrap_or((night_light.from, night_light.to));
        night_temperature(night_light.temperature, night_factor(now, from, to))
    }

    pub(crate) fn update_gamma(&mut self) {
        if self.output_gamma_setter.is_none() {
            return;
        }
        let white = whitepoint(self.night_light_temperature());
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let Some(mut setter) = self.output_gamma_setter.take() else {
            return;
        };
        for output in outputs {
            let name = output.name();
            let request = GammaRequest {
                whitepoint: white,
                calibration: self.color.calibrations.get(&name).cloned(),
            };
            if self.color.applied.get(&name) == Some(&request) || self.color.unsupported.contains(&name) {
                continue;
            }
            match setter(&output, &request) {
                GammaOutcome::Applied => {
                    self.color.applied.insert(name, request);
                }
                GammaOutcome::Unsupported => {
                    tracing::info!(output = %name, "the GPU has no gamma table for this monitor; night light and colour calibration are off on it");
                    self.color.unsupported.insert(name);
                }
                GammaOutcome::Failed => {}
            }
        }
        if self.output_gamma_setter.is_none() {
            self.output_gamma_setter = Some(setter);
        }
    }
}
