//! 上一局势面板：房间/匹配阶段展示最近一局的结构化表格。

use std::cmp::Reverse;
use std::collections::HashMap;

use futures_util::future::join_all;

use crate::analysis::player as player_analysis;
use crate::app::icons::IconService;
use crate::app::matches::MatchRepository;
use crate::app::premade::{PlayerInfo, TeamSnapshot};
use crate::app::viewmodel::{GameIcon, LastMatchPanel, LastMatchRow, LastMatchTeam};
use crate::lcu::api::LcuClient;
use crate::lcu::dto::{MatchData, MatchParticipant};
use crate::providers::static_data::{StaticData, StaticDataService};

/// 上一局数据：展示面板 + 供调试模拟使用的玩家快照。
#[derive(Debug, Clone)]
pub struct LastMatchData {
    pub panel: LastMatchPanel,
    pub snapshot: TeamSnapshot,
    pub game_mode: Option<String>,
    pub my_puuid: String,
}

/// 单个参与者的图标加载任务。
#[derive(Debug, Clone)]
pub struct IconJob {
    pub participant_id: i64,
    pub champion_id: Option<i64>,
    pub item_ids: Vec<i64>,
}

/// 拉取当前召唤师的最近一局并生成结构化面板（图标另行填充）。
pub async fn load(
    api: &LcuClient,
    static_data: &StaticDataService,
    repository: &MatchRepository,
    history_count: usize,
) -> Option<(LastMatchData, Vec<IconJob>)> {
    let summoner = api.get_current_summoner().await.ok()?;
    let puuid = summoner.get("puuid")?.as_str()?.to_owned();

    let games = repository.history(api, &puuid, history_count).await.ok()?;
    let game = games.into_iter().next()?;
    let game = hydrate(api, repository, game, &puuid).await;
    let data = static_data.get().await.unwrap_or_default();

    Some(build(&game, &puuid, &data))
}

/// 按参与者加载英雄头像与装备图标。
pub async fn load_icons(
    api: &LcuClient,
    static_data: &StaticDataService,
    icons: &IconService,
    job: &IconJob,
) -> (Option<GameIcon>, Vec<GameIcon>) {
    let champion_icon = if let Some(champion_id) = job.champion_id {
        icons
            .champion(api, static_data, champion_id)
            .await
            .map(|icon| (*icon).clone())
    } else {
        None
    };

    let requests = job
        .item_ids
        .iter()
        .map(|item_id| async move { icons.item(api, static_data, *item_id).await });
    let mut items = Vec::new();
    for icon in join_all(requests).await.into_iter().flatten() {
        items.push((*icon).clone());
    }
    (champion_icon, items)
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

fn build(game: &MatchData, puuid: &str, data: &StaticData) -> (LastMatchData, Vec<IconJob>) {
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
            let is_my_team = team_id == my_team;

            let mut rows: Vec<LastMatchRow> = participants
                .iter()
                .map(|participant| {
                    let (physical, magic, true_damage) = participant.damage_by_type();
                    let akari_score = game
                        .participant_puuid(participant.participant_id)
                        .and_then(|puuid| player_analysis::single_summary(puuid, game))
                        .map(|summary| player_analysis::single_akari(&summary).total)
                        .unwrap_or(0.0);
                    LastMatchRow {
                        participant_id: participant.participant_id,
                        champion: champion_name(data, participant.champion_id.unwrap_or(0)),
                        champion_icon: None,
                        player: display_name(game.identity_name(participant.participant_id)),
                        kills: participant.stats.kills,
                        deaths: participant.stats.deaths,
                        assists: participant.stats.assists,
                        damage_physical: physical,
                        damage_magic: magic,
                        damage_true: true_damage,
                        damage_taken: participant.stats.total_damage_taken,
                        damage_taken_physical: participant.damage_taken_by_type().0,
                        damage_taken_magic: participant.damage_taken_by_type().1,
                        damage_taken_true: participant.damage_taken_by_type().2,
                        akari_score,
                        items: Vec::new(),
                    }
                })
                .collect();
            rows.sort_by(|left, right| right.akari_score.total_cmp(&left.akari_score));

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

    let my_team_id = me.and_then(|participant| participant.team_id);
    let mut my_team = Vec::new();
    let mut their_team = Vec::new();
    let mut ordered: Vec<&MatchParticipant> = game.participants.iter().collect();
    ordered.sort_by_key(|participant| participant.participant_id);
    for participant in ordered {
        let name = game.identity_name(participant.participant_id);
        let display_name = if name.is_empty() {
            champion_name(data, participant.champion_id.unwrap_or(0))
        } else {
            name
        };
        let info = PlayerInfo {
            puuid: game
                .participant_puuid(participant.participant_id)
                .unwrap_or_default()
                .to_owned(),
            display_name,
            champion_id: participant.champion_id,
        };
        if participant.team_id == my_team_id {
            my_team.push(info);
        } else {
            their_team.push(info);
        }
    }
    let my_side = my_team_id.map(|team| team as u32);
    let their_side = game
        .participants
        .iter()
        .find(|participant| participant.team_id != my_team_id)
        .and_then(|participant| participant.team_id)
        .map(|team| team as u32);
    let snapshot = TeamSnapshot {
        my_team,
        their_team,
        my_side,
        their_side,
    };

    let icon_jobs = game
        .participants
        .iter()
        .map(|participant| IconJob {
            participant_id: participant.participant_id,
            champion_id: participant.champion_id,
            item_ids: participant.item_ids().into_iter().take(6).collect(),
        })
        .collect();

    (
        LastMatchData {
            panel: LastMatchPanel { title, teams },
            snapshot,
            game_mode: game.game_mode.clone(),
            my_puuid: puuid.to_owned(),
        },
        icon_jobs,
    )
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
