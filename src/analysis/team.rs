//! 队伍聚合与胜率队/败率队判定。

use super::constants;
use super::player::PlayerAnalysis;
use super::scoring::no_zero;

/// 一支队伍的聚合分析。
#[derive(Debug, Clone, Copy, Default)]
pub struct TeamAnalysis {
    pub avg_win_rate: f64,
    pub wins: usize,
    pub losses: usize,
    pub games: usize,
    pub kills: f64,
    pub deaths: f64,
    pub assists: f64,
    pub avg_kda: f64,
    pub avg_akari_score: f64,
    pub akari_score_cv: f64,
    pub akari_score_bsi: f64,
}

/// 预组队的队伍类型标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamTag {
    WinRateTeam,
    LossRateTeam,
}

fn standardize(values: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let range = max - min;
    if range == 0.0 {
        return vec![0.0; values.len()];
    }
    values.iter().map(|value| (value - min) / range).collect()
}

fn coefficient_of_variation(values: &[f64]) -> f64 {
    if values.is_empty() {
        return -1.0;
    }
    let mean = values.iter().copied().sum::<f64>() / values.len() as f64;
    if mean == 0.0 {
        return -1.0;
    }
    let variance = values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    variance.sqrt() / mean
}

/// 汇总一支队伍；无玩家时返回 `None`。
pub fn analyze_team(players: &[&PlayerAnalysis]) -> Option<TeamAnalysis> {
    if players.is_empty() {
        return None;
    }
    let kills = players.iter().map(|player| player.kills).sum::<f64>();
    let deaths = players.iter().map(|player| player.deaths).sum::<f64>();
    let assists = players.iter().map(|player| player.assists).sum::<f64>();
    let wins = players.iter().map(|player| player.wins).sum::<usize>();
    let losses = players.iter().map(|player| player.losses).sum::<usize>();
    let games = players.iter().map(|player| player.count).sum::<usize>();
    let akari_total = players.iter().map(|player| player.akari.total).sum::<f64>();
    let cv = coefficient_of_variation(&standardize(
        &players
            .iter()
            .map(|player| player.akari.total)
            .collect::<Vec<_>>(),
    ));
    let avg_akari_score = akari_total / players.len() as f64;

    Some(TeamAnalysis {
        avg_win_rate: wins as f64 / no_zero(games as f64),
        wins,
        losses,
        games,
        kills,
        deaths,
        assists,
        avg_kda: (kills + assists) / no_zero(deaths),
        avg_akari_score,
        akari_score_cv: cv,
        akari_score_bsi: avg_akari_score / no_zero(1.0 + cv),
    })
}

/// 判定一个预组队分组是否命中胜率队/败率队。
pub fn classify_group(group: &[&PlayerAnalysis]) -> Vec<TeamTag> {
    let mut tags = Vec::new();

    if group.len() >= constants::WIN_RATE_TEAM_MIN_SIZE {
        let mut has_high_win_rate_member = false;
        let mut other_members_win_streak = 0.0;
        for player in group {
            if !has_high_win_rate_member
                && player.win_rate >= constants::WIN_RATE_TEAM_MIN_WIN_RATE
                && player.count >= constants::WIN_RATE_TEAM_MIN_MATCHES
            {
                has_high_win_rate_member = true;
            } else {
                other_members_win_streak += player.winning_streak as f64;
            }
        }
        let other_member_count = group.len() - 1;
        if has_high_win_rate_member
            && other_members_win_streak / other_member_count as f64
                >= constants::WIN_RATE_TEAM_OTHER_MEMBER_WIN_STREAK
        {
            tags.push(TeamTag::WinRateTeam);
        }
    }

    if group.len() >= constants::LOSS_RATE_TEAM_MIN_SIZE
        && group.iter().all(|player| {
            player.count >= constants::LOSS_RATE_TEAM_MIN_MATCHES
                && player.win_rate <= constants::LOSS_RATE_TEAM_MAX_WIN_RATE
        })
    {
        tags.push(TeamTag::LossRateTeam);
    }

    tags
}

#[cfg(test)]
mod tests {
    use super::{analyze_team, classify_group, TeamTag};
    use crate::analysis::player::{AkariScore, PlayerAnalysis};

    fn player(win_rate: f64, count: usize, streak: usize) -> PlayerAnalysis {
        PlayerAnalysis {
            win_rate,
            count,
            winning_streak: streak,
            akari: AkariScore {
                total: 8.0,
                ..AkariScore::default()
            },
            ..PlayerAnalysis::default()
        }
    }

    #[test]
    fn team_analysis_aggregates_counters() {
        let first = PlayerAnalysis {
            kills: 10.0,
            deaths: 5.0,
            assists: 20.0,
            wins: 3,
            losses: 2,
            count: 5,
            akari: AkariScore {
                total: 8.0,
                ..AkariScore::default()
            },
            ..PlayerAnalysis::default()
        };
        let second = PlayerAnalysis {
            kills: 5.0,
            deaths: 5.0,
            assists: 10.0,
            wins: 2,
            losses: 3,
            count: 5,
            akari: AkariScore {
                total: 8.0,
                ..AkariScore::default()
            },
            ..PlayerAnalysis::default()
        };
        let team = analyze_team(&[&first, &second]).expect("应有队伍分析");
        assert_eq!(team.games, 10);
        assert!((team.avg_kda - 4.5).abs() < f64::EPSILON);
        assert!((team.avg_akari_score - 8.0).abs() < f64::EPSILON);
    }

    #[test]
    fn detects_win_rate_team() {
        let high = player(0.95, 20, 0);
        let second = player(0.5, 20, 5);
        let third = player(0.4, 20, 5);
        let tags = classify_group(&[&high, &second, &third]);
        assert!(tags.contains(&TeamTag::WinRateTeam));
    }

    #[test]
    fn detects_loss_rate_team() {
        let first = player(0.2, 10, 0);
        let second = player(0.1, 10, 0);
        let tags = classify_group(&[&first, &second]);
        assert!(tags.contains(&TeamTag::LossRateTeam));
    }

    #[test]
    fn two_person_group_is_not_a_win_rate_team() {
        let high = player(0.95, 20, 0);
        let other = player(0.5, 20, 9);
        let tags = classify_group(&[&high, &other]);
        assert!(!tags.contains(&TeamTag::WinRateTeam));
    }
}
