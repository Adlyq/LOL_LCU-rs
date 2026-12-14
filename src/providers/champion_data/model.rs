//! 英雄数据的领域模型、数据源选择与区服映射。

use serde::{Deserialize, Serialize};

/// 配置中的英雄数据模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ChampionDataMode {
    /// 按当前对局模式自动选择。
    #[default]
    Auto,
    Ranked,
    Aram,
    AramMayhem,
    Off,
}

impl From<ChampionDataMode> for String {
    fn from(value: ChampionDataMode) -> Self {
        match value {
            ChampionDataMode::Auto => "auto",
            ChampionDataMode::Ranked => "ranked",
            ChampionDataMode::Aram => "aram",
            ChampionDataMode::AramMayhem => "aram_mayhem",
            ChampionDataMode::Off => "off",
        }
        .to_owned()
    }
}

impl TryFrom<String> for ChampionDataMode {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "auto" => Ok(Self::Auto),
            "ranked" => Ok(Self::Ranked),
            "aram" => Ok(Self::Aram),
            "aram_mayhem" => Ok(Self::AramMayhem),
            "off" => Ok(Self::Off),
            other => Err(format!("未知英雄数据模式: {other}")),
        }
    }
}

/// 配置中的英雄数据源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ChampionDataSource {
    /// 国服走 QQ101，外服走 OP.GG。
    #[default]
    Auto,
    Qq101,
    Opgg,
    Off,
}

impl From<ChampionDataSource> for String {
    fn from(value: ChampionDataSource) -> Self {
        match value {
            ChampionDataSource::Auto => "auto",
            ChampionDataSource::Qq101 => "qq101",
            ChampionDataSource::Opgg => "opgg",
            ChampionDataSource::Off => "off",
        }
        .to_owned()
    }
}

impl TryFrom<String> for ChampionDataSource {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "auto" => Ok(Self::Auto),
            "qq101" => Ok(Self::Qq101),
            "opgg" => Ok(Self::Opgg),
            "off" => Ok(Self::Off),
            other => Err(format!("未知英雄数据源: {other}")),
        }
    }
}

/// 解析后的对局模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResolvedMode {
    Ranked,
    Aram,
    AramMayhem,
}

/// 解析后的数据源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Qq101,
    Opgg,
}

/// 单个英雄的胜率/梯度数据。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChampionStat {
    pub champion_id: i64,
    pub win_rate: Option<f64>,
    pub pick_rate: Option<f64>,
    pub rank: Option<i64>,
    pub tier: Option<i64>,
}

/// 单个海克斯强化的数据。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AugmentStat {
    pub augment_id: i64,
    pub tier: Option<i64>,
    pub win_rate: Option<f64>,
    pub pick_rate: Option<f64>,
    pub win_rank: Option<i64>,
    pub performance: Option<f64>,
}

/// 单个英雄的海克斯强化数据。
#[derive(Debug, Clone, PartialEq)]
pub struct ChampionAugmentStat {
    pub augment_id: i64,
    pub tier: Option<i64>,
    pub grade: Option<String>,
    pub pick_rate: Option<f64>,
    pub performance: Option<f64>,
}

/// 是否国服区服。
pub fn is_china_region(region: &str) -> bool {
    let region = region.to_lowercase();
    [
        "hn", "tj", "sh", "gz", "cq", "nj", "bj", "tencent", "cn", "china",
    ]
    .iter()
    .any(|prefix| region.starts_with(prefix))
}

/// LCU 区服到 OP.GG 区服代码的映射。
pub fn opgg_region(region: &str) -> Option<&'static str> {
    let region = region.to_lowercase();
    let mapped = match region.as_str() {
        "na1" => "na",
        "euw1" => "euw",
        "eun1" => "eune",
        "kr" => "kr",
        "br1" => "br",
        "jp1" => "jp",
        "la1" => "lan",
        "la2" => "las",
        "oc1" => "oce",
        "tr1" => "tr",
        "ru" => "ru",
        "vn2" => "vn",
        "tw2" => "tw",
        "sg2" => "sg",
        "ph2" => "ph",
        "th2" => "th",
        "id1" => "id",
        "me1" => "me",
        _ => return None,
    };
    Some(mapped)
}

