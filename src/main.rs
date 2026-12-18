//! LOL LCU 自动化工具 - Rust 实现。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![expect(
    clippy::disallowed_types,
    reason = "共享状态需要在 tokio 任务、Win32 UI 线程与托盘之间传递，Arc 是当前实现的唯一所有者"
)]

mod win;

use std::backtrace::Backtrace;
use std::fs::{create_dir_all, File, OpenOptions};
use std::io::{stderr, Write};
use std::os::windows::io::AsRawHandle;
use std::panic::{self, PanicHookInfo};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{process, thread};

use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Diagnostics::Debug::{
    MiniDumpNormal, MiniDumpWithDataSegs, MiniDumpWithIndirectlyReferencedMemory,
    MiniDumpWriteDump, SetUnhandledExceptionFilter, EXCEPTION_POINTERS,
    MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use crate::win::{overlay, winapi};
use lol_lcu_core::app::event::AppEvent;
use lol_lcu_core::app::main_loop::{MainLoop, MainLoopContext};
use lol_lcu_core::app::ports::{UiPort, WindowPort};
use lol_lcu_core::app::viewmodel::ViewModel;
use lol_lcu_core::app::{config, state};
use lol_lcu_core::lcu::api::LcuClient;
use lol_lcu_core::lcu::dto::LcuNotification;
use lol_lcu_core::lcu::{connection, websocket};
use lol_lcu_core::logging;

// ── 全局崩溃捕获 ─────────────────────────────────────────────────

/// 崩溃日志路径：配置目录下的 `crash.log`。
fn crash_log_path() -> PathBuf {
    let mut path = config::AppConfig::config_path();
    path.set_file_name("crash.log");
    path
}

fn format_unix_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        remainder / 3600,
        (remainder % 3600) / 60,
        remainder % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn crash_dir() -> PathBuf {
    crash_log_path()
        .parent()
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn append_crash_log(entry: &str) {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = create_dir_all(parent);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            let _ = file.write_all(entry.as_bytes());
            let _ = file.flush();
        }
        Err(error) => {
            let _ = writeln!(stderr(), "写入崩溃日志失败 ({}): {error}", path.display());
        }
    }
}

fn format_compact_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        remainder / 3600,
        (remainder % 3600) / 60,
        remainder % 60
    )
}

const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

static CRASH_HANDLER_ENTERED: AtomicBool = AtomicBool::new(false);

/// 未处理 SEH 异常时写 minidump，并记录异常码/地址到 `crash.log`。
unsafe extern "system" fn unhandled_exception_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if CRASH_HANDLER_ENTERED.swap(true, Ordering::SeqCst) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    let (exception_code, exception_address) = {
        // SAFETY: info 由系统传入且非空；ExceptionRecord 可能为空。
        let record = unsafe { (*info).ExceptionRecord };
        if record.is_null() {
            (0u32, 0usize)
        } else {
            // SAFETY: record 非空且指向有效的 EXCEPTION_RECORD。
            let record = unsafe { &*record };
            (
                record.ExceptionCode.0 as u32,
                record.ExceptionAddress as usize,
            )
        }
    };
    // SAFETY: 只查询当前进程/线程标识。
    let (process_id, thread_id) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    let (timestamp, seconds) = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
        |error| (format!("时间不可用 ({error})"), 0),
        |duration| {
            let seconds = duration.as_secs();
            (format_unix_utc(seconds), seconds)
        },
    );
    let dump_path = crash_dir().join(format!(
        "crash-{}-{process_id}.dmp",
        format_compact_utc(seconds)
    ));
    if let Some(parent) = dump_path.parent() {
        let _ = create_dir_all(parent);
    }

    let dump_status = match File::create(&dump_path) {
        Ok(file) => {
            let exception_info = MINIDUMP_EXCEPTION_INFORMATION {
                ThreadId: thread_id,
                ExceptionPointers: info as *mut EXCEPTION_POINTERS,
                ClientPointers: BOOL(0),
            };
            let dump_type = MINIDUMP_TYPE(
                MiniDumpNormal.0
                    | MiniDumpWithDataSegs.0
                    | MiniDumpWithIndirectlyReferencedMemory.0,
            );
            // SAFETY: 当前进程句柄、有效的文件句柄与 exception_info 在调用期间有效。
            let result = unsafe {
                MiniDumpWriteDump(
                    GetCurrentProcess(),
                    process_id,
                    HANDLE(file.as_raw_handle()),
                    dump_type,
                    Some(&exception_info as *const _),
                    None,
                    None,
                )
            };
            match result {
                Ok(()) => "已写入".to_owned(),
                Err(error) => format!("写入失败: {error}"),
            }
        }
        Err(error) => format!("创建失败: {error}"),
    };

    let entry = format!(
        "==== {timestamp} | v{} | 原生异常 ====\n异常码: 0x{exception_code:08X}\n异常地址: 0x{exception_address:016X}\n线程: {thread_id} | 进程: {process_id}\n转储: {} ({dump_status})\n\n",
        env!("CARGO_PKG_VERSION"),
        dump_path.display()
    );
    let _ = writeln!(stderr(), "{entry}");
    append_crash_log(&entry);
    EXCEPTION_EXECUTE_HANDLER
}

