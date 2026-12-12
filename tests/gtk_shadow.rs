use super::{ShadowRequest, ShadowShape, cut_pieces, encode_shadow_request};
use smithay::utils::{Point, Rectangle, Size};

fn adwaita_like() -> ShadowShape {
    ShadowShape {
        insets: [11, 9, 11, 14],
        corner: 48,
    }
}

#[test]
fn a_shadow_request_names_the_scale_focus_and_tiling() {
    let request = ShadowRequest {
        scale: 2,
        active: true,
        tiled: true,
    };
    assert_eq!(encode_shadow_request(4, &request), b"SHADOW 4 2 5\n".to_vec());
    let request = ShadowRequest {
        scale: 9,
        active: false,
        tiled: false,
    };
    assert_eq!(encode_shadow_request(5, &request), b"SHADOW 5 4 0\n".to_vec());
}

#[test]
fn the_shadow_wraps_the_window_with_fixed_corners_and_stretched_sides() {
    let window = Rectangle::new(Point::from((100, 200)), Size::from((800, 600)));
    let pieces = adwaita_like().destination_pieces(window).unwrap();
    let top_left = pieces[0];
    let top = pieces[1];
    let right = pieces[4];
    let bottom_right = pieces[7];
    assert_eq!(top_left, Rectangle::new(Point::from((89, 191)), Size::from((59, 57))));
    assert_eq!(top, Rectangle::new(Point::from((148, 191)), Size::from((704, 57))));
    assert_eq!(right, Rectangle::new(Point::from((852, 248)), Size::from((59, 504))));
    assert_eq!(bottom_right, Rectangle::new(Point::from((852, 752)), Size::from((59, 62))));
    assert_eq!(bottom_right.loc.x + bottom_right.size.w, 900 + 11);
    assert_eq!(bottom_right.loc.y + bottom_right.size.h, 800 + 14);
}

#[test]
fn a_window_too_small_for_the_shadow_corners_gets_no_shadow_instead_of_a_broken_one() {
    let tiny = Rectangle::new(Point::from((0, 0)), Size::from((80, 400)));
    assert!(adwaita_like().destination_pieces(tiny).is_none());
    let exact = Rectangle::new(Point::from((0, 0)), Size::from((96, 96)));
    assert!(adwaita_like().destination_pieces(exact).is_some());
}

#[test]
fn every_piece_is_cut_from_the_right_place_in_the_painted_shadow() {
    let shape = ShadowShape {
        insets: [1, 2, 3, 4],
        corner: 2,
    };
    let size = shape.image_size();
    assert_eq!(size, Size::from((10, 12)));
    let scale = 2;
    let width_px = size.w * scale;
    let height_px = size.h * scale;
    let mut pixels = Vec::new();
    for y in 0..height_px {
        for x in 0..width_px {
            pixels.extend_from_slice(&[x as u8, y as u8, 0, 255]);
        }
    }
    let pieces = cut_pieces(&pixels, width_px, scale, &shape);
    assert_eq!(pieces.len(), 8);
    let (top_left, top_left_size) = &pieces[0];
    assert_eq!(*top_left_size, Size::from((6, 8)));
    assert_eq!(&top_left[..4], &[0, 0, 0, 255]);
    let (bottom_right, bottom_right_size) = &pieces[7];
    assert_eq!(*bottom_right_size, Size::from((10, 12)));
    assert_eq!(&bottom_right[..4], &[10, 12, 0, 255]);
    let total: i32 = pieces.iter().map(|(_, size)| size.w * size.h).sum();
    assert_eq!(total, width_px * height_px - 4 * 4);
}

#[test]
fn nonsense_shadow_sizes_from_the_painter_are_rejected() {
    assert!(adwaita_like().is_valid());
    assert!(!ShadowShape { insets: [-1, 0, 0, 0], corner: 48 }.is_valid());
    assert!(!ShadowShape { insets: [0, 0, 0, 9999], corner: 48 }.is_valid());
    assert!(!ShadowShape { insets: [0; 4], corner: 0 }.is_valid());
}
