//! 用户可配置的运行时选项。
//!
//! 通过信息面板 UI 修改，各 handler 按需读取。
//! 配置文件存储在 %APPDATA%\lol-lcu\config.toml；旧 `config.json` 会自动迁移。

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::{env, fs};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::app::viewmodel::HudStyle;
use crate::providers::champion_data::{ChampionDataMode, ChampionDataSource};

/// 当前配置结构版本；字段变更时递增并在 `load` 中迁移。
pub const CONFIG_VERSION: u32 = 6;

/// 可持久化的用户配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "用户配置是独立开关的集合，改成 enum 只会增加无意义的映射"
)]
pub struct AppConfig {
    /// 配置结构版本；缺失时按 0 处理以触发迁移。
    #[serde(default = "legacy_config_version")]
    pub version: u32,
    /// 自动接受对局（ReadyCheck）。
    pub auto_accept_enabled: bool,
    /// 自动接受延迟（秒，0–15）。
    pub auto_accept_delay_secs: u64,
    /// 自动跳过点赞投票。
    pub auto_honor_skip: bool,
    /// 结算阶段自动返回房间。
    pub auto_play_again: bool,
    /// `Reconnect` 阶段自动重连。
    pub auto_reconnect: bool,
    /// 选人阶段组黑分析。
    pub premade_champ_select: bool,
    /// 游戏中组黑分析（含英雄名）。
    pub premade_ingame: bool,
    /// 预组队推断的同队场次阈值（1–20）。
    pub premade_threshold: usize,
    /// 每人拉取的历史战绩场次（5–50）。
    pub history_count: usize,
    /// 展示英雄胜率/梯度数据。
    pub champion_data: bool,
    /// 英雄数据模式。
    pub champion_data_mode: ChampionDataMode,
    /// 英雄数据源。
    pub champion_data_source: ChampionDataSource,
    /// 海克斯面板每种品质显示条数（1–30）。
    pub augment_per_column: usize,
    /// 内存超限自动热重载。
    pub memory_monitor: bool,
    /// 热重载内存阈值（MB，500–4000）。
    pub memory_threshold_mb: u64,
    /// HUD 字体与配色。
    pub hud_style: HudStyle,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            auto_accept_enabled: true,
            auto_accept_delay_secs: 5,
            auto_honor_skip: true,
            auto_play_again: true,
            auto_reconnect: true,
            premade_champ_select: true,
            premade_ingame: true,
            premade_threshold: 5,
            history_count: 20,
            champion_data: true,
            champion_data_mode: ChampionDataMode::Auto,
            champion_data_source: ChampionDataSource::Auto,
            augment_per_column: 10,
            memory_monitor: true,
            memory_threshold_mb: 1500,
            hud_style: HudStyle::default(),
        }
    }
}

impl AppConfig {
    /// 配置文件路径（`%APPDATA%\lol-lcu\config.toml`）。
    pub fn config_path() -> PathBuf {
        let app_data = env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(app_data).join("lol-lcu").join("config.toml")
    }

    fn legacy_config_path() -> PathBuf {
        let app_data = env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(app_data).join("lol-lcu").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let mut migrated_from_json = false;
        let mut config = match fs::read_to_string(&path) {
            Ok(data) => match toml::from_str(&data) {
                Ok(config) => {
                    info!("已加载配置: {}", path.display());
                    config
                }
                Err(error) => {
                    warn!("配置解析失败，使用默认值: {error}");
                    AppConfig::default()
                }
            },
            Err(error) if error.kind() == ErrorKind::NotFound => match Self::load_legacy_json() {
                Some(config) => {
                    migrated_from_json = true;
                    config
                }
                None => AppConfig::default(),
            },
            Err(error) => {
                warn!("读取配置失败，使用默认值: {error}");
                AppConfig::default()
            }
        };

        let needs_migration = config.version < CONFIG_VERSION;
        if needs_migration && config.hud_style.bench_font_size == 14 {
            config.hud_style.bench_font_size = 18;
        }
        config.normalize();
        if needs_migration || migrated_from_json {
            config.version = CONFIG_VERSION;
            config.save();
        }
        config
    }

