//! 外部英雄数据源的错误类型。

use thiserror::Error;

/// 英雄数据拉取或解析失败。
#[derive(Debug, Error)]
pub enum ChampionDataError {
    #[error("HTTP 请求失败: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON 解析失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("QQ101 返回 {code}: {message}")]
    Qq101 { code: i64, message: String },
    #[error("{0}")]
    Other(String),
}
