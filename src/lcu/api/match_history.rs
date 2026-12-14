//! 战绩查询接口（LCU 本地缓存与 SGP 远程接口）。
//!
//! 本模块只做单次 HTTP 调用与反序列化；重试与数据源选择在
//! [`crate::app::matches::MatchRepository`]。

use serde_json::Value;

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::MatchData;

impl LcuClient {
    /// 获取单场游戏的详细统计数据。
    pub async fn get_game(&self, game_id: i64) -> Result<MatchData, LcuApiError> {
        let value = self
            .get_json(&format!("/lol-match-history/v1/games/{game_id}"))
            .await?;
        serde_json::from_value(value).map_err(LcuApiError::from)
    }

    // ── 凭据与 Token ───────────────────────────────────────────────

    /// 获取 Entitlements Token (X-Riot-Entitlements-JWT)。
    pub async fn get_entitlements_token(&self) -> Result<String, LcuApiError> {
        let v = self.get_json("/lol-entitlements/v1/token").await?;
        v.get("accessToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned())
            .ok_or_else(|| LcuApiError::Other("未找到 entitlements token".into()))
    }

    /// 获取 RSO Access Token (Authorization: Bearer ...)。
    pub async fn get_access_token(&self) -> Result<String, LcuApiError> {
        let v = self
            .get_json("/lol-rso-auth/v1/authorization/access-token")
            .await?;
        v.get("token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned())
            .ok_or_else(|| LcuApiError::Other("未找到 access token".into()))
    }

    // ── 战绩 (LCU + SGP) ───────────────────────────────────────────

    /// 从本地客户端读取指定 PUUID 的最近场次战绩。
    pub async fn get_match_history_lcu(
        &self,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        let end = count.saturating_sub(1);
        let endpoint =
            format!("/lol-match-history/v1/products/lol/{puuid}/matches?begIndex=0&endIndex={end}");
        let value = self.get_json(&endpoint).await?;
        Ok(parse_match_list(value))
    }

    /// 从 SGP 远程接口读取指定 PUUID 的最近场次战绩。
    pub async fn get_match_history_sgp(
        &self,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        let access_token = self.get_access_token().await?;
        let ent_token = self.get_entitlements_token().await?;

        let region = self
            .get_json("/riotclient/region-locale")
            .await
            .map(|v| {
                v.get("region")
                    .and_then(|s| s.as_str())
                    .unwrap_or("hn1")
                    .to_lowercase()
            })
            .unwrap_or_else(|_| "hn1".to_string());

        let url = if region.contains("hn")
            || region.contains("tj")
            || region.contains("sh")
            || region.contains("gz")
        {
            format!(
                "https://bgp.pallas.penta.qq.com/sgp/shno/v1/products/lol/player-history/v1/products/lol/{}/matches?begIndex=0&endIndex={}",
                puuid,
                count.saturating_sub(1)
            )
        } else {
            format!(
                "https://sgp.pvp.net/match-history-query/v1/products/lol/player/{}/SUMMARY?count={}",
                puuid, count
            )
        };

        let resp = self
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {access_token}"))
            .header("X-Riot-Entitlements-JWT", ent_token)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(LcuApiError::Http {
                status: resp.status().as_u16(),
                method: "GET (SGP)".into(),
                endpoint: url,
                body: resp.text().await.unwrap_or_default(),
            });
        }

        Ok(parse_match_list(resp.json::<Value>().await?))
    }
}

/// 把 LCU / SGP 的多种列表结构统一解析为 `MatchData` 列表。
fn parse_match_list(value: Value) -> Vec<MatchData> {
    if let Some(games) = match_list_array(&value) {
        return games
            .iter()
            .filter_map(|game| serde_json::from_value(game.clone()).ok())
            .collect();
    }

    serde_json::from_value::<MatchData>(value)
        .ok()
        .filter(|game| !game.participants.is_empty())
        .into_iter()
        .collect()
}

fn match_list_array(value: &Value) -> Option<&Vec<Value>> {
    if let Some(array) = value.as_array() {
        return Some(array);
    }
    if let Some(array) = value.get("games").and_then(Value::as_array) {
        return Some(array);
    }
    value
        .get("games")
        .and_then(|games| games.get("games"))
        .and_then(Value::as_array)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::parse_match_list;

    #[test]
    fn parses_nested_lcu_shape() {
        let value = json!({
            "games": {
                "games": [
                    { "gameId": 1, "gameDuration": 900.0, "participants": [], "participantIdentities": [] }
                ]
            }
        });
        let games = parse_match_list(value);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].game_id, Some(1));
    }

    #[test]
    fn parses_flat_sgp_shape() {
        let value = json!({
            "games": [
                { "gameId": 2, "gameDuration": 1800.0, "participants": [] }
            ]
        });
        let games = parse_match_list(value);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].game_id, Some(2));
    }

    #[test]
    fn parses_root_array() {
        let value = json!([{ "gameId": 3, "participants": [] }]);
        let games = parse_match_list(value);
        assert_eq!(games.len(), 1);
    }

    #[test]
    fn ignores_empty_object() {
        assert!(parse_match_list(json!({})).is_empty());
    }
}
