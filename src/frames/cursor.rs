use std::fmt;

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
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    utils::{IsAlive, Logical, Physical, Point, Transform},
    wayland::compositor,
};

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

pub fn render_cursor_elements<R>(
    renderer: &mut R,
    status: &CursorImageStatus,
    location: Point<f64, Logical>,
    scale: f64,
    fallback: &MemoryRenderBuffer,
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
        CursorImageStatus::Named(_) | CursorImageStatus::Surface(_) => {
            let location: Point<i32, Physical> = location.to_physical_precise_round(scale);
            let location = location.to_f64();
            let element = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location,
                fallback,
                None,
                None,
                None,
                Kind::Cursor,
            )?;
            Ok(vec![CursorRenderElement::from(element)])
        }
    }
}
