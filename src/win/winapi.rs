//! Win32 API 封装
//!
//! 对应 Python `ui/overlay.py` 中的 `WinApi` 类。
//!
//! 所有函数均为纯 Win32 调用，不依赖任何 GUI 框架。

#![expect(
    dead_code,
    reason = "Win32 工具集包含当前未被调用的辅助函数，保留给后续功能使用"
)]

use std::ffi::OsStr;
use std::{env, iter};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    RedrawWindow, UpdateWindow, RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowExW, FindWindowW, GetClassNameW, GetClientRect, GetSystemMetrics,
    GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic,
    IsWindowVisible, PostMessageW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongW, SetWindowPos, GWL_EXSTYLE, GW_HWNDPREV, HWND_TOP, LWA_ALPHA,
    SET_WINDOW_POS_FLAGS, SM_CXSCREEN, SM_CYSCREEN, SWP_ASYNCWINDOWPOS, SWP_DEFERERASE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, WS_EX_LAYERED,
};

use lol_lcu_core::app::ports::{WindowPort, WindowRect};

/// Win32 实现的窗口控制端口。
pub struct WinWindowPort;

impl WindowPort for WinWindowPort {
    fn lcu_window_rect(&self) -> Option<WindowRect> {
        let hwnd = find_lcu_window()?;
        let rect = get_window_rect(hwnd)?;
        Some(WindowRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }

    fn fix_lcu_window(&self, zoom_scale: f64, forced: bool) {
        if let Some(hwnd) = find_lcu_window() {
            let _ = fix_lcu_window_by_zoom(hwnd, zoom_scale, forced);
        }
    }
}

// ── 工具函数 ──────────────────────────────────────────────────────

pub(crate) fn to_wide(text: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    OsStr::new(text)
        .encode_wide()
        .chain(iter::once(0))
        .collect()
}

/// 获取窗口标题（UTF-16 → String）。
fn get_window_title(hwnd: HWND) -> String {
    // SAFETY: hwnd 来自调用方，读取窗口标题不会解引用 Rust 指针。
    unsafe {
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return String::new();
        }
        let mut buffer: Vec<u16> = vec![0u16; (length + 1) as usize];
        GetWindowTextW(hwnd, &mut buffer);
        String::from_utf16_lossy(&buffer[..length as usize])
            .trim()
            .to_owned()
    }
}

fn is_window_visible(hwnd: HWND) -> bool {
    // SAFETY: 查询窗口可见性，不涉及指针。
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

// ── 公开 API ──────────────────────────────────────────────────────

/// 查找 League of Legends 客户端窗口句柄。
/// 一比一复刻自 fix-lcu-window 逻辑，但增加了可见性过滤以提升在复杂环境下的稳定性。
pub fn find_lcu_window() -> Option<HWND> {
    // SAFETY: 只枚举系统窗口，class/title 缓冲区在调用期间有效。
    unsafe {
        let class = to_wide("RCLIENT");
        let title = to_wide("League of Legends");

        // 尝试查找所有 RCLIENT 窗口，直到找到可见的那一个
        let mut current_hwnd = HWND::default();
        loop {
            current_hwnd = match FindWindowExW(
                HWND::default(),
                current_hwnd,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
            ) {
                Ok(handle) if !handle.is_invalid() => handle,
                _ => break,
            };

            if IsWindowVisible(current_hwnd).as_bool() {
                return Some(current_hwnd);
            }
        }
    }
    None
}

/// 获取窗口矩形（屏幕坐标）。
pub fn get_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: rect 是有效栈缓冲，hwnd 由调用方提供。
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            Some(rect)
        } else {
            None
        }
    }
}

/// 获取客户区矩形（窗口内坐标，左上角始终为 0,0）。
pub fn get_client_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: rect 是有效栈缓冲，hwnd 由调用方提供。
    unsafe {
        if GetClientRect(hwnd, &mut rect).is_ok() {
            Some(rect)
        } else {
            None
        }
    }
}

/// 判断窗口是否最小化。
pub fn is_minimized(hwnd: HWND) -> bool {
    // SAFETY: 查询窗口状态，不涉及指针。
    unsafe { IsIconic(hwnd).as_bool() }
}

/// 重绘顶层窗口（含 `FrameChanged`）。
///
/// 对应 Python `WinApi.redraw_top_level_window()`。
pub fn redraw_top_level_window(hwnd: HWND) -> bool {
    let rect = match get_window_rect(hwnd) {
        Some(rect) => rect,
        None => return false,
    };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return false;
    }
    // SAFETY: hwnd 来自调用方，置位/重绘只作用于该窗口及其子窗口。
    unsafe {
        let set_ok = SetWindowPos(
            hwnd,
            HWND::default(),
            rect.left,
            rect.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
        let redraw_ok = RedrawWindow(
            hwnd,
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN | RDW_FRAME,
        );
        let _ = UpdateWindow(hwnd);
        set_ok.is_ok() && redraw_ok.as_bool()
    }
}

