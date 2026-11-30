/*
 * MicYou — Turns your Android device into a high-quality PC microphone.
 * Copyright (C) 2026 LanRhyme <https://github.com/MicYou-Dev/MicYou>
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version, with the MicYou Plugin Exception.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 */

//! Floating-window commands (fork 语音输入法适配版)。
//!
//! 悬浮窗创建与显隐都走免激活（WS_EX_NOACTIVATE），点击只收鼠标事件、
//! 不抢其它程序焦点；并附带一次性远程按键注入、唤醒包发送与 ui.json 偏好读写。

use micyou_core::config::{self, UiPrefs};
use micyou_core::server::lifecycle::ServerLifecyclePhase;
use micyou_core::server::service::StartRequest;
use micyou_core::server::{start_server, stop_server, ServerState};
use tauri::{AppHandle, Manager, Runtime, State};

pub const FLOATING_WINDOW_LABEL: &str = "floating-window";

/// 悬浮窗右键菜单被“窗口外点击”收起时发给前端的通知。
pub const FLOATING_MENU_DISMISS_EVENT: &str = "floating-menu-dismiss";

/// 菜单外部点击监视的代号令牌：同一时刻只保留一个监视线程，
/// 重复 start 或 stop 都会让旧线程在下一轮退出。
static MENU_WATCH_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 触摸落在悬浮窗内时由前端自增，用来取消“触摸点在外面”的收起动作。
static MENU_HOLD_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 触摸拖拽代号：start 自增，旧线程在下一轮退出；stop 也自增。
static DRAG_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 读取一条 HID 触摸报告的 X/Y（逻辑单位）。
#[cfg(target_os = "windows")]
unsafe fn read_touch_xy(
    lparam: isize,
    preparsed: &mut Vec<u8>,
    have_preparsed: &mut bool,
) -> Option<(i64, i64)> {
    use winapi::shared::hidpi::{HidP_GetUsageValue, HidP_Input, HIDP_STATUS_SUCCESS};
    use winapi::shared::minwindef::UINT;
    use winapi::um::winuser::{
        GetRawInputData, GetRawInputDeviceInfoW, RAWINPUT, RAWINPUTHEADER, RIDI_PREPARSEDDATA,
        RID_INPUT, RIM_TYPEHID,
    };

    let mut size: UINT = 0;
    GetRawInputData(
        lparam as _,
        RID_INPUT,
        std::ptr::null_mut(),
        &mut size,
        std::mem::size_of::<RAWINPUTHEADER>() as u32,
    );
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let got = GetRawInputData(
        lparam as _,
        RID_INPUT,
        buf.as_mut_ptr() as *mut _,
        &mut size,
        std::mem::size_of::<RAWINPUTHEADER>() as u32,
    );
    if got != size {
        return None;
    }
    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    if raw.header.dwType != RIM_TYPEHID {
        return None;
    }

    if !*have_preparsed {
        let mut psize: UINT = 0;
        GetRawInputDeviceInfoW(
            raw.header.hDevice,
            RIDI_PREPARSEDDATA,
            std::ptr::null_mut(),
            &mut psize,
        );
        if psize == 0 {
            return None;
        }
        preparsed.resize(psize as usize, 0);
        let mut out = psize;
        let r = GetRawInputDeviceInfoW(
            raw.header.hDevice,
            RIDI_PREPARSEDDATA,
            preparsed.as_mut_ptr() as *mut _,
            &mut out,
        );
        if r == u32::MAX {
            return None;
        }
        *have_preparsed = true;
    }

    let hid = &*raw.data.hid();
    let len = hid.dwSizeHid as usize;
    let report = std::slice::from_raw_parts(hid.bRawData.as_ptr(), len);
    let prep = preparsed.as_ptr() as *mut _;
    let mut vx: u32 = 0;
    let mut vy: u32 = 0;
    if HidP_GetUsageValue(
        HidP_Input,
        0x01,
        0,
        0x30,
        &mut vx,
        prep,
        report.as_ptr() as *mut i8,
        len as u32,
    ) != HIDP_STATUS_SUCCESS
    {
        return None;
    }
    if HidP_GetUsageValue(
        HidP_Input,
        0x01,
        0,
        0x31,
        &mut vy,
        prep,
        report.as_ptr() as *mut i8,
        len as u32,
    ) != HIDP_STATUS_SUCCESS
    {
        return None;
    }
    Some((vx as i64, vy as i64))
}

