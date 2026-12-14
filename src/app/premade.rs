//! 预组队（几黑）分析与队伍摘要。
//!
//! 推断算法在 [`crate::analysis::premade`]，本模块负责从 LCU 会话提取队伍、
//! 把历史战绩整理成「同队对局」，并把分析结果排版成 HUD 文本。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::mem;

use crate::analysis::player::PlayerAnalysis;
use crate::analysis::team::{TeamAnalysis, TeamTag};
use crate::analysis::{premade as premade_analysis, team as team_analysis};
use crate::lcu::dto::{
    ChampSelectPlayer, ChampSelectSession, GameflowPlayer, GameflowSession, MatchData,
};

// ── 公共类型 ──────────────────────────────────────────────────────

/// 单支队伍的预组队分析结果。
#[derive(Debug, Clone, Default)]
pub struct TeamPremade {
    pub team_name: String,
    pub groups: Vec<PremadeGroup>,
    pub summary: Option<TeamAnalysis>,
}

/// 一组预组队玩家。
#[derive(Debug, Clone)]
pub struct PremadeGroup {
    pub summoner_names: Vec<String>,
    /// 与 `summoner_names` 对齐的英雄 ID，0 表示未知。
    pub champion_ids: Vec<i64>,
    pub times: usize,
    pub tags: Vec<TeamTag>,
}

/// 单个玩家的唯一标识与展示名。
#[derive(Debug, Clone)]
pub struct PlayerInfo {
    pub puuid: String,
    pub display_name: String,
    pub champion_id: Option<i64>,
}

/// 一局对局中双方的阵容快照。
#[derive(Debug, Clone, Default)]
pub struct TeamSnapshot {
    pub my_team: Vec<PlayerInfo>,
    pub their_team: Vec<PlayerInfo>,
    pub my_side: Option<u32>,
    pub their_side: Option<u32>,
}

// ── 分析入口 ──────────────────────────────────────────────────────

/// 把多个玩家的战绩整理为「同队对局」：`(gameId, 同队 PUUID)`。
///
/// 同一局会在每个参与者的战绩里出现，按 `(gameId, 同队玩家)` 去重。
pub fn collect_team_matches(
    histories: &HashMap<String, Vec<MatchData>>,
) -> Vec<(i64, Vec<String>)> {
    let mut seen: HashSet<(i64, Vec<String>)> = HashSet::new();
    let mut matches = Vec::new();
    let mut summary_winners: HashMap<i64, HashSet<String>> = HashMap::new();
    let mut summary_losers: HashMap<i64, HashSet<String>> = HashMap::new();

    for (puuid, games) in histories {
        for game in games {
            let Some(game_id) = game.game_id else {
                continue;
            };
            if game
                .game_duration
                .is_some_and(|duration| duration > 0.0 && duration < 300.0)
            {
                continue;
            }

            if game.participants.len() <= 1 {
                let Some(me) = game.participant_for(puuid) else {
                    continue;
                };
                let bucket = if me.stats.win {
                    &mut summary_winners
                } else {
                    &mut summary_losers
                };
                bucket.entry(game_id).or_default().insert(puuid.clone());
                continue;
            }

            let identity_puuids: HashMap<i64, String> = game
                .participant_identities
                .as_ref()
                .map_or_else(HashMap::new, |identities| {
                    identities
                        .iter()
                        .filter_map(|identity| {
                            identity
                                .player
                                .puuid
                                .as_ref()
                                .map(|puuid| (identity.participant_id, puuid.clone()))
                        })
                        .collect()
                });

            let mut by_team: HashMap<i64, Vec<String>> = HashMap::new();
            for participant in &game.participants {
                let Some(team_id) = participant.team_id else {
                    continue;
                };
                let puuid = participant
                    .puuid
                    .clone()
                    .or_else(|| identity_puuids.get(&participant.participant_id).cloned());
                let Some(puuid) = puuid else {
                    continue;
                };
                by_team.entry(team_id).or_default().push(puuid);
            }

            for mut members in by_team.into_values() {
                if members.len() < 2 {
                    continue;
                }
                members.sort();
                if seen.insert((game_id, members.clone())) {
                    matches.push((game_id, members));
                }
            }
        }
    }

    for (game_id, winners) in summary_winners {
        push_summary_group(&mut matches, &mut seen, game_id, winners);
    }
    for (game_id, losers) in summary_losers {
        push_summary_group(&mut matches, &mut seen, game_id, losers);
    }

    matches
}

