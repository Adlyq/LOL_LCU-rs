//! LCU JSON 的边界类型：在 WS/API 入口解析，领域层只消费这些类型。

use serde::Deserialize;
use serde_json::Value;

/// WebSocket / 初始同步产生的领域通知。
#[derive(Debug, Clone)]
pub enum LcuNotification {
    /// 游戏流程阶段，如 `ChampSelect`。
    GameflowPhase(String),
    /// 选人会话快照。
    ChampSelect(ChampSelectSession),
    /// 就绪检查状态。
    ReadyCheck(ReadyCheckState),
    /// 结算前序列事件名，如 `missions-celebration`。
    PreEndOfGameSequence(String),
}

impl LcuNotification {
    /// 按 URI 解析 LCU JSON；不关心或无法解析时返回 `None`。
    pub fn parse(uri: &str, payload: Value) -> Option<Self> {
        match uri {
            "/lol-gameflow/v1/gameflow-phase" => payload
                .as_str()
                .map(|phase| Self::GameflowPhase(phase.to_owned())),
            "/lol-champ-select/v1/session" => {
                serde_json::from_value(payload).ok().map(Self::ChampSelect)
            }
            "/lol-matchmaking/v1/ready-check" => {
                serde_json::from_value(payload).ok().map(Self::ReadyCheck)
            }
            "/lol-pre-end-of-game/v1/currentSequenceEvent" => payload
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(|name| Self::PreEndOfGameSequence(name.to_owned())),
            _ => None,
        }
    }
}

/// 就绪检查的最小快照。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadyCheckState {
    pub state: String,
}

/// 选人会话快照。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChampSelectSession {
    pub my_team: Vec<ChampSelectPlayer>,
    pub their_team: Vec<ChampSelectPlayer>,
    pub local_player_cell_id: Option<i64>,
    pub bench_champion_ids: Vec<i64>,
    pub bench_champions: Vec<BenchChampion>,
}

impl ChampSelectSession {
    /// 板凳席英雄 ID；优先使用 `benchChampionIds`，否则读 `benchChampions`。
    pub fn bench_ids(&self) -> Vec<i64> {
        if !self.bench_champion_ids.is_empty() {
            return self.bench_champion_ids.clone();
        }
        self.bench_champions
            .iter()
            .filter_map(|champion| champion.champion_id)
            .collect()
    }

    /// 本地玩家。
    pub fn local_player(&self) -> Option<&ChampSelectPlayer> {
        let cell_id = self.local_player_cell_id?;
        self.my_team
            .iter()
            .find(|player| player.cell_id == Some(cell_id))
    }
}

/// 选人会话中的玩家。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChampSelectPlayer {
    pub puuid: Option<String>,
    pub summoner_id: Option<i64>,
    pub game_name: Option<String>,
    pub tag_line: Option<String>,
    pub display_name: Option<String>,
    pub summoner_name: Option<String>,
    pub champion_id: Option<i64>,
    pub team: Option<u32>,
    pub cell_id: Option<i64>,
}

/// 板凳席英雄。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BenchChampion {
    pub champion_id: Option<i64>,
}

/// 游戏进行中的会话；`gameData` 存在时优先使用它。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GameflowSession {
    pub game_data: Option<GameData>,
    #[serde(flatten)]
    pub root: GameData,
}

impl GameflowSession {
    /// 返回实际的游戏数据（兼容 `gameData` 嵌套与根节点两种结构）。
    pub fn data(&self) -> &GameData {
        self.game_data.as_ref().unwrap_or(&self.root)
    }
}

/// 游戏数据中的双方与参与者。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GameData {
    pub team_one: Vec<GameflowPlayer>,
    pub team_two: Vec<GameflowPlayer>,
    pub my_team: Vec<GameflowPlayer>,
    pub their_team: Vec<GameflowPlayer>,
    pub participants: Vec<GameflowPlayer>,
    pub local_player: Option<GameflowPlayer>,
    pub player_champion_selections: Vec<GameflowPlayer>,
    pub queue: Option<GameQueue>,
}

