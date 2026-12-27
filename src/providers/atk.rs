use std::collections::BTreeMap;
use std::ffi::CString;
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};

use super::{guess_kind, DeviceBattery};

const COMPX_REPORT_ID: u8 = 8;
const HECHI_REPORT_ID: u8 = 11;

fn known_family(name: &str, vid: u16, pid: u16) -> bool {
    let n = name.to_lowercase();
    ["atk", "vxe", "vgn", "dragonfly", "nearlink"]
        .iter()
        .any(|k| n.contains(k))
        || matches!(vid, 0x373B | 0x3537 | 0x3554 | 0x320F)
        || (vid == 0x373B && pid == 0x10C9)
}

fn normalize_report<'a>(data: &'a [u8], report_id: u8) -> &'a [u8] {
    if data.first() == Some(&report_id) {
        &data[1..]
    } else {
        data
    }
}

fn normalize_charge(battery_percent: u8, flag: u8) -> Option<(u8, bool, bool)> {
    if battery_percent > 100 {
        return None;
    }
    if flag & 2 == 2 {
        return Some((100, false, true));
    }
    Some((battery_percent, flag & 1 != 0, false))
}

fn read_compx(dev: &HidDevice) -> Option<(u8, bool, bool)> {
    let mut request = [0u8; 16];
    request[0] = 4;
    let mut sum = COMPX_REPORT_ID;
    for value in &request[..15] {
        sum = sum.wrapping_add(*value);
    }
    request[15] = 85u8.wrapping_sub(sum);

    let mut frame = [0u8; 17];
    frame[0] = COMPX_REPORT_ID;
    frame[1..].copy_from_slice(&request);
    dev.write(&frame).ok()?;

    let mut buf = [0u8; 128];
    let deadline = Instant::now() + Duration::from_millis(450);
    while Instant::now() < deadline {
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 250) as i32;
        let n = dev.read_timeout(&mut buf, wait).ok()?;
        if n == 0 {
            continue;
        }
        let data = normalize_report(&buf[..n], COMPX_REPORT_ID);
        if data.len() >= 7 && data[0] == 4 {
            if data[1] == 255 {
                return None;
            }
            return normalize_charge(data[5], data[6]);
        }
    }
    None
}

fn read_hechi(dev: &HidDevice) -> Option<(u8, bool, bool)> {
    let mut request = [0u8; 63];
    request[0] = 19;
    let mut frame = [0u8; 64];
    frame[0] = HECHI_REPORT_ID;
    frame[1..].copy_from_slice(&request);
    dev.write(&frame).ok()?;

    let mut buf = [0u8; 128];
    let deadline = Instant::now() + Duration::from_millis(450);
    while Instant::now() < deadline {
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 250) as i32;
        let n = dev.read_timeout(&mut buf, wait).ok()?;
        if n == 0 {
            continue;
        }
        let data = normalize_report(&buf[..n], HECHI_REPORT_ID);
        if data.len() >= 18 && data[0] == 19 {
            if data[2] == 255 {
                return None;
            }
            return normalize_charge(data[17], data[16]);
        }
    }
    None
}

pub fn poll() -> Vec<DeviceBattery> {
    let Ok(api) = HidApi::new() else {
        return Vec::new();
    };

    let mut groups: BTreeMap<(u16, u16, String), Vec<CString>> = BTreeMap::new();
    for info in api.device_list() {
        let product = info.product_string().unwrap_or("").trim().to_string();
        let vid = info.vendor_id();
        let pid = info.product_id();
        if !known_family(&product, vid, pid) {
            continue;
        }
        let up = info.usage_page();
        let usage = info.usage();
        if up >= 0xFF00 && (usage == 2 || up == 0xFF00) {
            groups
                .entry((vid, pid, product))
                .or_default()
                .push(info.path().to_owned());
        }
    }

    let mut result = Vec::new();
    for ((vid, pid, product), paths) in groups {
        let mut reading = None;
        for path in &paths {
            let Ok(dev) = api.open_path(path) else {
                continue;
            };
            if let Some((percent, charging, full)) = read_compx(&dev) {
                reading = Some((percent, charging, full));
                break;
            }
            if let Some((percent, charging, full)) = read_hechi(&dev) {
                reading = Some((percent, charging, full));
                break;
            }
        }
        let Some((percent, charging, full)) = reading else {
            continue;
        };

        let name = if vid == 0x373B && pid == 0x10C9 {
            "ATK 蜻蜓 A9 SE".to_string()
        } else if product.is_empty() {
            format!("ATK/VXE 设备 ({vid:04X}:{pid:04X})")
        } else {
            product.clone()
        };
        let kind = if name.to_lowercase().contains("keyboard") || name.contains("键盘") {
            "键盘"
        } else if name.to_lowercase().contains("mouse")
            || name.to_lowercase().contains("dongle")
            || name.contains("鼠标")
            || (vid == 0x373B && pid == 0x10C9)
        {
            "鼠标"
        } else {
            guess_kind(&name)
        };
        result.push(DeviceBattery {
            key: format!("atk:{vid:04x}:{pid:04x}:{}", product.to_lowercase()),
            name,
            kind,
            percent,
            charging,
            full,
            connected: true,
            source: "ATK/VXE HID",
        });
    }
    result
}
