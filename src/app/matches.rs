//! 对局详情与战绩缓存：跨 Scout 复用，带 TTL、并发限流与失效入口。

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, Semaphore, SemaphorePermit};
use tokio::time::sleep;
use tracing::{debug, warn};

use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::MatchData;

const MAX_IN_FLIGHT_REQUESTS: usize = 6;
const HISTORY_TTL: Duration = Duration::from_secs(120);
const GAME_TTL: Duration = Duration::from_secs(900);
const LCU_RETRY_LIMIT: usize = 2;
const LCU_RETRY_DELAY: Duration = Duration::from_millis(600);
const SGP_RETRY_LIMIT: usize = 2;
const SGP_RETRY_DELAY: Duration = Duration::from_millis(800);

type InFlight<K> = Mutex<HashMap<K, Arc<AsyncMutex<()>>>>;

fn in_flight_lock<K>(locks: &InFlight<K>, key: K) -> Arc<AsyncMutex<()>>
where
    K: Eq + Hash + Clone,
{
    locks
        .lock()
        .entry(key)
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

#[derive(Debug)]
struct HistoryEntry {
    fetched_count: usize,
    games: Vec<MatchData>,
    fetched_at: Instant,
}

#[derive(Debug)]
struct GameEntry {
    data: MatchData,
    cached_at: Instant,
}

/// 缓存命中统计。
#[derive(Debug, Clone, Copy, Default)]
pub struct MatchCacheStats {
    pub history_hits: u64,
    pub history_misses: u64,
    pub game_hits: u64,
    pub game_misses: u64,
}

/// 跨 Scout 复用的战绩与对局详情缓存，并限制并发请求数。
#[derive(Debug)]
pub struct MatchRepository {
    games: Mutex<HashMap<i64, GameEntry>>,
    histories: Mutex<HashMap<String, HistoryEntry>>,
    game_locks: InFlight<i64>,
    history_locks: InFlight<String>,
    generation: AtomicU64,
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
            game_locks: Mutex::new(HashMap::new()),
            history_locks: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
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

    /// 清空全部缓存；断线、离开对局后调用。代次递增可阻止在途请求回填旧数据。
    pub fn invalidate_all(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.games.lock().clear();
        self.histories.lock().clear();
    }

    /// 读取对局详情；未命中或过期时请求 LCU 并写入缓存。
    pub async fn game(&self, api: &LcuClient, game_id: i64) -> Result<MatchData, LcuApiError> {
        if let Some(game) = self.cached_game(game_id) {
            self.game_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(game);
        }
        self.game_misses.fetch_add(1, Ordering::Relaxed);

        let generation = self.generation.load(Ordering::Relaxed);
        let lock = in_flight_lock(&self.game_locks, game_id);
        let _guard = lock.lock().await;

        if let Some(game) = self.cached_game(game_id) {
            self.game_hits.fetch_add(1, Ordering::Relaxed);
            self.game_locks.lock().remove(&game_id);
            return Ok(game);
        }

        let result = {
            let _permit = self.acquire_slot().await?;
            api.get_game(game_id).await
        };
        self.game_locks.lock().remove(&game_id);
        let game = result?;

        if self.generation.load(Ordering::Relaxed) == generation {
            self.games.lock().insert(
                game_id,
                GameEntry {
                    data: game.clone(),
                    cached_at: Instant::now(),
                },
            );
        }
        Ok(game)
    }

    /// 读取玩家战绩；缓存场数足够且未过期时直接复用。
    pub async fn history(
        &self,
        api: &LcuClient,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        if let Some(games) = self.cached_history(puuid, count) {
            self.history_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(games);
        }
        self.history_misses.fetch_add(1, Ordering::Relaxed);

        let generation = self.generation.load(Ordering::Relaxed);
        let lock = in_flight_lock(&self.history_locks, puuid.to_owned());
        let _guard = lock.lock().await;

        if let Some(games) = self.cached_history(puuid, count) {
            self.history_hits.fetch_add(1, Ordering::Relaxed);
            self.history_locks.lock().remove(puuid);
            return Ok(games);
        }

        let result = self.fetch_history(api, puuid, count).await;
        self.history_locks.lock().remove(puuid);
        let games = result?;
        if games.is_empty() {
            return Ok(games);
        }

        if self.generation.load(Ordering::Relaxed) == generation {
            self.histories.lock().insert(
                puuid.to_owned(),
                HistoryEntry {
                    fetched_count: count,
                    games: games.clone(),
                    fetched_at: Instant::now(),
                },
            );
        }
        Ok(games)
    }

    fn cached_game(&self, game_id: i64) -> Option<MatchData> {
        let mut games = self.games.lock();
        let valid = games
            .get(&game_id)
            .filter(|entry| entry.cached_at.elapsed() < GAME_TTL)
            .map(|entry| entry.data.clone());
        if valid.is_none() {
            games.remove(&game_id);
        }
        valid
    }

    fn cached_history(&self, puuid: &str, count: usize) -> Option<Vec<MatchData>> {
        let mut histories = self.histories.lock();
        let valid = histories
            .get(puuid)
            .filter(|entry| {
                entry.fetched_count >= count && entry.fetched_at.elapsed() < HISTORY_TTL
            })
            .map(|entry| entry.games.clone());
        if valid.is_none() {
            histories.remove(puuid);
        }
        valid
    }

    /// 先重试 LCU，仍为空或失败时退避重试 SGP。
    async fn fetch_history(
        &self,
        api: &LcuClient,
        puuid: &str,
        count: usize,
    ) -> Result<Vec<MatchData>, LcuApiError> {
        let mut lcu_result: Result<Vec<MatchData>, LcuApiError> = Ok(Vec::new());

        for attempt in 0..=LCU_RETRY_LIMIT {
            let result = {
                let _permit = self.acquire_slot().await?;
                api.get_match_history_lcu(puuid, count).await
            };
            match result {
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
        let mut sgp_error = None;
        for attempt in 0..=SGP_RETRY_LIMIT {
            let result = {
                let _permit = self.acquire_slot().await?;
                api.get_match_history_sgp(puuid, count).await
            };
            match result {
                Ok(games) => return Ok(games),
                Err(error) => sgp_error = Some(error),
            }
            if attempt < SGP_RETRY_LIMIT {
                sleep(SGP_RETRY_DELAY * (attempt as u32 + 1)).await;
            }
        }

        if let Some(error) = sgp_error {
            warn!("SGP 战绩获取也失败: {error}");
        }
        lcu_result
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
    use std::collections::HashMap;
    use std::sync::Arc;

    use parking_lot::Mutex;

    use super::MatchRepository;

    #[test]
    fn statistics_start_at_zero() {
        let repository = MatchRepository::new();
        let stats = repository.stats();
        assert_eq!(stats.history_hits, 0, "初始战绩命中数应为 0");
        assert_eq!(stats.game_misses, 0, "初始对局未命中数应为 0");
    }

    #[test]
    fn invalidate_all_is_safe_on_empty_cache() {
        let repository = MatchRepository::new();
        repository.invalidate_all();
        assert_eq!(repository.stats().history_misses, 0);
    }

    #[test]
    fn same_key_reuses_the_same_in_flight_lock() {
        let locks: super::InFlight<i64> = Mutex::new(HashMap::new());
        let first = super::in_flight_lock(&locks, 1);
        let second = super::in_flight_lock(&locks, 1);
        assert!(Arc::ptr_eq(&first, &second));
    }
}
