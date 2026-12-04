use gio::{prelude::SettingsExt, Settings, SettingsSchemaSource};
use std::{error::Error, io};

const SCHEMA_ID: &str = "org.lunox.compositor";

pub struct CompositorSettings {
    settings: Settings,
}

impl CompositorSettings {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        let parent = SettingsSchemaSource::default();
        let source = SettingsSchemaSource::from_directory(
            env!("LUCOMPOSITOR_SCHEMA_DIR"),
            parent.as_ref(),
            false,
        )?;
        let schema = source.lookup(SCHEMA_ID, true).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("GSettings schema {SCHEMA_ID} was not compiled"),
            )
        })?;

        Ok(Self {
            settings: Settings::new_full(&schema, None::<&gio::SettingsBackend>, None),
        })
    }

    pub fn drag_threshold(&self) -> u32 {
        self.settings.uint("drag-threshold")
    }

    pub fn unmaximize_on_drag(&self) -> bool {
        self.settings.boolean("unmaximize-on-drag")
    }

}
