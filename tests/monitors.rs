use super::{
    MonitorSetup, format_mode, from_key_file, monitor_key, parse_mode, parse_position, parse_transform,
    to_key_file, transform_name,
};
use gio::glib;
use smithay::{
    output::Mode,
    utils::{Point, Transform},
};
use std::collections::HashMap;

#[test]
fn a_monitor_is_known_by_maker_model_and_serial_or_by_its_port_when_it_has_no_serial() {
    assert_eq!(monitor_key("DP-1", "Dell", "U2720Q", "ABC123"), "Dell / U2720Q / ABC123");
    assert_eq!(
        monitor_key("Virtual-1", "Red Hat, Inc.", "QEMU Monitor", "Unknown"),
        "Red Hat, Inc. / QEMU Monitor / connector Virtual-1"
    );
    assert_eq!(monitor_key("HDMI-A-1", "Odd [brand]", "X", ""), "Odd  brand  / X / connector HDMI-A-1");
}

#[test]
fn modes_positions_and_rotations_survive_a_round_trip_through_text() {
    let mode = Mode {
        size: (1920, 1080).into(),
        refresh: 59_940,
    };
    assert_eq!(parse_mode(&format_mode(mode)), Some(mode));
    assert_eq!(parse_mode("1920x1080"), None);
    assert_eq!(parse_position("1920, -40"), Some(Point::from((1920, -40))));
    for transform in [Transform::Normal, Transform::_90, Transform::Flipped270] {
        assert_eq!(parse_transform(transform_name(transform)), Some(transform));
    }
    assert_eq!(parse_transform("sideways"), None);
}

#[test]
fn the_saved_file_reads_back_the_same_setup_and_ignores_broken_values() {
    let setup = MonitorSetup {
        enabled: Some(false),
        mode: Some(Mode {
            size: (2560, 1440).into(),
            refresh: 144_000,
        }),
        position: Some(Point::from((1920, 0))),
        transform: Some(Transform::_90),
        scale: Some(1.25),
    };
    let setups = HashMap::from([("Dell / U2720Q / ABC123".to_string(), setup)]);
    let file = glib::KeyFile::new();
    file.load_from_data(&to_key_file(&setups).to_data(), glib::KeyFileFlags::NONE)
        .unwrap();
    assert_eq!(from_key_file(&file), setups);

    let broken = glib::KeyFile::new();
    broken
        .load_from_data("[A / B / C]\nmode=huge\nscale=9\ntransform=sideways\n", glib::KeyFileFlags::NONE)
        .unwrap();
    assert_eq!(from_key_file(&broken)["A / B / C"], MonitorSetup::default());
}
