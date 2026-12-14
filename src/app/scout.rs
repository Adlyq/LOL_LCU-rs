//! 战绩、组队与评分分析服务。

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::analysis::player as player_analysis;
use crate::analysis::player::PlayerAnalysis;
use crate::app::event::{AppEvent, ScoutTarget};
use crate::app::icons::IconService;
use crate::app::matches::MatchRepository;
use crate::app::premade::{self, TeamSnapshot};
use crate::app::viewmodel::{GameIcon, HudRow, HudRowKind, ScoreRow};
use crate::lcu::api::LcuClient;
use crate::lcu::dto::MatchData;
use crate::providers::champion_data::{
    self, ChampionDataMode, ChampionDataService, ChampionDataSnapshot, ChampionDataSource,
    ChampionStat,
};
use crate::providers::static_data::StaticDataService;

const DETAIL_FETCH_LIMIT: usize = 8;

/// 一次 Scout 的配置快照。
#[derive(Debug, Clone, Copy)]
pub struct ScoutOptions {
    pub threshold: usize,
    pub history_count: usize,
    pub champion_data_enabled: bool,
    pub champion_data_mode: ChampionDataMode,
    pub champion_data_source: ChampionDataSource,
}

pub struct ScoutService {
    api: LcuClient,
    event_tx: mpsc::Sender<AppEvent>,
    champion_data: Arc<ChampionDataService>,
    repository: Arc<MatchRepository>,
    static_data: Arc<StaticDataService>,
    icons: Arc<IconService>,
}

impl ScoutService {
    pub fn new(
        api: LcuClient,
        event_tx: mpsc::Sender<AppEvent>,
        champion_data: Arc<ChampionDataService>,
        repository: Arc<MatchRepository>,
        static_data: Arc<StaticDataService>,
        icons: Arc<IconService>,
    ) -> Self {
        Self {
            api,
            event_tx,
            champion_data,
            repository,
            static_data,
            icons,
        }
    }

    /// 执行完整的对局分析：拉取战绩 → 聚合评分 → 推断组黑 → 输出。
    pub async fn execute_full_scout(
        &self,
        snapshot: TeamSnapshot,
        options: ScoutOptions,
        game_mode: Option<String>,
        token: CancellationToken,
    ) {
        let TeamSnapshot {
            my_team,
            their_team,
            my_side,
            their_side,
        } = snapshot;

        info!(
            "[Scout] 启动全量分析: 我方 {} 人, 对方 {} 人",
            my_team.len(),
            their_team.len()
        );

        let players: Vec<(String, String)> = my_team
            .iter()
            .chain(their_team.iter())
            .map(|player| (player.puuid.clone(), player.display_name.clone()))
            .collect();

        let histories = self
            .fetch_histories(&players, options.history_count, &self.repository, &token)
            .await;
        if token.is_cancelled() {
            return;
        }

        let analyses = self
            .analyze_players(&players, &histories, &self.repository, &token)
            .await;
        if token.is_cancelled() {
            return;
        }

        let champion_snapshot = self.champion_snapshot(&options, game_mode.as_deref()).await;
        if let Some(snapshot) = &champion_snapshot {
            let _ = self
                .event_tx
                .send(AppEvent::ChampionData(snapshot.clone()))
                .await;
        }
        if token.is_cancelled() {
            return;
        }

        let (my_result, their_result) = premade::analyze_teams(
            &my_team,
            &their_team,
            &histories,
            &analyses,
            options.threshold,
        );
        let static_data = self.static_data.get().await;
        let mut premade_rows = Vec::new();
        for line in premade::build_premade_lines(&my_result, &their_result, my_side, their_side) {
            let mut icons = Vec::new();
            for champion_id in line.champion_ids {
                if champion_id <= 0 {
                    continue;
                }
                if let Some(icon) = self
                    .icons
                    .champion(&self.api, &self.static_data, champion_id)
                    .await
                {
                    icons.push((*icon).clone());
                }
            }
            premade_rows.push(HudRow {
                text: line.text,
                kind: HudRowKind::Premade,
                icons,
            });
        }

        let _ = self
            .event_tx
            .send(AppEvent::ScoutResult {
                puuid: "TEAM_PREMADE".to_string(),
                rows: premade_rows,
                target: ScoutTarget::Premade,
            })
            .await;
        for (target, team) in [
            (ScoutTarget::MyTeam, &my_team),
            (ScoutTarget::EnemyTeam, &their_team),
        ] {
            for player in team {
                if token.is_cancelled() {
                    return;
                }
                let champion = player.champion_id.and_then(|champion_id| {
                    champion_snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.champion(champion_id))
                });
                let Some(analysis) = analyses.get(&player.puuid) else {
                    warn!("{} 无有效战绩，跳过评分", player.display_name);
                    continue;
                };
                let champion_name = player.champion_id.map_or_else(String::new, |id| {
                    static_data
                        .as_ref()
                        .map_or_else(String::new, |data| data.champion_name(id).to_owned())
                });
                let champion_icon = if let Some(champion_id) = player.champion_id {
                    self.icons
                        .champion(&self.api, &self.static_data, champion_id)
                        .await
                        .map(|icon| (*icon).clone())
                } else {
                    None
                };
                let row = score_row(
                    &player.display_name,
                    champion_name,
                    champion_icon,
                    analysis,
                    champion,
                );
                let _ = self
                    .event_tx
                    .send(AppEvent::ScoutScore {
                        puuid: player.puuid.clone(),
                        row,
                        target,
                    })
                    .await;
            }
        }

