//! 海克斯强化面板：按当前英雄展示强化评级与胜率。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::Write;

use crate::app::viewmodel::{HudRow, HudRowKind};
use crate::lcu::api::LcuClient;
use crate::providers::champion_data::{
    resolve_source, ChampionDataService, ChampionDataSource, ResolvedMode, SourceKind,
};
use crate::providers::static_data::StaticDataService;

/// 生成当前英雄的强化面板；失败时返回带原因的占位内容。
pub async fn load(
    api: &LcuClient,
    champion_data: &ChampionDataService,
    static_data: &StaticDataService,
    champion_id: i64,
    source_preference: ChampionDataSource,
) -> (String, Vec<HudRow>) {
    let Ok(region) = api.get_region().await else {
        return fallback("未获取区服");
    };
    tracing::debug!("海克斯面板: region={region:?} source={source_preference:?}");
    if source_preference == ChampionDataSource::Off {
        return fallback("英雄数据已关闭");
    }
    let Some(source) = resolve_source(source_preference, &region) else {
        return fallback(&format!("当前区服不支持海克斯数据（{region}）"));
    };
    let Some(data) = static_data.get().await else {
        return fallback("名称数据加载失败");
    };

    let champion = data.champion_name(champion_id);
    let title = format!("[海克斯] {champion}");
    let mut augments = champion_data.champion_augments(champion_id, source).await;
    if augments.is_empty() {
        return (title, vec![row("暂无该英雄的强化数据")]);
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

    let mut lines = Vec::new();
    for augment in augments.iter().take(12) {
        let name = data.augment_name(augment.augment_id);
        let name = if name.is_empty() {
            "未知强化"
        } else {
            name
        };
        let rarity = data.augment_rarity(augment.augment_id);

        let mut text = name.to_owned();
        if !rarity.is_empty() {
            let _ = write!(text, "[{rarity}]");
        }
        if let Some(win_rate) = win_rates.get(&augment.augment_id) {
            let _ = write!(text, " 胜率{:.0}%", win_rate * 100.0);
        }
        if let Some(pick_rate) = augment.pick_rate {
            let _ = write!(text, " 选率{:.0}%", pick_rate * 100.0);
        }
        if let Some(grade) = &augment.grade {
            let _ = write!(text, " 评分{grade}");
        } else if let Some(tier) = augment.tier {
            let _ = write!(text, " T{tier}");
        }
        lines.push(row(&text));
    }

    (title, lines)
}

fn fallback(message: &str) -> (String, Vec<HudRow>) {
    ("[海克斯]".to_owned(), vec![row(message)])
}

fn row(text: &str) -> HudRow {
    HudRow {
        text: text.to_owned(),
        kind: HudRowKind::Augment,
    }
}
