use smithay::{
    output::Output,
    reexports::{
        drm::control::{Device as ControlDevice, ResourceHandle, connector, property},
        wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type,
    },
    wayland::{compositor::with_states, content_type::ContentTypeSurfaceCachedState},
};

use crate::{compositor::Lucompositor, core::window::managed_surface};

pub fn hdmi_content_type(kind: Type) -> &'static str {
    match kind {
        Type::Photo => "Photo",
        Type::Video => "Cinema",
        Type::Game => "Game",
        _ => "No Data",
    }
}

pub(super) struct ContentTypeProperty {
    handle: property::Handle,
    values: Vec<(String, u64)>,
}

impl ContentTypeProperty {
    pub(super) fn find(device: &impl ControlDevice, connector: connector::Handle) -> Option<Self> {
        let properties = device.get_properties(connector).ok()?;
        let (handles, _) = properties.as_props_and_values();
        handles.iter().find_map(|handle| {
            let info = device.get_property(*handle).ok()?;
            if info.name().to_bytes() != b"content type" {
                return None;
            }
            let property::ValueType::Enum(values) = info.value_type() else {
                return None;
            };
            let (_, entries) = values.values();
            Some(Self {
                handle: *handle,
                values: entries
                    .iter()
                    .map(|entry| (entry.name().to_string_lossy().into_owned(), entry.value()))
                    .collect(),
            })
        })
    }

    pub(super) fn value(&self, name: &str) -> Option<u64> {
        self.values
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| *value)
    }

    pub(super) fn set<H: ResourceHandle>(&self, device: &impl ControlDevice, connector: H, value: u64) -> std::io::Result<()> {
        device.set_property(connector, self.handle, value)
    }
}

impl Lucompositor {
    pub(crate) fn output_content_type(&self, output: &Output) -> Type {
        let Some(surface) = self
            .covering_fullscreen_window(output)
            .and_then(|fullscreen| managed_surface(&fullscreen.window))
        else {
            return Type::None;
        };
        with_states(&surface, |states| {
            *states
                .cached_state
                .get::<ContentTypeSurfaceCachedState>()
                .current()
                .content_type()
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/content_type.rs"]
mod tests;
