//! 海克斯强化面板：按品质展示 OP.GG 当前英雄的强化评级、强度与受欢迎度。

use crate::app::viewmodel::{AugmentRarity, AugmentRow, AugmentTable};
use crate::providers::champion_data::{ChampionDataService, ChampionDataSource, SourceKind};
use crate::providers::static_data::StaticDataService;

/// OP.GG 梯度 0–6 对应 S/A/B/C/D/E/F。
fn tier_grade(tier: i64) -> Option<&'static str> {
    match tier {
        0 => Some("S"),
        1 => Some("A"),
        2 => Some("B"),
        3 => Some("C"),
        4 => Some("D"),
        5 => Some("E"),
        6 => Some("F"),
        _ => None,
    }
}

/// 生成指定品质的强化面板；失败时返回 `message` 占位文本。
pub async fn load(
    champion_data: &ChampionDataService,
    static_data: &StaticDataService,
    champion_id: i64,
    source_preference: ChampionDataSource,
    rarity: AugmentRarity,
    count: usize,
) -> (String, Option<AugmentTable>, Option<String>) {
    tracing::debug!("海克斯面板: source={source_preference:?} rarity={rarity:?}");
    if source_preference == ChampionDataSource::Off {
        return fallback("英雄数据已关闭");
    }
    let Some(data) = static_data.get().await else {
        return fallback("名称数据加载失败");
    };

    let champion = data.champion_name(champion_id);
    let champion = if champion.is_empty() {
        format!("#{champion_id}")
    } else {
        champion.to_owned()
    };
    let title = format!("[海克斯] {champion} · {}", rarity.label());

    let mut augments = champion_data
        .champion_augments(champion_id, SourceKind::Opgg)
        .await;
    if augments.is_empty() {
        return (title, None, Some("暂无该英雄的强化数据".to_owned()));
    }
    augments.sort_by_key(|augment| augment.tier.unwrap_or(i64::MAX));

    let mut rows = Vec::new();
    for augment in &augments {
        if data.augment_rarity(augment.augment_id) != rarity.label() {
            continue;
        }
        if rows.len() >= count {
            break;
        }
        let name = data.augment_name(augment.augment_id);
        rows.push(AugmentRow {
            name: if name.is_empty() {
                "未知强化".to_owned()
            } else {
                name.to_owned()
            },
            grade: augment.tier.and_then(tier_grade).unwrap_or("-").to_owned(),
            performance: augment.performance,
            popular: augment.pick_rate,
        });
    }

    if rows.is_empty() {
        return (
            title,
            None,
            Some(format!("暂无「{}」品质强化数据", rarity.label())),
        );
    }

    (
        title,
        Some(AugmentTable {
            rarity: rarity.label().to_owned(),
            rows,
        }),
        None,
    )
}

fn fallback(message: &str) -> (String, Option<AugmentTable>, Option<String>) {
    ("[海克斯]".to_owned(), None, Some(message.to_owned()))
}
