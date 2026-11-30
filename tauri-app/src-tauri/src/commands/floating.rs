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

/// 触摸拖拽状态：由 WndProc 的 WM_TOUCH 处理，按触点位移移动窗口。
#[cfg(target_os = "windows")]
struct TouchDrag {
    last: Option<(i32, i32)>,
    win: (i32, i32),
}

#[cfg(target_os = "windows")]
static TOUCH_DRAG: std::sync::Mutex<Option<TouchDrag>> = std::sync::Mutex::new(None);

/// 链上原先的窗口过程（通常是 WebView2 的）；0 表示还没装过。
#[cfg(target_os = "windows")]
static ORIGINAL_WNDPROC: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);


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
        // 触摸拖动靠 WM_TOUCH 子类直接移动窗口，建窗后就挂上。
        install_touch_subclass(hwnd.0 as *mut winapi::shared::windef::HWND__);
        // 标题定位可能竞态（窗口刚建），有句柄直接再断言一次样式。
        apply_noactivate_hwnd(hwnd);
    }
    Ok(())
}

/// 悬浮窗免激活（WS_EX_NOACTIVATE）：点击只收鼠标事件，不抢其他程序焦点。
/// 按键注入走 HID 层，本来就不依赖焦点。用标题定位窗口，避免猜 hwnd API。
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
            // 前端认领过这次触摸后，短时间内不再把后续接触当成“点外面”
            // （手指按在菜单项上时的轻微移动也会产生 WM_INPUT）。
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
                // 不能立刻收起：点在菜单项上也会产生接触，而前端要先拿到这次
                // pointerdown 才能决定是不是“点在外面”。所以延迟 150ms 确认，
                // 期间前端只要调用 hold_floating_menu 就取消。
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

