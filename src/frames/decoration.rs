use smithay::{
    backend::renderer::{
        element::{Id, Kind, solid::SolidColorRenderElement},
        utils::CommitCounter,
    },
    output::Output,
    utils::{Logical, Physical, Point, Rectangle, Size},
};

use crate::{
    compositor::Lucompositor,
    core::window::{
        DECORATION_BORDER_WIDTH, decoration_frame, decoration_titlebar,
        uses_server_side_decorations,
    },
};

const FRAME_COLOR: [f32; 4] = [0.12, 0.12, 0.14, 1.0];
const TITLEBAR_COLOR: [f32; 4] = [0.22, 0.23, 0.27, 1.0];

/// Solid color elements for the server-side decorations of the windows that asked for them.
pub fn decoration_elements(
    state: &Lucompositor,
    output: &Output,
) -> Vec<SolidColorRenderElement> {
    let Some(output_geometry) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let scale = output.current_scale().fractional_scale();
    let mut elements = Vec::new();

    // Front-to-back order: the topmost window's decorations come first.
    for window in state.space.elements().rev() {
        let Some(toplevel) = window.toplevel() else {
            continue;
        };
        // Fullscreen windows fill the output and keep their own chrome.
        if state.fullscreen_windows.contains_key(toplevel.wl_surface()) {
            continue;
        }
        // Client-side decoration windows draw their own chrome; never add a frame on top.
        if !uses_server_side_decorations(window) {
            continue;
        }
        let Some(content) = state.space.element_geometry(window) else {
            continue;
        };
        if content.size.w <= 0 || content.size.h <= 0 {
            continue;
        }

        let id = Id::from(toplevel.wl_surface());
        let frame = decoration_frame(content);
        let border = DECORATION_BORDER_WIDTH;
        for (namespace, rect, color) in [
            (0, decoration_titlebar(content), TITLEBAR_COLOR),
            (1, Rectangle::new(frame.loc, Size::from((border, frame.size.h))), FRAME_COLOR),
            (
                2,
                Rectangle::new(
                    Point::from((frame.loc.x + frame.size.w - border, frame.loc.y)),
                    Size::from((border, frame.size.h)),
                ),
                FRAME_COLOR,
            ),
            (
                3,
                Rectangle::new(
                    Point::from((frame.loc.x, frame.loc.y + frame.size.h - border)),
                    Size::from((frame.size.w, border)),
                ),
                FRAME_COLOR,
            ),
        ] {
            elements.push(SolidColorRenderElement::new(
                id.clone().namespaced(namespace),
                physical_rect(rect, output_geometry.loc, scale),
                CommitCounter::default(),
                color,
                Kind::Unspecified,
            ));
        }
    }

    elements
}

fn physical_rect(
    rect: Rectangle<i32, Logical>,
    output_origin: Point<i32, Logical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    Rectangle::new(
        (rect.loc - output_origin).to_physical_precise_round(scale),
        rect.size.to_physical_precise_round(scale),
    )
}