/// 逻辑单位 → 屏幕像素的比例（按显示器宽度与 HID 逻辑范围）。
#[cfg(target_os = "windows")]
unsafe fn touch_scale(
    hwnd: *mut winapi::shared::windef::HWND__,
    prep: &[u8],
) -> (f64, f64, bool) {
    use winapi::shared::hidpi::{HidP_GetValueCaps, HidP_Input, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS};
    use winapi::shared::minwindef::USHORT;
    use winapi::um::winuser::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    let mut lx = (0i64, 32767i64);
    let mut ly = (0i64, 32767i64);
    let mut caps: [HIDP_VALUE_CAPS; 64] = std::mem::zeroed();
    let mut len: USHORT = 64;
    if HidP_GetValueCaps(
        HidP_Input,
        caps.as_mut_ptr(),
        &mut len,
        prep.as_ptr() as *mut _,
    ) == HIDP_STATUS_SUCCESS
    {
        for c in caps.iter().take(len as usize) {
            if c.UsagePage != 0x01 || c.IsRange != 0 {
                continue;
            }
            let usage = c.u.NotRange().Usage;
            if usage == 0x30 {
                lx = (c.LogicalMin as i64, c.LogicalMax as i64);
            } else if usage == 0x31 {
                ly = (c.LogicalMin as i64, c.LogicalMax as i64);
            }
        }
    }

    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let (w, h) = if GetMonitorInfoW(mon, &mut info) != 0 {
        (
            (info.rcMonitor.right - info.rcMonitor.left) as f64,
            (info.rcMonitor.bottom - info.rcMonitor.top) as f64,
        )
    } else {
        (1920.0, 1080.0)
    };
    let rx = (lx.1 - lx.0 + 1).max(1) as f64;
    let ry = (ly.1 - ly.0 + 1).max(1) as f64;
    // 面板朝向和显示器朝向不一致时（横向设备映射到竖向屏幕），两者相差 90°，
    // 此时屏幕 X 来自设备 Y、屏幕 Y 来自设备 X，否则方向会整个错乱。
    let rotated = (rx > ry) != (w > h);
    let (kx, ky) = if rotated {
        (w / ry, h / rx)
    } else {
        (w / rx, h / ry)
    };
    log::info!(
        target: "floating",
        "touch scale: logical=({},{})-({},{}) monitor={}x{} rotated={} scale=({:.4},{:.4})",
        lx.0, lx.1, ly.0, ly.1, w, h, rotated, kx, ky
    );
    (kx, ky, rotated)
}

