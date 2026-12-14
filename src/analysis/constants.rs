//! 分析阈值与权重，取值与 `LeagueAkari` 保持一致。

/// Akari KDA 起评分。
pub const AKARI_KDA_BASELINE: f64 = 2.0;
/// Akari KDA 分数权重。
pub const AKARI_KDA_WEIGHT: f64 = 3.0 / 7.0;
/// Akari KDA 分数满分。
pub const AKARI_KDA_MAX_SCORE: f64 = 1.0;
/// Akari 胜率基准线。
pub const AKARI_WIN_RATE_BASELINE: f64 = 0.5;
/// Akari 胜率分数权重。
pub const AKARI_WIN_RATE_WEIGHT: f64 = 1.0;
/// Akari 输出分数权重。
pub const AKARI_DAMAGE_WEIGHT: f64 = 3.0;
/// Akari 承伤分数权重。
pub const AKARI_DAMAGE_TAKEN_WEIGHT: f64 = 2.0;
/// Akari 治疗起评分所需的本队平均承伤比例。
pub const AKARI_HEALING_MIN_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO: f64 = 0.2;
/// Akari 多人队伍治疗满分所需的本队平均承伤比例。
pub const AKARI_HEALING_FULL_SCORE_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO: f64 = 1.4;
/// Akari 单人队伍治疗满分所需的本队平均承伤比例。
pub const AKARI_HEALING_SOLO_FULL_SCORE_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO: f64 = 1.0;
/// Akari 治疗分数满分。
pub const AKARI_HEALING_MAX_SCORE: f64 = 2.0;
/// Akari 补刀起评分均补刀。
pub const AKARI_CS_MIN_SCORE_PER_MINUTE: f64 = 5.0;
/// Akari 补刀满分所需分均补刀。
pub const AKARI_CS_FULL_SCORE_PER_MINUTE: f64 = 10.0;
/// Akari 补刀分数满分。
pub const AKARI_CS_MAX_SCORE: f64 = 2.0;
/// Akari 经济分数权重。
pub const AKARI_GOLD_WEIGHT: f64 = 2.0;
/// Akari 参团率起评分。
pub const AKARI_PARTICIPATION_MIN_SHARE: f64 = 0.3;
/// Akari 参团分数满分。
pub const AKARI_PARTICIPATION_WEIGHT: f64 = 2.0;
/// Akari 理应贡献起评分比。
pub const AKARI_EXPECTED_CONTRIBUTION_BASELINE_RATIO: f64 = 1.0;
/// Akari 伤害、承伤、视野满分所需理应贡献比。
pub const AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO: f64 = 2.0;
/// Akari 经济满分所需理应贡献比。
pub const AKARI_GOLD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO: f64 = 1.5;
/// Akari 视野分数满分。
pub const AKARI_VISION_MAX_SCORE: f64 = 2.0;
/// Akari 单局/聚合总分满分。
pub const AKARI_MAX_SCORE: f64 = 17.0;

/// 聚合计分「超凡」阈值。
pub const AGGREGATE_AKARI_OUTSTANDING_THRESHOLD: f64 = 6.5;
/// 聚合计分「超凡」最小样本数。
pub const AGGREGATE_AKARI_OUTSTANDING_MIN_COUNT: usize = 5;
/// 聚合计分「通天代」阈值。
pub const AGGREGATE_AKARI_EXTRAORDINARY_THRESHOLD: f64 = 8.0;
/// 聚合计分「通天代」最小样本数。
pub const AGGREGATE_AKARI_EXTRAORDINARY_MIN_COUNT: usize = 8;

/// 预组队推断的默认同队场次阈值。
pub const PREMADE_DEFAULT_THRESHOLD: usize = 5;
/// 默认拉取的历史战绩场次。
pub const DEFAULT_HISTORY_COUNT: usize = 20;

/// 胜率队最少人数。
pub const WIN_RATE_TEAM_MIN_SIZE: usize = 3;
/// 胜率队高胜率成员的最少场次。
pub const WIN_RATE_TEAM_MIN_MATCHES: usize = 13;
/// 胜率队其他成员的平均连胜要求。
pub const WIN_RATE_TEAM_OTHER_MEMBER_WIN_STREAK: f64 = 4.0;
/// 胜率队高胜率阈值。
pub const WIN_RATE_TEAM_MIN_WIN_RATE: f64 = 0.9;
/// 败率队最少人数。
pub const LOSS_RATE_TEAM_MIN_SIZE: usize = 2;
/// 败率队成员的最少场次。
pub const LOSS_RATE_TEAM_MIN_MATCHES: usize = 2;
/// 败率队最高胜率阈值。
pub const LOSS_RATE_TEAM_MAX_WIN_RATE: f64 = 0.25;
