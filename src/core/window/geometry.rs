use smithay::utils::{Logical, Point, Rectangle, Size};

use super::types::TileSide;

pub fn tile_geometry(area: Rectangle<i32, Logical>, side: TileSide) -> Rectangle<i32, Logical> {
    let left_width = area.size.w / 2;
    match side {
        TileSide::Left => Rectangle::new(area.loc, Size::from((left_width, area.size.h))),
        TileSide::Right => Rectangle::new(
            Point::from((area.loc.x + left_width, area.loc.y)),
            Size::from((area.size.w - left_width, area.size.h)),
        ),
    }
}

pub(crate) fn rect_contains_point(rect: Rectangle<i32, Logical>, point: Point<i32, Logical>) -> bool {
    point.x >= rect.loc.x
        && point.x < rect.loc.x + rect.size.w
        && point.y >= rect.loc.y
        && point.y < rect.loc.y + rect.size.h
}

pub(crate) fn point_in_any_output(
    point: Point<i32, Logical>,
    outputs: &[Rectangle<i32, Logical>],
) -> bool {
    outputs.iter().any(|geo| rect_contains_point(*geo, point))
}

pub(crate) fn next_horizontal_output_origin(
    existing: &[Rectangle<i32, Logical>],
) -> Point<i32, Logical> {
    let next_x = existing
        .iter()
        .map(|geo| geo.loc.x + geo.size.w)
        .max()
        .unwrap_or(0);
    Point::from((next_x, 0))
}

pub(crate) fn relocate_rect_to_area(
    rect: Rectangle<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let max_x = area.loc.x + (area.size.w - rect.size.w).max(0);
    let max_y = area.loc.y + (area.size.h - rect.size.h).max(0);
    Point::from((
        rect.loc.x.clamp(area.loc.x, max_x),
        rect.loc.y.clamp(area.loc.y, max_y),
    ))
}

pub(crate) fn window_center(geometry: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        geometry.loc.x + geometry.size.w / 2,
        geometry.loc.y + geometry.size.h / 2,
    ))
    .to_f64()
}

pub(crate) fn maximized_drag_restore_location(
    pointer: Point<f64, Logical>,
    maximized_location: Point<i32, Logical>,
    maximized_width: i32,
    restore_geometry: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let x = if maximized_width > 0 {
        let relative_x =
            (pointer.x - maximized_location.x as f64).clamp(0.0, maximized_width as f64);
        pointer.x - relative_x / maximized_width as f64 * restore_geometry.size.w as f64
    } else {
        restore_geometry.loc.x as f64
    };
    Point::from((x.round() as i32, maximized_location.y))
}
