//! 英雄数据服务：按模式与数据源分发，并做短时缓存。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tracing::{debug, warn};

use super::error::ChampionDataError;
use super::model::{
    opgg_region, AugmentStat, ChampionAugmentStat, ChampionStat, ResolvedMode, SourceKind,
};
use super::{opgg, qq101};

const CACHE_TTL: Duration = Duration::from_secs(600);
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

/// 英雄数据服务，供多次 Scout 复用同一份数据。
pub struct ChampionDataService {
    client: reqwest::Client,
    cache: Mutex<HashMap<CacheKey, Cached>>,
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
        }
    }

    /// 共享句柄。
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 读取快照；缓存未命中时拉取，失败返回 `None`。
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

        {
            let mut cache = self.cache.lock();
            if let Some(cached) = cache.get(&key) {
                if cached.expires_at > Instant::now() {
                    return Some(cached.snapshot.clone());
                }
                cache.remove(&key);
            }
        }

        match self.fetch(mode, source, region).await {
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

    /// 拉取单个英雄的海克斯强化评级。
    pub async fn champion_augments(
        &self,
        champion_id: i64,
        source: SourceKind,
    ) -> Vec<ChampionAugmentStat> {
        let result = match source {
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
                        })
                        .collect()
                }),
        };
        result.unwrap_or_default()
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

impl Default for ChampionDataService {
    fn default() -> Self {
        Self::new()
    }
}