/// 触摸拖拽线程：监听 Raw Input 的触摸报告，按逻辑单位增量移动窗口。
#[cfg(target_os = "windows")]
unsafe fn touch_drag_loop(gen: u64, hwnd_raw: isize, anchor_x: f64, anchor_y: f64) {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use winapi::shared::windef::{HWND__, RECT};
    use winapi::um::winuser::{
        DestroyWindow, GetSystemMetrics, GetWindowRect, PeekMessageW, SetWindowPos, MSG, PM_REMOVE,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_INPUT,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };

    let (sink, ok) = create_touch_sink();
    if !ok {
        log::warn!(target: "floating", "touch drag: cannot create raw input sink");
        return;
    }
    let hwnd = hwnd_raw as *mut HWND__;
    let mut rect: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut rect) == 0 {
        DestroyWindow(sink);
        return;
    }
    let mut wx = rect.left;
    let mut wy = rect.top;
    let mut preparsed: Vec<u8> = Vec::new();
    let mut have_preparsed = false;
    let mut scale: Option<(f64, f64, bool)> = None;
    let mut last: Option<(f64, f64)> = None;
    let mut samples = 0u32;
    let started = Instant::now();
    let mut msg: MSG = std::mem::zeroed();

    loop {
        if DRAG_GEN.load(Ordering::SeqCst) != gen || started.elapsed() > Duration::from_secs(30) {
            break;
        }
        if PeekMessageW(&mut msg, sink, 0, 0, PM_REMOVE) == 0 {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        if msg.message != WM_INPUT {
            continue;
        }
        let Some((vx, vy)) = read_touch_xy(msg.lParam, &mut preparsed, &mut have_preparsed) else {
            continue;
        };
        if scale.is_none() {
            let sc = touch_scale(hwnd, &preparsed);
            scale = Some(sc);
            last = Some(if sc.2 {
                (vy as f64, -(vx as f64))
            } else {
                (vx as f64, vy as f64)
            });
            log::info!(
                target: "floating",
                "touch raw first value {vx},{vy} anchor {anchor_x:.1},{anchor_y:.1} rotated={}",
                sc.2
            );
            continue;
        }
        let (kx, ky, rotated) = scale.unwrap_or((1.0, 1.0, false));
        // 面板旋转 90°：设备 Y 是屏幕 X，设备 X 是屏幕 Y。
        let (ux, uy) = if rotated {
            (vy as f64, -(vx as f64))
        } else {
            (vx as f64, vy as f64)
        };
        if let Some((lx, ly)) = last {
            let dx = ((ux - lx) as f64 * kx).round() as i32;
            let dy = ((uy - ly) as f64 * ky).round() as i32;
            if samples < 12 {
                samples += 1;
                log::info!(
                    target: "floating",
                    "touch sample#{samples} raw=({vx},{vy}) u=({ux:.0},{uy:.0}) d=({dx},{dy}) win=({wx},{wy})"
                );
            }
            if dx != 0 || dy != 0 {
                wx += dx;
                wy += dy;
                // 不让窗口被拖出虚拟桌面（仍可跨显示器）。
                let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                let ww = rect.right - rect.left;
                let wh = rect.bottom - rect.top;
                wx = wx.clamp(vx, (vx + vw - ww).max(vx));
                wy = wy.clamp(vy, (vy + vh - wh).max(vy));
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    wx,
                    wy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        last = Some((ux, uy));
    }
    DestroyWindow(sink);
    log::info!(target: "floating", "touch drag thread end at {wx},{wy}");
}

/// 触摸拖拽开始：起一个 Raw Input 线程跟随触点。
#[tauri::command]
pub fn start_floating_drag(app: AppHandle, anchor_x: f64, anchor_y: f64) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::sync::atomic::Ordering;

        let win = app
            .get_webview_window(FLOATING_WINDOW_LABEL)
            .ok_or_else(|| "floating window not found".to_string())?;
        let hwnd = win.hwnd().map_err(|e| e.to_string())?;
        let raw = hwnd.0 as isize;
        let gen = DRAG_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::spawn(move || unsafe { touch_drag_loop(gen, raw, anchor_x, anchor_y) });
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, anchor_x, anchor_y);
        Ok(())
    }
}

/// 触摸拖拽结束；重复调用安全。
#[tauri::command]
pub fn stop_floating_drag() -> Result<(), String> {
    DRAG_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}
/// 泛型版：供托盘/浮窗菜单等泛型上下文调用（具体命令转调它，避免运行时类型统一）。
pub fn ensure_floating_window<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    if app.get_webview_window(FLOATING_WINDOW_LABEL).is_some() {
        return Ok(());
    }
    show_floating_window_built(app)
}

