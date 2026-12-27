use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::ptr::{copy_nonoverlapping, null, null_mut, slice_from_raw_parts_mut};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT,
    HDEVINFO, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
    DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;

use super::{guess_kind, DeviceBattery};

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> GUID {
    GUID {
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

const K_CONTAINER_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0x8c7ed206,
        0x3f8a,
        0x4827,
        [0xb3, 0xab, 0xae, 0x9e, 0x1f, 0xae, 0xfc, 0x6c],
    ),
    pid: 2,
};

const K_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0x83da6326,
        0x97a6,
        0x4088,
        [0x94, 0x53, 0xa1, 0x92, 0x3f, 0x57, 0x3b, 0x29],
    ),
    pid: 15,
};

const K_BT_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: guid(
        0x104ea319,
        0x6ee2,
        0x4701,
        [0xbd, 0x47, 0x8d, 0xdb, 0xf4, 0x25, 0xbb, 0xe5],
    ),
    pid: 2,
};

#[derive(Default)]
struct Entry {
    main_name: Option<String>,
    any_name: String,
    main: bool,
    connected: bool,
    conn_seen: bool,
    percent: Option<u8>,
}

#[derive(Default)]
pub struct BtPoll {
    pub devices: Vec<DeviceBattery>,
    pub inventory: Vec<String>,
}

fn strip_service_suffix(name: &str) -> String {
    const SUFFIXES: &[&str] = &[
        " Hands-Free AG",
        " Hands-Free",
        " Avrcp Transport",
        " Stereo",
        " Audio Gateway",
    ];
    for suffix in SUFFIXES {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    name.to_string()
}

unsafe fn get_prop(
    devs: HDEVINFO,
    dd: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    buf: &mut [u8],
) -> Option<DEVPROPTYPE> {
    let mut ty: DEVPROPTYPE = 0;
    let ok = SetupDiGetDevicePropertyW(
        devs,
        dd,
        key,
        &mut ty,
        buf.as_mut_ptr(),
        buf.len() as u32,
        null_mut(),
        0,
    );
    (ok != 0).then_some(ty)
}

unsafe fn string_prop(devs: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut buf = [0u16; 256];
    let bytes = slice_from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 2);
    let ty = get_prop(devs, dd, key, &mut *bytes)?;
    if ty != DEVPROP_TYPE_STRING && ty != DEVPROP_TYPE_STRING_LIST {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

unsafe fn guid_prop(devs: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<GUID> {
    let mut bytes = [0u8; size_of::<GUID>()];
    let ty = get_prop(devs, dd, key, &mut bytes)?;
    if ty != DEVPROP_TYPE_GUID {
        return None;
    }
    let mut out: GUID = zeroed();
    copy_nonoverlapping(bytes.as_ptr(), &mut out as *mut GUID as *mut u8, bytes.len());
    Some(out)
}

unsafe fn bool_prop(devs: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<bool> {
    let mut bytes = [0u8; 1];
    let ty = get_prop(devs, dd, key, &mut bytes)?;
    (ty == DEVPROP_TYPE_BOOLEAN).then_some(bytes[0] != 0)
}

unsafe fn byte_prop(devs: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<u8> {
    let mut bytes = [0u8; 1];
    let ty = get_prop(devs, dd, key, &mut bytes)?;
    (ty == DEVPROP_TYPE_BYTE).then_some(bytes[0])
}

fn guid_key(g: &GUID) -> String {
    format!(
        "{:08x}{:04x}{:04x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7]
    )
}

pub fn poll_full() -> BtPoll {
    let mut entries: HashMap<String, Entry> = HashMap::new();
    unsafe {
        let devs = SetupDiGetClassDevsW(
            null(),
            null(),
            null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        );
        if devs == -1isize {
            return BtPoll::default();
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
            if SetupDiGetDeviceInstanceIdW(devs, &dd, id_buf.as_mut_ptr(), id_buf.len() as u32, null_mut()) == 0 {
                continue;
            }
            let id_len = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
            let instance = String::from_utf16_lossy(&id_buf[..id_len]);
            let upper = instance.to_uppercase();
            if !(upper.starts_with("BTHENUM\\")
                || upper.starts_with("BTHLE\\")
                || upper.starts_with("BTHLEDEVICE\\"))
            {
                continue;
            }
            let is_main = upper.starts_with("BTHENUM\\DEV_")
                || upper.starts_with("BTHLE\\DEV_")
                || upper.starts_with("BTHLEDEVICE\\DEV_");

            let cid = match guid_prop(devs, &dd, &K_CONTAINER_ID) {
                Some(g) => guid_key(&g),
                None => instance.clone(),
            };

            let entry = entries.entry(cid).or_default();
            if is_main {
                entry.main = true;
            }

            let connected = bool_prop(devs, &dd, &K_IS_CONNECTED);
            if let Some(c) = connected {
                entry.conn_seen = true;
                entry.connected |= c;
            }

            if let Some(name) = string_prop(devs, &dd, &K_FRIENDLY_NAME)
                .or_else(|| string_prop(devs, &dd, &K_DEVICE_DESC))
            {
                let name = strip_service_suffix(&name);
                if is_main {
                    entry.main_name = Some(name);
                } else if entry.any_name.is_empty() {
                    entry.any_name = name;
                }
            }

            if let Some(pct) = byte_prop(devs, &dd, &K_BT_BATTERY) {
                if pct <= 100 {
                    entry.percent = Some(pct);
                }
            }
        }
        SetupDiDestroyDeviceInfoList(devs);
    }

    let mut devices = Vec::new();
    let mut inventory = Vec::new();
    for (cid, mut entry) in entries {
        let online = if entry.conn_seen {
            entry.connected
        } else {
            true
        };
        let name = entry
            .main_name
            .take()
            .or_else(|| (!entry.any_name.is_empty()).then_some(entry.any_name))
            .unwrap_or_else(|| "蓝牙设备".to_string());
        let percent = entry.percent.take();
        if let Some(percent) = percent {
            devices.push(DeviceBattery {
                key: format!("bt:{cid}"),
                kind: guess_kind(&name),
                name: name.clone(),
                percent,
                charging: false,
                full: false,
                connected: online,
                source: "蓝牙",
            });
        }
        if entry.main || percent.is_some() {
            let batt = percent
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "--".to_string());
            inventory.push(format!(
                "{}  {}  {}",
                name,
                batt,
                if online { "已连接" } else { "离线" }
            ));
        }
    }
    inventory.sort();
    BtPoll { devices, inventory }
}
