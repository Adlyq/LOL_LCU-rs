//! UI 只读快照：MainLoop 每次状态变化后发布，UI 线程只按它重绘。

#[derive(Debug, Clone, PartialEq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "HUD1 与 HUD2 的可见性互相独立，逐帧由游戏阶段决定"
)]
pub struct ViewModel {
    /// HUD1 (左上角) 是否显示。
    pub hud1_visible: bool,
    /// HUD1 显示的标题 (如 "对局就绪")。
    pub hud1_title: String,
    /// HUD1 显示的内容行 (如 Prophet 评分)。
    pub hud1_lines: Vec<HudRow>,

    /// HUD2 (板凳席) 是否显示。
    pub hud2_visible: bool,
    /// HUD2 当前高亮的槽位索引 (Sniper 任务中)。
    pub hud2_selected_slot: Option<usize>,
    /// 板凳席英雄 ID，与 HUD2 槽位一一对应。
    pub bench_champion_ids: Vec<i64>,
    /// 板凳席槽位下方的强度/胜率标签，与 `bench_champion_ids` 对齐。
    pub bench_labels: Vec<String>,

    /// 海克斯强化面板是否显示。
    pub augment_panel_visible: bool,
    /// 海克斯强化面板标题。
    pub augment_title: String,
    /// 海克斯强化面板内容。
    pub augment_lines: Vec<HudRow>,

    /// LCU 窗口坐标与缩放 (用于 HUD2 对齐)。
    pub lcu_rect: LcuRect,
    pub zoom_scale: f64,

    /// 连接状态。
    pub is_connected: bool,
    pub current_phase: String,

    /// 配置快照：供托盘菜单只读展示，写操作仍走命令。
    pub auto_accept_enabled: bool,
    pub auto_honor_skip: bool,
    pub auto_play_again: bool,
    pub auto_reconnect: bool,
    pub champion_data: bool,
    pub premade_champ_select: bool,
    pub memory_monitor: bool,
}

/// HUD1 的一行文本及其展示类别。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudRow {
    pub text: String,
    pub kind: HudRowKind,
}

/// HUD1 行的展示语义：业务层标注，UI 只负责映射样式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudRowKind {
    /// 预组队分析的普通行。
    Premade,
    /// 空白分隔行。
    Info,
    /// 上一局战绩行。
    LastMatch,
    /// 我方评分区标题。
    MyTeamHeader,
    /// 敌方评分区标题。
    EnemyTeamHeader,
    /// 玩家评分行；`grade` 由 Prophet 评分给出。
    Score { enemy: bool, grade: Option<String> },
    /// 选中英雄详情。
    ChampionDetail,
    /// 海克斯强化行。
    Augment,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LcuRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
