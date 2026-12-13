use std::sync::Arc;

use super::{
    Calibration, GammaRequest, colord_device_id, night_factor, night_temperature, parse_vcgt, sun_times,
    whitepoint,
};

fn icc_with_vcgt(tag: &[u8]) -> Vec<u8> {
    let mut icc = vec![0u8; 128];
    icc.extend_from_slice(&1u32.to_be_bytes());
    icc.extend_from_slice(b"vcgt");
    icc.extend_from_slice(&144u32.to_be_bytes());
    icc.extend_from_slice(&(tag.len() as u32).to_be_bytes());
    icc.extend_from_slice(tag);
    icc
}

#[test]
fn neutral_white_stays_white_and_warm_light_drops_blue_most() {
    assert_eq!(whitepoint(6500), [1.0, 1.0, 1.0]);
    let warm = whitepoint(2700);
    assert_eq!(warm[0], 1.0);
    assert!(warm[1] < 1.0 && warm[2] < warm[1]);
}

#[test]
fn the_schedule_fades_in_the_hour_before_it_starts_and_ends() {
    assert_eq!(night_factor(12.0, 20.0, 6.0), 0.0);
    assert_eq!(night_factor(23.0, 20.0, 6.0), 1.0);
    assert_eq!(night_factor(2.0, 20.0, 6.0), 1.0);
    assert!((night_factor(19.5, 20.0, 6.0) - 0.5).abs() < 1e-9);
    assert!((night_factor(5.5, 20.0, 6.0) - 0.5).abs() < 1e-9);
    assert_eq!(night_factor(6.0, 20.0, 6.0), 0.0);
    assert_eq!(night_factor(3.0, 1.0, 5.0), 1.0);
    assert_eq!(night_factor(3.0, 4.0, 4.0), 0.0);
}

#[test]
fn the_temperature_moves_between_neutral_and_the_target() {
    assert_eq!(night_temperature(2700, 0.0), 6500);
    assert_eq!(night_temperature(2700, 1.0), 2700);
    assert_eq!(night_temperature(2700, 0.5), 4600);
}

#[test]
fn sunrise_and_sunset_land_at_sensible_hours() {
    let (sunrise, sunset) = sun_times(51.5, 0.0, 172, 1.0).unwrap();
    assert!((4.5..5.2).contains(&sunrise), "{sunrise}");
    assert!((21.0..21.6).contains(&sunset), "{sunset}");
    let (sunrise, sunset) = sun_times(51.5, 0.0, 355, 0.0).unwrap();
    assert!((7.8..8.4).contains(&sunrise), "{sunrise}");
    assert!((15.7..16.3).contains(&sunset), "{sunset}");
    assert!(sun_times(78.0, 15.0, 172, 2.0).is_none());
    assert!(sun_times(91.0, 181.0, 172, 0.0).is_none());
}

#[test]
fn a_vcgt_table_is_read_per_channel() {
    let mut tag = b"vcgt".to_vec();
    tag.extend_from_slice(&[0; 4]);
    tag.extend_from_slice(&0u32.to_be_bytes());
    tag.extend_from_slice(&3u16.to_be_bytes());
    tag.extend_from_slice(&2u16.to_be_bytes());
    tag.extend_from_slice(&2u16.to_be_bytes());
    for value in [0u16, 65535, 0, 32768, 1000, 60000] {
        tag.extend_from_slice(&value.to_be_bytes());
    }
    let calibration = parse_vcgt(&icc_with_vcgt(&tag)).unwrap();
    assert_eq!(calibration.channels[0], vec![0.0, 1.0]);
    assert!((calibration.sample(1, 1.0) - 32768.0 / 65535.0).abs() < 1e-9);
    assert!((calibration.sample(2, 0.0) - 1000.0 / 65535.0).abs() < 1e-9);
}

#[test]
fn a_vcgt_formula_is_sampled_into_a_table() {
    let mut tag = b"vcgt".to_vec();
    tag.extend_from_slice(&[0; 4]);
    tag.extend_from_slice(&1u32.to_be_bytes());
    for _ in 0..3 {
        tag.extend_from_slice(&65536u32.to_be_bytes());
        tag.extend_from_slice(&0u32.to_be_bytes());
        tag.extend_from_slice(&65536u32.to_be_bytes());
    }
    let calibration = parse_vcgt(&icc_with_vcgt(&tag)).unwrap();
    assert!((calibration.sample(0, 0.5) - 0.5).abs() < 0.01);
}

#[test]
fn profiles_without_vcgt_or_with_broken_data_give_no_calibration() {
    assert!(parse_vcgt(&[0u8; 132]).is_none());
    assert!(parse_vcgt(b"short").is_none());
    let mut tag = b"vcgt".to_vec();
    tag.extend_from_slice(&[0; 4]);
    tag.extend_from_slice(&0u32.to_be_bytes());
    tag.extend_from_slice(&3u16.to_be_bytes());
    tag.extend_from_slice(&256u16.to_be_bytes());
    tag.extend_from_slice(&2u16.to_be_bytes());
    assert!(parse_vcgt(&icc_with_vcgt(&tag)).is_none());
}

#[test]
fn the_gamma_ramp_combines_calibration_and_night_light() {
    let identity = GammaRequest {
        whitepoint: [1.0, 1.0, 1.0],
        calibration: None,
    };
    let ramp = identity.ramp(3);
    assert_eq!(ramp[0], vec![0, 32768, 65535]);
    let calibration = Arc::new(Calibration {
        channels: [vec![0.0, 0.5], vec![0.0, 1.0], vec![0.0, 1.0]],
    });
    let warm = GammaRequest {
        whitepoint: [1.0, 1.0, 0.5],
        calibration: Some(calibration.clone()),
    };
    let ramp = warm.ramp(2);
    assert_eq!(ramp[0], vec![0, 32768]);
    assert_eq!(ramp[2], vec![0, 32768]);
    let same = GammaRequest {
        whitepoint: [1.0, 1.0, 0.5],
        calibration: Some(calibration),
    };
    assert_eq!(warm, same);
    assert_ne!(warm, identity);
}

#[test]
fn colord_device_ids_match_what_gnome_registers() {
    assert_eq!(colord_device_id("Dell Inc.", "U2415", "ABC123", "DP-1"), "xrandr-Dell Inc.-U2415-ABC123");
    assert_eq!(colord_device_id("Unknown", "Unknown", "Unknown", "Virtual-1"), "xrandr-Virtual-1");
    assert_eq!(colord_device_id("QEMU", "QEMU Monitor", "Unknown", "Virtual-1"), "xrandr-QEMU-QEMU Monitor");
}
