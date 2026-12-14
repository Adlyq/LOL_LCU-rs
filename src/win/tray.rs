//! 系统托盘与菜单管理。

use std::mem;

use tracing::info;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, LoadIconW, LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenu,
    GWLP_USERDATA, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CONTEXTMENU, WM_NULL,
    WM_RBUTTONUP, WM_USER,
};

use crate::win::overlay::WindowState;
use crate::win::{events, winapi};
use lol_lcu_core::app::event::{AppEvent, TrayAction};

pub const WM_TRAY_ICON: u32 = WM_USER + 100;
pub const TRAY_UID: u32 = 1;

pub const ID_QUIT: usize = 1001;
pub const ID_RELOAD_UX: usize = 1002;
pub const ID_PLAY_AGAIN: usize = 1003;
pub const ID_FIND_LOOT: usize = 1004;
pub const ID_FIX_WINDOW: usize = 1005;

pub const ID_AUTO_ACCEPT: usize = 2001;
pub const ID_AUTO_HONOR: usize = 2002;
pub const ID_PREMADE_CHAMP: usize = 2003;
pub const ID_MEMORY_MONITOR: usize = 2004;
pub const ID_AUTO_PLAY_AGAIN: usize = 2005;
pub const ID_AUTO_RECONNECT: usize = 2006;
pub const ID_CHAMPION_DATA: usize = 2007;

pub unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: WndProc 由系统在 UI 线程调用，托盘窗口与状态由本线程创建且存活到进程结束。
    unsafe {
        if msg == WM_TRAY_ICON {
            let event = (lparam.0 as u32) & 0xffff;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                show_tray_menu(hwnd);
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub unsafe fn show_tray_menu(tray_hwnd: HWND) {
    // SAFETY: 托盘窗口的 USERDATA 指向 UI 线程创建并存活到进程结束的状态。
    unsafe {
        let state_ptr = GetWindowLongPtrW(tray_hwnd, GWLP_USERDATA) as *const WindowState;
        if state_ptr.is_null() {
            return;
        }
        let state = &*state_ptr;

        let menu = CreatePopupMenu().expect("无法创建弹出菜单");

        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_FIX_WINDOW,
            PCWSTR(winapi::to_wide("修复客户端窗口比例").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_FIND_LOOT,
            PCWSTR(winapi::to_wide("找回一些遗忘的东西").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_PLAY_AGAIN,
            PCWSTR(winapi::to_wide("退出结算页面").as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_RELOAD_UX,
            PCWSTR(winapi::to_wide("热重载客户端").as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        {
            let add_check_item = |id: usize, text: &str, checked: bool| {
                let mut flags = MF_STRING;
                if checked {
                    flags |= MF_CHECKED;
                }
                let title = winapi::to_wide(text);
                let _ = AppendMenuW(menu, flags, id, PCWSTR(title.as_ptr()));
            };
            add_check_item(
                ID_AUTO_ACCEPT,
                "自动接受对局",
                state.view_model.auto_accept_enabled,
            );
            add_check_item(
                ID_AUTO_HONOR,
                "自动点赞跳过",
                state.view_model.auto_honor_skip,
            );
            add_check_item(
                ID_AUTO_PLAY_AGAIN,
                "结算自动返回房间",
                state.view_model.auto_play_again,
            );
            add_check_item(
                ID_AUTO_RECONNECT,
                "断线自动重连",
                state.view_model.auto_reconnect,
            );
            add_check_item(
                ID_CHAMPION_DATA,
                "英雄胜率/梯度",
                state.view_model.champion_data,
            );
            add_check_item(
                ID_PREMADE_CHAMP,
                "选人阶段组队分析",
                state.view_model.premade_champ_select,
            );
            add_check_item(
                ID_MEMORY_MONITOR,
                "内存监控自动重载",
                state.view_model.memory_monitor,
            );
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let quit_title = winapi::to_wide("退出程序");
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, PCWSTR(quit_title.as_ptr()));

        let mut cursor_position = POINT::default();
        let _ = GetCursorPos(&mut cursor_position);
        let _ = SetForegroundWindow(tray_hwnd);

        let command = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            cursor_position.x,
            cursor_position.y,
            0,
            tray_hwnd,
            None,
        );
        let _ = PostMessageW(tray_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        if command.0 != 0 {
            handle_menu_command(state, command.0 as usize);
        }
    }
}

fn handle_menu_command(state: &WindowState, id: usize) {
    match id {
        ID_FIX_WINDOW => {
            events::try_send(&state.event_tx, AppEvent::TrayAction(TrayAction::FixWindow));
        }
        ID_FIND_LOOT => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::FindForgottenLoot),
            );
        }
        ID_PLAY_AGAIN => {
            events::try_send(&state.event_tx, AppEvent::TrayAction(TrayAction::PlayAgain));
        }
        ID_RELOAD_UX => {
            events::try_send(&state.event_tx, AppEvent::TrayAction(TrayAction::ReloadUx));
        }
        ID_AUTO_ACCEPT => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleAutoAccept),
            );
        }
        ID_AUTO_HONOR => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleAutoHonor),
            );
        }
        ID_AUTO_PLAY_AGAIN => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleAutoPlayAgain),
            );
        }
        ID_AUTO_RECONNECT => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleAutoReconnect),
            );
        }
        ID_CHAMPION_DATA => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleChampionData),
            );
        }
        ID_PREMADE_CHAMP => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::TogglePremadeChamp),
            );
        }
        ID_MEMORY_MONITOR => {
            events::try_send(
                &state.event_tx,
                AppEvent::TrayAction(TrayAction::ToggleMemoryMonitor),
            );
        }
        ID_QUIT => {
            events::try_send(&state.event_tx, AppEvent::TrayAction(TrayAction::Exit));
        }
        _ => {}
    }
}

#[expect(
    clippy::manual_dangling_ptr,
    reason = "Win32 MAKEINTRESOURCE 约定：资源 ID 以指针形式传递"
)]
pub unsafe fn add_tray_icon(hwnd: HWND) {
    // SAFETY: 托盘窗口由 UI 线程创建；NOTIFYICONDATAW 在调用期间有效。
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).expect("无法获取当前模块句柄").into();
        let icon = LoadImageW(
            hinstance,
            PCWSTR(1_usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .map(|handle| HICON(handle.0))
        .unwrap_or_else(|_| {
            LoadIconW(HINSTANCE::default(), IDI_APPLICATION).expect("加载默认应用图标失败")
        });

        let mut notify_icon_data = NOTIFYICONDATAW {
            cbSize: mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            ..Default::default()
        };

        let tip = winapi::to_wide("LOL_LCU 助手");
        let tip_length = tip.len().min(notify_icon_data.szTip.len() - 1);
        notify_icon_data.szTip[..tip_length].copy_from_slice(&tip[..tip_length]);

        let _ = Shell_NotifyIconW(NIM_ADD, &notify_icon_data);
        info!("系统托盘图标已添加");
    }
}

/// 删除系统托盘图标。
pub unsafe fn remove_tray_icon(hwnd: HWND) {
    // SAFETY: hwnd 是 UI 线程创建的托盘窗口；NOTIFYICONDATAW 在调用期间有效。
    unsafe {
        let notify_icon_data = NOTIFYICONDATAW {
            cbSize: mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &notify_icon_data);
    }
}
