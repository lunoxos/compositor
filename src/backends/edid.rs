use std::path::Path;

const EDID_HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
const PNP_ID_FILES: [&str; 2] = ["/usr/share/hwdata/pnp.ids", "/usr/share/misc/pnp.ids"];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
}

fn descriptor_text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|byte| *byte == 0x0a).unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub fn parse_edid(edid: &[u8]) -> Option<MonitorInfo> {
    if edid.len() < 128 || edid[..8] != EDID_HEADER {
        return None;
    }
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| {
        let value = ((id >> shift) & 0x1f) as u8;
        (1..=26).contains(&value).then(|| char::from(b'A' + value - 1))
    };
    let make = match (letter(10), letter(5), letter(0)) {
        (Some(first), Some(second), Some(third)) => Some(format!("{first}{second}{third}")),
        _ => None,
    };
    let mut info = MonitorInfo {
        make,
        ..MonitorInfo::default()
    };
    for descriptor in edid[54..126].chunks_exact(18) {
        if descriptor[..3] != [0, 0, 0] {
            continue;
        }
        match descriptor[3] {
            0xfc => info.model = descriptor_text(&descriptor[5..]),
            0xff => info.serial = descriptor_text(&descriptor[5..]),
            _ => {}
        }
    }
    if info.serial.is_none() {
        let number = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
        info.serial = (number != 0).then(|| number.to_string());
    }
    Some(info)
}

pub fn vendor_name(code: &str, pnp_ids: &str) -> Option<String> {
    pnp_ids.lines().find_map(|line| {
        let (id, name) = line.split_once('\t')?;
        (id == code).then(|| name.trim().to_string())
    })
}

pub fn with_vendor_name(mut info: MonitorInfo) -> MonitorInfo {
    if let Some(code) = info.make.clone() {
        let name = PNP_ID_FILES
            .iter()
            .filter(|path| Path::new(path).is_file())
            .find_map(|path| std::fs::read_to_string(path).ok())
            .and_then(|ids| vendor_name(&code, &ids));
        if let Some(name) = name {
            info.make = Some(name);
        }
    }
    info
}

#[cfg(test)]
#[path = "../../tests/edid.rs"]
mod tests;
