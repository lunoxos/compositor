use std::sync::Arc;

pub const NEUTRAL_TEMPERATURE: u32 = 6500;
pub const SCHEDULE_SMEAR_HOURS: f64 = 1.0;
const CALIBRATION_SAMPLES: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct Calibration {
    pub channels: [Vec<f64>; 3],
}

impl Calibration {
    pub fn sample(&self, channel: usize, x: f64) -> f64 {
        let table = &self.channels[channel];
        if table.len() < 2 {
            return x;
        }
        let position = x.clamp(0.0, 1.0) * (table.len() - 1) as f64;
        let below = position.floor() as usize;
        let above = (below + 1).min(table.len() - 1);
        let fraction = position - below as f64;
        table[below] + (table[above] - table[below]) * fraction
    }
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_s15_fixed16(bytes: &[u8], at: usize) -> Option<f64> {
    Some(read_u32(bytes, at)? as i32 as f64 / 65536.0)
}

pub fn parse_vcgt(icc: &[u8]) -> Option<Calibration> {
    let tag_count = read_u32(icc, 128)? as usize;
    let tag = (0..tag_count.min(1024)).find_map(|index| {
        let entry = 132 + index * 12;
        (icc.get(entry..entry + 4)? == b"vcgt").then(|| read_u32(icc, entry + 4).map(|offset| offset as usize))?
    })?;
    if icc.get(tag..tag + 4)? != b"vcgt" {
        return None;
    }
    match read_u32(icc, tag + 8)? {
        0 => {
            let channels = read_u16(icc, tag + 12)? as usize;
            let count = read_u16(icc, tag + 14)? as usize;
            let size = read_u16(icc, tag + 16)? as usize;
            if !matches!(channels, 1 | 3) || count < 2 || !matches!(size, 1 | 2) {
                return None;
            }
            let data = tag + 18;
            let max = if size == 1 { 255.0 } else { 65535.0 };
            let read = |channel: usize, entry: usize| -> Option<f64> {
                let at = data + (channel * count + entry) * size;
                let value = if size == 1 { *icc.get(at)? as f64 } else { read_u16(icc, at)? as f64 };
                Some(value / max)
            };
            let table = |channel: usize| -> Option<Vec<f64>> { (0..count).map(|entry| read(channel, entry)).collect() };
            let red = table(0)?;
            let (green, blue) = if channels == 3 { (table(1)?, table(2)?) } else { (red.clone(), red.clone()) };
            Some(Calibration {
                channels: [red, green, blue],
            })
        }
        1 => {
            let curve = |channel: usize| -> Option<Vec<f64>> {
                let at = tag + 12 + channel * 12;
                let gamma = read_s15_fixed16(icc, at)?;
                let min = read_s15_fixed16(icc, at + 4)?;
                let max = read_s15_fixed16(icc, at + 8)?;
                if !(gamma > 0.0) {
                    return None;
                }
                Some(
                    (0..CALIBRATION_SAMPLES)
                        .map(|index| {
                            let x = index as f64 / (CALIBRATION_SAMPLES - 1) as f64;
                            (min + (max - min) * x.powf(gamma)).clamp(0.0, 1.0)
                        })
                        .collect(),
                )
            };
            Some(Calibration {
                channels: [curve(0)?, curve(1)?, curve(2)?],
            })
        }
        _ => None,
    }
}

fn blackbody_unscaled(kelvin: f64) -> [f64; 3] {
    let t = kelvin / 100.0;
    let red = if t <= 66.0 { 255.0 } else { 329.698727446 * (t - 60.0).powf(-0.1332047592) };
    let green = if t <= 66.0 {
        99.4708025861 * t.ln() - 161.1195681661
    } else {
        288.1221695283 * (t - 60.0).powf(-0.0755148492)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.5177312231 * (t - 10.0).ln() - 305.0447927307
    };
    [red, green, blue]
}

pub fn whitepoint(kelvin: u32) -> [f64; 3] {
    if kelvin >= NEUTRAL_TEMPERATURE {
        return [1.0, 1.0, 1.0];
    }
    let color = blackbody_unscaled(kelvin as f64);
    let neutral = blackbody_unscaled(NEUTRAL_TEMPERATURE as f64);
    [0, 1, 2].map(|channel| (color[channel] / neutral[channel]).clamp(0.0, 1.0))
}

fn hours_between(start: f64, now: f64) -> f64 {
    (now - start).rem_euclid(24.0)
}

fn is_time_between(now: f64, from: f64, to: f64) -> bool {
    hours_between(from, now) < hours_between(from, to)
}

pub fn night_factor(now: f64, from: f64, to: f64) -> f64 {
    let span = hours_between(from, to);
    if span <= 0.0 {
        return 0.0;
    }
    let smear = SCHEDULE_SMEAR_HOURS.min(span).min(24.0 - span);
    if !is_time_between(now, from - smear, to) {
        return 0.0;
    }
    if smear > 0.0 && is_time_between(now, from - smear, from) {
        return 1.0 - hours_between(now, from) / smear;
    }
    if smear > 0.0 && is_time_between(now, to - smear, to) {
        return hours_between(now, to) / smear;
    }
    1.0
}

pub fn night_temperature(target: u32, factor: f64) -> u32 {
    let target = target.min(NEUTRAL_TEMPERATURE) as f64;
    let neutral = NEUTRAL_TEMPERATURE as f64;
    (neutral - (neutral - target) * factor.clamp(0.0, 1.0)).round() as u32
}

pub fn sun_times(latitude: f64, longitude: f64, day_of_year: u32, utc_offset_hours: f64) -> Option<(f64, f64)> {
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }
    let gamma = 2.0 * std::f64::consts::PI / 365.0 * (day_of_year as f64 - 1.0);
    let equation_of_time = 229.18
        * (0.000075 + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());
    let declination = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin() - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();
    let latitude = latitude.to_radians();
    let cos_hour_angle =
        90.833f64.to_radians().cos() / (latitude.cos() * declination.cos()) - latitude.tan() * declination.tan();
    if !(-1.0..=1.0).contains(&cos_hour_angle) {
        return None;
    }
    let hour_angle = cos_hour_angle.acos().to_degrees();
    let to_local = |utc_minutes: f64| (utc_minutes / 60.0 + utc_offset_hours).rem_euclid(24.0);
    let sunrise = to_local(720.0 - 4.0 * (longitude + hour_angle) - equation_of_time);
    let sunset = to_local(720.0 - 4.0 * (longitude - hour_angle) - equation_of_time);
    Some((sunrise, sunset))
}

