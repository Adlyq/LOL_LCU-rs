//! 海克斯强化面板：按品质展示当前英雄的强化评级、胜率、强度与受欢迎度。

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::app::viewmodel::{AugmentRarity, AugmentRow, AugmentTable};
use crate::lcu::api::LcuClient;
use crate::providers::champion_data::{
    resolve_source, ChampionDataService, ChampionDataSource, ResolvedMode, SourceKind,
};
use crate::providers::static_data::StaticDataService;

/// 强化榜单中的单条统计。
#[derive(Debug, Clone, Copy, Default)]
struct SnapshotStat {
    win_rate: Option<f64>,
    pick_rate: Option<f64>,
    tier: Option<i64>,
    win_rank: Option<i64>,
}

/// 生成指定品质的强化面板；失败时返回 `message` 占位文本。
pub async fn load(
    api: &LcuClient,
    champion_data: &ChampionDataService,
    static_data: &StaticDataService,
    champion_id: i64,
    source_preference: ChampionDataSource,
    rarity: AugmentRarity,
    count: usize,
) -> (String, Option<AugmentTable>, Option<String>) {
    let region = api.get_region().await.unwrap_or_default();
    tracing::debug!("海克斯面板: region={region:?} source={source_preference:?} rarity={rarity:?}");
    if source_preference == ChampionDataSource::Off {
        return fallback("英雄数据已关闭");
    }
    let source = resolve_source(source_preference, &region).unwrap_or(SourceKind::Qq101);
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

    let mut augments = champion_data.champion_augments(champion_id, source).await;
    if augments.is_empty() {
        return (title, None, Some("暂无该英雄的强化数据".to_owned()));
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

    let mut stats: HashMap<i64, SnapshotStat> = HashMap::new();
    if let Some(snapshot) = champion_data
        .snapshot(ResolvedMode::AramMayhem, source, &region)
        .await
    {
        for augment in &snapshot.augments {
            stats.insert(
                augment.augment_id,
                SnapshotStat {
                    win_rate: augment.win_rate,
                    pick_rate: augment.pick_rate,
                    tier: augment.tier,
                    win_rank: augment.win_rank,
                },
            );
        }
    }

    // QQ101 的强化榜单只给胜率排名，没有梯度；按同品质内排名百分位折算 T1–T5。
    let mut ranked: Vec<i64> = stats
        .iter()
        .filter(|(augment_id, stat)| {
            stat.win_rank.is_some() && data.augment_rarity(**augment_id) == rarity.label()
        })
        .map(|(augment_id, _)| *augment_id)
        .collect();
    ranked.sort_by_key(|augment_id| {
        stats
            .get(augment_id)
            .and_then(|stat| stat.win_rank)
            .unwrap_or(i64::MAX)
    });
    let total = ranked.len();
    let tiers: HashMap<i64, i64> = ranked
        .iter()
        .enumerate()
        .map(|(index, augment_id)| {
            let position = index + 1;
            let tier = if position * 10 <= total {
                1
            } else if position * 10 <= total * 3 {
                2
            } else if position * 10 <= total * 6 {
                3
            } else if position * 10 <= total * 9 {
                4
            } else {
                5
            };
            (*augment_id, tier)
        })
        .collect();

    let mut rows = Vec::new();
    for augment in &augments {
        if data.augment_rarity(augment.augment_id) != rarity.label() {
            continue;
        }
        if rows.len() >= count {
            break;
        }
        let stat = stats.get(&augment.augment_id).copied().unwrap_or_default();
        let name = data.augment_name(augment.augment_id);
        rows.push(AugmentRow {
            name: if name.is_empty() {
                "未知强化".to_owned()
            } else {
                name.to_owned()
            },
            grade: augment.grade.clone().unwrap_or_default(),
            win_rate: stat.win_rate,
            strength: augment
                .tier
                .or(stat.tier)
                .or_else(|| tiers.get(&augment.augment_id).copied()),
            pick_rate: augment.pick_rate.or(stat.pick_rate),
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
