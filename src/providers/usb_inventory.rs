use std::collections::BTreeMap;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT,
    HDEVINFO, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> windows_sys::core::GUID {
    windows_sys::core::GUID {
        data1,
        data2,
        data3,
        data4,
    }
}

const K_FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0xa45c254e,
        0xdf1c,
        0x4efd,
        [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
    ),
    pid: 14,
};

const K_DEVICE_DESC: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0xa45c254e,
        0xdf1c,
        0x4efd,
        [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
    ),
    pid: 2,
};

const K_BUS_REPORTED_DESC: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0x540b947e,
        0x8b40,
        0x45bc,
        [0xa8, 0xa2, 0x6a, 0x0b, 0x89, 0x4c, 0xbd, 0xa2],
    ),
    pid: 4,
};

unsafe fn get_str(
    devs: HDEVINFO,
    dd: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut ty: DEVPROPTYPE = 0;
    let ok = SetupDiGetDevicePropertyW(
        devs,
        dd,
        key,
        &mut ty,
        buf.as_mut_ptr() as *mut u8,
        (buf.len() * 2) as u32,
        null_mut(),
        0,
    );
    if ok == 0 || (ty != DEVPROP_TYPE_STRING && ty != DEVPROP_TYPE_STRING_LIST) {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn vid_pid(hwid: &str) -> Option<(u16, u16)> {
    let upper = hwid.to_uppercase();
    let vid_pos = upper.find("VID_")?;
    let pid_pos = upper.find("PID_")?;
    let vid = u16::from_str_radix(upper.get(vid_pos + 4..vid_pos + 8)?, 16).ok()?;
    let pid = u16::from_str_radix(upper.get(pid_pos + 4..pid_pos + 8)?, 16).ok()?;
    Some((vid, pid))
}

pub fn poll() -> Vec<String> {
    let mut groups: BTreeMap<String, (u8, String)> = BTreeMap::new();
    unsafe {
        let enumerator: Vec<u16> = "USB\0".encode_utf16().collect();
        let devs = SetupDiGetClassDevsW(
            null(),
            enumerator.as_ptr(),
            null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        );
        if devs == -1isize {
            return Vec::new();
        }
        let mut index = 0u32;
        loop {
            let mut dd: SP_DEVINFO_DATA = zeroed();
            dd.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(devs, index, &mut dd) == 0 {
                break;
            }
            index += 1;

            let mut id_buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(
                devs,
                &dd,
                id_buf.as_mut_ptr(),
                id_buf.len() as u32,
                null_mut(),
            ) == 0
            {
                continue;
            }
            let id_len = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
            let inst = String::from_utf16_lossy(&id_buf[..id_len]);
            let upper = inst.to_uppercase();
            if upper.contains("ROOT_HUB") || upper.starts_with("USB\\ROOT_") {
                continue;
            }
            let hwid = inst.split('\\').take(2).collect::<Vec<_>>().join("\\");
            let base = hwid.split("&MI_").next().unwrap_or(&hwid).to_string();
            let Some((vid, pid)) = vid_pid(&base) else {
                continue;
            };
            if vid == 0x8087 {
                continue; // internal Intel Bluetooth adapter
            }

            let mut candidate: Option<(u8, String)> = None;
            if let Some(name) = get_str(devs, &dd, &K_BUS_REPORTED_DESC) {
                candidate = Some((3, name));
            } else if let Some(name) = get_str(devs, &dd, &K_FRIENDLY_NAME) {
                candidate = Some((2, name));
            } else if let Some(name) = get_str(devs, &dd, &K_DEVICE_DESC) {
                candidate = Some((1, name));
            }
            let Some((score, name)) = candidate else {
                continue;
            };
            if name == "USB Composite Device" || name == "USB 输入设备" {
                continue;
            }
            let label = format!("{name}  ({vid:04X}:{pid:04X})");
            match groups.get(&base) {
                Some((existing_score, _)) if *existing_score >= score => {}
                _ => {
                    groups.insert(base, (score, label));
                }
            }
        }
        SetupDiDestroyDeviceInfoList(devs);
    }
    let mut items: Vec<String> = groups.into_values().map(|(_, text)| text).collect();
    items.sort();
    items.dedup();
    items
}
