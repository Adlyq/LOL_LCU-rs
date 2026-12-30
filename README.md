# LOL LCU 助手（Rust）

基于本地英雄联盟客户端 LCU 接口的 Windows 桌面工具：自动接受对局、跳过点赞、选人与战绩分析，并用透明 Win32 覆盖层（HUD）实时展示结果。

## 功能

- **自动接受对局**：侦测到 `ReadyCheck` 后按配置延迟自动接受（默认 5 秒，可设 0–15 秒；托盘可开关）。
- **自动返回房间 / 自动重连**：`WaitingForStats` / `PreEndOfGame` / `EndOfGame` 按延时自动返回大厅，`Reconnect` 自动重连（托盘可开关）。
- **自动跳过点赞**：`PreEndOfGame` / `EndOfGame` 后静默跳过荣誉投票（托盘可开关）。
- **HUD1 信息面板（左上角）**：按阶段切换内容——房间/匹配显示上一局 10 人战绩（英雄头像、ID、KDA、Akari 评分、伤害/承伤数字 + 队伍占比条（伤害条按物理/法术/真实分色）、出装图标，队内按评分排序），选人/对局显示组黑（成员英雄头像，不显示名字）、评分表（英雄头像 + 评分/KDA/胜率/伤转/英雄胜率/梯度）与选中英雄数据；正式对局默认隐藏，F1 手动显示/隐藏。
- **海克斯面板**：F6/F7/F8 分别显示银/金/彩强化，三者互斥，重复按同一键隐藏；表格列为名称、评级、强度、受欢迎度，数据固定来自 OP.GG 的海克斯榜单，强度/受欢迎度保留两位小数，每种品质默认 10 条（`augment_per_column` 可调）。三选一候选无法从 LCU 读取，自动识别需要屏幕 OCR，当前为手动面板。
- **HUD2 板凳席交互层**：仅在选人阶段显示并对齐到客户端板凳席，槽位下方显示强度/胜率；点击槽位开始循环抢英雄（每 300ms 尝试一次 bench swap），再次点击取消。
- **组队分析**：按每人 20 场战绩推断预组队（同队场次阈值默认 5，可配置），标注胜率队/败率队，区分我方与敌方。
- **Akari 评分**：按 Akari 公式（KDA、胜率、伤害/承伤/治疗理应贡献比、补刀、经济、参团率、视野）计算总分（满分 17），并附伤转率。
- **英雄胜率/梯度**：按当前模式拉取 QQ101（国服）或 OP.GG（外服）的英雄数据，叠加到 HUD 评分行与板凳席；海克斯强化由 F6/F7/F8 面板展示。
- **托盘菜单**：领取遗忘的奖励（待选奖励、任务奖励、活动轨道，弹窗确认后一键领取）、退出结算页面、热重载客户端、修复窗口比例、各功能开关、退出程序。
- **调试阶段模拟（仅 debug 构建）**：托盘「调试：模拟阶段」用上一局数据切换 None/Lobby/Matchmaking/ReadyCheck/ChampSelect/GameStart/InProgress/Reconnect/WaitingForStats/PreEndOfGame/EndOfGame/TerminatedInError，复现各阶段 HUD，无需真的开一局。
- **HUD 可配置**：右键菜单可调整标题/评分/行高/板凳字号与配色（经典/高对比/柔和），以及各功能开关；设置写入 `%APPDATA%\lol-lcu\config.toml`，托盘菜单可直接打开配置文件。
- **后台维护**：每 1.5 秒校正 LCU 窗口缩放；每 5 分钟检查 `LeagueClientUx` 内存，超阈值且处于安全阶段时热重载（30 分钟冷却）。
- **启动即同步**：启动后主动拉取当前游戏阶段，无需等待状态变化。
- **崩溃捕获**：全局 panic 钩子写入 `%APPDATA%\lol-lcu\crash.log`；独立看门狗进程以调试器方式附着，在原生异常、快速失败或栈溢出时写 `crash-<时间>-<pid>.dmp` minidump，并记录启动/退出生命周期与退出码；看门狗不可用时退回进程内转储。
- **增量加载**：上一局面板先出表格再按玩家补图标，评分表先显示名单占位、每人加载完即更新；未到达的数据用 `-` 占位。

## 构建与运行

环境：Windows 10/11（构建用 MSVC 工具链），运行需本机已登录英雄联盟客户端。

```bash
cargo build --release   # 产物：target/x86_64-pc-windows-msvc/release/lol_lcu.exe
```

Linux 上用 mingw 交叉目标检查或构建：

