//! QQ101（国服）英雄胜率与海克斯强化数据。
//!
//! 编码接口返回 `data.result` 的 JSON 字符串，内部字段是 `#`/`_` 分隔的表。

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use super::error::ChampionDataError;
use super::model::{AugmentStat, ChampionAugmentStat, ChampionStat, ResolvedMode};

const BASE_URL: &str = "https://mlol.qt.qq.com";
const ALL_TIER: &str = "255";

#[derive(Debug, Deserialize)]
struct EncodedEnvelope {
    code: i64,
    #[serde(default)]
    msg: String,
    #[serde(default)]
    message: String,
    data: Option<EncodedData>,
}

#[derive(Debug, Deserialize)]
struct EncodedData {
    #[serde(default)]
    result: String,
}

#[derive(Debug, Deserialize)]
struct PatchesEnvelope {
    code: i64,
    #[serde(default)]
    data: Vec<Patch>,
}

#[derive(Debug, Deserialize)]
struct Patch {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct DatedPayload {
    #[serde(default)]
    listcollect: String,
}

#[derive(Debug, Deserialize)]
struct RankedPayload {
    #[serde(default)]
    datadetails: String,
}

#[derive(Debug, Deserialize)]
struct AugmentPayload {
    #[serde(default)]
    augmentlist: String,
}

#[derive(Debug, Deserialize)]
struct ChampionAugmentPayload {
    #[serde(default)]
    augment_json_irank: String,
}

async fn fetch_encoded(
    client: &reqwest::Client,
    path: &str,
    query: &[(&str, &str)],
) -> Result<String, ChampionDataError> {
    let response = client
        .get(format!("{BASE_URL}{path}"))
        .query(query)
        .send()
        .await?
        .error_for_status()?;
    let envelope: EncodedEnvelope = response.json().await?;
    if envelope.code != 0 {
        let message = if envelope.message.is_empty() {
            envelope.msg
        } else {
            envelope.message
        };
        return Err(ChampionDataError::Qq101 {
            code: envelope.code,
            message,
        });
    }
    Ok(envelope.data.map_or_else(String::new, |data| data.result))
}

async fn fetch_patch(client: &reqwest::Client) -> Result<String, ChampionDataError> {
    let response = client
        .get(format!("{BASE_URL}/go/database/versionlist"))
        .query(&[("zone", "lol"), ("from", "h5")])
        .send()
        .await?
        .error_for_status()?;
    let envelope: PatchesEnvelope = response.json().await?;
    if envelope.code != 0 {
        return Err(ChampionDataError::Other(format!(
            "QQ101 版本列表返回 {}",
            envelope.code
        )));
    }
    envelope
        .data
        .into_iter()
        .find_map(|patch| (!patch.name.is_empty()).then_some(patch.name))
        .ok_or_else(|| ChampionDataError::Other("QQ101 版本列表为空".into()))
}

fn split_rows(value: &str, separator: char, delimiter: char) -> Vec<Vec<String>> {
    if value.is_empty() || value == "-1" {
        return Vec::new();
    }
    value
        .split(delimiter)
        .map(|row| row.split(separator).map(str::to_owned).collect())
        .collect()
}

fn number(row: &[String], index: usize) -> Option<f64> {
    row.get(index).and_then(|value| value.parse().ok())
}

fn integer(row: &[String], index: usize) -> Option<i64> {
    row.get(index).and_then(|value| value.parse().ok())
}

fn parse_dated_champions(result: &str) -> Result<Vec<ChampionStat>, ChampionDataError> {
    if result.trim().is_empty() {
        return Ok(Vec::new());
    }
    let payload: DatedPayload = serde_json::from_str(result)?;
    let mut champions: Vec<ChampionStat> = split_rows(&payload.listcollect, '_', '#')
        .into_iter()
        .filter_map(|row| {
            let champion_id = integer(&row, 0)?;
            Some(ChampionStat {
                champion_id,
                win_rate: number(&row, 3),
                pick_rate: number(&row, 4),
                rank: integer(&row, 1),
                tier: None,
            })
        })
        .collect();
    assign_tiers(&mut champions);
    Ok(champions)
}

/// QQ101 的大乱斗/海克斯榜只给排名，没有梯度；按排名百分位折算 T1–T5。
fn assign_tiers(champions: &mut [ChampionStat]) {
    let total = champions
        .iter()
        .filter(|champion| champion.rank.is_some())
        .count();
    if total == 0 {
        return;
    }
    for champion in champions.iter_mut() {
        let Some(rank) = champion.rank else {
            continue;
        };
        let rank = rank.max(1) as usize;
        let tier = if rank * 10 <= total {
            1
        } else if rank * 10 <= total * 3 {
            2
        } else if rank * 10 <= total * 6 {
            3
        } else if rank * 10 <= total * 9 {
            4
        } else {
            5
        };
        champion.tier = Some(tier);
    }
}

fn parse_ranked_champions(result: &str) -> Result<Vec<ChampionStat>, ChampionDataError> {
    if result.trim().is_empty() {
        return Ok(Vec::new());
    }
    let payload: RankedPayload = serde_json::from_str(result)?;
    Ok(split_rows(&payload.datadetails, '_', '#')
        .into_iter()
        .filter_map(|row| {
            let champion_id = integer(&row, 1)?;
            let tier = row
                .get(2)
                .and_then(|value| value.trim_start_matches('T').parse().ok());
            Some(ChampionStat {
                champion_id,
                win_rate: number(&row, 4).map(|value| value / 100.0),
                pick_rate: number(&row, 5).map(|value| value / 100.0),
                rank: integer(&row, 0),
                tier,
            })
        })
        .collect())
}

fn parse_augments(result: &str) -> Result<Vec<AugmentStat>, ChampionDataError> {
    if result.trim().is_empty() {
        return Ok(Vec::new());
    }
    let payload: AugmentPayload = serde_json::from_str(result)?;
    Ok(split_rows(&payload.augmentlist, '_', '#')
        .into_iter()
        .filter_map(|row| {
            let augment_id = integer(&row, 0)?;
            let tier = integer(&row, 1).filter(|tier| *tier != 255);
            Some(AugmentStat {
                augment_id,
                tier,
                pick_rate: number(&row, 2),
                win_rate: number(&row, 5),
                win_rank: integer(&row, 6),
                performance: None,
            })
        })
        .collect())
}

fn parse_champion_augments(result: &str) -> Result<Vec<ChampionAugmentStat>, ChampionDataError> {
    if result.trim().is_empty() {
        return Ok(Vec::new());
    }
    let payload: ChampionAugmentPayload = serde_json::from_str(result)?;
    let mut augments = Vec::new();
    for group in split_entries(&payload.augment_json_irank, '&') {
        let Some((_quality, entries)) = group.split_once(':') else {
            continue;
        };
        for row in split_entries(entries, '#') {
            let fields: Vec<&str> = row.split('|').collect();
            let Some(augment_id) = fields.get(2).and_then(|value| value.parse().ok()) else {
                continue;
            };
            let grade = fields
                .get(5)
                .filter(|value| !value.is_empty() && **value != "-1")
                .map(|value| (*value).to_owned());
            augments.push(ChampionAugmentStat {
                augment_id,
                tier: None,
                grade,
                pick_rate: fields.get(4).and_then(|value| value.parse().ok()),
                performance: None,
            });
        }
    }
    Ok(augments)
}

fn split_entries(value: &str, delimiter: char) -> Vec<&str> {
    if value.is_empty() || value == "-1" {
        return Vec::new();
    }
    value.split(delimiter).collect()
}

/// 拉取指定模式下的国服英雄数据。
pub async fn fetch_champions(
    client: &reqwest::Client,
    mode: ResolvedMode,
) -> Result<Vec<ChampionStat>, ChampionDataError> {
    match mode {
        ResolvedMode::Aram => {
            let date = china_date_yesterday();
            let result = fetch_encoded(
                client,
                "/go/battle_info/odp_proxy/aram_hero_overview",
                &[("dtstatdate", date.as_str())],
            )
            .await?;
            parse_dated_champions(&result)
        }
        ResolvedMode::AramMayhem => {
            let date = china_date_yesterday();
            let result = fetch_encoded(
                client,
                "/go/battle_info/odp_proxy/fuwen_aram_hero_rank_v2",
                &[("dtstatdate", date.as_str())],
            )
            .await?;
            parse_dated_champions(&result)
        }
        ResolvedMode::Ranked => {
            let patch = fetch_patch(client).await?;
            let result = fetch_encoded(
                client,
                "/go/battle_info/odp_proxy/lol_101strategy",
                &[
                    ("itier", ALL_TIER),
                    ("version_id", patch.as_str()),
                    ("lane", "ALL"),
                    ("sort_metric", "1"),
                    ("sort_order", "2"),
                ],
            )
            .await?;
            parse_ranked_champions(&result)
        }
    }
}

/// 拉取海克斯大乱斗的强化榜。
pub async fn fetch_augments(
    client: &reqwest::Client,
) -> Result<Vec<AugmentStat>, ChampionDataError> {
    let result = fetch_encoded(
        client,
        "/go/battle_info/odp_proxy/fuwen_aram_rune_rank_v2",
        &[("augmentid_level", ALL_TIER)],
    )
    .await?;
    parse_augments(&result)
}

/// 拉取单个英雄的海克斯强化评级。
pub async fn fetch_champion_augments(
    client: &reqwest::Client,
    champion_id: i64,
) -> Result<Vec<ChampionAugmentStat>, ChampionDataError> {
    let champion_id = champion_id.to_string();
    let result = fetch_encoded(
        client,
        "/go/battle_info/odp_proxy/fuwen_hero_rank",
        &[("championid", champion_id.as_str())],
    )
    .await?;
    parse_champion_augments(&result)
}

/// QQ101 快照日期：中国时区的前一天，格式 `YYYYMMDD`。
pub fn china_date_yesterday() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    let days = (seconds + 8 * 3600).div_euclid(86_400) - 1;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}{month:02}{day:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::{
        civil_from_days, parse_augments, parse_champion_augments, parse_dated_champions,
        parse_ranked_champions,
    };

    #[test]
    fn civil_date_matches_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }

    #[test]
    fn parses_dated_champion_rows() {
        let result = r#"{"dtstatdate":"20261213","listcollect":"266_1_未变化_0.5412_0.123_&_1_0.03_0.52_7_3600_0.21_0.18_0.2#1_2_上升3_0.501_0.2_&_0_0_0_0_0_0_0_0"}"#;
        let champions = parse_dated_champions(result).expect("应能解析英雄行");
        assert_eq!(champions.len(), 2);
        assert_eq!(champions[0].champion_id, 266);
        assert_eq!(champions[0].win_rate, Some(0.5412));
        assert_eq!(champions[0].rank, Some(1));
    }

    #[test]
    fn assigns_tiers_from_rank_percentile() {
        let rows = (1..=10)
            .map(|rank| format!("{rank}_{rank}_未变化_0.5_0.1"))
            .collect::<Vec<_>>()
            .join("#");
        let result = format!(r#"{{"listcollect":"{rows}"}}"#);
        let champions = parse_dated_champions(&result).expect("应能解析英雄行");
        let tiers: Vec<Option<i64>> = champions.iter().map(|champion| champion.tier).collect();
        assert_eq!(
            tiers,
            vec![
                Some(1),
                Some(2),
                Some(2),
                Some(3),
                Some(3),
                Some(3),
                Some(4),
                Some(4),
                Some(4),
                Some(5)
            ]
        );
    }

    #[test]
    fn parses_ranked_champion_rows() {
        let result =
            r#"{"dtstatdate":"20261213","datadetails":"1_266_T1_TOP_54.12_12.3_3.4_1,2_1_0.5_1"}"#;
        let champions = parse_ranked_champions(result).expect("应能解析排位行");
        assert_eq!(champions.len(), 1);
        assert_eq!(champions[0].champion_id, 266);
        assert!((champions[0].win_rate.unwrap_or_default() - 0.5412).abs() < 1e-9);
        assert_eq!(champions[0].tier, Some(1));
    }

    #[test]
    fn parses_augment_rows() {
        let result = r#"{"dtstatdate":"20261213","augmentlist":"1001_1_0.4_2_0_0.52_3_1_266,1_0"}"#;
        let augments = parse_augments(result).expect("应能解析强化行");
        assert_eq!(augments.len(), 1);
        assert_eq!(augments[0].augment_id, 1001);
        assert_eq!(augments[0].tier, Some(1));
        assert_eq!(augments[0].win_rate, Some(0.52));
    }

    #[test]
    fn parses_champion_augment_grades() {
        let result = r#"{"augment_json_irank":"255:1|4|2062|255|0.1545|S#2|4|3075|255|0.1516|S#3|4|1004|255|0.1348|S"}"#;
        let augments = parse_champion_augments(result).expect("应能解析英雄强化");
        assert_eq!(augments.len(), 3);
        assert_eq!(augments[0].augment_id, 2062);
        assert_eq!(augments[0].grade.as_deref(), Some("S"));
        assert_eq!(augments[0].pick_rate, Some(0.1545));
    }

    #[test]
    fn empty_result_is_empty_list() {
        assert!(parse_dated_champions("")
            .expect("空结果不应报错")
            .is_empty());
    }
}