/// 安装全局 panic 钩子：输出到 stderr，并追加写入配置目录的 `crash.log`。
fn install_panic_hook() {
    panic::set_hook(Box::new(|info: &PanicHookInfo<'_>| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知 panic 信息".to_owned());
        let location = info.location().map_or_else(
            || "未知位置".to_owned(),
            |location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            },
        );
        let thread = thread::current();
        let thread_name = thread.name().unwrap_or("<未命名线程>").to_owned();
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
            |error| format!("时间不可用 ({error})"),
            |duration| format_unix_utc(duration.as_secs()),
        );
        let backtrace = Backtrace::force_capture();
        let entry = format!(
            "==== {timestamp} | v{} | 线程: {thread_name} ====\npanic: {payload}\n位置: {location}\n{backtrace}\n\n",
            env!("CARGO_PKG_VERSION")
        );

        let _ = writeln!(stderr(), "{entry}");
        append_crash_log(&entry);
    }));
}

/// 安装全局异常捕获：panic 钩子 + Windows 未处理异常过滤器（写 minidump）。
fn install_crash_handlers() {
    install_panic_hook();
    // SAFETY: 注册进程级未处理异常过滤器；回调只在崩溃线程执行。
    unsafe {
        let _ = SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    }
}

// ── 单实例守卫 ───────────────────────────────────────────────────

