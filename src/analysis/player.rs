//! 单局摘要、Akari 评分与玩家聚合分析。

use crate::lcu::dto::{MatchData, MatchParticipant};

use super::{constants, scoring};

/// 单局中某名玩家与队伍相关的派生值。
#[derive(Debug, Clone, Copy, Default)]
pub struct SingleSummary {
    pub win: bool,
    pub kda: f64,
    pub kills: f64,
    pub deaths: f64,
    pub assists: f64,
    pub team_participant_count: usize,
    pub champion_damage_ratio_to_expected_contribution: f64,
    pub damage_taken_ratio_to_expected_contribution: f64,
    pub healing_ratio_to_team_average_damage_taken: f64,
    pub cs_per_minute: f64,
    pub gold_ratio_to_expected_contribution: f64,
    pub kill_participation: f64,
    pub vision_score_ratio_to_expected_contribution: f64,
    pub damage_gold_efficiency: f64,
}

/// Akari 分项评分。
#[derive(Debug, Clone, Copy, Default)]
pub struct AkariScore {
    pub kda: f64,
    pub win_rate: f64,
    pub damage: f64,
    pub damage_taken: f64,
    pub healing: f64,
    pub cs: f64,
    pub gold: f64,
    pub participation: f64,
    pub vision: f64,
    pub total: f64,
}

/// 单个玩家的聚合分析结果。
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "超凡与通天代是聚合计分彼此独立的两个标签"
)]
pub struct PlayerAnalysis {
    pub puuid: String,
    pub count: usize,
    pub kills: f64,
    pub deaths: f64,
    pub assists: f64,
    pub avg_kda: f64,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    pub winning_streak: usize,
    pub losing_streak: usize,
    pub avg_damage_gold_efficiency: f64,
    pub akari: AkariScore,
    pub outstanding: bool,
    pub extraordinary: bool,
}

/// 计算单局摘要；缺少身份或统计时返回 `None`。
pub fn single_summary(puuid: &str, game: &MatchData) -> Option<SingleSummary> {
    let me = game.participant_for(puuid)?;
    let team_id = me.team_id;
    let team: Vec<&MatchParticipant> = game
        .participants
        .iter()
        .filter(|participant| participant.team_id == team_id)
        .collect();
    let team_size = team.len();
    if team_size == 0 {
        return None;
    }

    let stats = &me.stats;
    let team_total_damage: f64 = team
        .iter()
        .map(|participant| participant.stats.total_damage_dealt_to_champions)
        .sum();
    let team_total_damage_taken: f64 = team
        .iter()
        .map(|participant| participant.stats.total_damage_taken)
        .sum();
    let team_total_gold: f64 = team
        .iter()
        .map(|participant| participant.stats.gold_earned)
        .sum();
    let team_total_vision: f64 = team
        .iter()
        .map(|participant| participant.stats.vision_score)
        .sum();
    let team_total_kills: f64 = team.iter().map(|participant| participant.stats.kills).sum();
    let team_average_damage_taken = team_total_damage_taken / scoring::no_zero(team_size as f64);

    let cs = stats.total_minions_killed + stats.neutral_minions_killed;
    let duration_minutes = game.game_duration.unwrap_or(0.0) / 60.0;
    let cs_per_minute = if duration_minutes > 0.0 {
        cs / duration_minutes
    } else {
        0.0
    };

    Some(SingleSummary {
        win: stats.win,
        kda: (stats.kills + stats.assists) / scoring::no_zero(stats.deaths),
        kills: stats.kills,
        deaths: stats.deaths,
        assists: stats.assists,
        team_participant_count: team_size,
        champion_damage_ratio_to_expected_contribution: scoring::expected_contribution(
            stats.total_damage_dealt_to_champions,
            team_total_damage,
            team_size,
        ),
        damage_taken_ratio_to_expected_contribution: scoring::expected_contribution(
            stats.total_damage_taken,
            team_total_damage_taken,
            team_size,
        ),
        healing_ratio_to_team_average_damage_taken: stats.total_heal
            / scoring::no_zero(team_average_damage_taken),
        cs_per_minute,
        gold_ratio_to_expected_contribution: scoring::expected_contribution(
            stats.gold_earned,
            team_total_gold,
            team_size,
        ),
        kill_participation: (stats.kills + stats.assists) / scoring::no_zero(team_total_kills),
        vision_score_ratio_to_expected_contribution: scoring::expected_contribution(
            stats.vision_score,
            team_total_vision,
            team_size,
        ),
        damage_gold_efficiency: stats.total_damage_dealt_to_champions
            / scoring::no_zero(stats.gold_earned),
    })
}

