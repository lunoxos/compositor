use super::{copy_rgba_into_shm, has_new_content};

#[test]
fn a_window_capture_waits_for_the_app_to_draw_something_new() {
    assert!(has_new_content(None, 0));
    assert!(!has_new_content(Some(4), 4));
    assert!(has_new_content(Some(4), 5));
}

#[test]
fn screenshots_store_pixels_in_the_byte_order_screenshot_tools_expect() {
    let rgba = [10, 20, 30, 255, 40, 50, 60, 128];
    let mut shm = [0u8; 8];
    assert!(copy_rgba_into_shm(&rgba, 2, 1, &mut shm, 8));
    assert_eq!(shm, [30, 20, 10, 255, 60, 50, 40, 128]);
}

#[test]
fn row_padding_in_the_client_buffer_is_left_untouched() {
    let rgba = [1, 2, 3, 4, 5, 6, 7, 8];
    let mut shm = [9u8; 16];
    assert!(copy_rgba_into_shm(&rgba, 1, 2, &mut shm, 8));
    assert_eq!(&shm[0..4], &[3, 2, 1, 4]);
    assert_eq!(&shm[4..8], &[9, 9, 9, 9]);
    assert_eq!(&shm[8..12], &[7, 6, 5, 8]);
}

#[test]
fn a_client_buffer_that_is_too_small_is_rejected_instead_of_overflowing() {
    let rgba = [0u8; 16];
    let mut shm = [0u8; 8];
    assert!(!copy_rgba_into_shm(&rgba, 2, 2, &mut shm, 8));
    assert!(!copy_rgba_into_shm(&rgba, 2, 2, &mut [0u8; 32], 4));
}

#[test]
fn gpu_capture_offers_only_rgb_formats_the_gpu_can_render_with_their_modifiers() {
    use super::gpu_capture_formats;
    use smithay::backend::allocator::{Format, Fourcc, Modifier};
    let render = [
        Format { code: Fourcc::Xrgb8888, modifier: Modifier::Linear },
        Format { code: Fourcc::Xrgb8888, modifier: Modifier::Invalid },
        Format { code: Fourcc::Nv12, modifier: Modifier::Linear },
        Format { code: Fourcc::Abgr8888, modifier: Modifier::Linear },
    ];
    assert_eq!(
        gpu_capture_formats(render),
        vec![
            (Fourcc::Xrgb8888, vec![Modifier::Linear, Modifier::Invalid]),
            (Fourcc::Abgr8888, vec![Modifier::Linear]),
        ]
    );
    assert!(gpu_capture_formats([]).is_empty());
}
