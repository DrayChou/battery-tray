#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod icon;
mod providers;

use std::fs;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
    HICON, HMENU, MSG, WNDCLASSW,
};

use providers::DeviceBattery;

const POLL_INTERVAL_ONLINE: Duration = Duration::from_secs(15);
const POLL_INTERVAL_RETRY: Duration = Duration::from_secs(5);
const WM_TRAY: u32 = 0x8000 + 1;
const WM_QUIT: u32 = 0x0012;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_CONTEXTMENU: u32 = 0x007B;
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;

const CMD_REFRESH: usize = 1;
const CMD_EXIT: usize = 2;
const CMD_DEVICE_BASE: usize = 1000;

const MF_STRING: u32 = 0x0000;
const MF_POPUP: u32 = 0x0010;
const MF_SEPARATOR: u32 = 0x0800;
const MF_DISABLED: u32 = 0x0002;
const MF_GRAYED: u32 = 0x0001;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_RETURNCMD: u32 = 0x0100;
const PM_REMOVE: u32 = 0x0001;

struct CachedDevice {
    dev: DeviceBattery,
    online: bool,
    last_seen: Instant,
}

struct Shared {
    devices: Vec<CachedDevice>,
    usb: Vec<String>,
    bluetooth_list: Vec<String>,
    dirty: bool,
}

struct Row {
    dev: DeviceBattery,
    online: bool,
}

fn kind_static(value: &str) -> &'static str {
    match value {
        "鼠标" => "鼠标",
        "键盘" => "键盘",
        "手机" => "手机",
        "手柄" => "手柄",
        "遥控器" => "遥控器",
        "耳机" => "耳机",
        _ => "设备",
    }
}

fn source_static(value: &str) -> &'static str {
    match value {
        "ATK/VXE HID" => "ATK/VXE HID",
        "蓝牙" => "蓝牙",
        "HID" => "HID",
        _ => "设备",
    }
}

fn state_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("battery-tray").join("state.tsv"))
}

fn load_state() -> Vec<CachedDevice> {
    let Some(path) = state_path() else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let now = Instant::now();
    text.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 7 {
                return None;
            }
            let percent: u8 = parts[3].parse().ok()?;
            if percent > 100 {
                return None;
            }
            Some(CachedDevice {
                dev: DeviceBattery {
                    key: parts[0].to_string(),
                    name: parts[1].to_string(),
                    kind: kind_static(parts[2]),
                    percent,
                    charging: parts[4] == "1",
                    full: parts[5] == "1",
                    connected: false,
                    source: source_static(parts[6]),
                },
                online: false,
                last_seen: now,
            })
        })
        .collect()
}

fn save_state(devices: &[CachedDevice]) {
    let Some(path) = state_path() else {
        return;
    };
    if devices.is_empty() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let mut text = String::new();
    for entry in devices {
        let sanitize = |s: &str| {
            s.chars()
                .map(|c| if matches!(c, '\t' | '\r' | '\n') { ' ' } else { c })
                .collect::<String>()
        };
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            sanitize(&entry.dev.key),
            sanitize(&entry.dev.name),
            entry.dev.kind,
            entry.dev.percent,
            if entry.dev.charging { 1 } else { 0 },
            if entry.dev.full { 1 } else { 0 },
            entry.dev.source
        ));
    }
    let _ = fs::write(path, text);
}

static SHARED: OnceLock<Arc<Mutex<Shared>>> = OnceLock::new();
static REFRESH_REQUESTED: AtomicBool = AtomicBool::new(false);
static TRAY_RE_ADD: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

fn snapshot_rows(shared: &Arc<Mutex<Shared>>) -> Vec<Row> {
    let state = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut rows: Vec<Row> = state
        .devices
        .iter()
        .map(|entry| Row {
            dev: entry.dev.clone(),
            online: entry.online,
        })
        .collect();
    rows.sort_by_key(|row| {
        (
            !row.online,
            if row.dev.kind == "鼠标" { 0u8 } else { 1u8 },
            row.dev.name.to_lowercase(),
        )
    });
    rows
}

fn build_tooltip(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "设备电量：未发现可读设备".to_string();
    }
    let mut parts = Vec::new();
    for row in rows.iter().take(4) {
        if row.online {
            let status = if row.dev.full {
                " 已充满"
            } else if row.dev.charging {
                " 充电中"
            } else {
                ""
            };
            parts.push(format!("{} {}%{}", row.dev.name, row.dev.percent, status));
        } else {
            parts.push(format!("{} 离线(上次{}%)", row.dev.name, row.dev.percent));
        }
    }
    let mut tip = parts.join(" | ");
    if tip.chars().count() > 120 {
        tip = tip.chars().take(119).collect::<String>() + "…";
    }
    tip
}

