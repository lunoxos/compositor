use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    utils::{Logical, Point, Rectangle, Size},
};

use super::grabs::resize_grab::ResizeEdge;

pub const DECORATION_TITLEBAR_HEIGHT: i32 = 26;
pub const DECORATION_BORDER_WIDTH: i32 = 2;

pub const RESIZE_OUTSIDE: i32 = 4;
pub const RESIZE_INSIDE: i32 = 4;
pub const RESIZE_CORNER: i32 = 14;

pub fn decoration_inset() -> Point<i32, Logical> {
    Point::from((
        DECORATION_BORDER_WIDTH,
        DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH,
    ))
}

pub fn decoration_frame(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        content.loc - decoration_inset(),
        Size::from((
            content.size.w + DECORATION_BORDER_WIDTH * 2,
            content.size.h + DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH * 2,
        )),
    )
}

pub fn decoration_titlebar(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let frame = decoration_frame(content);
    Rectangle::new(
        frame.loc,
        Size::from((
            frame.size.w,
            DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH,
        )),
    )
}

pub fn resize_edge_at(
    content: Rectangle<i32, Logical>,
    pos: Point<f64, Logical>,
) -> Option<ResizeEdge> {
    let frame = decoration_frame(content).to_f64();
    let outside = RESIZE_OUTSIDE as f64;
    let inside = RESIZE_INSIDE as f64;
    let corner = RESIZE_CORNER as f64;

    let zone = Rectangle::new(
        Point::from((frame.loc.x - outside, frame.loc.y - outside)),
        Size::from((frame.size.w + outside * 2.0, frame.size.h + outside * 2.0)),
    );
    if !zone.contains(pos) {
        return None;
    }

    let right = frame.loc.x + frame.size.w;
    let bottom = frame.loc.y + frame.size.h;

    let mut edges = ResizeEdge::empty();
    if pos.x < frame.loc.x + inside {
        edges |= ResizeEdge::LEFT;
    } else if pos.x >= right - inside {
        edges |= ResizeEdge::RIGHT;
    }
    if pos.y < frame.loc.y + inside {
        edges |= ResizeEdge::TOP;
    } else if pos.y >= bottom - inside {
        edges |= ResizeEdge::BOTTOM;
    }
    if edges.is_empty() {
        return None;
    }

    if !edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
        if pos.y < frame.loc.y + corner {
            edges |= ResizeEdge::TOP;
        } else if pos.y >= bottom - corner {
            edges |= ResizeEdge::BOTTOM;
        }
    }
    if !edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
        if pos.x < frame.loc.x + corner {
            edges |= ResizeEdge::LEFT;
        } else if pos.x >= right - corner {
            edges |= ResizeEdge::RIGHT;
        }
    }
    Some(edges)
}

pub fn decorated_content_size(frame_size: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((
        (frame_size.w - DECORATION_BORDER_WIDTH * 2).max(1),
        (frame_size.h - DECORATION_TITLEBAR_HEIGHT - DECORATION_BORDER_WIDTH * 2).max(1),
    ))
}

pub fn decorated_frame_size(content_size: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((
        content_size.w + DECORATION_BORDER_WIDTH * 2,
        content_size.h + DECORATION_TITLEBAR_HEIGHT + DECORATION_BORDER_WIDTH * 2,
    ))
}

pub(crate) fn uses_server_side_decorations(window: &Window) -> bool {
    let Some(toplevel) = window.toplevel() else {
        return false;
    };
    let committed = toplevel.with_committed_state(|state| state.and_then(|state| state.decoration_mode));
    if let Some(mode) = committed {
        return mode == Mode::ServerSide;
    }
    let mut mode = None;
    toplevel.with_pending_state(|state| {
        mode = state.decoration_mode;
    });
    mode == Some(Mode::ServerSide)
}

pub(crate) fn window_inset(window: &Window) -> Point<i32, Logical> {
    if uses_server_side_decorations(window) {
        decoration_inset()
    } else {
        Point::from((0, 0))
    }
}

pub(crate) fn window_content_size(
    window: &Window,
    frame_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    if uses_server_side_decorations(window) {
        decorated_content_size(frame_size)
    } else {
        frame_size
    }
}

pub(crate) fn window_frame_size(
    window: &Window,
    content_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    if uses_server_side_decorations(window) {
        decorated_frame_size(content_size)
    } else {
        content_size
    }
}