/// 单局 Akari 评分，满分 17。
pub fn single_akari(summary: &SingleSummary) -> AkariScore {
    let kda = scoring::score_kda(summary.kda);
    let win_rate = scoring::score_win_rate(if summary.win { 1.0 } else { 0.0 });
    let damage = scoring::score_expected_contribution(
        summary.champion_damage_ratio_to_expected_contribution,
        constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
        constants::AKARI_DAMAGE_WEIGHT,
    );
    let damage_taken = scoring::score_expected_contribution(
        summary.damage_taken_ratio_to_expected_contribution,
        constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
        constants::AKARI_DAMAGE_TAKEN_WEIGHT,
    );
    let healing = scoring::score_healing(
        summary.healing_ratio_to_team_average_damage_taken,
        summary.team_participant_count,
    );
    let cs = scoring::score_cs_per_minute(summary.cs_per_minute);
    let gold = scoring::score_expected_contribution(
        summary.gold_ratio_to_expected_contribution,
        constants::AKARI_GOLD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
        constants::AKARI_GOLD_WEIGHT,
    );
    let participation = scoring::score_participation(summary.kill_participation);
    let vision = scoring::score_expected_contribution(
        summary.vision_score_ratio_to_expected_contribution,
        constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
        constants::AKARI_VISION_MAX_SCORE,
    );

    AkariScore {
        kda,
        win_rate,
        damage,
        damage_taken,
        healing,
        cs,
        gold,
        participation,
        vision,
        total: kda
            + win_rate
            + damage
            + damage_taken
            + healing
            + cs
            + gold
            + participation
            + vision,
    }
}

fn average(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().copied().sum::<f64>() / values.len() as f64
}

fn streaks(summaries: &[SingleSummary]) -> (usize, usize) {
    let mut winning = 0;
    let mut losing = 0;
    for summary in summaries {
        if summary.win {
            if losing > 0 {
                break;
            }
            winning += 1;
        } else {
            if winning > 0 {
                break;
            }
            losing += 1;
        }
    }
    (winning, losing)
}

/// 聚合一个玩家的多局战绩；`games` 按最新在前排序。
pub fn analyze_player(puuid: &str, games: &[MatchData]) -> Option<PlayerAnalysis> {
    let summaries: Vec<SingleSummary> = games
        .iter()
        .filter_map(|game| single_summary(puuid, game))
        .collect();
    if summaries.is_empty() {
        return None;
    }

    let count = summaries.len();
    let kills: f64 = summaries.iter().map(|summary| summary.kills).sum();
    let deaths: f64 = summaries.iter().map(|summary| summary.deaths).sum();
    let assists: f64 = summaries.iter().map(|summary| summary.assists).sum();
    let wins = summaries.iter().filter(|summary| summary.win).count();
    let losses = count - wins;
    let avg_kda = (kills + assists) / scoring::no_zero(deaths);
    let win_rate = wins as f64 / scoring::no_zero(count as f64);
    let (winning_streak, losing_streak) = streaks(&summaries);
    let avg_damage_gold_efficiency = average(
        &summaries
            .iter()
            .map(|summary| summary.damage_gold_efficiency)
            .collect::<Vec<_>>(),
    );

    let kda_score = scoring::score_kda(avg_kda);
    let win_rate_score = scoring::score_win_rate(win_rate);
    let damage = average(
        &summaries
            .iter()
            .map(|summary| {
                scoring::score_expected_contribution(
                    summary.champion_damage_ratio_to_expected_contribution,
                    constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
                    constants::AKARI_DAMAGE_WEIGHT,
                )
            })
            .collect::<Vec<_>>(),
    );
    let damage_taken = average(
        &summaries
            .iter()
            .map(|summary| {
                scoring::score_expected_contribution(
                    summary.damage_taken_ratio_to_expected_contribution,
                    constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
                    constants::AKARI_DAMAGE_TAKEN_WEIGHT,
                )
            })
            .collect::<Vec<_>>(),
    );
    let healing = average(
        &summaries
            .iter()
            .map(|summary| {
                scoring::score_healing(
                    summary.healing_ratio_to_team_average_damage_taken,
                    summary.team_participant_count,
                )
            })
            .collect::<Vec<_>>(),
    );
    let cs = average(
        &summaries
            .iter()
            .map(|summary| scoring::score_cs_per_minute(summary.cs_per_minute))
            .collect::<Vec<_>>(),
    );
    let gold = average(
        &summaries
            .iter()
            .map(|summary| {
                scoring::score_expected_contribution(
                    summary.gold_ratio_to_expected_contribution,
                    constants::AKARI_GOLD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
                    constants::AKARI_GOLD_WEIGHT,
                )
            })
            .collect::<Vec<_>>(),
    );
    let participation = average(
        &summaries
            .iter()
            .map(|summary| scoring::score_participation(summary.kill_participation))
            .collect::<Vec<_>>(),
    );
    let vision = average(
        &summaries
            .iter()
            .map(|summary| {
                scoring::score_expected_contribution(
                    summary.vision_score_ratio_to_expected_contribution,
                    constants::AKARI_STANDARD_EXPECTED_CONTRIBUTION_FULL_SCORE_RATIO,
                    constants::AKARI_VISION_MAX_SCORE,
                )
            })
            .collect::<Vec<_>>(),
    );

    let total = kda_score
        + win_rate_score
        + damage
        + damage_taken
        + healing
        + cs
        + gold
        + participation
        + vision;

    Some(PlayerAnalysis {
        puuid: puuid.to_owned(),
        count,
        kills,
        deaths,
        assists,
        avg_kda,
        wins,
        losses,
        win_rate,
        winning_streak,
        losing_streak,
        avg_damage_gold_efficiency,
        akari: AkariScore {
            kda: kda_score,
            win_rate: win_rate_score,
            damage,
            damage_taken,
            healing,
            cs,
            gold,
            participation,
            vision,
            total,
        },
        outstanding: total >= constants::AGGREGATE_AKARI_OUTSTANDING_THRESHOLD
            && count >= constants::AGGREGATE_AKARI_OUTSTANDING_MIN_COUNT,
        extraordinary: total >= constants::AGGREGATE_AKARI_EXTRAORDINARY_THRESHOLD
            && count >= constants::AGGREGATE_AKARI_EXTRAORDINARY_MIN_COUNT,
    })
}

