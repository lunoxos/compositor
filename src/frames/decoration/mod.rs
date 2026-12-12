use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{element::memory::MemoryRenderBuffer, utils::with_renderer_surface_state},
    },
    output::Output,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};

use crate::{
    compositor::Lucompositor,
    core::{
        settings::TitlebarSettings,
        window::{
            decoration_frame, decoration_titlebar, uses_server_side_decorations,
        },
    },
    frames::{
        animation::{BACKDROP_CHANGE, BUTTON_HOVER, BUTTON_PRESS, fade_in},
        gtk_frames::FrameRequest,
        gtk_shadow::{ShadowRequest, ShadowShape},
    },
    wayland::xdg_shell::toplevel_metadata,
};

pub mod layout;
mod render;

pub use layout::titlebar_layout;
use layout::titlebar_text;

pub use crate::frames::window_animations::DecorationPiece;

pub(crate) struct Fading {
    buffer: MemoryRenderBuffer,
    pixels: Size<i32, Buffer>,
    start: Instant,
    duration: Duration,
}

impl Fading {
    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }

    fn alpha(&self, now: Instant) -> f32 {
        fade_in(self.start, self.duration, now)
    }
}

pub(crate) struct ShownTitlebar {
    request: FrameRequest,
    buffer: MemoryRenderBuffer,
    pixels: Size<i32, Buffer>,
    previous: Option<Fading>,
}

pub(crate) struct FadingShadow {
    buffers: Vec<(MemoryRenderBuffer, Size<i32, Buffer>)>,
    shape: Option<ShadowShape>,
    start: Instant,
    duration: Duration,
}

pub(crate) struct ShownShadow {
    request: ShadowRequest,
    buffers: Vec<(MemoryRenderBuffer, Size<i32, Buffer>)>,
    shape: Option<ShadowShape>,
    previous: Option<FadingShadow>,
}

#[derive(Default)]
pub(crate) struct DecorationFades {
    titlebars: HashMap<WlSurface, ShownTitlebar>,
    shadows: HashMap<WlSurface, ShownShadow>,
}

impl DecorationFades {
    pub(crate) fn active(&self, now: Instant) -> bool {
        self.titlebars
            .values()
            .any(|shown| shown.previous.as_ref().is_some_and(|fading| !fading.done(now)))
            || self.shadows.values().any(|shown| {
                shown
                    .previous
                    .as_ref()
                    .is_some_and(|fading| now.saturating_duration_since(fading.start) < fading.duration)
            })
    }

    pub(crate) fn forget(&mut self, alive: impl Fn(&WlSurface) -> bool) {
        self.titlebars.retain(|surface, _| alive(surface));
        self.shadows.retain(|surface, _| alive(surface));
    }
}