fn show_floating_window_built<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let win = tauri::WebviewWindowBuilder::new(
        app,
        FLOATING_WINDOW_LABEL,
        tauri::WebviewUrl::App("#/floating-window".into()),
    )
    .title("MicYouFloating")
    // 与图标同尺寸（SVG 52px + 四周各 2px 余量），避免透明边吞掉鼠标事件。
    .inner_size(56.0, 56.0)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .build()
    .map_err(|e| e.to_string())?;

    // tao 0.37 创建窗口时用的是 to_window_styles()，无边框窗口仍带 WS_CAPTION；
    // Windows 对带标题栏样式的窗口会把创建宽度撑到 SM_CXMINTRACK
    // （100% DPI 约 135px、150% DPI 约 202px），高度只受 SM_CYMINTRACK 限制，
    // 于是首次打开就变成"高度对、宽度大一圈"的横条。
    // 建窗后补一次 set_size 走 SetWindowPos，不受该最小宽度限制。
    let _ = win.set_size(tauri::LogicalSize::new(56.0, 56.0));
    if let Ok(size) = win.inner_size() {
        log::info!(
            target: "floating",
            "floating window created: inner={}x{} (scale {:.2})",
            size.width,
            size.height,
            win.scale_factor().unwrap_or(0.0)
        );
    }

    apply_noactivate();
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = win.hwnd() {
        // 标题定位可能竞态（窗口刚建），有句柄直接再断言一次样式。
        apply_noactivate_hwnd(hwnd);
    }
    Ok(())
}

/// 悬浮窗免激活（WS_EX_NOACTIVATE）：点击只收鼠标事件，不抢其他程序焦点。
/// 按键注入走 HID 层，本来就不依赖焦点。用标题定位窗口，避免猜 hwnd API。
/// 把悬浮窗拉回最近的显示器工作区，避免拖出屏幕后找不回来。
#[cfg(target_os = "windows")]
fn clamp_floating_into_work_area(hwnd: windows::Win32::Foundation::HWND) {
    use winapi::shared::windef::{HWND__, RECT};
    use winapi::um::winuser::{
        GetMonitorInfoW, GetWindowRect, MonitorFromWindow, SetWindowPos, MONITORINFO,
        MONITOR_DEFAULTTONEAREST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };

    let raw = hwnd.0 as *mut HWND__;
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(raw, &mut rect) == 0 {
            return;
        }
        let mon = MonitorFromWindow(raw, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) == 0 {
            return;
        }
        let wa = info.rcWork;
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let max_x = (wa.right - w).max(wa.left);
        let max_y = (wa.bottom - h).max(wa.top);
        let x = rect.left.clamp(wa.left, max_x);
        let y = rect.top.clamp(wa.top, max_y);
        if x != rect.left || y != rect.top {
            SetWindowPos(
                raw,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            log::info!(
                target: "floating",
                "floating clamped into work area: {},{} -> {},{}",
                rect.left, rect.top, x, y
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_noactivate() {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = "MicYouFloating\0".encode_utf16().collect();
    // windows 0.58 起 FindWindowW 返回 Result。
    let hwnd = match unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) } {
        Ok(h) => h,
        Err(e) => {
            log::warn!("floating noactivate: FindWindowW failed: {e}");
            return;
        }
    };
    apply_noactivate_hwnd(hwnd);
}

#[cfg(not(target_os = "windows"))]
fn apply_noactivate() {}

/// 给定 HWND 补 WS_EX_NOACTIVATE。与 tauri 内部的 windows 同版本（0.62），
/// HWND 类型互通，直接用 windows crate 的 API，不再走 winapi 裸指针。
#[cfg(target_os = "windows")]
fn apply_noactivate_hwnd(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
    };
    if hwnd.is_invalid() {
        log::warn!("floating noactivate: window not found");
        return;
    }
    let old = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let new = old | WS_EX_NOACTIVATE.0 as isize;
    if new != old {
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new) };
    }
    let verify = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    log::info!("floating noactivate: exstyle {old:#x} -> {verify:#x}");
}

