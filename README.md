# LOL LCU 助手（Rust）

基于本地英雄联盟客户端 LCU 接口的 Windows 桌面工具：自动接受对局、跳过点赞、选人与战绩分析，并用透明 Win32 覆盖层（HUD）实时展示结果。

## 功能

- **自动接受对局**：侦测到 `ReadyCheck` 后按配置延迟自动接受（默认 5 秒，可设 0–15 秒；托盘可开关）。
- **自动返回房间 / 自动重连**：`WaitingForStats` / `PreEndOfGame` / `EndOfGame` 按延时自动返回大厅，`Reconnect` 自动重连（托盘可开关）。
- **自动跳过点赞**：`PreEndOfGame` / `EndOfGame` 后静默跳过荣誉投票（托盘可开关）。
- **HUD1 信息面板（左上角）**：选人与对局中显示当前阶段、双方组队分析、我方/敌方 Akari 评分；进入游戏 2 分钟后自动隐藏，按 F1 临时唤起 30 秒；离开对局时清空。
- **HUD2 板凳席交互层**：仅在选人阶段显示并对齐到客户端板凳席，点击槽位开始循环抢英雄（每 300ms 尝试一次 bench swap），再次点击取消。
- **组队分析**：按每人 20 场战绩推断预组队（同队场次阈值默认 5，可配置），标注胜率队/败率队，区分我方与敌方。
- **Akari 评分**：按 Akari 公式（KDA、胜率、伤害/承伤/治疗理应贡献比、补刀、经济、参团率、视野）计算总分（满分 17），并附伤转率与分级称号。
- **英雄胜率/梯度**：按当前模式拉取 QQ101（国服）或 OP.GG（外服）的英雄数据，叠加到 HUD 评分行；海克斯强化榜单已解析，暂无展示面。
- **托盘菜单**：找回遗忘战利品（扫描 `REWARD_*` / `CHEST_*`，弹窗确认后一键领取）、退出结算页面、热重载客户端、修复窗口比例、各功能开关、退出程序。
- **后台维护**：每 1.5 秒校正 LCU 窗口缩放；每 5 分钟检查 `LeagueClientUx` 内存，超阈值且处于安全阶段时热重载（30 分钟冷却）。
- **启动即同步**：启动后主动拉取当前游戏阶段，无需等待状态变化。

## 构建与运行

环境：Windows 10/11（构建用 MSVC 工具链），运行需本机已登录英雄联盟客户端。

```bash
cargo build --release   # 产物：target/x86_64-pc-windows-msvc/release/lol_lcu.exe
```

Linux 上用 mingw 交叉目标检查或构建：

```bash
cargo check --target x86_64-pc-windows-gnu
```

- release 构建是 GUI 子系统，没有自己的控制台；从终端启动或使用 debug 构建查看日志。
- 程序单实例运行：已有实例时新进程退出——release 弹提示框，debug 只打印一行。
- 用户配置：`%APPDATA%\lol-lcu\config.json`（缺失字段取默认值）。
- 发布：推送 `v*` tag 后由 GitHub Actions 在 windows-latest 上构建并上传 exe。

开发检查（与 CI 一致）：

```bash
cargo +nightly fmt --check
cargo clippy --target x86_64-pc-windows-gnu --all-targets -- -D warnings
cargo clippy --release --target x86_64-pc-windows-gnu --all-targets -- -D warnings
cargo deny check bans
cargo test --lib --target x86_64-unknown-linux-gnu   # 核心库测试（Linux）
```

代码风格遵循 Google Rust Style Guide，机械规则固化在 `rust-toolchain.toml`、`rustfmt.toml`、`clippy.toml`、`deny.toml` 和 `Cargo.toml` 的 `[lints.*]`。

## 架构

单一事件总线 + 单向数据流：

```text
LCU WebSocket / 托盘 / F1 / 定时器 / HUD2 点击
        -> AppEvent            (src/app/event.rs)
        -> MainLoop            (src/app/main_loop.rs)    // 唯一写 RuntimeState 的地方
        -> ViewModel 快照      (src/app/viewmodel.rs)    // tokio::sync::watch
        -> Win32 UI 线程       (src/win/overlay.rs)
```

- `src/lib.rs`（`lol_lcu_core`）：跨平台的 app（事件/状态/服务/端口）与 lcu（HTTP/WS/DTO）及日志；不依赖 Win32。
- `src/main.rs` + `src/win/`：Windows 入口、DPI/单实例、Overlay/HUD/托盘/Win32 适配器。
- `src/analysis/`：跨平台纯函数——Akari 评分（`player` / `scoring` / `constants`）、队伍聚合与胜率/败率队（`team`）、预组队图推断（`premade`）。
- `src/providers/`：外部英雄数据——QQ101（国服）与 OP.GG（外服）的胜率/梯度/强化，按区服自动选源并做 10 分钟缓存。
- `src/app/`：`main_loop`（决策与阶段迁移）、`scout`（并发战绩/组队分析）、`sniper`（循环抢英雄）、`matches`（对局详情缓存）、`premade`（会话队伍提取与 HUD 排版）、`tasks`（内存监控、窗口修复、坐标同步）、`ports`（UI/窗口端口）、`config`、`state`、`event`、`viewmodel`。
- `src/lcu/`：`connection`（从进程命令行提取端口与 token）、`websocket`（订阅并按 URI 解析通知）、`dto`（选人/游戏流程/就绪检查与战绩的边界类型）、`api/`（gameflow、champ-select、lobby、honor、loot、match_history、summoner、chat 的薄封装）。
- `src/win/`：`overlay`（UI 线程与消息泵）、`hud1`、`hud2`、`tray`、`renderer`（字体/DIB 缓存）、`theme`（颜色与字号）、`base`、`winapi`（窗口查找、对齐、模拟点击等）。
- `src/logging.rs`：`tracing` 控制台日志，级别由 `RUST_LOG` 控制（默认 `info`）。

## 实现要点

- LCU 使用本地自签名证书，HTTP 与 WebSocket 都显式忽略证书校验；认证为 `Basic base64("riot:<remoting-auth-token>")`。
- 英雄数据不经过 LCU：国服区服走 QQ101，外服走 OP.GG；模式按 `gameData.queue.gameMode` 自动选择，海克斯大乱斗需在配置中把 `champion_data_mode` 设为 `aram_mayhem`。
- 战绩优先走 LCU 本地接口，为空或失败时回退 SGP（国服走腾讯 `bgp` 域名）。
- HUD 为分层窗口：HUD1 全屏透明穿透，HUD2 独立窗口覆盖板凳席，通过 `WM_NCHITTEST` 只响应槽位点击。

## 参考资料

- [Kebs LCU Explorer](https://lcu.kebs.dev/?i=1) — 实时 API 字段参考
- [LCU Schema Tool](https://www.mingweisamuel.com/lcu-schema/tool/#/) — Swagger 定义与数据结构
- [Hextech Docs](https://hextechdocs.dev/tag/lcu/) — LCU 逆向与 WebSocket 协议
- [英雄联盟官方 LCU 说明](https://lol.qq.com/cguide/Guide/LCU/LCUapi.html)
- 同类项目：[LeagueAkari](https://github.com/LeagueAkari/LeagueAkari)、[fix-lcu-window](https://github.com/LeagueTavern/fix-lcu-window)、[Willump](https://github.com/elliejs/Willump)、[Ezhana-lcu](https://github.com/Ezhana/lcu)
