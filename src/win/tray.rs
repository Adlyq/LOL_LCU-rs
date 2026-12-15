//! 系统托盘与菜单管理。

use std::mem;

use tracing::info;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, LoadIconW, LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenu,
    GWLP_USERDATA, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, SW_SHOWNORMAL, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_CONTEXTMENU, WM_NULL, WM_RBUTTONUP, WM_USER,
};

use crate::win::overlay::WindowState;
use crate::win::{events, winapi};
#[cfg(debug_assertions)]
use lol_lcu_core::app::event::DebugPhase;
use lol_lcu_core::app::event::{AppEvent, TrayAction};
use lol_lcu_core::app::viewmodel::{HudFontRole, HudPalettePreset};

pub const WM_TRAY_ICON: u32 = WM_USER + 100;
pub const TRAY_UID: u32 = 1;

pub const ID_QUIT: usize = 1001;
pub const ID_RELOAD_UX: usize = 1002;
pub const ID_PLAY_AGAIN: usize = 1003;
pub const ID_FIND_LOOT: usize = 1004;
pub const ID_FIX_WINDOW: usize = 1005;
pub const ID_OPEN_CONFIG: usize = 1006;

pub const ID_AUTO_ACCEPT: usize = 2001;
pub const ID_AUTO_HONOR: usize = 2002;
pub const ID_PREMADE_CHAMP: usize = 2003;
pub const ID_MEMORY_MONITOR: usize = 2004;
pub const ID_AUTO_PLAY_AGAIN: usize = 2005;
pub const ID_AUTO_RECONNECT: usize = 2006;
pub const ID_CHAMPION_DATA: usize = 2007;

pub const ID_FONT_TITLE_SMALL: usize = 3010;
pub const ID_FONT_TITLE_NORMAL: usize = 3011;
pub const ID_FONT_TITLE_LARGE: usize = 3012;
pub const ID_FONT_SCORE_SMALL: usize = 3020;
pub const ID_FONT_SCORE_NORMAL: usize = 3021;
pub const ID_FONT_SCORE_LARGE: usize = 3022;
pub const ID_FONT_LINE_TIGHT: usize = 3030;
pub const ID_FONT_LINE_NORMAL: usize = 3031;
pub const ID_FONT_LINE_LOOSE: usize = 3032;
pub const ID_FONT_BENCH_SMALL: usize = 3040;
pub const ID_FONT_BENCH_NORMAL: usize = 3041;
pub const ID_FONT_BENCH_LARGE: usize = 3042;
#[cfg(debug_assertions)]
pub const ID_DEBUG_PHASE_BASE: usize = 4001;

pub const ID_PALETTE_CLASSIC: usize = 3101;
pub const ID_PALETTE_HIGH_CONTRAST: usize = 3102;
pub const ID_PALETTE_SOFT: usize = 3103;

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

fn append_check(menu: HMENU, id: usize, text: &str, checked: bool) {
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    let title = winapi::to_wide(text);
    // SAFETY: menu 由本线程创建；标题缓冲区在调用期间有效，AppendMenuW 会复制字符串。
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(title.as_ptr()));
    }
}

fn append_submenu(parent: HMENU, label: &str, submenu: HMENU) {
    let title = winapi::to_wide(label);
    // SAFETY: menu 与子菜单均由本线程创建；标题缓冲区在调用期间有效。
    unsafe {
        let _ = AppendMenuW(parent, MF_POPUP, submenu.0 as usize, PCWSTR(title.as_ptr()));
    }
}

