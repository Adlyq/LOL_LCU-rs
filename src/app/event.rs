//! 事件总线：所有输入统一转成 `AppEvent` 交给 `MainLoop`。

use crate::lcu::api::LcuClient;
use crate::lcu::dto::LcuNotification;

#[derive(Debug, Clone)]
pub enum AppEvent {
    /// LCU 已连接。
    LcuConnected(LcuClient),

    /// LCU 已断开。
    LcuDisconnected,

    /// 解析后的 LCU 通知。
    Lcu(LcuNotification),

    /// 托盘菜单动作。
    TrayAction(TrayAction),

    /// 板凳席槽位点击 (HUD2)。
    BenchClick { slot: usize, champion_id: i64 },

    /// 抢英雄任务结束 (自然结束或失败)。
    SniperFinished { champion_id: i64 },

    /// 全局快捷键 F1。
    HotKeyF1,

    /// 定时器到期。
    TimerFired { id: TimerId, generation: u64 },

    /// 战绩分析结果 (Prophet/Premade)。
    ScoutResult {
        puuid: String,
        content: String,
        grade: Option<String>,
        target: ScoutTarget,
    },

    /// 窗口比例/位置更新。
    WindowRectUpdated {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        zoom_scale: f64,
    },

    /// 程序退出信号。
    Quit,
}

/// 需要投递到主循环的命名定时器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerId {
    /// 隐藏 HUD1。
    HideHud,
    /// 自动接受就绪检查。
    AcceptReadyCheck,
    /// 结算阶段自动返回房间。
    PlayAgain,
    /// `Reconnect` 阶段自动重连。
    Reconnect,
}

/// 一条战绩分析结果归属于哪一方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoutTarget {
    /// 预组队（几黑）分析结果，`content` 是整段排版文本。
    Premade,
    /// 我方玩家评分。
    MyTeam,
    /// 敌方玩家评分。
    EnemyTeam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ReloadUx,
    PlayAgain,
    FindForgottenLoot,
    FixWindow,
    ToggleAutoAccept,
    ToggleAutoHonor,
    ToggleAutoPlayAgain,
    ToggleAutoReconnect,
    ToggleChampionData,
    TogglePremadeChamp,
    ToggleMemoryMonitor,
    Exit,
}
