//! 装备/英雄头像加载与解码缓存。

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::app::viewmodel::GameIcon;
use crate::lcu::api::LcuClient;
use crate::providers::static_data::StaticDataService;

const MAX_IN_FLIGHT_ICONS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum IconKind {
    Item,
    Champion,
}

type IconKey = (IconKind, i64);

/// 图标服务：按物品/英雄 ID 缓存解码后的 RGBA。
pub struct IconService {
    cache: Mutex<HashMap<IconKey, Arc<GameIcon>>>,
    in_flight: Mutex<HashMap<IconKey, Arc<AsyncMutex<()>>>>,
    slots: Semaphore,
}

impl IconService {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            slots: Semaphore::new(MAX_IN_FLIGHT_ICONS),
        }
    }

    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 读取装备图标；本地客户端资源失败时返回 `None`。
    pub async fn item(
        &self,
        api: &LcuClient,
        static_data: &StaticDataService,
        item_id: i64,
    ) -> Option<Arc<GameIcon>> {
        self.icon(IconKind::Item, item_id, api, static_data).await
    }

    /// 读取英雄方形头像。
    pub async fn champion(
        &self,
        api: &LcuClient,
        static_data: &StaticDataService,
        champion_id: i64,
    ) -> Option<Arc<GameIcon>> {
        self.icon(IconKind::Champion, champion_id, api, static_data)
            .await
    }

    async fn icon(
        &self,
        kind: IconKind,
        id: i64,
        api: &LcuClient,
        static_data: &StaticDataService,
    ) -> Option<Arc<GameIcon>> {
        let key = (kind, id);
        if let Some(icon) = self.cached(key) {
            return Some(icon);
        }

        let lock = in_flight_lock(&self.in_flight, key);
        let _guard = lock.lock().await;

        if let Some(icon) = self.cached(key) {
            self.in_flight.lock().remove(&key);
            return Some(icon);
        }

        let icon = self.fetch(kind, id, api, static_data).await;
        self.in_flight.lock().remove(&key);
        if let Some(icon) = &icon {
            self.cache.lock().insert(key, icon.clone());
        }
        icon
    }

    fn cached(&self, key: IconKey) -> Option<Arc<GameIcon>> {
        self.cache.lock().get(&key).cloned()
    }

    async fn fetch(
        &self,
        kind: IconKind,
        id: i64,
        api: &LcuClient,
        static_data: &StaticDataService,
    ) -> Option<Arc<GameIcon>> {
        let data = static_data.get().await?;
        let path = match kind {
            IconKind::Item => data.item_icon_path(id)?,
            IconKind::Champion => data.champion_icon_path(id)?,
        };

        let _permit = self.slots.acquire().await.ok()?;
        let bytes = api.get_asset_bytes(path).await.ok()?;
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()?
            .to_rgba8();
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return None;
        }

        Some(Arc::new(GameIcon {
            id,
            width,
            height,
            rgba: Arc::new(image.into_raw()),
        }))
    }
}

impl Default for IconService {
    fn default() -> Self {
        Self::new()
    }
}

fn in_flight_lock<K>(locks: &Mutex<HashMap<K, Arc<AsyncMutex<()>>>>, key: K) -> Arc<AsyncMutex<()>>
where
    K: Eq + Hash + Clone,
{
    locks
        .lock()
        .entry(key)
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}