fn ensure_single_instance() -> HANDLE {
    let name = winapi::to_wide("Global\\LOL_LCU_SingleInstance");
    // SAFETY: 互斥体名以 NUL 结尾且在调用期间存活；句柄由本进程持有到退出。
    let handle =
        unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())).expect("CreateMutexW 失败") };

    // SAFETY: GetLastError 只读取线程本地错误码。
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        #[cfg(not(debug_assertions))]
        {
            // SAFETY: 只读取以 NUL 结尾的 UTF-16 缓冲区，缓冲区在调用期间存活。
            unsafe {
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
                let text = winapi::to_wide("LOL_LCU 已在运行中，不允许重复启动。");
                let caption = winapi::to_wide("LOL_LCU");
                MessageBoxW(
                    HWND::default(),
                    PCWSTR(text.as_ptr()),
                    PCWSTR(caption.as_ptr()),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
        #[cfg(debug_assertions)]
        eprintln!("[LOL_LCU] 已有实例在运行，退出。");
        process::exit(1);
    }
    handle
}

#[cfg(not(debug_assertions))]
fn try_attach_parent_console() {
    use std::fs::OpenOptions;
    use std::os::windows::io::IntoRawHandle;

    use windows::Win32::System::Console::{
        AttachConsole, SetConsoleCP, SetConsoleOutputCP, SetStdHandle, ATTACH_PARENT_PROCESS,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };

    // SAFETY: 控制台 API 只操作本进程的标准句柄与代码页。
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        let _ = SetConsoleOutputCP(65001);
        let _ = SetConsoleCP(65001);
        if let Ok(file) = OpenOptions::new().write(true).open("CONOUT$") {
            let handle = HANDLE(file.into_raw_handle().cast());
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
            let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

#[tokio::main]
async fn main() {
    install_crash_handlers();
    let _single_instance = ensure_single_instance();

    #[cfg(not(debug_assertions))]
    try_attach_parent_console();

    // 开启 DPI 感知
    // SAFETY: 进程级 DPI 模式设置，失败时保持系统默认值。
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    logging::init_logging(None);
    info!("LOL LCU 助手启动 (HUD + Tray 模式)");

    let config = config::new_shared_config();
    let state = state::new_shared_state();
    let champ_select_active = Arc::new(AtomicBool::new(false));

    // ── 初始化核心事件总线 ──────────────────────────────────────────
    let shutdown = CancellationToken::new();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>(1024);
    let (view_model_tx, view_model_rx) = watch::channel(ViewModel::default());

    // 启动 UI 线程 (传入 view_model_rx 和 event_tx)
    let mut overlay = overlay::spawn_overlay_thread(event_tx.clone(), view_model_rx);

    // 启动主逻辑循环
    let ui: Arc<dyn UiPort> = Arc::new(overlay.sender.clone());
    let window: Arc<dyn WindowPort> = Arc::new(winapi::WinWindowPort);
    let mut main_loop = MainLoop::new(MainLoopContext {
        event_tx: event_tx.clone(),
        event_rx,
        view_model_tx,
        ui,
        window,
        state: state.clone(),
        config: config.clone(),
        champ_select_active,
        shutdown: shutdown.clone(),
    });
    let mut main_loop_task = tokio::spawn(async move {
        main_loop.run().await;
    });
    overlay.sender.wake_up();

    // 连接监控与退出信号：任一结束都触发整体关停。
    let mut connection_task = tokio::spawn(connection_monitor_loop(event_tx, shutdown.clone()));
    let mut main_loop_done = false;
    let mut connection_done = false;
    tokio::select! {
        _ = shutdown.cancelled() => {}
        _ = &mut main_loop_task => {
            main_loop_done = true;
            shutdown.cancel();
        }
        _ = &mut connection_task => {
            connection_done = true;
            shutdown.cancel();
        }
    }
    shutdown.cancel();

    if !main_loop_done {
        let _ = main_loop_task.await;
    }
    if !connection_done {
        let _ = connection_task.await;
    }
    overlay.shutdown();
}

async fn connection_monitor_loop(event_tx: mpsc::Sender<AppEvent>, shutdown: CancellationToken) {
    loop {
        if shutdown.is_cancelled() {
            break;
        }
        debug!("开始探测 LCU 进程...");
        let credentials = tokio::select! {
            _ = shutdown.cancelled() => break,
            credentials = connection::wait_for_credentials() => credentials,
        };
        info!(
            "发现 LCU 进程: Port={}, Token=***{}",
            credentials.port,
            &credentials.auth_token[credentials.auth_token.len() - 4..]
        );

        let http_client = match connection::build_client(&credentials) {
            Ok(client) => client,
            Err(error) => {
                error!("构建 HTTP 客户端失败: {error}");
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = sleep(Duration::from_secs(3)) => {}
                }
                continue;
            }
        };

        let api = LcuClient::new(&credentials, http_client);
        let ws_handle = tokio::select! {
            _ = shutdown.cancelled() => break,
            result = websocket::spawn_ws_loop(&credentials, shutdown.clone()) => match result {
                Ok(handle) => handle,
                Err(error) => {
                    error!("WebSocket 连接失败: {error}");
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        _ = sleep(Duration::from_secs(3)) => {}
                    }
                    continue;
                }
            },
        };

        // 通知 MainLoop LCU 已连接
        info!("发送 LcuConnected 事件至主循环");
        let _ = event_tx.send(AppEvent::LcuConnected(api.clone())).await;

        // WebSocket 事件转发任务
        let mut ws_receiver = ws_handle.subscribe();
        let websocket_event_sender = event_tx.clone();
        let forward_shutdown = shutdown.clone();
        let mut ws_task = tokio::spawn(async move {
            debug!("WebSocket 转发任务已启动");
            loop {
                tokio::select! {
                    _ = forward_shutdown.cancelled() => break,
                    event = ws_receiver.recv() => match event {
                        Ok(event) => {
                            if websocket_event_sender
                                .send(AppEvent::Lcu(event))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    },
                }
            }
            debug!("WebSocket 转发任务已退出");
        });

        // 初始状态同步
        let phase = tokio::select! {
            _ = shutdown.cancelled() => { ws_task.abort(); break; }
            phase = api.get_gameflow_phase() => phase,
        };
        if let Ok(phase) = phase {
            info!("同步初始游戏阶段: {}", phase);
            let _ = event_tx
                .send(AppEvent::Lcu(LcuNotification::GameflowPhase(phase)))
                .await;
        }

        // 等待连接断开或整体退出
        tokio::select! {
            _ = shutdown.cancelled() => {
                ws_task.abort();
                break;
            }
            _ = &mut ws_task => {}
        }

        warn!("LCU 连接已断开，准备重连...");
        let _ = event_tx.send(AppEvent::LcuDisconnected).await;

        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = sleep(Duration::from_secs(3)) => {}
        }
    }
}