fn push_summary_group(
    matches: &mut Vec<(i64, Vec<String>)>,
    seen: &mut HashSet<(i64, Vec<String>)>,
    game_id: i64,
    group: HashSet<String>,
) {
    if group.len() < 2 {
        return;
    }
    let mut members: Vec<String> = group.into_iter().collect();
    members.sort();
    if seen.insert((game_id, members.clone())) {
        matches.push((game_id, members));
    }
}

/// 推断双方预组队，并汇总队伍数据。
pub fn analyze_teams(
    my_team: &[PlayerInfo],
    their_team: &[PlayerInfo],
    histories: &HashMap<String, Vec<MatchData>>,
    analyses: &HashMap<String, PlayerAnalysis>,
    threshold: usize,
) -> (TeamPremade, TeamPremade) {
    let mut players: Vec<String> = my_team
        .iter()
        .chain(their_team.iter())
        .map(|player| player.puuid.clone())
        .collect();
    players.sort();
    players.dedup();

    let matches = collect_team_matches(histories);
    let inferred = premade_analysis::infer_premade(&matches, &players, threshold);

    let build = |team: &[PlayerInfo], team_name: &str| -> TeamPremade {
        let members: HashSet<&str> = team.iter().map(|player| player.puuid.as_str()).collect();
        let mut groups = Vec::new();
        for group in &inferred {
            if !group
                .players
                .iter()
                .all(|puuid| members.contains(puuid.as_str()))
            {
                continue;
            }
            let mut summoner_names = Vec::new();
            let mut champion_ids = Vec::new();
            for puuid in &group.players {
                if let Some(player) = team.iter().find(|player| &player.puuid == puuid) {
                    summoner_names.push(player.display_name.clone());
                    champion_ids.push(player.champion_id.unwrap_or(0));
                } else {
                    summoner_names.push(puuid[..8.min(puuid.len())].to_owned());
                    champion_ids.push(0);
                }
            }
            let group_analyses: Vec<&PlayerAnalysis> = group
                .players
                .iter()
                .filter_map(|puuid| analyses.get(puuid))
                .collect();
            groups.push(PremadeGroup {
                summoner_names,
                champion_ids,
                times: group.times,
                tags: team_analysis::classify_group(&group_analyses),
            });
        }
        groups.sort_by_key(|group| Reverse(group.summoner_names.len()));

        let team_analyses: Vec<&PlayerAnalysis> = team
            .iter()
            .filter_map(|player| analyses.get(&player.puuid))
            .collect();

        TeamPremade {
            team_name: team_name.to_owned(),
            groups,
            summary: team_analysis::analyze_team(&team_analyses),
        }
    };

    (build(my_team, "我方"), build(their_team, "对方"))
}

// ── Session 提取工具 ──────────────────────────────────────────────

fn pick_puuid(puuid: Option<&str>, summoner_id: Option<i64>) -> Option<String> {
    puuid
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| summoner_id.map(|id| id.to_string()))
}

fn display_name(
    game_name: Option<&str>,
    tag_line: Option<&str>,
    display_name: Option<&str>,
    summoner_name: Option<&str>,
) -> String {
    if let Some(game_name) = game_name.filter(|value| !value.is_empty()) {
        if let Some(tag_line) = tag_line.filter(|value| !value.is_empty()) {
            format!("{game_name}#{tag_line}")
        } else {
            game_name.to_owned()
        }
    } else if let Some(display_name) = display_name.filter(|value| !value.is_empty()) {
        display_name.to_owned()
    } else if let Some(summoner_name) = summoner_name.filter(|value| !value.is_empty()) {
        summoner_name.to_owned()
    } else {
        "召唤师".to_owned()
    }
}

