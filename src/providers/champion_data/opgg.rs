//! OP.GG 英雄胜率、梯度与海克斯强化数据。

use serde::Deserialize;

use super::error::ChampionDataError;
use super::model::{AugmentStat, ChampionStat, ResolvedMode};

const BASE_URL: &str = "https://lol-api-champion.op.gg";

#[derive(Debug, Deserialize)]
struct ChampionsEnvelope {
    #[serde(default)]
    data: Vec<ChampionOverview>,
}

#[derive(Debug, Deserialize)]
struct ChampionOverview {
    id: i64,
    #[serde(default)]
    average_stats: Option<WinRateStats>,
}

#[derive(Debug, Deserialize)]
struct WinRateStats {
    #[serde(default)]
    win_rate: Option<f64>,
    #[serde(default)]
    pick_rate: Option<f64>,
    #[serde(default)]
    tier: Option<i64>,
    #[serde(default)]
    rank: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct TiersEnvelope {
    #[serde(default)]
    data: Vec<TierEntry>,
}

#[derive(Debug, Deserialize)]
struct TierEntry {
    champion_id: i64,
    #[serde(default)]
    tier: Option<i64>,
    #[serde(default)]
    rank: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AugmentsEnvelope {
    #[serde(default)]
    data: Vec<AugmentEntry>,
}

#[derive(Debug, Deserialize)]
struct AugmentEntry {
    id: i64,
    #[serde(default)]
    tier: Option<i64>,
    #[serde(default)]
    performance: Option<f64>,
    #[serde(default)]
    popular: Option<f64>,
}

fn parse_champions(envelope: ChampionsEnvelope) -> Vec<ChampionStat> {
    envelope
        .data
        .into_iter()
        .map(|champion| {
            let stats = champion.average_stats;
            ChampionStat {
                champion_id: champion.id,
                win_rate: stats.as_ref().and_then(|stats| stats.win_rate),
                pick_rate: stats.as_ref().and_then(|stats| stats.pick_rate),
                tier: stats.as_ref().and_then(|stats| stats.tier),
                rank: stats.as_ref().and_then(|stats| stats.rank),
            }
        })
        .collect()
}

fn parse_tiers(envelope: TiersEnvelope) -> Vec<ChampionStat> {
    envelope
        .data
        .into_iter()
        .map(|entry| ChampionStat {
            champion_id: entry.champion_id,
            win_rate: None,
            pick_rate: None,
            rank: entry.rank,
            tier: entry.tier,
        })
        .collect()
}

fn parse_augments(envelope: AugmentsEnvelope) -> Vec<AugmentStat> {
    envelope
        .data
        .into_iter()
        .map(|entry| AugmentStat {
            augment_id: entry.id,
            tier: entry.tier,
            win_rate: None,
            pick_rate: entry.popular,
            win_rank: entry.performance.map(|performance| performance as i64),
            performance: entry.performance,
        })
        .collect()
}

async fn fetch_champion_overview(
    client: &reqwest::Client,
    region: &str,
    mode: &str,
) -> Result<Vec<ChampionStat>, ChampionDataError> {
    let response = client
        .get(format!("{BASE_URL}/api/{region}/champions/{mode}"))
        .send()
        .await?
        .error_for_status()?;
    let envelope: ChampionsEnvelope = response.json().await?;
    Ok(parse_champions(envelope))
}

async fn fetch_mayhem_tiers(
    client: &reqwest::Client,
) -> Result<Vec<ChampionStat>, ChampionDataError> {
    let response = client
        .get(format!("{BASE_URL}/api/contents/tiers"))
        .query(&[("type", "aram_mayhem")])
        .send()
        .await?
        .error_for_status()?;
    let envelope: TiersEnvelope = response.json().await?;
    Ok(parse_tiers(envelope))
}

/// 拉取指定模式下的 OP.GG 英雄数据。
pub async fn fetch_champions(
    client: &reqwest::Client,
    region: &str,
    mode: ResolvedMode,
) -> Result<Vec<ChampionStat>, ChampionDataError> {
    match mode {
        ResolvedMode::Ranked => fetch_champion_overview(client, region, "ranked").await,
        ResolvedMode::Aram => fetch_champion_overview(client, region, "aram").await,
        ResolvedMode::AramMayhem => fetch_mayhem_tiers(client).await,
    }
}

/// 拉取单个英雄的海克斯强化数据。
pub async fn fetch_mayhem_augments(
    client: &reqwest::Client,
    champion_id: i64,
) -> Result<Vec<AugmentStat>, ChampionDataError> {
    let response = client
        .get(format!(
            "{BASE_URL}/api/contents/stats/champions/{champion_id}/aram-augments"
        ))
        .send()
        .await?
        .error_for_status()?;
    let envelope: AugmentsEnvelope = response.json().await?;
    Ok(parse_augments(envelope))
}

#[cfg(test)]
mod tests {
    use super::{parse_augments, parse_champions, parse_tiers};

    #[test]
    fn parses_champion_win_rates() {
        let envelope = serde_json::from_str(
            r#"{"data":[{"id":266,"average_stats":{"win_rate":0.52,"pick_rate":0.11,"tier":1,"rank":3}}]}"#,
        )
        .expect("应能解析 OP.GG 英雄响应");
        let champions = parse_champions(envelope);
        assert_eq!(champions.len(), 1);
        assert_eq!(champions[0].champion_id, 266);
        assert_eq!(champions[0].win_rate, Some(0.52));
    }

    #[test]
    fn parses_mayhem_tiers_without_win_rate() {
        let envelope = serde_json::from_str(r#"{"data":[{"champion_id":266,"tier":1,"rank":2}]}"#)
            .expect("应能解析梯度响应");
        let champions = parse_tiers(envelope);
        assert_eq!(champions.len(), 1);
        assert_eq!(champions[0].tier, Some(1));
        assert_eq!(champions[0].win_rate, None);
    }

    #[test]
    fn parses_augments() {
        let envelope = serde_json::from_str(
            r#"{"data":[{"id":1001,"tier":2,"performance":0.8,"popular":0.3}]}"#,
        )
        .expect("应能解析强化响应");
        let augments = parse_augments(envelope);
        assert_eq!(augments.len(), 1);
        assert_eq!(augments[0].augment_id, 1001);
        assert_eq!(augments[0].tier, Some(2));
    }
}
