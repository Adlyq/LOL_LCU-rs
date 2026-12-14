//! 静态名称数据：英雄、装备与海克斯强化（来自 `CommunityDragon` 中文资源）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;
use tracing::warn;

use super::champion_data::{retry, ChampionDataError};

const BASE_URL: &str =
    "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/zh_cn/v1";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/124.0 Safari/537.36";
const CACHE_TTL: Duration = Duration::from_secs(3600);
const RETRY_ATTEMPTS: usize = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, Deserialize)]
struct NamedEntry {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "iconPath")]
    icon_path: String,
    #[serde(default, rename = "squarePortraitPath")]
    square_portrait_path: String,
}

#[derive(Debug, Deserialize)]
struct AugmentEntry {
    id: i64,
    #[serde(default, rename = "nameTRA")]
    name: String,
    #[serde(default)]
    rarity: String,
}

/// 一次性加载的名称表。
#[derive(Debug, Default)]
pub struct StaticData {
    champion_names: HashMap<i64, String>,
    champion_icons: HashMap<i64, String>,
    item_names: HashMap<i64, String>,
    item_icons: HashMap<i64, String>,
    augment_names: HashMap<i64, String>,
    augment_rarities: HashMap<i64, String>,
}

impl StaticData {
    pub fn champion_name(&self, champion_id: i64) -> &str {
        self.champion_names
            .get(&champion_id)
            .map_or("", String::as_str)
    }

    pub fn champion_icon_path(&self, champion_id: i64) -> Option<&str> {
        self.champion_icons
            .get(&champion_id)
            .map(String::as_str)
            .filter(|path| !path.is_empty())
    }

    pub fn item_name(&self, item_id: i64) -> &str {
        self.item_names.get(&item_id).map_or("", String::as_str)
    }

    pub fn item_icon_path(&self, item_id: i64) -> Option<&str> {
        self.item_icons
            .get(&item_id)
            .map(String::as_str)
            .filter(|path| !path.is_empty())
    }

    pub fn augment_name(&self, augment_id: i64) -> &str {
        self.augment_names
            .get(&augment_id)
            .map_or("", String::as_str)
    }

    pub fn augment_rarity(&self, augment_id: i64) -> &str {
        self.augment_rarities
            .get(&augment_id)
            .map_or("", String::as_str)
    }
}

/// 静态名称服务，进程内缓存一小时。
pub struct StaticDataService {
    client: reqwest::Client,
    cache: Mutex<Option<(Arc<StaticData>, Instant)>>,
    fetch_lock: AsyncMutex<()>,
}

impl StaticDataService {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|error| {
                warn!("构建静态数据 HTTP 客户端失败，使用默认配置: {error}");
                reqwest::Client::new()
            });
        Self {
            client,
            cache: Mutex::new(None),
            fetch_lock: AsyncMutex::new(()),
        }
    }

    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 读取名称表；首次调用会拉取并缓存，并发调用共用一次请求。
    pub async fn get(&self) -> Option<Arc<StaticData>> {
        if let Some(data) = self.cached() {
            return Some(data);
        }

        let _guard = self.fetch_lock.lock().await;
        if let Some(data) = self.cached() {
            return Some(data);
        }

        match retry(|| self.fetch(), RETRY_ATTEMPTS, RETRY_BASE_DELAY).await {
            Ok(data) => {
                let data = Arc::new(data);
                *self.cache.lock() = Some((data.clone(), Instant::now() + CACHE_TTL));
                Some(data)
            }
            Err(error) => {
                warn!("静态名称数据拉取失败: {error}");
                None
            }
        }
    }

    fn cached(&self) -> Option<Arc<StaticData>> {
        let cache = self.cache.lock();
        cache
            .as_ref()
            .filter(|(_, expires_at)| *expires_at > Instant::now())
            .map(|(data, _)| data.clone())
    }

    async fn fetch(&self) -> Result<StaticData, ChampionDataError> {
        let (champions, items, augments) = tokio::join!(
            self.fetch_named("champion-summary.json"),
            self.fetch_named("items.json"),
            self.fetch_augments(),
        );

        let champions = champions?;
        let champion_names = champions
            .iter()
            .filter(|entry| entry.id > 0 && !entry.name.is_empty())
            .map(|entry| (entry.id, entry.name.clone()))
            .collect();
        let champion_icons = champions
            .into_iter()
            .filter(|entry| entry.id > 0 && !entry.square_portrait_path.is_empty())
            .map(|entry| (entry.id, entry.square_portrait_path))
            .collect();
        let items = items?;
        let item_names = items
            .iter()
            .filter(|entry| entry.id > 0 && !entry.name.is_empty())
            .map(|entry| (entry.id, entry.name.clone()))
            .collect();
        let item_icons = items
            .into_iter()
            .filter(|entry| entry.id > 0 && !entry.icon_path.is_empty())
            .map(|entry| (entry.id, entry.icon_path))
            .collect();
        let mut augment_names = HashMap::new();
        let mut augment_rarities = HashMap::new();
        for entry in augments? {
            if entry.id <= 0 || entry.name.is_empty() {
                continue;
            }
            augment_names.insert(entry.id, entry.name);
            augment_rarities.insert(entry.id, rarity_label(&entry.rarity).to_owned());
        }

        Ok(StaticData {
            champion_names,
            champion_icons,
            item_names,
            item_icons,
            augment_names,
            augment_rarities,
        })
    }

    async fn fetch_named(&self, file: &str) -> Result<Vec<NamedEntry>, ChampionDataError> {
        let response = self
            .client
            .get(format!("{BASE_URL}/{file}"))
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    async fn fetch_augments(&self) -> Result<Vec<AugmentEntry>, ChampionDataError> {
        let response = self
            .client
            .get(format!("{BASE_URL}/cherry-augments.json"))
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }
}

impl Default for StaticDataService {
    fn default() -> Self {
        Self::new()
    }
}

fn rarity_label(rarity: &str) -> &'static str {
    match rarity {
        "kSilver" => "银",
        "kGold" => "金",
        "kPrismatic" => "棱彩",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::rarity_label;

    #[test]
    fn maps_rarity_labels() {
        assert_eq!(rarity_label("kSilver"), "银");
        assert_eq!(rarity_label("kGold"), "金");
        assert_eq!(rarity_label("kPrismatic"), "棱彩");
        assert_eq!(rarity_label("other"), "");
    }
}