fn champ_select_player_info(player: &ChampSelectPlayer) -> Option<PlayerInfo> {
    let puuid = pick_puuid(player.puuid.as_deref(), player.summoner_id)?;
    let name = display_name(
        player.game_name.as_deref(),
        player.tag_line.as_deref(),
        player.display_name.as_deref(),
        player.summoner_name.as_deref(),
    );
    Some(PlayerInfo {
        puuid,
        display_name: name,
        champion_id: player.champion_id,
    })
}

fn gameflow_player_info(
    player: &GameflowPlayer,
    id_name_map: &HashMap<i64, String>,
) -> Option<PlayerInfo> {
    let puuid = pick_puuid(player.puuid.as_deref(), player.summoner_id)?;
    let name = display_name(
        player.game_name.as_deref(),
        player.tag_line.as_deref(),
        player.display_name.as_deref(),
        None,
    );
    let champion_id = player.champion_id.unwrap_or(0);
    let label = if champion_id != 0 && (name == "召唤师" || name.starts_with("Summoner ")) {
        id_name_map
            .get(&champion_id)
            .cloned()
            .unwrap_or_else(|| name.clone())
    } else {
        name
    };
    Some(PlayerInfo {
        puuid,
        display_name: label,
        champion_id: player.champion_id,
    })
}

pub fn extract_teams_from_session(session: &ChampSelectSession) -> TeamSnapshot {
    let my_team: Vec<PlayerInfo> = session
        .my_team
        .iter()
        .filter_map(champ_select_player_info)
        .collect();
    let their_team: Vec<PlayerInfo> = session
        .their_team
        .iter()
        .filter_map(champ_select_player_info)
        .collect();
    let my_side = session.my_team.first().and_then(|player| player.team);
    let their_side = session.their_team.first().and_then(|player| player.team);
    TeamSnapshot {
        my_team,
        their_team,
        my_side,
        their_side,
    }
}

