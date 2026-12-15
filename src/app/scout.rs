//! 战绩、组队与评分分析服务。

use std::collections::HashMap;
use std::sync::Arc;

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::sleep;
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
};
use crate::providers::static_data::StaticDataService;

const DETAIL_FETCH_LIMIT: usize = 8;
const HISTORY_RETRY_DELAY: Duration = Duration::from_millis(700);

/// 单个玩家的战绩与分析结果。
type PlayerScoutResult = (String, Option<(Vec<MatchData>, PlayerAnalysis)>);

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
        generation: u64,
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

        let static_data = self.static_data.get().await;

        // 先用占位行显示双方名单，后续按玩家更新。
        for (target, team) in [
            (ScoutTarget::MyTeam, &my_team),
            (ScoutTarget::EnemyTeam, &their_team),
        ] {
            for player in team {
                let champion_name = player.champion_id.map_or_else(String::new, |champion_id| {
                    static_data.as_ref().map_or_else(String::new, |data| {
                        data.champion_name(champion_id).to_owned()
                    })
                });
                let row = ScoreRow::pending(
                    &player.display_name,
                    player.champion_id.unwrap_or(0),
                    champion_name,
                );
                let _ = self
                    .event_tx
                    .send(AppEvent::ScoutScore {
                        generation,
                        puuid: player.puuid.clone(),
                        row,
                        target,
                    })
                    .await;
            }
        }
        let _ = self
            .event_tx
            .send(AppEvent::ScoutResult {
                generation,
                puuid: "TEAM_PREMADE".to_string(),
                rows: vec![HudRow {
                    text: "组黑分析加载中…".to_owned(),
                    kind: HudRowKind::Premade,
                    icons: Vec::new(),
                }],
                target: ScoutTarget::Premade,
            })
            .await;
        if token.is_cancelled() {
            return;
        }

        // 每个玩家独立拉取战绩、分析并加载图标，完成后立即更新自己的行。
        let mut join_set: JoinSet<PlayerScoutResult> = JoinSet::new();
        for (target, team) in [
            (ScoutTarget::MyTeam, &my_team),
            (ScoutTarget::EnemyTeam, &their_team),
        ] {
            for player in team {
                if token.is_cancelled() {
                    break;
                }
                let api = self.api.clone();
                let repository = self.repository.clone();
                let icons = self.icons.clone();
                let static_data_service = self.static_data.clone();
                let event_tx = self.event_tx.clone();
                let names = static_data.clone();
                let puuid = player.puuid.clone();
                let display_name = player.display_name.clone();
                let champion_id = player.champion_id;
                let count = options.history_count;
                let token = token.clone();
                join_set.spawn(async move {
                    if token.is_cancelled() {
                        return (puuid, None);
                    }
                    let champion_name = champion_id.map_or_else(String::new, |champion_id| {
                        names.as_ref().map_or_else(String::new, |data| {
                            data.champion_name(champion_id).to_owned()
                        })
                    });
                    let send_failed = |event_tx: mpsc::Sender<AppEvent>,
                                       puuid: String,
                                       display_name: String,
                                       champion_name: String,
                                       champion_id: Option<i64>,
                                       target: ScoutTarget| async move {
                        let row = ScoreRow::failed(
                            &display_name,
                            champion_id.unwrap_or(0),
                            champion_name,
                        );
                        let _ = event_tx
                            .send(AppEvent::ScoutScore {
                                generation,
                                puuid,
                                row,
                                target,
                            })
                            .await;
                    };
                    let mut history = repository.history(&api, &puuid, count).await;
                    if history.is_err() && !token.is_cancelled() {
                        sleep(HISTORY_RETRY_DELAY).await;
                        if !token.is_cancelled() {
                            history = repository.history(&api, &puuid, count).await;
                        }
                    }
                    let history = match history {
                        Ok(games) => games,
                        Err(error) => {
                            warn!(
                                "PUUID={} 战绩拉取失败: {error}",
                                &puuid[..8.min(puuid.len())]
                            );
                            if !token.is_cancelled() {
                                send_failed(
                                    event_tx,
                                    puuid.clone(),
                                    display_name,
                                    champion_name,
                                    champion_id,
                                    target,
                                )
                                .await;
                            }
                            return (puuid, None);
                        }
                    };
                    let hydrated = hydrate_history(&api, &puuid, history, &repository).await;
                    if token.is_cancelled() {
                        return (puuid, None);
                    }
                    let Some(analysis) = player_analysis::analyze_player(&puuid, &hydrated) else {
                        warn!("{} 无有效战绩", display_name);
                        send_failed(
                            event_tx,
                            puuid.clone(),
                            display_name,
                            champion_name,
                            champion_id,
                            target,
                        )
                        .await;
                        return (puuid, None);
                    };
                    let champion_icon = match champion_id {
                        Some(champion_id) => icons
                            .champion(&api, &static_data_service, champion_id)
                            .await
                            .map(|icon| (*icon).clone()),
                        None => None,
                    };
                    if token.is_cancelled() {
                        return (puuid, None);
                    }
                    let row = score_row(
                        &display_name,
                        champion_id.unwrap_or(0),
                        champion_name,
                        champion_icon,
                        &analysis,
                    );
                    let _ = event_tx
                        .send(AppEvent::ScoutScore {
                            generation,
                            puuid: puuid.clone(),
                            row,
                            target,
                        })
                        .await;
                    (puuid, Some((hydrated, analysis)))
                });
            }
        }

        // 英雄数据与战绩并行获取，到达后由 MainLoop 回填评分行的英雄列。
        let champion_snapshot = self.champion_snapshot(&options, game_mode.as_deref()).await;
        if let Some(snapshot) = &champion_snapshot {
            let _ = self
                .event_tx
                .send(AppEvent::ChampionData {
                    generation,
                    snapshot: snapshot.clone(),
                })
                .await;
            let _ = self
                .event_tx
                .send(AppEvent::ScoutNotice {
                    generation,
                    message: None,
                })
                .await;
        } else if options.champion_data_enabled {
            let _ = self
                .event_tx
                .send(AppEvent::ScoutNotice {
                    generation,
                    message: Some("英雄数据加载失败".to_owned()),
                })
                .await;
        }

        let mut histories = HashMap::new();
        let mut analyses = HashMap::new();
        while let Some(result) = join_set.join_next().await {
            if token.is_cancelled() {
                return;
            }
            if let Ok((puuid, Some((games, analysis)))) = result {
                histories.insert(puuid.clone(), games);
                analyses.insert(puuid, analysis);
            }
        }
        if token.is_cancelled() {
            return;
        }
        if !analyses.is_empty() {
            let (my_result, their_result) = premade::analyze_teams(
                &my_team,
                &their_team,
                &histories,
                &analyses,
                options.threshold,
            );
            let mut premade_rows = Vec::new();
            for line in premade::build_premade_lines(&my_result, &their_result, my_side, their_side)
            {
                if token.is_cancelled() {
                    return;
                }
                let mut icons = Vec::new();
                for champion_id in line.champion_ids {
                    if token.is_cancelled() {
                        return;
                    }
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
                    generation,
                    puuid: "TEAM_PREMADE".to_string(),
                    rows: premade_rows,
                    target: ScoutTarget::Premade,
                })
                .await;
        } else {
            let _ = self
                .event_tx
                .send(AppEvent::ScoutResult {
                    generation,
                    puuid: "TEAM_PREMADE".to_string(),
                    rows: vec![HudRow {
                        text: "组黑分析失败（无有效战绩）".to_owned(),
                        kind: HudRowKind::Premade,
                        icons: Vec::new(),
                    }],
                    target: ScoutTarget::Premade,
                })
                .await;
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
    champion_id: i64,
    champion_name: String,
    champion_icon: Option<GameIcon>,
    analysis: &PlayerAnalysis,
) -> ScoreRow {
    ScoreRow {
        name: name.to_owned(),
        champion_id,
        champion_name,
        champion_icon,
        score: Some(analysis.akari.total),
        kda: Some(analysis.avg_kda),
        win_rate: Some(analysis.win_rate),
        damage_gold_efficiency: Some(analysis.avg_damage_gold_efficiency),
        champion_win_rate: None,
        champion_tier: None,
        failed: false,
    }
}