/// 显示悬浮窗但不激活（SW_SHOWNOACTIVATE）：单击/双击动作、设置页重显都不抢焦点。
/// win.show() 走 SW_SHOW 会激活窗口，之前只在创建时设 NOACTIVATE，一 show 就丢。
fn show_floating_noactivate<R: Runtime>(win: &tauri::WebviewWindow<R>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        match win.hwnd() {
            Ok(hwnd) => {
                // 拖出屏幕后重新显示时先拉回工作区，否则用户再也找不到它。
                clamp_floating_into_work_area(hwnd);
                apply_noactivate_hwnd(hwnd);
                unsafe {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                // ShowWindow 可能改写扩展样式，显示后再断言一次。
                apply_noactivate_hwnd(hwnd);
                Ok(())
            }
            Err(e) => {
                log::warn!("floating show-noactivate: hwnd failed ({e}), fallback to show()");
                win.show().map_err(|e| e.to_string())
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        win.show().map_err(|e| e.to_string())
    }
}
/// 泛型版显隐切换（显示走免激活，避免单击/双击后重显抢焦点）。
pub fn toggle_floating_window_for<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window(FLOATING_WINDOW_LABEL) {
        let visible = win.is_visible().unwrap_or(false);
        if visible {
            win.hide().map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            show_floating_noactivate(&win)?;
            Ok(true)
        }
    } else {
        ensure_floating_window(app)?;
        Ok(true)
    }
}

#[tauri::command]
pub fn show_floating_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(FLOATING_WINDOW_LABEL) {
        show_floating_noactivate(&win)?;
        return Ok(());
    }
    show_floating_window_built(&app)
}

#[tauri::command]
pub fn hide_floating_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(FLOATING_WINDOW_LABEL) {
        let _ = win.hide();
    }
    Ok(())
}

#[tauri::command]
pub fn toggle_floating_window(app: AppHandle) -> Result<bool, String> {
    toggle_floating_window_for(&app)
}

#[tauri::command]
pub fn is_floating_window_visible(app: AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window(FLOATING_WINDOW_LABEL) {
        Ok(win.is_visible().unwrap_or(false))
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub fn move_floating_window_delta(app: AppHandle, delta_x: f64, delta_y: f64) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(FLOATING_WINDOW_LABEL) {
        if let Ok(pos) = win.outer_position() {
            let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
                pos.x + delta_x as i32,
                pos.y + delta_y as i32,
            )));
        }
    }
    Ok(())
}

