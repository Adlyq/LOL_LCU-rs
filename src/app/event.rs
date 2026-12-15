//! 事件总线：所有输入统一转成 `AppEvent` 交给 `MainLoop`。

use std::sync::Arc;

use crate::app::last_match::LastMatchData;
use crate::app::viewmodel::{
    AugmentRarity, AugmentTable, GameIcon, HudFontRole, HudPalettePreset, HudRow, ScoreRow,
};
use crate::lcu::api::LcuClient;
use crate::lcu::dto::LcuNotification;
use crate::providers::champion_data::ChampionDataSnapshot;
use crate::providers::static_data::StaticData;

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

    /// 全局快捷键 F6/F7/F8：银/金/彩强化面板。
    HotKeyAugment(AugmentRarity),

    /// 定时器到期。
    TimerFired { id: TimerId, generation: u64 },

    /// 战绩分析结果 (组黑排版文本)。
    ScoutResult {
        generation: u64,
        puuid: String,
        rows: Vec<HudRow>,
        target: ScoutTarget,
    },

    /// 玩家评分结果。
    ScoutScore {
        generation: u64,
        puuid: String,
        row: ScoreRow,
        target: ScoutTarget,
    },

    /// 上一局战绩面板与模拟快照。
    LastMatch {
        generation: u64,
        data: LastMatchData,
    },

    /// 上一局某个参与者的图标加载完成。
    LastMatchIcons {
        generation: u64,
        participant_id: i64,
        champion_icon: Option<GameIcon>,
        items: Vec<GameIcon>,
    },

    /// 上一局数据加载失败。
    LastMatchFailed { generation: u64 },

    /// 当前对局的英雄数据快照。
    ChampionData {
        generation: u64,
        snapshot: Arc<ChampionDataSnapshot>,
    },

    /// 评分表相关提示（英雄数据失败等）。
    ScoutNotice {
        generation: u64,
        message: Option<String>,
    },

    /// 一次 Scout 任务结束（无论成功、取消或提前退出）。
    ScoutFinished { generation: u64 },

    /// 静态名称表加载完成。
    StaticData(Arc<StaticData>),

    /// 当前对局信息（本地英雄 ID）。
    GameSession { champion_id: Option<i64> },

    /// 海克斯强化面板内容。
    AugmentData {
        generation: u64,
        champion_id: i64,
        rarity: AugmentRarity,
        title: String,
        table: Option<AugmentTable>,
        message: Option<String>,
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
    /// 自动接受就绪检查。
    AcceptReadyCheck,
    /// 结算阶段自动返回房间。
    PlayAgain,
    /// `Reconnect` 阶段自动重连。
    Reconnect,
    /// 对局战绩不完整时重试。
    RetryScout,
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

/// 调试构建下可模拟的游戏阶段。
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugPhase {
    None,
    Lobby,
    Matchmaking,
    ReadyCheck,
    ChampSelect,
    GameStart,
    InProgress,
    Reconnect,
    WaitingForStats,
    PreEndOfGame,
    EndOfGame,
    TerminatedInError,
}

#[cfg(debug_assertions)]
impl DebugPhase {
    pub const ALL: [Self; 12] = [
        Self::None,
        Self::Lobby,
        Self::Matchmaking,
        Self::ReadyCheck,
        Self::ChampSelect,
        Self::GameStart,
        Self::InProgress,
        Self::Reconnect,
        Self::WaitingForStats,
        Self::PreEndOfGame,
        Self::EndOfGame,
        Self::TerminatedInError,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None（已连接）",
            Self::Lobby => "Lobby（房间）",
            Self::Matchmaking => "Matchmaking（匹配中）",
            Self::ReadyCheck => "ReadyCheck（就绪）",
            Self::ChampSelect => "ChampSelect（选人）",
            Self::GameStart => "GameStart（加载）",
            Self::InProgress => "InProgress（对局中）",
            Self::Reconnect => "Reconnect（重连）",
            Self::WaitingForStats => "WaitingForStats（等待结算）",
            Self::PreEndOfGame => "PreEndOfGame（结算前）",
            Self::EndOfGame => "EndOfGame（结算）",
            Self::TerminatedInError => "TerminatedInError（异常结束）",
        }
    }

    pub fn gameflow(self) -> &'static str {
        use crate::lcu::api::gameflow;
        match self {
            Self::None => gameflow::NONE,
            Self::Lobby => gameflow::LOBBY,
            Self::Matchmaking => gameflow::MATCHMAKING,
            Self::ReadyCheck => gameflow::READY_CHECK,
            Self::ChampSelect => gameflow::CHAMP_SELECT,
            Self::GameStart => gameflow::GAME_START,
            Self::InProgress => gameflow::IN_PROGRESS,
            Self::Reconnect => gameflow::RECONNECT,
            Self::WaitingForStats => gameflow::WAITING_FOR_STATS,
            Self::PreEndOfGame => gameflow::PRE_END_OF_GAME,
            Self::EndOfGame => gameflow::END_OF_GAME,
            Self::TerminatedInError => gameflow::TERMINATED_IN_ERROR,
        }
    }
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
    SetHudFont {
        role: HudFontRole,
        size: i32,
    },
    SetHudPalette(HudPalettePreset),
    Exit,
    #[cfg(debug_assertions)]
    DebugPhase(DebugPhase),
}
