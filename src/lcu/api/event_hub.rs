//! 活动中心奖励接口（参考 `LeagueAkari` 的 Event Hub Claim Tool）。

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::EventHubEvent;

impl LcuClient {
    /// 获取活动列表。
    pub async fn get_event_hub_events(&self) -> Result<Vec<EventHubEvent>, LcuApiError> {
        let value = self.get_json("/lol-event-hub/v1/events").await?;
        Ok(serde_json::from_value(value)?)
    }

    /// 一键领取活动奖励轨道。
    pub async fn claim_event_reward_track(&self, event_id: &str) -> Result<(), LcuApiError> {
        let _ = self
            .post_json(
                &format!("/lol-event-hub/v1/events/{event_id}/reward-track/claim-all"),
                None,
            )
            .await?;
        Ok(())
    }
}
