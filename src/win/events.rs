//! UI 线程向主循环投递命令的辅助函数。

use tokio::sync::mpsc;
use tracing::warn;

use lol_lcu_core::app::event::AppEvent;

/// 尝试投递 UI 命令；失败时记录日志而不是静默丢弃。
pub fn try_send(sender: &mpsc::Sender<AppEvent>, event: AppEvent) {
    if let Err(error) = sender.try_send(event) {
        warn!("UI 事件投递失败（队列已满或主循环已退出）: {error}");
    }
}
