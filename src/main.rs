//! LOL LCU 自动化工具 - Rust 实现。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![expect(
    clippy::disallowed_types,
    reason = "共享状态需要在 tokio 任务、Win32 UI 线程与托盘之间传递，Arc 是当前实现的唯一所有者"
)]

mod app;
mod lcu;
mod logging;
mod win;

use std::process;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use crate::app::event::AppEvent;
use crate::app::main_loop::MainLoop;
use crate::app::viewmodel::ViewModel;
use crate::app::{config, state};
use crate::lcu::api::LcuClient;
use crate::lcu::connection;
use crate::lcu::websocket::{self, LcuEvent};
use crate::win::{overlay, winapi};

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

    // ── 初始化核心事件总线 ──────────────────────────────────────────
    let shutdown = CancellationToken::new();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>(1024);
    let (view_model_tx, view_model_rx) = watch::channel(ViewModel::default());

    // 启动 UI 线程 (传入 view_model_rx 和 event_tx)
    let mut overlay =
        overlay::spawn_overlay_thread(config.clone(), event_tx.clone(), view_model_rx);

    // 启动主逻辑循环
    let mut main_loop = MainLoop::new(
        event_tx.clone(),
        event_rx,
        view_model_tx,
        overlay.sender.clone(),
        state.clone(),
        config.clone(),
        shutdown.clone(),
    );
    let mut main_loop_task = tokio::spawn(async move {
        main_loop.run().await;
    });

    // 启动 Tick 服务
    let tick_shutdown = shutdown.clone();
    let tick_event_sender = event_tx.clone();
    let tick_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tick_shutdown.cancelled() => break,
                _ = sleep(Duration::from_secs(1)) => {}
            }
            if tick_event_sender.send(AppEvent::Tick).await.is_err() {
                break;
            }
        }
    });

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
    let _ = tick_task.await;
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
                                .send(AppEvent::LcuEvent(event))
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
                .send(AppEvent::LcuEvent(LcuEvent {
                    uri: "/lol-gameflow/v1/gameflow-phase".to_string(),
                    payload: Value::String(phase),
                    event_type: "Update".to_string(),
                }))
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
