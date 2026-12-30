//! 日志系统初始化。

use std::fs;
use std::path::PathBuf;

use tracing_appender::rolling;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// 初始化 tracing 日志。
///
/// 控制台输出始终启用；提供 `log_dir` 时，同时按天写入 `log_dir/app.log.<日期>`。
/// 级别由 `RUST_LOG` 环境变量控制，默认 `info`。
pub fn init_logging(log_dir: Option<PathBuf>) {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let console_layer = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_ansi(true);
    let registry = tracing_subscriber::registry()
        .with(env_filter)
        .with(console_layer);

    if let Some(dir) = log_dir {
        let _ = fs::create_dir_all(&dir);
        let file_appender = rolling::daily(dir, "app.log");
        let file_layer = fmt::layer()
            .with_target(true)
            .with_level(true)
            .with_ansi(false)
            .with_writer(file_appender);
        registry.with(file_layer).init();
    } else {
        registry.init();
    }
}
