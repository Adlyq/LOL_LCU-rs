//! 英雄数据：QQ101（国服）与 OP.GG（外服）的英雄胜率、梯度与海克斯强化。

pub mod error;
pub mod model;
pub mod opgg;
pub mod qq101;
pub mod service;

pub(crate) use error::retry;
pub use error::ChampionDataError;
pub use model::{
    resolve_mode, resolve_source, AugmentStat, ChampionAugmentStat, ChampionDataMode,
    ChampionDataSource, ChampionStat, ResolvedMode, SourceKind,
};
pub use service::{ChampionDataService, ChampionDataSnapshot};
