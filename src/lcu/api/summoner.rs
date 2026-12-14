//! 召唤师信息接口。

use crate::lcu::api::{LcuApiError, LcuClient};
use serde_json::Value;

impl LcuClient {
    pub async fn get_current_summoner(&self) -> Result<Value, LcuApiError> {
        self.get_json("/lol-summoner/v1/current-summoner").await
    }
}
