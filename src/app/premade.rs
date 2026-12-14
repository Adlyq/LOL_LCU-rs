//! 预组队（几黑）分析
//!
//! 算法逻辑参考 `LeagueAkari` (ongoing-game 模块)：
//! 1. 从当前对局（`Gameflow Session` 或 `ChampSelect Session`）中获取所有玩家的 `PUUID`。
//! 2. 批量拉取所有玩家最近的战绩（默认 20 场），提取每一场的 `GameID` 和胜负结果（`win`）。
//! 3. 推断预组队：若两个玩家在历史战绩中多次（阈值默认为 3）出现在同一个 `GameID` 且胜负结果一致，则认为其是预组队。
//! 4. 使用并查集（`UnionFind`）将相互关联的玩家合并为最终的分组。

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::app::matches::MatchRepository;
use crate::lcu::api::{LcuApiError, LcuClient};

// ── 公共类型 ──────────────────────────────────────────────────────

/// 单支队伍的预组队分析结果。
#[derive(Debug, Clone)]
pub struct TeamPremade {
    pub team_name: String,
    pub groups: Vec<PremadeGroup>,
}

/// 一组预组队玩家。
#[derive(Debug, Clone)]
pub struct PremadeGroup {
    pub summoner_names: Vec<String>,
    pub times: usize,
}

