//! 任务奖励领取接口（参考 `LeagueAkari` 的 Missions Claim Tool）。

use serde_json::json;

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::Mission;

impl LcuClient {
    /// 获取任务列表。
    pub async fn get_missions(&self) -> Result<Vec<Mission>, LcuApiError> {
        let value = self.get_json("/lol-missions/v1/missions").await?;
        Ok(serde_json::from_value(value)?)
    }

    /// 提交任务的奖励组选择。
    pub async fn put_player_mission(
        &self,
        mission_id: &str,
        reward_groups: &[String],
    ) -> Result<(), LcuApiError> {
        let body = json!({ "rewardGroups": reward_groups });
        let _ = self
            .put_json(&format!("/lol-missions/v1/player/{mission_id}"), Some(body))
            .await?;
        Ok(())
    }
}
