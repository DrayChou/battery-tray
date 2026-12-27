use std::env;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::DeviceBattery;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn find_adb() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(root) = env::var_os(var) {
            candidates.push(
                PathBuf::from(root)
                    .join("platform-tools")
                    .join("adb.exe"),
            );
        }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Android")
                .join("Sdk")
                .join("platform-tools")
                .join("adb.exe"),
        );
    }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            candidates.push(dir.join("adb.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn run_adb(adb: &PathBuf, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(adb);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn read_device(adb: &PathBuf, serial: &str, model: &str) -> Option<DeviceBattery> {
    let out = run_adb(adb, &["-s", serial, "shell", "dumpsys", "battery"])?;
    let mut level: Option<i32> = None;
    let mut scale: i32 = 100;
    let mut status: Option<i32> = None;
    for line in out.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "level" => level = value.parse().ok(),
            "scale" => scale = value.parse().unwrap_or(100),
            "status" => status = value.parse().ok(),
            _ => {}
        }
    }
    let level = level?;
    if scale <= 0 {
        scale = 100;
    }
    let percent = ((level * 100 + scale / 2) / scale).clamp(0, 100) as u8;
    let charging = status == Some(2);
    let full = status == Some(5);
    let name = if model.is_empty() {
        "Android 设备".to_string()
    } else {
        format!("Android {model}")
    };
    Some(DeviceBattery {
        key: format!("adb:{serial}"),
        name,
        kind: "手机",
        percent,
        charging,
        full,
        connected: true,
        source: "ADB",
    })
}

pub fn poll() -> Vec<DeviceBattery> {
    let Some(adb) = find_adb() else {
        return Vec::new();
    };
    let Some(list) = run_adb(&adb, &["devices", "-l"]) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("List of") || line.starts_with('*') {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(serial) = tokens.next() else {
            continue;
        };
        let Some(state) = tokens.next() else {
            continue;
        };
        if state != "device" {
            continue;
        }
        let model = tokens
            .filter_map(|token| token.strip_prefix("model:"))
            .next()
            .unwrap_or("");
        if let Some(device) = read_device(&adb, serial, model) {
            result.push(device);
        }
    }
    result
}
