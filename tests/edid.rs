use super::{MonitorInfo, parse_edid, vendor_name};

fn edid(vendor: [u8; 2], descriptors: &[(u8, &str)], serial_number: u32) -> Vec<u8> {
    let mut edid = vec![0u8; 128];
    edid[..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
    edid[8] = vendor[0];
    edid[9] = vendor[1];
    edid[12..16].copy_from_slice(&serial_number.to_le_bytes());
    for (index, (tag, text)) in descriptors.iter().enumerate() {
        let start = 54 + index * 18;
        edid[start + 3] = *tag;
        let mut field = text.as_bytes().to_vec();
        field.push(0x0a);
        field.resize(13, b' ');
        edid[start + 5..start + 18].copy_from_slice(&field);
    }
    edid
}

#[test]
fn a_dell_monitor_reports_its_maker_model_and_serial() {
    let dell = edid([0x10, 0xac], &[(0xfc, "DELL U2720Q"), (0xff, "ABC123")], 0);
    assert_eq!(
        parse_edid(&dell),
        Some(MonitorInfo {
            make: Some("DEL".into()),
            model: Some("DELL U2720Q".into()),
            serial: Some("ABC123".into()),
        })
    );
}

#[test]
fn a_monitor_without_a_serial_text_falls_back_to_the_numeric_serial() {
    let monitor = edid([0x10, 0xac], &[(0xfc, "Panel")], 4242);
    assert_eq!(parse_edid(&monitor).unwrap().serial.as_deref(), Some("4242"));
    let anonymous = edid([0x10, 0xac], &[], 0);
    assert_eq!(parse_edid(&anonymous).unwrap().serial, None);
}

#[test]
fn the_qemu_virtual_screen_is_recognised() {
    let qemu = edid([0x49, 0x14], &[(0xfc, "QEMU Monitor")], 0);
    let info = parse_edid(&qemu).unwrap();
    assert_eq!(info.make.as_deref(), Some("RHT"));
    assert_eq!(info.model.as_deref(), Some("QEMU Monitor"));
}

#[test]
fn garbage_or_truncated_edid_is_ignored_instead_of_crashing() {
    assert_eq!(parse_edid(&[0u8; 128]), None);
    assert_eq!(parse_edid(&[0x00, 0xff, 0xff]), None);
}

#[test]
fn vendor_codes_become_full_names_from_the_hardware_id_list() {
    let ids = "DEK\tDelta Kogyo Co., Ltd.\nDEL\tDell Inc.\nSAM\tSamsung Electric Company\n";
    assert_eq!(vendor_name("DEL", ids).as_deref(), Some("Dell Inc."));
    assert_eq!(vendor_name("ZZZ", ids), None);
}
