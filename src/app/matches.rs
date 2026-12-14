//! 对局详情缓存，供一次 Scout 会话内复用。

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::Value;

use crate::lcu::api::{LcuApiError, LcuClient};

/// 单个 Scout 会话内的对局详情缓存。
#[derive(Debug, Default)]
pub struct MatchRepository {
    games: Mutex<HashMap<i64, Value>>,
}

impl MatchRepository {
    pub fn new() -> Self {
        Self::default()
    }

    /// 读取对局详情；未命中时请求 LCU 并写入缓存。
    pub async fn game(&self, api: &LcuClient, game_id: i64) -> Result<Value, LcuApiError> {
        if let Some(cached) = self.games.lock().get(&game_id).cloned() {
            return Ok(cached);
        }
        let game = api.get_game(game_id).await?;
        self.games.lock().insert(game_id, game.clone());
        Ok(game)
    }

    /// 共享句柄。
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }
}