        let stats = self.repository.stats();
        info!(
            "[Scout] 分析任务结束：战绩命中 {}/{}，对局详情命中 {}/{}",
            stats.history_hits,
            stats.history_hits + stats.history_misses,
            stats.game_hits,
            stats.game_hits + stats.game_misses
        );
    }

    async fn champion_snapshot(
        &self,
        options: &ScoutOptions,
        game_mode: Option<&str>,
    ) -> Option<Arc<ChampionDataSnapshot>> {
        if !options.champion_data_enabled {
            return None;
        }
        let mode = champion_data::resolve_mode(options.champion_data_mode, game_mode)?;
        let region = self.api.get_region().await.ok()?;
        let source = champion_data::resolve_source(options.champion_data_source, &region)?;
        self.champion_data.snapshot(mode, source, &region).await
    }

    async fn fetch_histories(
        &self,
        players: &[(String, String)],
        count: usize,
        repository: &Arc<MatchRepository>,
        token: &CancellationToken,
    ) -> HashMap<String, Vec<MatchData>> {
        let mut join_set = JoinSet::new();
        for (puuid, _) in players {
            if token.is_cancelled() {
                break;
            }
            let api = self.api.clone();
            let repository = repository.clone();
            let puuid = puuid.clone();
            join_set.spawn(async move {
                let history = repository.history(&api, &puuid, count).await;
                (puuid, history)
            });
        }

        let mut histories = HashMap::new();
        while let Some(Ok((puuid, history))) = join_set.join_next().await {
            match history {
                Ok(games) => {
                    histories.insert(puuid, games);
                }
                Err(error) => {
                    warn!(
                        "PUUID={} 战绩拉取失败: {error}",
                        &puuid[..8.min(puuid.len())]
                    );
                }
            }
        }
        histories
    }

    async fn analyze_players(
        &self,
        players: &[(String, String)],
        histories: &HashMap<String, Vec<MatchData>>,
        repository: &Arc<MatchRepository>,
        token: &CancellationToken,
    ) -> HashMap<String, PlayerAnalysis> {
        let mut join_set = JoinSet::new();
        for (puuid, _) in players {
            if token.is_cancelled() {
                break;
            }
            let Some(games) = histories.get(puuid).cloned() else {
                continue;
            };
            let api = self.api.clone();
            let repository = repository.clone();
            let puuid = puuid.clone();
            join_set.spawn(async move {
                let hydrated = hydrate_history(&api, &puuid, games, &repository).await;
                let analysis = player_analysis::analyze_player(&puuid, &hydrated);
                (puuid, analysis)
            });
        }

        let mut analyses = HashMap::new();
        while let Some(Ok((puuid, analysis))) = join_set.join_next().await {
            if let Some(analysis) = analysis {
                analyses.insert(puuid, analysis);
            }
        }
        analyses
    }
}

/// 摘要战绩缺少参与者统计时，按需拉取单局详情补全。
async fn hydrate_history(
    api: &LcuClient,
    puuid: &str,
    games: Vec<MatchData>,
    repository: &MatchRepository,
) -> Vec<MatchData> {
    let mut budget = DETAIL_FETCH_LIMIT;
    let mut hydrated = Vec::with_capacity(games.len());

    for game in games {
        if has_full_team(&game, puuid) {
            hydrated.push(game);
            continue;
        }
        if budget == 0 {
            continue;
        }
        let Some(game_id) = game.game_id else {
            continue;
        };
        if let Ok(detail) = repository.game(api, game_id).await {
            if has_full_team(&detail, puuid) {
                hydrated.push(detail);
                budget -= 1;
            }
        }
    }

    hydrated
}

fn has_full_team(game: &MatchData, puuid: &str) -> bool {
    game.participants.len() > 1 && game.stats_for(puuid).is_some()
}

fn score_row(
    name: &str,
    champion_name: String,
    champion_icon: Option<GameIcon>,
    analysis: &PlayerAnalysis,
    champion: Option<&ChampionStat>,
) -> ScoreRow {
    ScoreRow {
        name: name.to_owned(),
        champion_name,
        champion_icon,
        score: analysis.akari.total,
        kda: analysis.avg_kda,
        win_rate: analysis.win_rate,
        damage_gold_efficiency: analysis.avg_damage_gold_efficiency,
        champion_win_rate: champion.and_then(|champion| champion.win_rate),
        champion_tier: champion.and_then(|champion| champion.tier),
    }
}
