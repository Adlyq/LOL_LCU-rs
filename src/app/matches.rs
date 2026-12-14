//! 对局详情缓存，供一次 Scout 会话内复用。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::sleep;
use tracing::{debug, warn};

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::MatchData;

const MAX_IN_FLIGHT_REQUESTS: usize = 6;
const LCU_RETRY_LIMIT: usize = 2;
const LCU_RETRY_DELAY: Duration = Duration::from_millis(600);

#[derive(Debug)]
struct HistoryEntry {
    fetched_count: usize,
    games: Vec<MatchData>,
}

/// 缓存命中统计。
#[derive(Debug, Clone, Copy, Default)]
pub struct MatchCacheStats {
    pub history_hits: u64,
    pub history_misses: u64,
    pub game_hits: u64,
    pub game_misses: u64,
}

/// 单个 Scout 会话内的战绩与对局详情缓存，并限制并发请求数。
#[derive(Debug)]
pub struct MatchRepository {
    games: Mutex<HashMap<i64, MatchData>>,
    histories: Mutex<HashMap<String, HistoryEntry>>,
    request_slots: Semaphore,
    history_hits: AtomicU64,
    history_misses: AtomicU64,
    game_hits: AtomicU64,
    game_misses: AtomicU64,
}

impl MatchRepository {
    pub fn new() -> Self {
        Self {
            games: Mutex::new(HashMap::new()),
            histories: Mutex::new(HashMap::new()),
            request_slots: Semaphore::new(MAX_IN_FLIGHT_REQUESTS),
            history_hits: AtomicU64::new(0),
            history_misses: AtomicU64::new(0),
            game_hits: AtomicU64::new(0),
            game_misses: AtomicU64::new(0),
        }
    }

    /// 共享句柄。
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 读取对局详情；未命中时请求 LCU 并写入缓存。
    pub async fn game(&self, api: &LcuClient, game_id: i64) -> Result<MatchData, LcuApiError> {
        if let Some(cached) = self.games.lock().get(&game_id).cloned() {
            self.game_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(cached);
        }
        self.game_misses.fetch_add(1, Ordering::Relaxed);
        let _permit = self.acquire_slot().await?;
        let game = api.get_game(game_id).await?;
        self.games.lock().insert(game_id, game.clone());
        Ok(game)
    }

    /// 读取玩家战绩；已缓存的场数足够时直接复用。
    pub async fn history(
        &self,
        api: &LcuClient,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        if let Some(entry) = self.histories.lock().get(puuid) {
            if entry.fetched_count >= count {
                self.history_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(entry.games.clone());
            }
        }
        self.history_misses.fetch_add(1, Ordering::Relaxed);
        let _permit = self.acquire_slot().await?;
        let games = self.fetch_history(api, puuid, count).await?;
        self.histories.lock().insert(
            puuid.to_owned(),
            HistoryEntry {
                fetched_count: count,
                games: games.clone(),
            },
        );
        Ok(games)
    }

    /// 先重试 LCU，仍为空或失败时回退 SGP。
    async fn fetch_history(
        &self,
        api: &LcuClient,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        let mut lcu_result: Result<Vec<MatchData>, LcuApiError> = Ok(Vec::new());

        for attempt in 0..=LCU_RETRY_LIMIT {
            match api.get_match_history_lcu(puuid, count).await {
                Ok(games) => {
                    if !games.is_empty() {
                        return Ok(games);
                    }
                    lcu_result = Ok(games);
                }
                Err(error) => lcu_result = Err(error),
            }
            if attempt < LCU_RETRY_LIMIT {
                sleep(LCU_RETRY_DELAY).await;
            }
        }

        debug!(
            "LCU 战绩为空或失败，尝试通过 SGP 获取 (PUUID={})",
            &puuid[..8.min(puuid.len())]
        );
        match api.get_match_history_sgp(puuid, count).await {
            Ok(games) => Ok(games),
            Err(error) => {
                warn!("SGP 战绩获取也失败: {error}");
                lcu_result
            }
        }
    }

    /// 当前缓存命中统计。
    pub fn stats(&self) -> MatchCacheStats {
        MatchCacheStats {
            history_hits: self.history_hits.load(Ordering::Relaxed),
            history_misses: self.history_misses.load(Ordering::Relaxed),
            game_hits: self.game_hits.load(Ordering::Relaxed),
            game_misses: self.game_misses.load(Ordering::Relaxed),
        }
    }

    async fn acquire_slot(&self) -> Result<SemaphorePermit<'_>, LcuApiError> {
        self.request_slots
            .acquire()
            .await
            .map_err(|error| LcuApiError::Other(error.to_string()))
    }
}

impl Default for MatchRepository {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::MatchRepository;

    #[test]
    fn statistics_start_at_zero() {
        let repository = MatchRepository::new();
        let stats = repository.stats();
        assert_eq!(stats.history_hits, 0, "初始战绩命中数应为 0");
        assert_eq!(stats.game_misses, 0, "初始对局未命中数应为 0");
    }
}
