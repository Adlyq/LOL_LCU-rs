//! 战绩与组队分析服务。

use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::info;

use crate::app::event::{AppEvent, ScoutTarget};
use crate::app::matches::MatchRepository;
use crate::app::premade::{self, PlayerInfo, TeamSnapshot};
use crate::app::prophet;
use crate::lcu::api::LcuClient;
use crate::lcu::dto::MatchData;

pub struct ScoutService {
    api: LcuClient,
    event_tx: mpsc::Sender<AppEvent>,
}

impl ScoutService {
    pub fn new(api: LcuClient, event_tx: mpsc::Sender<AppEvent>) -> Self {
        Self { api, event_tx }
    }

    /// 执行完整的对局分析 (组黑 + 战绩)。
    pub async fn execute_full_scout(&self, snapshot: TeamSnapshot, token: CancellationToken) {
        let api = self.api.clone();
        let event_tx = self.event_tx.clone();
        let TeamSnapshot {
            my_team,
            their_team,
            my_side,
            their_side,
        } = snapshot;
        let to_pair = |player: PlayerInfo| (player.puuid, player.display_name);
        let my_team: Vec<(String, String)> = my_team.into_iter().map(to_pair).collect();
        let their_team: Vec<(String, String)> = their_team.into_iter().map(to_pair).collect();

        info!(
            "[Scout] 启动全量分析: 我方 {} 人, 对方 {} 人",
            my_team.len(),
            their_team.len()
        );

        let matches = MatchRepository::shared();

        // 1. 组黑分析
        if token.is_cancelled() {
            return;
        }

        let (my_res, their_res) = premade::analyze_premade(
            &api,
            my_team.clone(),
            their_team.clone(),
            2,
            20,
            matches.clone(),
        )
        .await;
        let premade_message =
            premade::format_premade_message(&my_res, &their_res, my_side, their_side);

        if token.is_cancelled() {
            return;
        }
        let _ = event_tx
            .send(AppEvent::ScoutResult {
                puuid: "TEAM_PREMADE".to_string(),
                content: premade_message,
                grade: None,
                target: ScoutTarget::Premade,
            })
            .await;

        // 2. Prophet 评分分析
        let mut join_set = JoinSet::new();

        let teams = [
            (my_team, ScoutTarget::MyTeam),
            (their_team, ScoutTarget::EnemyTeam),
        ];
        for (team, target) in teams {
            for (puuid, name) in team {
                let api_clone = api.clone();
                let token_clone = token.clone();
                let player_repository = matches.clone();
                join_set.spawn(async move {
                    if token_clone.is_cancelled() {
                        return None;
                    }
                    let (content, grade) =
                        Self::scout_player(&api_clone, &puuid, &name, player_repository).await;
                    Some((puuid, content, grade, target))
                });
            }
        }

        while let Some(Ok(res)) = join_set.join_next().await {
            if token.is_cancelled() {
                break;
            }
            if let Some((puuid, content, grade, target)) = res {
                let _ = event_tx
                    .send(AppEvent::ScoutResult {
                        puuid,
                        content,
                        grade,
                        target,
                    })
                    .await;
            }
        }
        let stats = matches.stats();
        info!(
            "[Scout] 分析任务结束：战绩命中 {}/{}，对局详情命中 {}/{}",
            stats.history_hits,
            stats.history_hits + stats.history_misses,
            stats.game_hits,
            stats.game_hits + stats.game_misses
        );
    }

    async fn scout_player(
        api: &LcuClient,
        puuid: &str,
        name: &str,
        repository: Arc<MatchRepository>,
    ) -> (String, Option<String>) {
        // 1. 获取战绩摘要（缓存 20 场，评分只用最近 8 场）
        let history = match repository.history(api, puuid, 20).await {
            Ok(v) => v,
            Err(_) => return (format!("-- {} 评分:获取战绩失败", name), None),
        };

        let games = history
            .get("games")
            .and_then(|v| {
                if v.is_array() {
                    Some(v)
                } else {
                    v.get("games")
                }
            })
            .and_then(|v| v.as_array());

        let Some(matches) = games else {
            return (format!("-- {} 评分:无战绩数据", name), None);
        };
        let recent_values = &matches[..matches.len().min(8)];

        // 2. 并发获取每场比赛的详细数据 (用于计算伤害占比等)
        let mut detailed_values = Vec::new();
        let mut join_set = JoinSet::new();

        for m in recent_values {
            if let Some(game_id) = m.get("gameId").and_then(|v| v.as_i64()) {
                let api_clone = api.clone();
                let repository = repository.clone();
                join_set.spawn(async move { repository.game(&api_clone, game_id).await });
            }
        }

        while let Some(Ok(res)) = join_set.join_next().await {
            if let Ok(game_val) = res {
                detailed_values.push(game_val);
            }
        }

        let detailed_matches: Vec<MatchData> = detailed_values
            .into_iter()
            .filter_map(|value| serde_json::from_value(value).ok())
            .collect();
        let recent_matches: Vec<MatchData> = recent_values
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect();

        // 3. 使用详细数据进行评分计算 (AkariScore)
        let analysis_data = if !detailed_matches.is_empty() {
            detailed_matches.as_slice()
        } else {
            recent_matches.as_slice()
        };

        if let Some(rating) = prophet::calculate_player_rating(puuid, analysis_data) {
            let grade = prophet::get_grade_name(rating.score);
            return (
                format!(
                    "{} {} 评分:{:.1} KDA:{:.1} 胜率:{:.0}%",
                    grade,
                    name,
                    rating.score,
                    rating.avg_kda,
                    rating.win_rate * 100.0
                ),
                Some(grade.to_owned()),
            );
        }

        (format!("-- {} 评分:计算失败", name), None)
    }
}