/// 菜单监视期间用于接收触摸屏 Raw Input 的隐藏窗口。
///
/// 触摸被 Windows 提升成鼠标消息后 `GetAsyncKeyState` 读不到按键状态，
/// 所以另开一条路：Raw Input（usage page 0x0D = digitizer）配合
/// `RIDEV_INPUTSINK`，即使窗口没有焦点、不在触摸位置，也能收到 WM_INPUT。
#[cfg(target_os = "windows")]
unsafe fn create_touch_sink() -> (*mut winapi::shared::windef::HWND__, bool) {
    use winapi::um::libloaderapi::GetModuleHandleW;
    use winapi::um::winuser::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, RegisterRawInputDevices,
        RAWINPUTDEVICE, RIDEV_INPUTSINK, WNDCLASSW, WS_POPUP,
    };

    let class_name: Vec<u16> = "MicYouTouchSink\0".encode_utf16().collect();
    let hinstance = GetModuleHandleW(std::ptr::null());
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(DefWindowProcW),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    // 重复注册同一类名会失败，说明已经注册过，直接用即可。
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        class_name.as_ptr(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null_mut(),
    );
    if hwnd.is_null() {
        log::warn!(
            "touch sink: CreateWindowExW failed: {}",
            std::io::Error::last_os_error()
        );
        return (std::ptr::null_mut(), false);
    }

    // 0x04 = touch screen，0x02 = pen；不注册 0x05（触摸板），否则移动光标就会关菜单。
    let devices = [
        RAWINPUTDEVICE {
            usUsagePage: 0x0D,
            usUsage: 0x04,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
        RAWINPUTDEVICE {
            usUsagePage: 0x0D,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
    ];
    let ok = RegisterRawInputDevices(
        devices.as_ptr(),
        devices.len() as u32,
        std::mem::size_of::<RAWINPUTDEVICE>() as u32,
    );
    if ok == 0 {
        log::warn!(
            "touch sink: RegisterRawInputDevices failed: {}",
            std::io::Error::last_os_error()
        );
        DestroyWindow(hwnd);
        return (std::ptr::null_mut(), false);
    }
    (hwnd, true)
}

/// 开始监视右键菜单期间的外部点击。
///
/// 悬浮窗是 WS_EX_NOACTIVATE，永远拿不到焦点，因此没有 blur 可用。
/// 这里起一个后台线程同时盯两种输入：
/// - 鼠标按键（GetAsyncKeyState 轮询），点在窗口外才收起菜单；
/// - 触摸屏接触（Raw Input 的 WM_INPUT），触摸提升成鼠标后读不到按键状态，
///   所以只要菜单开着又碰到屏幕就收起（点在图标上时前端本来也会关）。
#[tauri::command]
pub fn start_floating_menu_watch(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};
        use tauri::Emitter;
        use winapi::shared::windef::{HWND__, POINT, RECT};
        use winapi::um::winuser::{
            GetAsyncKeyState, GetCursorPos, GetWindowRect, PeekMessageW, MSG, PM_REMOVE, VK_LBUTTON,
            VK_MBUTTON, VK_RBUTTON, WM_INPUT,
        };

        let win = app
            .get_webview_window(FLOATING_WINDOW_LABEL)
            .ok_or_else(|| "floating window not found".to_string())?;
        let hwnd = win.hwnd().map_err(|e| e.to_string())?;
        // 原始指针不是 Send，线程里只带 isize，进去再转回句柄。
        let hwnd_raw = hwnd.0 as isize;

        let gen = MENU_WATCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        let app_thread = app.clone();

        std::thread::spawn(move || {
            // 高字节：当前按住；低字节：上次查询后按下过（能捕捉极短点击）。
            let pressed = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16 & 0x8001) != 0 };
            let any_pressed = || pressed(VK_LBUTTON) || pressed(VK_RBUTTON) || pressed(VK_MBUTTON);

            // 触摸屏接触的旁路；建不出来就退回纯鼠标逻辑。
            let (touch_hwnd, touch_ready) = unsafe { create_touch_sink() };
            let started = Instant::now();

            // 先等打开菜单那一次按键完全抬起，避免把它误判成“点外面”。
            let mut clean = 0u8;
            let mut armed = false;
            // 待确认的触摸收起（时间戳 + 当时的 hold 代号）。
            let mut pending_touch: Option<(Instant, u64)> = None;
            let mut suppress_until: Option<Instant> = None;
            loop {
                if MENU_WATCH_GEN.load(Ordering::SeqCst) != gen {
                    break;
                }
                match app_thread.get_webview_window(FLOATING_WINDOW_LABEL) {
                    Some(w) if w.is_visible().unwrap_or(true) => {}
                    Some(_) => {
                        // 菜单开着时窗口被隐藏：让前端复位，避免再显示时卡在放大状态。
                        let _ = app_thread.emit_to(
                            FLOATING_WINDOW_LABEL,
                            FLOATING_MENU_DISMISS_EVENT,
                            (),
                        );
                        break;
                    }
                    None => break,
                }

                // 触摸：WM_INPUT 只代表“有接触”，不解析坐标。
                if touch_ready {
                    let mut msg: MSG = unsafe { std::mem::zeroed() };
                    let mut touched = false;
                    while unsafe { PeekMessageW(&mut msg, touch_hwnd, 0, 0, PM_REMOVE) } != 0 {
                        if msg.message == WM_INPUT {
                            touched = true;
                        }
                    }
                    // 长按打开菜单时手指可能还停在图标上；等它抬起来再布防，
                    // 否则手指轻微移动就会被判成“点了别处”。代价是 0.7s 内的触摸不生效。
                    let suppressed = suppress_until
                        .map(|until| until > Instant::now())
                        .unwrap_or(false);
                    if touched
                        && !suppressed
                        && started.elapsed() > Duration::from_millis(700)
                        && pending_touch.is_none()
                    {
                        pending_touch = Some((Instant::now(), MENU_HOLD_GEN.load(Ordering::SeqCst)));
                    }
                }

                if let Some((at, hold_at)) = pending_touch {
                    if at.elapsed() > Duration::from_millis(150) {
                        if MENU_HOLD_GEN.load(Ordering::SeqCst) == hold_at {
                            log::info!(target: "floating", "menu dismiss: touch input");
                            let _ = app_thread.emit_to(
                                FLOATING_WINDOW_LABEL,
                                FLOATING_MENU_DISMISS_EVENT,
                                (),
                            );
                            break;
                        }
                        // 触摸落在窗口内，前端已认领，不算“点外面”。
                        pending_touch = None;
                        suppress_until = Some(Instant::now() + Duration::from_millis(800));
                    }
                }

                let hit = any_pressed();
                if !armed {
                    if hit {
                        clean = 0;
                    } else {
                        clean += 1;
                        armed = clean >= 2;
                    }
                } else if hit {
                    let mut pt: POINT = unsafe { std::mem::zeroed() };
                    let mut rect: RECT = unsafe { std::mem::zeroed() };
                    let outside = unsafe {
                        GetCursorPos(&mut pt) == 0
                            || GetWindowRect(hwnd_raw as *mut HWND__, &mut rect) == 0
                            || pt.x < rect.left
                            || pt.x >= rect.right
                            || pt.y < rect.top
                            || pt.y >= rect.bottom
                    };
                    if outside {
                        log::info!(target: "floating", "menu dismiss: click outside window");
                        let _ = app_thread.emit_to(
                            FLOATING_WINDOW_LABEL,
                            FLOATING_MENU_DISMISS_EVENT,
                            (),
                        );
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(30));
            }

            if touch_ready && !touch_hwnd.is_null() {
                unsafe { winapi::um::winuser::DestroyWindow(touch_hwnd) };
            }
        });
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        // 非 Windows 平台暂无全局点击监听，保持原行为（点窗口内关闭）。
        let _ = app;
        Ok(())
    }
}