pub fn titlebar_fade(old: &FrameRequest, new: &FrameRequest) -> Duration {
    if old.active != new.active {
        BACKDROP_CHANGE
    } else if old.pressed != new.pressed {
        BUTTON_PRESS
    } else if new.hovered.is_some() && old.hovered != new.hovered {
        BUTTON_HOVER
    } else {
        Duration::ZERO
    }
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

pub fn decoration_pieces(
    state: &mut Lucompositor,
    output: &Output,
    now: Instant,
) -> Vec<(WlSurface, Vec<DecorationPiece>)> {
    let Some(output_geometry) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let scale = output.current_scale().fractional_scale();
    let settings = state.settings.titlebar();
    let shadows_enabled = !state.settings.disable_window_shadows();
    let transitions = state.settings.animation().widget_transitions();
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
            let has_buffer = with_renderer_surface_state(&surface, |renderer_state| renderer_state.buffer().is_some())
                .unwrap_or(false);
            if !has_buffer {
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
        let frame = decoration_frame(content);
        let reach = crate::frames::gtk_shadow::MAX_SHADOW_REACH;
        let with_shadow = Rectangle::new(
            frame.loc - Point::from((reach, reach)),
            frame.size + Size::from((reach * 2, reach * 2)),
        );
        if !output_geometry.overlaps(with_shadow) {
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
        let gtk_scale = (scale.ceil() as i32).clamp(1, 4);
        let maximized = state.maximized_windows.contains_key(&surface);
        let tiled = state.tiled_windows.contains_key(&surface);
        let gtk_request = FrameRequest {
            width: layout.titlebar.size.w,
            scale: gtk_scale,
            active,
            maximized,
            tiled,
            hovered: state
                .decoration_hover
                .as_ref()
                .filter(|(hovered, _)| *hovered == surface)
                .map(|(_, button)| *button),
            pressed: state
                .decoration_pressed
                .as_ref()
                .filter(|(pressed, _)| *pressed == surface)
                .map(|(_, button)| *button),
            title: text.clone(),
        };
        let gtk_image = state.gtk_frame_image(&surface, gtk_request);

        let stale = gtk_image.is_none() && state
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

        let titlebar_piece = match gtk_image {
            Some((buffer, pixels, request)) => {
                let fades = &mut state.decoration_fades;
                let shown = fades.titlebars.entry(surface.clone()).or_insert_with(|| ShownTitlebar {
                    request: request.clone(),
                    buffer: buffer.clone(),
                    pixels,
                    previous: None,
                });
                if shown.request != request {
                    let duration = if transitions {
                        titlebar_fade(&shown.request, &request)
                    } else {
                        Duration::ZERO
                    };
                    shown.previous = (!duration.is_zero()).then(|| Fading {
                        buffer: shown.buffer.clone(),
                        pixels: shown.pixels,
                        start: now,
                        duration,
                    });
                    shown.request = request;
                    shown.buffer = buffer.clone();
                    shown.pixels = pixels;
                }
                let mut pieces = Vec::new();
                let previous = shown.previous.as_ref().filter(|fading| !fading.done(now));
                let alpha = previous.map_or(1.0, |fading| fading.alpha(now));
                pieces.push(DecorationPiece {
                    buffer,
                    pixels,
                    rect: layout.titlebar,
                    alpha,
                });
                if let Some(fading) = previous {
                    pieces.push(DecorationPiece {
                        buffer: fading.buffer.clone(),
                        pixels: fading.pixels,
                        rect: layout.titlebar,
                        alpha: 1.0,
                    });
                }
                pieces
            }
            None => match state.decorations.get(&key) {
                Some(cached) => vec![DecorationPiece {
                    buffer: cached.buffer.clone(),
                    pixels: cached.pixels,
                    rect: layout.titlebar,
                    alpha: 1.0,
                }],
                None => continue,
            },
        };
        let mut pieces = titlebar_piece;

        let shadow_request = ShadowRequest {
            scale: gtk_scale,
            active,
            tiled,
        };
        let shadow = if shadows_enabled && !maximized {
            state.gtk_window_shadow(&surface, shadow_request)
        } else {
            None
        };
        let current_shadow = shadow
            .filter(|(shape, _)| !shape.is_empty())
            .and_then(|(shape, buffers)| shape.destination_pieces(frame).map(|rects| (shape, rects, buffers)));
        match current_shadow {
            Some((shape, rects, buffers)) => {
                let fades = &mut state.decoration_fades;
                let shown = fades.shadows.entry(surface.clone()).or_insert_with(|| ShownShadow {
                    request: shadow_request,
                    buffers: buffers.clone(),
                    shape: Some(shape),
                    previous: None,
                });
                if shown.request != shadow_request {
                    let duration = if transitions && shown.request.active != shadow_request.active {
                        BACKDROP_CHANGE
                    } else {
                        Duration::ZERO
                    };
                    shown.previous = (!duration.is_zero()).then(|| FadingShadow {
                        buffers: shown.buffers.clone(),
                        shape: shown.shape,
                        start: now,
                        duration,
                    });
                    shown.request = shadow_request;
                }
                shown.buffers = buffers.clone();
                shown.shape = Some(shape);
                let previous = shown.previous.as_ref().filter(|fading| now.saturating_duration_since(fading.start) < fading.duration);
                let alpha = previous.map_or(1.0, |fading| fade_in(fading.start, fading.duration, now));
                for (rect, (buffer, pixels)) in rects.iter().zip(buffers.iter()) {
                    pieces.push(DecorationPiece {
                        buffer: buffer.clone(),
                        pixels: *pixels,
                        rect: *rect,
                        alpha,
                    });
                }
                if let Some(fading) = previous
                    && let Some(rects) = fading.shape.and_then(|shape| shape.destination_pieces(frame))
                {
                    for (rect, (buffer, pixels)) in rects.iter().zip(fading.buffers.iter()) {
                        pieces.push(DecorationPiece {
                            buffer: buffer.clone(),
                            pixels: *pixels,
                            rect: *rect,
                            alpha: 1.0,
                        });
                    }
                }
            }
            None => {
                state.decoration_fades.shadows.remove(&surface);
            }
        }
        pieces.retain(|piece| piece.rect.size.w > 0 && piece.rect.size.h > 0);
        state.decoration_recipes.insert(surface.clone(), pieces.clone());
        groups.push((surface, pieces));
    }

    let scales: HashSet<u64> = state
        .space
        .outputs()
        .map(|output| output.current_scale().fractional_scale().to_bits())
        .collect();
    state
        .decorations
        .retain(|(surface, scale), _| live.contains(surface) && scales.contains(scale));
    state
        .gtk_frames
        .forget_dead_surfaces(|surface| surface.is_alive());
    state.decoration_fades.forget(|surface| surface.is_alive());

    groups
}

pub(crate) fn physical_rect(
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