/// 重绘窗口（NOMOVE|NOSIZE|FrameChanged）。
///
/// 对应 Python `WinApi.redraw_window()`。
pub fn redraw_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: hwnd 已校验有效，置位/重绘只作用于该窗口。
    unsafe {
        let set_ok = SetWindowPos(
            hwnd,
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let redraw_ok = RedrawWindow(
            hwnd,
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN | RDW_FRAME,
        );
        let _ = UpdateWindow(hwnd);
        set_ok.is_ok() && redraw_ok.as_bool()
    }
}

/// 自动重绘 LCU 窗口（主窗口 + `CefBrowserWindow`）。
pub fn auto_redraw_lcu_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() || is_minimized(hwnd) {
        return false;
    }
    let parent_ok = redraw_top_level_window(hwnd);
    match find_child_window_recursive(hwnd, "CefBrowserWindow") {
        Some(cef) => {
            let child_ok = redraw_window(cef);
            parent_ok && child_ok
        }
        None => parent_ok,
    }
}

/// 获取主屏幕分辨率。
pub fn get_primary_screen_size() -> (i32, i32) {
    // SAFETY: 只读取系统度量值。
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        (width, height)
    }
}

/// 向窗口发送模拟 DPI 变化消息，触发 LCU 重新计算布局。
///
/// 对应 Python `WinApi.patch_dpi_changed_message()`。
pub fn patch_dpi_changed_message(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: rect 在 SendMessageW 调用期间存活，消息处理方只读取其地址。
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return;
        }
        let wparam = WPARAM(((dpi << 16) | dpi) as usize);
        // l_param 传一个合法的 RECT 指针（内容不重要）
        let rect = RECT::default();
        let lparam = LPARAM(&rect as *const RECT as isize);
        const WM_DPICHANGED: u32 = 0x02e0;
        let _ = SendMessageW(hwnd, WM_DPICHANGED, wparam, lparam);
    }
}

/// `SetWindowPos` 封装。
pub fn set_window_pos(
    hwnd: HWND,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    flags: SET_WINDOW_POS_FLAGS,
) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: hwnd 已校验有效，参数由调用方给出。
    unsafe { SetWindowPos(hwnd, HWND::default(), x, y, width, height, flags).is_ok() }
}

/// 将 overlay 窗口放置在 LCU 窗口正上方（Z 序）。
///
/// 对应 Python `WinApi.place_window_above_target()`。
pub fn place_window_above_target(hwnd: HWND, target_hwnd: HWND, rect: &RECT) -> bool {
    if hwnd.is_invalid() || target_hwnd.is_invalid() {
        return false;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;

    // SAFETY: 两个句柄均已校验有效，Z 序调整只作用于这两个窗口。
    unsafe {
        let above_hwnd = GetWindow(target_hwnd, GW_HWNDPREV);
        let above_hwnd = match above_hwnd {
            Ok(handle) if !handle.is_invalid() => handle,
            _ => HWND::default(), // 0
        };

        let (insert_after, flags) = if above_hwnd.is_invalid() {
            // 目标已在顶部
            (
                HWND_TOP,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING | SWP_SHOWWINDOW,
            )
        } else if above_hwnd == hwnd {
            // overlay 本身已在目标上方，只同步几何
            (
                HWND::default(),
                SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | SWP_NOSENDCHANGING
                    | SWP_NOZORDER
                    | SWP_SHOWWINDOW,
            )
        } else {
            (
                above_hwnd,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING | SWP_SHOWWINDOW,
            )
        };

        SetWindowPos(
            hwnd,
            insert_after,
            rect.left,
            rect.top,
            width,
            height,
            flags,
        )
        .is_ok()
    }
}

/// 通过窗口标题查找并设置窗口整体透明度（30–100%）。
/// 返回是否成功找到窗口并设置。
pub fn set_window_opacity_by_title(title: &str, percent: u8) -> bool {
    // SAFETY: title 缓冲区在调用期间有效，只用于查找窗口。
    unsafe {
        let title_wide = to_wide(title);
        let hwnd = match FindWindowW(PCWSTR::null(), PCWSTR(title_wide.as_ptr())) {
            Ok(handle) if !handle.is_invalid() => handle,
            _ => return false,
        };
        set_window_opacity(hwnd, percent)
    }
}

/// 设置指定窗口的透明度（30–100%）。
pub fn set_window_opacity(hwnd: HWND, percent: u8) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: hwnd 已校验有效，只修改该窗口的样式与透明度。
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as i32) == 0 {
            // 部分窗口可能不支持分层样式，失败时继续尝试设置透明度。
        }
        let alpha = (percent.clamp(30, 100) as f32 / 100.0 * 255.0) as u8;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA).is_ok()
    }
}