/// 当前对局的队列信息。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GameQueue {
    pub id: Option<i64>,
    pub game_mode: Option<String>,
    pub r#type: Option<String>,
}

/// 游戏进行中的玩家。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GameflowPlayer {
    pub puuid: Option<String>,
    pub summoner_id: Option<i64>,
    pub game_name: Option<String>,
    pub tag_line: Option<String>,
    pub display_name: Option<String>,
    pub champion_id: Option<i64>,
    pub team_id: Option<i64>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{LcuNotification, MatchData};

    #[test]
    fn parses_champ_select_notification() {
        let payload = json!({
            "myTeam": [
                {
                    "puuid": "mine",
                    "gameName": "Blue",
                    "tagLine": "001",
                    "team": 100,
                    "cellId": 0,
                    "championId": 5
                }
            ],
            "theirTeam": [],
            "localPlayerCellId": 0,
            "benchChampionIds": [5, 6]
        });

        let notification = LcuNotification::parse("/lol-champ-select/v1/session", payload)
            .expect("选人会话应能解析");
        let LcuNotification::ChampSelect(session) = notification else {
            panic!("应解析为 ChampSelect");
        };

        assert_eq!(session.bench_ids(), vec![5, 6], "应读取 benchChampionIds");
        assert_eq!(
            session.local_player().and_then(|player| player.champion_id),
            Some(5),
            "应能按 localPlayerCellId 找到本地玩家"
        );
    }

    #[test]
    fn ignores_unrelated_uri() {
        assert!(
            LcuNotification::parse("/lol-summoner/v1/current-summoner", json!({})).is_none(),
            "不关心的 URI 应返回 None"
        );
    }

    #[test]
    fn parses_gameflow_player_champion_selections() {
        use super::GameflowSession;

        let session: GameflowSession = serde_json::from_value(json!({
            "gameData": {
                "playerChampionSelections": [
                    { "puuid": "me", "championId": 4 }
                ],
                "localPlayer": { "puuid": "me" }
            }
        }))
        .expect("游戏内会话应能解析");

        assert_eq!(
            session.data().player_champion_selections[0].champion_id,
            Some(4),
            "应从 playerChampionSelections 读到本局英雄"
        );
    }

    #[test]
    fn parses_pre_end_of_game_sequence() {
        let notification = LcuNotification::parse(
            "/lol-pre-end-of-game/v1/currentSequenceEvent",
            json!({ "name": "missions-celebration" }),
        )
        .expect("结算前序列事件应能解析");

        assert!(matches!(
            notification,
            LcuNotification::PreEndOfGameSequence(name) if name == "missions-celebration"
        ));
    }

    #[test]
    fn finds_participant_by_direct_puuid() {
        let game: MatchData = serde_json::from_value(json!({
            "participants": [
                { "participantId": 1, "teamId": 100, "puuid": "p", "stats": { "kills": 1 } }
            ]
        }))
        .expect("SGP 风格参与者应能解析");

        assert!(
            game.stats_for("p").is_some(),
            "缺少身份表时应回退到参与者自带的 puuid"
        );
    }
}

/// 单场对局数据（详细战绩或摘要战绩）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MatchData {
    pub game_id: Option<i64>,
    #[serde(default)]
    pub game_mode: Option<String>,
    pub game_duration: Option<f64>,
    pub participants: Vec<MatchParticipant>,
    pub participant_identities: Option<Vec<ParticipantIdentity>>,
}

impl MatchData {
    /// 按 `participantId` 返回 PUUID（身份表优先，其次参与者自带字段）。
    pub fn participant_puuid(&self, participant_id: i64) -> Option<&str> {
        if let Some(identities) = self.participant_identities.as_ref() {
            if let Some(puuid) = identities
                .iter()
                .find(|identity| identity.participant_id == participant_id)
                .and_then(|identity| identity.player.puuid.as_deref())
            {
                return Some(puuid);
            }
        }
        self.participants
            .iter()
            .find(|participant| participant.participant_id == participant_id)
            .and_then(|participant| participant.puuid.as_deref())
    }

