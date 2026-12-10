
use smithay::utils::{Logical, Point, Rectangle, Size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlacementPolicy {
    #[default]
    Center,
    Cascade,
    Pointer,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl PlacementPolicy {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "center" => Self::Center,
            "cascade" => Self::Cascade,
            "pointer" => Self::Pointer,
            "top-left" => Self::TopLeft,
            "top-right" => Self::TopRight,
            "bottom-left" => Self::BottomLeft,
            "bottom-right" => Self::BottomRight,
            _ => return None,
        })
    }
}

const CASCADE_STEP: i32 = 32;

pub fn place(
    policy: PlacementPolicy,
    size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
    pointer: Point<i32, Logical>,
    cascade_index: usize,
) -> Point<i32, Logical> {
    let free_w = area.size.w - size.w;
    let free_h = area.size.h - size.h;
    let left = area.loc.x;
    let top = area.loc.y;
    let right = left + free_w;
    let bottom = top + free_h;

    let location: Point<i32, Logical> = match policy {
        PlacementPolicy::Center => (left + free_w / 2, top + free_h / 2).into(),
        PlacementPolicy::Pointer => (pointer.x - size.w / 2, pointer.y - size.h / 2).into(),
        PlacementPolicy::TopLeft => (left, top).into(),
        PlacementPolicy::TopRight => (right, top).into(),
        PlacementPolicy::BottomLeft => (left, bottom).into(),
        PlacementPolicy::BottomRight => (right, bottom).into(),
        PlacementPolicy::Cascade => {
            let steps = (free_w.min(free_h).max(0) / CASCADE_STEP) as usize + 1;
            let offset = (cascade_index % steps) as i32 * CASCADE_STEP;
            (left + offset, top + offset).into()
        }
    };
    clamp_into(location, size, area)
}

pub fn center_on(
    parent: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let location = (
        parent.loc.x + (parent.size.w - size.w) / 2,
        parent.loc.y + (parent.size.h - size.h) / 2,
    )
        .into();
    clamp_into(location, size, area)
}

fn clamp_into(
    location: Point<i32, Logical>,
    size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let max_x = (area.loc.x + area.size.w - size.w).max(area.loc.x);
    let max_y = (area.loc.y + area.size.h - size.h).max(area.loc.y);
    (
        location.x.clamp(area.loc.x, max_x),
        location.y.clamp(area.loc.y, max_y),
    )
        .into()
}

#[cfg(test)]
#[path = "../../tests/placement.rs"]
mod tests;
