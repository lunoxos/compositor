use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    utils::{Logical, Point, Rectangle, Size},
};

pub const DECORATION_TITLEBAR_HEIGHT: i32 = 30;
pub const DECORATION_BORDER_WIDTH: i32 = 2;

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