    /// 按 `participantId` 返回玩家展示名（`gameName#tagLine` 优先）。
    pub fn identity_name(&self, participant_id: i64) -> String {
        let Some(identities) = self.participant_identities.as_ref() else {
            return String::new();
        };
        let Some(identity) = identities
            .iter()
            .find(|identity| identity.participant_id == participant_id)
        else {
            return String::new();
        };
        let player = &identity.player;
        if let Some(game_name) = player
            .game_name
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            return player
                .tag_line
                .as_deref()
                .filter(|value| !value.is_empty())
                .map_or_else(
                    || game_name.to_owned(),
                    |tag_line| format!("{game_name}#{tag_line}"),
                );
        }
        if let Some(name) = player
            .summoner_name
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            return name.to_owned();
        }
        player
            .puuid
            .as_deref()
            .map_or_else(String::new, |puuid| puuid[..8.min(puuid.len())].to_owned())
    }

    /// 按 PUUID 找到自己的参与者（优先身份表，其次参与者自带的 `puuid`）。
    pub fn participant_for(&self, puuid: &str) -> Option<&MatchParticipant> {
        if let Some(identities) = self.participant_identities.as_ref() {
            if let Some(participant_id) = identities
                .iter()
                .find(|identity| identity.player.puuid.as_deref() == Some(puuid))
                .map(|identity| identity.participant_id)
            {
                return self
                    .participants
                    .iter()
                    .find(|participant| participant.participant_id == participant_id);
            }
        }
        self.participants
            .iter()
            .find(|participant| participant.puuid.as_deref() == Some(puuid))
    }

    /// 按 PUUID 找到自己的统计。
    pub fn stats_for(&self, puuid: &str) -> Option<&ParticipantStats> {
        self.participant_for(puuid)
            .map(|participant| &participant.stats)
    }

    /// 摘要战绩中的自己（通常为第一个参与者）。
    pub fn first_stats(&self) -> Option<&ParticipantStats> {
        self.participants
            .first()
            .map(|participant| &participant.stats)
    }
}

/// 对局参与者。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MatchParticipant {
    pub participant_id: i64,
    pub team_id: Option<i64>,
    pub puuid: Option<String>,
    pub champion_id: Option<i64>,
    pub physical_damage_dealt_to_champions: Option<f64>,
    pub magic_damage_dealt_to_champions: Option<f64>,
    pub true_damage_dealt_to_champions: Option<f64>,
    pub physical_damage_taken: Option<f64>,
    #[serde(alias = "magicalDamageTaken")]
    pub magic_damage_taken: Option<f64>,
    pub true_damage_taken: Option<f64>,
    pub item0: Option<i64>,
    pub item1: Option<i64>,
    pub item2: Option<i64>,
    pub item3: Option<i64>,
    pub item4: Option<i64>,
    pub item5: Option<i64>,
    pub item6: Option<i64>,
    pub stats: ParticipantStats,
}

impl MatchParticipant {
    /// 对英雄的物理/法术/真实伤害；优先读取参与者顶层（SGP），否则用 `stats`（LCU）。
    pub fn damage_by_type(&self) -> (f64, f64, f64) {
        let pick =
            |top: Option<f64>, fallback: f64| top.filter(|value| *value > 0.0).unwrap_or(fallback);
        (
            pick(
                self.physical_damage_dealt_to_champions,
                self.stats.physical_damage_dealt_to_champions,
            ),
            pick(
                self.magic_damage_dealt_to_champions,
                self.stats.magic_damage_dealt_to_champions,
            ),
            pick(
                self.true_damage_dealt_to_champions,
                self.stats.true_damage_dealt_to_champions,
            ),
        )
    }

    /// 承受的物理/法术/真实伤害；缺失时回退到总承伤。
    pub fn damage_taken_by_type(&self) -> (f64, f64, f64) {
        let pick =
            |top: Option<f64>, fallback: f64| top.filter(|value| *value > 0.0).unwrap_or(fallback);
        let physical = pick(self.physical_damage_taken, self.stats.physical_damage_taken);
        let magic = pick(self.magic_damage_taken, self.stats.magic_damage_taken);
        let true_damage = pick(self.true_damage_taken, self.stats.true_damage_taken);
        if physical + magic + true_damage <= 0.0 && self.stats.total_damage_taken > 0.0 {
            (self.stats.total_damage_taken, 0.0, 0.0)
        } else {
            (physical, magic, true_damage)
        }
    }

