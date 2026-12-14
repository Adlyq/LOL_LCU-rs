//! 装备图标加载与解码缓存。

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::app::viewmodel::GameIcon;
use crate::lcu::api::LcuClient;
use crate::providers::static_data::StaticDataService;

const MAX_IN_FLIGHT_ICONS: usize = 6;

/// 装备图标服务：按物品 ID 缓存解码后的 RGBA。
pub struct IconService {
    cache: Mutex<HashMap<i64, Arc<GameIcon>>>,
    in_flight: Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>,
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
        if let Some(icon) = self.cached(item_id) {
            return Some(icon);
        }

        let lock = in_flight_lock(&self.in_flight, item_id);
        let _guard = lock.lock().await;

        if let Some(icon) = self.cached(item_id) {
            self.in_flight.lock().remove(&item_id);
            return Some(icon);
        }

        let icon = self.fetch(api, static_data, item_id).await;
        self.in_flight.lock().remove(&item_id);
        if let Some(icon) = &icon {
            self.cache.lock().insert(item_id, icon.clone());
        }
        icon
    }

    fn cached(&self, item_id: i64) -> Option<Arc<GameIcon>> {
        self.cache.lock().get(&item_id).cloned()
    }

    async fn fetch(
        &self,
        api: &LcuClient,
        static_data: &StaticDataService,
        item_id: i64,
    ) -> Option<Arc<GameIcon>> {
        let data = static_data.get().await?;
        let path = data.item_icon_path(item_id)?;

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
            id: item_id,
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
