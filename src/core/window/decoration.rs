use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    utils::{Logical, Point, Rectangle, Size},
};

use super::grabs::resize_grab::ResizeEdge;

pub const DECORATION_TITLEBAR_HEIGHT: i32 = 26;

static TITLEBAR_HEIGHT: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(DECORATION_TITLEBAR_HEIGHT);

pub fn titlebar_height() -> i32 {
    TITLEBAR_HEIGHT.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn set_titlebar_height(height: i32) -> bool {
    let height = height.clamp(8, 200);
    TITLEBAR_HEIGHT.swap(height, std::sync::atomic::Ordering::Relaxed) != height
}

pub const RESIZE_OUTSIDE: i32 = 4;
pub const RESIZE_INSIDE: i32 = 4;
pub const RESIZE_CORNER: i32 = 14;

pub fn decoration_inset() -> Point<i32, Logical> {
    Point::from((0, titlebar_height()))
}

pub fn decoration_frame(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        content.loc - decoration_inset(),
        Size::from((content.size.w, content.size.h + titlebar_height())),
    )
}

pub fn decoration_titlebar(content: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        content.loc - decoration_inset(),
        Size::from((content.size.w, titlebar_height())),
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
        frame_size.w.max(1),
        (frame_size.h - titlebar_height()).max(1),
    ))
}

pub fn decorated_frame_size(content_size: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((
        content_size.w,
        content_size.h + titlebar_height(),
    ))
}

pub const SERVER_SIDE_TITLE_ROOM: i32 = 32;
pub const SERVER_SIDE_MIN_WIDTH: i32 = 104;

pub(crate) fn server_side_min_size(
    app_min: Size<i32, Logical>,
    app_max: Size<i32, Logical>,
    buttons: &[Rectangle<i32, Logical>],
) -> Size<i32, Logical> {
    let buttons_width: i32 = buttons.iter().map(|button| button.size.w).sum();
    let limit = |max: i32| if max > 0 { max } else { i32::MAX };
    let width = (buttons_width + SERVER_SIDE_TITLE_ROOM)
        .max(SERVER_SIDE_MIN_WIDTH)
        .min(limit(app_max.w));
    let height = titlebar_height().min(limit(app_max.h));
    Size::from((app_min.w.max(width), app_min.h.max(height)))
}

pub(crate) fn x11_wants_server_side(
    override_redirect: bool,
    draws_own_frame: bool,
    kind: Option<smithay::xwayland::xwm::WmWindowType>,
) -> bool {
    use smithay::xwayland::xwm::WmWindowType;
    !override_redirect
        && !draws_own_frame
        && matches!(
            kind,
            None | Some(WmWindowType::Normal | WmWindowType::Dialog | WmWindowType::Utility)
        )
}

pub(crate) fn uses_server_side_decorations(window: &Window) -> bool {
    if let Some(x11) = window.x11_surface() {
        return x11_wants_server_side(x11.is_override_redirect(), x11.is_decorated(), x11.window_type());
    }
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