/// 从游戏进行中 (Gameflow) Session 提取玩家。
/// 包含了针对 LCU 数据不一致时的补偿逻辑（如 localPlayer 缺失）。
pub fn extract_teams_from_gameflow_session(
    session: &GameflowSession,
    my_puuid: &str,
    id_name_map: &HashMap<i64, String>,
) -> TeamSnapshot {
    let game_data = session.data();
    let extract_team = |players: &[GameflowPlayer]| -> Vec<PlayerInfo> {
        players
            .iter()
            .filter_map(|player| gameflow_player_info(player, id_name_map))
            .collect()
    };

    let mut team_one = extract_team(&game_data.team_one);
    let mut team_two = extract_team(&game_data.team_two);

    // 1. 补全 localPlayer：LCU 的 teamOne/teamTwo 在某些特定时刻会漏掉自己
    if let Some(local_player) = &game_data.local_player {
        if let Some(player_id) = pick_puuid(local_player.puuid.as_deref(), local_player.summoner_id)
        {
            if !team_one.iter().any(|player| player.puuid == player_id)
                && !team_two.iter().any(|player| player.puuid == player_id)
            {
                let team_id = local_player.team_id.unwrap_or(0);
                let champion_name = local_player
                    .champion_id
                    .and_then(|champion_id| id_name_map.get(&champion_id).cloned())
                    .unwrap_or_else(|| "本地召唤师".into());

                // 根据 teamId 分配 (100: TeamOne/Blue, 200: TeamTwo/Red)
                if team_id == 100 {
                    team_one.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champion_name,
                        champion_id: local_player.champion_id,
                    });
                } else {
                    team_two.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champion_name,
                        champion_id: local_player.champion_id,
                    });
                }
            }
        }
    }

    // 2. 深度补偿：遍历全局 participants 列表 (LCU 某些模式下 teamOne/Two 会失效)
    for player in &game_data.participants {
        let Some(player_id) = pick_puuid(player.puuid.as_deref(), player.summoner_id) else {
            continue;
        };
        // 如果该玩家既不在 team_one 也不在 team_two
        if !team_one.iter().any(|known| known.puuid == player_id)
            && !team_two.iter().any(|known| known.puuid == player_id)
        {
            let team_id = player.team_id.unwrap_or(0);
            let champion_name = player
                .champion_id
                .and_then(|champion_id| id_name_map.get(&champion_id).cloned())
                .unwrap_or_else(|| "未知召唤师".into());

            if team_id == 100 {
                team_one.push(PlayerInfo {
                    puuid: player_id,
                    display_name: champion_name,
                    champion_id: player.champion_id,
                });
            } else if team_id == 200 {
                team_two.push(PlayerInfo {
                    puuid: player_id,
                    display_name: champion_name,
                    champion_id: player.champion_id,
                });
            }
        }
    }

    // 3. 检查人数并尝试从 session 根节点进一步补偿（针对 ARAM 或特殊模式）
    if team_one.is_empty() {
        team_one = extract_team(&game_data.my_team);
    }
    if team_two.is_empty() {
        team_two = extract_team(&game_data.their_team);
    }

    // 确定哪边是我方：优先使用 localPlayer.teamId，其次按 PUUID 查找
    let local_team_id = game_data
        .local_player
        .as_ref()
        .and_then(|player| player.team_id);
    let my_in_team_one = match local_team_id {
        Some(100) => true,
        Some(200) => false,
        _ => {
            let found = team_one.iter().any(|player| player.puuid == my_puuid);
            found || (my_puuid.is_empty() && !team_one.is_empty())
        }
    };

    let (mut my_team, mut their_team, mut my_side, mut their_side) = if my_in_team_one {
        (team_one, team_two, Some(100), Some(200))
    } else {
        (team_two, team_one, Some(200), Some(100))
    };

    if my_team.is_empty() && !their_team.is_empty() {
        mem::swap(&mut my_team, &mut their_team);
        mem::swap(&mut my_side, &mut their_side);
    }

    TeamSnapshot {
        my_team,
        their_team,
        my_side,
        their_side,
    }
}

// ── 格式化输出 ────────────────────────────────────────────────────

fn tag_label(tags: &[TeamTag]) -> Option<&'static str> {
    if tags.contains(&TeamTag::WinRateTeam) {
        Some("胜率队")
    } else if tags.contains(&TeamTag::LossRateTeam) {
        Some("败率队")
    } else {
        None
    }
}

/// 组黑输出的一行：文本 + 该组成员英雄 ID（用于头像）。
#[derive(Debug, Clone, PartialEq)]
pub struct PremadeLine {
    pub text: String,
    pub champion_ids: Vec<i64>,
}

fn build_team_lines(team: &TeamPremade) -> Vec<PremadeLine> {
    if team.groups.is_empty() {
        return Vec::new();
    }

    let header = team.summary.as_ref().map_or_else(
        || team.team_name.clone(),
        |summary| {
            format!(
                "{}：{}胜{}负 均分{:.1}",
                team.team_name, summary.wins, summary.losses, summary.avg_akari_score
            )
        },
    );

    let mut lines = vec![PremadeLine {
        text: header,
        champion_ids: Vec::new(),
    }];
    for (index, group) in team.groups.iter().enumerate() {
        let label = char::from(b'A' + (index as u8 % 26));
        let mut text = format!(
            "  {label} {}黑（{}局）",
            group.summoner_names.len(),
            group.times
        );
        if let Some(tag) = tag_label(&group.tags) {
            let _ = write!(text, " [{tag}]");
        }
        lines.push(PremadeLine {
            text,
            champion_ids: group.champion_ids.clone(),
        });
    }
    lines
}