/// 把 Akari 总分映射为 HUD 展示用的称号。
pub fn grade_name(total: f64) -> &'static str {
    if total >= 11.0 {
        "通天代"
    } else if total >= 9.5 {
        "小代"
    } else if total >= 8.0 {
        "上等马"
    } else if total >= 6.5 {
        "中等马"
    } else if total >= 5.0 {
        "下等马"
    } else if total >= 3.5 {
        "纯牛马"
    } else {
        "没有马"
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{analyze_player, grade_name, single_summary};
    use crate::lcu::dto::MatchData;

    fn sample_game() -> MatchData {
        let payload = json!({
            "gameId": 100,
            "gameDuration": 1800.0,
            "participants": [
                {
                    "participantId": 1,
                    "teamId": 100,
                    "stats": {
                        "kills": 5, "deaths": 2, "assists": 7, "win": true,
                        "totalDamageDealtToChampions": 20000.0,
                        "totalDamageTaken": 15000.0,
                        "goldEarned": 12000.0,
                        "totalMinionsKilled": 180.0,
                        "neutralMinionsKilled": 10.0,
                        "totalHeal": 2000.0,
                        "visionScore": 20.0
                    }
                },
                {
                    "participantId": 2,
                    "teamId": 100,
                    "stats": {
                        "kills": 3, "deaths": 4, "assists": 8, "win": true,
                        "totalDamageDealtToChampions": 18000.0,
                        "totalDamageTaken": 20000.0,
                        "goldEarned": 11000.0,
                        "totalMinionsKilled": 150.0,
                        "visionScore": 10.0
                    }
                },
                {
                    "participantId": 3,
                    "teamId": 200,
                    "stats": { "kills": 2, "deaths": 4, "assists": 2, "win": false }
                }
            ],
            "participantIdentities": [
                { "participantId": 1, "player": { "puuid": "me" } },
                { "participantId": 2, "player": { "puuid": "ally" } },
                { "participantId": 3, "player": { "puuid": "enemy" } }
            ]
        });
        serde_json::from_value(payload).expect("示例战绩应能解析")
    }

    #[test]
    fn single_summary_uses_expected_contribution() {
        let game = sample_game();
        let summary = single_summary("me", &game).expect("应能找到自己");
        assert_eq!(summary.team_participant_count, 2, "同队人数应为 2");
        assert!((summary.kda - 6.0).abs() < f64::EPSILON, "KDA 应为 6");
        assert!(
            (summary.champion_damage_ratio_to_expected_contribution - 2.0 * 20000.0 / 38000.0)
                .abs()
                < 1e-9,
            "伤害理应贡献比应基于队内占比"
        );
        assert!(summary.cs_per_minute > 6.0, "分均补刀应大于 6");
    }

    #[test]
    fn analyze_player_aggregates_akari() {
        let game = sample_game();
        let analysis = analyze_player("me", &[game]).expect("应能聚合");
        assert_eq!(analysis.count, 1);
        assert_eq!(analysis.wins, 1);
        assert!((analysis.win_rate - 1.0).abs() < f64::EPSILON);
        assert!(analysis.akari.total > 0.0, "总分应为正");
        assert!(analysis.akari.total <= 17.0 + 1e-9, "总分不应超过满分");
    }

    #[test]
    fn grade_names_are_ordered() {
        assert_eq!(grade_name(12.0), "通天代");
        assert_eq!(grade_name(7.0), "中等马");
        assert_eq!(grade_name(0.0), "没有马");
    }
}
