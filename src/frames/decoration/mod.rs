use std::{collections::HashSet, rc::Rc};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Id, Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
            },
            gles::GlesRenderer,
            utils::CommitCounter,
        },
    },
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};

use crate::{
    compositor::Lucompositor,
    core::{
        settings::TitlebarSettings,
        window::{
            DECORATION_BORDER_WIDTH, decoration_frame, decoration_titlebar,
            uses_server_side_decorations,
        },
    },
    wayland::xdg_shell::toplevel_metadata,
};

pub mod layout;
mod render;

pub use layout::titlebar_layout;
use layout::titlebar_text;

pub enum DecorationElement {
    Border(SolidColorRenderElement),
    Titlebar(MemoryRenderBufferRenderElement<GlesRenderer>),
}

pub(crate) struct CachedTitlebar {
    signature: TitlebarSignature,
    pixels: Size<i32, Buffer>,
    buffer: MemoryRenderBuffer,
}

#[derive(PartialEq)]
struct TitlebarSignature {
    title: String,
    active: bool,
    width: i32,
    height: i32,
    settings: Rc<TitlebarSettings>,
}

pub(crate) type TitlebarCacheKey = (WlSurface, u64);

pub(crate) fn titlebar_cache_key(surface: &WlSurface, scale: f64) -> TitlebarCacheKey {
    (surface.clone(), scale.to_bits())
}

pub fn decoration_elements(
    state: &mut Lucompositor,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Vec<(WlSurface, Vec<DecorationElement>)> {
    let Some(output_geometry) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let scale = output.current_scale().fractional_scale();
    let settings = state.settings.titlebar();
    let active_surface = state
        .seat
        .get_keyboard()
        .and_then(|keyboard| keyboard.current_focus());

    let windows: Vec<(WlSurface, Rectangle<i32, Logical>, String)> = state
        .space
        .elements()
        .rev()
        .filter_map(|window| {
            let toplevel = window.toplevel()?;
            let surface = toplevel.wl_surface().clone();
            if state.fullscreen_windows.contains_key(&surface)
                || !uses_server_side_decorations(window)
            {
                return None;
            }
            let content = state.space.element_geometry(window)?;
            if content.size.w <= 0 || content.size.h <= 0 {
                return None;
            }
            let (title, app_id) = toplevel_metadata(&surface).unwrap_or_default();
            let text = titlebar_text(&settings, Some(title.as_str()), Some(app_id.as_str()));
            Some((surface, content, text))
        })
        .collect();

    let mut groups = Vec::new();
    let mut live = HashSet::new();
    for (surface, content, text) in windows {
        live.insert(surface.clone());
        if !output_geometry.overlaps(decoration_frame(content)) {
            continue;
        }
        let active = active_surface.as_ref() == Some(&surface);
        let layout = titlebar_layout(decoration_titlebar(content), &settings);
        let signature = TitlebarSignature {
            title: text.clone(),
            active,
            width: layout.titlebar.size.w,
            height: layout.titlebar.size.h,
            settings: settings.clone(),
        };
        let key = titlebar_cache_key(&surface, scale);

        let stale = state
            .decorations
            .get(&key)
            .is_none_or(|cached| cached.signature != signature);
        if stale {
            let Some(rasterized) = render::rasterize(&layout, &settings, &text, active, scale)
            else {
                continue;
            };
            let pixels = Size::from((rasterized.width, rasterized.height));
            let buffer = MemoryRenderBuffer::from_slice(
                &rasterized.data,
                Fourcc::Argb8888,
                pixels,
                1,
                Transform::Normal,
                None,
            );
            state.decorations.insert(
                key.clone(),
                CachedTitlebar {
                    signature,
                    pixels,
                    buffer,
                },
            );
        }

        let Some(cached) = state.decorations.get(&key) else {
            continue;
        };
        let source = Rectangle::from_size(Size::<f64, Logical>::from((
            cached.pixels.w as f64,
            cached.pixels.h as f64,
        )));
        let mut elements = Vec::new();
        let location = physical_rect(layout.titlebar, output_geometry.loc, scale).loc;
        match MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            location.to_f64(),
            &cached.buffer,
            None,
            Some(source),
            Some(layout.titlebar.size),
            Kind::Unspecified,
        ) {
            Ok(element) => elements.push(DecorationElement::Titlebar(element)),
            Err(error) => {
                tracing::warn!(?error, "failed to upload the titlebar texture");
                continue;
            }
        }

        let frame = decoration_frame(content);
        let border = DECORATION_BORDER_WIDTH;
        let id = Id::from_wayland_resource(&surface);
        for (namespace, rect) in [
            (1, Rectangle::new(frame.loc, Size::from((border, frame.size.h)))),
            (
                2,
                Rectangle::new(
                    Point::from((frame.loc.x + frame.size.w - border, frame.loc.y)),
                    Size::from((border, frame.size.h)),
                ),
            ),
            (
                3,
                Rectangle::new(
                    Point::from((frame.loc.x, frame.loc.y + frame.size.h - border)),
                    Size::from((frame.size.w, border)),
                ),
            ),
        ] {
            elements.push(DecorationElement::Border(SolidColorRenderElement::new(
                id.clone().namespaced(namespace),
                physical_rect(rect, output_geometry.loc, scale),
                CommitCounter::default(),
                settings.border_color,
                Kind::Unspecified,
            )));
        }
        groups.push((surface, elements));
    }

    let scales: HashSet<u64> = state
        .space
        .outputs()
        .map(|output| output.current_scale().fractional_scale().to_bits())
        .collect();
    state
        .decorations
        .retain(|(surface, scale), _| live.contains(surface) && scales.contains(scale));

    groups
}

fn physical_rect(
    rect: Rectangle<i32, Logical>,
    output_origin: Point<i32, Logical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    Rectangle::new(
        (rect.loc - output_origin).to_physical_precise_round(scale),
        rect.size.to_physical_precise_round(scale),
    )
}

#[cfg(test)]
#[path = "../../../tests/decoration.rs"]
mod tests;