/// 悬浮窗的窗口过程子类：拦截 WM_TOUCH，把触点位移直接转成窗口移动。
///
/// tao 建窗时调用了 `RegisterTouchWindow`，触摸以 WM_TOUCH 送达。触点坐标用
/// `GetTouchInputInfo` 取（单位 1/100 像素），再 `ClientToScreen` 换成绝对坐标：
/// 既不依赖 DOM 的 screenX（触摸下报的是窗口内坐标），也不依赖鼠标光标
/// （实测本机触摸不会移动光标）。
#[cfg(target_os = "windows")]
unsafe extern "system" fn floating_wndproc(
    hwnd: winapi::shared::windef::HWND,
    msg: winapi::shared::minwindef::UINT,
    wparam: winapi::shared::minwindef::WPARAM,
    lparam: winapi::shared::minwindef::LPARAM,
) -> winapi::shared::minwindef::LRESULT {
    use std::sync::atomic::Ordering;
    use winapi::um::winuser::{
        CallWindowProcW, DefWindowProcW, MA_NOACTIVATE, WM_MOUSEACTIVATE,
        WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERUPDATE, WM_POINTERUP, WM_TOUCH,
    };

    // 同一条消息重入说明调用链绕回来了（WebView2 又子类化过一次）：
    // 直接走默认处理断开环。按消息号判断，正常嵌套的其它消息不受影响。
    thread_local! {
        static CURRENT_MSG: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    let reentrant = CURRENT_MSG.with(|c| c.get() == msg);
    if reentrant {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let saved = CURRENT_MSG.with(|c| c.replace(msg));

    // fork 的核心特性：点悬浮窗只发按键，绝不抢焦点。
    if msg == WM_MOUSEACTIVATE || msg == 0x024B {
        CURRENT_MSG.with(|c| c.set(saved));
        // WM_MOUSEACTIVATE → MA_NOACTIVATE(3)；WM_POINTERACTIVATE → PA_NOACTIVATE(3)
        return MA_NOACTIVATE as winapi::shared::minwindef::LRESULT;
    }

    if msg == WM_TOUCH {
        handle_touch_message(hwnd, wparam, lparam);
    } else if msg == WM_POINTERDOWN
        || msg == WM_POINTERUPDATE
        || msg == WM_POINTERUP
        || msg == WM_POINTERCAPTURECHANGED
    {
        handle_pointer_message(hwnd, msg, wparam);
    }

    let old = ORIGINAL_WNDPROC.load(Ordering::SeqCst);
    let result = if old == 0 {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    } else {
        let prev: winapi::um::winuser::WNDPROC = std::mem::transmute(old);
        CallWindowProcW(prev, hwnd, msg, wparam, lparam)
    };
    CURRENT_MSG.with(|c| c.set(saved));
    result
}

/// 把 WM_TOUCH 的触点位移应用到窗口位置。
#[cfg(target_os = "windows")]
unsafe fn handle_touch_message(
    hwnd: winapi::shared::windef::HWND,
    wparam: winapi::shared::minwindef::WPARAM,
    lparam: winapi::shared::minwindef::LPARAM,
) {
    use winapi::shared::windef::POINT;
    use winapi::um::winuser::{ClientToScreen, GetTouchInputInfo, TOUCHEVENTF_UP, TOUCHINPUT};

    let count = (wparam & 0xffff) as usize;
    if count == 0 {
        return;
    }
    let mut inputs: [TOUCHINPUT; 10] = std::mem::zeroed();
    let n = count.min(inputs.len());
    if GetTouchInputInfo(
        lparam as *mut winapi::um::winuser::HTOUCHINPUT__,
        n as u32,
        inputs.as_mut_ptr(),
        std::mem::size_of::<TOUCHINPUT>() as i32,
    ) == 0
    {
        return;
    }

    let mut guard = TOUCH_DRAG.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        log::info!(target: "floating", "WM_TOUCH arrived (no drag)");
        return;
    }

    // 只跟第一根手指；TOUCHINPUT 的坐标单位是 1/100 像素。
    let ti = inputs[0];
    let mut pt = POINT {
        x: ti.x / 100,
        y: ti.y / 100,
    };
    if ClientToScreen(hwnd, &mut pt) == 0 {
        return;
    }
    if ti.dwFlags & TOUCHEVENTF_UP != 0 {
        *guard = None;
        return;
    }
    drop(guard);

    apply_drag_point(hwnd, pt, "touch");
}

/// 把一次触点位置应用到窗口（WM_TOUCH 与 WM_POINTER 共用）。
#[cfg(target_os = "windows")]
unsafe fn apply_drag_point(
    hwnd: winapi::shared::windef::HWND,
    pt: winapi::shared::windef::POINT,
    kind: &str,
) {
    use winapi::um::winuser::{SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER};

    let mut guard = TOUCH_DRAG.lock().unwrap_or_else(|p| p.into_inner());
    let drag = match guard.as_mut() {
        Some(d) => d,
        None => return,
    };
    match drag.last {
        None => {
            drag.last = Some((pt.x, pt.y));
            log::info!(
                target: "floating",
                "{kind} drag start at {},{} window {}",
                pt.x, pt.y, drag.win.0
            );
        }
        Some((lx, ly)) => {
            let (dx, dy) = (pt.x - lx, pt.y - ly);
            if dx != 0 || dy != 0 {
                drag.win.0 += dx;
                drag.win.1 += dy;
                drag.last = Some((pt.x, pt.y));
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    drag.win.0,
                    drag.win.1,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

/// WM_POINTER*：触摸/笔的现代路径，坐标已经是屏幕像素。
///
/// WebView2 用无子窗口的合成模式，触摸既不出现在 WM_TOUCH 里，
/// 也没有子窗口可接，实际是通过 WM_POINTER 送到顶层窗口的。
#[cfg(target_os = "windows")]
unsafe fn handle_pointer_message(
    hwnd: winapi::shared::windef::HWND,
    msg: winapi::shared::minwindef::UINT,
    wparam: winapi::shared::minwindef::WPARAM,
) {
    use winapi::shared::windef::POINT;
    use winapi::um::winuser::{
        GetPointerInfo, POINTER_INFO, WM_POINTERCAPTURECHANGED, WM_POINTERUP,
    };

    let id = (wparam & 0xffff) as u32;
    if id == 0 {
        return;
    }
    if msg == WM_POINTERUP || msg == WM_POINTERCAPTURECHANGED {
        let mut guard = TOUCH_DRAG.lock().unwrap_or_else(|p| p.into_inner());
        *guard = None;
        return;
    }
    let mut info: POINTER_INFO = std::mem::zeroed();
    if GetPointerInfo(id, &mut info) == 0 {
        return;
    }
    let pt = POINT {
        x: info.ptPixelLocation.x,
        y: info.ptPixelLocation.y,
    };
    let dragging = TOUCH_DRAG
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_some();
    if !dragging {
        if msg == winapi::um::winuser::WM_POINTERDOWN {
            log::info!(
                target: "floating",
                "WM_POINTERDOWN type={} at {},{} (no drag)",
                info.pointerType, pt.x, pt.y
            );
        }
        return;
    }
    apply_drag_point(hwnd, pt, "pointer");
}

/// 把我们的窗口过程装到链首（WebView2 也在链上时会排在它前面）。
#[cfg(target_os = "windows")]
fn install_touch_subclass(hwnd: *mut winapi::shared::windef::HWND__) {
    use std::sync::atomic::Ordering;
    use winapi::um::winuser::{GetWindowLongPtrW, SetWindowLongPtrW, GWLP_WNDPROC};

    let ours = floating_wndproc as *const () as isize;
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
        if current == ours {
            return;
        }
        let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours);
        if old != 0 {
            ORIGINAL_WNDPROC.store(old, Ordering::SeqCst);
            log::info!(target: "floating", "wndproc installed above {old:#x}");
        } else {
            log::warn!(
                target: "floating",
                "wndproc install failed: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

/// 触摸拖拽开始：在主线程装好子类并记录窗口原点。
#[tauri::command]
pub fn start_floating_drag(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use winapi::shared::windef::RECT;
        use winapi::um::winuser::GetWindowRect;

        let win = app
            .get_webview_window(FLOATING_WINDOW_LABEL)
            .ok_or_else(|| "floating window not found".to_string())?;
        let hwnd = win.hwnd().map_err(|e| e.to_string())?;
        let raw = hwnd.0 as isize;

        // SetWindowSubclass 只能在窗口所属线程调用；拖动开始时再装一次，
        // 确保排在 WebView2 之后接管窗口过程，消息先到我们这里。
        app.run_on_main_thread(move || unsafe {
            let h = raw as winapi::shared::windef::HWND;
            install_touch_subclass(h);
            let mut rect: RECT = std::mem::zeroed();
            if GetWindowRect(h, &mut rect) != 0 {
                let mut state = TOUCH_DRAG.lock().unwrap_or_else(|p| p.into_inner());
                *state = Some(TouchDrag {
                    last: None,
                    win: (rect.left, rect.top),
                });
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Ok(())
    }
}

/// 触摸拖拽结束；重复调用安全。
#[tauri::command]
pub fn stop_floating_drag() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut state = TOUCH_DRAG.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(drag) = state.take() {
            log::info!(target: "floating", "touch drag end at {},{}", drag.win.0, drag.win.1);
        }
    }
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
