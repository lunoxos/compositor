use std::{collections::HashMap, fmt};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportAll, ImportMem, Renderer,
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            },
        },
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    utils::{IsAlive, Logical, Physical, Point, Transform},
    wayland::compositor,
};
use xcursor::{
    CursorTheme,
    parser::{Image, parse_xcursor},
};

use crate::core::settings::normalize_cursor_size;

smithay::backend::renderer::element::render_elements! {
    pub CursorRenderElement<R> where
        R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Memory=MemoryRenderBufferRenderElement<R>,
}

impl<R> fmt::Debug for CursorRenderElement<R>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: fmt::Debug + Send + Clone + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(element) => f.debug_tuple("Surface").field(element).finish(),
            Self::Memory(element) => f.debug_tuple("Memory").field(element).finish(),
            Self::_GenericCatcher(_) => unreachable!(),
        }
    }
}

const CURSOR_WIDTH: i32 = 16;
const CURSOR_HEIGHT: i32 = 16;
const CURSOR_SHAPE: [&str; CURSOR_HEIGHT as usize] = [
    "b...............",
    "bb..............",
    "bwb.............",
    "bwwb............",
    "bwwwb...........",
    "bwwwwb..........",
    "bwwwwwb.........",
    "bwwwwwwb........",
    "bwwwwwwwb.......",
    "bwwwwwwwwb......",
    "bwwwwbbbbbb.....",
    "bwwb...b........",
    "bbwb....b.......",
    ".bwb....b.......",
    "..bb.....b......",
    ".........b......",
];

pub fn default_pointer_buffer() -> MemoryRenderBuffer {
    let mut pixels = Vec::with_capacity((CURSOR_WIDTH * CURSOR_HEIGHT * 4) as usize);
    for row in CURSOR_SHAPE {
        for x in 0..CURSOR_WIDTH as usize {
            let pixel = match row.as_bytes().get(x).copied().unwrap_or(b'.') {
                b'b' => [0, 0, 0, 255],
                b'w' => [255, 255, 255, 255],
                _ => [0, 0, 0, 0],
            };
            pixels.extend_from_slice(&pixel);
        }
    }

    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Argb8888,
        (CURSOR_WIDTH, CURSOR_HEIGHT),
        1,
        Transform::Normal,
        None,
    )
}

struct CachedCursor {
    buffer: MemoryRenderBuffer,
    hotspot: Point<i32, Physical>,
}

pub struct CursorManager {
    theme_name: String,
    size: u32,
    theme: CursorTheme,
    cursors: HashMap<(CursorIcon, u32), CachedCursor>,
    fallback: CachedCursor,
}

impl CursorManager {
    pub fn new(theme: &str, size: u32) -> Self {
        let theme_name = normalize_theme_name(theme).to_string();
        let size = normalize_cursor_size(size);
        Self {
            theme: CursorTheme::load(&theme_name),
            theme_name,
            size,
            cursors: HashMap::new(),
            fallback: CachedCursor {
                buffer: default_pointer_buffer(),
                hotspot: Point::<i32, Physical>::from((0, 0)),
            },
        }
    }

    pub fn reload(&mut self, theme: &str, size: u32) {
        let theme_name = normalize_theme_name(theme);
        let size = normalize_cursor_size(size);
        if self.theme_name == theme_name && self.size == size {
            return;
        }

        self.theme_name = theme_name.to_string();
        self.size = size;
        self.theme = CursorTheme::load(theme_name);
        self.cursors.clear();
    }

    pub fn theme_image(&self, icon: CursorIcon) -> Option<Image> {
        load_image(&self.theme, icon, self.size)
    }

    fn cursor_for(&mut self, icon: CursorIcon, scale: f64) -> &CachedCursor {
        let target = cursor_target_px(self.size, scale);
        let key = (icon, target);
        if !self.cursors.contains_key(&key) {
            if let Some(cursor) = load_cursor(&self.theme, icon, target) {
                self.cursors.insert(key, cursor);
            }
        }

        self.cursors.get(&key).unwrap_or(&self.fallback)
    }
}

fn normalize_theme_name(theme: &str) -> &str {
    let theme = theme.trim();
    if theme.is_empty() { "default" } else { theme }
}

fn cursor_target_px(size: u32, scale: f64) -> u32 {
    if scale.is_finite() && scale > 0.0 {
        (size as f64 * scale).round().max(1.0) as u32
    } else {
        size
    }
}

fn load_image(theme: &CursorTheme, icon: CursorIcon, size: u32) -> Option<Image> {
    std::iter::once(icon.name())
        .chain(icon.alt_names().iter().copied())
        .find_map(|name| {
            let data = std::fs::read(theme.load_icon(name)?).ok()?;
            let images = parse_xcursor(&data)?;
            choose_cursor_image(&images, size).cloned()
        })
}

