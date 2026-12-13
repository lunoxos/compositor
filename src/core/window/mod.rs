pub mod grabs;

mod decoration;
mod geometry;
pub(crate) mod kind;
mod lifecycle;
pub(crate) mod memory;
pub(crate) mod responsiveness;
pub(crate) mod titlebar_actions;
mod output;
mod types;
mod states;
mod workspaces;

pub use decoration::{decoration_frame, decoration_titlebar, titlebar_height};
pub(crate) use decoration::{
    DECORATION_TITLEBAR_HEIGHT, set_titlebar_height, uses_server_side_decorations, window_frame_size,
    window_inset,
};
#[cfg(test)]
pub use decoration::{decorated_content_size, decorated_frame_size};
#[cfg(test)]
pub(crate) use decoration::x11_wants_server_side;
#[cfg(test)]
pub(crate) use geometry::{
    maximized_drag_restore_location, next_horizontal_output_origin, point_in_any_output,
    relocate_rect_to_area, tile_geometry, window_center,
};
pub(crate) use kind::{managed_surface, window_metadata};
pub(crate) use lifecycle::is_always_on_top;
#[cfg(test)]
pub(crate) use lifecycle::needs_restack;
pub use types::{FullscreenWindow, MAX_WORKSPACE_COUNT, MinimizedWindow, TileSide, TiledWindow};

#[cfg(test)]
#[path = "../../../tests/window.rs"]
mod tests;
