use smithay::{
    desktop::Window,
    output::Output,
    utils::{Logical, Point, Rectangle},
};

pub const MAX_WORKSPACE_COUNT: usize = 9;

pub struct MinimizedWindow {
    pub window: Window,
    pub location: Point<i32, Logical>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSide {
    Left,
    Right,
}

pub struct TiledWindow {
    pub side: TileSide,
    pub restore_geometry: Rectangle<i32, Logical>,
}

pub struct FullscreenWindow {
    pub window: Window,
    pub output: Output,
    pub restore_geometry: Rectangle<i32, Logical>,
    pub was_maximized: bool,
}
