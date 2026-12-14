//! Windows 平台层。
//!
//! - `winapi`：Win32 API 封装。
//! - `overlay`：Overlay 窗口与托盘图标管理（纯 Win32）。

pub mod base;
pub mod events;
pub mod hud1;
pub mod hud2;
pub mod overlay;
pub mod renderer;
pub mod theme;
pub mod tray;
pub mod winapi;
