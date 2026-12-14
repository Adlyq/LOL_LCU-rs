//! 英雄先知 (Prophet) 评分系统
//! 移植自：https://github.com/real-web-world/hh-lol-prophet

use crate::lcu::dto::MatchData;

// ── 常量配置 ─────────────────────────────────────────────────────

// (已移除旧的 hh-lol-prophet 常量)

pub fn get_grade_name(score: f64) -> &'static str {
    // 适配 AkariScore 标准 (通常总分在 15-45 之间)
    if score >= 35.0 {
        "通天代"
    } else if score >= 31.0 {
        "小代"
    } else if score >= 27.0 {
        "上等马"
    } else if score >= 23.0 {
        "中等马"
    } else if score >= 19.0 {
        "下等马"
    } else if score >= 15.0 {
        "纯牛马"
    } else {
        "没有马"
    }
}

// ── 数据模型 ─────────────────────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct PlayerPerformance {
    pub puuid: String,
    pub name: String,
    pub score: f64,
    pub avg_kda: f64,
    pub win_rate: f64,
    pub count: usize,
}

/// `AkariScore` 分项数据。
#[derive(Debug, Default, Clone)]
pub struct AkariScore {
    pub kda_score: f64,
    pub win_rate_score: f64,
    pub dmg_score: f64,
    pub dmg_taken_score: f64,
    pub cs_score: f64,
    pub gold_score: f64,
    pub participation_score: f64,
    pub total: f64,
}

// ── 核心逻辑 ─────────────────────────────────────────────────────

/// 计算基于 `LeagueAkari` 详细对局数据的评分。
///
/// 要求 `matches` 是对局详情（含 `participantIdentities` 与 `participants.stats`）。
pub fn calculate_akari_score(self_puuid: &str, matches: &[MatchData]) -> Option<AkariScore> {
    if matches.is_empty() {
        return None;
    }

    let mut total_kda = 0.0;
    let mut wins = 0.0;
    let mut total_dmg_share_to_top = 0.0;
    let mut total_dmg_taken_share_to_top = 0.0;
    let mut total_cs_per_min = 0.0;
    let mut total_gold_share_to_top = 0.0;
    let mut total_participation_rate = 0.0;
    let mut valid_count = 0;

    for game in matches {
        let participants = &game.participants;
        let identities = game.participant_identities.as_ref()?;
        let participant_id = identities
            .iter()
            .find(|identity| identity.player.puuid.as_deref() == Some(self_puuid))?
            .participant_id;
        let me = participants
            .iter()
            .find(|participant| participant.participant_id == participant_id)?;
        let my_team_id = me.team_id?;
        let my_stats = &me.stats;
        let duration = game.game_duration.unwrap_or(1.0);

        let mut max_dmg: f64 = 0.0;
        let mut max_dmg_taken: f64 = 0.0;
        let mut max_gold: f64 = 0.0;
        let mut team_kills: f64 = 0.0;

        for participant in participants {
            if participant.team_id != Some(my_team_id) {
                continue;
            }
            let stats = &participant.stats;
            max_dmg = max_dmg.max(stats.total_damage_dealt_to_champions);
            max_dmg_taken = max_dmg_taken.max(stats.total_damage_taken);
            max_gold = max_gold.max(stats.gold_earned);
            team_kills += stats.kills;
        }

        let cs = my_stats.total_minions_killed + my_stats.neutral_minions_killed;
        total_kda += (my_stats.kills + my_stats.assists) / my_stats.deaths.max(1.0);
        if my_stats.win {
            wins += 1.0;
        }
        total_dmg_share_to_top += my_stats.total_damage_dealt_to_champions / max_dmg.max(1.0);
        total_dmg_taken_share_to_top += my_stats.total_damage_taken / max_dmg_taken.max(1.0);
        total_gold_share_to_top += my_stats.gold_earned / max_gold.max(1.0);
        total_cs_per_min += cs / (duration / 60.0).max(1.0);
        total_participation_rate += (my_stats.kills + my_stats.assists) / team_kills.max(1.0);

        valid_count += 1;
    }

    if valid_count == 0 {
        return None;
    }

    let avg_count = valid_count as f64;
    let avg_kda = total_kda / avg_count;
    let win_rate = wins / avg_count;
    let avg_dmg_share = total_dmg_share_to_top / avg_count;
    let avg_dmg_taken_share = total_dmg_taken_share_to_top / avg_count;
    let avg_cs_per_min = total_cs_per_min / avg_count;
    let avg_gold_share = total_gold_share_to_top / avg_count;
    let avg_participation = total_participation_rate / avg_count;

    // LeagueAkari 公式核心
    let kda_score = avg_kda.sqrt() * 1.44;
    let win_rate_score = (win_rate - 0.5) * 4.0;
    let dmg_score = avg_dmg_share * 10.0;
    let dmg_taken_score = avg_dmg_taken_share * 8.0;
    let cs_score = avg_cs_per_min * (0.04 * avg_cs_per_min).clamp(0.1, 0.4);
    let gold_score = avg_gold_share * 4.0;
    let participation_score = avg_participation * 4.0;

    let total = kda_score
        + win_rate_score
        + dmg_score
        + dmg_taken_score
        + cs_score
        + gold_score
        + participation_score;

    Some(AkariScore {
        kda_score,
        win_rate_score,
        dmg_score,
        dmg_taken_score,
        cs_score,
        gold_score,
        participation_score,
        total,
    })
}

