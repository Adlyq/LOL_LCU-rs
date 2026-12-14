//! 外部英雄数据源的错误类型与重试辅助。

use std::future::Future;
use std::time::Duration;

use thiserror::Error;
use tokio::time::sleep;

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

fn is_retryable(error: &ChampionDataError) -> bool {
    match error {
        ChampionDataError::Http(error) => error.status().is_none_or(|status| {
            status.is_server_error() || status.as_u16() == 408 || status.as_u16() == 429
        }),
        ChampionDataError::Json(_) | ChampionDataError::Qq101 { .. } => false,
        ChampionDataError::Other(_) => false,
    }
}

/// 对可重试错误做指数退避。
pub(crate) async fn retry<F, Fut, T>(
    mut operation: F,
    attempts: usize,
    base_delay: Duration,
) -> Result<T, ChampionDataError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ChampionDataError>>,
{
    for attempt in 0..attempts {
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => {
                if attempt + 1 == attempts || !is_retryable(&error) {
                    return Err(error);
                }
            }
        }
        sleep(base_delay * (1_u32 << attempt)).await;
    }

    Err(ChampionDataError::Other("重试次数耗尽".into()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{retry, ChampionDataError};

    #[tokio::test]
    async fn non_retryable_errors_return_immediately() {
        let mut attempts = 0;
        let result: Result<(), ChampionDataError> = retry(
            || {
                attempts += 1;
                async { Err(ChampionDataError::Other("bad request".into())) }
            },
            3,
            Duration::ZERO,
        )
        .await;

        assert!(result.is_err());
        assert_eq!(attempts, 1, "解析/业务错误不应重试");
    }
}
