# battery-tray

Windows system tray battery monitor for wireless mice, keyboards, controllers, remotes, headsets and other devices.
Windows 右下角托盘多设备电量监控，使用 Rust 编写，不依赖任何厂商原生驱动或工具。

## 特性

- 常驻系统托盘，托盘图标直接显示主设备电量数字（优先鼠标）
- 鼠标悬停显示电量摘要
- 左键 / 右键托盘图标打开设备列表：设备名、电量、充电状态、数据来源
- 设备列表菜单内含「USB 设备」「蓝牙设备」两个子菜单，列出当前插着的 USB 设备和全部已配对蓝牙设备
- 多设备同时展示，不再一次只能绑定一个设备
- 在线时每 15 秒轮询；没有在线电量设备时每 5 秒重试
- 设备休眠或离线时保留最后一次读数；最近读数持久化到 `%LOCALAPPDATA%\battery-tray\state.tsv`，重启程序后仍可显示

## 电量来源

1. **ATK / VXE 私有 HID 协议（COMPX / HECHI）**
   - 报文格式参考开源项目 [naseaoi/atktool](https://github.com/naseaoi/atktool) 的逆向结果
   - COMPX：Report ID `8` + 16 字节请求（带校验和）；响应中第 6 字节为电量，第 7 字节为充电标志
   - HECHI：Report ID `11` + 63 字节请求；响应中第 18 字节为电量，第 17 字节为充电标志
   - 已适配并验证：ATK 蜻蜓 A9 SE 星闪接收器（`VID_373B / PID_10C9`）

2. **Windows 蓝牙设备电量属性**
   - 读取 Windows 设备属性 `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2`
   - 与 Windows「设置 → 蓝牙和其他设备」显示的电量同源（蓝牙 GATT Battery Service / HFP）
   - 覆盖蓝牙键盘、鼠标、手柄、耳机、遥控器等；只列出当前已连接且 Windows 拿到电量的设备
   - 电量由设备固件上报，若设备自身电量计不准，读数也会不准

3. **标准 HID 电量 Usage**
   - 从 HID Value Caps 中查找 Battery Strength（`0x06:0x20`）或 Battery System Absolute State of Charge（`0x85:0x65`）
   - 从 Feature Report / Input Report 读取电量

4. **Android 设备（ADB）**
   - 自动在 `PATH`、`ANDROID_HOME`、`ANDROID_SDK_ROOT`、`%LOCALAPPDATA%\Android\Sdk\platform-tools` 查找 `adb.exe`
   - 执行 `adb devices -l` 和 `adb -s <serial> shell dumpsys battery`，读取 `level` / `scale` / `status`
   - 支持 USB 和无线 ADB 连接的安卓手机/平板，只读查询，无需安装额外驱动

## 设备清单

托盘菜单里有两个只读清单子菜单：

- **USB 设备**：通过 SetupAPI 枚举当前存在的 USB 设备，显示 BusReportedDeviceDesc / FriendlyName 与 `VID:PID`，过滤 root hub 与内置 Intel 蓝牙适配器
- **蓝牙设备**：列出所有已配对蓝牙设备及连接状态；Windows 有电量缓存的会同时显示百分比，未连接的显示「离线」

## 已知限制

- 系统里没有 `adb` 时不会显示 Android 设备；`dumpsys battery` 的 `status` 由设备固件/ROM 上报，个别设备状态位可能不标准。
- 蓝牙清单里的离线设备电量是 Windows 缓存的最后一次读数，可能过期。
- USB 清单只展示设备名和 VID:PID，不等于都有电量数据；没有电量来源的设备不会出现在顶部电量列表。
- 部分 2.4G 接收器（例如 AULA S99Pro 的 `1A2C:7FFF`）厂商通道只写、不提供电量查询，无法在 2.4G 模式下读取电量；这类键盘需要切到蓝牙模式并配对后，通过 Windows 蓝牙电量属性读取（仍取决于键盘固件是否准确）。
- 不同品牌的私有 2.4G 协议不通用，需要逐家适配；本项目只内置了上述几类来源。
- 蓝牙设备的电量来自 Windows 已缓存的设备属性，设备断开或休眠后可能保留旧值或消失。

## 构建

环境：Windows 10/11，Rust MSVC 工具链。

```powershell
cargo build --release
```

输出：`target\release\battery-tray.exe`

调试用一次性列出当前可读设备（debug 构建带控制台）：

```powershell
cargo run -- --once
```

输出示例：

```text
[鼠标] ATK 蜻蜓 A9 SE  100%  (ATK/VXE HID)
```

## 使用与安装

直接运行 `battery-tray.exe` 即可，程序会在系统托盘创建图标。

可选安装到用户目录并设置开机自启：

```powershell
New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Programs\battery-tray" | Out-Null
Copy-Item .\target\release\battery-tray.exe "$env:LOCALAPPDATA\Programs\battery-tray\battery-tray.exe" -Force
Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Battery Tray' `
  -Value "`"$env:LOCALAPPDATA\Programs\battery-tray\battery-tray.exe`""
```

Windows 11 默认会把新托盘图标放进折叠区。首次运行后可在
「设置 → 个性化 → 任务栏 → 其他系统托盘图标」中打开；也可以设置
`HKCU\Control Panel\NotifyIconSettings\<该 exe 对应项>\IsPromoted = 1` 后重启程序。

## 致谢

- [naseaoi/atktool](https://github.com/naseaoi/atktool)：ATK / VXE COMPX / HECHI 电量协议参考（ISC）
- [krisgfx9/Wireless-Device-Battery-Monitor](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor)：Windows 蓝牙设备电量属性与标准 HID 电量用法的参考实现（GPL-3.0，本项目未复制其代码）

## License

[MIT](LICENSE)