```bash
cargo check --target x86_64-pc-windows-gnu
```

- release 构建是 GUI 子系统，没有自己的控制台；日志同时按天写入 `%APPDATA%\lol-lcu\app.log.<日期>`（默认 `info`，`RUST_LOG` 可调），也可从终端启动或使用 debug 构建查看控制台日志。
- debug 构建去掉了 DWARF 与符号（`[profile.dev]`：`debug = 0`、`strip = "symbols"`），exe 约 15 MB，方便传到 Windows；需要完整调试符号时临时覆盖 profile 构建。
- 程序单实例运行：已有实例时新进程退出——release 弹提示框，debug 只打印一行。
- 用户配置：`%APPDATA%\lol-lcu\config.toml`（缺失字段取默认值；旧 `config.json` 自动迁移）。

常用配置示例：

```toml
auto_accept_delay_secs = 5
premade_threshold = 5
champion_data_mode = "auto"
augment_per_column = 10

[hud_style]
title_font_size = 22
score_font_size = 20
line_height = 24
bench_font_size = 18

[hud_style.palette]
title = [0, 255, 0]
my_team = [100, 149, 237]
enemy_team = [255, 69, 0]
text = [200, 200, 200]
accent = [255, 215, 0]
bench_label = [200, 220, 255]
outline = [10, 10, 10]
damage_bar = [220, 90, 60]
taken_bar = [80, 150, 220]
```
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
- `src/providers/`：外部数据——QQ101（国服）与 OP.GG（外服）的胜率/梯度/强化，以及 CommunityDragon 的英雄/装备/强化名称；按区服自动选源并缓存。
- `src/app/last_match`：上一局战绩面板；`src/app/augment_panel`：当前英雄的海克斯强化面板。
- `src/app/`：`main_loop`（决策与阶段迁移）、`scout`（并发战绩/组队分析）、`sniper`（循环抢英雄）、`matches`（对局详情缓存）、`premade`（会话队伍提取与 HUD 排版）、`tasks`（内存监控、窗口修复、坐标同步）、`ports`（UI/窗口端口）、`config`、`state`、`event`、`viewmodel`。
- `src/lcu/`：`connection`（从进程命令行提取端口与 token）、`websocket`（订阅并按 URI 解析通知）、`dto`（选人/游戏流程/就绪检查与战绩的边界类型）、`api/`（gameflow、champ-select、lobby、honor、loot、match_history、summoner、chat 的薄封装）。
- `src/win/`：`overlay`（UI 线程与消息泵）、`hud1`、`hud2`、`tray`、`renderer`（字体/DIB 缓存）、`theme`（颜色与字号）、`base`、`winapi`（窗口查找、对齐、模拟点击等）。
- `src/logging.rs`：`tracing` 控制台与每日文件日志，级别由 `RUST_LOG` 控制（默认 `info`）。

## 实现要点

- LCU 使用本地自签名证书，HTTP 与 WebSocket 都显式忽略证书校验；认证为 `Basic base64("riot:<remoting-auth-token>")`。
- 英雄数据不经过 LCU：国服区服走 QQ101，外服走 OP.GG；模式按 `gameData.queue.gameMode` 自动选择（`KIWI` 即海克斯大乱斗）；LCU 未给出 `gameMode` 时可用 `champion_data_mode` 强制指定。
- 战绩优先走 LCU 本地接口，为空或失败时回退 SGP（国服走腾讯 `bgp` 域名）。
- 网络数据带缓存与重试：战绩/对局详情跨 Scout 复用，结算或断线失效；英雄与静态名称数据有 TTL、并发去重和指数退避。
- HUD 为分层窗口：HUD1 全屏透明穿透，HUD2 独立窗口覆盖板凳席，通过 `WM_NCHITTEST` 只响应槽位点击。

## 参考资料

- [Kebs LCU Explorer](https://lcu.kebs.dev/?i=1) — 实时 API 字段参考
- [LCU Schema Tool](https://www.mingweisamuel.com/lcu-schema/tool/#/) — Swagger 定义与数据结构
- [Hextech Docs](https://hextechdocs.dev/tag/lcu/) — LCU 逆向与 WebSocket 协议
- [英雄联盟官方 LCU 说明](https://lol.qq.com/cguide/Guide/LCU/LCUapi.html)
- 同类项目：[LeagueAkari](https://github.com/LeagueAkari/LeagueAkari)、[fix-lcu-window](https://github.com/LeagueTavern/fix-lcu-window)、[Willump](https://github.com/elliejs/Willump)、[Ezhana-lcu](https://github.com/Ezhana/lcu)
