//! LCU 层：分为三个子模块。
//! - connection：扫描进程命令行读取 port/auth，构建 HTTP 客户端。
//! - websocket：WebSocket 事件循环与订阅分发。
//! - api：对 LCU HTTP 端点的具体调用封装。

pub mod api;
pub mod connection;
pub mod dto;
pub mod websocket;
