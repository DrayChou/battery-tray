use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null_mut;

use hidapi::HidApi;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetFeature, HidD_GetInputReport, HidD_GetPreparsedData,
    HidP_GetCaps, HidP_GetUsageValue, HidP_GetValueCaps, HidP_Feature, HidP_Input, HIDP_CAPS,
    HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::CreateFileW;

use super::{guess_kind, DeviceBattery};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;

fn scale_percent(raw: u32, logical_min: i32, logical_max: i32) -> Option<u8> {
    if raw == 0 {
        return None;
    }
    if logical_max > logical_min {
        if logical_min == 0 && logical_max <= 100 {
            return (raw <= 100).then_some(raw as u8);
        }
        let pct = (raw as f64 - logical_min as f64) * 100.0
            / (logical_max as f64 - logical_min as f64);
        let pct = pct.round();
        if (0.0..=100.0).contains(&pct) {
            return Some(pct as u8);
        }
    }
    (raw <= 100).then_some(raw as u8)
}

struct BatteryCaps {
    report_type: i32,
    report_id: u8,
    page: u16,
    usage: u16,
    link_collection: u16,
    logical_min: i32,
    logical_max: i32,
    report_len: u16,
}

pub fn poll() -> Vec<DeviceBattery> {
    let Ok(api) = HidApi::new() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for info in api.device_list() {
        let top_page = info.usage_page();
        if matches!(top_page, 0x0D | 0x84 | 0x85) {
            continue;
        }
        let path = info.path().to_string_lossy().into_owned();
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();

        let caps_found = unsafe {
            let handle = CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut pp: PHIDP_PREPARSED_DATA = 0;
            if !HidD_GetPreparsedData(handle, &mut pp) {
                CloseHandle(handle);
                continue;
            }
            let mut caps: HIDP_CAPS = zeroed();
            if HidP_GetCaps(pp, &mut caps) != HIDP_STATUS_SUCCESS {
                HidD_FreePreparsedData(pp);
                CloseHandle(handle);
                continue;
            }
            if matches!(caps.UsagePage, 0x0D | 0x84 | 0x85) {
                HidD_FreePreparsedData(pp);
                CloseHandle(handle);
                continue;
            }

            let mut found: Option<BatteryCaps> = None;
            for (report_type, count, report_len) in [
                (
                    HidP_Feature,
                    caps.NumberFeatureValueCaps,
                    caps.FeatureReportByteLength,
                ),
                (
                    HidP_Input,
                    caps.NumberInputValueCaps,
                    caps.InputReportByteLength,
                ),
            ] {
                if count == 0 || report_len == 0 {
                    continue;
                }
                let mut count = count;
                let mut list = vec![HIDP_VALUE_CAPS::default(); count as usize];
                if HidP_GetValueCaps(report_type, list.as_mut_ptr(), &mut count, pp)
                    != HIDP_STATUS_SUCCESS
                {
                    continue;
                }
                for v in list.into_iter().take(count as usize) {
                    let usage = if v.IsRange {
                        v.Anonymous.Range.UsageMin
                    } else {
                        v.Anonymous.NotRange.Usage
                    };
                    if (v.UsagePage == 0x06 && usage == 0x20)
                        || (v.UsagePage == 0x85 && usage == 0x65)
                    {
                        found = Some(BatteryCaps {
                            report_type,
                            report_id: v.ReportID,
                            page: v.UsagePage,
                            usage,
                            link_collection: v.LinkCollection,
                            logical_min: v.LogicalMin,
                            logical_max: v.LogicalMax,
                            report_len,
                        });
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            HidD_FreePreparsedData(pp);
            CloseHandle(handle);
            found
        };

        let Some(caps) = caps_found else {
            continue;
        };

        let percent = unsafe {
            let mut handle = CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                handle = CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                );
            }
            if handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut pp: PHIDP_PREPARSED_DATA = 0;
            if !HidD_GetPreparsedData(handle, &mut pp) {
                CloseHandle(handle);
                continue;
            }

            let mut buf = vec![0u8; caps.report_len as usize];
            buf[0] = caps.report_id;
            let got = if caps.report_type == HidP_Feature {
                HidD_GetFeature(handle, buf.as_mut_ptr() as *mut c_void, caps.report_len as u32)
            } else {
                HidD_GetInputReport(handle, buf.as_mut_ptr() as *mut c_void, caps.report_len as u32)
            };
            let mut percent = None;
            if got {
                let mut value: u32 = 0;
                let status = HidP_GetUsageValue(
                    caps.report_type,
                    caps.page,
                    caps.link_collection,
                    caps.usage,
                    &mut value,
                    pp,
                    buf.as_ptr(),
                    caps.report_len as u32,
                );
                if status == HIDP_STATUS_SUCCESS {
                    percent = scale_percent(value, caps.logical_min, caps.logical_max);
                }
            }
            HidD_FreePreparsedData(pp);
            CloseHandle(handle);
            percent
        };

        let Some(percent) = percent else {
            continue;
        };

        let product = info.product_string().unwrap_or("").trim().to_string();
        let name = if product.is_empty() {
            format!("HID 设备 {:04X}:{:04X}", info.vendor_id(), info.product_id())
        } else {
            product
        };
        let key = format!(
            "hid:{:04x}:{:04x}:{}",
            info.vendor_id(),
            info.product_id(),
            name.to_lowercase()
        );
        if !seen.insert(key.clone()) {
            continue;
        }
        result.push(DeviceBattery {
            key,
            kind: guess_kind(&name),
            name,
            percent,
            charging: false,
            full: false,
            connected: true,
            source: "HID",
        });
    }
    result
}