/// 停止外部点击监视（菜单收起时调用）；重复调用安全。
#[tauri::command]
pub fn stop_floating_menu_watch() -> Result<(), String> {
    MENU_WATCH_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// 触摸落在悬浮窗内（含菜单项）时调用，取消“点在外面”的待定收起。
#[tauri::command]
pub fn hold_floating_menu() -> Result<(), String> {
    MENU_HOLD_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub fn import_winuhid_dll(path: String) -> Result<bool, String> {
    crate::remote_key::import_dll(&path)
}

/// 悬浮窗独立启停：不依赖主窗口，按 server.json 上次配置启停。
/// 注意：USB 模式的 adb 端口转发仍由主窗口流程负责，此处只起服务。
#[tauri::command]
pub async fn toggle_streaming(state: State<'_, ServerState>) -> Result<String, String> {
    let running = {
        let lifecycle = state.lifecycle.lock().await;
        matches!(lifecycle.phase(), ServerLifecyclePhase::Running)
    };
    if running {
        stop_server(&state).await
    } else {
        let result = start_with_saved_prefs(&state).await;
        // 显式启动顺带唤醒手机（尽力而为，不影响启动结果）。
        if result.is_ok() {
            crate::wake::send_wake_to_last();
        }
        result
    }
}

/// 按 server.json 存档配置起服务（唤醒监听与悬浮开关共用）。
pub async fn start_with_saved_prefs(state: &ServerState) -> Result<String, String> {
    let request = StartRequest::resolve(None, None::<&str>, None, None)?;
    start_server(state, request).await
}

/// 向手机发唤醒包（GUI 显式启动成功后调用；悬浮走后端已内置）。
#[tauri::command]
pub fn send_wake() -> Result<String, String> {
    let n = crate::wake::send_wake_to_last();
    if n == 0 {
        Err("wake send failed".into())
    } else {
        Ok(format!("wake sent to {n} target(s)"))
    }
}

/// 悬浮窗发送键：按配置点一次自定义和弦。key 为逗号分隔十进制 VK（如 "165,32"），
/// 兼容旧值 ralt | ralt_space | enter；缺省右Alt+空格。无驱动返回 Err。
#[tauri::command]
pub fn send_remote_key_once(key: Option<String>) -> Result<(), String> {
    let vks: Vec<u16> = match key.as_deref() {
        Some("ralt") => vec![0xA5],
        Some("enter") => vec![0x0D],
        Some("ralt_space") | None => vec![0xA5, 0x20],
        Some(custom) => custom
            .split(',')
            .filter_map(|s| s.trim().parse::<u16>().ok())
            .filter(|vk| *vk <= 0xFF)
            .take(8)
            .collect(),
    };
    if vks.is_empty() {
        return Err("empty chord".into());
    }
    crate::remote_key::tap_vks(&vks)
}

/// 悬浮窗取证日志：前端交互事件直写应用日志（设置页可导出）。
#[tauri::command]
pub fn log_floating(msg: String) -> Result<(), String> {
    log::info!(target: "floating", "{msg}");
    Ok(())
}

/// 悬浮窗设置读取（设置页 + 悬浮窗启动）。
/// 老 ui.json 只有共用 floatingSend 时，click/dblclick 独立键从它迁移。
#[tauri::command]
pub fn get_floating_prefs() -> UiPrefs {
    let mut prefs = config::load_ui_prefs();
    // 兼容旧三段别名：先把 legacy 归一化，再给空的新字段迁移。
    let legacy_norm = normalize_chord(&prefs.floating_send);
    if prefs.floating_send_click.is_empty() || prefs.floating_send_dblclick.is_empty() {
        if prefs.floating_send_click.is_empty() {
            prefs.floating_send_click = legacy_norm.clone();
        }
        if prefs.floating_send_dblclick.is_empty() {
            prefs.floating_send_dblclick = legacy_norm.clone();
        }
    } else if prefs.floating_send_click == "165,32"
        && prefs.floating_send_dblclick == "165,32"
        && legacy_norm != "165,32"
    {
        // 老文件只有共用键被用户改过（如改成回车/右Alt），新字段还是默认值：整体迁移。
        prefs.floating_send_click = legacy_norm.clone();
        prefs.floating_send_dblclick = legacy_norm.clone();
    }
    prefs.floating_send = legacy_norm;
    prefs
}

/// 和弦归一化：兼容旧值 ralt | ralt_space | enter，其余按逗号分隔十进制 VK 解析。
fn normalize_chord(send: &str) -> String {
    match send {
        "ralt" => "165".to_string(),
        "ralt_space" => "165,32".to_string(),
        "enter" => "13".to_string(),
        custom => {
            let vks: Vec<String> = custom
                .split(',')
                .filter_map(|s| s.trim().parse::<u16>().ok())
                .filter(|vk| *vk <= 0xFF)
                .take(8)
                .map(|vk| vk.to_string())
                .collect();
            if vks.is_empty() {
                "165,32".to_string()
            } else {
                vks.join(",")
            }
        }
    }
}

/// 悬浮窗设置保存（action 取值 send | show | toggle | nothing，
/// send 键取值 ralt | ralt_space | enter 或逗号分隔 VK，非法回退默认）。
/// 单击/双击发送键独立：send_click / send_dblclick 优先，老客户端只传 send 时双键共用它。
#[tauri::command]
pub fn set_floating_prefs(
    visible: bool,
    click: String,
    dblclick: String,
    send: Option<String>,
    send_click: Option<String>,
    send_dblclick: Option<String>,
    idle_opacity: Option<f64>,
) -> Result<(), String> {
    fn norm(v: &str, fallback: &str) -> String {
        match v {
            "send" | "show" | "toggle" | "nothing" => v.to_string(),
            _ => fallback.to_string(),
        }
    }
    let legacy = send.as_deref().unwrap_or("165,32");
    let click_raw = send_click.as_deref().unwrap_or(legacy);
    let dblclick_raw = send_dblclick.as_deref().unwrap_or(legacy);
    let click_norm = normalize_chord(click_raw);
    let dblclick_norm = normalize_chord(dblclick_raw);
    let mut prefs = config::load_ui_prefs();
    prefs.floating_visible = visible;
    prefs.floating_click = norm(&click, "send");
    prefs.floating_dblclick = norm(&dblclick, "toggle");
    prefs.floating_send = click_norm.clone();
    prefs.floating_send_click = click_norm;
    prefs.floating_send_dblclick = dblclick_norm;
    if let Some(v) = idle_opacity {
        // 太透明会点不中，钳到 10%..100%。
        prefs.floating_idle_opacity = v.clamp(0.1, 1.0) as f32;
    }
    config::save_ui_prefs(&prefs)
}
