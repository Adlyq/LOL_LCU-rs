//! 对局分析：Akari 评分、队伍聚合与预组队推断的纯函数实现。
//!
//! 本模块不发起网络请求，只消费 `lcu::dto` 的类型化战绩数据，便于在 Linux 上测试。

pub mod constants;
pub mod player;
pub mod premade;
pub mod scoring;
pub mod team;