/// 在 LCU 窗口客户区内按比例坐标发送鼠标点击消息。
///
/// 对应 Python `WinApi.click_client_relative()`。
pub fn click_client_relative(hwnd: HWND, x_ratio: f64, y_ratio: f64) -> bool {
    if hwnd.is_invalid() || is_minimized(hwnd) {
        return false;
    }

    let target = find_child_window_recursive(hwnd, "CefBrowserWindow").unwrap_or(hwnd);
    let client = match get_client_rect(target) {
        Some(rect) => rect,
        None => return false,
    };
    let client_width = client.right - client.left;
    let client_height = client.bottom - client.top;
    if client_width <= 0 || client_height <= 0 {
        return false;
    }

    let x = (client_width as f64 * x_ratio.clamp(0.0, 1.0)) as i32;
    let y = (client_height as f64 * y_ratio.clamp(0.0, 1.0)) as i32;
    let lparam = LPARAM(((y as u32 as u64) << 16 | (x as u32 as u64)) as isize);

    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const MK_LBUTTON: usize = 0x0001;

    // SAFETY: target 是有效窗口句柄，PostMessageW 只投递消息。
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let move_ok = PostMessageW(target, WM_MOUSEMOVE, WPARAM(0), lparam);
        let down_ok = PostMessageW(target, WM_LBUTTONDOWN, WPARAM(MK_LBUTTON), lparam);
        let up_ok = PostMessageW(target, WM_LBUTTONUP, WPARAM(0), lparam);
        move_ok.is_ok() && down_ok.is_ok() && up_ok.is_ok()
    }
}

/// 点击游戏结束后的"继续"按钮。
///
/// 对应 Python `WinApi.click_postgame_continue()`。
pub fn click_postgame_continue(hwnd: Option<HWND>) -> bool {
    let target = match hwnd {
        Some(handle) => handle,
        None => match find_lcu_window() {
            Some(handle) => handle,
            None => return false,
        },
    };

    let x_ratio: f64 = env::var("POSTGAME_CONTINUE_X_RATIO")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.5);
    let y_ratio: f64 = env::var("POSTGAME_CONTINUE_Y_RATIO")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.935);

    click_client_relative(target, x_ratio, y_ratio)
}

// [AI PROMPT / CRITICAL]: 以下窗口修复逻辑必须严格 1:1 复刻自 https://github.com/LeagueTavern/fix-lcu-window
// 严禁修改比例判定算法 (0.5625)、基准分辨率 (1280x720) 或检测逻辑。
// 任何“优化”都可能导致在特定缩放或 DPI 下出现误触发循环。

/// 判断窗口比例是否需要修复（偏离 16:9 比例）。
/// 完全复刻自 fix-lcu-window: `(Rect.Bottom - Rect.Top) / (double)(Rect.Right - Rect.Left) != 0.5625`。
pub fn need_resize(rect: &RECT) -> bool {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 {
        return false;
    }
    let ratio = height as f64 / width as f64;
    // 0.5625 即 9/16，浮点数精确匹配（在二进制中 0.5625 可精确表示）
    ratio != 0.5625
}

/// 递归查找子窗口（更可靠的枚举方式）。
pub fn find_child_window_recursive(hwnd: HWND, class_name_substring: &str) -> Option<HWND> {
    let class_to_match = class_name_substring.to_lowercase();

    struct EnumCtx {
        target_class: String,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: EnumChildWindows 传入的 lparam 指向调用栈上存活的 EnumCtx。
        unsafe {
            let context = &mut *(lparam.0 as *mut EnumCtx);
            let mut buffer = [0u16; 256];
            let length = GetClassNameW(hwnd, &mut buffer);
            if length > 0 {
                let name = String::from_utf16_lossy(&buffer[..length as usize]).to_lowercase();
                if name.contains(&context.target_class) {
                    context.found = Some(hwnd);
                    return BOOL(0); // 找到即停止
                }
            }
            BOOL(1)
        }
    }

    let mut context = EnumCtx {
        target_class: class_to_match,
        found: None,
    };

    // SAFETY: context 在 EnumChildWindows 返回前一直存活，回调只在调用期间访问它。
    unsafe {
        let _ = EnumChildWindows(
            hwnd,
            Some(enum_proc),
            LPARAM(&mut context as *mut EnumCtx as isize),
        );
    }

    context.found
}

