use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::core::settings::{
    TitlePosition, TitlebarButton, TitlebarSettings,
};

pub const BUTTON_SIZE: i32 = 18;
pub const BUTTON_GAP: i32 = 6;
pub const TITLEBAR_PADDING: i32 = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct TitlebarLayout {
    pub titlebar: Rectangle<i32, Logical>,
    pub title_slot: Rectangle<i32, Logical>,
    pub buttons: Vec<(TitlebarButton, Rectangle<i32, Logical>)>,
}

pub fn titlebar_layout(
    titlebar: Rectangle<i32, Logical>,
    settings: &TitlebarSettings,
) -> TitlebarLayout {
    let left_group = button_group_left(titlebar, &settings.left_buttons);
    let right_group = button_group_right(titlebar, &settings.right_buttons);
    let title_slot = if settings.title_position == TitlePosition::Hidden {
        Rectangle::new(Point::from((0, 0)), Size::from((0, 0)))
    } else {
        title_slot(titlebar, left_group, right_group)
    };

    let mut buttons = Vec::new();
    buttons.extend(button_rects(left_group, &settings.left_buttons));
    buttons.extend(button_rects(right_group, &settings.right_buttons));

    TitlebarLayout {
        titlebar,
        title_slot,
        buttons,
    }
}

fn button_group_left(
    titlebar: Rectangle<i32, Logical>,
    buttons: &[TitlebarButton],
) -> Rectangle<i32, Logical> {
    if buttons.is_empty() {
        return Rectangle::new(Point::from((0, 0)), Size::from((0, 0)));
    }
    let count = buttons.len() as i32;
    let width = count * BUTTON_SIZE + (count - 1) * BUTTON_GAP;
    Rectangle::new(
        Point::from((titlebar.loc.x + TITLEBAR_PADDING, titlebar.loc.y + (titlebar.size.h - BUTTON_SIZE) / 2)),
        Size::from((width, BUTTON_SIZE)),
    )
}

fn button_group_right(
    titlebar: Rectangle<i32, Logical>,
    buttons: &[TitlebarButton],
) -> Rectangle<i32, Logical> {
    if buttons.is_empty() {
        return Rectangle::new(Point::from((0, 0)), Size::from((0, 0)));
    }
    let count = buttons.len() as i32;
    let width = count * BUTTON_SIZE + (count - 1) * BUTTON_GAP;
    Rectangle::new(
        Point::from((titlebar.loc.x + titlebar.size.w - TITLEBAR_PADDING - width, titlebar.loc.y + (titlebar.size.h - BUTTON_SIZE) / 2)),
        Size::from((width, BUTTON_SIZE)),
    )
}

fn button_rects(
    group: Rectangle<i32, Logical>,
    buttons: &[TitlebarButton],
) -> Vec<(TitlebarButton, Rectangle<i32, Logical>)> {
    if buttons.is_empty() {
        return Vec::new();
    }

    buttons
        .iter()
        .enumerate()
        .map(|(index, button)| {
            let x = group.loc.x + index as i32 * (BUTTON_SIZE + BUTTON_GAP);
            let rect = Rectangle::new(
                Point::from((x, group.loc.y)),
                Size::from((BUTTON_SIZE, BUTTON_SIZE)),
            );
            (*button, rect)
        })
        .collect()
}

fn title_slot(
    titlebar: Rectangle<i32, Logical>,
    left_group: Rectangle<i32, Logical>,
    right_group: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let left_edge = titlebar.loc.x + TITLEBAR_PADDING;
    let right_edge = titlebar.loc.x + titlebar.size.w - TITLEBAR_PADDING;

    let left_bound = if left_group.size.w > 0 {
        left_group.loc.x + left_group.size.w + TITLEBAR_PADDING
    } else {
        left_edge
    };
    let right_bound = if right_group.size.w > 0 {
        right_group.loc.x - TITLEBAR_PADDING
    } else {
        right_edge
    };

    slot(titlebar, left_bound, right_bound)
}

fn slot(
    titlebar: Rectangle<i32, Logical>,
    left: i32,
    right: i32,
) -> Rectangle<i32, Logical> {
    Rectangle::new(
        Point::from((left, titlebar.loc.y)),
        Size::from(((right - left).max(0), titlebar.size.h)),
    )
}

pub fn titlebar_text(
    settings: &TitlebarSettings,
    title: Option<&str>,
    app_id: Option<&str>,
) -> String {
    settings
        .title_source
        .text(title.unwrap_or("").trim(), app_id.unwrap_or("").trim())
}
