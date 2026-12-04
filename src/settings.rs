use gio::{prelude::SettingsExt, Settings, SettingsSchemaSource};
use std::{error::Error, io};

const SCHEMA_ID: &str = "org.lunox.compositor";

pub struct CompositorSettings {
    settings: Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputModeSettings {
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
}

impl OutputModeSettings {
    pub fn uses_preferred_mode(self) -> bool {
        self.width == 0 && self.height == 0 && self.refresh_rate == 0
    }

    pub fn matches_mode(self, width: u32, height: u32, refresh_rate: u32) -> bool {
        (self.width == 0 || self.width == width)
            && (self.height == 0 || self.height == height)
            && (self.refresh_rate == 0 || self.refresh_rate == refresh_rate)
    }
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

    pub fn output_mode(&self) -> OutputModeSettings {
        OutputModeSettings {
            width: self.settings.uint("output-width"),
            height: self.settings.uint("output-height"),
            refresh_rate: self.settings.uint("output-refresh-rate"),
        }
    }

    pub fn output_scale(&self) -> f64 {
        self.settings.double("output-scale")
    }

    pub fn fallback_color(&self) -> Result<[f32; 4], io::Error> {
        parse_hex_color(&self.settings.string("fallback-color"))
    }
}

fn parse_hex_color(value: &str) -> Result<[f32; 4], io::Error> {
    let bytes = value.as_bytes();
    if bytes.len() != 7
        || bytes[0] != b'#'
        || !bytes[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("fallback-color must be a #RRGGBB color, got {value:?}"),
        ));
    }

    let channel = |start| {
        u8::from_str_radix(&value[start..start + 2], 16)
            .map(|component| component as f32 / 255.0)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("fallback-color must be a #RRGGBB color, got {value:?}"),
                )
            })
    };

    Ok([channel(1)?, channel(3)?, channel(5)?, 1.0])
}

#[cfg(test)]
mod tests {
    use super::{OutputModeSettings, parse_hex_color};

    #[test]
    fn parses_fallback_color_as_normalized_rgb() {
        assert_eq!(
            parse_hex_color("#102AFF").unwrap(),
            [16.0 / 255.0, 42.0 / 255.0, 1.0, 1.0]
        );
    }

    #[test]
    fn rejects_invalid_fallback_colors() {
        assert!(parse_hex_color("102AFF").is_err());
        assert!(parse_hex_color("#12GGFF").is_err());
        assert!(parse_hex_color("#11223344").is_err());
    }

    #[test]
    fn output_mode_settings_match_only_configured_fields() {
        let requested = OutputModeSettings {
            width: 1920,
            height: 1080,
            refresh_rate: 0,
        };

        assert!(requested.matches_mode(1920, 1080, 60));
        assert!(!requested.matches_mode(1280, 1080, 60));
        assert!(OutputModeSettings {
            width: 0,
            height: 0,
            refresh_rate: 0,
        }
        .uses_preferred_mode());
    }
}
