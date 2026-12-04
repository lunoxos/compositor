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
    use super::parse_hex_color;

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
}
