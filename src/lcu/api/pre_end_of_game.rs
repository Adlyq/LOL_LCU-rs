//! 结算前序列事件接口。

use crate::lcu::api::{LcuApiError, LcuClient};

impl LcuClient {
    /// 完成结算前的序列事件，例如 `missions-celebration`。
    pub async fn complete_pre_end_of_game_sequence(&self, name: &str) -> Result<(), LcuApiError> {
        self.post_json(&format!("/lol-pre-end-of-game/v1/complete/{name}"), None)
            .await?;
        Ok(())
    }
}