/// 兼容接口：计算评分。详细数据使用 `AkariScore`，摘要数据退化为 KDA + 胜率。
pub fn calculate_player_rating(puuid: &str, matches: &[MatchData]) -> Option<PlayerPerformance> {
    if matches.is_empty() {
        return None;
    }

    let is_detailed = matches
        .iter()
        .all(|game| game.participant_identities.is_some());

    if is_detailed {
        if let Some(akari) = calculate_akari_score(puuid, matches) {
            let mut total_kda = 0.0;
            let mut wins = 0.0;
            let mut count = 0usize;
            for game in matches {
                let Some(stats) = game.stats_for(puuid) else {
                    continue;
                };
                total_kda += (stats.kills + stats.assists) / stats.deaths.max(1.0);
                if stats.win {
                    wins += 1.0;
                }
                count += 1;
            }
            if count == 0 {
                return None;
            }
            return Some(PlayerPerformance {
                puuid: puuid.to_owned(),
                name: String::new(),
                score: akari.total,
                avg_kda: total_kda / count as f64,
                win_rate: wins / count as f64,
                count,
            });
        }
    }

    let mut total_kda = 0.0;
    let mut wins = 0.0;
    let mut count = 0usize;
    for game in matches {
        let Some(stats) = game.first_stats() else {
            continue;
        };
        total_kda += (stats.kills + stats.assists) / stats.deaths.max(1.0);
        if stats.win {
            wins += 1.0;
        }
        count += 1;
    }
    if count == 0 {
        return None;
    }

    let avg_kda = total_kda / count as f64;
    let win_rate = wins / count as f64;
    let kda_score = avg_kda.sqrt() * 1.44;
    let win_rate_score = (win_rate - 0.5) * 4.0;
    // 为缺失字段补齐一个合理的平均值分（假设中等马）
    let score = kda_score + win_rate_score + 15.0;

    Some(PlayerPerformance {
        puuid: puuid.to_owned(),
        name: String::new(),
        score,
        avg_kda,
        win_rate,
        count,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{calculate_player_rating, get_grade_name};
    use crate::lcu::dto::MatchData;

    #[test]
    fn grade_thresholds_match_the_documented_bands() {
        assert_eq!(get_grade_name(35.0), "通天代", "35 分应为通天代");
        assert_eq!(get_grade_name(31.0), "小代", "31 分应为小代");
        assert_eq!(get_grade_name(27.0), "上等马", "27 分应为上等马");
        assert_eq!(get_grade_name(23.0), "中等马", "23 分应为中等马");
        assert_eq!(get_grade_name(19.0), "下等马", "19 分应为下等马");
        assert_eq!(get_grade_name(15.0), "纯牛马", "15 分应为纯牛马");
        assert_eq!(get_grade_name(14.9), "没有马", "低于 15 分应为没有马");
    }

    #[test]
    fn rates_a_detailed_match() {
        let payload = json!({
            "gameDuration": 1800.0,
            "participants": [
                {
                    "participantId": 1,
                    "teamId": 100,
                    "stats": {
                        "kills": 5,
                        "deaths": 2,
                        "assists": 7,
                        "win": true,
                        "totalDamageDealtToChampions": 20000.0,
                        "totalDamageTaken": 15000.0,
                        "goldEarned": 12000.0,
                        "totalMinionsKilled": 180.0,
                        "neutralMinionsKilled": 10.0
                    }
                },
                {
                    "participantId": 2,
                    "teamId": 100,
                    "stats": { "kills": 1, "deaths": 3, "assists": 4 }
                },
                {
                    "participantId": 3,
                    "teamId": 200,
                    "stats": { "kills": 2, "deaths": 4, "assists": 2 }
                }
            ],
            "participantIdentities": [
                { "participantId": 1, "player": { "puuid": "me" } },
                { "participantId": 2, "player": { "puuid": "ally" } },
                { "participantId": 3, "player": { "puuid": "enemy" } }
            ]
        });
        let game: MatchData =
            serde_json::from_value(payload).expect("详细战绩应能解析为 MatchData");

        let rating = calculate_player_rating("me", &[game]).expect("应能计算评分");

        assert!(rating.score > 0.0, "详细评分应为正数");
        assert_eq!(rating.count, 1, "应统计一场对局");
        assert_eq!(rating.win_rate, 1.0, "该场为胜利");
    }
}
