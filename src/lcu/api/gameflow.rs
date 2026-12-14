//! 游戏阶段与客户端控制接口。

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::GameflowSession;

/// 游戏流程阶段字符串常量。
pub const NONE: &str = "None";
pub const LOBBY: &str = "Lobby";
pub const MATCHMAKING: &str = "Matchmaking";
pub const READY_CHECK: &str = "ReadyCheck";
pub const CHAMP_SELECT: &str = "ChampSelect";
pub const GAME_START: &str = "GameStart";
pub const IN_PROGRESS: &str = "InProgress";
pub const RECONNECT: &str = "Reconnect";
pub const WAITING_FOR_STATS: &str = "WaitingForStats";
pub const PRE_END_OF_GAME: &str = "PreEndOfGame";
pub const END_OF_GAME: &str = "EndOfGame";
pub const TERMINATED_IN_ERROR: &str = "TerminatedInError";

impl LcuClient {
    /// 获取当前游戏流程阶段字符串（如 `"ChampSelect"`）。
    pub async fn get_gameflow_phase(&self) -> Result<String, LcuApiError> {
        let v = self.get_json("/lol-gameflow/v1/gameflow-phase").await?;
        Ok(v.as_str().unwrap_or("None").to_owned())
    }

    pub async fn get_gameflow_session(&self) -> Result<GameflowSession, LcuApiError> {
        let value = self.get_json("/lol-gameflow/v1/session").await?;
        serde_json::from_value(value).map_err(LcuApiError::from)
    }

    /// 获取 Riot 客户端缩放比例。
    pub async fn get_riotclient_zoom_scale(&self) -> Result<f64, LcuApiError> {
        let v = self.get_json("/riotclient/zoom-scale").await?;
        v.as_f64()
            .ok_or_else(|| LcuApiError::Other(format!("无效的 zoom-scale 响应: {v:?}")))
    }

    /// 热重载 LCU 客户端界面（不会断开排队 / 游戏连接）。
    pub async fn reload_ux(&self) -> Result<(), LcuApiError> {
        self.post_json("/riotclient/kill-and-restart-ux", None)
            .await?;
        Ok(())
    }

    /// 重新连接正在进行的对局。
    pub async fn reconnect(&self) -> Result<(), LcuApiError> {
        self.post_json("/lol-gameflow/v1/reconnect", None).await?;
        Ok(())
    }

    /// 当前客户端区服（小写，如 `hn1`、`kr`）。
    pub async fn get_region(&self) -> Result<String, LcuApiError> {
        let value = self.get_json("/riotclient/region-locale").await?;
        let region = value
            .get("region")
            .and_then(|region| region.as_str())
            .unwrap_or_default();
        if !region.is_empty() {
            return Ok(region.to_lowercase());
        }

        let web_region = value
            .get("webRegion")
            .and_then(|region| region.as_str())
            .unwrap_or_default();
        if web_region.eq_ignore_ascii_case("tencent") {
            return Ok("tencent".to_owned());
        }

        let locale = value
            .get("locale")
            .and_then(|locale| locale.as_str())
            .unwrap_or_default();
        if locale.eq_ignore_ascii_case("zh_cn") {
            return Ok("tencent".to_owned());
        }

        Ok(String::new())
    }
}