pub fn build_premade_lines(
    my_team: &TeamPremade,
    their_team: &TeamPremade,
    my_side: Option<u32>,
    _their_side: Option<u32>,
) -> Vec<PremadeLine> {
    let side_label = match my_side {
        Some(100) => "[蓝方]",
        Some(200) => "[红方]",
        _ => "",
    };

    let mut lines = vec![PremadeLine {
        text: format!("[对局组黑分析] {side_label}"),
        champion_ids: Vec::new(),
    }];
    lines.extend(build_team_lines(my_team));
    lines.extend(build_team_lines(their_team));
    if lines.len() == 1 {
        lines.push(PremadeLine {
            text: "纯路人局".to_owned(),
            champion_ids: Vec::new(),
        });
    }
    lines
}

pub fn format_premade_message(
    my_team: &TeamPremade,
    their_team: &TeamPremade,
    my_side: Option<u32>,
    their_side: Option<u32>,
) -> String {
    build_premade_lines(my_team, their_team, my_side, their_side)
        .into_iter()
        .map(|line| line.text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{extract_teams_from_session, format_premade_message, TeamPremade};
    use crate::lcu::dto::ChampSelectSession;

    #[test]
    fn extracts_both_teams_and_sides_from_champ_select_session() {
        let session: ChampSelectSession = serde_json::from_value(json!({
            "myTeam": [
                { "puuid": "mine", "gameName": "Blue", "tagLine": "001", "team": 100 }
            ],
            "theirTeam": [
                { "puuid": "enemy", "displayName": "Red", "team": 200 }
            ]
        }))
        .expect("选人会话应能解析为 DTO");

        let snapshot = extract_teams_from_session(&session);

        assert_eq!(snapshot.my_team.len(), 1, "我方应解析出一名玩家");
        assert_eq!(snapshot.my_team[0].display_name, "Blue#001");
        assert_eq!(snapshot.their_team.len(), 1, "敌方应解析出一名玩家");
        assert_eq!(snapshot.their_team[0].display_name, "Red");
        assert_eq!(snapshot.my_side, Some(100), "我方阵营应为 100");
        assert_eq!(snapshot.their_side, Some(200), "敌方阵营应为 200");
    }

    #[test]
    fn empty_analysis_reads_as_solo_queue() {
        let empty = TeamPremade {
            team_name: "我方".into(),
            ..TeamPremade::default()
        };
        let message = format_premade_message(&empty, &empty, Some(100), Some(200));
        assert!(message.contains("纯路人局"));
        assert!(message.contains("[蓝方]"));
    }

    #[test]
    fn groups_summary_winners_without_full_team_data() {
        use std::collections::HashMap;

        use crate::lcu::dto::MatchData;

        fn summary(puuid: &str, win: bool) -> MatchData {
            serde_json::from_value(json!({
                "gameId": 1,
                "gameDuration": 1800.0,
                "participants": [
                    { "participantId": 1, "teamId": 100, "puuid": puuid, "stats": { "win": win } }
                ]
            }))
            .expect("摘要战绩应能解析")
        }

        let histories = HashMap::from([
            ("a".to_owned(), vec![summary("a", true)]),
            ("b".to_owned(), vec![summary("b", true)]),
            ("c".to_owned(), vec![summary("c", false)]),
        ]);

        let matches = super::collect_team_matches(&histories);
        assert!(
            matches.iter().any(|(_, group)| group.len() == 2),
            "两名胜者应被归为同队"
        );
    }

    #[test]
    fn gameflow_session_falls_back_to_their_team() {
        use std::collections::HashMap;

        use crate::lcu::dto::GameflowSession;

        let session: GameflowSession = serde_json::from_value(json!({
            "gameData": {
                "teamOne": [
                    { "puuid": "me", "championId": 1, "teamId": 100 }
                ],
                "teamTwo": [],
                "theirTeam": [
                    { "puuid": "enemy", "championId": 2, "teamId": 200 }
                ],
                "localPlayer": { "puuid": "me", "teamId": 100 }
            }
        }))
        .expect("游戏内会话应能解析");

        let snapshot = super::extract_teams_from_gameflow_session(&session, "me", &HashMap::new());
        assert_eq!(snapshot.my_team.len(), 1, "我方应保留");
        assert_eq!(
            snapshot.their_team.len(),
            1,
            "teamTwo 缺失时应回退 theirTeam"
        );
    }
}
