//! 跨平台核心库：应用逻辑、LCU 客户端与日志，不依赖 Win32。
#![expect(
    missing_docs,
    reason = "核心库仅供本仓库的可执行文件与测试使用，不作为对外发布 API"
)]
#![expect(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::exhaustive_enums,
    clippy::exhaustive_structs,
    clippy::must_use_candidate,
    clippy::disallowed_types,
    reason = "核心库是本仓库二进制的内部依赖，不是对外发布 API；API 形状的 lint 作为建议"
)]

pub mod analysis;
pub mod app;
pub mod lcu;
pub mod logging;
pub mod providers;