/// 单个玩家的唯一标识与展示名。
#[derive(Debug, Clone)]
pub struct PlayerInfo {
    pub puuid: String,
    pub display_name: String,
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

/// 分析双方队伍的预组队情况。
///
/// - `my_team` / `their_team`: `(puuid, display_name)` 列表。
/// - `threshold`: 认定为预组队的最低同场次数（LeagueAkari 默认为 3）。
/// - `history_count`: 每人拉取的战绩场数（LeagueAkari 默认为 20）。
pub async fn analyze_premade(
    api: &LcuClient,
    my_team: Vec<(String, String)>,
    their_team: Vec<(String, String)>,
    threshold: usize,
    history_count: usize,
    repository: Arc<MatchRepository>,
) -> (TeamPremade, TeamPremade) {
    let all_players: Vec<(String, String)> =
        my_team.iter().chain(their_team.iter()).cloned().collect();

    // 1. 批量拉取所有玩家的历史战绩（GameID -> Win）
    let histories =
        fetch_all_player_game_histories(api, &all_players, history_count, repository).await;

    // 2. 分别计算我方和对方的预组队
    let my_result = calc_inferred_premade("我方", &my_team, &histories, threshold);
    let their_result = calc_inferred_premade("对方", &their_team, &histories, threshold);

    (my_result, their_result)
}

// ── 战绩数据获取 ──────────────────────────────────────────────────

/// 并发拉取玩家战绩，返回 `PUUID -> Map<GameID, Win>`。
async fn fetch_all_player_game_histories(
    api: &LcuClient,
    players: &[(String, String)],
    count: usize,
    repository: Arc<MatchRepository>,
) -> HashMap<String, HashMap<i64, bool>> {
    let mut join_set = JoinSet::new();

    for (puuid, _) in players {
        let api_clone = api.clone();
        let puuid_clone = puuid.clone();
        let repository = repository.clone();
        join_set.spawn(async move {
            let history =
                fetch_player_game_id_win_map(&api_clone, &puuid_clone, count, &repository).await;
            (puuid_clone, history)
        });
    }

    let mut result = HashMap::new();
    while let Some(Ok((puuid, history_result))) = join_set.join_next().await {
        match history_result {
            Ok(histories) => {
                debug!(
                    "PUUID={} 战绩拉取完成，共 {} 场",
                    &puuid[..8.min(puuid.len())],
                    histories.len()
                );
                result.insert(puuid, histories);
            }
            Err(e) => {
                warn!("PUUID={} 战绩拉取失败: {e}", &puuid[..8.min(puuid.len())]);
                result.insert(puuid, HashMap::new());
            }
        }
    }
    result
}

/// 拉取单人战绩，提取 `(GameID, Win)`。
async fn fetch_player_game_id_win_map(
    api: &LcuClient,
    puuid: &str,
    count: usize,
    repository: &MatchRepository,
) -> Result<HashMap<i64, bool>, LcuApiError> {
    let raw_response = repository.history(api, puuid, count).await?;

    // 兼容多种 LCU 响应格式
    let games = raw_response
        .get("games")
        .and_then(|v| {
            if v.is_array() {
                Some(v)
            } else {
                v.get("games")
            }
        })
        .and_then(|v| v.as_array());

    let Some(games_arr) = games else {
        return Ok(HashMap::new());
    };

    let mut map = HashMap::new();
    for g in games_arr {
        if let Some(game_id) = g.get("gameId").and_then(|v| v.as_i64()) {
            // 战绩摘要中，participants[0] 通常就是该 PUUID 本人的数据
            let win = g
                .get("participants")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
                .and_then(|player| player.get("stats"))
                .and_then(|s| s.get("win"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            map.insert(game_id, win);
        }
    }
    Ok(map)
}

// ── 推断算法 ──────────────────────────────────────────────────────

/// 基于战绩交叉推断预组队。
fn calc_inferred_premade(
    team_name: &str,
    team: &[(String, String)],
    histories: &HashMap<String, HashMap<i64, bool>>,
    threshold: usize,
) -> TeamPremade {
    if team.len() < 2 {
        return TeamPremade {
            team_name: team_name.to_owned(),
            groups: vec![],
        };
    }

    // 1. 计算两两玩家之间的共同对局次数（且胜负一致）
    let mut edges = Vec::new();
    for i in 0..team.len() {
        for j in (i + 1)..team.len() {
            let (puuid_a, _) = &team[i];
            let (puuid_b, _) = &team[j];

            let count = count_common_games(histories.get(puuid_a), histories.get(puuid_b));

            if count >= threshold {
                edges.push((i, j, count));
            }
        }
    }

    if edges.is_empty() {
        return TeamPremade {
            team_name: team_name.to_owned(),
            groups: vec![],
        };
    }

    // 2. 使用并查集进行分组
    let mut parents: Vec<usize> = (0..team.len()).collect();
    fn find(parents: &mut [usize], index: usize) -> usize {
        if parents[index] == index {
            index
        } else {
            let root = find(parents, parents[index]);
            parents[index] = root;
            root
        }
    }
    fn union(parents: &mut [usize], left: usize, right: usize) {
        let left_root = find(parents, left);
        let right_root = find(parents, right);
        if left_root != right_root {
            parents[left_root] = right_root;
        }
    }

    for (left, right, _) in &edges {
        union(&mut parents, *left, *right);
    }

    // 3. 聚合结果
    let mut groups_map: HashMap<usize, (Vec<String>, usize)> = HashMap::new();
    for (index, (_, name)) in team.iter().enumerate() {
        let root = find(&mut parents, index);
        let entry = groups_map.entry(root).or_insert((vec![], 0));
        entry.0.push(name.clone());
    }

    // 计算组内最小公共次数作为该组的 "times"
    let mut final_groups = Vec::new();
    for (root, (mut names, _)) in groups_map {
        if names.len() < 2 {
            continue;
        }

        // 查找属于该组的所有边，取最小值（由于并查集保证了连通性，这里简单处理）
        let mut min_times = 999;
        let mut found_edge = false;
        for (left, _, common_games) in &edges {
            if find(&mut parents, *left) == root {
                min_times = min_times.min(*common_games);
                found_edge = true;
            }
        }

        names.sort();
        final_groups.push(PremadeGroup {
            summoner_names: names,
            times: if found_edge { min_times } else { threshold },
        });
    }

    final_groups.sort_by_key(|group| Reverse(group.summoner_names.len()));

    TeamPremade {
        team_name: team_name.to_owned(),
        groups: final_groups,
    }
}

/// 计算两个玩家共同出现在同一场对局且胜负一致的次数。
fn count_common_games(
    left: Option<&HashMap<i64, bool>>,
    right: Option<&HashMap<i64, bool>>,
) -> usize {
    let (Some(left_games), Some(right_games)) = (left, right) else {
        return 0;
    };
    let mut count = 0;
    for (game_id, left_win) in left_games {
        if let Some(right_win) = right_games.get(game_id) {
            if left_win == right_win {
                count += 1;
            }
        }
    }
    count
}

// ── Session 提取工具 ──────────────────────────────────────────────

pub fn extract_teams_from_session(session: &Value) -> TeamSnapshot {
    let extract = |key: &str| -> Vec<PlayerInfo> {
        let players_val = session.get(key).and_then(|v| v.as_array());
        let mut result = Vec::new();

        if let Some(arr) = players_val {
            for player in arr {
                // LeagueAkari 实践：优先使用 puuid，若无则使用 summonerId 作为唯一标识
                let puuid_raw = player
                    .get("puuid")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_owned())
                    .or_else(|| {
                        player
                            .get("summonerId")
                            .and_then(|v| v.as_i64())
                            .map(|id| id.to_string())
                    });

                let Some(puuid) = puuid_raw else {
                    continue;
                };

                let game_name = player
                    .get("gameName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let tag_line = player
                    .get("tagLine")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let display_name = player
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let summoner_name = player
                    .get("summonerName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());

                // 优先级：GameName#Tag > DisplayName > SummonerName
                // 在 Anonymous 模式下，DisplayName 可能是 "Summoner 1"，但 PUUID 依然是真实的
                let name = if let Some(game_name) = game_name {
                    if let Some(tag_line) = tag_line {
                        format!("{}#{}", game_name, tag_line)
                    } else {
                        game_name.to_owned()
                    }
                } else if let Some(display_name) = display_name {
                    display_name.to_owned()
                } else if let Some(summoner_name) = summoner_name {
                    summoner_name.to_owned()
                } else {
                    "召唤师".to_owned()
                };

                result.push(PlayerInfo {
                    puuid,
                    display_name: name,
                });
            }
        }
        result
    };
    let my_team = extract("myTeam");
    let their_team = extract("theirTeam");

    // 额外补偿：如果 myTeam 为空，尝试从 localPlayerCellId 所在的团队提取
    //（在某些极少数 LCU 异常状态下有效）

    let my_side = session
        .get("myTeam")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|player| player.get("team"))
        .and_then(|v| v.as_u64())
        .map(|v| v as u32);
    let their_side = session
        .get("theirTeam")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|player| player.get("team"))
        .and_then(|v| v.as_u64())
        .map(|v| v as u32);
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
    session: &Value,
    my_puuid: &str,
    id_name_map: &HashMap<i64, String>,
) -> TeamSnapshot {
    let game_data = session.get("gameData").unwrap_or(session);

    let extract_team = |key: &str| -> Vec<PlayerInfo> {
        let players_val = game_data.get(key).and_then(|v| v.as_array());
        let mut result = Vec::new();

        if let Some(arr) = players_val {
            for player in arr {
                let puuid_raw = player
                    .get("puuid")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_owned())
                    .or_else(|| {
                        player
                            .get("summonerId")
                            .and_then(|v| v.as_i64())
                            .map(|id| id.to_string())
                    });

                let Some(puuid) = puuid_raw else {
                    continue;
                };

                // 优先顺序：GameName#Tag > DisplayName > "召唤师"
                let game_name = player
                    .get("gameName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let tag_line = player
                    .get("tagLine")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let display_name = player
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());

                let name = if let Some(game_name) = game_name {
                    if let Some(tag_line) = tag_line {
                        format!("{}#{}", game_name, tag_line)
                    } else {
                        game_name.to_owned()
                    }
                } else if let Some(display_name) = display_name {
                    display_name.to_owned()
                } else {
                    "召唤师".to_owned()
                };

                // 附加英雄名称标签
                let champ_id = player
                    .get("championId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let label = if champ_id != 0 {
                    if let Some(cname) = id_name_map.get(&champ_id) {
                        if name == "召唤师" || name.starts_with("Summoner ") {
                            cname.clone()
                        } else {
                            format!("{}({})", name, cname)
                        }
                    } else {
                        name
                    }
                } else {
                    name
                };

                result.push(PlayerInfo {
                    puuid,
                    display_name: label,
                });
            }
        }
        result
    };

    let mut team_one = extract_team("teamOne");
    let mut team_two = extract_team("teamTwo");

    // --- 补偿逻辑 (LeagueAkari 实践) ---

    // 1. 补全 localPlayer：LCU 的 teamOne/teamTwo 在某些特定时刻（如刚进入游戏）会漏掉自己
    if let Some(local_player) = game_data.get("localPlayer") {
        let lp_puuid = local_player
            .get("puuid")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned());
        if let Some(player_id) = lp_puuid {
            if !team_one.iter().any(|player| player.puuid == player_id)
                && !team_two.iter().any(|player| player.puuid == player_id)
            {
                let team_id = local_player
                    .get("teamId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let champ_id = local_player
                    .get("championId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let champ_name = id_name_map
                    .get(&champ_id)
                    .cloned()
                    .unwrap_or_else(|| "本地召唤师".into());

                // 根据 teamId 分配 (100: TeamOne/Blue, 200: TeamTwo/Red)
                if team_id == 100 {
                    team_one.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champ_name,
                    });
                } else {
                    team_two.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champ_name,
                    });
                }
            }
        }
    }

    // 2. 深度补偿：遍历全局 participants 列表 (LCU 某些模式下 teamOne/Two 会失效)
    if let Some(all_participants) = game_data.get("participants").and_then(|v| v.as_array()) {
        for player in all_participants {
            let puuid = player
                .get("puuid")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned());
            let Some(player_id) = puuid else { continue };

            // 如果该玩家既不在 team_one 也不在 team_two
            if !team_one.iter().any(|player| player.puuid == player_id)
                && !team_two.iter().any(|player| player.puuid == player_id)
            {
                let team_id = player.get("teamId").and_then(|v| v.as_i64()).unwrap_or(0);
                let champ_id = player
                    .get("championId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let champ_name = id_name_map
                    .get(&champ_id)
                    .cloned()
                    .unwrap_or_else(|| "未知召唤师".into());

                if team_id == 100 {
                    team_one.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champ_name,
                    });
                } else if team_id == 200 {
                    team_two.push(PlayerInfo {
                        puuid: player_id,
                        display_name: champ_name,
                    });
                }
            }
        }
    }

    // 3. 检查人数并尝试从 session 根节点进一步补偿（针对 ARAM 或特殊模式）
    if team_one.is_empty() && team_two.is_empty() {
        // 如果 teamOne/Two 都拿不到，可能是数据结构在 session 根部
        team_one = extract_team("myTeam");
        team_two = extract_team("theirTeam");
    }

    // 确定哪边是我方
    let my_in_t1 = team_one.iter().any(|player| player.puuid == my_puuid);
    if my_in_t1 {
        TeamSnapshot {
            my_team: team_one,
            their_team: team_two,
            my_side: Some(100),
            their_side: Some(200),
        }
    } else {
        TeamSnapshot {
            my_team: team_two,
            their_team: team_one,
            my_side: Some(200),
            their_side: Some(100),
        }
    }
}

