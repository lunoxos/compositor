use std::path::PathBuf;

use cairo::{Context, Format, ImageSurface};
use pango::{FontDescription, SCALE, WrapMode};
use pangocairo::functions::{create_layout, show_layout};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::{Id, memory::MemoryRenderBuffer},
    },
    utils::{Buffer, Logical, Point, Rectangle, Size, Transform},
};

pub const TEXT_WIDTH: i32 = 720;
pub const TEXT_HEIGHT: i32 = 300;
pub const BACKDROP_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const FONT: &str = "Monospace 12";

pub fn text_rect(output: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let width = TEXT_WIDTH.min(output.size.w);
    let height = TEXT_HEIGHT.min(output.size.h);
    Rectangle::new(
        Point::from((
            output.loc.x + (output.size.w - width) / 2,
            output.loc.y + (output.size.h - height) / 2,
        )),
        Size::from((width, height)),
    )
}

pub const COUNTDOWN_SECONDS: u32 = 10;
pub const LOG_OUT_AFTER_CRASHES: u32 = 5;

pub fn screen_text(crashes: u32, remaining: u32, log_out: bool, saved: Option<&Result<PathBuf, String>>) -> String {
    let mut text = format!(
        "Lunox experienced a critical error, and cannot recover. Desktop tried to restart {crashes} times unsuccessfully. All your apps are closed and any unsaved work unfortunately was lost.\n\n"
    );
    text.push_str("[ S ] Save crash logs to your home folder, so you can send the logs to the maintainers.\n");
    if log_out {
        text.push_str("[ Enter ] Restart the desktop one more time.\n");
        text.push_str(&format!("[ L ] Log out. ({remaining}s)\n"));
    } else {
        text.push_str(&format!("[ Enter ] Restart the desktop one more time. ({remaining}s)\n"));
        text.push_str("[ L ] Log out.\n");
    }
    match saved {
        Some(Ok(path)) => text.push_str(&format!("\nSaved to {}\n", path.display())),
        Some(Err(error)) => text.push_str(&format!("\nCould not save: {error}\n")),
        None => {}
    }
    text
}

pub struct CrashDialog {
    pub crashes: u32,
    pub remaining: u32,
    pub log_out: bool,
    pub report: Option<PathBuf>,
    pub saved: Option<Result<PathBuf, String>>,
    pub backdrop_id: Id,
    generation: u64,
    cache: Vec<(i32, u64, MemoryRenderBuffer, Size<i32, Buffer>)>,
}

impl CrashDialog {
    pub fn new(crashes: u32, report: Option<PathBuf>) -> Self {
        Self {
            crashes,
            remaining: COUNTDOWN_SECONDS,
            log_out: crashes >= LOG_OUT_AFTER_CRASHES,
            report,
            saved: None,
            backdrop_id: Id::new(),
            generation: 0,
            cache: Vec::new(),
        }
    }

    pub fn tick(&mut self) -> bool {
        self.remaining = self.remaining.saturating_sub(1);
        self.generation += 1;
        self.remaining == 0
    }

    pub fn set_saved(&mut self, saved: Result<PathBuf, String>) {
        self.saved = Some(saved);
        self.generation += 1;
    }

    pub fn picture(&mut self, scale: i32, size: Size<i32, Logical>) -> Option<(MemoryRenderBuffer, Size<i32, Buffer>)> {
        let scale = scale.clamp(1, 4);
        if let Some((_, _, buffer, pixels)) = self
            .cache
            .iter()
            .find(|(cached_scale, generation, _, pixels)| {
                *cached_scale == scale && *generation == self.generation && *pixels == Size::from((size.w * scale, size.h * scale))
            })
        {
            return Some((buffer.clone(), *pixels));
        }
        let text = screen_text(self.crashes, self.remaining, self.log_out, self.saved.as_ref());
        let (width, height, data) = draw_text(&text, scale, size)?;
        let pixels = Size::from((width, height));
        let buffer = MemoryRenderBuffer::from_slice(&data, Fourcc::Argb8888, pixels, 1, Transform::Normal, None);
        self.cache.retain(|(cached_scale, _, _, _)| *cached_scale != scale);
        self.cache.push((scale, self.generation, buffer.clone(), pixels));
        Some((buffer, pixels))
    }
}

fn draw_text(text: &str, scale: i32, size: Size<i32, Logical>) -> Option<(i32, i32, Vec<u8>)> {
    let width = size.w.max(1) * scale;
    let height = size.h.max(1) * scale;
    let stride = width * 4;
    let mut surface =
        ImageSurface::create_for_data(vec![0u8; (stride * height) as usize], Format::ARgb32, width, height, stride).ok()?;
    {
        let context = Context::new(&surface).ok()?;
        context.scale(f64::from(scale), f64::from(scale));
        let layout = create_layout(&context);
        layout.set_font_description(Some(&FontDescription::from_string(FONT)));
        layout.set_width(size.w * SCALE);
        layout.set_wrap(WrapMode::WordChar);
        layout.set_text(text);
        context.set_source_rgb(1.0, 1.0, 1.0);
        context.move_to(0.0, 0.0);
        show_layout(&context, &layout);
    }
    surface.flush();
    let data = surface.data().ok()?.to_vec();
    Some((width, height, data))
}

#[cfg(test)]
#[path = "../../tests/crash_dialog.rs"]
mod tests;
