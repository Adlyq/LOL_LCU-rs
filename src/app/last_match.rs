//! 上一局战绩面板：房间/匹配阶段展示最近一场的对局列表。

use std::fmt::Write;

use crate::app::matches::MatchRepository;
use crate::app::viewmodel::{HudRow, HudRowKind};
use crate::lcu::api::LcuClient;
use crate::lcu::dto::{MatchData, MatchParticipant};
use crate::providers::static_data::{StaticData, StaticDataService};

/// 上一局面板内容。
pub struct LastMatchView {
    pub title: String,
    pub lines: Vec<HudRow>,
}

/// 拉取当前召唤师的最近一局并生成面板。
pub async fn load(
    api: &LcuClient,
    static_data: &StaticDataService,
    repository: &MatchRepository,
    history_count: usize,
) -> Option<LastMatchView> {
    let summoner = api.get_current_summoner().await.ok()?;
    let puuid = summoner.get("puuid")?.as_str()?.to_owned();

    let games = repository.history(api, &puuid, history_count).await.ok()?;
    let game = games.into_iter().next()?;
    let game = hydrate(api, repository, game, &puuid).await;
    let data = static_data.get().await.unwrap_or_default();

    Some(build(&game, &puuid, &data))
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

fn build(game: &MatchData, puuid: &str, data: &StaticData) -> LastMatchView {
    let me = game.participant_for(puuid);
    let my_team = me.and_then(|participant| participant.team_id);
    let win = me.is_some_and(|participant| participant.stats.win);
    let champion = me.map_or_else(String::new, |participant| {
        let champion_id = participant.champion_id.unwrap_or(0);
        let name = data.champion_name(champion_id);
        if name.is_empty() {
            format!("#{champion_id}")
        } else {
            name.to_owned()
        }
    });
    let minutes = game.game_duration.unwrap_or(0.0) / 60.0;
    let title = format!(
        "[上一局] {champion} {} {minutes:.0}分钟",
        if win { "胜" } else { "负" }
    );

    let mut participants: Vec<&MatchParticipant> = game.participants.iter().collect();
    participants.sort_by_key(|participant| participant.participant_id);

    let mut lines = Vec::new();
    let mut wrote_my_team = false;
    let mut wrote_enemy_team = false;
    for participant in participants {
        let is_my_team = participant.team_id == my_team;
        if is_my_team && !wrote_my_team {
            lines.push(header("我方", true));
            wrote_my_team = true;
        }
        if !is_my_team && !wrote_enemy_team && my_team.is_some() {
            lines.push(header("敌方", false));
            wrote_enemy_team = true;
        }
        lines.push(player_row(game, participant, data));
    }

    LastMatchView { title, lines }
}

fn header(text: &str, my_team: bool) -> HudRow {
    HudRow {
        text: text.to_owned(),
        kind: if my_team {
            HudRowKind::MyTeamHeader
        } else {
            HudRowKind::EnemyTeamHeader
        },
    }
}

fn player_row(game: &MatchData, participant: &MatchParticipant, data: &StaticData) -> HudRow {
    let name = game.identity_name(participant.participant_id);
    let name = if name.is_empty() {
        "-".to_owned()
    } else {
        name
    };
    let champion_id = participant.champion_id.unwrap_or(0);
    let champion_name = data.champion_name(champion_id);
    let champion = if champion_name.is_empty() {
        format!("#{champion_id}")
    } else {
        champion_name.to_owned()
    };
    let stats = &participant.stats;
    let items: Vec<&str> = participant
        .item_ids()
        .iter()
        .map(|item_id| data.item_name(*item_id))
        .filter(|name| !name.is_empty())
        .take(4)
        .collect();

    let mut text = format!(
        "{champion} {name} {:.0}/{:.0}/{:.0} 伤害{:.1}k 承伤{:.1}k",
        stats.kills,
        stats.deaths,
        stats.assists,
        stats.total_damage_dealt_to_champions / 1000.0,
        stats.total_damage_taken / 1000.0
    );
    if !items.is_empty() {
        let _ = write!(text, " {}", items.join("/"));
    }

    HudRow {
        text,
        kind: HudRowKind::LastMatch,
    }
}
