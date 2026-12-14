//! 英雄数据服务：按模式与数据源分发，带 TTL、并发去重与退避重试。

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{debug, warn};

use super::error::{retry, ChampionDataError};
use super::model::{
    opgg_region, AugmentStat, ChampionAugmentStat, ChampionStat, ResolvedMode, SourceKind,
};
use super::{opgg, qq101};

const CACHE_TTL: Duration = Duration::from_secs(600);
const RETRY_ATTEMPTS: usize = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(300);
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

/// 一次拉取得到的英雄数据快照。
#[derive(Debug, Clone, Default)]
pub struct ChampionDataSnapshot {
    pub champions: HashMap<i64, ChampionStat>,
    pub augments: Vec<AugmentStat>,
}

impl ChampionDataSnapshot {
    /// 按英雄 ID 查询胜率/梯度。
    pub fn champion(&self, champion_id: i64) -> Option<&ChampionStat> {
        self.champions.get(&champion_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    mode: ResolvedMode,
    source: SourceKind,
    region: String,
}

struct Cached {
    snapshot: Arc<ChampionDataSnapshot>,
    expires_at: Instant,
}

struct CachedAugments {
    augments: Vec<ChampionAugmentStat>,
    expires_at: Instant,
}

type InFlight<K> = Mutex<HashMap<K, Arc<AsyncMutex<()>>>>;

/// 英雄数据服务，供多次 Scout 复用同一份数据。
pub struct ChampionDataService {
    client: reqwest::Client,
    cache: Mutex<HashMap<CacheKey, Cached>>,
    in_flight: InFlight<CacheKey>,
    augment_cache: Mutex<HashMap<(SourceKind, i64), CachedAugments>>,
    augment_in_flight: InFlight<(SourceKind, i64)>,
}

impl ChampionDataService {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(8))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|error| {
                warn!("构建英雄数据 HTTP 客户端失败，使用默认配置: {error}");
                reqwest::Client::new()
            });
        Self {
            client,
            cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            augment_cache: Mutex::new(HashMap::new()),
            augment_in_flight: Mutex::new(HashMap::new()),
        }
    }

    /// 共享句柄。
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 读取快照；相同请求并发时只拉取一次。
    pub async fn snapshot(
        &self,
        mode: ResolvedMode,
        source: SourceKind,
        region: &str,
    ) -> Option<Arc<ChampionDataSnapshot>> {
        let key = CacheKey {
            mode,
            source,
            region: region.to_owned(),
        };

        if let Some(cached) = self.cached_snapshot(&key) {
            return Some(cached);
        }

        let lock = in_flight_lock(&self.in_flight, key.clone());
        let _guard = lock.lock().await;

        if let Some(cached) = self.cached_snapshot(&key) {
            self.in_flight.lock().remove(&key);
            return Some(cached);
        }

        let result = retry(
            || self.fetch(mode, source, region),
            RETRY_ATTEMPTS,
            RETRY_BASE_DELAY,
        )
        .await;
        self.in_flight.lock().remove(&key);

        match result {
            Ok(snapshot) => {
                let snapshot = Arc::new(snapshot);
                self.cache.lock().insert(
                    key,
                    Cached {
                        snapshot: snapshot.clone(),
                        expires_at: Instant::now() + CACHE_TTL,
                    },
                );
                Some(snapshot)
            }
            Err(error) => {
                warn!("英雄数据拉取失败: {error}");
                None
            }
        }
    }

    /// 拉取单个英雄的海克斯强化评级；按数据源与英雄缓存。
    pub async fn champion_augments(
        &self,
        champion_id: i64,
        source: SourceKind,
    ) -> Vec<ChampionAugmentStat> {
        let key = (source, champion_id);
        if let Some(cached) = self.cached_augments(key) {
            return cached;
        }

        let lock = in_flight_lock(&self.augment_in_flight, key);
        let _guard = lock.lock().await;

        if let Some(cached) = self.cached_augments(key) {
            self.augment_in_flight.lock().remove(&key);
            return cached;
        }

        let result = retry(
            || self.fetch_champion_augments(champion_id, source),
            RETRY_ATTEMPTS,
            RETRY_BASE_DELAY,
        )
        .await;
        self.augment_in_flight.lock().remove(&key);

        let augments = match result {
            Ok(augments) => augments,
            Err(error) => {
                warn!("英雄强化数据拉取失败: {error}");
                return Vec::new();
            }
        };
        self.augment_cache.lock().insert(
            key,
            CachedAugments {
                augments: augments.clone(),
                expires_at: Instant::now() + CACHE_TTL,
            },
        );
        augments
    }

    fn cached_snapshot(&self, key: &CacheKey) -> Option<Arc<ChampionDataSnapshot>> {
        let mut cache = self.cache.lock();
        let valid = cache
            .get(key)
            .filter(|cached| cached.expires_at > Instant::now())
            .map(|cached| cached.snapshot.clone());
        if valid.is_none() {
            cache.remove(key);
        }
        valid
    }

    fn cached_augments(&self, key: (SourceKind, i64)) -> Option<Vec<ChampionAugmentStat>> {
        let mut cache = self.augment_cache.lock();
        let valid = cache
            .get(&key)
            .filter(|cached| cached.expires_at > Instant::now())
            .map(|cached| cached.augments.clone());
        if valid.is_none() {
            cache.remove(&key);
        }
        valid
    }

    async fn fetch_champion_augments(
        &self,
        champion_id: i64,
        source: SourceKind,
    ) -> Result<Vec<ChampionAugmentStat>, ChampionDataError> {
        match source {
            SourceKind::Qq101 => qq101::fetch_champion_augments(&self.client, champion_id).await,
            SourceKind::Opgg => opgg::fetch_mayhem_augments(&self.client, champion_id)
                .await
                .map(|augments| {
                    augments
                        .into_iter()
                        .map(|augment| ChampionAugmentStat {
                            augment_id: augment.augment_id,
                            tier: augment.tier,
                            grade: None,
                            pick_rate: augment.pick_rate,
                            performance: augment.performance,
                        })
                        .collect()
                }),
        }
    }

    async fn fetch(
        &self,
        mode: ResolvedMode,
        source: SourceKind,
        region: &str,
    ) -> Result<ChampionDataSnapshot, ChampionDataError> {
        let (champions, augments) = match source {
            SourceKind::Qq101 => {
                let champions = qq101::fetch_champions(&self.client, mode).await?;
                let augments = if mode == ResolvedMode::AramMayhem {
                    qq101::fetch_augments(&self.client)
                        .await
                        .unwrap_or_else(|error| {
                            warn!("QQ101 强化数据拉取失败: {error}");
                            Vec::new()
                        })
                } else {
                    Vec::new()
                };
                (champions, augments)
            }
            SourceKind::Opgg => {
                let region = opgg_region(region).ok_or_else(|| {
                    ChampionDataError::Other(format!("未映射的 OP.GG 区服: {region}"))
                })?;
                let champions = opgg::fetch_champions(&self.client, region, mode).await?;
                (champions, Vec::new())
            }
        };

        let mut map: HashMap<i64, ChampionStat> = HashMap::new();
        for stat in champions {
            map.entry(stat.champion_id).or_insert(stat);
        }
        debug!(
            "英雄数据快照: mode={mode:?} source={source:?} 英雄 {} 强化 {}",
            map.len(),
            augments.len()
        );
        Ok(ChampionDataSnapshot {
            champions: map,
            augments,
        })
    }
}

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

impl Default for ChampionDataService {
    fn default() -> Self {
        Self::new()
    }
}