fn append_font_options(parent: HMENU, label: &str, current: i32, options: &[(i32, usize, &str)]) {
    // SAFETY: CreatePopupMenu 返回本线程拥有的新菜单；失败时保持托盘不可用而不是 panic。
    let submenu = unsafe { CreatePopupMenu().expect("无法创建字号子菜单") };
    for (size, id, text) in options {
        append_check(submenu, *id, text, *size == current);
    }
    append_submenu(parent, label, submenu);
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
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_OPEN_CONFIG,
            PCWSTR(winapi::to_wide("打开配置文件").as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let style = state.view_model.hud_style;
        let font_menu = CreatePopupMenu().expect("无法创建字体子菜单");
        append_font_options(
            font_menu,
            "标题/正文字号",
            style.title_font_size,
            &[
                (18, ID_FONT_TITLE_SMALL, "小"),
                (22, ID_FONT_TITLE_NORMAL, "标准"),
                (26, ID_FONT_TITLE_LARGE, "大"),
            ],
        );
        append_font_options(
            font_menu,
            "评分字号",
            style.score_font_size,
            &[
                (16, ID_FONT_SCORE_SMALL, "小"),
                (20, ID_FONT_SCORE_NORMAL, "标准"),
                (24, ID_FONT_SCORE_LARGE, "大"),
            ],
        );
        append_font_options(
            font_menu,
            "列表行高",
            style.line_height,
            &[
                (20, ID_FONT_LINE_TIGHT, "紧凑"),
                (24, ID_FONT_LINE_NORMAL, "标准"),
                (28, ID_FONT_LINE_LOOSE, "宽松"),
            ],
        );
        append_font_options(
            font_menu,
            "板凳字号",
            style.bench_font_size,
            &[
                (14, ID_FONT_BENCH_SMALL, "小"),
                (18, ID_FONT_BENCH_NORMAL, "标准"),
                (22, ID_FONT_BENCH_LARGE, "大"),
            ],
        );
        append_submenu(menu, "字体大小", font_menu);

        let palette_menu = CreatePopupMenu().expect("无法创建配色子菜单");
        append_check(
            palette_menu,
            ID_PALETTE_CLASSIC,
            "经典",
            style.palette == HudPalettePreset::Classic.palette(),
        );
        append_check(
            palette_menu,
            ID_PALETTE_HIGH_CONTRAST,
            "高对比",
            style.palette == HudPalettePreset::HighContrast.palette(),
        );
        append_check(
            palette_menu,
            ID_PALETTE_SOFT,
            "柔和",
            style.palette == HudPalettePreset::Soft.palette(),
        );
        append_submenu(menu, "配色", palette_menu);

        let toggle_menu = CreatePopupMenu().expect("无法创建功能开关子菜单");
        append_check(
            toggle_menu,
            ID_AUTO_ACCEPT,
            "自动接受对局",
            state.view_model.auto_accept_enabled,
        );
        append_check(
            toggle_menu,
            ID_AUTO_HONOR,
            "自动点赞跳过",
            state.view_model.auto_honor_skip,
        );
        append_check(
            toggle_menu,
            ID_AUTO_PLAY_AGAIN,
            "结算自动返回房间",
            state.view_model.auto_play_again,
        );
        append_check(
            toggle_menu,
            ID_AUTO_RECONNECT,
            "断线自动重连",
            state.view_model.auto_reconnect,
        );
        append_check(
            toggle_menu,
            ID_CHAMPION_DATA,
            "英雄胜率/梯度",
            state.view_model.champion_data,
        );
        append_check(
            toggle_menu,
            ID_PREMADE_CHAMP,
            "选人阶段组队分析",
            state.view_model.premade_champ_select,
        );
        append_check(
            toggle_menu,
            ID_MEMORY_MONITOR,
            "内存监控自动重载",
            state.view_model.memory_monitor,
        );
        append_submenu(menu, "功能开关", toggle_menu);

        #[cfg(debug_assertions)]
        {
            let debug_menu = CreatePopupMenu().expect("无法创建调试阶段子菜单");
            for (index, phase) in DebugPhase::ALL.iter().enumerate() {
                append_check(
                    debug_menu,
                    ID_DEBUG_PHASE_BASE + index,
                    phase.label(),
                    state.view_model.current_phase == phase.gameflow(),
                );
            }
            append_submenu(menu, "调试：模拟阶段", debug_menu);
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
    #[cfg(debug_assertions)]
    if let Some(index) = id
        .checked_sub(ID_DEBUG_PHASE_BASE)
        .filter(|index| *index < DebugPhase::ALL.len())
    {
        events::try_send(
            &state.event_tx,
            AppEvent::TrayAction(TrayAction::DebugPhase(DebugPhase::ALL[index])),
        );
        return;
    }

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
        ID_OPEN_CONFIG => {
            open_config_file();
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
        ID_FONT_TITLE_SMALL => send_font(state, HudFontRole::Title, 18),
        ID_FONT_TITLE_NORMAL => send_font(state, HudFontRole::Title, 22),
        ID_FONT_TITLE_LARGE => send_font(state, HudFontRole::Title, 26),
        ID_FONT_SCORE_SMALL => send_font(state, HudFontRole::Score, 16),
        ID_FONT_SCORE_NORMAL => send_font(state, HudFontRole::Score, 20),
        ID_FONT_SCORE_LARGE => send_font(state, HudFontRole::Score, 24),
        ID_FONT_LINE_TIGHT => send_font(state, HudFontRole::Line, 20),
        ID_FONT_LINE_NORMAL => send_font(state, HudFontRole::Line, 24),
        ID_FONT_LINE_LOOSE => send_font(state, HudFontRole::Line, 28),
        ID_FONT_BENCH_SMALL => send_font(state, HudFontRole::Bench, 14),
        ID_FONT_BENCH_NORMAL => send_font(state, HudFontRole::Bench, 18),
        ID_FONT_BENCH_LARGE => send_font(state, HudFontRole::Bench, 22),
        ID_PALETTE_CLASSIC => send_palette(state, HudPalettePreset::Classic),
        ID_PALETTE_HIGH_CONTRAST => send_palette(state, HudPalettePreset::HighContrast),
        ID_PALETTE_SOFT => send_palette(state, HudPalettePreset::Soft),
        ID_QUIT => {
            events::try_send(&state.event_tx, AppEvent::TrayAction(TrayAction::Exit));
        }
        _ => {}
    }
}

fn open_config_file() {
    use lol_lcu_core::app::config::AppConfig;

    let path = AppConfig::config_path();
    if !path.exists() {
        AppConfig::load().save();
    }
    let operation = winapi::to_wide("open");
    let file = winapi::to_wide(&path.to_string_lossy());
    // SAFETY: 标题与路径缓冲区在调用期间有效；ShellExecuteW 不会持有字符串指针。
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn send_font(state: &WindowState, role: HudFontRole, size: i32) {
    events::try_send(
        &state.event_tx,
        AppEvent::TrayAction(TrayAction::SetHudFont { role, size }),
    );
}

fn send_palette(state: &WindowState, preset: HudPalettePreset) {
    events::try_send(
        &state.event_tx,
        AppEvent::TrayAction(TrayAction::SetHudPalette(preset)),
    );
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