#[derive(Debug, Clone)]
pub struct GammaRequest {
    pub whitepoint: [f64; 3],
    pub calibration: Option<Arc<Calibration>>,
}

impl PartialEq for GammaRequest {
    fn eq(&self, other: &Self) -> bool {
        self.whitepoint == other.whitepoint
            && match (&self.calibration, &other.calibration) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

impl GammaRequest {
    pub fn ramp(&self, size: usize) -> [Vec<u16>; 3] {
        [0, 1, 2].map(|channel| {
            (0..size)
                .map(|index| {
                    let x = if size > 1 { index as f64 / (size - 1) as f64 } else { 1.0 };
                    let value = self
                        .calibration
                        .as_ref()
                        .map_or(x, |calibration| calibration.sample(channel, x));
                    (value * self.whitepoint[channel] * 65535.0).round().clamp(0.0, 65535.0) as u16
                })
                .collect()
        })
    }
}

pub fn colord_device_id(make: &str, model: &str, serial: &str, connector: &str) -> String {
    let known = |value: &str| !value.is_empty() && value != "Unknown";
    let parts: Vec<&str> = [make, model, serial].into_iter().filter(|value| known(value)).collect();
    if parts.is_empty() {
        return format!("xrandr-{connector}");
    }
    format!("xrandr-{}", parts.join("-"))
}

#[cfg(test)]
#[path = "../../tests/color.rs"]
mod tests;