/// 递归对齐所有 CEF 相关子窗口，确保它们填满父级窗口客户区。
pub unsafe fn align_all_cef_windows(parent: HWND) {
    // SAFETY: 调用方保证 parent 是有效窗口；递归遍历只读写系统窗口状态。
    unsafe {
        let mut child = HWND::default();
        loop {
            child = match FindWindowExW(parent, child, PCWSTR::null(), PCWSTR::null()) {
                Ok(handle) if !handle.is_invalid() => handle,
                _ => break,
            };

            let class = get_window_class(child);
            // CEF 关键窗口类名：CefBrowserWindow, Chrome_WidgetWin_0, Chrome_RenderWidgetHostHWND
            if class.contains("Cef") || class.contains("Chrome") {
                let mut client_rect = RECT::default();
                if GetClientRect(parent, &mut client_rect).is_ok() {
                    // 强制对齐并移除同步标志以提高响应速度
                    let _ = SetWindowPos(
                        child,
                        HWND::default(),
                        0,
                        0,
                        client_rect.right,
                        client_rect.bottom,
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS | SWP_DEFERERASE,
                    );
                }
            }
            align_all_cef_windows(child);
        }
    }
}

/// 获取窗口类名。
fn get_window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: buffer 是有效栈缓冲，hwnd 由调用方提供。
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// 按 `zoom_scale` 修复 LCU 窗口尺寸（含 DPI patch + 深度对齐）。
/// 完全一比一复刻自 fix-lcu-window 的逻辑。
pub fn fix_lcu_window_by_zoom(hwnd: HWND, zoom_scale: f64, forced: bool) -> bool {
    if hwnd.is_invalid() || is_minimized(hwnd) {
        return false;
    }

    // 1. 获取窗口句柄
    // fix-lcu-window 原版仅使用 FindWindowEx (仅查找直接子窗口)
    let class_cef = to_wide("CefBrowserWindow");
    // SAFETY: class_cef 在调用期间有效，FindWindowExW 只用于查找子窗口。
    let mut cef = unsafe {
        FindWindowExW(
            hwnd,
            HWND::default(),
            PCWSTR(class_cef.as_ptr()),
            PCWSTR::null(),
        )
        .unwrap_or_default()
    };

    // [兼容性补丁]: 某些版本 LCU 窗口结构存在嵌套，若直接查找失败则尝试递归查找
    if cef.is_invalid() {
        cef = find_child_window_recursive(hwnd, "CefBrowserWindow").unwrap_or_default();
    }

    if cef.is_invalid() {
        return false;
    }

    // 2. 获取当前矩形并检测是否需要修复
    let main_rect = match get_window_rect(hwnd) {
        Some(rect) => rect,
        None => return false,
    };
    let cef_rect = match get_window_rect(cef) {
        Some(rect) => rect,
        None => return false,
    };

    let main_need = need_resize(&main_rect);
    let cef_need = need_resize(&cef_rect);

    if !forced && !main_need && !cef_need {
        return false;
    }

    // 3. 计算目标尺寸（基准 1280x720）
    let target_width = (1280.0 * zoom_scale) as i32;
    let target_height = (720.0 * zoom_scale) as i32;
    if target_width <= 0 || target_height <= 0 {
        return false;
    }

    // 4. 获取屏幕信息用于居中
    let (screen_width, screen_height) = get_primary_screen_size();
    let target_x = (screen_width - target_width) / 2;
    let target_y = (screen_height - target_height) / 2;

    // 5. 补丁 DPI 消息（在调整尺寸前）
    patch_dpi_changed_message(hwnd);
    patch_dpi_changed_message(cef);

    // 6. 强制设置窗口位置与大小
    // 主窗口：居中屏幕
    let main_ok = set_window_pos(
        hwnd,
        target_x,
        target_y,
        target_width,
        target_height,
        SWP_SHOWWINDOW,
    );

    // CEF 窗口：(0,0) 对齐（相对于父级客户区）
    let _ = set_window_pos(cef, 0, 0, target_width, target_height, SWP_SHOWWINDOW);

    // 7. 额外对齐（项目深度优化，保留以增强鲁棒性，但不干扰基准逻辑）
    // SAFETY: hwnd 已校验有效，对齐函数只操作其子窗口。
    unsafe {
        align_all_cef_windows(hwnd);
    }

    redraw_window(hwnd);
    redraw_window(cef);

    main_ok
}
