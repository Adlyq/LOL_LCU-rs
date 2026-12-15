//! UI 只读快照：MainLoop 每次状态变化后发布，UI 线程只按它重绘。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// 已解码的装备图标（RGBA）。
#[derive(Debug, Clone)]
pub struct GameIcon {
    pub id: i64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

impl PartialEq for GameIcon {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.width == other.width
            && self.height == other.height
            && Arc::ptr_eq(&self.rgba, &other.rgba)
    }
}

/// 上一局势面板中的一行。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LastMatchRow {
    pub participant_id: i64,
    pub champion: String,
    pub champion_icon: Option<GameIcon>,
    pub player: String,
    pub kills: f64,
    pub deaths: f64,
    pub assists: f64,
    pub damage_physical: f64,
    pub damage_magic: f64,
    pub damage_true: f64,
    pub damage_taken: f64,
    pub damage_taken_physical: f64,
    pub damage_taken_magic: f64,
    pub damage_taken_true: f64,
    pub akari_score: f64,
    pub items: Vec<GameIcon>,
}

/// 上一局势面板中的一支队伍。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LastMatchTeam {
    pub name: String,
    pub is_my_team: bool,
    pub rows: Vec<LastMatchRow>,
}

/// 上一局势面板。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LastMatchPanel {
    pub title: String,
    pub teams: Vec<LastMatchTeam>,
}

/// HUD 配色（RGB）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudPalette {
    pub title: [u8; 3],
    pub my_team: [u8; 3],
    pub enemy_team: [u8; 3],
    pub text: [u8; 3],
    pub accent: [u8; 3],
    pub bench_label: [u8; 3],
    pub outline: [u8; 3],
    #[serde(default = "default_damage_bar")]
    pub damage_bar: [u8; 3],
    #[serde(default = "default_taken_bar")]
    pub taken_bar: [u8; 3],
}

fn default_damage_bar() -> [u8; 3] {
    [220, 90, 60]
}

fn default_taken_bar() -> [u8; 3] {
    [80, 150, 220]
}

impl HudPalette {
    pub fn classic() -> Self {
        Self {
            title: [0, 255, 0],
            my_team: [100, 149, 237],
            enemy_team: [255, 69, 0],
            text: [200, 200, 200],
            accent: [255, 215, 0],
            bench_label: [200, 220, 255],
            outline: [10, 10, 10],
            damage_bar: [220, 90, 60],
            taken_bar: [80, 150, 220],
        }
    }

    pub fn high_contrast() -> Self {
        Self {
            title: [255, 255, 0],
            my_team: [0, 255, 255],
            enemy_team: [255, 0, 0],
            text: [255, 255, 255],
            accent: [255, 0, 255],
            bench_label: [255, 255, 0],
            outline: [0, 0, 0],
            damage_bar: [255, 80, 80],
            taken_bar: [80, 200, 255],
        }
    }

    pub fn soft() -> Self {
        Self {
            title: [120, 200, 180],
            my_team: [130, 170, 220],
            enemy_team: [230, 130, 110],
            text: [210, 210, 210],
            accent: [240, 200, 120],
            bench_label: [180, 200, 210],
            outline: [20, 20, 20],
            damage_bar: [210, 120, 100],
            taken_bar: [120, 170, 210],
        }
    }
}

impl Default for HudPalette {
    fn default() -> Self {
        Self::classic()
    }
}

/// HUD 字体与配色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudStyle {
    pub title_font_size: i32,
    pub score_font_size: i32,
    pub line_height: i32,
    pub bench_font_size: i32,
    pub palette: HudPalette,
}

impl HudStyle {
    /// 标题行高。
    pub fn title_height(&self) -> i32 {
        self.title_font_size + 10
    }
}

impl Default for HudStyle {
    fn default() -> Self {
        Self {
            title_font_size: 22,
            score_font_size: 20,
            line_height: 24,
            bench_font_size: 18,
            palette: HudPalette::classic(),
        }
    }
}

/// 右键菜单调整字号的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudFontRole {
    Title,
    Score,
    Line,
    Bench,
}

/// 右键菜单可选的配色方案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudPalettePreset {
    Classic,
    HighContrast,
    Soft,
}

impl HudPalettePreset {
    pub fn palette(self) -> HudPalette {
        match self {
            Self::Classic => HudPalette::classic(),
            Self::HighContrast => HudPalette::high_contrast(),
            Self::Soft => HudPalette::soft(),
        }
    }
}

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
    /// HUD1 显示的内容行 (如组黑/选中英雄)。
    pub hud1_lines: Vec<HudRow>,
    /// 双方评分表。
    pub score_sections: Vec<ScoreSection>,

    /// 上一局结构化面板；房间/匹配阶段使用。
    pub last_match_panel: Option<LastMatchPanel>,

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
    /// 海克斯强化面板当前品质的表格。
    pub augment_table: Option<AugmentTable>,
    /// 海克斯强化面板状态/占位文本。
    pub augment_lines: Vec<HudRow>,
    /// 评分表状态提示（加载中 / 加载失败）。
    pub score_notice: Option<String>,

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

    /// HUD 字体与配色。
    pub hud_style: HudStyle,
}

/// HUD1 的一行文本及其展示类别。
#[derive(Debug, Clone, PartialEq)]
pub struct HudRow {
    pub text: String,
    pub kind: HudRowKind,
    /// 行内附加图标（组黑成员头像）。
    pub icons: Vec<GameIcon>,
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
    /// 选中英雄详情。
    ChampionDetail,
    /// 海克斯强化行。
    Augment,
}

/// 单个玩家的评分数据。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScoreRow {
    pub name: String,
    pub champion_id: i64,
    pub champion_name: String,
    pub champion_icon: Option<GameIcon>,
    pub score: Option<f64>,
    pub kda: Option<f64>,
    pub win_rate: Option<f64>,
    pub damage_gold_efficiency: Option<f64>,
    pub champion_win_rate: Option<f64>,
    pub champion_tier: Option<i64>,
    pub failed: bool,
}

impl ScoreRow {
    /// 占位行：尚未拿到战绩。
    pub fn pending(name: &str, champion_id: i64, champion_name: String) -> Self {
        Self {
            name: name.to_owned(),
            champion_id,
            champion_name,
            champion_icon: None,
            score: None,
            kda: None,
            win_rate: None,
            damage_gold_efficiency: None,
            champion_win_rate: None,
            champion_tier: None,
            failed: false,
        }
    }

    /// 加载失败行。
    pub fn failed(name: &str, champion_id: i64, champion_name: String) -> Self {
        Self {
            failed: true,
            ..Self::pending(name, champion_id, champion_name)
        }
    }
}

/// 海克斯强化品质。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AugmentRarity {
    Silver,
    Gold,
    Prismatic,
}

impl AugmentRarity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Silver => "银",
            Self::Gold => "金",
            Self::Prismatic => "彩",
        }
    }
}

/// 海克斯强化面板的一行。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AugmentRow {
    pub name: String,
    pub grade: String,
    pub performance: Option<f64>,
    pub popular: Option<f64>,
}

/// 海克斯强化面板当前品质的表格。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AugmentTable {
    pub rarity: String,
    pub rows: Vec<AugmentRow>,
}

/// 一方玩家的评分区。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScoreSection {
    pub enemy: bool,
    pub rows: Vec<ScoreRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LcuRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