    fn load_legacy_json() -> Option<AppConfig> {
        let path = Self::legacy_config_path();
        let data = fs::read_to_string(&path).ok()?;
        match serde_json::from_str::<AppConfig>(&data) {
            Ok(config) => {
                info!("已从旧 JSON 配置迁移: {}", path.display());
                Some(config)
            }
            Err(error) => {
                warn!("旧 JSON 配置解析失败: {error}");
                None
            }
        }
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                warn!("创建配置目录失败: {error}");
                return;
            }
        }
        match toml::to_string_pretty(self) {
            Ok(data) => {
                if let Err(error) = fs::write(&path, data) {
                    warn!("写入配置失败: {error}");
                }
            }
            Err(error) => warn!("序列化配置失败: {error}"),
        }
    }

    pub(crate) fn normalize(&mut self) {
        self.auto_accept_delay_secs = self.auto_accept_delay_secs.min(15);
        self.premade_threshold = self.premade_threshold.clamp(1, 20);
        self.history_count = self.history_count.clamp(5, 50);
        self.memory_threshold_mb = self.memory_threshold_mb.clamp(500, 4000);
        self.augment_per_column = self.augment_per_column.clamp(1, 30);
        self.hud_style.title_font_size = self.hud_style.title_font_size.clamp(14, 40);
        self.hud_style.score_font_size = self.hud_style.score_font_size.clamp(12, 36);
        self.hud_style.line_height = self.hud_style.line_height.clamp(16, 48);
        self.hud_style.line_height = self
            .hud_style
            .line_height
            .max(self.hud_style.title_font_size + 2);
        self.hud_style.bench_font_size = self.hud_style.bench_font_size.clamp(10, 28);
    }
}

/// 共享配置句柄（廉价 clone）。
pub type SharedConfig = Arc<Mutex<AppConfig>>;

pub fn new_shared_config() -> SharedConfig {
    Arc::new(Mutex::new(AppConfig::load()))
}

fn legacy_config_version() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, CONFIG_VERSION};
    use crate::app::viewmodel::HudStyle;

    #[test]
    fn default_config_uses_the_current_version() {
        assert_eq!(AppConfig::default().version, CONFIG_VERSION);
    }

    #[test]
    fn missing_version_is_treated_as_legacy() {
        let config: AppConfig = toml::from_str("").expect("空 TOML 应能反序列化为配置");
        assert_eq!(config.version, 0, "缺少 version 的旧配置应按 0 处理");
        assert_eq!(
            config.hud_style,
            super::AppConfig::default().hud_style,
            "缺少 hud_style 时应使用默认样式"
        );
    }

    #[test]
    fn toml_round_trip_preserves_style_and_enums() {
        let config = AppConfig::default();
        let text = toml::to_string_pretty(&config).expect("默认配置应能序列化为 TOML");
        assert!(text.contains("champion_data_mode = \"auto\""));
        let parsed: AppConfig = toml::from_str(&text).expect("默认配置应能解析回来");
        assert_eq!(parsed.hud_style, config.hud_style);
        assert_eq!(parsed.champion_data_mode, config.champion_data_mode);
    }

    #[test]
    fn normalize_clamps_ranges() {
        let mut config = AppConfig {
            auto_accept_delay_secs: 99,
            memory_threshold_mb: 10,
            augment_per_column: 99,
            premade_threshold: 99,
            history_count: 1,
            hud_style: HudStyle {
                title_font_size: 99,
                score_font_size: 1,
                line_height: 99,
                bench_font_size: 1,
                ..HudStyle::default()
            },
            ..AppConfig::default()
        };

        config.normalize();

        assert_eq!(config.auto_accept_delay_secs, 15, "接受延迟上限为 15 秒");
        assert_eq!(config.premade_threshold, 20, "组黑阈值上限为 20 场");
        assert_eq!(config.history_count, 5, "历史场次下限为 5 场");
        assert_eq!(config.memory_threshold_mb, 500, "内存阈值下限为 500 MB");
        assert_eq!(config.augment_per_column, 30, "海克斯每类上限为 30");
        assert_eq!(config.hud_style.title_font_size, 40, "标题字号上限为 40");
        assert_eq!(config.hud_style.score_font_size, 12, "评分字号下限为 12");
        assert_eq!(config.hud_style.line_height, 48, "行高上限为 48");
        assert_eq!(config.hud_style.bench_font_size, 10, "板凳字号下限为 10");
    }
}