// ── 格式化输出 ────────────────────────────────────────────────────

pub fn format_premade_message(
    my_team: &TeamPremade,
    their_team: &TeamPremade,
    my_side: Option<u32>,
    their_side: Option<u32>,
) -> String {
    let side_label = |s| match s {
        Some(100) => "[蓝方]",
        Some(200) => "[红方]",
        _ => "",
    };

    let fmt_t = |t: &TeamPremade, _s| {
        if t.groups.is_empty() {
            return None;
        }
        // 这里的头不再包含蓝红队字样，因为已经提到总标题了
        let head = t.team_name.clone();
        let group_labels: Vec<String> = t
            .groups
            .iter()
            .map(|g| {
                format!(
                    "  {}黑（{}局）：{}",
                    g.summoner_names.len(),
                    g.times,
                    g.summoner_names.join(" / ")
                )
            })
            .collect();
        Some(format!("{}：\n{}", head, group_labels.join("\n")))
    };

    // 标题始终带上我方的阵营标识
    let title = format!("[对局组黑分析] {}", side_label(my_side));
    let mut parts = vec![title];

    if let Some(m) = fmt_t(my_team, my_side) {
        parts.push(m);
    }
    if let Some(t) = fmt_t(their_team, their_side) {
        parts.push(t);
    }

    if parts.len() == 1 {
        // 如果双方都没组黑
        return format!("{}\n纯路人局", parts[0]);
    }

    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::extract_teams_from_session;

    #[test]
    fn extracts_both_teams_and_sides_from_champ_select_session() {
        let session = json!({
            "myTeam": [
                { "puuid": "mine", "gameName": "Blue", "tagLine": "001", "team": 100 }
            ],
            "theirTeam": [
                { "puuid": "enemy", "displayName": "Red", "team": 200 }
            ]
        });

        let snapshot = extract_teams_from_session(&session);

        assert_eq!(snapshot.my_team.len(), 1, "我方应解析出一名玩家");
        assert_eq!(snapshot.my_team[0].display_name, "Blue#001");
        assert_eq!(snapshot.their_team.len(), 1, "敌方应解析出一名玩家");
        assert_eq!(snapshot.their_team[0].display_name, "Red");
        assert_eq!(snapshot.my_side, Some(100), "我方阵营应为 100");
        assert_eq!(snapshot.their_side, Some(200), "敌方阵营应为 200");
    }
}
