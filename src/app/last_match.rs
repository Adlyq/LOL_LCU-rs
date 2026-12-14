//! 上一局势面板：房间/匹配阶段展示最近一局的结构化表格。

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use futures_util::future::join_all;

use crate::app::icons::IconService;
use crate::app::matches::MatchRepository;
use crate::app::viewmodel::{GameIcon, LastMatchPanel, LastMatchRow, LastMatchTeam};
use crate::lcu::api::LcuClient;
use crate::lcu::dto::{MatchData, MatchParticipant};
use crate::providers::static_data::{StaticData, StaticDataService};

/// 拉取当前召唤师的最近一局并生成结构化面板。
pub async fn load(
    api: &LcuClient,
    static_data: &StaticDataService,
    repository: &MatchRepository,
    icons: &IconService,
    history_count: usize,
) -> Option<LastMatchPanel> {
    let summoner = api.get_current_summoner().await.ok()?;
    let puuid = summoner.get("puuid")?.as_str()?.to_owned();

    let games = repository.history(api, &puuid, history_count).await.ok()?;
    let game = games.into_iter().next()?;
    let game = hydrate(api, repository, game, &puuid).await;
    let data = static_data.get().await.unwrap_or_default();

    let mut item_ids: Vec<i64> = game
        .participants
        .iter()
        .flat_map(MatchParticipant::item_ids)
        .collect();
    item_ids.sort_unstable();
    item_ids.dedup();

    let mut icon_map: HashMap<i64, Arc<GameIcon>> = HashMap::new();
    let icon_requests = item_ids
        .into_iter()
        .map(|item_id| async move { (item_id, icons.item(api, static_data, item_id).await) });
    for (item_id, icon) in join_all(icon_requests).await {
        if let Some(icon) = icon {
            icon_map.insert(item_id, icon);
        }
    }

    Some(build(&game, &puuid, &data, &icon_map))
}

async fn hydrate(
    api: &LcuClient,
    repository: &MatchRepository,
    game: MatchData,
    puuid: &str,
) -> MatchData {
    if game.participants.len() > 1 && game.stats_for(puuid).is_some() {
        return game;
    }
    let Some(game_id) = game.game_id else {
        return game;
    };
    repository.game(api, game_id).await.unwrap_or(game)
}

fn build(
    game: &MatchData,
    puuid: &str,
    data: &StaticData,
    icons: &HashMap<i64, Arc<GameIcon>>,
) -> LastMatchPanel {
    let me = game.participant_for(puuid);
    let my_team = me.and_then(|participant| participant.team_id);
    let win = me.is_some_and(|participant| participant.stats.win);
    let champion = me.map_or_else(String::new, |participant| {
        champion_name(data, participant.champion_id.unwrap_or(0))
    });
    let minutes = game.game_duration.unwrap_or(0.0) / 60.0;
    let title = format!(
        "[上一局] {champion} {} {minutes:.0}分钟",
        if win { "胜" } else { "负" }
    );

    let mut grouped: HashMap<Option<i64>, Vec<&MatchParticipant>> = HashMap::new();
    for participant in &game.participants {
        grouped
            .entry(participant.team_id)
            .or_default()
            .push(participant);
    }

    let mut teams: Vec<LastMatchTeam> = grouped
        .into_iter()
        .map(|(team_id, mut participants)| {
            participants.sort_by_key(|participant| participant.participant_id);
            let team_total_damage: f64 = participants
                .iter()
                .map(|participant| participant.stats.total_damage_dealt_to_champions)
                .sum();
            let team_total_damage_taken: f64 = participants
                .iter()
                .map(|participant| participant.stats.total_damage_taken)
                .sum();
            let is_my_team = team_id == my_team;

            let rows = participants
                .iter()
                .map(|participant| LastMatchRow {
                    champion: champion_name(data, participant.champion_id.unwrap_or(0)),
                    player: display_name(game.identity_name(participant.participant_id)),
                    kills: participant.stats.kills,
                    deaths: participant.stats.deaths,
                    assists: participant.stats.assists,
                    damage: participant.stats.total_damage_dealt_to_champions,
                    damage_taken: participant.stats.total_damage_taken,
                    damage_share: share(
                        participant.stats.total_damage_dealt_to_champions,
                        team_total_damage,
                    ),
                    damage_taken_share: share(
                        participant.stats.total_damage_taken,
                        team_total_damage_taken,
                    ),
                    items: participant
                        .item_ids()
                        .iter()
                        .take(6)
                        .filter_map(|item_id| icons.get(item_id).map(|icon| (**icon).clone()))
                        .collect(),
                })
                .collect();

            LastMatchTeam {
                name: if my_team.is_none() {
                    "本局".to_owned()
                } else if is_my_team {
                    "我方".to_owned()
                } else {
                    "敌方".to_owned()
                },
                is_my_team,
                rows,
            }
        })
        .collect();

    teams.sort_by_key(|team| Reverse(team.is_my_team));
    LastMatchPanel { title, teams }
}

fn champion_name(data: &StaticData, champion_id: i64) -> String {
    let name = data.champion_name(champion_id);
    if name.is_empty() {
        format!("#{champion_id}")
    } else {
        name.to_owned()
    }
}

fn display_name(name: String) -> String {
    if name.is_empty() {
        "-".to_owned()
    } else {
        name
    }
}

fn share(value: f64, total: f64) -> f64 {
    if total <= 0.0 {
        0.0
    } else {
        (value / total).clamp(0.0, 1.0)
    }
}