    /// 出装 ID；优先读取参与者顶层（SGP），否则回退到 `stats`（LCU）。
    pub fn item_ids(&self) -> Vec<i64> {
        let direct = [
            self.item0, self.item1, self.item2, self.item3, self.item4, self.item5, self.item6,
        ]
        .into_iter()
        .flatten()
        .filter(|item| *item > 0)
        .collect::<Vec<_>>();
        if !direct.is_empty() {
            return direct;
        }
        self.stats.item_ids()
    }
}

/// 参与者身份。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ParticipantIdentity {
    pub participant_id: i64,
    pub player: PlayerIdentity,
}

/// 身份中的玩家信息。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerIdentity {
    pub puuid: Option<String>,
    pub summoner_id: Option<i64>,
    pub game_name: Option<String>,
    pub tag_line: Option<String>,
    pub summoner_name: Option<String>,
}

/// 对局统计。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ParticipantStats {
    pub kills: f64,
    pub deaths: f64,
    pub assists: f64,
    pub win: bool,
    pub total_damage_dealt_to_champions: f64,
    pub physical_damage_dealt_to_champions: f64,
    pub magic_damage_dealt_to_champions: f64,
    pub true_damage_dealt_to_champions: f64,
    pub total_damage_taken: f64,
    pub physical_damage_taken: f64,
    #[serde(alias = "magicalDamageTaken")]
    pub magic_damage_taken: f64,
    pub true_damage_taken: f64,
    pub gold_earned: f64,
    pub total_minions_killed: f64,
    pub neutral_minions_killed: f64,
    pub total_heal: f64,
    pub vision_score: f64,
    pub item0: Option<i64>,
    pub item1: Option<i64>,
    pub item2: Option<i64>,
    pub item3: Option<i64>,
    pub item4: Option<i64>,
    pub item5: Option<i64>,
    pub item6: Option<i64>,
}

impl ParticipantStats {
    /// 出装 ID（LCU 的 `stats.item0..6`）。
    pub fn item_ids(&self) -> Vec<i64> {
        [
            self.item0, self.item1, self.item2, self.item3, self.item4, self.item5, self.item6,
        ]
        .into_iter()
        .flatten()
        .filter(|item| *item > 0)
        .collect()
    }
}

/// 奖励选择策略配置。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardSelectionStrategy {
    pub max_selections_allowed: Option<usize>,
    pub min_selections_allowed: Option<usize>,
}

/// 奖励项名称。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardLocalizations {
    pub title: Option<String>,
}

/// 奖励项。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardItem {
    pub id: String,
    pub localizations: RewardLocalizations,
}

/// 奖励组。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardGroup {
    pub id: String,
    pub rewards: Vec<RewardItem>,
    pub selection_strategy_config: Option<RewardSelectionStrategy>,
}

/// 奖励授权信息。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardGrantInfo {
    pub id: String,
    pub status: String,
}

/// 待选奖励授权。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RewardGrant {
    pub info: RewardGrantInfo,
    pub reward_group: RewardGroup,
}

/// 任务奖励项。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MissionReward {
    pub reward_group: String,
    pub description: String,
}

/// 任务奖励策略。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MissionRewardStrategy {
    pub select_max_group_count: Option<usize>,
}

/// 任务。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Mission {
    pub id: String,
    pub internal_name: String,
    pub status: String,
    pub description: String,
    pub rewards: Vec<MissionReward>,
    pub reward_strategy: Option<MissionRewardStrategy>,
}

/// 活动信息。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventHubEventInfo {
    pub event_name: String,
    pub unclaimed_reward_count: Option<i64>,
}

/// 活动中心事件。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventHubEvent {
    pub event_id: String,
    pub event_info: EventHubEventInfo,
}
