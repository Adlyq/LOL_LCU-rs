//! 海克斯强化面板：按当前英雄展示彩/金/银三列强化评级与胜率。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::Write;

use crate::app::viewmodel::AugmentColumn;
use crate::lcu::api::LcuClient;
use crate::providers::champion_data::{
    resolve_source, ChampionDataService, ChampionDataSource, ResolvedMode, SourceKind,
};
use crate::providers::static_data::StaticDataService;

const RARITIES: [&str; 3] = ["彩", "金", "银"];

/// 生成当前英雄的强化面板；失败时返回 `message` 占位文本。
pub async fn load(
    api: &LcuClient,
    champion_data: &ChampionDataService,
    static_data: &StaticDataService,
    champion_id: i64,
    source_preference: ChampionDataSource,
    per_column: usize,
) -> (String, Vec<AugmentColumn>, Option<String>) {
    let region = api.get_region().await.unwrap_or_default();
    tracing::debug!("海克斯面板: region={region:?} source={source_preference:?}");
    if source_preference == ChampionDataSource::Off {
        return fallback("英雄数据已关闭");
    }
    let source = resolve_source(source_preference, &region).unwrap_or(SourceKind::Qq101);
    let Some(data) = static_data.get().await else {
        return fallback("名称数据加载失败");
    };

    let champion = data.champion_name(champion_id);
    let title = format!("[海克斯] {champion}");
    let mut augments = champion_data.champion_augments(champion_id, source).await;
    if augments.is_empty() {
        return (title, Vec::new(), Some("暂无该英雄的强化数据".to_owned()));
    }

    if source == SourceKind::Opgg {
        augments.sort_by(|left, right| {
            left.tier
                .unwrap_or(i64::MAX)
                .cmp(&right.tier.unwrap_or(i64::MAX))
                .then_with(|| {
                    right
                        .pick_rate
                        .unwrap_or(0.0)
                        .partial_cmp(&left.pick_rate.unwrap_or(0.0))
                        .unwrap_or(Ordering::Equal)
                })
        });
    }

    let win_rates: HashMap<i64, f64> = champion_data
        .snapshot(ResolvedMode::AramMayhem, source, &region)
        .await
        .map(|snapshot| {
            snapshot
                .augments
                .iter()
                .filter_map(|augment| Some((augment.augment_id, augment.win_rate?)))
                .collect()
        })
        .unwrap_or_default();

    let per_column = per_column.max(1);
    let mut columns: Vec<AugmentColumn> = RARITIES
        .iter()
        .map(|rarity| AugmentColumn {
            rarity: (*rarity).to_owned(),
            lines: Vec::new(),
        })
        .collect();

    for augment in &augments {
        let rarity = data.augment_rarity(augment.augment_id);
        let Some(column) = columns.iter_mut().find(|column| column.rarity == rarity) else {
            continue;
        };
        if column.lines.len() >= per_column {
            continue;
        }

        let name = data.augment_name(augment.augment_id);
        let mut text = if name.is_empty() {
            "未知强化".to_owned()
        } else {
            name.to_owned()
        };
        if let Some(win_rate) = win_rates.get(&augment.augment_id) {
            let _ = write!(text, " 胜率{:.0}%", win_rate * 100.0);
        }
        if let Some(grade) = &augment.grade {
            let _ = write!(text, " {grade}");
        } else if let Some(tier) = augment.tier {
            let _ = write!(text, " T{tier}");
        }
        column.lines.push(text);
    }

    if columns.iter().all(|column| column.lines.is_empty()) {
        return (title, Vec::new(), Some("暂无该英雄的强化数据".to_owned()));
    }

    (title, columns, None)
}

fn fallback(message: &str) -> (String, Vec<AugmentColumn>, Option<String>) {
    ("[海克斯]".to_owned(), Vec::new(), Some(message.to_owned()))
}
