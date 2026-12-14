//! Akari 评分原子公式：线性映射、理应贡献比与各子分数。

use super::constants;

/// 把 0 当作 1，避免除零。
pub fn no_zero(value: f64) -> f64 {
    if value == 0.0 {
        1.0
    } else {
        value
    }
}

/// 将值限制在 `[min, max]`。
pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.clamp(min, max)
}

/// 把 `value` 从 `[min, max]` 线性映射到 `[0, max_score]`。
pub fn linear_range(value: f64, min: f64, max: f64, max_score: f64) -> f64 {
    ((clamp(value, min, max) - min) / (max - min)) * max_score
}

/// 理应贡献比：个人值占队伍总量的比例相对于均分份额的倍数。
pub fn expected_contribution(value: f64, total: f64, team_size: usize) -> f64 {
    if team_size <= 1 {
        return 0.0;
    }
    value / no_zero(total) * team_size as f64
}

/// 理应贡献比子分数。
pub fn score_expected_contribution(ratio: f64, full_score_ratio: f64, max_score: f64) -> f64 {
    linear_range(
        ratio,
        constants::AKARI_EXPECTED_CONTRIBUTION_BASELINE_RATIO,
        full_score_ratio,
        max_score,
    )
}

/// KDA 子分数，满分 1。
pub fn score_kda(kda: f64) -> f64 {
    let effective = (kda - constants::AKARI_KDA_BASELINE).max(0.0);
    clamp(
        effective.sqrt() * constants::AKARI_KDA_WEIGHT,
        0.0,
        constants::AKARI_KDA_MAX_SCORE,
    )
}

/// 治疗子分数，满分 2。
pub fn score_healing(healing_ratio: f64, team_participant_count: usize) -> f64 {
    let full_score_ratio = if team_participant_count == 1 {
        constants::AKARI_HEALING_SOLO_FULL_SCORE_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO
    } else {
        constants::AKARI_HEALING_FULL_SCORE_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO
    };
    linear_range(
        healing_ratio,
        constants::AKARI_HEALING_MIN_TEAM_AVERAGE_DAMAGE_TAKEN_RATIO,
        full_score_ratio,
        constants::AKARI_HEALING_MAX_SCORE,
    )
}

/// 胜率子分数，胜=1/负=0 映射到 `[0.5, 1]`，满分 1。
pub fn score_win_rate(win_rate: f64) -> f64 {
    linear_range(
        win_rate,
        constants::AKARI_WIN_RATE_BASELINE,
        1.0,
        constants::AKARI_WIN_RATE_WEIGHT,
    )
}

/// 分均补刀子分数，满分 2。
pub fn score_cs_per_minute(cs_per_minute: f64) -> f64 {
    linear_range(
        cs_per_minute,
        constants::AKARI_CS_MIN_SCORE_PER_MINUTE,
        constants::AKARI_CS_FULL_SCORE_PER_MINUTE,
        constants::AKARI_CS_MAX_SCORE,
    )
}

/// 参团率子分数，满分 2。
pub fn score_participation(kill_participation: f64) -> f64 {
    linear_range(
        kill_participation,
        constants::AKARI_PARTICIPATION_MIN_SHARE,
        1.0,
        constants::AKARI_PARTICIPATION_WEIGHT,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        expected_contribution, linear_range, score_cs_per_minute, score_kda, score_win_rate,
    };

    #[test]
    fn linear_range_maps_the_interval() {
        assert!((linear_range(5.0, 5.0, 10.0, 2.0) - 0.0).abs() < f64::EPSILON);
        assert!((linear_range(10.0, 5.0, 10.0, 2.0) - 2.0).abs() < f64::EPSILON);
        assert!((linear_range(7.5, 5.0, 10.0, 2.0) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn expected_contribution_uses_team_share() {
        assert!((expected_contribution(400.0, 1000.0, 5) - 2.0).abs() < f64::EPSILON);
        assert!((expected_contribution(400.0, 1000.0, 1) - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn kda_score_is_capped_and_shifted() {
        assert!((score_kda(2.0) - 0.0).abs() < f64::EPSILON);
        assert!((score_kda(1.0) - 0.0).abs() < f64::EPSILON);
        assert!((score_kda(100.0) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn win_rate_and_cs_scores_match_akari() {
        assert!((score_win_rate(1.0) - 1.0).abs() < f64::EPSILON);
        assert!((score_win_rate(0.0) - 0.0).abs() < f64::EPSILON);
        assert!((score_cs_per_minute(10.0) - 2.0).abs() < f64::EPSILON);
    }
}