/// 按配置与当前 `gameMode` 解析模式；无法确定时返回 `None`。
pub fn resolve_mode(preference: ChampionDataMode, game_mode: Option<&str>) -> Option<ResolvedMode> {
    match preference {
        ChampionDataMode::Off => None,
        ChampionDataMode::Ranked => Some(ResolvedMode::Ranked),
        ChampionDataMode::Aram => Some(ResolvedMode::Aram),
        ChampionDataMode::AramMayhem => Some(ResolvedMode::AramMayhem),
        ChampionDataMode::Auto => game_mode.and_then(|mode| match mode {
            "CLASSIC" => Some(ResolvedMode::Ranked),
            "ARAM" => Some(ResolvedMode::Aram),
            "KIWI" => Some(ResolvedMode::AramMayhem),
            _ => None,
        }),
    }
}

/// 按配置与区服解析数据源；无法确定时返回 `None`。
pub fn resolve_source(preference: ChampionDataSource, region: &str) -> Option<SourceKind> {
    match preference {
        ChampionDataSource::Off => None,
        ChampionDataSource::Qq101 => Some(SourceKind::Qq101),
        ChampionDataSource::Opgg => Some(
            if opgg_region(region).is_some() && !is_china_region(region) {
                SourceKind::Opgg
            } else {
                SourceKind::Qq101
            },
        ),
        ChampionDataSource::Auto => Some(
            if is_china_region(region) || opgg_region(region).is_none() {
                SourceKind::Qq101
            } else {
                SourceKind::Opgg
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_china_region, opgg_region, resolve_mode, resolve_source, ChampionDataMode,
        ChampionDataSource, ResolvedMode, SourceKind,
    };

    #[test]
    fn detects_china_regions() {
        assert!(is_china_region("hn1"));
        assert!(is_china_region("HN10"));
        assert!(is_china_region("tj100"));
        assert!(is_china_region("tencent"));
        assert!(is_china_region("cn"));
        assert!(!is_china_region("kr"));
    }

    #[test]
    fn maps_opgg_regions() {
        assert_eq!(opgg_region("euw1"), Some("euw"));
        assert_eq!(opgg_region("na1"), Some("na"));
        assert_eq!(opgg_region("hn1"), None);
    }

    #[test]
    fn resolves_modes() {
        assert_eq!(
            resolve_mode(ChampionDataMode::Auto, Some("ARAM")),
            Some(ResolvedMode::Aram)
        );
        assert_eq!(
            resolve_mode(ChampionDataMode::Auto, Some("CLASSIC")),
            Some(ResolvedMode::Ranked)
        );
        assert_eq!(
            resolve_mode(ChampionDataMode::Auto, Some("KIWI")),
            Some(ResolvedMode::AramMayhem),
            "海克斯大乱斗的 gameMode 是 KIWI"
        );
        assert_eq!(resolve_mode(ChampionDataMode::Auto, Some("CHERRY")), None);
        assert_eq!(
            resolve_mode(ChampionDataMode::AramMayhem, Some("ARAM")),
            Some(ResolvedMode::AramMayhem)
        );
    }

    #[test]
    fn resolves_sources() {
        assert_eq!(
            resolve_source(ChampionDataSource::Auto, "hn1"),
            Some(SourceKind::Qq101)
        );
        assert_eq!(
            resolve_source(ChampionDataSource::Auto, "tencent"),
            Some(SourceKind::Qq101)
        );
        assert_eq!(
            resolve_source(ChampionDataSource::Auto, "kr"),
            Some(SourceKind::Opgg)
        );
        assert_eq!(
            resolve_source(ChampionDataSource::Opgg, "hn1"),
            Some(SourceKind::Qq101),
            "国服无法使用 OP.GG 时回退 QQ101"
        );
        assert_eq!(
            resolve_source(ChampionDataSource::Auto, "unknown"),
            Some(SourceKind::Qq101),
            "区服未知时不再阻断，默认使用 QQ101"
        );
        assert_eq!(
            resolve_source(ChampionDataSource::Opgg, "unknown"),
            Some(SourceKind::Qq101)
        );
        assert_eq!(resolve_source(ChampionDataSource::Off, "kr"), None);
    }
}
