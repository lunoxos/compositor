use super::{OsdKind, OsdLevel, brightness_percent, encode_osd, parse_wpctl_volume};

#[test]
fn wpctl_volume_output_becomes_a_percentage_and_mute_flag() {
    assert_eq!(parse_wpctl_volume("Volume: 0.45\n"), Some((45, false)));
    assert_eq!(parse_wpctl_volume("Volume: 0.40 [MUTED]\n"), Some((40, true)));
    assert_eq!(parse_wpctl_volume("Volume: 1.00"), Some((100, false)));
    assert_eq!(parse_wpctl_volume("Translate: nothing"), None);
}

#[test]
fn brightness_percent_rounds_and_survives_a_zero_maximum() {
    assert_eq!(brightness_percent(48000, 96000), 50);
    assert_eq!(brightness_percent(1, 255), 0);
    assert_eq!(brightness_percent(255, 255), 100);
    assert_eq!(brightness_percent(5, 0), 0);
}

#[test]
fn the_shell_gets_one_line_per_level_change() {
    let volume = OsdLevel {
        kind: OsdKind::Volume,
        percent: 45,
        muted: true,
    };
    assert_eq!(encode_osd(volume), "OSD volume 45 1\n");
    let brightness = OsdLevel {
        kind: OsdKind::Brightness,
        percent: 400,
        muted: false,
    };
    assert_eq!(encode_osd(brightness), "OSD brightness 150 0\n");
}
