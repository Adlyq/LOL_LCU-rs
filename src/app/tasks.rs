//! 后台任务集
//!
//! 包括：
//! - LCU 内存监控与自动重载。
//! - 客户端窗口比例自动修复 (独立运行)。
//! - Overlay 坐标同步监控。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::app::config::SharedConfig;
use crate::app::event::AppEvent;
use crate::app::ports::WindowPort;
use crate::lcu::api::LcuClient;

/// 窗口比例修复循环：独立运行，直接调用 `WinAPI` 修复客户端异常，不干预助手逻辑。
pub async fn window_fix_loop(
    api: LcuClient,
    window: Arc<dyn WindowPort>,
    token: CancellationToken,
) {
    loop {
        if token.is_cancelled() {
            break;
        }

        // 获取缩放比例并执行静默修复
        if let Ok(zoom) = api.get_riotclient_zoom_scale().await {
            window.fix_lcu_window(zoom, false);
        }

        tokio::select! {
            _ = sleep(Duration::from_millis(1500)) => {}
            _ = token.cancelled() => break,
        }
    }
}

/// Overlay 坐标同步循环：专门为助手 UI 提供 LCU 窗口的实时位置快照。
pub async fn window_position_monitor_loop(
    event_tx: mpsc::Sender<AppEvent>,
    window: Arc<dyn WindowPort>,
    champ_select_active: Arc<AtomicBool>,
    token: CancellationToken,
) {
    loop {
        if token.is_cancelled() {
            break;
        }

        if let Some(window_rect) = window.lcu_window_rect() {
            // 仅发送位置更新事件，驱动 ViewModel 变更
            let _ = event_tx.try_send(AppEvent::WindowRectUpdated {
                x: window_rect.x,
                y: window_rect.y,
                width: window_rect.width,
                height: window_rect.height,
                zoom_scale: 1.0, // 坐标同步不关心缩放修复
            });
        }

        let interval = if champ_select_active.load(Ordering::Relaxed) {
            Duration::from_millis(150)
        } else {
            Duration::from_millis(1000)
        };
        tokio::select! {
            _ = sleep(interval) => {}
            _ = token.cancelled() => break,
        }
    }
}

/// 内存监控循环：当 `LeagueClientUx.exe` 内存超限时自动触发热重载。
pub async fn memory_monitor_loop(api: LcuClient, config: SharedConfig, token: CancellationToken) {
    const CHECK_INTERVAL_SECS: u64 = 5 * 60;
    const COOLDOWN_SECS: u64 = 30 * 60;
    const SAFE_PHASES: &[&str] = &["None", "Lobby", "Matchmaking", "EndOfGame", ""];

    let mut last_reload: Option<Instant> = None;

    loop {
        if token.is_cancelled() {
            break;
        }

        tokio::select! {
            _ = sleep(Duration::from_secs(CHECK_INTERVAL_SECS)) => {}
            _ = token.cancelled() => break,
        }

        let (enabled, threshold_mb) = {
            let settings = config.lock();
            (settings.memory_monitor, settings.memory_threshold_mb)
        };
        if !enabled {
            continue;
        }

        if let Some(last_reload_at) = last_reload {
            if last_reload_at.elapsed().as_secs() < COOLDOWN_SECS {
                continue;
            }
        }

        let phase = match api.get_gameflow_phase().await {
            Ok(p) => p,
            Err(_) => continue,
        };
        if !SAFE_PHASES.contains(&phase.as_str()) {
            continue;
        }

        let memory_mb = get_lcu_ux_memory_mb();
        if memory_mb == 0 || memory_mb < threshold_mb {
            continue;
        }

        warn!("LeagueClientUx 内存 {memory_mb} MB 超过阈值 {threshold_mb} MB，触发自动热重载...");
        if api.reload_ux().await.is_ok() {
            info!("内存超限热重载已触发");
            last_reload = Some(Instant::now());
        }
    }
}

fn get_lcu_ux_memory_mb() -> u64 {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        false,
        ProcessRefreshKind::new().with_memory(),
    );
    for process in system.processes().values() {
        if process
            .name()
            .to_string_lossy()
            .to_lowercase()
            .contains("leagueclientux")
        {
            return process.memory() / 1_048_576;
        }
    }
    0
}
