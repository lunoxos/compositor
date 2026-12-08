//! Where new windows open. Pure geometry, so it can be tested without a running compositor.

use smithay::utils::{Logical, Point, Rectangle, Size};

/// Windows without a parent open where this policy says. A window with a parent
/// (a dialog) always opens centered on it, whatever the policy.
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

/// Top-left corner for a new window of `size` inside `area` (the output minus panels).
/// `cascade_index` counts the windows already cascaded; it only matters for `Cascade`.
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
            // Step down and right from the top-left corner, wrapping before the window
            // would leave the area.
            let steps = (free_w.min(free_h).max(0) / CASCADE_STEP) as usize + 1;
            let offset = (cascade_index % steps) as i32 * CASCADE_STEP;
            (left + offset, top + offset).into()
        }
    };
    clamp_into(location, size, area)
}

/// Top-left corner that centers a window of `size` on its `parent`, kept inside `area`.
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

/// Keep the window inside `area`. A window larger than the area keeps its top-left corner.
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
mod tests {
    use super::{PlacementPolicy, center_on, place};
    use smithay::utils::{Logical, Point, Rectangle, Size};

    // A 1000x600 output whose top 48 pixels are a panel: the usable area starts at y = 48.
    fn area() -> Rectangle<i32, Logical> {
        Rectangle::new((0, 48).into(), (1000, 552).into())
    }
    fn size(w: i32, h: i32) -> Size<i32, Logical> {
        (w, h).into()
    }
    fn at(x: i32, y: i32) -> Point<i32, Logical> {
        (x, y).into()
    }
    fn place_at(policy: PlacementPolicy, window: Size<i32, Logical>) -> Point<i32, Logical> {
        place(policy, window, area(), at(500, 300), 0)
    }

    #[test]
    fn center_uses_the_area_below_the_panel() {
        assert_eq!(place_at(PlacementPolicy::Center, size(400, 300)), at(300, 174));
    }

    #[test]
    fn corners_touch_the_matching_corner_of_the_usable_area() {
        let window = size(400, 300);
        assert_eq!(place_at(PlacementPolicy::TopLeft, window), at(0, 48));
        assert_eq!(place_at(PlacementPolicy::TopRight, window), at(600, 48));
        assert_eq!(place_at(PlacementPolicy::BottomLeft, window), at(0, 300));
        assert_eq!(place_at(PlacementPolicy::BottomRight, window), at(600, 300));
    }

    #[test]
    fn pointer_centers_on_the_pointer_and_stays_on_screen() {
        let window = size(400, 300);
        assert_eq!(place_at(PlacementPolicy::Pointer, window), at(300, 150));
        assert_eq!(
            place(PlacementPolicy::Pointer, window, area(), at(990, 590), 0),
            at(600, 300)
        );
        assert_eq!(
            place(PlacementPolicy::Pointer, window, area(), at(0, 0), 0),
            at(0, 48)
        );
    }

    #[test]
    fn cascade_steps_then_wraps_before_leaving_the_area() {
        let window = size(400, 300);
        // Free space is min(600, 252) = 252, so offsets 0..=224 fit: 8 positions, then it wraps.
        let at_index = |index| place(PlacementPolicy::Cascade, window, area(), at(0, 0), index);
        assert_eq!(at_index(0), at(0, 48));
        assert_eq!(at_index(1), at(32, 80));
        assert_eq!(at_index(7), at(224, 272));
        assert_eq!(at_index(8), at(0, 48));
    }

    #[test]
    fn a_window_larger_than_the_area_keeps_its_top_left_corner_visible() {
        let huge = size(1400, 900);
        for policy in [
            PlacementPolicy::Center,
            PlacementPolicy::BottomRight,
            PlacementPolicy::Cascade,
        ] {
            assert_eq!(place_at(policy, huge), at(0, 48), "{policy:?}");
        }
    }

    #[test]
    fn a_dialog_is_centered_on_its_parent() {
        let parent = Rectangle::new(at(100, 100), size(600, 400));
        assert_eq!(center_on(parent, size(200, 100), area()), at(300, 250));
    }

    #[test]
    fn a_dialog_is_kept_inside_the_area_when_the_parent_is_near_an_edge() {
        let parent = Rectangle::new(at(900, 500), size(100, 100));
        assert_eq!(center_on(parent, size(400, 300), area()), at(600, 300));
    }

    #[test]
    fn policy_names_match_the_schema_choices() {
        assert_eq!(PlacementPolicy::from_name("top-left"), Some(PlacementPolicy::TopLeft));
        assert_eq!(PlacementPolicy::from_name("pointer"), Some(PlacementPolicy::Pointer));
        assert_eq!(PlacementPolicy::from_name("nonsense"), None);
    }
}
