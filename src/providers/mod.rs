pub mod adb;
pub mod atk;
pub mod bt;
pub mod hid_battery;
pub mod usb_inventory;

use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct DeviceBattery {
    pub key: String,
    pub name: String,
    pub kind: &'static str,
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
    pub connected: bool,
    pub source: &'static str,
}

pub struct PollOutput {
    pub devices: Vec<DeviceBattery>,
    pub usb: Vec<String>,
    pub bluetooth: Vec<String>,
}

pub fn guess_kind(name: &str) -> &'static str {
    let n = name.to_lowercase();
    if ["controller", "gamepad", "手柄", "xbox", "dualsense", "dualshock", "joy-con", "pro controller", "8bitdo"]
        .iter()
        .any(|k| n.contains(k))
    {
        return "手柄";
    }
    if ["mouse", "鼠标", "dongle"].iter().any(|k| n.contains(k)) {
        return "鼠标";
    }
    if ["keyboard", "键盘"].iter().any(|k| n.contains(k)) {
        return "键盘";
    }
    if ["remote", "遥控", "air mouse", "空鼠"].iter().any(|k| n.contains(k)) {
        return "遥控器";
    }
    if ["headset", "headphone", "耳机", "earbuds", "buds", "airpods", "freebuds"]
        .iter()
        .any(|k| n.contains(k))
    {
        return "耳机";
    }
    "设备"
}

pub fn poll_all() -> PollOutput {
    let (atk_devs, bt_poll, hid_devs, adb_devs, usb) = std::thread::scope(|s| {
        let h_atk = s.spawn(atk::poll);
        let h_bt = s.spawn(bt::poll_full);
        let h_hid = s.spawn(hid_battery::poll);
        let h_adb = s.spawn(adb::poll);
        let h_usb = s.spawn(usb_inventory::poll);
        (
            h_atk.join().unwrap_or_default(),
            h_bt.join().unwrap_or_else(|_| bt::BtPoll::default()),
            h_hid.join().unwrap_or_default(),
            h_adb.join().unwrap_or_default(),
            h_usb.join().unwrap_or_default(),
        )
    });

    let bt_names: HashSet<String> = bt_poll
        .devices
        .iter()
        .map(|d| d.name.to_lowercase())
        .collect();
    let mut devices = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    for d in atk_devs
        .into_iter()
        .chain(bt_poll.devices)
        .chain(hid_devs)
        .chain(adb_devs)
    {
        if d.source == "HID" && bt_names.contains(&d.name.to_lowercase()) {
            continue;
        }
        if !seen_keys.insert(d.key.clone()) {
            continue;
        }
        devices.push(d);
    }
    PollOutput {
        devices,
        usb,
        bluetooth: bt_poll.inventory,
    }
}