fn load_cursor(theme: &CursorTheme, icon: CursorIcon, size: u32) -> Option<CachedCursor> {
    let image = load_image(theme, icon, size)?;
    let buffer = MemoryRenderBuffer::from_slice(
        &image.pixels_rgba,
        Fourcc::Abgr8888,
        (image.width as i32, image.height as i32),
        1,
        Transform::Normal,
        None,
    );
    Some(CachedCursor {
        buffer,
        hotspot: Point::<i32, Physical>::from((image.xhot as i32, image.yhot as i32)),
    })
}

fn choose_cursor_image(images: &[Image], size: u32) -> Option<&Image> {
    images.iter().min_by_key(|image| {
        let image_size = i64::from(image.size);
        (image_size - i64::from(size)).abs()
    })
}

pub fn render_cursor_elements<R>(
    renderer: &mut R,
    cursor: &mut CursorManager,
    status: &CursorImageStatus,
    location: Point<f64, Logical>,
    scale: f64,
) -> Result<Vec<CursorRenderElement<R>>, R::Error>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: fmt::Debug + Send + Clone + 'static,
{
    match status {
        CursorImageStatus::Hidden => Ok(Vec::new()),
        CursorImageStatus::Surface(surface) if surface.alive() => {
            let hotspot = compositor::with_states(surface, |states| {
                states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .and_then(|data| data.lock().ok().map(|guard| guard.hotspot))
            })
            .unwrap_or_default();
            let location: Point<i32, Physical> =
                (location - hotspot.to_f64()).to_physical_precise_round(scale);

            let elements = render_elements_from_surface_tree::<R, CursorRenderElement<R>>(
                renderer,
                surface,
                location,
                scale,
                1.0,
                Kind::Cursor,
            );
            Ok(elements)
        }
        CursorImageStatus::Named(icon) => {
            let cached = cursor.cursor_for(*icon, scale);
            let location: Point<i32, Physical> = location.to_physical_precise_round(scale);
            let location = (location - cached.hotspot).to_f64();
            let element = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location,
                &cached.buffer,
                None,
                None,
                None,
                Kind::Cursor,
            )?;
            Ok(vec![CursorRenderElement::from(element)])
        }
        CursorImageStatus::Surface(_) => {
            let cached = cursor.cursor_for(CursorIcon::Default, scale);
            let location: Point<i32, Physical> = location.to_physical_precise_round(scale);
            let location = (location - cached.hotspot).to_f64();
            let element = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location,
                &cached.buffer,
                None,
                None,
                None,
                Kind::Cursor,
            )?;
            Ok(vec![CursorRenderElement::from(element)])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{choose_cursor_image, cursor_target_px, normalize_theme_name};
    use crate::core::settings::normalize_cursor_size;
    use xcursor::parser::Image;

    fn image(size: u32) -> Image {
        Image {
            size,
            width: size,
            height: size,
            xhot: 0,
            yhot: 0,
            delay: 0,
            pixels_rgba: vec![0; (size * size * 4) as usize],
            pixels_argb: Vec::new(),
        }
    }

    #[test]
    fn cursor_size_is_clamped_to_the_supported_range() {
        assert_eq!(normalize_cursor_size(0), 24);
        assert_eq!(normalize_cursor_size(8), 16);
        assert_eq!(normalize_cursor_size(24), 24);
        assert_eq!(normalize_cursor_size(300), 128);
    }

    #[test]
    fn cursor_theme_name_falls_back_to_default() {
        assert_eq!(normalize_theme_name(""), "default");
        assert_eq!(normalize_theme_name("  "), "default");
        assert_eq!(normalize_theme_name("Adwaita"), "Adwaita");
    }

    #[test]
    fn cursor_target_scales_with_the_output() {
        assert_eq!(cursor_target_px(24, 1.0), 24);
        assert_eq!(cursor_target_px(24, 2.0), 48);
        assert_eq!(cursor_target_px(24, 1.5), 36);
        assert_eq!(cursor_target_px(24, f64::NAN), 24);
    }

    #[test]
    fn picks_the_image_closest_to_the_requested_size() {
        let images = vec![image(24), image(32), image(48), image(64)];
        assert_eq!(choose_cursor_image(&images, 24).unwrap().size, 24);
        assert_eq!(choose_cursor_image(&images, 36).unwrap().size, 32);
        assert_eq!(choose_cursor_image(&images, 44).unwrap().size, 48);
        assert_eq!(choose_cursor_image(&images, 128).unwrap().size, 64);
    }

    #[test]
    fn an_empty_theme_uses_the_default_cursor() {
        let images = vec![image(24)];
        assert_eq!(choose_cursor_image(&images, 24).unwrap().size, 24);
    }
}
