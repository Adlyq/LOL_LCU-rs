//! 奖励选择接口（参考 `LeagueAkari` 的 Rewards Claim Tool）。

use serde_json::json;

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::RewardGrant;

impl LcuClient {
    /// 获取指定状态的奖励授权列表。
    pub async fn get_reward_grants(
        &self,
        status: Option<&str>,
    ) -> Result<Vec<RewardGrant>, LcuApiError> {
        let endpoint = match status {
            Some(status) => format!("/lol-rewards/v1/grants?status={status}"),
            None => "/lol-rewards/v1/grants".to_owned(),
        };
        let value = self.get_json(&endpoint).await?;
        Ok(serde_json::from_value(value)?)
    }

    /// 提交奖励授权选择。
    pub async fn select_reward_grant(
        &self,
        grant_id: &str,
        reward_group_id: &str,
        selections: &[String],
    ) -> Result<(), LcuApiError> {
        let body = json!({
            "grantId": grant_id,
            "rewardGroupId": reward_group_id,
            "selections": selections,
        });
        let _ = self
            .post_json(
                &format!("/lol-rewards/v1/grants/{grant_id}/select"),
                Some(body),
            )
            .await?;
        Ok(())
    }
}
