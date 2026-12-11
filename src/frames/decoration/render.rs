use cairo::{Context, Format, ImageSurface, LineCap};
use pango::{EllipsizeMode, FontDescription, SCALE};
use pangocairo::functions::{create_layout, show_layout};

use crate::core::settings::{TitlePosition, TitlebarButton, TitlebarSettings};

use super::layout::TitlebarLayout;

pub struct RasterizedTitlebar {
    pub width: i32,
    pub height: i32,
    pub data: Vec<u8>,
}

pub fn rasterize(
    layout: &TitlebarLayout,
    settings: &TitlebarSettings,
    title: &str,
    active: bool,
    scale: f64,
) -> Option<RasterizedTitlebar> {
    let bar = layout.titlebar;
    if bar.size.w <= 0 || bar.size.h <= 0 {
        return None;
    }

    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let width = ((bar.size.w as f64 * scale).round() as i32).max(1);
    let height = ((bar.size.h as f64 * scale).round() as i32).max(1);
    let stride = width * 4;
    let data = vec![0u8; (stride * height) as usize];
    let mut surface =
        ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride).ok()?;

    {
        let context = Context::new(&surface).ok()?;
        context.scale(scale, scale);
        context.translate(-bar.loc.x as f64, -bar.loc.y as f64);

        let background = if active {
            settings.active_color
        } else {
            settings.inactive_color
        };
        set_color(&context, background);
        let _ = context.paint();

        set_color(&context, settings.border_color);
        context.rectangle(
            bar.loc.x as f64,
            (bar.loc.y + bar.size.h - 1) as f64,
            bar.size.w as f64,
            1.0,
        );
        let _ = context.fill();

        context.set_line_width(1.5);
        context.set_line_cap(LineCap::Round);

        draw_buttons(&context, layout, settings, active);
        draw_title(&context, layout, settings, title, active);
    }

    surface.flush();
    let data = surface.data().ok()?.to_vec();
    Some(RasterizedTitlebar {
        width,
        height,
        data,
    })
}

fn draw_title(
    context: &Context,
    layout: &TitlebarLayout,
    settings: &TitlebarSettings,
    title: &str,
    active: bool,
) {
    let slot = layout.title_slot;
    if settings.title_position == TitlePosition::Hidden || slot.size.w <= 0 || title.is_empty() {
        return;
    }

    let pango_layout = create_layout(context);
    let font = FontDescription::from_string(&settings.font);
    pango_layout.set_font_description(Some(&font));
    pango_layout.set_text(title);
    pango_layout.set_ellipsize(EllipsizeMode::End);
    pango_layout.set_width(slot.size.w * SCALE);
    pango_layout.set_height(slot.size.h * SCALE);

    let (_, logical) = pango_layout.pixel_extents();
    let x = match settings.title_position {
        TitlePosition::Left => slot.loc.x,
        TitlePosition::Center => slot.loc.x + (slot.size.w - logical.width()) / 2,
        TitlePosition::Right => slot.loc.x + slot.size.w - logical.width(),
        TitlePosition::Hidden => slot.loc.x,
    };
    let y = slot.loc.y + (slot.size.h - logical.height()) / 2 - logical.y();

    set_color(context, title_color(settings, active));
    context.move_to(x as f64, y as f64);
    show_layout(context, &pango_layout);
}

fn draw_buttons(
    context: &Context,
    layout: &TitlebarLayout,
    settings: &TitlebarSettings,
    active: bool,
) {
    for (button, rect) in &layout.buttons {
        set_color(context, title_color(settings, active));
        if *button == TitlebarButton::Close
            && active
            && let Some((background, icon)) = settings.close_button
        {
            let radius = rect.size.w.min(rect.size.h) as f64 * 0.42;
            set_color(context, background);
            context.arc(
                rect.loc.x as f64 + rect.size.w as f64 / 2.0,
                rect.loc.y as f64 + rect.size.h as f64 / 2.0,
                radius,
                0.0,
                std::f64::consts::TAU,
            );
            let _ = context.fill();
            set_color(context, icon);
        }

        let inset = rect.size.w as f64 * 0.3;
        let left = rect.loc.x as f64 + inset;
        let top = rect.loc.y as f64 + inset;
        let right = rect.loc.x as f64 + rect.size.w as f64 - inset;
        let bottom = rect.loc.y as f64 + rect.size.h as f64 - inset;
        let center_y = (top + bottom) / 2.0;

        match button {
            TitlebarButton::Minimize => {
                context.move_to(left, center_y);
                context.line_to(right, center_y);
            }
            TitlebarButton::Maximize => {
                context.rectangle(left, top, right - left, bottom - top);
            }
            TitlebarButton::Close => {
                context.move_to(left, top);
                context.line_to(right, bottom);
                context.move_to(right, top);
                context.line_to(left, bottom);
            }
        }
        let _ = context.stroke();
    }
}

fn title_color(settings: &TitlebarSettings, active: bool) -> [f32; 4] {
    if active {
        settings.title_color
    } else {
        settings.inactive_title_color
    }
}

fn set_color(context: &Context, color: [f32; 4]) {
    context.set_source_rgba(
        color[0] as f64,
        color[1] as f64,
        color[2] as f64,
        color[3] as f64,
    );
}