fn worker_loop(shared: Arc<Mutex<Shared>>) {
    let mut last_poll: Option<Instant> = None;
    let mut next_delay = POLL_INTERVAL_ONLINE;
    loop {
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        let due = last_poll.map_or(true, |t| t.elapsed() >= next_delay)
            || REFRESH_REQUESTED.swap(false, Ordering::Relaxed);
        if due {
            let output = providers::poll_all();
            let now = Instant::now();
            let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
            for entry in &mut state.devices {
                entry.online = false;
            }
            for dev in output.devices {
                let connected = dev.connected;
                if let Some(entry) = state.devices.iter_mut().find(|e| e.dev.key == dev.key) {
                    entry.dev = dev;
                    entry.online = connected;
                    entry.last_seen = now;
                } else {
                    state.devices.push(CachedDevice {
                        dev,
                        online: connected,
                        last_seen: now,
                    });
                }
            }
            state.usb = output.usb;
            state.bluetooth_list = output.bluetooth;
            state
                .devices
                .retain(|e| e.online || e.last_seen.elapsed() < Duration::from_secs(24 * 60 * 60));
            save_state(&state.devices);
            let any_online = state.devices.iter().any(|e| e.online);
            next_delay = if any_online {
                POLL_INTERVAL_ONLINE
            } else {
                POLL_INTERVAL_RETRY
            };
            state.dirty = true;
            last_poll = Some(now);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn copy_to_wide(dst: &mut [u16], src: &str) {
    for value in dst.iter_mut() {
        *value = 0;
    }
    for (i, unit) in src
        .encode_utf16()
        .take(dst.len().saturating_sub(1))
        .enumerate()
    {
        dst[i] = unit;
    }
}

unsafe fn append_menu_text(menu: HMENU, flags: u32, id: usize, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let ptr = if flags & MF_SEPARATOR != 0 {
        null()
    } else {
        wide.as_ptr()
    };
    AppendMenuW(menu, flags, id, ptr);
}

unsafe fn add_submenu(menu: HMENU, label: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let submenu = CreatePopupMenu();
    if submenu.is_null() {
        return;
    }
    for (i, item) in items.iter().enumerate() {
        append_menu_text(submenu, MF_STRING, CMD_DEVICE_BASE + 100 + i, item);
    }
    let text = format!("{label} ({})", items.len());
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    AppendMenuW(menu, MF_POPUP | MF_STRING, submenu as usize, wide.as_ptr());
}

unsafe fn show_menu(hwnd: HWND) {
    let Some(shared) = SHARED.get() else {
        return;
    };
    let rows = snapshot_rows(shared);
    let (usb_items, bluetooth_items) = {
        let state = shared.lock().unwrap_or_else(|e| e.into_inner());
        (state.usb.clone(), state.bluetooth_list.clone())
    };
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    if rows.is_empty() {
        append_menu_text(
            menu,
            MF_STRING | MF_DISABLED | MF_GRAYED,
            0,
            "未发现可读取电量的设备",
        );
    } else {
        for (i, row) in rows.iter().enumerate() {
            let status = if !row.online {
                " · 离线"
            } else if row.dev.full {
                " · 已充满"
            } else if row.dev.charging {
                " · 充电中"
            } else {
                ""
            };
            let text = format!(
                "{} {}%{}  [{}]",
                row.dev.name, row.dev.percent, status, row.dev.source
            );
            append_menu_text(menu, MF_STRING, CMD_DEVICE_BASE + i, &text);
        }
    }
    append_menu_text(menu, MF_SEPARATOR, 0, "");
    add_submenu(menu, "USB 设备", &usb_items);
    add_submenu(menu, "蓝牙设备", &bluetooth_items);
    if !usb_items.is_empty() || !bluetooth_items.is_empty() {
        append_menu_text(menu, MF_SEPARATOR, 0, "");
    }
    append_menu_text(menu, MF_STRING, CMD_REFRESH, "立即刷新");
    append_menu_text(menu, MF_STRING, CMD_EXIT, "退出");

    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    PostMessageW(hwnd, 0, 0, 0);
    DestroyMenu(menu);

    if cmd == CMD_REFRESH as i32 {
        REFRESH_REQUESTED.store(true, Ordering::Relaxed);
    } else if cmd == CMD_EXIT as i32 {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
}

unsafe fn notify_tray(hwnd: HWND, hicon: HICON, tip: &str, added: &mut bool) {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = hicon;
    copy_to_wide(&mut nid.szTip, tip);

    if *added {
        if Shell_NotifyIconW(NIM_MODIFY, &nid) != 0 {
            return;
        }
    }
    Shell_NotifyIconW(NIM_ADD, &nid);
    *added = true;
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam as u32) & 0xFFFF;
            if matches!(
                event,
                WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT
            ) {
                show_menu(hwnd);
            }
            0
        }
        WM_CLOSE => {
            let mut nid: NOTIFYICONDATAW = zeroed();
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => {
            let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
            if taskbar_created != 0 && msg == taskbar_created {
                TRAY_RE_ADD.store(true, Ordering::Relaxed);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn print_once() {
    let output = providers::poll_all();
    if output.devices.is_empty() {
        println!("未发现可读取电量的设备");
    } else {
        for d in output.devices {
            let status = if !d.connected {
                " 离线"
            } else if d.full {
                " 已充满"
            } else if d.charging {
                " 充电中"
            } else {
                ""
            };
            println!(
                "[{}] {}  {}%{}  ({})",
                d.kind, d.name, d.percent, status, d.source
            );
        }
    }
    if !output.usb.is_empty() {
        println!("\nUSB 设备:");
        for item in output.usb {
            println!("  {item}");
        }
    }
    if !output.bluetooth.is_empty() {
        println!("\n蓝牙设备:");
        for item in output.bluetooth {
            println!("  {item}");
        }
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "--once") {
        print_once();
        return;
    }

    let cached = load_state();
    let has_cache = !cached.is_empty();
    let shared = Arc::new(Mutex::new(Shared {
        devices: cached,
        usb: Vec::new(),
        bluetooth_list: Vec::new(),
        dirty: has_cache,
    }));
    let _ = SHARED.set(shared.clone());
    let worker_shared = shared.clone();
    let worker = thread::spawn(move || worker_loop(worker_shared));

    unsafe {
        let hinst = GetModuleHandleW(null());
        let class_name: Vec<u16> = "BatteryTrayHiddenClass\0".encode_utf16().collect();

        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            STOP.store(true, Ordering::Relaxed);
            let _ = worker.join();
            return;
        }

        let taskbar_created: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
        let taskbar_message = RegisterWindowMessageW(taskbar_created.as_ptr());
        TASKBAR_CREATED_MSG.store(taskbar_message, Ordering::Relaxed);

        let mut added = false;
        let mut last_icon_state: Option<(Option<u8>, bool)> = None;
        let mut current_icon: Option<HICON> = None;

        let initial_icon = icon::create_tray_icon(None, false);
        if !initial_icon.is_null() {
            current_icon = Some(initial_icon);
            last_icon_state = Some((None, false));
            notify_tray(hwnd, initial_icon, "设备电量", &mut added);
        }

        let mut msg: MSG = zeroed();
        'outer: loop {
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            if TRAY_RE_ADD.swap(false, Ordering::Relaxed) {
                added = false;
            }

            let dirty = {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if state.dirty {
                    state.dirty = false;
                    true
                } else {
                    false
                }
            };
            if dirty {
                let rows = snapshot_rows(&shared);
                let primary = rows
                    .iter()
                    .find(|r| r.online && r.dev.kind == "鼠标")
                    .or_else(|| rows.iter().find(|r| r.online))
                    .or_else(|| rows.first());
                let icon_state = primary
                    .map(|r| (Some(r.dev.percent), r.online))
                    .unwrap_or((None, false));
                if last_icon_state != Some(icon_state) {
                    let new_icon = icon::create_tray_icon(icon_state.0, icon_state.1);
                    if !new_icon.is_null() {
                        if let Some(old) = current_icon.replace(new_icon) {
                            DestroyIcon(old);
                        }
                        last_icon_state = Some(icon_state);
                    }
                }
                if let Some(hicon) = current_icon {
                    let tip = build_tooltip(&rows);
                    notify_tray(hwnd, hicon, &tip, &mut added);
                }
            }
            thread::sleep(Duration::from_millis(40));
        }

        STOP.store(true, Ordering::Relaxed);
        let _ = worker.join();
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        Shell_NotifyIconW(NIM_DELETE, &nid);
        if let Some(hicon) = current_icon.take() {
            DestroyIcon(hicon);
        }
        DestroyWindow(hwnd);
    }
}
